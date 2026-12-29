//! Where tests make the short folders that hold their Unix sockets. Included by path by
//! the binary crate's tests and by the integration tests that need it.

use std::path::{Path, PathBuf};

/// The Bash sandbox refuses writes in `/tmp` and gives its own short temp path. Outside it
/// `/tmp` is used: macOS's own temp path leaves too little of a socket path's 103 bytes.
pub fn short_base(sandboxed: bool, temp: &Path) -> PathBuf {
    if sandboxed {
        temp.to_path_buf()
    } else {
        PathBuf::from("/tmp")
    }
}

/// Whether the tests run inside the Bash sandbox.
pub fn sandboxed() -> bool {
    std::env::var_os("SANDBOX_RUNTIME").is_some()
}

/// A new folder with this prefix, short enough to hold a Unix socket.
pub fn short_folder(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(short_base(sandboxed(), &std::env::temp_dir()))
        .unwrap()
}
