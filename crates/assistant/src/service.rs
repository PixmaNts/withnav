//! `assistant install-service`: write the systemd user unit and a private environment template.
//!
//! Nothing here runs `systemctl` or touches the owner's running unit: the command only writes
//! `$XDG_CONFIG_HOME/systemd/user/withnav-assistant.service` and, when absent,
//! `$XDG_CONFIG_HOME/withnav-assistant/env` with commented variable names and no values.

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
use crate::telegram;

const UNIT_NAME: &str = "withnav-assistant.service";
const ENV_DIR: &str = "withnav-assistant";
const ENV_FILE: &str = "env";
const BEARER_ENV: &str = "ASSISTANT_TOKEN";

/// Where `install-service` wrote its files.
#[derive(Debug, Serialize)]
pub struct InstallReport {
    pub unit: PathBuf,
    pub env: PathBuf,
    pub env_created: bool,
}

/// Installs the user unit and env template for the home whose configuration lives in `dirs`.
pub fn install(
    home: &Path,
    dirs: &AssistantDirs,
    listen: SocketAddr,
    force: bool,
) -> anyhow::Result<InstallReport> {
    let (config_home, canonical_home) = ensure_config_home()?;
    let unit_relative = Path::new("systemd").join("user");
    let env_relative = Path::new(ENV_DIR);
    check_contained_components(&config_home, &unit_relative)?;
    check_contained_components(&config_home, env_relative)?;

    let unit_path = config_home.join(&unit_relative).join(UNIT_NAME);
    let env_dir = config_home.join(env_relative);
    let env_path = env_dir.join(ENV_FILE);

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

    let binary =
        std::path::absolute(std::env::current_exe().context("resolve the assistant binary path")?)?;
    let home = std::path::absolute(home)?;
    let unit = render_unit(&binary, &home, &env_path, listen);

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
    Ok(InstallReport {
        unit: unit_path,
        env: env_path,
        env_created,
    })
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

fn render_unit(binary: &Path, home: &Path, env_path: &Path, listen: SocketAddr) -> String {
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
    let _ = writeln!(
        unit,
        "ExecStart={binary} --home {home_argument} serve --listen {listen}"
    );
    let _ = writeln!(unit, "EnvironmentFile={env_setting}");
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

fn provider_env_names(config_dir: &Path) -> BTreeSet<String> {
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
