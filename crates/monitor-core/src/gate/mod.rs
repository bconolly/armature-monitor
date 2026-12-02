//! Plan gate domain: blob hash, approval marker, gate state and nonce lifecycle. Pure, no IO.

pub mod hash;
pub mod marker;
pub mod state;

pub use hash::BlobHash;
pub use marker::{ApprovalDate, Marker};
pub use state::{derive_gate, GateState};
