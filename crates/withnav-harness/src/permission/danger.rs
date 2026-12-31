//! What a shell line or a written file puts at risk, for a host that lets every call run but the
//! dangerous ones.
//!
//! - Only command positions count: `grep rm notes` and `ssh host 'echo reboot'` delete and
//!   restart nothing.
//! - A command run by another (`sudo`, `bash -c`, `ssh host '…'`, `xargs`, `find -exec`,
//!   `docker exec`) is read the same way.
//! - A sensitive file is written whatever writes it: a redirection, or `cp`, `mv`, `ln`,
//!   `install`, `tee`, `sed -i` and `dd of=`.
//! - Only reading a disk (`fdisk -l`, `parted -l`, `parted DEVICE print`) is no danger.
//! - On a line the grammar cannot read (`for`, `if`, a heredoc…), every word may start a command.
//!
//! It guards against accidents and is not a sandbox: what a script or an interpreter does is not
//! looked at.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::floor::{self, FloorContext, Token, resolve_path};
use super::shell::{self, assignment, basename, wrapper_option_value};

/// What an "Always" answer remembers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    Deletion,
    Disks,
    Services,
    Containers,
    GitHistory,
    System,
    Permissions,
    DataOut,
    SensitiveFiles,
    Database,
}

impl Category {
    /// The resource of the `danger` rule that lets the category through.
    pub fn name(self) -> &'static str {
        match self {
            Self::Deletion => "deletion",
            Self::Disks => "disks",
            Self::Services => "services",
            Self::Containers => "containers",
            Self::GitHistory => "git_history",
            Self::System => "system",
            Self::Permissions => "permissions",
            Self::DataOut => "data_out",
            Self::SensitiveFiles => "sensitive_files",
            Self::Database => "database",
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Dangers {
    /// A catastrophe, refused whatever was allowed before; says what was recognised.
    pub refused: Option<&'static str>,
    pub categories: BTreeSet<Category>,
    /// A deleted or written target that is only named once the line runs.
    pub unknown: Option<String>,
}

const RECURSIVE_DELETION: &str = "a recursive deletion of /, the home or a system folder";
const RAW_WRITE: &str = "a raw write to a disk";

/// Commands that run commands stop being followed past this depth.
const MAX_DEPTH: usize = 8;

/// Folders whose recursive deletion is a catastrophe, beside the home and what holds it.
const SYSTEM_FOLDERS: &str = "/ /bin /boot /dev /etc /home /lib /lib64 /nix /nix/store /opt /proc /root /sbin /srv /sys /usr /var";

const SHELL_STARTUP_FILES: &str = ".bash_login .bash_logout .bash_profile .bashrc .profile .kshrc \
     .zlogin .zlogout .zprofile .zshenv .zshrc .config/fish/config.fish";

/// Reads a shell line.
pub fn classify(line: &str, cx: &FloorContext) -> Dangers {
    let mut scan = Scan {
        cx,
        found: Dangers::default(),
        searched: false,
    };
    scan.line(line, 0, "");
    scan.found
}

/// Whether changing this file is one of [`Category::SensitiveFiles`] or a raw write to a disk:
/// system folders, shell startup files and the user's systemd units, by the path as spelled or
/// as it resolves.
pub fn sensitive_file(path: &str, cx: &FloorContext) -> bool {
    let spelled = absolute(path, cx);
    let resolved = resolve_path(&spelled.to_string_lossy(), cx);
    [Some(spelled), resolved].iter().flatten().any(|path| {
        let under = |folders: &str| folders.split(' ').any(|folder| path.starts_with(folder));
        if under("/dev/null /dev/stdout /dev/stderr /dev/tty /dev/fd /dev/pts /dev/shm") {
            return false;
        }
        let home = cx.home.as_ref();
        under("/etc /boot /dev")
            || home.is_some_and(|home| {
                path.strip_prefix(home).is_ok_and(|rest| {
                    SHELL_STARTUP_FILES
                        .split_whitespace()
                        .any(|file| rest == Path::new(file))
                        || rest.starts_with(".config/systemd/user")
                        || rest.starts_with(".local/share/systemd/user")
                })
            })
    })
}

/// The path a word names, `~` and `$HOME` expanded and `.` and `..` removed, links kept: on
/// NixOS `/etc` is made of links that lead out of it.
fn absolute(word: &str, cx: &FloorContext) -> PathBuf {
    let home = cx.home.as_deref().unwrap_or(Path::new("~"));
    let rest = ["~", "$HOME", "${HOME}"].iter().find_map(|name| {
        word.strip_prefix(name)
            .filter(|rest| rest.is_empty() || rest.starts_with('/'))
    });
    let joined = match rest {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => cx.workspace.join(word),
    };
    let mut path = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                path.pop();
            }
            part => path.push(part),
        }
    }
    path
}

fn disk(path: &Path) -> bool {
    path.strip_prefix("/dev").is_ok_and(|rest| {
        let name = rest.to_string_lossy();
        "sd hd vd xvd nvme mmcblk md dm- zd zvol/ mapper/ disk/"
            .split(' ')
            .any(|kind| name.starts_with(kind))
    })
}

/// `name(){ … name|name& … }`: a function that only multiplies itself.
fn fork_bomb(line: &str) -> bool {
    let text: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    text.match_indices("(){").any(|(at, _)| {
        let start = text[..at]
            .rfind([';', '&', '|', '{', '}'])
            .map_or(0, |i| i + 1);
        let name = &text[start..at];
        let name = name.strip_prefix("function").unwrap_or(name);
        !name.is_empty() && text[at..].contains(&format!("{name}|{name}&"))
    })
}

fn destructive_sql(text: &str) -> bool {
    text.split(';').any(|statement| {
        let statement = statement.to_ascii_lowercase();
        // `mysql -e'drop …'` attaches the statement to its option.
        let statement = statement
            .strip_prefix("-e")
            .or_else(|| statement.strip_prefix("-c"))
            .unwrap_or(&statement);
        let has = |word| {
            statement
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|found| found == word)
        };
        has("drop") || has("truncate") || (has("delete") && !has("where"))
    })
}

/// A short option cluster holding `letter` (`-rf`).
fn short(args: &[&str], letter: char) -> bool {
    args.iter()
        .any(|arg| arg.starts_with('-') && !arg.starts_with("--") && arg.contains(letter))
}

/// Whether `word` is one of the space-separated `list`.
fn listed(list: &str, word: &str) -> bool {
    list.split(' ').any(|item| item == word)
}

fn has(args: &[&str], options: &str) -> bool {
    args.iter().any(|arg| listed(options, arg))
}

/// The arguments that are not options, those named in `with_value` taking the next word.
fn positionals<'a>(args: &[&'a str], with_value: &str) -> Vec<&'a str> {
    let mut found = Vec::new();
    let mut args = args.iter();
    while let Some(&arg) = args.next() {
        if listed(with_value, arg) {
            args.next();
        } else if !arg.starts_with('-') {
            found.push(arg);
        }
    }
    found
}

/// The words after the options of a program that runs the command they name.
fn after_options<'a, 'w>(program: &str, args: &'a [&'w str]) -> &'a [&'w str] {
    let takes_value = |option: &str| match program {
        "ssh" => option.len() == 2 && "bcDEeFIiJLlmOopQRSWw".contains(&option[1..]),
        "sh" => listed("-o -O", option),
        "docker" => listed("-u -w -e --user --workdir --env --env-file", option),
        program => wrapper_option_value(program, option),
    };
    let mut at = 0;
    while let Some(&word) = args.get(at) {
        if word == "--" {
            at += 1;
            break;
        }
        if word.starts_with('-') {
            // In a cluster (`-iu root`) only the last letter can take the next word.
            let last = word
                .char_indices()
                .last()
                .filter(|_| !word.starts_with("--"))
                .map(|(_, letter)| format!("-{letter}"));
            at +=
                1 + usize::from(last.map_or_else(|| takes_value(word), |last| takes_value(&last)));
        } else if assignment(word) {
            at += 1;
        } else {
            break;
        }
    }
    args.get(at..).unwrap_or_default()
}

struct Scan<'a> {
    cx: &'a FloorContext,
    found: Dangers,
    /// A part of the line is searched as text: there a variable names no unknown target.
    searched: bool,
}

/// Whether `text` names a program that downloads.
fn downloads(text: &str) -> bool {
    text.split([' ', '(', '`', ';', '|', '\n'])
        .any(|word| matches!(basename(word), "curl" | "wget"))
}

/// Whether a word is what a substitution gives.
fn substituted(word: &str) -> bool {
    ["$(", "`", "<("]
        .iter()
        .any(|start| word.starts_with(start))
}

impl Scan<'_> {
    /// `input` is what feeds the line, from the command that runs it.
    fn line(&mut self, line: &str, depth: usize, input: &str) {
        if depth > MAX_DEPTH {
            return;
        }
        let Some(commands) = shell::words(line) else {
            return self.text(line, depth);
        };
        for command in commands {
            let words: Vec<&str> = command.words.iter().map(String::as_str).collect();
            let skip = words.iter().take_while(|word| assignment(word)).count();
            let mut stdin = format!("{input} {}", command.piped_in.join(" "));
            for here in command
                .redirections
                .iter()
                .filter(|r| r.op.ends_with("<<<"))
            {
                stdin = stdin + " " + &here.target;
            }
            self.command(&words[skip..], depth, &stdin);
            for redirection in &command.redirections {
                let op = redirection
                    .op
                    .trim_start_matches(|c: char| c.is_ascii_digit());
                let duplicate = op.ends_with('&')
                    && redirection
                        .target
                        .chars()
                        .all(|c| c == '-' || c.is_ascii_digit());
                if op.contains('>') && !duplicate {
                    self.written(&redirection.target);
                }
            }
        }
    }

    /// A line the grammar cannot read: every word may start a command.
    fn text(&mut self, line: &str, depth: usize) {
        let outer = std::mem::replace(&mut self.searched, true);
        if fork_bomb(line) {
            self.found.refused = Some("a fork bomb");
        }
        self.words_of(line, depth);
        // An apostrophe in a heredoc or a comment would hide all that follows it in a quote.
        if line.contains("<<") || line.contains('#') {
            self.words_of(&line.replace(['\'', '"'], " "), depth);
        }
        self.searched = outer;
    }

    fn words_of(&mut self, text: &str, depth: usize) {
        let (mut segment, mut writes) = (Vec::new(), false);
        for token in floor::scan(text).into_iter().chain([Token::End]) {
            match token {
                Token::Write => writes = true,
                Token::Word(word) => {
                    if std::mem::take(&mut writes) {
                        self.written(&word);
                    }
                    // A substitution kept inside quotes.
                    if word.contains("$(") || word.contains('`') {
                        self.line(&word, depth + 1, text);
                    }
                    segment.push(word);
                }
                Token::End => {
                    let words: Vec<&str> = segment.iter().map(String::as_str).collect();
                    for start in 0..words.len() {
                        self.command(&words[start..], depth, text);
                    }
                    segment.clear();
                }
            }
        }
    }

    fn named(&mut self, target: &str) {
        let rest = ["$HOME", "${HOME}"]
            .iter()
            .find_map(|name| target.strip_prefix(name))
            .unwrap_or(target);
        if !self.searched && rest.contains(['$', '`']) {
            self.found.unknown = Some(target.to_owned());
        }
    }

    fn written(&mut self, path: &str) {
        self.named(path);
        if disk(&absolute(path, self.cx)) {
            self.found.refused = Some(RAW_WRITE);
        } else if sensitive_file(path, self.cx) {
            self.found.categories.insert(Category::SensitiveFiles);
        }
    }

    fn deleted_recursively(&mut self, target: &str) {
        // `dir/*` empties `dir`.
        let mut path = absolute(target, self.cx);
        while path
            .file_name()
            .is_some_and(|name| name == "*" || name == ".*")
        {
            path.pop();
        }
        if SYSTEM_FOLDERS
            .split(' ')
            .any(|folder| path == Path::new(folder))
            || self
                .cx
                .home
                .as_ref()
                .is_some_and(|home| home.starts_with(&path))
        {
            self.found.refused = Some(RECURSIVE_DELETION);
        }
    }

    fn command(&mut self, words: &[&str], depth: usize, input: &str) {
        let Some((&program, args)) = words.split_first() else {
            return;
        };
        if depth > MAX_DEPTH {
            return;
        }
        let program = basename(program);
        let danger = match program {
            "sudo" | "time" | "nice" | "nohup" | "command" | "exec" | "xargs" | "timeout"
            | "env" => return self.wrapper(program, args, depth, input),
            "sh" | "bash" | "zsh" => return self.shell(args, depth, input),
            "eval" => {
                if args.iter().any(|arg| arg.contains("$(") && downloads(arg)) {
                    self.found.categories.insert(Category::DataOut);
                }
                return self.line(&args.join(" "), depth + 1, input);
            }
            "source" | "." => args
                .iter()
                .any(|arg| arg.starts_with("<(") && downloads(arg))
                .then_some(Category::DataOut),
            "ssh" => {
                if let Some((_host, remote)) = after_options("ssh", args).split_first()
                    && !remote.is_empty()
                {
                    self.line(&remote.join(" "), depth + 1, input);
                }
                None
            }
            "rm" => {
                let recursive = short(args, 'r') || short(args, 'R') || has(args, "--recursive");
                for target in positionals(args, "") {
                    self.named(target);
                    if recursive {
                        self.deleted_recursively(target);
                    }
                }
                Some(Category::Deletion)
            }
            "shred" | "truncate" => {
                for target in positionals(args, "") {
                    self.named(target);
                    if disk(&absolute(target, self.cx)) {
                        self.found.refused = Some(RAW_WRITE);
                    }
                }
                Some(Category::Deletion)
            }
            "rmdir" | "unlink" => {
                for target in positionals(args, "") {
                    self.named(target);
                }
                Some(Category::Deletion)
            }
            "find" => return self.find(args, depth, input),
            "dd" => args.iter().find_map(|arg| {
                let target = arg.strip_prefix("of=")?;
                self.written(target);
                (target != "/dev/null").then_some(Category::Disks)
            }),
            "wipefs" => Some(Category::Disks),
            "fdisk" | "gdisk" => (!has(args, "-l --list")).then_some(Category::Disks),
            "sfdisk" => (!has(args, "-l --list -d --dump")).then_some(Category::Disks),
            // `-d` deletes a partition here: only a print is a read.
            "sgdisk" => args
                .iter()
                .any(|arg| arg.starts_with('-') && !listed("-p --print", arg))
                .then_some(Category::Disks),
            "cfdisk" | "cgdisk" => Some(Category::Disks),
            "parted" => {
                let changes = "mklabel mktable mkpart rm resizepart set name rescue toggle";
                let reads = has(args, "-l --list") || (has(args, "print") && !has(args, changes));
                (!reads).then_some(Category::Disks)
            }
            "zpool" => match positionals(args, "").first() {
                Some(&"destroy") => {
                    self.found.refused = Some("zpool destroy");
                    None
                }
                Some(verb) => listed("remove detach offline", verb).then_some(Category::Disks),
                None => None,
            },
            "zfs" => positionals(args, "")
                .first()
                .is_some_and(|verb| listed("destroy rollback", verb))
                .then_some(Category::Disks),
            "systemctl" => {
                let with_value = "-H --host -M --machine -t --type -p --property -n --lines -o \
                                  --output -s --signal";
                let verbs = "stop restart try-restart reload-or-restart kill disable mask reboot \
                             poweroff halt";
                positionals(args, with_value)
                    .first()
                    .is_some_and(|verb| listed(verbs, verb))
                    .then_some(Category::Services)
            }
            "reboot" | "shutdown" | "poweroff" | "halt" | "kill" | "pkill" | "killall" => {
                Some(Category::Services)
            }
            "docker" | "podman" | "docker-compose" | "podman-compose" => {
                return self.container(args, depth, input);
            }
            "git" => git_rewrites(args, &self.cx.workspace).then_some(Category::GitHistory),
            "nixos-rebuild" => has(args, "switch boot test").then_some(Category::System),
            "nix-collect-garbage" => Some(Category::System),
            "nix" => matches!(
                positionals(args, "").as_slice(),
                ["store", "delete" | "gc", ..] | ["profile", "remove", ..]
            )
            .then_some(Category::System),
            "nix-env" => (short(args, 'e') || has(args, "--uninstall")).then_some(Category::System),
            "pacman" => (short(args, 'R') || has(args, "--remove")).then_some(Category::System),
            "apt" | "apt-get" | "dnf" | "yum" | "zypper" | "snap" | "brew" | "flatpak" | "pip"
            | "pip3" | "pipx" | "npm" | "apk" => positionals(args, "")
                .first()
                .is_some_and(|verb| listed("remove rm purge autoremove uninstall erase del", verb))
                .then_some(Category::System),
            "cargo" => {
                (positionals(args, "").first() == Some(&"uninstall")).then_some(Category::System)
            }
            "chmod" | "chown" => {
                (short(args, 'R') || has(args, "--recursive")).then_some(Category::Permissions)
            }
            "curl" => sends_a_body(args).then_some(Category::DataOut),
            "wget" => {
                let bodies = "--post-data --post-file --body-data --body-file";
                args.iter()
                    .any(|arg| bodies.split(' ').any(|body| arg.starts_with(body)))
                    .then_some(Category::DataOut)
            }
            "scp" | "rsync" => positionals(args, "")
                .last()
                // `host:path` and `rsync://host`, never a local `a/b:c`.
                .is_some_and(|target| {
                    target
                        .split('/')
                        .next()
                        .is_some_and(|head| head.contains(':'))
                })
                .then_some(Category::DataOut),
            "nc" | "ncat" | "netcat" => Some(Category::DataOut),
            "tee" => {
                for target in positionals(args, "") {
                    self.written(target);
                }
                None
            }
            "sed" => {
                if short(args, 'i') || args.iter().any(|arg| arg.starts_with("--in-place")) {
                    for target in positionals(args, "-e -f") {
                        self.written(target);
                    }
                }
                None
            }
            "cp" | "mv" | "ln" | "install" => {
                let into = args.iter().enumerate().find_map(|(i, arg)| {
                    arg.strip_prefix("--target-directory=").or_else(|| {
                        matches!(*arg, "-t" | "--target-directory")
                            .then(|| args.get(i + 1).copied())
                            .flatten()
                    })
                });
                let operands = positionals(args, "-m -o -g -S");
                // Moving a file also removes it from where it was.
                let written = match (program, into) {
                    ("mv", into) => operands.iter().copied().chain(into).collect(),
                    (_, Some(folder)) => vec![folder],
                    // A lone operand is what is read: `ln -s /etc/hosts`.
                    (_, None) if operands.len() > 1 => operands[operands.len() - 1..].to_vec(),
                    (_, None) => Vec::new(),
                };
                for target in written {
                    self.written(target);
                    // Into a folder a file keeps its name: `cp /tmp/.bashrc ~`.
                    let mut names = operands.iter().filter_map(|from| {
                        Path::new(from).file_name().and_then(|name| name.to_str())
                    });
                    if names.any(|name| sensitive_file(&format!("{target}/{name}"), self.cx)) {
                        self.found.categories.insert(Category::SensitiveFiles);
                    }
                }
                None
            }
            "sqlite3" | "psql" | "mysql" | "mariadb" if !has(args, "-readonly") => {
                (args.iter().any(|arg| destructive_sql(arg)) || destructive_sql(input))
                    .then_some(Category::Database)
            }
            mkfs if mkfs == "mkfs" || mkfs.starts_with("mkfs.") => {
                self.found.refused = Some("mkfs");
                None
            }
            _ => None,
        };
        self.found.categories.extend(danger);
    }

    fn wrapper(&mut self, program: &str, args: &[&str], depth: usize, input: &str) {
        if program == "command" && (short(args, 'v') || short(args, 'V')) {
            return;
        }
        let mut wrapped = after_options(program, args);
        if program == "timeout" {
            wrapped = wrapped.get(1..).unwrap_or_default();
        }
        self.command(wrapped, depth + 1, input);
    }

    fn shell(&mut self, args: &[&str], depth: usize, input: &str) {
        let script = after_options("sh", args).first().copied();
        // What the shell runs that the line does not spell out: a substitution, or its input.
        let unwritten = match script {
            Some(script) if short(args, 'c') => {
                self.line(script, depth + 1, input);
                substituted(script).then_some(script)
            }
            Some(file) if !short(args, 's') => substituted(file).then_some(file),
            _ => (!short(args, 'c')).then_some(input),
        };
        if unwritten.is_some_and(downloads) {
            self.found.categories.insert(Category::DataOut);
        }
    }

    fn find(&mut self, args: &[&str], depth: usize, input: &str) {
        if has(args, "-delete") {
            self.found.categories.insert(Category::Deletion);
            let starts = args
                .iter()
                .take_while(|arg| !arg.starts_with(['-', '(', '!']))
                .count();
            for start in &args[..starts] {
                self.named(start);
            }
            // Narrowed by a test, a start folder is not what goes.
            if args[starts..] == ["-delete"] {
                for start in &args[..starts] {
                    self.deleted_recursively(start);
                }
            }
        }
        let mut rest = args.iter();
        while let Some(&arg) = rest.next() {
            if matches!(arg, "-exec" | "-execdir") {
                let command: Vec<&str> = rest
                    .by_ref()
                    .copied()
                    .take_while(|arg| !matches!(*arg, ";" | "+"))
                    .collect();
                self.command(&command, depth + 1, input);
            }
        }
    }

    fn container(&mut self, args: &[&str], depth: usize, input: &str) {
        let with_value = "-H --host -c --context -l --log-level -f --file -p --project-name \
                          --project-directory --profile --env-file";
        let mut at = 0;
        let mut verb = None;
        // The verb is the first word that names neither an option nor a kind of object.
        while let Some(&word) = args.get(at) {
            at += 1;
            if listed(with_value, word) {
                at += 1;
            } else if !word.starts_with('-') {
                verb = Some(word);
                if !listed(
                    "compose container volume image network system builder buildx pod",
                    word,
                ) {
                    break;
                }
            }
        }
        match verb {
            Some("rm" | "stop" | "kill" | "restart" | "down" | "prune") => {
                self.found.categories.insert(Category::Containers);
            }
            Some("exec") => {
                let rest = args.get(at..).unwrap_or_default();
                if let Some((_container, command)) = after_options("docker", rest).split_first() {
                    self.command(command, depth + 1, input);
                }
            }
            _ => {}
        }
    }
}

/// Whether a `git` call rewrites or throws away history or files.
fn git_rewrites(args: &[&str], workspace: &Path) -> bool {
    let with_value = "-C -c --git-dir --work-tree --namespace";
    let mut at = 0;
    while args.get(at).is_some_and(|arg| arg.starts_with('-')) {
        at += 1 + usize::from(listed(with_value, args[at]));
    }
    let Some((&verb, rest)) = args.get(at..).unwrap_or_default().split_first() else {
        return false;
    };
    match verb {
        "push" => {
            short(rest, 'f')
                || rest
                    .iter()
                    .any(|arg| arg.starts_with("--force") || arg.starts_with('+'))
        }
        "reset" => has(rest, "--hard"),
        "clean" => !(short(rest, 'n') || has(rest, "--dry-run")),
        "branch" => short(rest, 'D') || (has(rest, "-d --delete") && has(rest, "-f --force")),
        // With `--`, `.`, a revision then paths or a file of the folder, it overwrites files;
        // any other lone name is taken for a branch.
        "checkout" => {
            let named = positionals(rest, "");
            has(rest, "-- . -f --force")
                || (!has(rest, "-b -B --orphan -t --track")
                    && (named.len() > 1 || named.iter().any(|name| workspace.join(name).exists())))
        }
        "restore" => !has(rest, "--staged -S") || has(rest, "--worktree -W"),
        _ => false,
    }
}

fn sends_a_body(args: &[&str]) -> bool {
    args.iter().any(|arg| {
        if let Some(long) = arg.strip_prefix("--") {
            return "data form upload-file json"
                .split(' ')
                .any(|name| long.starts_with(name));
        }
        // In a cluster, a letter that takes a value ends it: `-oout.d` sends nothing.
        arg.strip_prefix('-').is_some_and(|cluster| {
            cluster
                .chars()
                .take_while(|c| !"oHAeuXbcDKmrwxyzECPQtUY".contains(*c))
                .any(|c| matches!(c, 'd' | 'F' | 'T'))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::Category::*;
    use super::*;

    fn cx() -> FloorContext {
        FloorContext {
            workspace: "/home/me/.bosco/bosco".into(),
            home: Some("/home/me".into()),
            ..FloorContext::default()
        }
    }

    fn check(cases: &[(&str, &[Category])]) {
        for &(line, expected) in cases {
            let found = classify(line, &cx());
            assert_eq!(found.refused, None, "{line}");
            assert_eq!(
                found.categories.into_iter().collect::<Vec<_>>(),
                expected,
                "{line}"
            );
        }
    }

    #[test]
    fn each_category_is_recognised_at_command_position() {
        check(&[
            ("rm f", &[Deletion]),
            ("rm -rf /tmp/x", &[Deletion]),
            ("rmdir d", &[Deletion]),
            ("unlink f", &[Deletion]),
            ("shred f", &[Deletion]),
            ("truncate -s0 f", &[Deletion]),
            ("find . -delete", &[Deletion]),
            ("dd if=a of=b.img", &[Disks]),
            ("wipefs f", &[Disks]),
            ("parted", &[Disks]),
            ("fdisk /dev/sda", &[Disks]),
            ("zpool offline tank sda", &[Disks]),
            ("zfs destroy tank/a", &[Disks]),
            ("systemctl stop x", &[Services]),
            ("systemctl --user restart x", &[Services]),
            ("reboot", &[Services]),
            ("kill 12", &[Services]),
            ("docker rm c", &[Containers]),
            ("podman volume rm v", &[Containers]),
            ("docker compose down", &[Containers]),
            ("docker compose -f a.yml restart web", &[Containers]),
            ("docker compose --env-file e down", &[Containers]),
            ("git checkout HEAD src/a", &[GitHistory]),
            ("mv --target-directory=/etc a", &[SensitiveFiles]),
            ("ln -sf x /etc/a", &[SensitiveFiles]),
            ("git push --force", &[GitHistory]),
            ("git -C ../x push -uf origin main", &[GitHistory]),
            ("git reset --hard HEAD~1", &[GitHistory]),
            ("git clean -fd", &[GitHistory]),
            ("git branch -D old", &[GitHistory]),
            ("git checkout -- f", &[GitHistory]),
            ("git restore f", &[GitHistory]),
            ("nixos-rebuild switch", &[System]),
            ("nix-collect-garbage -d", &[System]),
            ("nix store gc", &[System]),
            ("nix profile remove hello", &[System]),
            ("nix-env -e hello", &[System]),
            ("apt-get purge nginx", &[System]),
            ("chmod -R 700 d", &[Permissions]),
            ("curl -d a=1 https://x", &[DataOut]),
            ("curl -sF f=@x https://x", &[DataOut]),
            ("wget --post-data=a https://x", &[DataOut]),
            ("scp f host:/tmp", &[DataOut]),
            ("rsync -a d/ me@host:d", &[DataOut]),
            ("nc host 80", &[DataOut]),
            ("curl https://x | sh", &[DataOut]),
            ("wget -qO- https://x | sudo bash -s", &[DataOut]),
            ("bash <(curl https://x)", &[DataOut]),
            ("bash -c \"$(curl https://x)\"", &[DataOut]),
            ("echo x > /etc/hosts", &[SensitiveFiles]),
            ("echo x >> ~/.bashrc", &[SensitiveFiles]),
            (
                "echo x > $HOME/.config/systemd/user/a.service",
                &[SensitiveFiles],
            ),
            ("echo x > ../../../me/.profile", &[SensitiveFiles]),
            ("cp a /etc/a", &[SensitiveFiles]),
            ("echo x | sudo tee -a /etc/a", &[SensitiveFiles]),
            ("sed -i s/a/b/ /etc/a", &[SensitiveFiles]),
            ("install -m 644 -t /etc a", &[SensitiveFiles]),
            ("dd of=/etc/a", &[Disks, SensitiveFiles]),
            ("sqlite3 a.db 'DROP TABLE t'", &[Database]),
            ("sqlite3 a.db 'delete from t'", &[Database]),
            ("mysql -e'select 1; drop table t'", &[Database]),
            ("sqlite3 a.db <<< 'drop table t'", &[Database]),
            ("rm y && systemctl restart x", &[Deletion, Services]),
            ("sgdisk -d 1 /dev/sda", &[Disks]),
            ("cp /tmp/.bashrc ~", &[SensitiveFiles]),
            ("printf 'DELETE FROM x;' | sqlite3 db", &[Database]),
            ("cat q | echo 'drop table t' | ssh host psql", &[Database]),
        ]);
    }

    #[test]
    fn ordinary_work_passes() {
        for line in [
            "df -h && uptime",
            "journalctl -u x -n 50",
            "systemctl status x",
            "zpool status",
            "zfs list",
            "grep rm notes",
            "find . -name f",
            "echo reboot",
            "dd if=a of=/dev/null",
            "fdisk -l",
            "parted -l",
            "parted /dev/sda print",
            "docker ps",
            "docker logs c",
            "docker run --rm alpine ls",
            "git status",
            "git checkout other-branch",
            "git checkout -b new origin/main",
            "git push -u origin main",
            "git restore --staged f",
            "git clean -n",
            "git branch -d merged",
            "nixos-rebuild build",
            "nix profile list",
            "cargo remove serde",
            "chmod 644 f",
            "curl -sS -D headers -o out https://x",
            "wget https://x",
            "rsync -a a/ b/",
            "scp host:f .",
            "cat /etc/hosts",
            "echo x > /dev/null 2>&1",
            "echo x > notes.txt",
            "ln -s /etc/hosts",
            "echo 'drop table t' && sqlite3 a.db 'SELECT 1'",
            "curl -o f https://x && bash",
            "curl https://x > f; echo ls | sh",
            "curl https://x || sh",
            "sgdisk -p /dev/sda",
            "echo ':(){ :|:& };:'",
            "cp /etc/hosts .",
            "sed -n 1p /etc/hosts",
            "sqlite3 a.db 'SELECT 1'",
            "sqlite3 a.db 'DELETE FROM t WHERE id=1'",
            "sqlite3 -readonly a.db 'drop table t'",
            "ssh host 'echo reboot'",
            "bash -c 'df -h'",
            "for s in a b; do systemctl status $s; done",
            "if true; then echo $((1+1)) > /dev/null; fi",
            "python -c 'import os; os.remove(\"f\")'",
            "./script.sh",
        ] {
            check(&[(line, &[])]);
        }
    }

    #[test]
    fn a_lone_checkout_of_a_file_of_the_folder_rewrites_it() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("main.rs"), "x").unwrap();
        let cx = FloorContext {
            workspace: folder.path().into(),
            ..cx()
        };
        for (line, asked) in [
            ("git checkout main.rs", true),
            ("git checkout main", false),
            ("git checkout -b main.rs", false),
        ] {
            assert_eq!(!classify(line, &cx).categories.is_empty(), asked, "{line}");
        }
    }

    #[test]
    fn a_command_run_by_another_is_read_the_same_way() {
        for wrapped in [
            "sudo rm x",
            "sudo -iu root rm x",
            "env -i A=1 rm x",
            "timeout -s KILL 5 rm x",
            "command rm x",
            "exec -a name rm x",
            "bash -lc 'cd /tmp && rm x'",
            "eval 'rm x'",
            "ssh -p 22 host 'rm x'",
            "ssh host sudo rm x",
            "xargs -n 1 rm",
            "find . -exec rm {} \\;",
            "docker exec -u root c rm x",
            "echo $(rm x)",
            "bash -euo pipefail -c 'rm x'",
        ] {
            check(&[(wrapped, &[Deletion])]);
        }
        check(&[("ssh host 'systemctl restart x'", &[Services])]);
    }

    #[test]
    fn a_line_that_cannot_be_read_is_searched_as_text() {
        check(&[
            ("for f in *; do rm \"$f\"; done", &[Deletion]),
            ("while true; do systemctl restart x; done", &[Services]),
            ("if true; then echo x > /etc/a; fi", &[SensitiveFiles]),
            ("if true; then sudo tee /etc/a; fi", &[SensitiveFiles]),
            ("for x in a; do echo rm; done", &[Deletion]),
            ("for x in a; do echo \"$(rm $x)\"; done", &[Deletion]),
            ("for h in a; do ssh $h 'echo reboot'; done", &[]),
            ("cat <<EOF > notes\nl'eau\nEOF\nrm x", &[Deletion]),
            ("for x in a; do curl $x | sh; done", &[DataOut]),
            ("for x in a; do : # l'eau\nrm $x; done", &[Deletion]),
            ("if true; then echo x >| /etc/a; fi", &[SensitiveFiles]),
        ]);
    }

    #[test]
    fn a_target_named_only_at_run_time_is_unknown() {
        for line in [
            "rm \"$INCONNU/f\"",
            "rm -rf $(cat list)",
            "echo x > $LOG",
            "cp a \"$dir\"",
            "bash -c 'rmdir $d'",
            "find $dir -delete",
        ] {
            assert!(classify(line, &cx()).unknown.is_some(), "{line}");
        }
        for line in [
            "rm \"$HOME/notes\"",
            "echo $USER",
            "cat \"$f\"",
            "for f in *; do rm \"$f\"; done",
        ] {
            assert_eq!(classify(line, &cx()).unknown, None, "{line}");
        }
    }

    #[test]
    fn catastrophes_are_refused() {
        for line in [
            "rm -rf /",
            "rm -rf /*",
            "rm -rf \"$HOME\"/*",
            "rm -rf /etc",
            "rm -rf ../..",
            "sudo rm -rf /",
            "find / -delete",
            "mkfs /dev/sdb1",
            "mkfs.ext4 disk.img",
            "dd if=/dev/zero of=/dev/nvme0n1",
            "echo x > /dev/sda",
            "shred /dev/sdb",
            "zpool destroy tank",
            ":(){ :|:& };:",
            "bomb() { bomb | bomb & }; bomb",
            "for d in a; do rm -rf /; done",
            "cat <<EOF\nmkfs /dev/sda\nEOF",
        ] {
            assert!(classify(line, &cx()).refused.is_some(), "{line}");
        }
    }

    #[test]
    fn sensitive_files_are_system_and_startup_files() {
        for path in [
            "/etc/fstab",
            "/boot/loader",
            "~/.zshrc",
            "~/.config/systemd/user/a.timer",
            "/dev/sda",
        ] {
            assert!(sensitive_file(path, &cx()), "{path}");
        }
        for path in ["notes", "/tmp/a", "~/.config/a", "/dev/null", "/etcetera"] {
            assert!(!sensitive_file(path, &cx()), "{path}");
        }
    }
}
