use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::PathBuf,
};

use anyhow::{Context, Result};

pub const EVENTS: &str = "events.jsonl";
pub const CANDIDATES: &str = "candidates.jsonl";
pub const COMMITTED: &str = "committed.jsonl";
pub const MANDATES: &str = "mandates.jsonl";
pub const EDGES: &str = "edges.jsonl";
pub const AUDIT: &str = "audit.jsonl";

/// Append-only JSONL storage. Every lane is a flat file the principal can
/// read, diff, and edit with a text editor; the gateway keeps no hidden state.
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir)
            .with_context(|| format!("creating data dir {}", dir.display()))?;
        Ok(Self { dir })
    }

    pub fn path(&self, lane: &str) -> PathBuf {
        self.dir.join(lane)
    }

    pub fn append(&self, lane: &str, value: &serde_json::Value) -> Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(lane))?;
        // Serialize the record and its newline into one buffer and issue a
        // single write. With O_APPEND a lone write(2) is atomic, so this
        // keeps concurrent appends from interleaving a payload and a
        // newline into a corrupt line. (Cross-process safety still assumes
        // one writer per data dir; see README.)
        let mut line = serde_json::to_string(value)?;
        line.push('\n');
        file.write_all(line.as_bytes())?;
        Ok(())
    }

    /// Read a lane, skipping malformed lines rather than failing the whole
    /// read. A single hand-edit typo must not disable a lane; the contract
    /// says treat a malformed record as absent, not as a poison pill.
    /// Returns the parsed values and the count of lines that were skipped.
    pub fn read_lane(&self, lane: &str) -> Result<(Vec<serde_json::Value>, usize)> {
        let path = self.path(lane);
        if !path.exists() {
            return Ok((Vec::new(), 0));
        }
        let reader = BufReader::new(fs::File::open(&path)?);
        let mut out = Vec::new();
        let mut skipped = 0usize;
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str(&line) {
                Ok(v) => out.push(v),
                Err(e) => {
                    tracing::warn!("skipping malformed line in {}: {e}", path.display());
                    skipped += 1;
                }
            }
        }
        Ok((out, skipped))
    }

    /// Convenience wrapper when the caller does not need the skipped count.
    pub fn read_all(&self, lane: &str) -> Result<Vec<serde_json::Value>> {
        Ok(self.read_lane(lane)?.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (Store, PathBuf) {
        // Unique dir without Math.random/SystemTime: derive from an atomic
        // counter so parallel tests don't collide.
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("manda-test-{}-{n}", std::process::id()));
        (Store::new(dir.clone()).unwrap(), dir)
    }

    #[test]
    fn append_then_read_roundtrips() {
        let (s, dir) = temp_store();
        s.append("t.jsonl", &serde_json::json!({ "a": 1 })).unwrap();
        s.append("t.jsonl", &serde_json::json!({ "a": 2 })).unwrap();
        let (rows, skipped) = s.read_lane("t.jsonl").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(skipped, 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn read_lane_skips_malformed_and_counts_them() {
        let (s, dir) = temp_store();
        let path = s.path("t.jsonl");
        // Two valid records around one broken line — the broken one must be
        // skipped, not abort the whole read (the mandate-poison scenario).
        fs::write(&path, "{\"a\":1}\nnot json{{\n{\"a\":2}\n").unwrap();
        let (rows, skipped) = s.read_lane("t.jsonl").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(skipped, 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn read_lane_on_missing_file_is_empty() {
        let (s, dir) = temp_store();
        let (rows, skipped) = s.read_lane("absent.jsonl").unwrap();
        assert!(rows.is_empty());
        assert_eq!(skipped, 0);
        let _ = fs::remove_dir_all(dir);
    }
}
