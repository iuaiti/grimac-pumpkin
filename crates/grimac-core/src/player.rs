//! Per-player `GrimPlayer` uniting physics state, latency compensation,
//! world/entity/inventory replicas, setback utility, and all check suites.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicI32, Ordering};

use pumpkin_data::BlockStateId;
use pumpkin_data::meta_data_type::MetaDataType;
use pumpkin_protocol::java::client::play::{
    CMoveVehicle, CPlayPing, CPlayerPosition, CSetEntityMetadata,
};
use pumpkin_protocol::{ClientPacket, PositionFlag, VarInt};
use pumpkin_util::GameMode;
use pumpkin_util::version::JavaMinecraftVersion;
use uuid::Uuid;

use crate::SideEffect;

use crate::checks::{CheckSuite, FlagEvent};
use crate::config::GrimConfig;
use crate::data::{
    BlockBreakContext, BlockPlaceContext, PacketStateData, PlayerBlockHistory,
    RelativeFlags, RotationData, VehicleData,
};
use crate::datastore::{ViolationRecord, ViolationStore};
use crate::discord::DiscordWebhook;
use crate::entities::{
    CompensatedCameraEntity, CompensatedCooldown, CompensatedEntities, CompensatedFireworks,
    CompensatedInventory,
};
use crate::flag_config::FlagConfig;
use crate::latency::{LatencyQueue, LatencyTask, PingChannel, TransactionTracker, now_millis, now_nanos};
use crate::math::Vec3d;
use crate::prediction::PhysicsState;
use crate::punishment::{AlertManager, PunishmentManager};
use crate::setback::{SetbackAction, SetbackTeleportUtil};
use crate::world::CompensatedWorld;

/// Rolling time-window VL tracker per flag category + global weighted VL.
/// Automatically expires old violations after `vl_expire_seconds` so rare micro-glitches
/// never accumulate over an entire play session into a false ban.
#[derive(Debug, Default)]
pub struct RollingVlTracker {
    entries: VecDeque<(u64, String, usize)>,
    per_category: HashMap<String, usize>,
    global_weighted: usize,
    last_alert_vl: HashMap<String, usize>,
    last_warn_vl: HashMap<String, usize>,
    pub last_global_warn_vl: usize,
}

impl RollingVlTracker {
    pub fn expire(&mut self, now_ms: u64, window_ms: u64) {
        while let Some((ts, _, _)) = self.entries.front() {
            if now_ms.saturating_sub(*ts) > window_ms {
                if let Some((_, cat, weight)) = self.entries.pop_front() {
                    self.global_weighted = self.global_weighted.saturating_sub(weight);
                    if let Some(cnt) = self.per_category.get_mut(&cat) {
                        if *cnt <= 1 {
                            self.per_category.remove(&cat);
                            self.last_alert_vl.remove(&cat);
                            self.last_warn_vl.remove(&cat);
                        } else {
                            *cnt -= 1;
                        }
                    }
                }
            } else {
                break;
            }
        }
        if self.global_weighted == 0 {
            self.last_global_warn_vl = 0;
        }
    }

    pub fn record(&mut self, now_ms: u64, window_ms: u64, category: &str, weight: usize) -> (usize, usize) {
        self.expire(now_ms, window_ms);
        self.entries.push_back((now_ms, category.to_owned(), weight));
        let cat_vl = self.per_category.entry(category.to_owned()).or_insert(0);
        *cat_vl = cat_vl.saturating_add(1);
        self.global_weighted = self.global_weighted.saturating_add(weight);
        (*cat_vl, self.global_weighted)
    }

    #[must_use]
    pub fn should_fire_alert(&mut self, category: &str, vl: usize, min_vl: usize, interval: usize) -> bool {
        if min_vl == 0 || vl < min_vl {
            return false;
        }
        match self.last_alert_vl.get(category).copied() {
            None => {
                self.last_alert_vl.insert(category.to_owned(), vl);
                true
            }
            Some(prev) => {
                if interval > 0 && vl >= prev.saturating_add(interval) {
                    self.last_alert_vl.insert(category.to_owned(), vl);
                    true
                } else {
                    false
                }
            }
        }
    }

    #[must_use]
    pub fn should_fire_warn(&mut self, category: &str, vl: usize, min_vl: usize, interval: usize) -> bool {
        if min_vl == 0 || vl < min_vl {
            return false;
        }
        match self.last_warn_vl.get(category).copied() {
            None => {
                self.last_warn_vl.insert(category.to_owned(), vl);
                true
            }
            Some(prev) => {
                if interval > 0 && vl >= prev.saturating_add(interval) {
                    self.last_warn_vl.insert(category.to_owned(), vl);
                    true
                } else {
                    false
                }
            }
        }
    }

    #[must_use]
    pub fn category_vl(&self, category: &str) -> usize {
        self.per_category.get(category).copied().unwrap_or(0)
    }

    #[must_use]
    pub const fn global_vl(&self) -> usize {
        self.global_weighted
    }
}

/// Complete per-player anticheat state matching `ac.grim.grimac.player.GrimPlayer`.
pub struct GrimPlayer {
    pub uuid: Uuid,
    pub name: String,
    pub brand: String,
    pub entity_id: i32,
    pub gamemode: GameMode,
    pub disable_grim: bool,
    pub no_modify_perm: bool,
    pub no_setback_perm: bool,
    pub experimental_checks: bool,
    pub spam_threshold: i32,
    pub max_transaction_time_secs: i32,
    pub cancelled_packets: AtomicI32,
    pub current_tick: i32,
    pub session_logged_vl: usize,
    pub last_snap_setback_ms: u64,
    pub enforcement_punished: bool,
    pub last_move_packet_ms: u64,
    pub last_client_tick_ms: u64,
    pub lag_spike_grace_ticks: i32,
    pub client_version: JavaMinecraftVersion,
    pub via_order: crate::protocol_compat::ViaOrder,
    pub pending_via_teleport_id: Option<i32>,
    pub outbound_packets_seen: u64,
    /// Minimum tracked client ticks since the last swing, attack, or hotbar slot change
    /// (`AttackCooldownHandler.minTicksSinceLastSwing`), used for attack-slow prediction.
    pub attack_cooldown_ticks: i32,
    /// Deferred setback requested by `run_prediction` (`Some(force_resync)`), executed AFTER
    /// `flush_flags` so the newly sent setback teleport never causes `flush_flags` to drop the
    /// very flag that triggered it!
    pub pending_sim_setback: Option<bool>,
    pub flag_tracker: RollingVlTracker,

    pub tx: TransactionTracker,
    pub latency: LatencyQueue,
    pub physics: PhysicsState,
    pub packet_state: PacketStateData,
    pub vehicle_data: VehicleData,
    pub world: CompensatedWorld,
    pub entities: CompensatedEntities,
    pub inventory: CompensatedInventory,
    pub camera: CompensatedCameraEntity,
    pub cooldown: CompensatedCooldown,
    pub fireworks: CompensatedFireworks,
    pub block_history: PlayerBlockHistory,
    pub pending_rotations: VecDeque<RotationData>,
    pub queued_breaks: VecDeque<BlockBreakContext>,
    pub queued_places: VecDeque<BlockPlaceContext>,
    pub setback: SetbackTeleportUtil,
    pub checks: CheckSuite,
    pub punishments: PunishmentManager,
    pub pending_flags: Vec<FlagEvent>,
}

impl GrimPlayer {
    #[must_use]
    pub fn new(
        uuid: Uuid,
        name: String,
        entity_id: i32,
        gamemode: GameMode,
        cfg: &GrimConfig,
        flag_cfg: &FlagConfig,
    ) -> Self {
        let punishments = PunishmentManager::from_config(cfg);
        let checks = CheckSuite::new_with_flags(cfg, flag_cfg, &punishments);
        Self {
            uuid,
            name,
            brand: "unknown".to_owned(),
            entity_id,
            gamemode,
            disable_grim: false,
            no_modify_perm: false,
            no_setback_perm: false,
            experimental_checks: cfg.experimental_checks,
            spam_threshold: cfg.packet_spam_threshold,
            max_transaction_time_secs: cfg.max_transaction_time,
            cancelled_packets: AtomicI32::new(0),
            current_tick: 0,
            session_logged_vl: 0,
            last_snap_setback_ms: 0,
            enforcement_punished: false,
            last_move_packet_ms: 0,
            last_client_tick_ms: 0,
            lag_spike_grace_ticks: 0,
            client_version: JavaMinecraftVersion::V_26_4_1,
            via_order: crate::protocol_compat::ViaOrder::Native,
            pending_via_teleport_id: None,
            outbound_packets_seen: 0,
            attack_cooldown_ticks: 100,
            pending_sim_setback: None,
            flag_tracker: RollingVlTracker::default(),
            tx: TransactionTracker::new(),
            latency: LatencyQueue::default(),
            physics: PhysicsState::default(),
            packet_state: PacketStateData::default(),
            vehicle_data: VehicleData::default(),
            world: CompensatedWorld::default(),
            entities: CompensatedEntities::new(entity_id, uuid),
            inventory: CompensatedInventory::default(),
            camera: CompensatedCameraEntity::new(entity_id),
            cooldown: CompensatedCooldown::default(),
            fireworks: CompensatedFireworks::default(),
            block_history: PlayerBlockHistory::default(),
            pending_rotations: VecDeque::new(),
            queued_breaks: VecDeque::new(),
            queued_places: VecDeque::new(),
            setback: SetbackTeleportUtil::default(),
            checks,
            punishments,
            pending_flags: Vec::new(),
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, flag_cfg: &FlagConfig) {
        self.punishments = PunishmentManager::from_config(cfg);
        self.checks.reload_with_flags(cfg, flag_cfg, &self.punishments);
        self.experimental_checks = cfg.experimental_checks;
        self.spam_threshold = cfg.packet_spam_threshold;
        self.max_transaction_time_secs = cfg.max_transaction_time;
    }

    /// Vanilla `Player#getAttackStrengthScale(partial_tick)` computed from the tracked
    /// minimum tick count since the last swing, attack, or hotbar slot change.
    #[must_use]
    pub fn attack_cooldown_min_progress(&self, partial_tick: f32) -> f32 {
        let attack_speed = self.entities.self_entity.attributes.attack_speed.get();
        if attack_speed <= 0.0 {
            return 1.0;
        }
        let period = (1.0_f64 / attack_speed * 20.0_f64) as f32;
        if period <= 0.0 {
            return 1.0;
        }
        ((self.attack_cooldown_ticks as f32 + partial_tick) / period).clamp(0.0, 1.0)
    }

    /// Detect real network freeze bursts (`>= lag_spike_gap_ms` with NEITHER movement NOR
    /// `CLIENT_TICK_END` packets) and grant a short timer/simulation settle window.
    ///
    /// In Minecraft 1.21.2+ (`26.4.1`), idle clients still send `CLIENT_TICK_END` every 50ms
    /// while sending position packets only every 20 ticks (1000ms), so tracking
    /// `last_client_tick_ms` prevents idle pauses from granting false lag-spike immunity.
    pub fn record_move_timing(&mut self, lag_spike_gap_ms: u64, grace_ticks: i32) {
        let now = now_millis();
        if self.last_client_tick_ms != 0
            && lag_spike_gap_ms > 0
            && now.saturating_sub(self.last_client_tick_ms) >= lag_spike_gap_ms
        {
            self.lag_spike_grace_ticks = self.lag_spike_grace_ticks.max(grace_ticks);
            self.checks.timer.on_lag_spike_recover();
        }
        self.last_move_packet_ms = now;
        self.last_client_tick_ms = now;
    }

    /// Update client tick liveness on `CLIENT_TICK_END` so standing still does not
    /// trigger `lag_spike_gap_ms` when the player starts moving again.
    pub fn record_client_tick_end(&mut self, lag_spike_gap_ms: u64, grace_ticks: i32) {
        let now = now_millis();
        if self.last_client_tick_ms != 0
            && lag_spike_gap_ms > 0
            && now.saturating_sub(self.last_client_tick_ms) >= lag_spike_gap_ms
        {
            self.lag_spike_grace_ticks = self.lag_spike_grace_ticks.max(grace_ticks);
            self.checks.timer.on_lag_spike_recover();
        }
        self.last_client_tick_ms = now;
    }

    pub const fn tick_grace_windows(&mut self) {
        self.setback.tick_grace();
        if self.lag_spike_grace_ticks > 0 {
            self.lag_spike_grace_ticks -= 1;
        }
    }

    #[must_use]
    pub fn in_join_or_respawn_grace(&self, flag_cfg: &FlagConfig) -> bool {
        let po = &flag_cfg.ping_optimization;
        now_millis().saturating_sub(self.tx.join_time_ms) < po.join_grace_ms
            || self.tx.last_received_id() < 1
            || self.tx.ms_since_respawn() < po.respawn_grace_ms
    }

    #[must_use]
    pub fn in_movement_settle_grace(&self, flag_cfg: &FlagConfig) -> bool {
        self.in_join_or_respawn_grace(flag_cfg)
            || self
                .setback
                .has_inflight_server_teleport(self.tx.smoothed_ping_ms())
            || self.setback.in_post_teleport_grace()
            || self.lag_spike_grace_ticks > 0
    }

    /// Encode a raw Java `CPlayPing` packet with the next negative `i16` transaction ID
    /// tagged with its exact wire channel (`RawDirect` vs `ExtraPacket`).
    #[must_use]
    pub fn build_ping_packet_on_channel(&self, channel: PingChannel) -> Option<(i32, Vec<u8>)> {
        let short_id = self.tx.next_transaction_id();
        self.tx.mark_sent_with_channel(short_id, channel);
        let id = i32::from(short_id);
        let pkt = CPlayPing::new(id);
        let mut payload = Vec::with_capacity(4);
        pkt.write_packet_data(&mut payload, &JavaMinecraftVersion::V_26_4_1)
            .ok()?;
        Some((pumpkin_data::packet::clientbound::play::PING.0, payload))
    }

    #[must_use]
    pub fn build_raw_ping_packet(&self) -> Option<(i32, Vec<u8>)> {
        self.build_ping_packet_on_channel(PingChannel::RawDirect)
    }

    #[must_use]
    pub fn build_extra_ping_packet(&self) -> Option<(i32, Vec<u8>)> {
        self.build_ping_packet_on_channel(PingChannel::ExtraPacket)
    }

    /// Backward-compatible alias for `build_raw_ping_packet`.
    #[must_use]
    pub fn build_ping_packet(&self) -> Option<(i32, Vec<u8>)> {
        self.build_raw_ping_packet()
    }

    /// Enqueue a transaction ping directly via the shell's unobserved raw-packet sender.
    pub fn send_transaction(&self, effects: &mut Vec<SideEffect>) {
        if let Some((packet_id, payload)) = self.build_raw_ping_packet() {
            effects.push(SideEffect::SendRawPacket {
                uuid: self.uuid,
                packet_id,
                payload,
            });
        }
    }

    /// Resync client-side gliding metadata bit (index 0, bit 7) when cancelling `StartFlyingElytra`
    /// (`PacketEntityAction.java:63-74` / `GrimPlayer.resyncPose`).
    pub fn resync_gliding_state(&self, effects: &mut Vec<SideEffect>) {
        let mut flags = 0_u8;
        if self.physics.is_sneaking {
            flags |= 1 << 1;
        }
        if self.physics.is_sprinting {
            flags |= 1 << 3;
        }
        if self.physics.is_swimming {
            flags |= 1 << 4;
        }
        if self.physics.is_gliding {
            flags |= 1 << 7;
        }
        let meta = vec![0_u8, MetaDataType::BYTE.id as u8, flags, 0xFF_u8];
        let pkt = CSetEntityMetadata::new(VarInt(self.entity_id), meta.into_boxed_slice());
        let mut payload = Vec::with_capacity(16);
        if pkt
            .write_packet_data(&mut payload, &JavaMinecraftVersion::V_26_4_1)
            .is_ok()
        {
            effects.push(SideEffect::SendRawPacket {
                uuid: self.uuid,
                packet_id: pumpkin_data::packet::clientbound::play::SET_ENTITY_DATA.0,
                payload,
            });
        }
    }

    pub fn schedule_or_apply(&mut self, tx_id: i32, task: LatencyTask) {
        let last_rx = self.tx.last_received_id();
        if let Some(immediate) = self.latency.push_or_ready(tx_id, last_rx, task) {
            self.apply_latency_task(immediate);
        }
    }

    pub fn drain_latency_tasks(&mut self) {
        let tx = self.tx.last_received_id();
        let ready = self.latency.drain_ready(tx);
        for task in ready {
            self.apply_latency_task(task);
        }
    }

    fn apply_latency_task(&mut self, task: LatencyTask) {
        match task {
            LatencyTask::WorldBlock { x, y, z, state_id } => {
                let bsid = BlockStateId::new_or_air(state_id);
                if let Some((old_id, new_id)) = self.world.update_block(
                    x,
                    y,
                    z,
                    bsid,
                    Vec3d::new(self.physics.x, self.physics.y, self.physics.z),
                ) {
                    // Verbatim `CompensatedWorld.java:377-387`: check BOTH old & new states
                    // against `PointThreeEstimator.handleChangeBlock`!
                    let mut pt3 = self.physics.point_three.clone();
                    let a = pt3.handle_change_block(
                        x,
                        y,
                        z,
                        old_id,
                        &self.physics,
                        &self.world,
                        &self.inventory,
                        &self.entities,
                    );
                    let b = pt3.handle_change_block(
                        x,
                        y,
                        z,
                        new_id,
                        &self.physics,
                        &self.world,
                        &self.inventory,
                        &self.entities,
                    );
                    self.physics.point_three = pt3;
                    if a || b {
                        self.physics.uncertainty.last_point_three.reset();
                    }
                }
            }
            LatencyTask::UnloadChunk { cx, cz } => {
                self.world.remove_chunk(cx, cz);
            }
            LatencyTask::LoadChunk(column) => {
                self.world.add_column(column);
            }
            LatencyTask::MultiBlockUpdate(updates) => {
                let ppos = Vec3d::new(self.physics.x, self.physics.y, self.physics.z);
                let mut pt3 = self.physics.point_three.clone();
                let mut hit_pt3 = false;
                for (x, y, z, state_id) in updates {
                    let bsid = BlockStateId::new_or_air(state_id);
                    if let Some((old_id, new_id)) = self.world.update_block(x, y, z, bsid, ppos) {
                        hit_pt3 |= pt3.handle_change_block(
                            x,
                            y,
                            z,
                            old_id,
                            &self.physics,
                            &self.world,
                            &self.inventory,
                            &self.entities,
                        );
                        hit_pt3 |= pt3.handle_change_block(
                            x,
                            y,
                            z,
                            new_id,
                            &self.physics,
                            &self.world,
                            &self.inventory,
                            &self.entities,
                        );
                    }
                }
                self.physics.point_three = pt3;
                if hit_pt3 {
                    self.physics.uncertainty.last_point_three.reset();
                }
            }
            LatencyTask::SpawnEntity(s) => {
                if s.entity_id != self.entity_id {
                    let mut ent = crate::entities::PacketEntity::new(
                        s.entity_id,
                        Some(s.uuid),
                        s.entity_type_id,
                        s.kind,
                        s.pos,
                        s.width,
                        s.height,
                    );
                    ent.interpolation.yaw = s.yaw;
                    ent.interpolation.pitch = s.pitch;
                    self.entities.server_positions.insert(
                        s.entity_id,
                        crate::entities::TrackerData {
                            pos: s.pos,
                            yaw: s.yaw,
                            pitch: s.pitch,
                            entity_type_id: s.entity_type_id,
                            last_transaction_hung: self.tx.last_sent_id(),
                        },
                    );
                    self.entities.entity_map.insert(s.entity_id, ent);
                    // Only attach on spawn if `data` matches this player's entity_id; PumpkinMC
                    // sends `data = 0` on spawn and attaches via `SET_ENTITY_DATA` index 9.
                    if s.kind == crate::entities::EntityKind::FireworkRocket && s.data == self.entity_id {
                        self.fireworks.add(s.entity_id);
                    }
                }
            }
            LatencyTask::MoveEntityDelta { mv, confirm_tx } => {
                if let Some(tracker) = self.entities.server_positions.get_mut(&mv.entity_id) {
                    tracker.pos = tracker.pos.add_xyz(mv.dx, mv.dy, mv.dz);
                    if let Some(y) = mv.yaw {
                        tracker.yaw = y;
                    }
                    if let Some(p) = mv.pitch {
                        tracker.pitch = p;
                    }
                    let new_pos = tracker.pos;
                    if let Some(ent) = self.entities.entity_map.get_mut(&mv.entity_id) {
                        let steps = ent.interpolation.interpolation_ticks.max(mv.steps.max(1));
                        ent.interpolation
                            .begin_with_confirm(new_pos, mv.yaw, mv.pitch, steps, confirm_tx);
                    }
                }
            }
            LatencyTask::RotateEntity {
                entity_id,
                yaw,
                pitch,
            } => {
                if let Some(tracker) = self.entities.server_positions.get_mut(&entity_id) {
                    tracker.yaw = yaw;
                    tracker.pitch = pitch;
                }
                if let Some(ent) = self.entities.entity_map.get_mut(&entity_id) {
                    ent.interpolation.target_yaw = yaw;
                    ent.interpolation.pitch = pitch;
                    ent.interpolation.yaw_steps = ent.interpolation.interpolation_ticks.max(1);
                }
            }
            LatencyTask::TeleportEntity { tp, confirm_tx } => {
                let resolved = if let Some(tracker) = self.entities.server_positions.get_mut(&tp.entity_id) {
                    let next = Vec3d::new(
                        if tp.flags.has(RelativeFlags::X) {
                            tracker.pos.x + tp.pos.x
                        } else {
                            tp.pos.x
                        },
                        if tp.flags.has(RelativeFlags::Y) {
                            tracker.pos.y + tp.pos.y
                        } else {
                            tp.pos.y
                        },
                        if tp.flags.has(RelativeFlags::Z) {
                            tracker.pos.z + tp.pos.z
                        } else {
                            tp.pos.z
                        },
                    );
                    tracker.pos = next;
                    tracker.yaw = if tp.flags.has(RelativeFlags::YAW) {
                        tracker.yaw + tp.yaw
                    } else {
                        tp.yaw
                    };
                    tracker.pitch = if tp.flags.has(RelativeFlags::PITCH) {
                        tracker.pitch + tp.pitch
                    } else {
                        tp.pitch
                    };
                    Some((next, tracker.yaw, tracker.pitch))
                } else {
                    None
                };
                if let Some((pos, yaw, pitch)) = resolved {
                    if let Some(ent) = self.entities.entity_map.get_mut(&tp.entity_id) {
                        let steps = ent.interpolation.interpolation_ticks.max(1);
                        ent.interpolation.begin_with_confirm(
                            pos,
                            Some(yaw),
                            Some(pitch),
                            steps,
                            confirm_tx,
                        );
                    }
                    if self.entities.self_entity.riding == Some(tp.entity_id) {
                        self.vehicle_data
                            .vehicle_teleports
                            .push_back((self.tx.last_sent_id(), pos));
                    }
                }
            }
            LatencyTask::SyncEntityPos { sync, confirm_tx } => {
                if let Some(tracker) = self.entities.server_positions.get_mut(&sync.entity_id) {
                    tracker.pos = sync.pos;
                    tracker.yaw = sync.yaw;
                    tracker.pitch = sync.pitch;
                }
                if let Some(ent) = self.entities.entity_map.get_mut(&sync.entity_id) {
                    let steps = ent
                        .interpolation
                        .interpolation_ticks
                        .max(sync.path_steps.max(1));
                    ent.interpolation.begin_with_confirm(
                        sync.pos,
                        Some(sync.yaw),
                        Some(sync.pitch),
                        steps,
                        confirm_tx,
                    );
                }
                if self.entities.self_entity.riding == Some(sync.entity_id) {
                    self.vehicle_data
                        .vehicle_teleports
                        .push_back((self.tx.last_sent_id(), sync.pos));
                }
            }
            LatencyTask::UpdateEntityMetadata {
                entity_id,
                health,
                slime_size,
                attached_entity_id,
            } => {
                if let Some(ent) = self.entities.entity_map.get_mut(&entity_id) {
                    if let Some(hp) = health {
                        ent.is_dead = hp <= 0.0;
                    }
                    if let Some(sz) = slime_size
                        && ent.kind == crate::entities::EntityKind::SlimeLike
                    {
                        ent.size = sz.clamp(1, 127);
                    }
                    if let Some(target_id) = attached_entity_id
                        && ent.kind == crate::entities::EntityKind::FireworkRocket
                        && target_id == self.entity_id
                    {
                        self.fireworks.add(entity_id);
                    }
                }
            }
            LatencyTask::RemoveEntities(ids) => {
                for id in ids {
                    self.entities.server_positions.remove(&id);
                    if let Some(removed) = self.entities.entity_map.remove(&id) {
                        for pid in removed.passengers {
                            if pid == self.entity_id {
                                self.entities.self_entity.riding = None;
                                self.entities.server_player_vehicle = None;
                                self.vehicle_data.was_vehicle_switch = true;
                            } else if let Some(p) = self.entities.entity_map.get_mut(&pid) {
                                p.riding = None;
                            }
                        }
                    }
                    if self.entities.self_entity.riding == Some(id) {
                        self.entities.self_entity.riding = None;
                        self.entities.server_player_vehicle = None;
                        self.vehicle_data.was_vehicle_switch = true;
                    }
                    if self.camera.camera_id == id {
                        self.camera.reset();
                    }
                    self.entities.entities_removed_this_tick.insert(id);
                }
            }
            LatencyTask::RemoveFireworks(ids) => {
                for id in ids {
                    self.fireworks.remove(id);
                }
            }
            LatencyTask::BlockEvent { ev, tx_sent } => {
                self.world.record_block_event(
                    ev.pos,
                    ev.action_id,
                    ev.action_param,
                    ev.block_id,
                    tx_sent,
                );
            }
            LatencyTask::SetPassengers {
                vehicle_id,
                passengers,
            } => {
                // Verbatim `PacketEntityReplication.java:500`: ignore SET_PASSENGERS for unknown vehicles.
                if !self.entities.entity_map.contains_key(&vehicle_id) {
                    return;
                }
                let prev_passengers = self
                    .entities
                    .entity_map
                    .get_mut(&vehicle_id)
                    .map(|v| std::mem::replace(&mut v.passengers, passengers.clone()))
                    .unwrap_or_default();
                let was_riding_this = self.entities.self_entity.riding == Some(vehicle_id);
                let now_riding_this = passengers.contains(&self.entity_id);
                for old_pid in prev_passengers {
                    if !passengers.contains(&old_pid) {
                        if old_pid == self.entity_id {
                            self.entities.self_entity.riding = None;
                        } else if let Some(p) = self.entities.entity_map.get_mut(&old_pid) {
                            p.riding = None;
                        }
                    }
                }
                for pid in passengers {
                    if pid == self.entity_id {
                        self.entities.self_entity.riding = Some(vehicle_id);
                    } else if let Some(p) = self.entities.entity_map.get_mut(&pid) {
                        p.riding = Some(vehicle_id);
                    }
                }
                if was_riding_this != now_riding_this {
                    self.entities.server_player_vehicle = if now_riding_this {
                        Some(vehicle_id)
                    } else {
                        None
                    };
                    self.vehicle_data.was_vehicle_switch = true;
                }
            }
            LatencyTask::UpdateAttributes { entity_id, attrs } => {
                if entity_id == self.entity_id {
                    // Track MC-69459 server-driven sprinting attribute state verbatim from
                    // `CompensatedEntities.updateAttributes` so rapid sprint/stop loops never desync.
                    for attr in &attrs {
                        if attr.attr_id
                            == i32::from(pumpkin_data::attributes::Attributes::MOVEMENT_SPEED.id)
                        {
                            let found = attr.modifiers.iter().any(|m| {
                                m.id.eq_ignore_ascii_case(crate::entities::SPRINTING_MODIFIER_UUID)
                                    || m.id == crate::entities::SPRINTING_MODIFIER_ID
                                    || m.id == "sprinting"
                            });
                            self.entities.has_sprinting_attribute_enabled = found;
                            break;
                        }
                    }
                }
                if let Some(ent) = self.entities.get_entity_mut(entity_id) {
                    for attr in attrs {
                        ent.attributes
                            .apply_by_id(attr.attr_id, attr.base, attr.modifiers);
                    }
                }
            }
            LatencyTask::UpdateMobEffect {
                entity_id,
                effect_id,
                amplifier,
            } => {
                if entity_id == self.entity_id
                    && effect_id == crate::collisions::effect_ids::BLINDNESS
                {
                    self.checks.sprint.started_sprinting_before_blind = self.physics.is_sprinting;
                }
                if let Some(ent) = self.entities.get_entity_mut(entity_id) {
                    ent.potions.insert(effect_id, amplifier);
                }
            }
            LatencyTask::RemoveMobEffect {
                entity_id,
                effect_id,
            } => {
                if let Some(ent) = self.entities.get_entity_mut(entity_id) {
                    ent.potions.remove(&effect_id);
                }
            }
            LatencyTask::SetCamera(cam_id) => {
                self.camera.camera_id = cam_id;
            }
            LatencyTask::SetDimension {
                entity_id,
                min_y,
                height,
                fast_lava,
                gamemode,
                data_kept,
                is_respawn,
            } => {
                if let Some(eid) = entity_id {
                    self.entity_id = eid;
                    self.entities.self_entity.entity_id = eid;
                    self.camera.self_id = eid;
                    self.camera.reset();
                }
                self.world.set_dimension_with_lava(min_y, height, fast_lava);
                self.world.clear_for_world_change();
                self.entities.entity_map.clear();
                self.entities.server_positions.clear();
                self.entities.self_entity.riding = None;
                self.entities.server_player_vehicle = None;
                self.fireworks.active.clear();
                self.gamemode = gamemode;
                if is_respawn {
                    if (data_kept & 0b01) == 0 {
                        self.entities.self_entity.attributes.reset_all();
                    }
                    if (data_kept & 0b10) == 0 {
                        self.entities.self_entity.potions.clear();
                        self.physics.is_gliding = false;
                        self.physics.is_swimming = false;
                        self.physics.powder_snow_frozen_ticks = 0;
                    }
                    self.entities.self_entity.is_dead = false;
                    self.checks.badpackets.on_respawn();
                    self.checks.elytra.freq_exempt = true;
                    self.tx.mark_respawn_now();
                }
                self.checks.timer.reset_for_teleport();
                self.checks.badpackets.on_world_change();
            }
            LatencyTask::SetInventorySlot {
                window_id,
                state_id,
                slot,
                direct,
                item,
            } => {
                self.inventory.state_id = state_id;
                if direct || window_id == -2 {
                    if let Some(idx) = crate::entities::CompensatedInventory::map_direct_slot(slot) {
                        self.inventory.set_slot(idx, item);
                    }
                } else if window_id == -1 {
                    self.inventory.cursor = item;
                } else if window_id == 0 && slot >= 0 {
                    self.inventory.set_slot(slot as usize, item);
                }
            }
            LatencyTask::SetInventoryContent {
                window_id,
                state_id,
                items,
            } => {
                self.inventory.state_id = state_id;
                if window_id == 0 {
                    for (idx, item) in items.into_iter().enumerate() {
                        self.inventory.set_slot(idx, item);
                    }
                } else if window_id > 0 && items.len() >= 36 {
                    // Player main + hotbar occupy the trailing 36 slots (`9..45`) of any open container.
                    let base = items.len() - 36;
                    for (offset, item) in items.into_iter().skip(base).enumerate() {
                        self.inventory.set_slot(9 + offset, item);
                    }
                }
            }
            LatencyTask::SetHeldSlot(slot) => {
                if (0..=8).contains(&slot) {
                    self.inventory.selected_slot = slot as usize;
                    self.packet_state.last_slot_selected = slot;
                    self.packet_state.set_slowed_by_using_item(false);
                }
            }
            LatencyTask::CloseContainer => {
                self.inventory.open_window_id = 0;
            }
            LatencyTask::InitBorder(border) => {
                self.world.border.center_x = border.center_x;
                self.world.border.center_z = border.center_z;
                self.world.border.set_lerp_for_version(
                    border.old_diameter,
                    border.new_diameter,
                    border.speed_ticks,
                    self.client_version,
                );
            }
            LatencyTask::SetRaining(raining) => {
                self.world.is_raining = raining;
            }
            LatencyTask::SetAbilities {
                can_fly,
                is_flying,
                fly_speed,
            } => {
                self.physics.can_fly = can_fly;
                self.physics.is_flying = is_flying;
                if let Some(fs) = fly_speed
                    && fs.is_finite()
                    && fs >= 0.0
                {
                    self.physics.fly_speed = fs;
                }
            }
            LatencyTask::SetGameMode(gm) => {
                self.gamemode = gm;
            }
            LatencyTask::SetShowsDeathScreen(shows) => {
                self.packet_state.shows_death_screen = shows;
            }
            LatencyTask::SetInBed { in_bed, pos } => {
                self.physics.is_in_bed = in_bed;
                self.physics.bed_position = pos.map(|(x, y, z)| Vec3d::new(x, y, z));
            }
            LatencyTask::SetMetadataFlags {
                is_gliding,
                is_swimming,
                is_sprinting,
                has_gravity,
                frozen_ticks,
                is_riptide,
                active_use,
                sleeping_pos,
                marked_tx,
            } => {
                if let Some(g) = is_gliding {
                    if g != self.physics.is_gliding {
                        self.packet_state.gliding_change_transaction = marked_tx;
                        // Verbatim `updatePlayerGliding()`: mark `point_three.is_gliding = true` on ANY transition!
                        self.physics.point_three.is_gliding = true;
                    }
                    self.physics.is_gliding = g;
                }
                if let Some(sw) = is_swimming {
                    self.physics.is_swimming = sw;
                }
                if let Some(sp) = is_sprinting {
                    self.physics.last_sprinting = sp;
                    if !sp {
                        self.vehicle_data.camel_sprinting_state = crate::data::SprintingState::Stopping;
                    }
                }
                if let Some(hg) = has_gravity {
                    self.physics.player_entity_has_gravity = hg;
                }
                if let Some(ft) = frozen_ticks {
                    self.physics.powder_snow_frozen_ticks = ft;
                }
                if let Some(rip) = is_riptide {
                    self.physics.is_riptide_pose = rip;
                }
                if let Some(bed_opt) = sleeping_pos {
                    self.physics.is_in_bed = bed_opt.is_some();
                    self.physics.bed_position = bed_opt.map(|(x, y, z)| Vec3d::new(x, y, z));
                }
                if let Some((active, offhand)) = active_use
                    && self.packet_state.slowed_by_using_item_transaction < marked_tx
                {
                    self.packet_state.set_slowed_by_using_item(active);
                    if active {
                        self.packet_state.item_in_use_hand = if offhand {
                            crate::data::Hand::OffHand
                        } else {
                            crate::data::Hand::MainHand
                        };
                    }
                }
            }
            LatencyTask::SetFood(food) => {
                self.physics.food = food;
            }
            LatencyTask::SetDead(dead) => {
                self.entities.self_entity.is_dead = dead;
                if dead && self.packet_state.shows_death_screen {
                    self.checks.badpackets.m_menu = true;
                }
            }
            LatencyTask::SetServerOpenedInventory(open) => {
                self.physics.server_opened_inventory_this_tick = open;
            }
            LatencyTask::SetSlowedByUsingItem(slowed) => {
                self.packet_state.set_slowed_by_using_item(slowed);
            }
            LatencyTask::ConfirmPrediction(seq) => {
                // Verbatim `CompensatedWorld.java:196-222`: ONLY snap player back if actually stuck
                // inside a reverted solid block, and update `phase_old_bb` when snapping!
                let reverted = self.world.confirm_prediction(seq);
                for (pos, orig_state, snap_pos) in reverted {
                    if self.world.is_stuck_in_reverted_block(pos, orig_state, self.physics.bounding_box) {
                        self.physics.last_x = self.physics.x;
                        self.physics.last_y = self.physics.y;
                        self.physics.last_z = self.physics.z;
                        self.physics.x = snap_pos.x;
                        self.physics.y = snap_pos.y;
                        self.physics.z = snap_pos.z;
                        self.physics.bounding_box = self.physics.collision_box_for_player(
                            &self.entities,
                            snap_pos.x,
                            snap_pos.y,
                            snap_pos.z,
                        );
                        self.checks.prediction.phase_old_bb = self.physics.bounding_box;
                        break;
                    }
                }
            }
            LatencyTask::Custom(f) => f(),
        }
    }

    /// Increment spam counter and emit a kick effect when exceeding `packet-spam-threshold`.
    pub fn on_packet_cancel(&self, disconnect_msg: &str, effects: &mut Vec<SideEffect>) {
        if self.spam_threshold == -1 {
            return;
        }
        if self.cancelled_packets.fetch_add(1, Ordering::Relaxed) + 1 > self.spam_threshold {
            self.cancelled_packets.store(0, Ordering::Relaxed);
            effects.push(SideEffect::Kick {
                uuid: self.uuid,
                reason: disconnect_msg.to_owned(),
            });
        }
    }

    /// Flush all queued check flags through `flags.toml` rules (`FlagConfig`) with
    /// rolling VL expiry, high-ping auto-ban protection, ping-aware setback cooldowns,
    /// player warnings, and customizable kick/ban commands.
    #[allow(clippy::too_many_arguments)]
    pub fn flush_flags(
        &mut self,
        alerts: &AlertManager,
        datastore: &ViolationStore,
        discord: &DiscordWebhook,
        proxy_send: bool,
        prefix: &str,
        experimental_symbol: &str,
        flag_cfg: &FlagConfig,
        effects: &mut Vec<SideEffect>,
    ) {
        let flags = std::mem::take(&mut self.pending_flags);
        if flags.is_empty() {
            return;
        }
        let in_join_grace = self.in_join_or_respawn_grace(flag_cfg);

        let now_ms = now_millis();
        let expire_ms = flag_cfg.global.vl_expire_seconds.saturating_mul(1_000);
        self.flag_tracker.expire(now_ms, expire_ms);

        let smoothed_ping = self.tx.smoothed_ping_ms();
        let inflight_tp = self.setback.has_inflight_server_teleport(smoothed_ping);
        let post_tp = self.setback.in_post_teleport_grace();
        let in_spike = self.lag_spike_grace_ticks > 0;
        let uuid_str = self.uuid.to_string();

        let mut need_setback = false;
        let mut need_hard_snap = false;

        for f in flags {
            let (cat, rule) = flag_cfg.resolve_rule(f.check_name, f.config_name, f.alt_name);
            if !rule.enabled {
                continue;
            }
            // During join/respawn settle, in-flight teleports, post-teleport settle, or real
            // lag-spike bursts, drop ping-sensitive flags so lagging players never spiral into
            // rubberband/ban loops. Blatant non-ping exploits (Crash, BadPacketsI/D) still flag!
            if rule.ping_sensitive && (in_join_grace || inflight_tp || post_tp || in_spike) {
                continue;
            }

            let (cat_vl, global_vl) =
                self.flag_tracker.record(now_ms, expire_ms, &cat, rule.vl_weight);
            self.session_logged_vl = global_vl;

            datastore.record(ViolationRecord::new(
                self.uuid,
                self.name.clone(),
                f.check_name.to_owned(),
                cat_vl,
                f.verbose.clone(),
                smoothed_ping,
            ));

            let eff_warn_vl = flag_cfg.effective_threshold(rule.warn_vl, &rule, smoothed_ping);
            let eff_setback_vl = flag_cfg.effective_threshold(rule.setback_vl, &rule, smoothed_ping);
            let eff_kick_vl = flag_cfg.effective_threshold(rule.kick_vl, &rule, smoothed_ping);
            let eff_ban_vl = flag_cfg.effective_threshold(rule.ban_vl, &rule, smoothed_ping);
            let max_vl = rule.display_max_vl(flag_cfg.global.global_ban_vl);
            let exp_sym = if f.experimental {
                experimental_symbol
            } else {
                ""
            };

            let fmt = |tpl: &str, vl_val: usize, max_val: usize, reason: &str| -> String {
                FlagConfig::format_template(
                    tpl,
                    prefix,
                    &self.name,
                    &uuid_str,
                    &f.display_name,
                    vl_val,
                    max_val,
                    smoothed_ping,
                    &f.verbose,
                    exp_sym,
                    reason,
                )
            };

            // 1. Alert OP & Console
            if rule.alert
                && self
                    .flag_tracker
                    .should_fire_alert(&cat, cat_vl, rule.alert_vl, rule.alert_interval)
            {
                let formatted = fmt(&flag_cfg.commands.alert_format, cat_vl, max_vl, "");
                let (targets, log_console) = alerts.collect_alert();
                effects.push(SideEffect::BroadcastAlert {
                    targets,
                    log_console,
                    message: formatted.clone(),
                });
                discord.send_violation(
                    self.name.clone(),
                    f.check_name.to_owned(),
                    cat_vl,
                    f.verbose.clone(),
                    smoothed_ping,
                    self.brand.clone(),
                );
                if proxy_send
                    && let Some((packet_id, payload)) =
                        AlertManager::encode_proxy_alert_packet(&formatted)
                {
                    effects.push(SideEffect::SendRawPacket {
                        uuid: self.uuid,
                        packet_id,
                        payload,
                    });
                }
            }

            // 2. Player warning (per-flag or global)
            let fire_flag_warn = eff_warn_vl > 0
                && self
                    .flag_tracker
                    .should_fire_warn(&cat, cat_vl, eff_warn_vl, rule.warn_interval);
            let fire_global_warn = flag_cfg.global.global_warn_vl > 0
                && global_vl >= flag_cfg.global.global_warn_vl
                && global_vl >= self.flag_tracker.last_global_warn_vl.saturating_add(5);
            if fire_flag_warn || fire_global_warn {
                if fire_global_warn {
                    self.flag_tracker.last_global_warn_vl = global_vl;
                }
                let (w_vl, w_max) = if fire_flag_warn {
                    (cat_vl, max_vl)
                } else {
                    (global_vl, flag_cfg.global.global_ban_vl.max(flag_cfg.global.global_kick_vl))
                };
                if !flag_cfg.commands.warn_message.is_empty() {
                    effects.push(SideEffect::WarnPlayer {
                        uuid: self.uuid,
                        message: fmt(&flag_cfg.commands.warn_message, w_vl, w_max, ""),
                    });
                }
                if !flag_cfg.commands.warn_command.is_empty() {
                    effects.push(SideEffect::PunishmentCommand {
                        player_name: self.name.clone(),
                        command: fmt(&flag_cfg.commands.warn_command, w_vl, w_max, ""),
                    });
                }
            }

            // 3. Movement Setback (ONLY for rules with setback = true and past setback_vl)
            if rule.setback {
                if eff_setback_vl > 0 && cat_vl >= eff_setback_vl {
                    need_hard_snap = true;
                } else if f.request_setback {
                    need_setback = true;
                }
            }

            // 4. Kick / Ban escalation (with high-ping false-ban safeguard)
            if !self.enforcement_punished {
                let ban_blocked = flag_cfg.should_block_auto_ban_for_ping(&rule, smoothed_ping);
                let was_kicked = datastore.was_kicked(self.uuid);
                let eff_repeat_ban = flag_cfg.effective_threshold(
                    flag_cfg.commands.repeat_ban_vl,
                    &rule,
                    smoothed_ping,
                );

                let hit_flag_ban = eff_ban_vl > 0 && cat_vl >= eff_ban_vl;
                let hit_global_ban =
                    flag_cfg.global.global_ban_vl > 0 && global_vl >= flag_cfg.global.global_ban_vl;
                let hit_repeat_ban = flag_cfg.commands.repeat_offender_ban
                    && was_kicked
                    && eff_repeat_ban > 0
                    && global_vl >= eff_repeat_ban;

                let hit_flag_kick = eff_kick_vl > 0 && cat_vl >= eff_kick_vl;
                let hit_global_kick = flag_cfg.global.global_kick_vl > 0
                    && global_vl >= flag_cfg.global.global_kick_vl;

                if hit_flag_ban || hit_global_ban || hit_repeat_ban {
                    let trigger_vl = if hit_flag_ban { cat_vl } else { global_vl };
                    if ban_blocked {
                        let (targets, log_console) = alerts.collect_alert();
                        effects.push(SideEffect::BroadcastAlert {
                            targets,
                            log_console,
                            message: format!(
                                "{prefix} Auto-ban skipped for {} ({} x{trigger_vl}) due to high ping ({smoothed_ping}ms >= {}ms)",
                                self.name,
                                f.display_name,
                                flag_cfg.ping_optimization.max_ping_for_auto_ban_ms
                            ),
                        });
                    } else {
                        self.enforcement_punished = true;
                        let reason = fmt(&flag_cfg.commands.ban_message, trigger_vl, max_vl, "");
                        let raw_cmd = if !rule.ban_command.is_empty() {
                            rule.ban_command.as_str()
                        } else {
                            flag_cfg.commands.ban_command.as_str()
                        };
                        let (targets, log_console) = alerts.collect_alert();
                        effects.push(SideEffect::BroadcastAlert {
                            targets,
                            log_console,
                            message: format!(
                                "{prefix} Banned {} ({} x{trigger_vl}, ping={smoothed_ping}ms)",
                                self.name, f.display_name
                            ),
                        });
                        if raw_cmd.trim().eq_ignore_ascii_case("[ban]") || raw_cmd.trim().is_empty() {
                            effects.push(SideEffect::Ban {
                                uuid: self.uuid,
                                name: self.name.clone(),
                                reason,
                            });
                        } else {
                            effects.push(SideEffect::PunishmentCommand {
                                player_name: self.name.clone(),
                                command: fmt(raw_cmd, trigger_vl, max_vl, &reason),
                            });
                        }
                    }
                } else if hit_flag_kick || hit_global_kick {
                    let trigger_vl = if hit_flag_kick { cat_vl } else { global_vl };
                    self.enforcement_punished = true;
                    if !ban_blocked {
                        datastore.mark_kicked(self.uuid);
                    }
                    let reason = fmt(&flag_cfg.commands.kick_message, trigger_vl, max_vl, "");
                    let raw_cmd = if !rule.kick_command.is_empty() {
                        rule.kick_command.as_str()
                    } else {
                        flag_cfg.commands.kick_command.as_str()
                    };
                    let (targets, log_console) = alerts.collect_alert();
                    effects.push(SideEffect::BroadcastAlert {
                        targets,
                        log_console,
                        message: format!(
                            "{prefix} Kicked {} ({} x{trigger_vl}, ping={smoothed_ping}ms)",
                            self.name, f.display_name
                        ),
                    });
                    if raw_cmd.trim().eq_ignore_ascii_case("[kick]") || raw_cmd.trim().is_empty() {
                        effects.push(SideEffect::Kick {
                            uuid: self.uuid,
                            reason,
                        });
                    } else {
                        effects.push(SideEffect::PunishmentCommand {
                            player_name: self.name.clone(),
                            command: fmt(raw_cmd, trigger_vl, max_vl, &reason),
                        });
                    }
                }
            }
        }

        // Execute at most ONE setback per flush, with ping-aware cooldown & no stacking while in-flight.
        if !self.enforcement_punished && (need_hard_snap || need_setback) {
            let base_cd = flag_cfg.ping_optimization.setback_cooldown_ms;
            let eff_cd = base_cd
                .max((smoothed_ping.max(0) as u64).saturating_mul(2).saturating_add(300))
                .min(3_000);
            if now_ms.saturating_sub(self.last_snap_setback_ms) >= eff_cd
                && !self.setback.has_inflight_teleport(smoothed_ping)
            {
                self.last_snap_setback_ms = now_ms;
                if self.setback.last_known_good_position.is_none() {
                    self.setback.last_known_good_position =
                        Some(crate::setback::SetbackPosWithVector {
                            pos: Vec3d::new(self.physics.x, self.physics.y, self.physics.z),
                            vector: Vec3d::ZERO,
                        });
                }
                self.execute_setback(!need_hard_snap, need_hard_snap, base_cd, effects);
            }
        }
    }

    pub fn execute_setback(
        &mut self,
        simulate_next_tick: bool,
        is_resync: bool,
        base_cooldown_ms: u64,
        effects: &mut Vec<SideEffect>,
    ) {
        let in_vehicle = self.entities.self_entity.riding.is_some();
        let wearing_boots = self.physics.wearing_leather_boots(&self.inventory, in_vehicle);
        let (eff_w, eff_h) = self.physics.entity_dimensions(&self.entities);
        let action = self.setback.build_setback(
            &self.world,
            simulate_next_tick,
            is_resync,
            self.tx.last_sent_id(),
            self.physics.is_flying,
            in_vehicle,
            wearing_boots,
            self.client_version,
            eff_w,
            eff_h,
            self.physics.gravity,
            self.disable_grim,
            self.no_setback_perm,
            self.tx.smoothed_ping_ms(),
            base_cooldown_ms,
        );
        if let Some(act) = action {
            self.dispatch_setback_action(act, effects);
        }
    }

    pub fn dispatch_setback_action(&mut self, action: SetbackAction, effects: &mut Vec<SideEffect>) {
        match action {
            SetbackAction::FlagBadPacketsN => {
                let _ = self.checks.badpackets.n.flag(
                    &mut self.pending_flags,
                    "",
                    self.disable_grim,
                    self.experimental_checks,
                    false,
                    self.no_setback_perm,
                );
            }
            SetbackAction::SendTeleport {
                pos,
                yaw,
                pitch,
                teleport_id,
                flags,
                velocity,
                eject_vehicle,
            } => {
                if eject_vehicle {
                    // Vehicle setback uses `CMoveVehicle` (`SetbackTeleportUtil.java`), never foot `CPlayerPosition`.
                    let pkt = CMoveVehicle::new(pos.x, pos.y, pos.z, self.physics.yaw, self.physics.pitch);
                    let mut payload = Vec::with_capacity(32);
                    if pkt
                        .write_packet_data(&mut payload, &self.client_version)
                        .is_ok()
                    {
                        effects.push(SideEffect::SendRawPacket {
                            uuid: self.uuid,
                            packet_id: pumpkin_data::packet::clientbound::play::MOVE_VEHICLE.0,
                            payload,
                        });
                    }
                    self.vehicle_data
                        .vehicle_teleports
                        .push_back((self.tx.last_sent_id(), pos));
                    self.send_transaction(effects);
                    return;
                }
                let mut pflags = Vec::new();
                if flags.has(RelativeFlags::X) {
                    pflags.push(PositionFlag::X);
                }
                if flags.has(RelativeFlags::Y) {
                    pflags.push(PositionFlag::Y);
                }
                if flags.has(RelativeFlags::Z) {
                    pflags.push(PositionFlag::Z);
                }
                if flags.has(RelativeFlags::YAW) {
                    pflags.push(PositionFlag::YRot);
                }
                if flags.has(RelativeFlags::PITCH) {
                    pflags.push(PositionFlag::XRot);
                }
                let delta = velocity.unwrap_or(Vec3d::ZERO).to_pumpkin();
                let pkt = CPlayerPosition::new(
                    VarInt(teleport_id),
                    pos.to_pumpkin(),
                    delta,
                    yaw,
                    pitch,
                    pflags,
                );
                let mut payload = Vec::with_capacity(64);
                if pkt
                    .write_packet_data(&mut payload, &self.client_version)
                    .is_ok()
                {
                    effects.push(SideEffect::SendRawPacket {
                        uuid: self.uuid,
                        packet_id: pumpkin_data::packet::clientbound::play::PLAYER_POSITION.0,
                        payload,
                    });
                }
                // Single post-teleport sync ping (never send a pre-ping that shifts tx_received ahead).
                self.send_transaction(effects);
            }
        }
    }

    /// Periodic async heartbeat (`GrimPlayer.pollData`) with configurable reduced ping rate.
    pub fn poll_data(
        &mut self,
        uuid: Uuid,
        timeout_msg: &str,
        heartbeat_ms: u64,
        effects: &mut Vec<SideEffect>,
    ) {
        let now_ms = now_millis();
        let last_sent_ms = self.tx.last_sent_ms.load(Ordering::Relaxed);
        if last_sent_ms != 0 && last_sent_ms.saturating_add(heartbeat_ms.max(50)) < now_ms {
            self.send_transaction(effects);
        }
        let elapsed_ns = now_nanos().saturating_sub(self.tx.player_clock_at_least());
        if elapsed_ns > i64::from(self.max_transaction_time_secs) * 1_000_000_000 {
            effects.push(SideEffect::Kick {
                uuid,
                reason: timeout_msg.to_owned(),
            });
        }
    }

    #[must_use]
    pub fn queue_place_context(&mut self, ctx: BlockPlaceContext) -> bool {
        let rowing = crate::checks::multiactions::MultiActionsChecks::is_rowing_boat(
            &self.entities,
            self.vehicle_data.was_vehicle_switch,
            self.vehicle_data.next_vehicle_forward,
            self.vehicle_data.next_vehicle_horizontal,
        );
        let mut cancel = ctx.cancelled;
        let mut c = ctx;
        let eyes = self.physics.eye_heights(&self.entities);
        let reach = self.entities.self_entity.attributes.block_interaction_range.get();
        let is_creative = self.gamemode == GameMode::Creative;
        let in_vehicle = self.entities.self_entity.riding.is_some();
        let cam_self = self.camera.is_self();
        let give_movement_threshold =
            !self.packet_state.did_last_movement_include_position || self.physics.can_skip_ticks();
        let wearing_boots = self.inventory.boots().item_id == pumpkin_data::item::Item::LEATHER_BOOTS.id;
        self.checks.scaffolding.on_block_place(
            &mut c,
            &self.world,
            &self.block_history,
            self.current_tick,
            Vec3d::new(self.physics.x, self.physics.y, self.physics.z),
            self.physics.last_y,
            self.physics.yaw,
            self.physics.pitch,
            self.physics.last_yaw,
            self.physics.last_pitch,
            &eyes,
            reach,
            self.physics.movement_threshold(),
            give_movement_threshold,
            self.physics.is_sneaking,
            wearing_boots,
            self.physics.fall_distance,
            self.client_version,
            is_creative,
            in_vehicle,
            cam_self,
            &self.physics.trig,
            &mut self.pending_flags,
            self.disable_grim,
            self.experimental_checks,
            self.no_modify_perm,
        );
        cancel |= c.cancelled;
        if self.checks.multiactions.on_block_place(
            rowing,
            &mut self.pending_flags,
            self.disable_grim,
            self.experimental_checks,
            self.no_modify_perm,
        ) {
            cancel = true;
        }
        if !cancel {
            self.queued_places.push_back(c.clone());
            let can_gm = is_creative && self.entities.self_entity.op_level >= 2;
            let _ = crate::block_place::apply_predicted_placement_checked(
                &mut self.world,
                &c,
                self.physics.yaw,
                self.physics.pitch,
                self.physics.is_sneaking,
                can_gm,
                Vec3d::new(self.physics.x, self.physics.y, self.physics.z),
                Some(self.physics.bounding_box),
                self.client_version,
            );
        }
        cancel
    }
}
