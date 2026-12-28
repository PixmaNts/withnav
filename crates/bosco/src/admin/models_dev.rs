//! What models.dev states about a model, offered to the owner as a suggestion.

use std::future::Future;
use std::time::Duration;

use serde_json::{Map, Value};

/// How long a fetched models.dev catalogue is served before it is fetched again: the catalogue
/// changes when vendors ship models (days apart), and a process that runs for weeks must not keep
/// suggesting from the day it first asked.
const MODELS_DEV_TTL: Duration = Duration::from_secs(6 * 60 * 60);

/// One fetched document served until it is older than `ttl`. A failed fetch is never stored, and
/// the lock is held across the fetch so concurrent callers share one request.
struct ModelsDevCache {
    ttl: Duration,
    entry: tokio::sync::Mutex<Option<(std::time::Instant, std::sync::Arc<Value>)>>,
}

impl ModelsDevCache {
    const fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entry: tokio::sync::Mutex::const_new(None),
        }
    }

    async fn get<F, Fut>(&self, fetch: F) -> Result<std::sync::Arc<Value>, &'static str>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Value, &'static str>>,
    {
        let mut entry = self.entry.lock().await;
        if let Some((fetched, catalogue)) = entry.as_ref()
            && fetched.elapsed() < self.ttl
        {
            return Ok(std::sync::Arc::clone(catalogue));
        }
        let catalogue = std::sync::Arc::new(fetch().await?);
        *entry = Some((std::time::Instant::now(), std::sync::Arc::clone(&catalogue)));
        Ok(catalogue)
    }
}

pub(crate) async fn suggest_capabilities(id: &str) -> Result<Option<Value>, &'static str> {
    static CATALOGUE: ModelsDevCache = ModelsDevCache::new(MODELS_DEV_TTL);
    let catalogue = CATALOGUE
        .get(|| fetch_models_dev("https://models.dev/api.json"))
        .await?;
    Ok(find_suggestion(&catalogue, id))
}

async fn fetch_models_dev(url: &str) -> Result<Value, &'static str> {
    const FAILED: &str = "the models.dev catalogue could not be fetched";
    const MAX_BYTES: usize = 16 * 1024 * 1024;
    let mut response = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| FAILED)?
        .get(url)
        .send()
        .await
        .map_err(|_| FAILED)?;
    if !response.status().is_success() {
        return Err(FAILED);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
        if chunk.len() > MAX_BYTES - body.len() {
            return Err("the models.dev catalogue exceeds the size limit");
        }
        body.extend_from_slice(&chunk);
    }
    let catalogue: Value =
        serde_json::from_slice(&body).map_err(|_| "the models.dev catalogue is not valid JSON")?;
    if !catalogue.is_object() {
        return Err("the models.dev catalogue has an invalid shape");
    }
    Ok(catalogue)
}

/// The capabilities models.dev states for `id`, only when it names one model without guessing.
///
/// Tried in order, the first step that finds anything decides: the id as `vendor/model`, the id
/// verbatim, then the id without its first segment (a connection's own prefix). Several vendors
/// listing a bare id is a match only when they state the same capabilities; picking the first in
/// map order would present another model's limits as this one's.
fn find_suggestion(catalogue: &Value, id: &str) -> Option<Value> {
    let providers = catalogue.as_object()?;
    let listed = |key: &str| -> Vec<&Value> {
        providers
            .values()
            .filter_map(|provider| provider["models"].get(key))
            .collect()
    };
    let qualified = id.split_once('/').and_then(|(vendor, model)| {
        providers
            .get(vendor)
            .and_then(|provider| provider["models"].get(model))
    });
    let candidates = match qualified {
        Some(model) => vec![model],
        None => {
            let verbatim = listed(id);
            match (verbatim.is_empty(), id.split_once('/')) {
                (true, Some((_, suffix))) => listed(suffix),
                _ => verbatim,
            }
        }
    };
    let mut suggestions = candidates.into_iter().map(capabilities_of);
    let first = suggestions.next()?;
    suggestions.all(|other| other == first).then_some(first)
}

fn capabilities_of(model: &Value) -> Value {
    let mut fields = Map::new();
    for (name, value) in [
        (
            "context_window",
            model["limit"]["context"]
                .as_u64()
                .filter(|n| *n > 0)
                .map(Value::from),
        ),
        (
            "max_output_tokens",
            model["limit"]["output"]
                .as_u64()
                .filter(|n| *n > 0)
                .map(Value::from),
        ),
        (
            "supports_tools",
            model["tool_call"].as_bool().map(Value::from),
        ),
        (
            "images",
            model["modalities"]["input"].as_array().map(|modalities| {
                Value::Bool(
                    modalities
                        .iter()
                        .any(|entry| entry.as_str() == Some("image")),
                )
            }),
        ),
    ] {
        if let Some(value) = value {
            fields.insert(name.into(), value);
        }
    }
    let sources: Map<String, Value> = fields
        .keys()
        .map(|key| (key.clone(), Value::from("models_dev")))
        .collect();
    fields.insert("capability_sources".into(), Value::Object(sources));
    Value::Object(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_public_catalogue_fixture_suggests_capabilities_for_a_prefixed_id() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/api.json", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let n = socket.read(&mut request).await.unwrap();
            assert!(request[..n].starts_with(b"GET /api.json HTTP/1.1"));
            let body =
                r#"{"test":{"models":{"model-1":{"limit":{"context":32000},"tool_call":false}}}}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let catalogue = fetch_models_dev(&endpoint).await.unwrap();
        server.await.unwrap();
        assert_eq!(
            find_suggestion(&catalogue, "proxy/model-1"),
            Some(serde_json::json!({
                "context_window": 32000, "supports_tools": false,
                "capability_sources": {"context_window": "models_dev", "supports_tools": "models_dev"}
            }))
        );
    }

    fn catalogue_of(entries: &[(&str, &str, u64)]) -> Value {
        let mut providers = serde_json::Map::new();
        for (vendor, model, context) in entries {
            providers
                .entry((*vendor).to_owned())
                .or_insert_with(|| serde_json::json!({"models": {}}))["models"][*model] =
                serde_json::json!({"limit": {"context": context}});
        }
        Value::Object(providers)
    }

    // Given a bare id that two vendors list with different limits
    // When a suggestion is looked up
    // Then nothing is suggested: picking the first vendor in map order would be a guess
    #[test]
    fn a_bare_id_listed_by_vendors_that_disagree_suggests_nothing() {
        let catalogue = catalogue_of(&[("alpha", "shared", 8_000), ("beta", "shared", 32_000)]);
        assert_eq!(find_suggestion(&catalogue, "shared"), None);
        assert_eq!(find_suggestion(&catalogue, "gateway/shared"), None);
    }

    // Given a bare id that two vendors list with the same limits, and one only a vendor lists
    // When a suggestion is looked up
    // Then the agreeing vendors and the sole vendor each give their one answer
    #[test]
    fn an_unambiguous_bare_id_is_suggested() {
        let catalogue = catalogue_of(&[
            ("alpha", "same", 8_000),
            ("beta", "same", 8_000),
            ("beta", "sole", 4_000),
        ]);
        assert_eq!(
            find_suggestion(&catalogue, "same").unwrap()["context_window"],
            8_000
        );
        assert_eq!(
            find_suggestion(&catalogue, "gateway/sole").unwrap()["context_window"],
            4_000
        );
        assert_eq!(find_suggestion(&catalogue, "absent"), None);
    }

    // Given a vendor-qualified id whose vendor lists the model, and another vendor listing the
    //   same bare id differently
    // When a suggestion is looked up
    // Then the named vendor's entry wins: the qualification is not ambiguous
    #[test]
    fn a_vendor_qualified_id_names_its_vendor() {
        let catalogue = catalogue_of(&[("alpha", "m", 8_000), ("beta", "m", 32_000)]);
        assert_eq!(
            find_suggestion(&catalogue, "beta/m").unwrap()["context_window"],
            32_000
        );
    }

    #[tokio::test]
    async fn the_models_dev_cache_keeps_a_fetch_until_its_ttl_and_never_keeps_a_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = AtomicUsize::new(0);
        let fetch = |fail: bool| {
            let calls = &calls;
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                if fail {
                    Err("down")
                } else {
                    Ok(serde_json::json!({}))
                }
            }
        };
        let cache = ModelsDevCache::new(Duration::from_secs(3_600));
        assert!(cache.get(|| fetch(true)).await.is_err());
        assert!(cache.get(|| fetch(false)).await.is_ok());
        assert!(cache.get(|| fetch(true)).await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 2, "a failure is not cached");
        let expired = ModelsDevCache::new(Duration::ZERO);
        assert!(expired.get(|| fetch(false)).await.is_ok());
        assert!(expired.get(|| fetch(false)).await.is_ok());
        assert_eq!(
            calls.load(Ordering::SeqCst),
            4,
            "an expired entry is fetched again"
        );
    }
}
