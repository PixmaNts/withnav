//! `assistant serve`: the engine host on one listener, until SIGINT or SIGTERM.

use std::net::SocketAddr;

use assistant_engine::Engine;

use super::{HostConfig, HostState, router};
use crate::AssistantDirs;

/// Open engine.db (creating or upgrading it) and serve the web app and API on `listen`.
/// The read-only bearer token comes from `ASSISTANT_TOKEN`.
pub async fn serve(
    dirs: AssistantDirs,
    listen: SocketAddr,
    public_origin: Option<String>,
) -> anyhow::Result<()> {
    let token = std::env::var("ASSISTANT_TOKEN")
        .map_err(|_| anyhow::anyhow!("ASSISTANT_TOKEN must be set before serving"))?;
    crate::auth::validate_token(&token).map_err(anyhow::Error::msg)?;
    dirs.check_apart_from_withnav()?;
    dirs.create()?;
    // Again once the directories exist: creating them follows whatever the missing part of a
    // path had become in between.
    dirs.check_apart_from_withnav()?;
    let engine = Engine::open(dirs.engine_db())?;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    // The bound address, so `--listen 127.0.0.1:0` derives the origin of the real port.
    let config = HostConfig {
        listen: listener.local_addr()?,
        public_origin,
    };
    let state =
        HostState::new(engine, dirs.browser_db(), token, &config).map_err(anyhow::Error::msg)?;
    let url = config
        .public_origin
        .clone()
        .unwrap_or_else(|| format!("http://{}", config.listen));
    eprintln!("assistant listening on http://{}", config.listen);
    eprintln!("pair a browser: assistant pair --url {url}");
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
