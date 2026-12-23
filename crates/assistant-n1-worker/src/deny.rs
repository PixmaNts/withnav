//! What the process takes away from itself before it runs a program: files, sockets and other
//! programs. The interpreter gives none of them; this holds if the interpreter has a fault.
//!
//! Landlock and seccomp need no privilege. A kernel without them leaves the process with the
//! interpreter's own confinement, as before: the host asks [`probe`] at its start and says so.

use crate::call::Held;

/// Denies everything this machine lets a process deny itself.
pub fn everything() {
    #[cfg(target_os = "linux")]
    linux::everything();
}

/// Tries each thing from this process, and says which the kernel refused.
#[must_use]
pub fn probe() -> Held {
    let refused = |error: Option<std::io::Error>| {
        error.is_some_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
    };
    Held {
        files: refused(std::fs::File::open("/proc/self/status").err())
            && refused(std::fs::read_dir("/").err()),
        sockets: refused(std::net::TcpListener::bind("127.0.0.1:0").err()),
        programs: refused(std::process::Command::new("/bin/true").spawn().err()),
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use libc::{c_long, c_ulong, sock_filter, sock_fprog};

    /// What a program that computes and talks on its open pipes needs, and nothing that names a
    /// file, a socket or another process. Anything else answers `EPERM`.
    const ALLOWED: &[c_long] = &[
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_readv,
        libc::SYS_writev,
        libc::SYS_close,
        libc::SYS_fstat,
        libc::SYS_lseek,
        libc::SYS_mmap,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_mprotect,
        libc::SYS_madvise,
        libc::SYS_brk,
        libc::SYS_futex,
        libc::SYS_sched_yield,
        libc::SYS_nanosleep,
        libc::SYS_clock_nanosleep,
        libc::SYS_clock_gettime,
        libc::SYS_getrandom,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_tgkill,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        libc::SYS_restart_syscall,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ];

    /// The architecture the kernel reports for this build's calls (`linux/audit.h`).
    #[cfg(target_arch = "x86_64")]
    const ARCHITECTURE: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const ARCHITECTURE: u32 = 0xC000_00B7;
    /// On another machine the filter would compare numbers it does not know: none is set.
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    const ARCHITECTURE: u32 = 0;

    const LOAD_WORD: u16 = 0x20;
    const JUMP_IF_EQUAL: u16 = 0x15;
    const RETURN: u16 = 0x06;
    const ALLOW: u32 = 0x7fff_0000;
    const REFUSE: u32 = 0x0005_0000 | libc::EPERM as u32;

    pub(super) fn everything() {
        // SAFETY: `prctl` with this option takes plain integers and touches no memory.
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            return;
        }
        landlock();
        if ARCHITECTURE != 0 {
            seccomp();
        }
    }

    fn step(code: u16, jt: u8, jf: u8, k: u32) -> sock_filter {
        sock_filter { code, jt, jf, k }
    }

    fn seccomp() {
        let mut filter = vec![
            // The architecture, then the number of the call (`struct seccomp_data`).
            step(LOAD_WORD, 0, 0, 4),
            step(JUMP_IF_EQUAL, 1, 0, ARCHITECTURE),
            step(RETURN, 0, 0, REFUSE),
            step(LOAD_WORD, 0, 0, 0),
        ];
        for call in ALLOWED {
            let Ok(number) = u32::try_from(*call) else {
                return;
            };
            filter.push(step(JUMP_IF_EQUAL, 0, 1, number));
            filter.push(step(RETURN, 0, 0, ALLOW));
        }
        filter.push(step(RETURN, 0, 0, REFUSE));
        let Ok(len) = u16::try_from(filter.len()) else {
            return;
        };
        let program = sock_fprog {
            len,
            filter: filter.as_mut_ptr(),
        };
        // SAFETY: `program` points at `filter`, alive for the call, which copies it.
        unsafe {
            libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER as c_ulong,
                &raw const program,
                0,
                0,
            );
        }
    }

    /// `struct landlock_ruleset_attr` up to the network rights.
    #[repr(C)]
    struct Ruleset {
        files: u64,
        network: u64,
    }

    /// A ruleset that handles every right this kernel knows and allows none.
    fn landlock() {
        const VERSION: c_long = 1;
        // SAFETY: with this flag the kernel only answers the version it speaks.
        let version = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<Ruleset>(),
                0usize,
                VERSION,
            )
        };
        let files: u64 = match version {
            1 => 13,
            2 => 14,
            3 | 4 => 15,
            newer if newer >= 5 => 16,
            _ => return,
        };
        let rules = Ruleset {
            files: (1 << files) - 1,
            network: 0b11,
        };
        // Before version 4 the kernel knows the first field alone.
        let size = if version >= 4 { 16usize } else { 8 };
        // SAFETY: `rules` is alive for the call and at least `size` bytes long.
        let set = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &raw const rules,
                size,
                0 as c_long,
            )
        };
        if set >= 0 {
            // SAFETY: `set` is the descriptor the kernel just gave.
            unsafe {
                libc::syscall(libc::SYS_landlock_restrict_self, set, 0 as c_long);
            }
        }
    }
}
