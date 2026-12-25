//! Single-instance guard.
//!
//! The first launch claims a platform-wide lock; a later launch hands its
//! command line to the running process and exits.
//!
//! | Platform | Lock                    | Later launch reported by    |
//! | -------- | ----------------------- | --------------------------- |
//! | Linux    | a D-Bus well-known name | an `ExecuteCallback` method |
//! | macOS    | a UDS socket file       | a connection to that socket |
//! | Windows  | a named mutex           | a `WM_COPYDATA` message     |
//!
//! The lock is derived from the `app_id` passed to [`try_acquire`], which
//! should be the application's reverse-DNS identifier so it matches the
//! platform's bundle or desktop-entry identity.
//!
//! Reports arrive through [`SingleInstance::next_launch`] on whichever thread
//! the backend uses, so UI work has to hop to the event loop.

use std::sync::mpsc::{Receiver, Sender, channel};

mod framing;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
use linux as backend;
#[cfg(target_os = "macos")]
use macos as backend;
#[cfg(target_os = "windows")]
use windows as backend;

#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
)))]
mod unsupported;
#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
)))]
use unsupported as backend;

/// A command line handed over by a later launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// The arguments the later launch was started with.
    pub args: Vec<String>,
    /// The later launch's working directory, or an empty string when it could
    /// not be read as text.
    pub cwd: String,
}

/// The error of [`try_acquire`] when another instance already owns the role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyRunning;

/// Claims the single-instance role for `app_id`.
///
/// Keep the returned value for the app's lifetime: dropping it releases the
/// lock.
///
/// Returns [`AlreadyRunning`] when another instance has the role. A backend
/// failure that is not contention (no D-Bus session, no session to hand the
/// report to) logs and lets the launch continue, so the app still starts.
pub fn try_acquire(app_id: &str) -> Result<SingleInstance, AlreadyRunning> {
    let (launches, queue) = channel();
    let _guard = backend::claim(app_id, launches)?;
    Ok(SingleInstance { _guard, queue })
}

/// The claim held by the primary instance, and the launches later instances
/// report to it.
pub struct SingleInstance {
    /// Holds the platform lock; never read, dropping it is the point.
    _guard: backend::Guard,
    queue: Receiver<Launch>,
}

impl SingleInstance {
    /// Waits for the next launch, or returns `None` once the claim is gone.
    pub fn next_launch(&self) -> Option<Launch> {
        let launch = self.queue.recv().ok();
        if launch.is_none() {
            log::debug!("the single-instance feed closed; the claim is gone");
        }
        launch
    }
}

pub(crate) fn current_launch() -> Launch {
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|directory| directory.into_os_string().into_string().ok());
    // A non-UTF-8 directory is handed over as an empty string.
    if cwd.is_none() {
        log::debug!(
            "the working directory could not be read as text; the launch is \
             handed over without one"
        );
    }
    Launch {
        args: std::env::args().collect(),
        cwd: cwd.unwrap_or_default(),
    }
}

pub(crate) fn report(launches: &Sender<Launch>, launch: Launch) {
    if let Err(error) = launches.send(launch) {
        log::debug!("a launch was not handed over: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::SingleInstance;

    /// The app waits for later launches on a worker thread. On Windows the
    /// guard holds `HANDLE`/`HWND` pointers, which are `!Send` unless the backend
    /// opts in, and nothing else in the crate would catch that regression.
    #[test]
    fn the_claim_can_move_to_another_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<SingleInstance>();
    }
}
