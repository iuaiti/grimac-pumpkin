//! Persistent append-only JSONL violation database mirroring GrimAC `ViolationDatabase`
//! (supports `/grim log`, `/grim history`, `/grim history copy`, `/grim history migrate`).

use std::collections::{HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::latency::now_millis;

const MAX_MEMORY_RECORDS: usize = 50_000;

/// Single persisted anticheat violation entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViolationRecord {
    pub timestamp_ms: u64,
    pub player_uuid: Uuid,
    pub player_name: String,
    pub check_name: String,
    pub vl: usize,
    pub verbose: String,
    pub client_version: String,
    pub ping_ms: i64,
}

impl ViolationRecord {
    #[must_use]
    pub fn new(
        player_uuid: Uuid,
        player_name: String,
        check_name: String,
        vl: usize,
        verbose: String,
        ping_ms: i64,
    ) -> Self {
        Self {
            timestamp_ms: now_millis(),
            player_uuid,
            player_name,
            check_name,
            vl,
            verbose,
            client_version: "26.4.1".to_owned(),
            ping_ms,
        }
    }
}

/// Thread-safe append-only JSONL violation store with in-memory ring cache
/// and persistent repeat-offender kick tracking (`offenders.json`).
pub struct ViolationStore {
    path: PathBuf,
    offenders_path: PathBuf,
    persist_to_fs: bool,
    records: Mutex<VecDeque<ViolationRecord>>,
    kicked_players: Mutex<HashSet<Uuid>>,
    pending_jsonl: Mutex<Vec<String>>,
    dirty_offenders: Mutex<bool>,
}

impl ViolationStore {
    /// Open or initialize `violations.jsonl` at `path`, loading existing entries best-effort.
    #[must_use]
    pub fn open(path: PathBuf) -> Self {
        let mut loaded = VecDeque::new();
        if let Ok(file) = fs::File::open(&path) {
            for line in BufReader::new(file).lines().map_while(Result::ok) {
                if let Ok(rec) = serde_json::from_str::<ViolationRecord>(&line) {
                    if loaded.len() >= MAX_MEMORY_RECORDS {
                        loaded.pop_front();
                    }
                    loaded.push_back(rec);
                }
            }
        }
        let offenders_path = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("offenders.json");
        let kicked: HashSet<Uuid> = fs::read_to_string(&offenders_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<Uuid>>(&s).ok())
            .map(|v| v.into_iter().collect())
            .unwrap_or_default();
        Self {
            path,
            offenders_path,
            persist_to_fs: true,
            records: Mutex::new(loaded),
            kicked_players: Mutex::new(kicked),
            pending_jsonl: Mutex::new(Vec::new()),
            dirty_offenders: Mutex::new(false),
        }
    }

    /// Initialize an in-memory store pre-loaded from host-managed files (e.g. Calcite `data_folder`).
    /// Writes are buffered in `pending_jsonl` / `dirty_offenders` so the host shell can flush them
    /// without invoking `std::fs` (which is unavailable on `wasm32-unknown-unknown`).
    #[must_use]
    pub fn from_host_files(
        display_path: PathBuf,
        violations_jsonl: Option<&str>,
        offenders_json: Option<&str>,
    ) -> Self {
        let mut loaded = VecDeque::new();
        if let Some(text) = violations_jsonl {
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(rec) = serde_json::from_str::<ViolationRecord>(trimmed) {
                    if loaded.len() >= MAX_MEMORY_RECORDS {
                        loaded.pop_front();
                    }
                    loaded.push_back(rec);
                }
            }
        }
        let kicked: HashSet<Uuid> = offenders_json
            .and_then(|s| serde_json::from_str::<Vec<Uuid>>(s).ok())
            .map(|v| v.into_iter().collect())
            .unwrap_or_default();
        let offenders_path = display_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("offenders.json");
        Self {
            path: display_path,
            offenders_path,
            persist_to_fs: false,
            records: Mutex::new(loaded),
            kicked_players: Mutex::new(kicked),
            pending_jsonl: Mutex::new(Vec::new()),
            dirty_offenders: Mutex::new(false),
        }
    }

    /// Drain serialized JSONL lines queued since the last flush (for host-managed persistence).
    #[must_use]
    pub fn drain_pending_jsonl(&self) -> Vec<String> {
        self.pending_jsonl
            .lock()
            .map_or_else(|_| Vec::new(), |mut g| std::mem::take(&mut *g))
    }

    /// Return pretty JSON for `offenders.json` if `mark_kicked` updated it since the last flush.
    #[must_use]
    pub fn take_dirty_offenders_json(&self) -> Option<String> {
        let mut dirty = self.dirty_offenders.lock().ok()?;
        if !*dirty {
            return None;
        }
        *dirty = false;
        drop(dirty);
        let list: Vec<Uuid> = self.kicked_players.lock().ok()?.iter().copied().collect();
        serde_json::to_string_pretty(&list).ok()
    }

    /// Export all in-memory records into a JSONL string (for host-managed `/grim history copy`).
    pub fn export_jsonl(&self) -> Result<(usize, String), String> {
        let snapshot: Vec<ViolationRecord> = self
            .records
            .lock()
            .map_err(|_| "violation store lock poisoned".to_owned())?
            .iter()
            .cloned()
            .collect();
        let mut out = String::new();
        for rec in &snapshot {
            let line = serde_json::to_string(rec)
                .map_err(|e| format!("failed to serialize record: {e}"))?;
            out.push_str(&line);
            out.push('\n');
        }
        Ok((snapshot.len(), out))
    }

    /// Import records from a JSONL string (for host-managed `/grim history migrate`).
    #[must_use]
    pub fn import_jsonl(&self, text: &str) -> usize {
        let mut imported = 0_usize;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<ViolationRecord>(trimmed) {
                self.record(rec);
                imported += 1;
            }
        }
        imported
    }

    #[must_use]
    pub fn was_kicked(&self, uuid: Uuid) -> bool {
        self.kicked_players
            .lock()
            .is_ok_and(|g| g.contains(&uuid))
    }

    #[must_use]
    pub fn kicked_count(&self) -> usize {
        self.kicked_players.lock().map_or(0, |g| g.len())
    }

    pub fn mark_kicked(&self, uuid: Uuid) {
        let snapshot: Option<Vec<Uuid>> = self.kicked_players.lock().ok().map(|mut g| {
            g.insert(uuid);
            g.iter().copied().collect()
        });
        if self.persist_to_fs {
            if let Some(list) = snapshot {
                if let Some(parent) = self.offenders_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Ok(json) = serde_json::to_string_pretty(&list) {
                    let _ = fs::write(&self.offenders_path, json);
                }
            }
        } else if let Ok(mut dirty) = self.dirty_offenders.lock() {
            *dirty = true;
        }
    }

    pub fn record(&self, rec: ViolationRecord) {
        if let Ok(line) = serde_json::to_string(&rec) {
            if self.persist_to_fs {
                if let Some(parent) = self.path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Ok(file) = OpenOptions::new().create(true).append(true).open(&self.path) {
                    let mut writer = BufWriter::new(file);
                    let _ = writeln!(writer, "{line}");
                    let _ = writer.flush();
                }
            } else if let Ok(mut pending) = self.pending_jsonl.lock() {
                pending.push(line);
            }
        }
        if let Ok(mut guard) = self.records.lock() {
            if guard.len() >= MAX_MEMORY_RECORDS {
                guard.pop_front();
            }
            guard.push_back(rec);
        }
    }

    #[must_use]
    pub fn total_count(&self) -> usize {
        self.records.lock().map_or(0, |g| g.len())
    }

    #[must_use]
    pub fn recent_logs(&self, page: usize, per_page: usize) -> (Vec<ViolationRecord>, usize) {
        let per = per_page.max(1);
        let p = page.max(1);
        let Ok(guard) = self.records.lock() else {
            return (Vec::new(), 0);
        };
        let total = guard.len();
        let skip = (p - 1).saturating_mul(per);
        let items = guard.iter().rev().skip(skip).take(per).cloned().collect();
        (items, total)
    }

    #[must_use]
    pub fn history(&self, player_name: &str, page: usize, per_page: usize) -> (Vec<ViolationRecord>, usize) {
        let per = per_page.max(1);
        let p = page.max(1);
        let Ok(guard) = self.records.lock() else {
            return (Vec::new(), 0);
        };
        let needle = player_name.to_ascii_lowercase();
        let filtered: Vec<&ViolationRecord> = guard
            .iter()
            .rev()
            .filter(|r| r.player_name.to_ascii_lowercase() == needle)
            .collect();
        let total = filtered.len();
        let skip = (p - 1).saturating_mul(per);
        let items = filtered.into_iter().skip(skip).take(per).cloned().collect();
        (items, total)
    }

    /// Export all in-memory records to `dest` as JSONL (`/grim history copy`).
    pub fn copy_to(&self, dest: &Path) -> Result<usize, String> {
        let snapshot: Vec<ViolationRecord> = self
            .records
            .lock()
            .map_err(|_| "violation store lock poisoned".to_owned())?
            .iter()
            .cloned()
            .collect();
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("failed to create dir: {e}"))?;
        }
        let file = fs::File::create(dest).map_err(|e| format!("failed to create export: {e}"))?;
        let mut writer = BufWriter::new(file);
        for rec in &snapshot {
            let line = serde_json::to_string(rec)
                .map_err(|e| format!("failed to serialize record: {e}"))?;
            writeln!(writer, "{line}").map_err(|e| format!("failed to write export: {e}"))?;
        }
        writer
            .flush()
            .map_err(|e| format!("failed to flush export: {e}"))?;
        Ok(snapshot.len())
    }

    /// Import records from another JSONL file (`/grim history migrate`).
    pub fn migrate_from(&self, src: &Path) -> Result<usize, String> {
        let file = fs::File::open(src).map_err(|e| format!("failed to open source: {e}"))?;
        let mut imported = 0_usize;
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<ViolationRecord>(trimmed) {
                self.record(rec);
                imported += 1;
            }
        }
        Ok(imported)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}
