//! Display rendering results on windows.
pub mod compositor;
#[cfg(target_os = "macos")]
mod metal;

pub use compositor::{Compositor, Surface};
