//! Filesystem plan store under the canonical `docs/plan/`.
//!
//! Every operation resolves the name against the allow-list, refuses links and
//! multiply-linked files, and writes by temp file and rename. The mutex only
//! serialises this process's writes; an agent's own edit can still land between
//! the re-read and the rename, a residual window of microseconds.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use monitor_core::gate::{BlobHash, Marker};

use crate::ports::{
    is_allowed_doc_name, AuditLine, AuditLog, Doc, PlanStore, StoreError, DOC_NAMES,
};

/// Largest document read or written.
pub const MAX_DOC_BYTES: u64 = 2 * 1024 * 1024;
const MARKER_NAME: &str = "APPROVED";

pub struct FsPlanStore {
    /// Canonical `<project>/docs/plan`.
    dir: PathBuf,
    lock: Mutex<()>,
    audit: Arc<dyn AuditLog>,
    seq: AtomicU64,
}

fn io(e: std::io::Error) -> StoreError {
    StoreError::Io(e.kind())
}

impl FsPlanStore {
    /// Fails with `Unsafe` unless `docs` and `docs/plan` are real directories
    /// and the canonical plan directory lies inside the canonical project.
    pub fn new(project: &Path, audit: Arc<dyn AuditLog>) -> Result<Self, StoreError> {
        let project = fs::canonicalize(project).map_err(io)?;
        let mut dir = project.clone();
        for part in ["docs", "plan"] {
            dir.push(part);
            let m = fs::symlink_metadata(&dir).map_err(io)?;
            if !m.is_dir() {
                return Err(StoreError::Unsafe);
            }
        }
        let dir = fs::canonicalize(&dir).map_err(io)?;
        if !dir.starts_with(&project) {
            return Err(StoreError::Unsafe);
        }
        Ok(Self {
            dir,
            lock: Mutex::new(()),
            audit,
            seq: AtomicU64::new(0),
        })
    }

    /// The directory must still resolve to itself: a swap for a link after
    /// start is refused.
    fn check_dir(&self) -> Result<(), StoreError> {
        match fs::canonicalize(&self.dir) {
            Ok(p) if p == self.dir => Ok(()),
            Ok(_) => Err(StoreError::Unsafe),
            Err(e) => Err(io(e)),
        }
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Reads a regular, singly linked file by a handle whose identity matches
    /// the `symlink_metadata` taken first, so a swap in between is refused.
    fn read_file(&self, file: &str) -> Result<Vec<u8>, StoreError> {
        self.check_dir()?;
        let path = self.dir.join(file);
        let before = fs::symlink_metadata(&path).map_err(missing_or_io)?;
        check_file(&before)?;
        let f = File::open(&path).map_err(io)?;
        let after = f.metadata().map_err(io)?;
        if (after.dev(), after.ino()) != (before.dev(), before.ino()) {
            return Err(StoreError::Unsafe);
        }
        let mut buf = Vec::new();
        f.take(MAX_DOC_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(io)?;
        if buf.len() as u64 > MAX_DOC_BYTES {
            return Err(StoreError::TooLarge);
        }
        Ok(buf)
    }

    /// Temp file in the same directory, `sync_all`, rename, directory sync.
    /// `mode` is the existing file's permission bits, if any.
    fn replace(&self, file: &str, bytes: &[u8], mode: Option<u32>) -> Result<(), StoreError> {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .dir
            .join(format!(".{file}.{}.{n}.tmp", std::process::id()));
        let mut opts = OpenOptions::new();
        opts.write(true)
            .create_new(true)
            .mode(mode.unwrap_or(0o644));
        let mut f = opts.open(&tmp).map_err(io)?;
        let done = f
            .write_all(bytes)
            .and_then(|()| f.sync_all())
            .and_then(|()| fs::rename(&tmp, self.dir.join(file)));
        if let Err(e) = done {
            let _ = fs::remove_file(&tmp);
            return Err(io(e));
        }
        File::open(&self.dir).and_then(|d| d.sync_all()).map_err(io)
    }
}

fn missing_or_io(e: std::io::Error) -> StoreError {
    if e.kind() == std::io::ErrorKind::NotFound {
        StoreError::Missing
    } else {
        io(e)
    }
}

fn check_file(m: &Metadata) -> Result<(), StoreError> {
    if !m.is_file() || m.nlink() != 1 {
        return Err(StoreError::Unsafe);
    }
    if m.len() > MAX_DOC_BYTES {
        return Err(StoreError::TooLarge);
    }
    Ok(())
}

impl PlanStore for FsPlanStore {
    fn present(&self) -> bool {
        self.read("plan.md").is_ok()
    }

    fn list(&self) -> Vec<&'static str> {
        DOC_NAMES
            .into_iter()
            .filter(|n| self.read(n).is_ok())
            .collect()
    }

    fn read(&self, name: &str) -> Result<Doc, StoreError> {
        if !is_allowed_doc_name(name) {
            return Err(StoreError::NameNotAllowed);
        }
        let bytes = self.read_file(name)?;
        let hash = BlobHash::of_blob(&bytes);
        Ok(Doc { bytes, hash })
    }

    fn compare_and_write(
        &self,
        name: &str,
        bytes: &[u8],
        base: &BlobHash,
    ) -> Result<BlobHash, StoreError> {
        if !is_allowed_doc_name(name) {
            return Err(StoreError::NameNotAllowed);
        }
        if bytes.len() as u64 > MAX_DOC_BYTES {
            return Err(StoreError::TooLarge);
        }
        let _g = self.guard();
        let current = BlobHash::of_blob(&self.read_file(name)?);
        if &current != base {
            return Err(StoreError::Conflict { current });
        }
        let mode = fs::symlink_metadata(self.dir.join(name))
            .map_err(io)?
            .mode()
            & 0o777;
        self.replace(name, bytes, Some(mode))?;
        let new = BlobHash::of_blob(bytes);
        self.audit.record(AuditLine(format!(
            "plan-write {name} {}->{}",
            current.short(),
            new.short()
        )));
        Ok(new)
    }

    fn read_marker(&self) -> Result<Option<Vec<u8>>, StoreError> {
        match self.read_file(MARKER_NAME) {
            Ok(b) => Ok(Some(b)),
            Err(StoreError::Missing) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn write_marker(&self, marker: &Marker) -> Result<(), StoreError> {
        let _g = self.guard();
        self.check_dir()?;
        match fs::symlink_metadata(self.dir.join(MARKER_NAME)) {
            Ok(m) => check_file(&m)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(e)),
        }
        self.replace(MARKER_NAME, marker.format().as_bytes(), None)
    }
}
