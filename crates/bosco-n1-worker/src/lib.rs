//! The N1 worker: one bounded Python-subset program per process, for a workflow's calculation or a
//! function of an app.
//!
//! [`call`] holds both sides, which never share a process: the host starts the worker, bounds how
//! long it may run and how much it may answer, and always reaps it; the **worker binary**
//! (`bosco-n1-worker`) bounds itself and runs the program with Monty.
//!
//! The limits and the failures are in [`protocol`], the OS limits in [`limits`], the
//! JSON/`MontyObject` bridge in [`convert`].
//!
//! What this crate guarantees, and what it does not, is written in `README.md`
//! and in `docs/adr/0021-n1-worker-monty-supervised-process.md`. In short:
//! language-level confinement (no file, socket, process, clock, entropy or
//! environment capabilities) plus `setrlimit` on the process, plus, where the kernel
//! offers them, Landlock and seccomp ([`deny`]).

pub mod call;
pub mod convert;
pub mod deny;
pub mod limits;
pub mod protocol;

pub use protocol::{ErrorCode, Failure, Limits};
