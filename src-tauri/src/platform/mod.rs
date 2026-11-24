//! OS-specific primitives. v1 is Windows-only; macOS would add `mac.rs`.
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;
