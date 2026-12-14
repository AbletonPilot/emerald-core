//! Data models and types
//!
//! Core data structures used throughout Emerald Core

mod cleanup;
mod duration_serde;
mod junk;
pub mod protection;
mod scan;
mod system;

pub use cleanup::*;
pub use junk::*;
pub use protection::*;
pub use scan::*;
pub use system::*;
