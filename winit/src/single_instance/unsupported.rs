//! Single-instance guard for a platform that has none: there is no lock to take,
//! so every launch claims the role and none is reported to another.

use std::sync::mpsc::Sender;

use super::{AlreadyRunning, Launch};

pub(crate) fn claim(
    _app_id: &str,
    _launches: Sender<Launch>,
) -> Result<Guard, AlreadyRunning> {
    log::warn!(
        "single instance is not supported on this platform; every launch \
         starts a new window"
    );
    Ok(Guard)
}

/// Holds nothing: the platform has no lock to keep, and nothing can be reported
/// to it.
pub(crate) struct Guard;
