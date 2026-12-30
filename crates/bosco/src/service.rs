//! `bosco install-service`: write the systemd user unit and a private environment template.
//!
//! Nothing here runs `systemctl` or touches the owner's running unit: the command only writes
//! `$XDG_CONFIG_HOME/systemd/user/bosco.service`, creates the private credentials
//! folder `$XDG_CONFIG_HOME/bosco/credentials` and, when absent, the environment file
//! `$XDG_CONFIG_HOME/bosco/env` with commented variable names and no values. Every
//! sealed `.cred` file already in the credentials folder is wired into the unit with
//! `LoadCredentialEncrypted=`; nothing is sealed here. A unit is replaced only when every line
//! in it is one this command writes, and its `serve` options are kept.
//!
//! The unit starts the binary through the home's stable launch pointer `<home>/bin/current`, a
//! symlink to the folder of the release to run: a release unpacked beside the others is put in
//! service by switching that pointer, without rewriting the unit. The first install points it at
//! the folder of the binary running the command.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Serialize;

use crate::backup::set_dir_mode;
use crate::dirs::{BoscoDirs, create_private};
use crate::public_access::{Network, PublicAccess, parse_origin};
use crate::telegram;

/// The systemd user unit `install-service` writes.
const UNIT_NAME: &str = "bosco.service";
const ENV_DIR: &str = crate::dirs::APP_NAME;
pub(crate) const ENV_FILE: &str = "env";
pub(crate) const CREDENTIALS_DIR: &str = "credentials";
/// The owner API's read-only token, when no credential gives it.
pub(crate) const BEARER_ENV: &str = "BOSCO_TOKEN";
/// Where `serve` listens unless told otherwise.
const DEFAULT_LISTEN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8711);
const LISTEN: &str = "--listen";
const PUBLIC_ORIGIN: &str = "--public-origin";
const TRUSTED_PROXY: &str = "--trusted-proxy";

/// Where `install-service` wrote its files.
#[derive(Debug, Serialize)]
pub struct InstallReport {
    pub unit: PathBuf,
    pub env: PathBuf,
    pub env_created: bool,
    pub credentials_dir: PathBuf,
    /// The options the unit gives to `serve`; without one, the setting of the page applies.
    #[serde(skip)]
    pub access: PublicAccess,
    /// Seal commands for credentials that have no `.cred` file yet.
    pub seal_commands: Vec<String>,
    /// Environment variable names set on uncommented lines of the env file; never their values.
    pub uncommented_env_names: Vec<String>,
}

/// Installs the user unit and env template for the home whose configuration lives in `dirs`.
/// `listen`, and `access` with the public address and the trusted proxies, are what the unit gives
/// to `serve`: what they leave out is kept from the unit being replaced, else `serve`'s default.
/// `None` for `access` writes neither of its settings.
pub fn install(
    home: &Path,
    dirs: &BoscoDirs,
    listen: Option<SocketAddr>,
    access: Option<PublicAccess>,
    force: bool,
) -> anyhow::Result<InstallReport> {
    let config_home = directories::BaseDirs::new()
        .context("cannot resolve the home directory; set XDG_CONFIG_HOME or HOME")?
        .config_dir()
        .to_path_buf();
    let unit_dir = config_home.join("systemd").join("user");
    let unit_path = unit_dir.join(UNIT_NAME);
    let env_dir = config_home.join(ENV_DIR);
    let env_path = env_dir.join(ENV_FILE);
    let credentials_dir = env_dir.join(CREDENTIALS_DIR);
    // Without a trailing `/`, so that the same home always writes the same unit.
    let home: PathBuf = std::path::absolute(home)?.components().collect();
    let credential_names = credential_names(&dirs.config_dir);
    let render =
        |home: &Path, listen: Option<SocketAddr>, access: &PublicAccess, credentials: &[String]| {
            render_unit(
                &pointer_binary(home),
                home,
                &env_path,
                listen.unwrap_or(DEFAULT_LISTEN),
                access,
                &credentials_dir,
                credentials,
            )
        };
    // Every line this command may have written: any of its credentials, sealed or not, and the
    // home with the trailing `/` that earlier releases kept.
    let may_have_written = |listen, access: &PublicAccess| {
        render(&home, listen, access, &credential_names)
            + &render(&home.join(""), listen, access, &credential_names)
    };

    let (kept_listen, kept) = replaced_options(&unit_path, force, may_have_written)?;
    let access = access.map_or_else(PublicAccess::default, |given| PublicAccess {
        public_origin: given.public_origin.or(kept.public_origin),
        trusted_proxies: if given.trusted_proxies.is_empty() {
            kept.trusted_proxies
        } else {
            given.trusted_proxies
        },
    });

    ensure_launch_pointer(&home)?;
    let (sealed, unsealed): (Vec<String>, Vec<String>) = credential_names
        .iter()
        .cloned()
        .partition(|name| credentials_dir.join(format!("{name}.cred")).is_file());
    let unit = render(&home, listen.or(kept_listen), &access, &sealed);
    create_private(&unit_dir)?;
    fs::write(&unit_path, unit).with_context(|| format!("write unit {}", unit_path.display()))?;

    create_private(&credentials_dir)?;
    set_dir_mode(&env_dir, 0o700)?;
    set_dir_mode(&credentials_dir, 0o700)?;
    let env_created = !env_path.exists();
    if env_created {
        write_new_private(&env_path, env_template(&dirs.config_dir).as_bytes())?;
    }
    let vault_key = env_dir.join(crate::vault::DEFAULT_KEY_FILE);
    let seal_commands = unsealed
        .iter()
        .flat_map(|name| seal_commands(name, &credentials_dir, &vault_key))
        .collect();
    let uncommented_env_names = uncommented_env_names(&env_path);
    Ok(InstallReport {
        unit: unit_path,
        env: env_path,
        env_created,
        credentials_dir,
        access,
        seal_commands,
        uncommented_env_names,
    })
}

/// The home's stable launch pointer: a symlink to the folder of the release the unit runs.
fn launch_pointer(home: &Path) -> PathBuf {
    home.join("bin").join("current")
}

/// The binary the unit starts: `bosco` in the folder [`launch_pointer`] names.
fn pointer_binary(home: &Path) -> PathBuf {
    launch_pointer(home).join("bosco")
}

/// Creates `<home>/bin/current` pointing at the folder of the running binary, unless a pointer
/// already exists: the owner switches it from then on, and replacing it here would silently move
/// the service back to whatever binary ran `install-service`.
fn ensure_launch_pointer(home: &Path) -> anyhow::Result<()> {
    let pointer = launch_pointer(home);
    if pointer.is_symlink() {
        return Ok(());
    }
    let binary = std::env::current_exe().context("resolve the bosco binary path")?;
    let folder = binary
        .parent()
        .ok_or_else(|| anyhow::anyhow!("{} has no folder", binary.display()))?;
    create_private(&home.join("bin"))?;
    link_pointer(folder, &pointer)
        .with_context(|| format!("create the launch pointer {}", pointer.display()))
}

#[cfg(unix)]
fn link_pointer(folder: &Path, pointer: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(folder, pointer)
}

/// The launch pointer is a symlink the systemd unit follows; Bosco is installed as a
/// service on Linux only, so any other platform refuses instead of faking one.
#[cfg(not(unix))]
fn link_pointer(_folder: &Path, _pointer: &Path) -> io::Result<()> {
    Err(io::Error::other("the launch pointer needs a Unix symlink"))
}

/// Every credential the service reads, in unit order.
fn credential_names(config_dir: &Path) -> Vec<String> {
    // A provider's variable name has no `-`, so it never repeats one of these three.
    let mut names = vec![
        crate::vault::CREDENTIAL_NAME.to_owned(),
        crate::credentials::HOST_TOKEN_CREDENTIAL.to_owned(),
    ];
    names.extend(provider_env_names(config_dir));
    names.push(crate::credentials::TELEGRAM_BOT_TOKEN_CREDENTIAL.to_owned());
    names
}

/// What the unit being replaced gives to `serve`, nothing when there is none. A unit holding a line
/// that is not one of `may_have_written` for those options is refused, forced or not: that line
/// would be lost.
fn replaced_options(
    unit_path: &Path,
    force: bool,
    may_have_written: impl Fn(Option<SocketAddr>, &PublicAccess) -> String,
) -> anyhow::Result<(Option<SocketAddr>, PublicAccess)> {
    let old = match fs::read_to_string(unit_path) {
        Ok(old) => old,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => {
            return Err(error).with_context(|| format!("read {}", unit_path.display()));
        }
    };
    if !force {
        bail!(
            "unit {} already exists; pass --force to replace it",
            unit_path.display()
        );
    }
    let (listen, access) = serve_options(&old);
    let lost = lines_not_in(&old, &may_have_written(listen, &access));
    if !lost.is_empty() {
        bail!(
            "{} is left as it is: replacing it would lose these lines, which this command does \
             not write:\n  {}\nMove that file aside and run this again with the {LISTEN}, \
             {PUBLIC_ORIGIN} and {TRUSTED_PROXY} it must keep. What you add to the service \
             belongs in a drop-in (systemctl --user edit bosco)",
            unit_path.display(),
            lost.join("\n  ")
        );
    }
    Ok((listen, access))
}

/// The `serve` options of the `ExecStart=` line of `unit`, as far as they are in the form written
/// here. What is not read is missing from the unit written from them, so the caller refuses it.
fn serve_options(unit: &str) -> (Option<SocketAddr>, PublicAccess) {
    let (mut listen, mut access) = (None, PublicAccess::default());
    let serve = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart=")?.rsplit_once(" serve "));
    let mut words = serve
        .map_or("", |(_, options)| options)
        .split_ascii_whitespace();
    while let (Some(option), Some(value)) = (words.next(), words.next()) {
        match option {
            LISTEN => listen = value.parse().ok(),
            PUBLIC_ORIGIN => access.public_origin = parse_origin(value).ok(),
            TRUSTED_PROXY => access.trusted_proxies.extend(value.parse::<Network>().ok()),
            _ => {}
        }
    }
    (listen, access)
}

/// The lines of `unit` that `written` does not have.
fn lines_not_in<'a>(unit: &'a str, written: &str) -> Vec<&'a str> {
    unit.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !written.lines().any(|kept| kept == *line))
        .collect()
}

/// The commands that seal one missing credential, naming the credential and its output file
/// (never a value). The vault key is sealed from its plaintext key file and the file deleted
/// only after the service reports the vault unlocked.
fn seal_commands(name: &str, credentials_dir: &Path, vault_key: &Path) -> Vec<String> {
    let output = credentials_dir.join(format!("{name}.cred"));
    if name == crate::vault::CREDENTIAL_NAME {
        vec![
            format!(
                "umask 077; systemd-creds encrypt --user --name={name} {} {}",
                shell_path(vault_key),
                shell_path(&output)
            ),
            format!(
                "  # once `bosco vault status` under the service reports unlocked, delete the plaintext key: rm {}",
                shell_path(vault_key)
            ),
        ]
    } else {
        vec![format!(
            "umask 077; read -rs v; printf '%s' \"$v\" | systemd-creds encrypt --user --name={name} - {}; unset v",
            shell_path(&output)
        )]
    }
}

/// A path as a single shell word, quoted only when it holds anything but safe characters.
fn shell_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+'))
    {
        return text.into_owned();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The variable names set on uncommented lines of the env file, never their values.
fn uncommented_env_names(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(name, _)| name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn render_unit(
    binary: &Path,
    home: &Path,
    env_path: &Path,
    listen: SocketAddr,
    access: &PublicAccess,
    credentials_dir: &Path,
    credential_names: &[String],
) -> String {
    let home_display = home.to_string_lossy().replace('%', "%%");
    let binary = systemd_argument(&binary.to_string_lossy(), true);
    let home_argument = systemd_argument(&home.to_string_lossy(), true);
    let env_setting = systemd_argument(&env_path.to_string_lossy(), false);
    let mut unit = String::new();
    let _ = writeln!(unit, "[Unit]");
    let _ = writeln!(unit, "Description=Bosco ({home_display})");
    let _ = writeln!(unit, "After=network-online.target");
    let _ = writeln!(unit);
    let _ = writeln!(unit, "[Service]");
    let _ = writeln!(unit, "Type=simple");
    let _ = write!(
        unit,
        "ExecStart={binary} --home {home_argument} serve {LISTEN} {listen}"
    );
    // Neither value can hold a character systemd reads: an origin is ASCII without blanks.
    if let Some(origin) = &access.public_origin {
        let _ = write!(unit, " {PUBLIC_ORIGIN} {}", systemd_argument(origin, true));
    }
    for proxy in &access.trusted_proxies {
        let _ = write!(unit, " {TRUSTED_PROXY} {proxy}");
    }
    let _ = writeln!(unit);
    let _ = writeln!(unit, "EnvironmentFile={env_setting}");
    for name in credential_names {
        let file = credentials_dir.join(format!("{name}.cred"));
        let argument = systemd_argument(&format!("{name}:{}", file.to_string_lossy()), false);
        let _ = writeln!(unit, "LoadCredentialEncrypted={argument}");
    }
    let _ = writeln!(unit, "Restart=on-failure");
    let _ = writeln!(unit, "RestartSec=5");
    // A cause that lasts (a full disk) would write its lines every five seconds: the wait grows to
    // five minutes in six restarts.
    let _ = writeln!(unit, "RestartSteps=6");
    let _ = writeln!(unit, "RestartMaxDelaySec=5min");
    let _ = writeln!(unit);
    let _ = writeln!(unit, "[Install]");
    let _ = writeln!(unit, "WantedBy=default.target");
    unit
}

/// One systemd argument: quoted with `"` when it holds whitespace, quotes or a backslash;
/// `%` is doubled and command-line `$` is doubled so systemd expands neither.
fn systemd_argument(value: &str, escape_dollars: bool) -> String {
    let mut value = value
        .replace('%', "%%")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    if escape_dollars {
        value = value.replace('$', "$$");
    }
    if value
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\'))
    {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value
    }
}

fn env_template(config_dir: &Path) -> String {
    let mut providers = provider_env_names(config_dir);
    providers.remove(BEARER_ENV);
    providers.remove(telegram::TOKEN_ENV);
    std::iter::once(BEARER_ENV)
        .chain(providers.iter().map(String::as_str))
        .chain([telegram::TOKEN_ENV])
        .map(|name| format!("# {name}=\n"))
        .collect()
}

/// The environment variable names the configured providers read their keys from.
pub fn provider_env_names(config_dir: &Path) -> BTreeSet<String> {
    let Ok(bytes) = fs::read(config_dir.join("models.json")) else {
        return BTreeSet::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return BTreeSet::new();
    };
    value
        .get("providers")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|providers| providers.values())
        .filter_map(|provider| {
            provider
                .get("api_key_env")
                .and_then(serde_json::Value::as_str)
        })
        .filter(|name| valid_env_name(name))
        .map(str::to_owned)
        .collect()
}

pub(crate) fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn write_new_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .with_context(|| format!("create env file {}", path.display()))?;
    file.write_all(bytes)
        .with_context(|| format!("write env file {}", path.display()))?;
    file.sync_all()?;
    Ok(())
}
