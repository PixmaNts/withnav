//! The agent's process and its JSON-RPC lines.

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdout};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use withnav_harness::mcp::StderrTail;
use withnav_harness::mcp::config::{base_env, is_secret_value};
#[cfg(unix)]
use withnav_harness::mcp::process::Group;

use super::Agent;

/// Longest message read; a longer one ends the link.
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Messages waiting either way.
const QUEUE: usize = 64;
/// Time the agent gets to stop on SIGTERM.
#[cfg(unix)]
const STOP_GRACE: Duration = Duration::from_secs(2);
/// Characters of the agent's standard error kept in a reason.
const STDERR_CHARS: usize = 500;

pub(super) struct Link {
    child: Child,
    #[cfg(unix)]
    group: Group,
    lines: mpsc::Receiver<Result<Value, String>>,
    out: mpsc::Sender<String>,
    writer: JoinHandle<()>,
    reader: JoinHandle<()>,
    drain: JoinHandle<()>,
    stderr: Arc<Mutex<StderrTail>>,
    /// Values to redact from whatever the agent says.
    pub secrets: Vec<String>,
}

impl Link {
    pub fn spawn(agent: &Agent) -> Result<Self, String> {
        let (program, args) = agent.argv.split_first().ok_or("aucune commande")?;
        if !agent.cwd.is_absolute() {
            return Err("le dossier doit être un chemin absolu".into());
        }
        let mut env = base_env();
        env.extend(agent.env.clone());
        let mut secrets: Vec<String> = agent
            .env
            .iter()
            .filter(|(key, value)| is_secret_value(key, value))
            .map(|(_, value)| value.clone())
            .collect();
        secrets.extend(agent.redact.iter().cloned());
        let mut command = tokio::process::Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if agent.cwd.is_dir() {
            command.current_dir(&agent.cwd);
        }
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command
            .spawn()
            .map_err(|error| format!("impossible de lancer {program} : {error}"))?;
        #[cfg(unix)]
        let group = Group::of(&child).ok_or("le processus de l’agent n’a pas de numéro")?;
        let mut stdin = child.stdin.take().ok_or("pas d’entrée standard")?;
        let stdout = child.stdout.take().ok_or("pas de sortie standard")?;
        let stderr = child.stderr.take().ok_or("pas de sortie d’erreur")?;
        let (out, mut outgoing) = mpsc::channel::<String>(QUEUE);
        let writer = tokio::spawn(async move {
            while let Some(line) = outgoing.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let (to, lines) = mpsc::channel(QUEUE);
        let reader = tokio::spawn(read(stdout, to));
        let tail = Arc::new(Mutex::new(StderrTail::default()));
        let drain = tokio::spawn(drain(stderr, Arc::clone(&tail), secrets.clone()));
        Ok(Self {
            child,
            #[cfg(unix)]
            group,
            lines,
            out,
            writer,
            reader,
            drain,
            stderr: tail,
            secrets,
        })
    }

    /// Queues one message without ever waiting: an agent that reads nothing cannot hold us.
    pub fn send(&self, mut message: Value) -> Result<(), String> {
        message["jsonrpc"] = json!("2.0");
        self.out
            .try_send(format!("{message}\n"))
            .map_err(|_| "l’agent ne lit pas son entrée".into())
    }

    /// The next message; an error means none will come. Safe to drop and call again.
    pub async fn recv(&mut self) -> Result<Value, String> {
        let closed = || Err("l’agent a fermé sa sortie".into());
        self.lines.recv().await.unwrap_or_else(closed)
    }

    /// No line of the agent waits to be read.
    pub fn idle(&self) -> bool {
        self.lines.is_empty()
    }

    /// Closes the input, stops the whole group and returns the end of its standard error.
    pub async fn stop(mut self) -> String {
        drop(self.out);
        if tokio::time::timeout(Duration::from_secs(1), &mut self.writer)
            .await
            .is_err()
        {
            self.writer.abort();
            let _ = self.writer.await;
        }
        drop(self.lines);
        #[cfg(unix)]
        self.group.stop(&mut self.child, STOP_GRACE).await;
        #[cfg(not(unix))]
        let _ = self.child.kill().await;
        self.reader.abort();
        // A descendant outside the group may still hold standard error open.
        if tokio::time::timeout(Duration::from_secs(1), &mut self.drain)
            .await
            .is_err()
        {
            self.drain.abort();
        }
        let text = self.stderr.lock().unwrap_or_else(|e| e.into_inner()).text();
        let skip = text.chars().count().saturating_sub(STDERR_CHARS);
        text.chars()
            .skip(skip)
            .collect::<String>()
            .trim()
            .to_owned()
    }
}

/// Lines that are not JSON are dropped: they can ask for nothing and grant nothing.
async fn read(stdout: ChildStdout, to: mpsc::Sender<Result<Value, String>>) {
    let mut input = BufReader::new(stdout);
    loop {
        let mut line = Vec::new();
        let limit = MAX_LINE_BYTES as u64 + 1;
        let read = (&mut input).take(limit).read_until(b'\n', &mut line).await;
        let message = match read {
            Ok(0) | Err(_) => return,
            Ok(_) if line.len() > MAX_LINE_BYTES => Err(format!(
                "l’agent a envoyé un message de plus de {MAX_LINE_BYTES} octets"
            )),
            Ok(_) => match serde_json::from_slice(&line) {
                Ok(message) => Ok(message),
                Err(_) => continue,
            },
        };
        let over = message.is_err();
        if to.send(message).await.is_err() || over {
            return;
        }
    }
}

async fn drain(mut stderr: ChildStderr, tail: Arc<Mutex<StderrTail>>, secrets: Vec<String>) {
    let mut bytes = [0; 4096];
    loop {
        let read = stderr.read(&mut bytes).await.unwrap_or(0);
        let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
        tail.push(&bytes[..read], &secrets, read == 0);
        if read == 0 {
            return;
        }
    }
}
