//! Configuration schema, defaults and loading for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities and
//! `docs/CONFIG.md` for the user-facing reference.

pub mod action;
pub mod color;
pub mod platform;
mod util;

pub use action::Action;
pub use color::{ParseColorError, Rgb};
pub use platform::Platform;
