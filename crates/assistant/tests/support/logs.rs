//! Log capture shared by the tests that search what the server wrote.
//!
//! tracing keeps, for the whole process, whether a callsite interests any subscriber. A test that
//! listens on its own thread only, after a neighbour ran the same callsite with nobody listening,
//! gets none of its lines and refuses to conclude (3 of 5 runs at 16 threads, 2026-12-26). So one
//! subscriber listens for the whole process, and a capture takes the lines of every thread:
//! passwords, secrets and identities are handled on blocking threads, where a leak must be seen
//! too. The lines of the tests that run beside come along; they hide nothing.

use std::io::{self, Write};
use std::sync::{Arc, Mutex, Once};

type Buffer = Arc<Mutex<Vec<u8>>>;

/// The captures under way: each one gets every line.
static CAPTURES: Mutex<Vec<Buffer>> = Mutex::new(Vec::new());

fn listen() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing_subscriber::fmt()
            // What `bosco` never logs, and everything else whatever the level.
            .with_env_filter("trace,rmcp=off,withnav_harness::mcp=off")
            .with_writer(|| Lines)
            .init();
    });
}

struct Lines;

impl Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for buffer in CAPTURES.lock().unwrap().iter() {
            buffer.lock().unwrap().extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Every line logged in this process, on any thread, until dropped.
pub struct Capture(Buffer);

impl Capture {
    pub fn start() -> Self {
        listen();
        let buffer = Buffer::default();
        CAPTURES.lock().unwrap().push(buffer.clone());
        Self(buffer)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        CAPTURES
            .lock()
            .unwrap()
            .retain(|other| !Arc::ptr_eq(other, &self.0));
    }
}
