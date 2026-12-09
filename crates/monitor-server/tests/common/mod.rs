//! Shared by the browser tests: a real server on a temp project, and a headless Chrome.
// Each test binary uses a different part of this module.
#![allow(dead_code)]

pub mod browser;
pub mod rig;
pub mod scene;
pub mod shared;
