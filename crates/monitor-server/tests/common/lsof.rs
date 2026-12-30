//! Which processes run a program, hold a file or belong to a process group, asked without
//! `ps` or `pgrep`: the Bash sandbox refuses both, while `lsof` works there. Included by
//! path by the tests that need it.
//!
//! A failure to ask is an error, never "no processes": that would let a "nothing is left
//! running" check pass without having looked.
// Each including crate uses a different part.
#![allow(dead_code)]

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

/// One process of `lsof -F` output.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub pid: u32,
    pub group: Option<u32>,
    /// One of the listed descriptors is the program text, so the file listed is being run.
    pub txt: bool,
}

/// A `p` line starts a process, then `g` is its group and each `f` names a descriptor.
/// Ids that are not positive numbers are dropped, with their process.
pub fn parse(text: &str) -> Vec<Entry> {
    let id = |s: &str| s.parse::<u32>().ok().filter(|n| *n > 0);
    let mut out: Vec<Entry> = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let mut rest = line.chars();
        let tag = rest.next();
        let rest = rest.as_str();
        if tag == Some('p') {
            let pid = id(rest);
            inside = pid.is_some();
            out.extend(pid.map(|pid| Entry {
                pid,
                group: None,
                txt: false,
            }));
        } else if let Some(e) = out.last_mut().filter(|_| inside) {
            match tag {
                Some('g') => e.group = id(rest),
                Some('f') => e.txt |= rest == "txt",
                _ => {}
            }
        }
    }
    out
}

/// lsof exits 1 when nothing matches and says nothing; anything else it could not do.
pub fn interpret(code: Option<i32>, out: &str, err: &str) -> Result<Vec<Entry>, String> {
    let nothing_matched = code == Some(1) && err.trim().is_empty();
    if code != Some(0) && !nothing_matched {
        return Err(format!("lsof failed ({code:?}): {}", err.trim()));
    }
    let found = parse(out);
    if found.is_empty() && !out.trim().is_empty() {
        return Err("lsof output was not understood".to_owned());
    }
    Ok(found)
}

/// macOS keeps lsof outside the PATH some tests run with.
fn program() -> &'static str {
    if Path::new("/usr/sbin/lsof").exists() {
        "/usr/sbin/lsof"
    } else {
        "lsof"
    }
}

/// Not every Linux machine has lsof.
pub fn installed() -> bool {
    Command::new(program()).arg("-v").output().is_ok()
}

/// `-w` drops warnings (file systems it cannot stat), so anything on stderr is a failure.
fn lsof(args: &[&OsStr]) -> Result<Vec<Entry>, String> {
    let o = Command::new(program())
        .arg("-w")
        .args(args)
        .output()
        .map_err(|e| format!("cannot run lsof: {e}"))?;
    interpret(
        o.status.code(),
        &String::from_utf8_lossy(&o.stdout),
        &String::from_utf8_lossy(&o.stderr),
    )
}

fn pids(found: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let mut v: Vec<u32> = found.into_iter().collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The processes that have `file` open. A file that does not exist has none.
fn open_entries(file: &Path) -> Result<Vec<Entry>, String> {
    match std::fs::symlink_metadata(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("cannot look at {}: {e}", file.display())),
        Ok(_) => lsof(&["-Fpf".as_ref(), "--".as_ref(), file.as_os_str()]),
    }
}

pub fn holders(file: &Path) -> Result<Vec<u32>, String> {
    Ok(pids(open_entries(file)?.into_iter().map(|e| e.pid)))
}

/// The processes running `program`, not those only reading it.
pub fn running(program: &Path) -> Result<Vec<u32>, String> {
    let found = open_entries(program)?;
    Ok(pids(found.into_iter().filter(|e| e.txt).map(|e| e.pid)))
}

/// The members of process group `pgid` still running. A zombie has no files and is not one.
/// Linux reads /proc, which is always there; elsewhere lsof is asked.
pub fn group_members(pgid: u32) -> Result<Vec<u32>, String> {
    if cfg!(target_os = "linux") {
        proc_group_members(pgid)
    } else {
        lsof_group_members(pgid)
    }
}

pub fn lsof_group_members(pgid: u32) -> Result<Vec<u32>, String> {
    let pgid = pgid.to_string();
    let args = ["-a", "-g", &pgid, "-d", "cwd", "-Fp"].map(OsStr::new);
    Ok(pids(lsof(&args)?.into_iter().map(|e| e.pid)))
}

pub fn proc_group_members(pgid: u32) -> Result<Vec<u32>, String> {
    let entries = std::fs::read_dir("/proc").map_err(|e| format!("cannot read /proc: {e}"))?;
    Ok(pids(entries.flatten().filter_map(|entry| {
        let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
        // A process that ended since the listing has no stat left to read.
        let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
        // "pid (name) state ppid pgrp ...", and the name may hold spaces or brackets.
        let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
        let state = fields.next()?;
        let group: u32 = fields.nth(1)?.parse().ok()?;
        (group == pgid && !matches!(state, "Z" | "X")).then_some(pid)
    })))
}
