//! Pure event model for the Armature Monitor. No IO; wasm32-compatible.

mod activity;
pub mod anim;
pub mod announce;
pub mod code_view;
pub mod connection;
pub mod contrast;
pub mod diff;
pub mod editor;
mod event;
pub mod gate;
pub mod highlight;
pub mod ingest;
pub mod lane;
pub mod palette;
pub mod persona;
pub mod plan;
pub mod plugin;
mod progress;
pub mod redact;
pub mod scene;

pub use activity::*;
pub use event::*;
pub use progress::parse_progress;
