//! A host whose owner turned authentication off (docs/adr/0044-no-authentication-option.md): the
//! names it still answers to, and the warning every start, `health` and `restore` print.
//!
//! Without a session, only the browser's own rules stand between another website and the owner's
//! data. A website can make its name lead to a private address: the browser then takes this host
//! for a part of that website and lets it read every answer. Only the `Host` header tells the two
//! apart, so a request under any other name than this host's own is refused, whatever it asks for.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use assistant_api::web::Diagnostic;
use axum::extract::{Request, State};
use axum::http::uri::{Authority, Uri};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;

use super::{HostConfig, HostState, problem, sign_in};
use crate::dirs::SETTINGS_FILE;
use crate::settings::AUTHENTICATION;

/// The flag of `serve` that turns authentication off for one run.
pub const FLAG: &str = "--dangerously-disable-authentication";

/// One address this host is reached at.
struct Name {
    host: String,
    port: u16,
    /// The port a browser leaves out.
    usual_port: u16,
}

/// Every address this host answers to while authentication is off.
pub(super) struct OwnNames(Vec<Name>);

impl OwnNames {
    pub(super) fn of(config: &HostConfig) -> Result<Self, &'static str> {
        let listening = |ip: IpAddr| Name {
            host: match ip {
                IpAddr::V4(ip) => ip.to_string(),
                IpAddr::V6(ip) => format!("[{ip}]"),
            },
            port: config.listen.port(),
            usual_port: 80,
        };
        let ip = config.listen.ip();
        let mut names = vec![listening(ip)];
        if ip.is_loopback() {
            names.push(Name {
                host: "localhost".to_owned(),
                ..listening(ip)
            });
        }
        if ip.is_unspecified() {
            // Where the updater asks a host on every interface whether the new release works: a
            // refusal would undo every update. No website can put an address in place of its name.
            names.push(listening(match ip {
                IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
            }));
        }
        if let Some(origin) = &config.public_origin {
            let uri: Uri = origin
                .parse()
                .map_err(|_| "the public origin is not an address")?;
            let host = uri.host().ok_or("the public origin names no host")?;
            let usual_port = if uri.scheme_str() == Some("https") {
                443
            } else {
                80
            };
            names.push(Name {
                host: host.to_ascii_lowercase(),
                port: uri.port_u16().unwrap_or(usual_port),
                usual_port,
            });
        }
        Ok(Self(names))
    }

    fn include(&self, asked: &Authority) -> bool {
        !asked.as_str().contains('@')
            && self.0.iter().any(|name| {
                name.host.eq_ignore_ascii_case(asked.host())
                    && name.port == asked.port_u16().unwrap_or(name.usual_port)
            })
    }

    /// Whether `request` names this host, and nothing else, in its one `Host` header and in its
    /// target when that carries a name too.
    fn asked_by(&self, request: &Request) -> bool {
        let mut hosts = request.headers().get_all(header::HOST).iter();
        let header = match (hosts.next(), hosts.next()) {
            (Some(host), None) => host
                .to_str()
                .ok()
                .and_then(|host| host.parse::<Authority>().ok())
                .is_some_and(|host| self.include(&host)),
            // HTTP/2 names the host in the target alone.
            (None, _) => request.uri().authority().is_some(),
            _ => false,
        };
        header
            && request
                .uri()
                .authority()
                .is_none_or(|target| self.include(target))
    }
}

/// Refuses a request under another name while authentication is off, before any route is looked for.
pub(super) async fn own_names_only(
    State(state): State<HostState>,
    request: Request,
    next: Next,
) -> Response {
    match &state.open_as {
        Some(names) if !names.asked_by(&request) => problem::problem(
            StatusCode::FORBIDDEN,
            "host",
            vec![Diagnostic {
                code: "host".to_owned(),
                path: String::new(),
                step_id: None,
                message: "authentication is off, so only the address of --listen and the one of \
                          --public-origin are served"
                    .to_owned(),
            }],
        ),
        _ => next.run(request).await,
    }
}

/// `409 authentication_off`: there is no session to list, open or end, and what is kept for the day
/// authentication is back is not to be touched meanwhile.
pub(super) fn no_session() -> Response {
    problem::problem(StatusCode::CONFLICT, "authentication_off", vec![])
}

/// What to print, over several lines, whenever authentication is off for the home configured in
/// `config_dir`; `served` is where it is reached, when that is known.
pub fn warning(served: Option<&HostConfig>, config_dir: &Path) -> String {
    let rule = "*".repeat(80);
    let file = config_dir.join(SETTINGS_FILE);
    let exposed = served.is_some_and(may_be_public);
    let title = if exposed {
        "DANGER: AUTHENTICATION IS OFF AT AN ADDRESS THAT MAY BE PUBLIC"
    } else {
        "WARNING: AUTHENTICATION IS OFF"
    };
    let who = match served {
        Some(config) => format!(
            "Whoever can reach {} controls this assistant, its tools, its files and its secrets.",
            address(config)
        ),
        None => "Whoever can reach this assistant controls it, its tools, its files and its \
                 secrets."
            .to_owned(),
    };
    let internet = if exposed {
        "This address is neither this machine nor a private network: the whole Internet may reach \
         it.\nStop now, unless something in front of it already asks for a login.\n"
    } else {
        ""
    };
    format!(
        "{rule}\n{title}\n{who}\n{internet}No link and no password is asked for.\n\
         To turn it back on, remove \"{AUTHENTICATION}\" from {}, drop {FLAG} if you pass it, and \
         start again.\n{rule}",
        file.display()
    )
}

/// Where `config` is reached: the public address first when there is one.
pub(super) fn address(config: &HostConfig) -> String {
    match &config.public_origin {
        Some(public) => format!("{public} (or http://{})", config.listen),
        None => format!("http://{}", config.listen),
    }
}

/// Whether one of the addresses of `config` is neither this machine nor on a private network. A
/// listener on every interface counts: nothing says which networks those are.
fn may_be_public(config: &HostConfig) -> bool {
    let public_name = config.public_origin.as_ref().is_some_and(|origin| {
        origin
            .parse::<Uri>()
            .ok()
            .and_then(|uri| uri.host().map(sign_in::private_host))
            != Some(true)
    });
    public_name || !sign_in::private_host(&config.listen.ip().to_string())
}
