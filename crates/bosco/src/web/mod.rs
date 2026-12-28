//! The owner's web host on the engine: the embedded web app and the `/api/v1/` routes.
//!
//! Every route is declared once with its class, and the router is built from that list alone
//! ([`routes`]), so a path outside it answers `404 not_found`:
//!
//! - **Public**: no credential, a request budget per client address.
//! - **Read**: the paired browser cookie or the service's bearer token; `GET` only.
//! - **Owner**: the paired browser cookie only (a bearer gets `403 owner_only`); every non-`GET`
//!   also needs `X-Bosco-Request: 1` (`403 csrf`) and an `Origin` equal to an allowed origin
//!   (`403 origin`), a missing `Origin` included.
//! - **OwnerAct**: a `GET` that does more than read (it calls something outside, starts a program or
//!   stores what it found). As Owner, and it needs `X-Bosco-Request: 1` too (`403 csrf`): another
//!   website can make a browser send a plain `GET`, never one with that header.
//! - **Source**: the home's webhook source token alone (never the bearer or the cookie), its own
//!   request budget per client address; served only on a loopback listener without a public
//!   origin ([`sources`]).
//!
//! Pairing codes are minted by the local `bosco pair` command and, for a browser already
//! paired, by the Owner route of [`devices`]; nothing unpaired can obtain one. A browser can also
//! sign in with the owner's e-mail and password, or at the owner's identity provider, once the owner
//! turned that on ([`sign_in`]).
//!
//! The owner can turn authentication off, from the file or the command line only: whoever reaches
//! the address then passes for the paired browser, and every route answers only under this host's
//! own names ([`no_authentication`]). The other checks above stay.

mod acp;
mod admin;
pub(crate) use admin::secret_users;
mod apps;
mod auto_tasks;
mod backups;
mod bar;
mod browser;
mod conversation_attachments;
mod conversation_search;
pub(crate) mod conversations;
mod devices;
mod displays;
mod guard;
mod limit;
mod mcp;
pub(crate) use mcp::changes_loading;
pub mod no_authentication;
mod page;
mod persona_definition;
mod persona_lifecycle;
mod problem;
mod proposals;
mod questions;
mod reminders;
mod request;
mod restart;
mod rights;
mod routes;
mod scheduled_tasks;
mod serve;
mod session;
mod settings;
mod sign_in;
mod simulation;
mod sources;
mod tasks;
mod telegram;
mod update;
mod workflows;

use conversation_attachments::ConfirmedFolders;
pub use conversations::{ConversationLimits, Conversations};
pub(crate) use guard::Caller;
pub use guard::{PUBLIC_BUDGET, PUBLIC_WINDOW};
use guard::{PublicLimits, client_address, foreign_origin, origin_allowed};
use routes::SIGN_IN_OIDC_CALLBACK;
pub use routes::{Class, Route, router, routes};
pub use serve::serve;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bosco_engine::Engine;

use crate::auth;
use crate::public_access::{Network, PublicAccess};

/// Where the host listens and the origin browsers reach it at.
#[derive(Clone, Debug)]
pub struct HostConfig {
    pub listen: SocketAddr,
    /// The public origin behind a trusted HTTPS proxy (`https://bosco.example`). Without
    /// it, the allowed origin is derived from the listen address.
    pub public_origin: Option<String>,
}

impl HostConfig {
    /// The origins a browser mutation may come from: the public origin alone when set, else
    /// `http://<listen>`, plus `http://localhost:<port>` for a loopback address.
    pub fn allowed_origins(&self) -> Vec<String> {
        if let Some(origin) = &self.public_origin {
            return vec![origin.trim_end_matches('/').to_owned()];
        }
        direct_origins(self.listen)
    }

    /// Session cookies carry `Secure` when browsers reach the host over HTTPS.
    pub fn secure_cookies(&self) -> bool {
        self.public_origin
            .as_deref()
            .is_some_and(|origin| origin.starts_with("https://"))
    }
}

/// The origins of a page opened at the listen address itself.
fn direct_origins(listen: SocketAddr) -> Vec<String> {
    let mut origins = vec![format!("http://{listen}")];
    if listen.ip().is_loopback() {
        origins.push(format!("http://localhost:{}", listen.port()));
    }
    origins
}

/// How browsers reach this host, and what the command line fixed of it.
#[derive(Clone)]
struct Access {
    listen: SocketAddr,
    running: PublicAccess,
    flags: PublicAccess,
}

/// What every route shares.
#[derive(Clone)]
pub struct HostState {
    engine: Engine,
    browser_db: PathBuf,
    /// Told each time this host revokes a browser session, so open event streams check theirs.
    /// Sent where the revocation is written, not by the handler: a caller that hangs up drops it.
    revocations: Arc<tokio::sync::watch::Sender<()>>,
    /// Bosco's configuration directory: diagnostics read it and the owner's named secrets
    /// live there.
    config_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    /// The models' administration; `None` answers its routes `503 admin_unavailable`.
    model_admin: Option<Arc<crate::admin::HostAdmin>>,
    /// The home's directories, which a backup from the owner's page copies.
    dirs: Option<Arc<crate::BoscoDirs>>,
    /// The nightly backups of `dirs`, under the same permit as those of the page.
    auto_backups: Option<Arc<crate::auto_backup::AutoBackups>>,
    /// One backup is written or deleted at a time.
    backups_busy: Arc<tokio::sync::Semaphore>,
    token: Arc<str>,
    origins: Arc<[String]>,
    secure_cookies: bool,
    access: Arc<Access>,
    /// Authentication is off: whoever reaches this host under one of these names is the owner.
    open_as: Option<Arc<no_authentication::OwnNames>>,
    public_limits: Arc<PublicLimits>,
    /// What every check of the owner's password goes through.
    passwords: Arc<sign_in::PasswordGate>,
    /// Sign-ins under way at the owner's identity provider.
    oidc: Arc<sign_in::oidc::Rounds>,
    /// The owner's conversations with the personas; `None` answers their routes
    /// `503 conversations_unavailable`.
    conversations: Option<Conversations>,
    /// Only attempts claimed by this router via the owner's start route.
    owner_turns: tasks::OwnerTurns,
    /// The automatic-task loop's running turns, so a stopping host stops them before its
    /// personas close and leaves their tasks for the next start's recovery.
    auto_turns: Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    /// Serialises settings writes so two saves cannot both read one revision.
    settings_lock: Arc<tokio::sync::Mutex<()>>,
    /// The tries of outside agents.
    acp: Arc<crate::acp_agents::Tries>,
    /// At most one offline preview runs at a time per host, bounding the private copy's memory.
    previews: Arc<tokio::sync::Semaphore>,
    /// At most one decision-model test runs at a time per host.
    decision_tests: Arc<tokio::sync::Semaphore>,
    /// `POST /api/v1/events` is served: a loopback listener and no public origin.
    events_eligible: bool,
    /// The webhook source's request budget per client address, apart from the public routes'.
    events_limit: Arc<limit::RateLimit>,
    /// Administration › Mises à jour: the channel, the release offered and the install.
    updates: Arc<crate::update::check::Updater>,
    /// What Administration needs to set the Telegram channel up; `None` answers those routes
    /// `503 telegram_unavailable`, so a host built without it never contacts Telegram.
    telegram: Option<Arc<crate::telegram::TelegramRuntime>>,
    /// « Redémarrer Bosco »; `None` for a host nothing restarts.
    restarter: Option<Arc<crate::restart::Restarter>>,
}

impl HostState {
    /// `token` is the read-only bearer; it must hold at least 32 visible ASCII characters.
    pub fn new(
        engine: Engine,
        browser_db: PathBuf,
        token: String,
        config: &HostConfig,
    ) -> Result<Self, &'static str> {
        auth::validate_token(&token)?;
        if let Some(origin) = &config.public_origin
            && !(origin.starts_with("https://") || origin.starts_with("http://"))
        {
            return Err("the public origin must start with https:// or http://");
        }
        Ok(Self {
            engine,
            browser_db,
            revocations: Default::default(),
            config_dir: None,
            data_dir: None,
            model_admin: None,
            dirs: None,
            auto_backups: None,
            backups_busy: Arc::new(tokio::sync::Semaphore::new(1)),
            token: token.into(),
            origins: config.allowed_origins().into(),
            secure_cookies: config.secure_cookies(),
            access: Arc::new(Access {
                listen: config.listen,
                running: PublicAccess {
                    public_origin: config.public_origin.clone(),
                    trusted_proxies: Vec::new(),
                },
                flags: PublicAccess::default(),
            }),
            open_as: None,
            public_limits: Arc::new(PublicLimits::new(PUBLIC_BUDGET, PUBLIC_WINDOW)),
            passwords: Default::default(),
            oidc: Default::default(),
            conversations: None,
            owner_turns: Default::default(),
            auto_turns: Default::default(),
            settings_lock: Arc::new(tokio::sync::Mutex::new(())),
            acp: Default::default(),
            previews: Arc::new(tokio::sync::Semaphore::new(1)),
            decision_tests: Arc::new(tokio::sync::Semaphore::new(1)),
            events_eligible: config.listen.ip().is_loopback() && config.public_origin.is_none(),
            events_limit: Arc::new(limit::RateLimit::new(PUBLIC_BUDGET, PUBLIC_WINDOW)),
            updates: Arc::new(crate::update::check::Updater::unconfigured()),
            telegram: None,
            restarter: None,
        })
    }

    /// Read the forwarded headers of `trusted` proxies; `flags` is what the command line gave, for
    /// the page to say that it wins over the saved settings.
    pub fn with_trusted_proxies(mut self, trusted: Vec<Network>, flags: PublicAccess) -> Self {
        let access = Arc::make_mut(&mut self.access);
        access.running.trusted_proxies = trusted;
        access.flags = flags;
        self
    }

    /// Take whoever reaches this host, under one of the names `config` gives it, for the owner.
    pub fn without_authentication(mut self, config: &HostConfig) -> Result<Self, &'static str> {
        self.open_as = Some(Arc::new(no_authentication::OwnNames::of(config)?));
        Ok(self)
    }

    /// Let the owner restart the process from the page.
    pub fn with_restarter(mut self, restarter: Arc<crate::restart::Restarter>) -> Self {
        self.restarter = Some(restarter);
        self
    }

    /// Serve Administration › Mises à jour from `updates`.
    pub fn with_updates(mut self, updates: Arc<crate::update::check::Updater>) -> Self {
        self.updates = updates;
        self
    }

    /// Serve the Telegram channel's setup from what `runtime` knows.
    pub fn with_telegram(
        mut self,
        runtime: impl Into<Arc<crate::telegram::TelegramRuntime>>,
    ) -> Self {
        self.telegram = Some(runtime.into());
        self
    }

    /// Serve the owner's persona conversations from `conversations`.
    pub fn with_conversations(mut self, conversations: Conversations) -> Self {
        self.model_admin = Some(crate::admin::HostAdmin::over(&conversations.host));
        self.conversations = Some(conversations);
        self
    }

    /// Serve the models' administration from `admin`.
    pub fn with_model_admin(mut self, admin: Arc<crate::admin::HostAdmin>) -> Self {
        self.model_admin = Some(admin);
        self
    }

    /// Bosco's real directories, for diagnostics that read `config/` and `data/`, and for
    /// the owner's named secrets kept in `config_dir`, served under `/api/v1/admin/secrets`.
    pub fn with_bosco_dirs(mut self, dirs: &crate::BoscoDirs) -> Self {
        self.config_dir = Some(dirs.config_dir.clone());
        self.data_dir = Some(dirs.data_dir.clone());
        let dirs = Arc::new(dirs.clone());
        self.auto_backups = Some(Arc::new(crate::auto_backup::AutoBackups::new(
            dirs.clone(),
            self.engine.clone(),
            self.backups_busy.clone(),
        )));
        self.dirs = Some(dirs);
        self
    }

    /// What saves the owner's changes; `None` for a host without a configuration directory.
    fn administration(&self) -> Option<crate::administration::Administration> {
        Some(crate::administration::Administration {
            engine: self.engine.clone(),
            config_dir: self.config_dir.clone()?,
            lock: Arc::clone(&self.settings_lock),
            telegram: self.telegram.clone(),
            personas: self.conversations.as_ref().map(|c| c.host.clone()),
            tries: Arc::clone(&self.acp),
        })
    }

    /// The nightly backups, once the server runs them.
    pub fn automatic_backups(&self) -> Option<Arc<crate::auto_backup::AutoBackups>> {
        self.auto_backups.clone()
    }

    /// Writes the nightly backup if one is due now, off the runtime; does nothing otherwise.
    pub async fn look_at_automatic_backups(&self) {
        if let Some(backups) = self.automatic_backups() {
            backups.look().await;
        }
    }

    /// Keep the owner's named secrets in `config_dir`, served under `/api/v1/admin/secrets`.
    pub fn with_config_dir(mut self, config_dir: PathBuf) -> Self {
        self.config_dir = Some(config_dir);
        self
    }

    /// Replace the public request budget (tests).
    pub fn with_public_budget(mut self, budget: u32, window: Duration) -> Self {
        self.public_limits = Arc::new(PublicLimits::new(budget, window));
        self.events_limit = Arc::new(limit::RateLimit::new(budget, window));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_origins_follow_the_listen_address_or_the_public_origin() {
        let local = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        assert_eq!(
            local.allowed_origins(),
            ["http://127.0.0.1:8711", "http://localhost:8711"]
        );
        assert!(!local.secure_cookies());
        let lan = HostConfig {
            listen: "192.168.1.4:9000".parse().unwrap(),
            public_origin: None,
        };
        assert_eq!(lan.allowed_origins(), ["http://192.168.1.4:9000"]);
        let proxied = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: Some("https://bosco.example/".into()),
        };
        assert_eq!(proxied.allowed_origins(), ["https://bosco.example"]);
        assert!(proxied.secure_cookies());
    }
}
