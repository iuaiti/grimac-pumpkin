//! Latency-compensated real-time task queue (`LatencyUtils`) and transaction/ping
//! tracker (`GrimPlayer` transaction methods + `TransactionOrder` detection).

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Current monotonic-ish timestamp in nanoseconds (process-relative via `OnceLock<Instant>`).
#[must_use]
pub fn now_nanos() -> i64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let epoch = EPOCH.get_or_init(Instant::now);
    epoch.elapsed().as_nanos().min(i64::MAX as u128) as i64
}

/// Current epoch timestamp in milliseconds.
#[must_use]
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
}

/// Deferred state mutation keyed by transaction ID.
pub enum LatencyTask {
    /// Update entity/world/player flag via callback on a `GrimPlayer` state bucket.
    WorldBlock {
        x: i32,
        y: i32,
        z: i32,
        state_id: u16,
    },
    UnloadChunk {
        cx: i32,
        cz: i32,
    },
    LoadChunk(crate::world::ChunkColumn),
    MultiBlockUpdate(Vec<(i32, i32, i32, u16)>),
    SpawnEntity(crate::outbound::DecodedSpawnEntity),
    MoveEntityDelta(crate::outbound::DecodedEntityMove),
    RotateEntity {
        entity_id: i32,
        yaw: f32,
        pitch: f32,
    },
    TeleportEntity(crate::outbound::DecodedEntityTeleport),
    SyncEntityPos(crate::outbound::DecodedEntityPosSync),
    RemoveEntities(Vec<i32>),
    SetPassengers {
        vehicle_id: i32,
        passengers: Vec<i32>,
    },
    UpdateAttributes {
        entity_id: i32,
        attrs: Vec<crate::outbound::DecodedAttribute>,
    },
    UpdateMobEffect {
        entity_id: i32,
        effect_id: i32,
        amplifier: i32,
    },
    RemoveMobEffect {
        entity_id: i32,
        effect_id: i32,
    },
    SetCamera(i32),
    SetDimension {
        entity_id: Option<i32>,
        min_y: i32,
        height: i32,
        gamemode: pumpkin_util::GameMode,
        data_kept: u8,
        is_respawn: bool,
    },
    SetInventorySlot {
        window_id: i32,
        state_id: i32,
        slot: i32,
        direct: bool,
        item: crate::entities::TrackedItem,
    },
    SetInventoryContent {
        window_id: i32,
        state_id: i32,
        items: Vec<crate::entities::TrackedItem>,
    },
    SetHeldSlot(i32),
    CloseContainer,
    InitBorder(crate::outbound::DecodedInitBorder),
    SetRaining(bool),
    SetAbilities {
        can_fly: bool,
        is_flying: bool,
    },
    SetGameMode(pumpkin_util::GameMode),
    SetShowsDeathScreen(bool),
    SetInBed {
        in_bed: bool,
        pos: Option<(f64, f64, f64)>,
    },
    SetMetadataFlags {
        is_gliding: Option<bool>,
        is_swimming: Option<bool>,
        is_sprinting: Option<bool>,
        has_gravity: Option<bool>,
        frozen_ticks: Option<i32>,
        is_riptide: Option<bool>,
        active_use: Option<(bool, bool)>, // (is_active, is_offhand)
        marked_tx: i32,
    },
    SetFood(i32),
    SetDead(bool),
    SetServerOpenedInventory(bool),
    SetSlowedByUsingItem(bool),
    ConfirmPrediction(i32),
    Custom(Box<dyn FnOnce() + Send>),
}

/// Exact two-pass queue mirroring `LatencyUtils.java`.
///
/// Crucial GrimAC invariant: tasks scheduled at `tx + 1` stay queued when `received == tx`
/// so the queue scans past them in case an earlier-tx task was appended afterwards.
pub struct LatencyQueue {
    inner: Mutex<VecDeque<(i32, LatencyTask)>>,
}

impl Default for LatencyQueue {
    fn default() -> Self {
        Self {
            inner: Mutex::new(VecDeque::new()),
        }
    }
}

impl LatencyQueue {
    /// Enqueue `task` for execution once `last_transaction_received >= tx`.
    /// Returns `Some(task)` if it is already due and the caller should apply it immediately.
    pub fn push_or_ready(&self, tx: i32, last_received: i32, task: LatencyTask) -> Option<LatencyTask> {
        if last_received >= tx {
            return Some(task);
        }
        if let Ok(mut guard) = self.inner.lock() {
            guard.push_back((tx, task));
        }
        None
    }

    /// Collect all ready tasks matching `LatencyUtils.handleNettySyncTransaction`.
    #[must_use]
    pub fn drain_ready(&self, transaction: i32) -> Vec<LatencyTask> {
        let mut ready = Vec::new();
        let Ok(mut guard) = self.inner.lock() else {
            return ready;
        };
        let mut idx = 0_usize;
        while idx < guard.len() {
            let task_tx = guard[idx].0;
            if transaction + 1 < task_tx {
                break;
            }
            if transaction == task_tx - 1 {
                idx += 1;
                continue;
            }
            if let Some((_, task)) = guard.remove(idx) {
                ready.push(task);
            }
        }
        ready
    }
}

/// Transaction ID counter, ping measurement, and `TransactionOrder` validation.
pub struct TransactionTracker {
    pub join_time_ms: u64,
    pub counter: AtomicI32,
    pub last_sent: AtomicI32,
    pub last_received: AtomicI32,
    pub transaction_ping_nanos: AtomicI64,
    pub last_sent_ms: AtomicU64,
    pub last_received_ms: AtomicU64,
    pub player_clock_at_least_nanos: AtomicI64,
    pub sent_queue: Mutex<VecDeque<(i16, i64)>>,
    pub did_we_send: Mutex<HashSet<i16>>,
}

impl TransactionTracker {
    #[must_use]
    pub fn new() -> Self {
        let now_ns = now_nanos();
        Self {
            join_time_ms: now_millis(),
            counter: AtomicI32::new(0),
            last_sent: AtomicI32::new(0),
            last_received: AtomicI32::new(0),
            transaction_ping_nanos: AtomicI64::new(0),
            last_sent_ms: AtomicU64::new(0),
            last_received_ms: AtomicU64::new(0),
            player_clock_at_least_nanos: AtomicI64::new(now_ns),
            sent_queue: Mutex::new(VecDeque::new()),
            did_we_send: Mutex::new(HashSet::new()),
        }
    }

    /// Generate next negative `i16` ping ID in range `0..-32767` (matching GrimAC).
    #[must_use]
    pub fn next_transaction_id(&self) -> i16 {
        let raw = self.counter.fetch_add(1, Ordering::Relaxed) & 0x7FFF;
        let id = -raw as i16;
        if let Ok(mut set) = self.did_we_send.lock() {
            set.insert(id);
        }
        id
    }

    /// Record a ping generated and enqueued directly via unobserved `send_raw_packet` / `extra_packets`
    /// so returning `SPlayPong` packets match `sent_queue` instead of flagging `TransactionOrder`/`PacketOrder`.
    pub fn mark_sent_direct(&self, short_id: i16) {
        let _ = self.on_send_transaction(i32::from(short_id));
    }

    /// Called when an outbound `CPlayPing` actually leaves the writer.
    /// Returns `true` if the ID originated from us.
    #[must_use]
    pub fn on_send_transaction(&self, id: i32) -> bool {
        let short_id = id as i16;
        if i32::from(short_id) != id || id > 0 {
            return false;
        }
        let ours = self
            .did_we_send
            .lock()
            .is_ok_and(|mut set| set.remove(&short_id));
        if !ours {
            return false;
        }
        let now_ns = now_nanos();
        if let Ok(mut q) = self.sent_queue.lock() {
            q.push_back((short_id, now_ns));
        }
        if self.last_sent.load(Ordering::Relaxed) == 0 {
            let _ = self.player_clock_at_least();
        }
        self.last_sent.fetch_add(1, Ordering::SeqCst);
        self.last_sent_ms.store(now_millis(), Ordering::Relaxed);
        true
    }

    /// Called when an inbound `SPlayPong` arrives.
    /// Returns `Some(skipped_count)` if valid (`skipped > 0` past 5s triggers `TransactionOrder`).
    #[must_use]
    pub fn on_receive_transaction(&self, id: i32) -> Option<usize> {
        let short_id = id as i16;
        if i32::from(short_id) != id || id > 0 {
            return None;
        }
        let now_ns = now_nanos();
        let now_ms = now_millis();

        let mut q = self.sent_queue.lock().ok()?;
        let pos = q.iter().position(|&(tx_id, _)| tx_id == short_id)?;
        let skipped = pos;
        for _ in 0..=pos {
            if let Some((_, sent_ns)) = q.pop_front() {
                self.last_received.fetch_add(1, Ordering::SeqCst);
                self.last_received_ms.store(now_ms, Ordering::Relaxed);
                self.transaction_ping_nanos
                    .store((now_ns - sent_ns).max(0), Ordering::Relaxed);
                self.player_clock_at_least_nanos
                    .store(sent_ns, Ordering::Relaxed);
            }
        }
        Some(skipped)
    }

    #[must_use]
    pub fn transaction_ping_ms(&self) -> i64 {
        (self.transaction_ping_nanos.load(Ordering::Relaxed) as f64 / 1.0E6).floor() as i64
    }

    #[must_use]
    pub fn player_clock_at_least(&self) -> i64 {
        if self.last_sent.load(Ordering::Relaxed) == 0 {
            let now_ns = now_nanos();
            self.player_clock_at_least_nanos
                .store(now_ns, Ordering::Relaxed);
            now_ns
        } else {
            self.player_clock_at_least_nanos.load(Ordering::Relaxed)
        }
    }

    #[must_use]
    pub fn last_sent_id(&self) -> i32 {
        self.last_sent.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn last_received_id(&self) -> i32 {
        self.last_received.load(Ordering::SeqCst)
    }
}

impl Default for TransactionTracker {
    fn default() -> Self {
        Self::new()
    }
}
