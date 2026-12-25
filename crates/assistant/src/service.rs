//! `bosco install-service`: write the systemd user unit and a private environment template.
//!
//! Nothing here runs `systemctl` or touches the owner's running unit: the command only writes
//! `$XDG_CONFIG_HOME/systemd/user/bosco.service`, creates the private credentials
//! folder `$XDG_CONFIG_HOME/bosco/credentials` and, when absent, the environment file
//! `$XDG_CONFIG_HOME/bosco/env` with commented variable names and no values. Every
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
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Serialize;

use crate::backup::{set_dir_mode, set_file_mode};
use crate::dirs::{AssistantDirs, create_private};
use crate::public_access::{PublicAccess, parse_origin};
use crate::telegram;

/// The systemd user unit `install-service` writes and the updater restarts.
pub const UNIT_NAME: &str = "bosco.service";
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
    dirs: &AssistantDirs,
    listen: Option<SocketAddr>,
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

    let ServeOptions { listen, access } = with_unit_options(listen, access, &unit_path)?;
    let listen = listen.unwrap_or(DEFAULT_LISTEN);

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
    let vault_key = config_home
        .join(ENV_DIR)
        .join(crate::vault::DEFAULT_KEY_FILE);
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

/// The binary the unit starts: `bosco` in the folder [`launch_pointer`] names.
pub fn pointer_binary(home: &Path) -> PathBuf {
    launch_pointer(home).join("bosco")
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
        fs::canonicalize(std::env::current_exe().context("resolve the bosco binary path")?)
            .context("resolve the bosco binary path")?;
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

/// What the unit gives to `serve`.
#[derive(Debug, Default)]
struct ServeOptions {
    listen: Option<SocketAddr>,
    access: PublicAccess,
}

/// `listen` and `access` as given, each setting left out taken from the `serve` command of the
/// unit at `path`; without `access`, both of its settings are left empty. The unit is replaced, so
/// what it holds must be known for certain: a public address dropped or altered locks the owner out.
fn with_unit_options(
    listen: Option<SocketAddr>,
    access: Option<PublicAccess>,
    path: &Path,
) -> anyhow::Result<ServeOptions> {
    let from_settings = access.is_none();
    let mut options = ServeOptions {
        listen,
        access: access.unwrap_or_default(),
    };
    let missing_origin = !from_settings && options.access.public_origin.is_none();
    let missing_proxies = !from_settings && options.access.trusted_proxies.is_empty();
    if options.listen.is_some() && !missing_origin && !missing_proxies {
        return Ok(options);
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(options),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let text = String::from_utf8_lossy(&bytes);
    let commands = exec_starts(&text);
    let keep = || -> Result<ServeOptions, String> {
        let command = match commands.as_slice() {
            [] => return Ok(ServeOptions::default()),
            [command] => command,
            _ => return Err("it has several ExecStart= lines".to_owned()),
        };
        let given = serve_words(&exec_words(command)?)?;
        let once = |option: &str| match given.values(option).as_slice() {
            [] => Ok(None),
            [value] => known(option, value).map(Some),
            _ => Err(format!("{option} is given more than once")),
        };
        let mut kept = ServeOptions::default();
        if options.listen.is_none() {
            kept.listen = once(LISTEN)?
                .map(|text| text.parse().map_err(|error| format!("{LISTEN}: {error}")))
                .transpose()?;
        }
        if missing_origin {
            kept.access.public_origin = once(PUBLIC_ORIGIN)?
                .map(|text| {
                    parse_origin(&text).map_err(|error| format!("{PUBLIC_ORIGIN}: {error}"))
                })
                .transpose()?;
        }
        if missing_proxies {
            for value in given.values(TRUSTED_PROXY) {
                let proxy = known(TRUSTED_PROXY, value)?
                    .parse()
                    .map_err(|error| format!("{TRUSTED_PROXY}: {error}"))?;
                kept.access.trusted_proxies.push(proxy);
            }
        }
        Ok(kept)
    };
    let kept = keep().map_err(|reason| {
        anyhow::anyhow!(
            "{} is left as it is: what it gives to serve cannot be kept for certain ({reason}). \
             Its command is:\n  {}\nRun this again with the options it must keep: {LISTEN} \
             <address>, {PUBLIC_ORIGIN} <address> and {TRUSTED_PROXY} <address or CIDR>, or \
             --from-settings in place of the last two; or move that file aside first",
            path.display(),
            commands.join("\n  ")
        )
    })?;
    options.listen = options.listen.or(kept.listen);
    if missing_origin {
        options.access.public_origin = kept.access.public_origin;
    }
    if missing_proxies {
        options.access.trusted_proxies = kept.access.trusted_proxies;
    }
    Ok(options)
}

/// The values of the `ExecStart=` settings in force, as systemd.syntax(7) reads the file: a line
/// ending in one backslash goes on, comments aside, and an empty value forgets the ones before.
fn exec_starts(unit: &str) -> Vec<String> {
    let unit = unit
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut settings = Vec::new();
    let mut unfinished = String::new();
    for line in unit.lines() {
        let line = line.trim_start();
        if line.starts_with(['#', ';']) {
            continue;
        }
        unfinished.push_str(line);
        let backslashes = unfinished.bytes().rev().take_while(|b| *b == b'\\').count();
        if backslashes % 2 == 1 {
            unfinished.pop();
            unfinished.push(' ');
        } else {
            settings.push(std::mem::take(&mut unfinished));
        }
    }
    settings.push(unfinished);
    let mut in_service = false;
    let mut commands = Vec::new();
    for setting in settings {
        let setting = setting.trim();
        if setting.starts_with('[') {
            in_service = setting == "[Service]";
        } else if in_service
            && let Some((key, value)) = setting.split_once('=')
            && key.trim_end() == "ExecStart"
        {
            match value.trim_start() {
                "" => commands.clear(),
                command => commands.push(command.to_owned()),
            }
        }
    }
    commands
}

/// One word of a command line; `None` when what systemd makes of it depends on something else than
/// the unit: a specifier (`%h`) or a variable of the environment (`${NAME}`).
type Word = Option<String>;

/// The words of an `ExecStart=` value, unquoted and unescaped as systemd does, without the name
/// `@` gives to the program. An error says why they cannot be known.
fn exec_words(command: &str) -> Result<Vec<Word>, String> {
    let program = command.trim_start_matches(['-', '@', ':', '+', '!', '|']);
    let prefixes = &command[..command.len() - program.len()];
    if prefixes.contains('|') {
        return Err("a shell runs it".to_owned());
    }
    let mut words = Vec::new();
    let mut rest = program.chars();
    while let Some(raw) = next_word(&mut rest)? {
        if raw == ";" {
            return Err("it runs several commands".to_owned());
        }
        // `$NAME` alone becomes as many words as the variable holds, options included.
        if raw
            .strip_prefix('$')
            .is_some_and(|name| !name.starts_with(['$', '{']))
        {
            return Err(format!("{raw} depends on the environment"));
        }
        let literal = raw.replace("%%", "").replace("$$", "");
        words.push(
            (!literal.contains('%') && !literal.contains("${"))
                .then(|| raw.replace("%%", "%").replace("$$", "$")),
        );
    }
    if prefixes.contains('@') && words.len() > 1 {
        words.remove(1);
    }
    Ok(words)
}

/// The next word of `rest`, without its quotes and with its escapes read.
fn next_word(rest: &mut std::str::Chars<'_>) -> Result<Option<String>, String> {
    // Bytes, because `\xHH` and `\NNN` name one byte, which may be a part of a character.
    let mut word: Option<Vec<u8>> = None;
    let mut quote = None;
    while let Some(character) = rest.next() {
        match character {
            '\\' => {
                let escaped = unescape(rest)?;
                word.get_or_insert_default().extend(escaped);
            }
            '"' | '\'' if quote.is_none() => {
                quote = Some(character);
                word.get_or_insert_default();
            }
            _ if quote == Some(character) => quote = None,
            _ if quote.is_none() && character.is_ascii_whitespace() => {
                if word.is_some() {
                    break;
                }
            }
            _ => {
                let mut buffer = [0; 4];
                word.get_or_insert_default()
                    .extend(character.encode_utf8(&mut buffer).bytes());
            }
        }
    }
    if quote.is_some() {
        return Err("a quote is not closed".to_owned());
    }
    word.map(String::from_utf8)
        .transpose()
        .map_err(|_| "a word is not UTF-8".to_owned())
}

/// What the escape after a backslash stands for: those of systemd.syntax(7).
fn unescape(rest: &mut std::str::Chars<'_>) -> Result<Vec<u8>, String> {
    let kind = rest.next().ok_or("it ends with a backslash")?;
    let wrong = || format!("the escape \\{kind} is not one of systemd's");
    let mut number = |digits: String, count: usize, radix| {
        let digits: String = digits.chars().chain(rest.by_ref().take(count)).collect();
        u32::from_str_radix(&digits, radix)
            .ok()
            .filter(|value| *value != 0 && !digits.starts_with('+'))
            .ok_or_else(wrong)
    };
    let byte = |value| {
        u8::try_from(value)
            .map(|byte| vec![byte])
            .map_err(|_| wrong())
    };
    let character = |value| {
        char::from_u32(value)
            .map(|character| character.to_string().into_bytes())
            .ok_or_else(wrong)
    };
    match kind {
        'a' => Ok(vec![0x07]),
        'b' => Ok(vec![0x08]),
        'f' => Ok(vec![0x0c]),
        'n' => Ok(vec![b'\n']),
        'r' => Ok(vec![b'\r']),
        't' => Ok(vec![b'\t']),
        'v' => Ok(vec![0x0b]),
        's' => Ok(vec![b' ']),
        '\\' | '"' | '\'' => Ok(vec![kind as u8]),
        'x' => byte(number(String::new(), 2, 16)?),
        'u' => character(number(String::new(), 4, 16)?),
        'U' => character(number(String::new(), 8, 16)?),
        '0'..='7' => byte(number(kind.to_string(), 2, 8)?),
        _ => Err(wrong()),
    }
}

/// The options of a `serve` command, in order.
struct Given(Vec<(&'static str, Word)>);

impl Given {
    fn values(&self, option: &str) -> Vec<&Word> {
        self.0
            .iter()
            .filter(|(name, _)| *name == option)
            .map(|(_, value)| value)
            .collect()
    }
}

/// The options `words` give to `serve`. Any word that is not one of those known here is an error:
/// it would be lost in the new unit.
fn serve_words(words: &[Word]) -> Result<Given, String> {
    let mut words = words.iter().skip(1);
    let mut serve = false;
    let mut given = Vec::new();
    while let Some(word) = words.next() {
        let word = word
            .as_deref()
            .ok_or("an option depends on the environment or the machine")?;
        if word == "serve" && !serve {
            serve = true;
            continue;
        }
        let (name, value) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (word, None),
        };
        let option = ["--home", LISTEN, PUBLIC_ORIGIN, TRUSTED_PROXY]
            .into_iter()
            .find(|option| *option == name && (serve || name == "--home"))
            .ok_or_else(|| format!("{word:?} is not known here"))?;
        let value = match value {
            Some(value) => Some(value.to_owned()),
            None => words
                .next()
                .ok_or_else(|| format!("{option} has no value"))?
                .clone(),
        };
        given.push((option, value));
    }
    if !serve {
        return Err("it does not run serve".to_owned());
    }
    Ok(Given(given))
}

fn known(option: &str, value: &Word) -> Result<String, String> {
    value
        .clone()
        .ok_or_else(|| format!("{option} depends on the environment or the machine"))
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
        if !is_regular_file(&file) {
            continue;
        }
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

pub(crate) fn valid_env_name(name: &str) -> bool {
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
