//! Plan gate domain: blob hash, approval marker, gate state and nonce lifecycle. Pure, no IO.

pub mod approval;
pub mod hash;
pub mod label;
pub mod marker;
pub mod nonce;
pub mod state;
pub mod tick;

pub use hash::BlobHash;
pub use label::{label, Control, GateLabel};
pub use marker::{ApprovalDate, Marker};
pub use nonce::{
    nonce_age_ms, ClockPair, IdTooShort, NonceBook, NonceError, NonceStatus, Redeemed, MIN_ID_LEN,
    NONCE_TTL_MS,
};
pub use state::{derive_gate, gate_from_read, GateState};
