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
        writeln!(file, "{}", serde_json::to_string(value)?)?;
        Ok(())
    }

    pub fn read_all(&self, lane: &str) -> Result<Vec<serde_json::Value>> {
        let path = self.path(lane);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let reader = BufReader::new(fs::File::open(&path)?);
        let mut out = Vec::new();
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            out.push(
                serde_json::from_str(&line)
                    .with_context(|| format!("malformed line in {}", path.display()))?,
            );
        }
        Ok(out)
    }
}
