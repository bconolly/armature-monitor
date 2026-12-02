//! Plan gate domain: blob hash, approval marker, gate state and nonce lifecycle. Pure, no IO.

pub mod approval;
pub mod hash;
pub mod marker;
pub mod nonce;
pub mod state;
pub mod tick;

pub use hash::BlobHash;
pub use marker::{ApprovalDate, Marker};
pub use nonce::{
    IdTooShort, NonceBook, NonceError, NonceStatus, Redeemed, MIN_ID_LEN, NONCE_TTL_MS,
};
pub use state::{derive_gate, GateState};
