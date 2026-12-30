//! OS resource limits for the worker process.
//!
//! These are applied by the worker to *itself*, before it parses or runs any
//! sandboxed code, and they outlive the worker: the kernel enforces them even if
//! the interpreter stops checking. Three limits are load-bearing:
//!
//! * `RLIMIT_CPU` — whole seconds of CPU for the process. The interpreter's own
//!   budget is wall time checked at VM checkpoints, so it cannot stop a single
//!   long-running compiled operation; the kernel can.
//! * `RLIMIT_AS` — address space. Independent of the interpreter's allocator
//!   accounting, which only sees allocations that pass through it.
//! * `RLIMIT_FSIZE` — a backstop against writing a large file. It does not bound
//!   a pipe, so the reply ceiling is enforced by the parent instead (see
//!   [`crate::call::converse`]).
//!
//! `RLIMIT_CORE` is dropped to zero so a crash cannot dump the sandbox's memory
//! to disk.

use crate::protocol::Limits;

/// Applies every limit to the current process. Returns the first refusal as text.
///
/// A failure is never ignored by the worker: an unapplied limit would mean
/// running sandboxed code without the budget it was promised, so the worker
/// exits non-zero instead.
#[cfg(unix)]
pub fn apply(limits: Limits) -> Result<(), String> {
    let cpu = rlim(limits.cpu_seconds())?;
    let memory = rlim(limits.memory_bytes)?;
    let output = rlim(limits.output_bytes)?;
    // Soft and hard are equal: at the limit the kernel signals, and there is no
    // hard ceiling left for the process to raise itself back to.
    set(libc::RLIMIT_CPU, "RLIMIT_CPU", cpu, cpu)?;
    set(libc::RLIMIT_AS, "RLIMIT_AS", memory, memory)?;
    set(libc::RLIMIT_FSIZE, "RLIMIT_FSIZE", output, output)?;
    set(libc::RLIMIT_CORE, "RLIMIT_CORE", 0, 0)?;
    Ok(())
}

#[cfg(unix)]
fn rlim(value: u64) -> Result<libc::rlim_t, String> {
    libc::rlim_t::try_from(value)
        .map_err(|_| format!("limit {value} does not fit the platform's rlim_t"))
}

/// The type `setrlimit` takes its resource as: glibc names it `__rlimit_resource_t`, musl and the
/// other Unix libcs take a plain `c_int`, so a static musl release build needs the latter.
#[cfg(all(unix, target_env = "gnu"))]
type Resource = libc::__rlimit_resource_t;
#[cfg(all(unix, not(target_env = "gnu")))]
type Resource = libc::c_int;

#[cfg(unix)]
fn set(
    resource: Resource,
    name: &str,
    soft: libc::rlim_t,
    hard: libc::rlim_t,
) -> Result<(), String> {
    let limit = libc::rlimit {
        rlim_cur: soft,
        rlim_max: hard,
    };
    // SAFETY: `limit` is a valid `rlimit` for the duration of the call; `resource`
    // is one of the constants this module is the only caller of.
    let status = unsafe { libc::setrlimit(resource, &limit) };
    if status == 0 {
        Ok(())
    } else {
        Err(format!(
            "setrlimit({name}) refused: {}",
            std::io::Error::last_os_error()
        ))
    }
}

/// Non-Unix platforms have no `setrlimit`. This worker is only shipped on Linux;
/// elsewhere the limits cannot be established, so it refuses to run anything
/// rather than run unbounded.
#[cfg(not(unix))]
pub fn apply(_limits: Limits) -> Result<(), String> {
    Err("this platform has no setrlimit; the N1 worker refuses to run unbounded".to_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    use super::*;

    /// Applies the limits in a forked child and has the shell read them back, so
    /// the assertion is on what the kernel actually holds rather than on the call
    /// having returned zero.
    #[test]
    fn the_kernel_holds_the_limits_the_worker_asks_for() {
        let limits = Limits {
            cpu_ms: 1_000,
            memory_bytes: 64 * 1024 * 1024,
            output_bytes: 1024 * 1024,
        };
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg("ulimit -t; ulimit -v; ulimit -f")
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        // SAFETY: the closure only calls `setrlimit`, which is async-signal-safe.
        unsafe {
            command.pre_exec(move || apply(limits).map_err(std::io::Error::other));
        }
        let output = command.output().expect("spawned sh");
        assert!(output.status.success(), "sh failed: {output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines = text.lines();
        assert_eq!(
            lines.next().map(str::trim),
            Some("1"),
            "RLIMIT_CPU in seconds: {text}"
        );
        assert_eq!(
            lines.next().map(str::trim),
            Some("65536"),
            "RLIMIT_AS in KiB: {text}"
        );
        // `ulimit -f` counts 512-byte blocks in this shell: 1 MiB is 2048 of them.
        assert_eq!(
            lines.next().map(str::trim),
            Some("2048"),
            "RLIMIT_FSIZE in 512-byte blocks: {text}"
        );
    }
}
