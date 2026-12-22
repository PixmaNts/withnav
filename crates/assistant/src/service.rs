//! `assistant install-service`: write the systemd user unit and a private environment template.
//!
//! Nothing here runs `systemctl` or touches the owner's running unit: the command only writes
//! `$XDG_CONFIG_HOME/systemd/user/withnav-assistant.service`, creates the private credentials
//! folder `$XDG_CONFIG_HOME/withnav-assistant/credentials` and, when absent, the environment file
//! `$XDG_CONFIG_HOME/withnav-assistant/env` with commented variable names and no values. Every
//! sealed `.cred` file already in the credentials folder is wired into the unit with
//! `LoadCredentialEncrypted=`; nothing is sealed here.
//!
//! The unit starts the binary through the home's stable launch pointer `<home>/bin/current`, a
//! symlink to the folder of the release to run: the updater installs a release beside the others
//! and switches that pointer, so the unit never has to be rewritten for an update. The first
//! install points it at the folder of the binary running the command.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Serialize;

use crate::backup::{set_dir_mode, set_file_mode};
use crate::dirs::{AssistantDirs, create_private};
use crate::public_access::{PublicAccess, parse_origin};
use crate::telegram;

/// The systemd user unit `install-service` writes and the updater restarts.
pub const UNIT_NAME: &str = "withnav-assistant.service";
const ENV_DIR: &str = "withnav-assistant";
const ENV_FILE: &str = "env";
const CREDENTIALS_DIR: &str = "credentials";
const BEARER_ENV: &str = "ASSISTANT_TOKEN";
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
/// `access` holds the public address and the trusted proxies the unit gives to `serve`: what it
/// leaves out is kept from the unit being replaced, and `None` writes neither.
pub fn install(
    home: &Path,
    dirs: &AssistantDirs,
    listen: SocketAddr,
    access: Option<PublicAccess>,
    force: bool,
) -> anyhow::Result<InstallReport> {
    let (config_home, canonical_home) = ensure_config_home()?;
    let unit_relative = Path::new("systemd").join("user");
    let env_relative = Path::new(ENV_DIR);
    let credentials_relative = Path::new(ENV_DIR).join(CREDENTIALS_DIR);
    check_contained_components(&config_home, &unit_relative)?;
    check_contained_components(&config_home, env_relative)?;
    check_contained_components(&config_home, &credentials_relative)?;

    let unit_path = config_home.join(&unit_relative).join(UNIT_NAME);
    let env_dir = config_home.join(env_relative);
    let env_path = env_dir.join(ENV_FILE);
    let credentials_dir = config_home.join(&credentials_relative);

    match fs::symlink_metadata(&unit_path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                bail!(
                    "unit {} exists and is not a regular file",
                    unit_path.display()
                );
            }
            if !force {
                bail!(
                    "unit {} already exists; pass --force to replace it",
                    unit_path.display()
                );
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("check unit {}", unit_path.display()));
        }
    }
    let env_existed = match fs::symlink_metadata(&env_path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                bail!(
                    "env {} exists and is not a regular file",
                    env_path.display()
                );
            }
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(error).with_context(|| format!("check env file {}", env_path.display()));
        }
    };

    let access = match access {
        Some(access) => with_unit_options(access, &unit_path)?,
        None => PublicAccess::default(),
    };

    let home = std::path::absolute(home)?;
    ensure_launch_pointer(&home)?;
    let credential_names = credential_names(&dirs.config_dir);
    let unit = render_unit(
        &pointer_binary(&home),
        &home,
        &env_path,
        listen,
        &access,
        &credentials_dir,
        &credential_names,
    );

    ensure_contained_dir(&config_home, &canonical_home, &unit_relative)?;
    write_unit(&unit_path, unit.as_bytes())?;

    let env_created = if env_existed {
        false
    } else {
        let env_dir = ensure_contained_dir(&config_home, &canonical_home, env_relative)?;
        set_dir_mode(&env_dir, 0o700)?;
        write_new_private(&env_path, env_template(&dirs.config_dir).as_bytes())?;
        true
    };
    let credentials_dir =
        ensure_contained_dir(&config_home, &canonical_home, &credentials_relative)?;
    set_dir_mode(&credentials_dir, 0o700)?;
    let missing: Vec<&String> = credential_names
        .iter()
        .filter(|name| !is_regular_file(&credentials_dir.join(format!("{name}.cred"))))
        .collect();
    let vault_key = config_home.join(ENV_DIR).join("vault.key");
    let seal_commands = missing
        .iter()
        .flat_map(|name| seal_commands(name.as_str(), &credentials_dir, &vault_key))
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
pub fn launch_pointer(home: &Path) -> PathBuf {
    home.join("bin").join("current")
}

/// The binary the unit starts: `assistant` in the folder [`launch_pointer`] names.
pub fn pointer_binary(home: &Path) -> PathBuf {
    launch_pointer(home).join("assistant")
}

/// The user unit's path under `$XDG_CONFIG_HOME` (or `~/.config`).
///
/// # Errors
/// No configuration home can be resolved.
pub fn unit_path() -> anyhow::Result<PathBuf> {
    Ok(config_home()?.join("systemd").join("user").join(UNIT_NAME))
}

/// Whether `unit` (the unit file's text) starts this home's `serve` through its launch pointer,
/// and the pointer exists. A unit written before the pointer existed starts a fixed binary path:
/// switching the pointer would not change what it runs, so an update would restart the old
/// release and report it unhealthy.
pub fn unit_uses_pointer(home: &Path, unit: &str) -> bool {
    let expected = format!(
        "ExecStart={} --home {} serve ",
        systemd_argument(&pointer_binary(home).to_string_lossy(), true),
        systemd_argument(&home.to_string_lossy(), true)
    );
    let pointer_is_link = fs::symlink_metadata(launch_pointer(home))
        .is_ok_and(|metadata| metadata.file_type().is_symlink());
    pointer_is_link && unit.lines().any(|line| line.starts_with(&expected))
}

/// Creates `<home>/bin/current` pointing at the folder of the running binary, unless a pointer
/// already exists: the updater owns it from then on, and replacing it here would silently move the
/// service back to whatever binary ran `install-service`.
fn ensure_launch_pointer(home: &Path) -> anyhow::Result<()> {
    let pointer = launch_pointer(home);
    match fs::symlink_metadata(&pointer) {
        Ok(metadata) if metadata.file_type().is_symlink() => return Ok(()),
        Ok(_) => bail!(
            "{} exists and is not a symlink; move it aside so the launch pointer can be created",
            pointer.display()
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("check {}", pointer.display()));
        }
    }
    let binary =
        fs::canonicalize(std::env::current_exe().context("resolve the assistant binary path")?)
            .context("resolve the assistant binary path")?;
    let folder = binary
        .parent()
        .ok_or_else(|| anyhow::anyhow!("{} has no folder", binary.display()))?;
    let bin = home.join("bin");
    match fs::symlink_metadata(&bin) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            bail!("{} exists and is not a directory", bin.display());
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => create_private(&bin)?,
        Err(error) => return Err(error).with_context(|| format!("check {}", bin.display())),
    }
    link_pointer(folder, &pointer)
        .with_context(|| format!("create the launch pointer {}", pointer.display()))
}

#[cfg(unix)]
fn link_pointer(folder: &Path, pointer: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(folder, pointer)
}

/// The launch pointer is a symlink the systemd unit follows; the assistant is installed as a
/// service on Linux only, so any other platform refuses instead of faking one.
#[cfg(not(unix))]
fn link_pointer(_folder: &Path, _pointer: &Path) -> io::Result<()> {
    Err(io::Error::other("the launch pointer needs a Unix symlink"))
}

/// Every credential the service reads, in unit order.
fn credential_names(config_dir: &Path) -> Vec<String> {
    let mut names = vec![
        crate::vault::CREDENTIAL_NAME.to_owned(),
        crate::credentials::HOST_TOKEN_CREDENTIAL.to_owned(),
    ];
    for name in provider_env_names(config_dir) {
        if name != crate::credentials::HOST_TOKEN_CREDENTIAL
            && name != crate::credentials::TELEGRAM_BOT_TOKEN_CREDENTIAL
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    names.push(crate::credentials::TELEGRAM_BOT_TOKEN_CREDENTIAL.to_owned());
    names
}

/// `access`, each setting it leaves out taken from the `serve` command of the unit at `path`.
fn with_unit_options(mut access: PublicAccess, path: &Path) -> anyhow::Result<PublicAccess> {
    let text = match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(access),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let advice = |option: &'static str| {
        move |reason: String| {
            anyhow::anyhow!(
                "the existing unit has a wrong {option}: {reason}; give the right one, or \
                 --from-settings to write neither option"
            )
        }
    };
    if access.public_origin.is_none() {
        access.public_origin = unit_option(&text, PUBLIC_ORIGIN)
            .last()
            .map(|origin| parse_origin(origin))
            .transpose()
            .map_err(advice(PUBLIC_ORIGIN))?;
    }
    if access.trusted_proxies.is_empty() {
        access.trusted_proxies = unit_option(&text, TRUSTED_PROXY)
            .iter()
            .map(|proxy| proxy.parse())
            .collect::<Result<_, _>>()
            .map_err(advice(TRUSTED_PROXY))?;
    }
    Ok(access)
}

/// Every value of `option` on the unit's last `ExecStart=` line, given apart or after `=`.
fn unit_option(unit: &str, option: &str) -> Vec<String> {
    let unit = unit.replace("\\\n", " ");
    let Some(command) = unit
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("ExecStart="))
        .next_back()
    else {
        return Vec::new();
    };
    let words = systemd_words(command);
    let mut values = Vec::new();
    for (at, word) in words.iter().enumerate() {
        match word.strip_prefix(option) {
            Some("") => values.extend(words.get(at + 1).cloned()),
            Some(rest) => values.extend(rest.strip_prefix('=').map(str::to_owned)),
            None => {}
        }
    }
    values
}

/// The words of a unit's command line, the reverse of [`systemd_argument`].
fn systemd_words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut characters = command.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' => word.get_or_insert_default().extend(characters.next()),
            '"' | '\'' if quote.is_none() => {
                quote = Some(character);
                word.get_or_insert_default();
            }
            _ if quote == Some(character) => quote = None,
            _ if quote.is_none() && character.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(character),
        }
    }
    words.extend(word);
    words
        .iter()
        .map(|word| word.replace("%%", "%").replace("$$", "$"))
        .collect()
}

fn is_regular_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
        .unwrap_or(false)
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
                "  # once `assistant vault status` under the service reports unlocked, delete the plaintext key: rm {}",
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

fn ensure_config_home() -> anyhow::Result<(PathBuf, PathBuf)> {
    let config_home = config_home()?;
    match fs::symlink_metadata(&config_home) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                bail!("XDG_CONFIG_HOME {} is a symlink", config_home.display());
            }
            if !metadata.is_dir() {
                bail!(
                    "XDG_CONFIG_HOME {} is not a directory",
                    config_home.display()
                );
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            create_private(&config_home)?;
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("check XDG_CONFIG_HOME {}", config_home.display()));
        }
    }
    let canonical = fs::canonicalize(&config_home)
        .with_context(|| format!("canonicalize {}", config_home.display()))?;
    Ok((config_home, canonical))
}

fn check_contained_components(base: &Path, relative: &Path) -> anyhow::Result<()> {
    let mut current = base.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            bail!("unsafe config path component in {}", relative.display());
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    bail!(
                        "{} is a symlink; refusing to write outside {}",
                        current.display(),
                        base.display()
                    );
                }
                if !metadata.is_dir() {
                    bail!("{} exists and is not a directory", current.display());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => {
                return Err(error).with_context(|| format!("check {}", current.display()));
            }
        }
    }
    Ok(())
}

fn ensure_contained_dir(
    base: &Path,
    canonical_base: &Path,
    relative: &Path,
) -> anyhow::Result<PathBuf> {
    let mut current = base.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            bail!("unsafe config path component in {}", relative.display());
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    bail!(
                        "{} is a symlink; refusing to write outside {}",
                        current.display(),
                        base.display()
                    );
                }
                if !metadata.is_dir() {
                    bail!("{} exists and is not a directory", current.display());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                create_private(&current)?;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("check {}", current.display()));
            }
        }
        let canonical = fs::canonicalize(&current)
            .with_context(|| format!("canonicalize {}", current.display()))?;
        if !canonical.starts_with(canonical_base) {
            bail!("{} resolves outside {}", current.display(), base.display());
        }
    }
    Ok(current)
}

fn config_home() -> anyhow::Result<PathBuf> {
    if let Some(value) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return Ok(path);
        }
    }
    let base = directories::BaseDirs::new().ok_or_else(|| {
        anyhow::anyhow!("cannot resolve the home directory; set XDG_CONFIG_HOME or HOME")
    })?;
    Ok(base.home_dir().join(".config"))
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
    let _ = writeln!(unit, "Description=WithNav Assistant ({home_display})");
    let _ = writeln!(unit, "After=network-online.target");
    let _ = writeln!(unit);
    let _ = writeln!(unit, "[Service]");
    let _ = writeln!(unit, "Type=simple");
    let _ = write!(
        unit,
        "ExecStart={binary} --home {home_argument} serve --listen {listen}"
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
        if !is_regular_file(&file) {
            continue;
        }
        let argument = systemd_argument(&format!("{name}:{}", file.to_string_lossy()), false);
        let _ = writeln!(unit, "LoadCredentialEncrypted={argument}");
    }
    let _ = writeln!(unit, "Restart=on-failure");
    let _ = writeln!(unit, "RestartSec=5");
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
    let mut names = vec![BEARER_ENV.to_owned()];
    for name in provider_env_names(config_dir) {
        if name != BEARER_ENV && name != telegram::TOKEN_ENV && !names.contains(&name) {
            names.push(name);
        }
    }
    names.push(telegram::TOKEN_ENV.to_owned());
    let mut env = String::new();
    for name in names {
        let _ = writeln!(env, "# {name}=");
    }
    env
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

fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn write_unit(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644);
    }
    let mut file = options
        .open(path)
        .with_context(|| format!("write unit {}", path.display()))?;
    file.write_all(bytes)
        .with_context(|| format!("write unit {}", path.display()))?;
    file.sync_all()?;
    Ok(())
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
    set_file_mode(path, 0o600)?;
    Ok(())
}
