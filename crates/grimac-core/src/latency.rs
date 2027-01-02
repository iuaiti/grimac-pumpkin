//! Latency-compensated real-time task queue (`LatencyUtils`) and transaction/ping
//! tracker (`GrimPlayer` transaction methods + `TransactionOrder` detection).

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::Mutex;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
use std::time::{SystemTime, UNIX_EPOCH};

static HOST_CLOCK_MILLIS: AtomicU64 = AtomicU64::new(0);
static HOST_MONO_NANOS: AtomicI64 = AtomicI64::new(1);

/// Update the host-supplied wall-clock timestamp in Unix milliseconds.
///
/// On `wasm32-unknown-unknown` (no WASI clock), `std::time::Instant::now()` and
/// `std::time::SystemTime::now()` panic. Host shells (such as Calcite's `calcite_v1`)
/// feed `server_now_millis` into this hook on every callback so transaction timing,
/// VL decay windows, and violation timestamps remain accurate across both native
/// and sandboxed WASM builds.
pub fn set_host_clock_millis(ms: u64) {
    let prev = HOST_CLOCK_MILLIS.load(Ordering::Relaxed);
    if ms >= prev {
        HOST_CLOCK_MILLIS.store(ms, Ordering::Relaxed);
    }
    let target_ns = ms.saturating_mul(1_000_000).min(i64::MAX as u64) as i64;
    let _ = HOST_MONO_NANOS.fetch_max(target_ns, Ordering::Relaxed);
}

/// Current monotonic-ish timestamp in nanoseconds.
#[must_use]
pub fn now_nanos() -> i64 {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    {
        use std::sync::OnceLock;
        use std::time::Instant;
        static EPOCH: OnceLock<Instant> = OnceLock::new();
        let epoch = EPOCH.get_or_init(Instant::now);
        epoch.elapsed().as_nanos().min(i64::MAX as u128) as i64
    }
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        // Advance strictly by 1ns per call when called multiple times inside the same host ms.
        HOST_MONO_NANOS.fetch_add(1, Ordering::Relaxed)
    }
}

/// Current epoch timestamp in milliseconds.
#[must_use]
pub fn now_millis() -> u64 {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
    }
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        HOST_CLOCK_MILLIS.load(Ordering::Relaxed)
    }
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
    MoveEntityDelta {
        mv: crate::outbound::DecodedEntityMove,
        confirm_tx: i32,
    },
    RotateEntity {
        entity_id: i32,
        yaw: f32,
        pitch: f32,
    },
    TeleportEntity {
        tp: crate::outbound::DecodedEntityTeleport,
        confirm_tx: i32,
    },
    SyncEntityPos {
        sync: crate::outbound::DecodedEntityPosSync,
        confirm_tx: i32,
    },
    UpdateEntityMetadata {
        entity_id: i32,
        health: Option<f32>,
        slime_size: Option<i32>,
        attached_entity_id: Option<i32>,
    },
    RemoveEntities(Vec<i32>),
    RemoveFireworks(Vec<i32>),
    BlockEvent {
        ev: crate::outbound::DecodedBlockEvent,
        tx_sent: i32,
    },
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
        fast_lava: bool,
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
        fly_speed: Option<f32>,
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
        sleeping_pos: Option<Option<(f64, f64, f64)>>,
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

/// Origin channel of a tracked `CPlayPing` packet.
///
/// PumpkinMC's outgoing writer runs `PacketSentEvent` (`ExtraPacket`) on its
/// writer task while `send_raw_packet` (`RawDirect`) appends to the tail of the
/// outgoing channel. Tagging pings by channel preserves strict per-channel FIFO
/// validation while eliminating false `TransactionOrder` flags on cross-channel
/// interleaving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PingChannel {
    Observed,
    RawDirect,
    ExtraPacket,
}

#[derive(Debug, Clone, Copy)]
pub struct SentPing {
    pub id: i16,
    pub sent_ns: i64,
    pub channel: PingChannel,
}

/// Transaction ID counter, smoothed ping/jitter measurement, and `TransactionOrder` validation.
pub struct TransactionTracker {
    pub join_time_ms: u64,
    pub respawn_time_ms: AtomicU64,
    pub counter: AtomicI32,
    pub last_sent: AtomicI32,
    pub last_received: AtomicI32,
    pub transaction_ping_nanos: AtomicI64,
    pub smoothed_ping_nanos: AtomicI64,
    pub ping_jitter_nanos: AtomicI64,
    pub last_sent_ms: AtomicU64,
    pub last_received_ms: AtomicU64,
    pub player_clock_at_least_nanos: AtomicI64,
    pub sent_queue: Mutex<VecDeque<SentPing>>,
    pub did_we_send: Mutex<HashSet<i16>>,
}

impl TransactionTracker {
    #[must_use]
    pub fn new() -> Self {
        let now_ns = now_nanos();
        Self {
            join_time_ms: now_millis(),
            respawn_time_ms: AtomicU64::new(0),
            counter: AtomicI32::new(0),
            last_sent: AtomicI32::new(0),
            last_received: AtomicI32::new(0),
            transaction_ping_nanos: AtomicI64::new(0),
            smoothed_ping_nanos: AtomicI64::new(0),
            ping_jitter_nanos: AtomicI64::new(0),
            last_sent_ms: AtomicU64::new(0),
            last_received_ms: AtomicU64::new(0),
            player_clock_at_least_nanos: AtomicI64::new(now_ns),
            sent_queue: Mutex::new(VecDeque::new()),
            did_we_send: Mutex::new(HashSet::new()),
        }
    }

    pub fn mark_respawn_now(&self) {
        self.respawn_time_ms.store(now_millis(), Ordering::Relaxed);
    }

    #[must_use]
    pub fn ms_since_respawn(&self) -> u64 {
        let ts = self.respawn_time_ms.load(Ordering::Relaxed);
        if ts == 0 {
            u64::MAX
        } else {
            now_millis().saturating_sub(ts)
        }
    }

    /// Returns `true` if another ping was sent more recently than `min_interval_ms`,
    /// allowing non-critical outbound packets to coalesce pings and reduce wire spam.
    #[must_use]
    pub fn can_coalesce_ping(&self, min_interval_ms: u64) -> bool {
        if min_interval_ms == 0 {
            return false;
        }
        let last = self.last_sent_ms.load(Ordering::Relaxed);
        last != 0 && now_millis().saturating_sub(last) < min_interval_ms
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

    /// Record a ping sent directly via unobserved `send_raw_packet` (backward-compatible helper).
    pub fn mark_sent_direct(&self, short_id: i16) {
        self.mark_sent_with_channel(short_id, PingChannel::RawDirect);
    }

    /// Record a ping sent via an explicit channel (`RawDirect` or `ExtraPacket`).
    pub fn mark_sent_with_channel(&self, short_id: i16, channel: PingChannel) {
        let _ = self.record_sent(i32::from(short_id), channel);
    }

    /// Called when an outbound `CPlayPing` actually leaves the writer.
    /// Returns `true` if the ID originated from us.
    #[must_use]
    pub fn on_send_transaction(&self, id: i32) -> bool {
        self.record_sent(id, PingChannel::Observed)
    }

    fn record_sent(&self, id: i32, channel: PingChannel) -> bool {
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
            q.push_back(SentPing {
                id: short_id,
                sent_ns: now_ns,
                channel,
            });
        }
        if self.last_sent.load(Ordering::Relaxed) == 0 {
            let _ = self.player_clock_at_least();
        }
        self.last_sent.fetch_add(1, Ordering::SeqCst);
        self.last_sent_ms.store(now_millis(), Ordering::Relaxed);
        true
    }

    /// Returns `true` if `id` currently matches an unacknowledged ping sent by GrimAC.
    #[must_use]
    pub fn has_pending_ping(&self, id: i32) -> bool {
        let short_id = id as i16;
        if i32::from(short_id) != id || id > 0 {
            return false;
        }
        self.sent_queue
            .lock()
            .is_ok_and(|q| q.iter().any(|e| e.id == short_id))
    }

    /// Called when an inbound `SPlayPong` arrives.
    /// Returns `Some(same_channel_skipped)` if valid.
    /// Cross-channel entries ahead of the matched pong remain queued so PumpkinMC's
    /// writer-task `extra_packets` and `send_raw_packet` never falsely trigger `TransactionOrder`.
    #[must_use]
    pub fn on_receive_transaction(&self, id: i32) -> Option<usize> {
        let short_id = id as i16;
        if i32::from(short_id) != id || id > 0 {
            return None;
        }
        let now_ns = now_nanos();
        let now_ms = now_millis();

        let mut q = self.sent_queue.lock().ok()?;
        let pos = q.iter().position(|e| e.id == short_id)?;
        let matched = q[pos];
        let mut skipped_same_channel = 0_usize;

        // Remove the matched entry and any earlier entries from the SAME channel only.
        let mut idx = 0_usize;
        let mut target_pos = pos;
        while idx < target_pos {
            if q[idx].channel == matched.channel {
                if let Some(evicted) = q.remove(idx) {
                    skipped_same_channel += 1;
                    self.advance_received(evicted.sent_ns, now_ns, now_ms);
                }
                target_pos -= 1;
            } else {
                idx += 1;
            }
        }
        if let Some(done) = q.remove(target_pos) {
            self.advance_received(done.sent_ns, now_ns, now_ms);
        }
        Some(skipped_same_channel)
    }

    fn advance_received(&self, sent_ns: i64, now_ns: i64, now_ms: u64) {
        self.last_received.fetch_add(1, Ordering::SeqCst);
        self.last_received_ms.store(now_ms, Ordering::Relaxed);
        let sample_ns = (now_ns - sent_ns).max(0);
        self.transaction_ping_nanos.store(sample_ns, Ordering::Relaxed);

        let prev_smooth = self.smoothed_ping_nanos.load(Ordering::Relaxed);
        let new_smooth = if prev_smooth <= 0 {
            sample_ns
        } else {
            (prev_smooth * 3 + sample_ns) / 4
        };
        self.smoothed_ping_nanos.store(new_smooth, Ordering::Relaxed);

        let diff_ns = (sample_ns - new_smooth).abs();
        let prev_jitter = self.ping_jitter_nanos.load(Ordering::Relaxed);
        let new_jitter = if prev_jitter <= 0 {
            diff_ns
        } else {
            (prev_jitter * 3 + diff_ns) / 4
        };
        self.ping_jitter_nanos.store(new_jitter, Ordering::Relaxed);

        // Keep `player_clock_at_least_nanos` monotonically non-decreasing across channels.
        let _ = self
            .player_clock_at_least_nanos
            .fetch_max(sent_ns, Ordering::Relaxed);
    }

    #[must_use]
    pub fn transaction_ping_ms(&self) -> i64 {
        (self.transaction_ping_nanos.load(Ordering::Relaxed) as f64 / 1.0E6).floor() as i64
    }

    #[must_use]
    pub fn smoothed_ping_ms(&self) -> i64 {
        let s = self.smoothed_ping_nanos.load(Ordering::Relaxed);
        let raw = if s > 0 {
            s
        } else {
            self.transaction_ping_nanos.load(Ordering::Relaxed)
        };
        (raw as f64 / 1.0E6).floor() as i64
    }

    #[must_use]
    pub fn ping_jitter_ms(&self) -> i64 {
        (self.ping_jitter_nanos.load(Ordering::Relaxed) as f64 / 1.0E6).floor() as i64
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
