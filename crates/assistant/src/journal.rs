//! The program's own log on stderr, which the service manager keeps as its journal.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tracing_subscriber::fmt::MakeWriter;

/// An error or a warning that comes back word for word within this time is the same cause going on
/// (a full disk), and is kept quiet. After a longer silence it is another event, and is written.
const SAME_CAUSE: Duration = Duration::from_secs(60);

/// How often a cause that goes on is written again.
const REMINDER: Duration = Duration::from_secs(60 * 60);

/// Writes log lines to `W`, but not at each attempt the error or the warning of one lasting cause.
#[derive(Clone)]
pub struct Journal<W> {
    out: W,
    /// The lines of the last minute, without their date.
    seen: Arc<Mutex<HashMap<Vec<u8>, Seen>>>,
}

struct Seen {
    last: Instant,
    written: Instant,
}

impl Journal<fn() -> io::Stderr> {
    pub fn stderr() -> Self {
        Self::new(io::stderr)
    }
}

impl<W> Journal<W> {
    pub fn new(out: W) -> Self {
        Self {
            out,
            seen: Arc::default(),
        }
    }

    fn repeats(&self, line: &[u8], now: Instant) -> bool {
        // The date comes first and always differs.
        let said = line
            .iter()
            .position(|byte| *byte == b' ')
            .map_or(line, |end| &line[end..]);
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        seen.retain(|_, line| now.duration_since(line.last) < SAME_CAUSE);
        match seen.get_mut(said) {
            Some(line) => {
                line.last = now;
                let quiet = now.duration_since(line.written) < REMINDER;
                if !quiet {
                    line.written = now;
                }
                quiet
            }
            None => {
                let (last, written) = (now, now);
                seen.insert(said.to_owned(), Seen { last, written });
                false
            }
        }
    }
}

/// One line on its way: the subscriber writes each event whole, in one call.
pub struct Line<'a, W: MakeWriter<'a>> {
    out: W::Writer,
    /// Set for a line that is not repeated.
    journal: Option<&'a Journal<W>>,
}

impl<'a, W: MakeWriter<'a>> Write for Line<'a, W> {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if self
            .journal
            .is_some_and(|journal| journal.repeats(line, Instant::now()))
        {
            return Ok(line.len());
        }
        self.out.write_all(line)?;
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

impl<'a, W: MakeWriter<'a> + 'a> MakeWriter<'a> for Journal<W> {
    type Writer = Line<'a, W>;

    fn make_writer(&'a self) -> Self::Writer {
        Line {
            out: self.out.make_writer(),
            journal: None,
        }
    }

    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> Self::Writer {
        Line {
            out: self.out.make_writer_for(meta),
            journal: (*meta.level() <= tracing::Level::WARN).then_some(self),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct Kept(Arc<Mutex<Vec<u8>>>);
    impl Write for Kept {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // Given a cause that lasts, logged every five seconds for two hours
    // When the journal decides which of its lines to write
    // Then the first is, and one an hour later; and one that comes back after a quiet minute is
    //   written again, since it is another event: someone refused twice, two messages lost
    #[test]
    fn a_line_is_quiet_only_while_it_keeps_coming_back() {
        let journal = Journal::new(io::sink);
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let written: Vec<u64> = (0..2 * 60 * 60)
            .step_by(5)
            .filter(|&second| !journal.repeats(b"12:00 full", at(second)))
            .collect();
        assert_eq!(written, [0, 3600]);
        assert!(!journal.repeats(b"12:00 refused", at(8000)));
        assert!(journal.repeats(b"12:01 refused", at(8030)));
        assert!(!journal.repeats(b"12:03 refused", at(8100)));
    }

    // Given a cause that lasts and is logged at each attempt
    // When the same error comes back, then another one, and an ordinary line twice
    // Then each error is written once, and the ordinary line both times
    #[test]
    fn an_error_that_comes_back_word_for_word_is_written_once() {
        let kept = Kept::default();
        let out = kept.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Journal::new(move || out.clone()))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            for _ in 0..3 {
                tracing::error!(error = "the disk is full", "a tick failed");
            }
            tracing::error!(error = "something else", "a tick failed");
            for _ in 0..2 {
                tracing::info!("started");
            }
        });
        let text = String::from_utf8(kept.0.lock().unwrap().clone()).unwrap();
        assert_eq!(text.matches("the disk is full").count(), 1, "{text}");
        assert_eq!(text.matches("something else").count(), 1, "{text}");
        assert_eq!(text.matches("started").count(), 2, "{text}");
    }
}
