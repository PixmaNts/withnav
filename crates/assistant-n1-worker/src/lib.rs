//! The N1 transform worker: one bounded Python-subset program per process.
//!
//! The crate has two halves that never share a process:
//!
//! * the **worker binary** (`bosco-n1-worker`), which reads one JSON task on
//!   stdin, runs the program with Monty under OS resource limits, and writes one
//!   JSON reply on stdout;
//! * the **supervisor** ([`supervisor`]), which spawns the worker, bounds how
//!   long it may run and how many bytes it may produce, kills it on a breach and
//!   always reaps it.
//!
//! [`call`] is the same process for one function of an extension: it asks its host
//! for each thing outside, one line at a time.
//!
//! The protocol is in [`protocol`], the sandboxed execution in [`engine`], the
//! OS limits in [`limits`], the JSON/`MontyObject` bridge in [`convert`].
//!
//! What this crate guarantees, and what it does not, is written in `README.md`
//! and in `docs/adr/0021-n1-worker-monty-supervised-process.md`. In short:
//! language-level confinement (no file, socket, process, clock, entropy or
//! environment capabilities) plus `setrlimit` on the process, plus, where the kernel
//! offers them, Landlock and seccomp ([`deny`]).

pub mod call;
pub mod convert;
pub mod deny;
pub mod engine;
pub mod limits;
pub mod protocol;
pub mod supervisor;

pub use protocol::{ErrorCode, Failure, Limits, Reply, Task};
