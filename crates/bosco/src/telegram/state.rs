//! The channel's state in `data/telegram-state.json`: the next update to read, each place's
//! conversation, and the messages already sent. Every change is read, applied and written under
//! one lock; an unchanged state is not rewritten.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{ChannelError, Inner, STATE_FILE};

/// The conversation Telegram follows in one place: which persona's, which session and the number
/// of the last event shown.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Thread {
    pub(super) persona: String,
    pub(super) session: String,
    pub(super) shown: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    /// The next update id to read; `None` before the first start.
    pub(super) offset: Option<i64>,
    /// The bot `offset` counts for (the digits before `:` of its token): update ids are each
    /// bot's own, so another bot starts as a first start does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) bot: Option<String>,
    /// The conversation of each place, by key (`private`, `forum:general`, `forum:topic:<id>`).
    #[serde(default)]
    pub(super) followed: BTreeMap<String, Thread>,
    /// The task attempts whose result was sent; `None` until the channel first looks, when what
    /// already ended is recorded without being sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) results_sent: Option<Vec<String>>,
    /// The questions already put to him and not settled, by key (`ask:<id>` for a workflow's
    /// question or an app's proposal, `perm:<place>:<request>` for a conversation's permission):
    /// kept while they wait, so none is sent twice, and the message carrying the buttons when known.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) asked: BTreeMap<String, Option<i64>>,
    /// The updates that are not text and are neither submitted nor refused yet, with their chat
    /// and topic: what a stop interrupts is told at the next start.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) receiving: BTreeMap<i64, (i64, Option<i64>)>,
    /// Refusals that did not reach him, with their chat and topic, to be sent again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) unsent: Vec<(i64, Option<i64>, String)>,
}

/// The key under which a workflow question or an app proposal is remembered as sent.
pub(super) fn asked_key(id: &str) -> String {
    format!("ask:{id}")
}

/// The key of a conversation's permission question in `place`.
pub(super) fn permission_key(place: &str, request: &str) -> String {
    format!("perm:{place}:{request}")
}

impl State {
    /// Forgets the permission questions of the place's thread, returning their messages.
    pub(super) fn clear_permissions(&mut self, place: &str) -> Vec<i64> {
        let prefix = format!("perm:{place}:");
        let keys: Vec<String> = self
            .asked
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|key| self.asked.remove(&key).flatten())
            .collect()
    }
}

impl Inner {
    /// The saved offset, when it counts for this token's bot. A state that names no bot yet
    /// keeps its offset and records this one, so an upgrade replays nothing.
    pub(super) fn offset(&self) -> Result<Option<i64>, ChannelError> {
        let state = self.load()?;
        let bot = self
            .token
            .split_once(':')
            .map(|(id, _)| id)
            .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()));
        match bot {
            Some(bot) if state.bot.as_deref() != Some(bot) => self.update_state(|state| {
                if state.bot.replace(bot.to_owned()).is_some() {
                    state.offset = None;
                }
                state.offset
            }),
            _ => Ok(state.offset),
        }
    }

    pub(super) fn load(&self) -> Result<State, ChannelError> {
        self.decode(self.state_bytes()?.as_deref())
    }

    /// The state `bytes` holds, or a first start's when there is no file. An empty file is a damaged
    /// one: read as a first start, it would drop the messages waiting at Telegram.
    fn decode(&self, bytes: Option<&[u8]>) -> Result<State, ChannelError> {
        match bytes {
            Some(bytes) => serde_json::from_slice(bytes)
                .map_err(|e| ChannelError::State(self.state.clone(), e.to_string())),
            None => Ok(State::default()),
        }
    }

    /// A read-only snapshot of the state, under the same lock as [`Inner::update_state`].
    pub(super) fn snapshot_state(&self) -> Result<State, ChannelError> {
        let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
        self.load()
    }

    /// Reads the state, applies `change` and writes it back, as one step no other turn can
    /// interleave with. The file is written only when the content changed: the result and
    /// ask sweeps run at every turn of the loop, and rewriting an unchanged file synced it to
    /// the disk twice each time, some seven thousand times a day on an idle Bosco, which kept a
    /// NAS disk from ever sleeping (measured 2026-12-26).
    pub(super) fn update_state<T>(
        &self,
        change: impl FnOnce(&mut State) -> T,
    ) -> Result<T, ChannelError> {
        let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
        let before = self.state_bytes()?;
        let mut state = self.decode(before.as_deref())?;
        let result = change(&mut state);
        let bytes = serde_json::to_vec(&state).expect("the state serializes");
        if before.as_ref() != Some(&bytes) {
            crate::private_file::write_atomically(&self.state, &bytes)
                .map_err(|e| ChannelError::State(self.state.clone(), e.to_string()))?;
        }
        Ok(result)
    }

    /// The state file as it is on disk, `None` when there is none yet.
    fn state_bytes(&self) -> Result<Option<Vec<u8>>, ChannelError> {
        match std::fs::read(&self.state) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(ChannelError::State(self.state.clone(), error.to_string())),
        }
    }
}

/// Makes the channel of a restored home replay nothing: the messages waiting at the Bot API are
/// skipped as at a first start, since the source home may have answered them. Nothing to do
/// without a state.
pub(crate) fn skip_replayed(dirs: &crate::BoscoDirs) -> Result<(), String> {
    let path = dirs.data_dir.join(STATE_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let mut state: State = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    state.offset = None;
    let bytes = serde_json::to_vec(&state).map_err(|error| error.to_string())?;
    crate::private_file::write_atomically(&path, &bytes).map_err(|error| error.to_string())
}
