//! Log capture shared by tests that search what the server wrote.
//!
//! tracing caches, for the whole process, whether a callsite is of interest to
//! any subscriber. A test that installs its subscriber thread-locally, after a
//! neighbour test already ran the same callsite with nothing listening, sees
//! none of its own lines: the neighbours run first on most schedules (3 of 5
//! runs at 16 threads, observed 2026-12-26) and the security test refuses to
//! conclude. Installing one global subscriber once re-enables every callsite,
//! while the writer keeps one buffer per thread so parallel tests never read
//! each other's lines.

#![allow(dead_code)]

use std::cell::RefCell;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, Once};

thread_local! {
    static SINK: RefCell<Option<Arc<Mutex<Vec<u8>>>>> = const { RefCell::new(None) };
}

fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing_subscriber::fmt()
            .with_env_filter("trace,rmcp=off,withnav_harness::mcp=off")
            .with_writer(|| Sink(SINK.with(|cell| cell.borrow().clone())))
            .init();
    });
}

struct Sink(Option<Arc<Mutex<Vec<u8>>>>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(buffer) = &self.0 {
            buffer.lock().unwrap().extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Captures the lines logged on this thread until dropped.
pub struct Capture {
    buffer: Arc<Mutex<Vec<u8>>>,
    previous: Option<Arc<Mutex<Vec<u8>>>>,
}

impl Capture {
    pub fn start() -> Self {
        install();
        let buffer = Arc::new(Mutex::new(Vec::new()));
        let previous = SINK.with(|cell| cell.replace(Some(buffer.clone())));
        Self { buffer, previous }
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.buffer.lock().unwrap()).into_owned()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        SINK.with(|cell| *cell.borrow_mut() = self.previous.take());
    }
}
