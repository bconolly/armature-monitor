//! The gate control and the approval dialog.

// A sibling file, not a `gate/` directory: the markup scan in `lib.rs` reads `src` flat.
#[path = "gate_reply.rs"]
mod reply;

pub use reply::{
    approve_body, parse_approve_reply, parse_dialog_reply, ApproveError, LoadError, Opened,
};
