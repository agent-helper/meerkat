//! SIGINT, SIGTERM and SIGHUP reach `serve` as plain calls on one thread: they are blocked in
//! every thread and taken with `sigwait`, so no handler ever runs inside the Host, and its
//! cleanup happens in the normal control flow. Child processes start with an empty signal
//! mask (`std::process::Command` resets it).

use std::io;

/// Blocks the signals and calls `notify` with each one that arrives. Call it before the
/// process starts any other thread: threads started earlier keep the default handling.
pub fn forward(notify: impl Fn(i32) + Send + 'static) -> io::Result<()> {
    // SAFETY: the set is initialized by sigemptyset before use, and pthread_sigmask and
    // sigwait only read it.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::sigaddset(&mut set, signal);
        }
        let error = libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error));
        }
        set
    };
    std::thread::Builder::new()
        .name("meerkat-signals".into())
        .spawn(move || {
            loop {
                let mut signal = 0;
                // SAFETY: `set` is a valid, initialized signal set; `signal` is writable.
                if unsafe { libc::sigwait(&set, &mut signal) } == 0 {
                    notify(signal);
                }
            }
        })?;
    Ok(())
}
