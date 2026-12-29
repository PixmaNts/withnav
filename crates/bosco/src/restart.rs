//! « Redémarrer Bosco »: what only a start reads (the public address, the trusted proxies) is
//! taken up by this process replacing itself with the same command once the
//! server has stopped as for a signal. The process keeps its id, so a terminal, a systemd unit
//! and the NixOS service all go on following it, whatever their `Restart=` setting.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::persona_host::HostCore;
use crate::personas::Persona;

/// Where a persona's turn stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TurnState {
    Working,
    /// Stopped on a permission question: it goes on once answered, after a restart too.
    WaitingForYou,
}

/// A turn under way, as the page names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Turn {
    pub persona: String,
    pub name: Option<String>,
    pub state: TurnState,
}

/// Why this process cannot restart itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Unavailable {
    /// Nothing here replaces the process: not `bosco serve`.
    Unsupported,
    /// The system cannot replace a process with another program.
    Platform,
    /// The command it was started with names no file any more.
    ProgramMissing,
}

/// Whether `persona` has a turn under way.
pub(crate) async fn turn_state(
    core: &HostCore,
    persona: &Persona,
) -> Result<Option<TurnState>, String> {
    let (Some(service), Some(root)) = (core.service(persona), core.root(persona)) else {
        return Ok(None);
    };
    if service.is_turn_running() {
        return Ok(Some(TurnState::Working));
    }
    let rows = service
        .list(&root.to_string_lossy())
        .await
        .map_err(|error| error.to_string())?;
    for row in rows.iter().filter(|row| row.live) {
        // A turn stopped on a permission question is not running, and goes on once answered.
        if let Ok(handle) = service.routable_handle(row.id).await
            && handle.status.waiting_request().is_some()
        {
            return Ok(Some(TurnState::WaitingForYou));
        }
    }
    Ok(None)
}

/// Every persona's turn under way; a persona whose conversations cannot be read counts as
/// working, so a restart never passes over it without a word.
pub(crate) async fn turns(core: &HostCore) -> Vec<Turn> {
    let roster = core.live.current();
    let mut found = Vec::new();
    for (persona, _) in core.services() {
        let state = turn_state(core, &persona)
            .await
            .unwrap_or(Some(TurnState::Working));
        if let Some(state) = state {
            found.push(Turn {
                persona: persona.id().to_owned(),
                name: roster
                    .definition(&persona)
                    .and_then(|d| d.header.name.clone()),
                state,
            });
        }
    }
    found
}

/// The restart of the running `bosco serve`.
#[derive(Debug)]
pub struct Restarter {
    /// Another for each process: the page knows Bosco is back when it changes.
    pub(crate) instance: String,
    /// The command's program, as it was started.
    program: Option<PathBuf>,
    go: watch::Sender<bool>,
    /// The wait for the turns under way, when one was asked.
    waiting: Mutex<Option<CancellationToken>>,
}

impl Restarter {
    /// For a process that replaces itself once [`Restarter::requested`] ends.
    pub fn of_this_process() -> Arc<Self> {
        Self::with_program(std::env::args_os().next().map(PathBuf::from))
    }

    pub(crate) fn with_program(program: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            instance: ulid::Ulid::generate().to_string(),
            program,
            go: watch::Sender::new(false),
            waiting: Mutex::new(None),
        })
    }

    pub(crate) fn available(&self) -> Result<(), Unavailable> {
        if !cfg!(unix) {
            return Err(Unavailable::Platform);
        }
        match &self.program {
            // A bare name is found again on the path.
            Some(program) if program.components().count() > 1 && !program.is_file() => {
                Err(Unavailable::ProgramMissing)
            }
            Some(_) => Ok(()),
            None => Err(Unavailable::ProgramMissing),
        }
    }

    pub(crate) fn now(&self) {
        self.go.send_replace(true);
    }

    /// Restarts at the first moment no persona is working.
    pub(crate) fn when_idle(self: &Arc<Self>, core: Arc<HostCore>) {
        let stop = CancellationToken::new();
        let former = self
            .waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(stop.clone());
        if let Some(former) = former {
            former.cancel();
        }
        let restarter = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let working = turns(&core)
                    .await
                    .iter()
                    .any(|turn| turn.state == TurnState::Working);
                if !working {
                    break;
                }
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = tokio::time::sleep(Duration::from_millis(500)) => {}
                }
            }
            if !stop.is_cancelled() {
                restarter.now();
            }
        });
    }

    /// Gives up the wait for the turns under way.
    pub(crate) fn cancel(&self) {
        let waiting = self
            .waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(waiting) = waiting {
            waiting.cancel();
        }
    }

    pub(crate) fn waiting(&self) -> bool {
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Ends once a restart is due.
    pub(crate) async fn requested(&self) {
        let _ = self.go.subscribe().wait_for(|go| *go).await;
    }

    pub(crate) fn was_requested(&self) -> bool {
        *self.go.borrow()
    }
}

/// Replaces this process with its own command; returns only when that fails.
#[cfg(unix)]
pub fn replace_this_process() -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let mut args = std::env::args_os();
    let Some(program) = args.next() else {
        return std::io::Error::other("the command that started Bosco is unknown");
    };
    std::process::Command::new(program).args(args).exec()
}

#[cfg(not(unix))]
pub fn replace_this_process() -> std::io::Error {
    std::io::Error::other("this system cannot replace a process")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a program that is gone, one started by a bare name, and none
    // When a restart is offered
    // Then only the bare name can, on a system that replaces processes
    #[test]
    fn a_missing_program_is_said_before_the_server_stops() {
        let at = |program: &str| Restarter::with_program(Some(program.into())).available();
        if cfg!(unix) {
            assert_eq!(at("bosco"), Ok(()));
            assert_eq!(at("/nonexistent/bosco"), Err(Unavailable::ProgramMissing));
        } else {
            assert_eq!(at("bosco"), Err(Unavailable::Platform));
        }
    }
}
