//! Audit log written as one line per record to the operator's diagnostic
//! stream (stderr in the binary). Records are names and short hashes only.

use std::io::Write;
use std::sync::{Arc, Mutex};

use crate::ports::{AuditLine, AuditLog};

pub struct StreamAudit {
    out: Arc<Mutex<dyn Write + Send>>,
}

impl StreamAudit {
    pub fn new(out: Arc<Mutex<dyn Write + Send>>) -> Self {
        Self { out }
    }
}

impl AuditLog for StreamAudit {
    fn record(&self, line: AuditLine) {
        // Control characters would let a value forge a second log line.
        let clean: String = super::log::visible(&line.0).collect();
        if let Ok(mut out) = self.out.lock() {
            let _ = writeln!(out, "armature-monitor: audit {clean}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink() -> (Arc<Mutex<Vec<u8>>>, StreamAudit) {
        let buf = Arc::new(Mutex::new(Vec::new()));
        (buf.clone(), StreamAudit::new(buf))
    }

    fn text(buf: &Arc<Mutex<Vec<u8>>>) -> String {
        String::from_utf8(buf.lock().unwrap().clone()).unwrap()
    }

    #[test]
    fn each_record_is_one_prefixed_line() {
        let (buf, audit) = sink();
        audit.record(AuditLine("plan-write plan.md abcd1234->ef567890".into()));
        audit.record(AuditLine("gate-approve abcd1234 03/12/2026".into()));
        assert_eq!(
            text(&buf),
            "armature-monitor: audit plan-write plan.md abcd1234->ef567890\n\
             armature-monitor: audit gate-approve abcd1234 03/12/2026\n"
        );
    }

    #[test]
    fn a_record_cannot_forge_a_second_line() {
        let (buf, audit) = sink();
        audit.record(AuditLine("a\nfake line\r\u{1b}[2J".into()));
        let t = text(&buf);
        assert_eq!(t.lines().count(), 1, "{t:?}");
        assert!(!t.contains('\u{1b}'));
    }

    #[test]
    fn a_record_loses_line_separators_and_bidi_marks() {
        let (buf, audit) = sink();
        audit.record(AuditLine("a\u{2028}b\u{2029}c\u{202e}d".into()));
        assert_eq!(text(&buf), "armature-monitor: audit abcd\n");
    }

    #[test]
    fn a_poisoned_or_failing_sink_never_panics() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("closed"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        StreamAudit::new(Arc::new(Mutex::new(Broken))).record(AuditLine("x".into()));
    }
}
