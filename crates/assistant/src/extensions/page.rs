//! The HTML page an extension brings, on its way to the browser: a document of its own, loaded
//! once, by the session that asked for it, under a policy that lets it load nothing and send
//! nothing by any request. Bosco's own page frames it without `allow-same-origin`.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use assistant_core::extension::PAGE;

use super::{Extensions, token};

/// The policy of the document. `sandbox` again here, so that the address opened on its own is as
/// closed as inside the frame.
pub(crate) const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; form-action 'none'; base-uri 'none'; sandbox allow-scripts";
/// How long an address waits for its one load.
const TTL: Duration = Duration::from_secs(30);
/// Documents waiting at once; past it the oldest goes, and its frame falls back to the display.
const PENDING: usize = 16;

/// What Bosco puts before the author's own markup: `bosco(draw)`, the theme, and the signs of
/// life the frame around it waits for. The words of its messages are the other half of
/// `web/src/extensions/page.tsx`.
const HELPER: &str = r#"<meta charset="utf-8"><style>html,body{margin:0;background:var(--background);color:var(--foreground);font-family:var(--font-sans,system-ui,sans-serif)}body{padding:12px;overflow-wrap:anywhere}</style><script>(() => {
  const say = (kind) => parent.postMessage({ bosco: kind }, "*")
  let last = null, draw = null, called = false, drawn = false
  // Only something to see, once the author's own function has run, says the page is there.
  const look = () => {
    if (drawn || !called || !document.body) return
    drawn = !!document.body.innerText.trim() || [...document.body.querySelectorAll("svg,canvas,img,input,button,select,textarea,meter,progress")].some((e) => { const { width, height } = e.getBoundingClientRect(); return width * height > 0 && getComputedStyle(e).visibility === "visible" })
    if (drawn) say("drawn")
  }
  const give = () => {
    if (!draw || !last) return
    let made
    try { made = draw(last) } catch { return say("error") }
    called = true
    look()
    Promise.resolve(made).then(look, () => say("error"))
  }
  window.bosco = (callback) => { draw = callback; give() }
  addEventListener("error", () => say("error"))
  addEventListener("unhandledrejection", () => say("error"))
  addEventListener("message", (event) => {
    if (event.source !== parent) return
    const message = event.data
    if (message.bosco === "ping") return look(), say("alive")
    if (message.bosco !== "data") return
    for (const [name, value] of Object.entries(message.theme)) document.documentElement.style.setProperty(name, value)
    document.documentElement.style.colorScheme = message.dark ? "dark" : "light"
    document.documentElement.lang = message.lang
    last = { data: message.data, theme: message.theme, dark: message.dark, lang: message.lang }
    give()
  })
  say("hello")
})()</script>"#;

/// `html` with the helper after its doctype, so that the page keeps standards mode.
fn document(html: &str) -> String {
    let start = html.trim_start_matches('\u{feff}').trim_start();
    let body = if start.to_ascii_lowercase().starts_with("<!doctype") {
        start.split_once('>').map_or("", |(_, rest)| rest)
    } else {
        start
    };
    format!("<!doctype html>{HELPER}\n{body}")
}

struct Pending {
    document: String,
    /// The session that asked; `None` while authentication is off.
    session: Option<String>,
    until: Instant,
}

/// Documents waiting for their one load.
#[derive(Default)]
pub(super) struct Pages(Mutex<HashMap<String, Pending>>);

impl Pages {
    fn park(&self, document: String, session: Option<String>) -> String {
        let now = Instant::now();
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|_, pending| pending.until > now);
        while all.len() >= PENDING {
            let oldest = all.iter().min_by_key(|(_, pending)| pending.until);
            let Some(key) = oldest.map(|(key, _)| key.clone()) else {
                break;
            };
            all.remove(&key);
        }
        // Ulids: 160 random bits and the moment.
        let address = format!("{}{}", token(), token());
        let until = now + TTL;
        let pending = Pending {
            document,
            session,
            until,
        };
        all.insert(address.clone(), pending);
        address
    }

    /// Once, in time, and to the session that asked: anyone else leaves it where it is.
    fn take(&self, address: &str, session: Option<&str>) -> Option<String> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if all.get(address)?.session.as_deref() != session {
            return None;
        }
        let pending = all.remove(address)?;
        (pending.until > Instant::now()).then_some(pending.document)
    }
}

impl Extensions {
    /// Parks the page of `view` for one load by `session`, and gives its token. `version` is the
    /// one whose data the frame will receive: another one in service is refused.
    pub fn open_page(
        &self,
        id: &str,
        view: &str,
        version: i64,
        session: Option<String>,
    ) -> Result<String, String> {
        let running = self.serving(id)?;
        if running.version != version {
            return Err("L’extension a changé de version : rechargez sa page.".to_owned());
        }
        let html = running
            .manifest
            .view(view)
            .and_then(|view| view.html.as_ref())
            .and_then(|_| running.files.get(PAGE))
            .ok_or_else(|| format!("elle n’a pas de page à elle pour « {view} »"))?;
        Ok(self.pages.park(document(html), session))
    }

    pub fn take_page(&self, address: &str, session: Option<&str>) -> Option<String> {
        self.pages.take(address, session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_opens_once_and_for_its_session_alone() {
        let pages = Pages::default();
        let address = pages.park("page".into(), Some("mine".into()));
        assert_eq!(pages.take(&address, Some("other")), None);
        assert_eq!(pages.take(&address, None), None);
        assert_eq!(pages.take(&address, Some("mine")).as_deref(), Some("page"));
        assert_eq!(pages.take(&address, Some("mine")), None);
    }

    #[test]
    fn an_address_not_used_in_time_is_dead() {
        let pages = Pages::default();
        let address = pages.park("page".into(), None);
        pages.0.lock().unwrap().get_mut(&address).unwrap().until = Instant::now();
        assert_eq!(pages.take(&address, None), None);
    }

    #[test]
    fn the_helper_comes_after_the_doctype() {
        let made = document("\n<!DOCTYPE html>\n<p>x</p>");
        assert!(made.starts_with("<!doctype html><meta"), "{made}");
        assert_eq!(made.matches("<!").count(), 1);
        assert!(document("<p>x</p>").ends_with("\n<p>x</p>"));
    }
}
