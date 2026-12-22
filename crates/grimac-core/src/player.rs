//! Per-player `GrimPlayer` uniting physics state, latency compensation,
//! world/entity/inventory replicas, setback utility, and all check suites.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI32, Ordering};

use pumpkin_data::BlockStateId;
use pumpkin_protocol::java::client::play::{CPlayPing, CPlayerPosition};
use pumpkin_protocol::{ClientPacket, PositionFlag, VarInt};
use pumpkin_util::GameMode;
use pumpkin_util::version::JavaMinecraftVersion;
use uuid::Uuid;

use crate::SideEffect;

use crate::checks::{CheckSuite, FlagEvent};
use crate::config::{EnforcementConfig, GrimConfig};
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
use crate::latency::{LatencyQueue, LatencyTask, TransactionTracker, now_millis, now_nanos};
use crate::math::Vec3d;
use crate::prediction::PhysicsState;
use crate::punishment::{AlertManager, PunishmentAction, PunishmentManager};
use crate::setback::{SetbackAction, SetbackTeleportUtil};
use crate::world::CompensatedWorld;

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
    pub setback: SetbackTeleportUtil,
    pub checks: CheckSuite,
    pub punishments: PunishmentManager,
    pub pending_flags: Vec<FlagEvent>,
}

impl GrimPlayer {
    #[must_use]
    pub fn new(uuid: Uuid, name: String, entity_id: i32, gamemode: GameMode, cfg: &GrimConfig) -> Self {
        let punishments = PunishmentManager::from_config(cfg);
        let checks = CheckSuite::new(cfg, &punishments);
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
            setback: SetbackTeleportUtil::default(),
            checks,
            punishments,
            pending_flags: Vec::new(),
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig) {
        self.punishments = PunishmentManager::from_config(cfg);
        self.checks.reload(cfg, &self.punishments);
        self.experimental_checks = cfg.experimental_checks;
        self.spam_threshold = cfg.packet_spam_threshold;
        self.max_transaction_time_secs = cfg.max_transaction_time;
    }

    /// Encode a raw Java `CPlayPing` packet with the next negative `i16` transaction ID
    /// and immediately record it in `sent_queue` because WASM raw/extra packets bypass `PacketSentEvent`.
    #[must_use]
    pub fn build_ping_packet(&self) -> Option<(i32, Vec<u8>)> {
        let short_id = self.tx.next_transaction_id();
        self.tx.mark_sent_direct(short_id);
        let id = i32::from(short_id);
        let pkt = CPlayPing::new(id);
        let mut payload = Vec::with_capacity(4);
        pkt.write_packet_data(&mut payload, &JavaMinecraftVersion::V_26_4_1)
            .ok()?;
        Some((pumpkin_data::packet::clientbound::play::PING.0, payload))
    }

    /// Enqueue a transaction ping directly via the shell's unobserved raw-packet sender.
    pub fn send_transaction(&self, effects: &mut Vec<SideEffect>) {
        if let Some((packet_id, payload)) = self.build_ping_packet() {
            effects.push(SideEffect::SendRawPacket {
                uuid: self.uuid,
                packet_id,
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
                let _ = self.world.update_block(
                    x,
                    y,
                    z,
                    BlockStateId::new_or_air(state_id),
                    Vec3d::new(self.physics.x, self.physics.y, self.physics.z),
                );
            }
            LatencyTask::UnloadChunk { cx, cz } => {
                self.world.remove_chunk(cx, cz);
            }
            LatencyTask::LoadChunk(column) => {
                self.world.add_column(column);
            }
            LatencyTask::MultiBlockUpdate(updates) => {
                let ppos = Vec3d::new(self.physics.x, self.physics.y, self.physics.z);
                for (x, y, z, state_id) in updates {
                    let _ = self
                        .world
                        .update_block(x, y, z, BlockStateId::new_or_air(state_id), ppos);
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
                    if s.kind == crate::entities::EntityKind::FireworkRocket && s.data > 0 {
                        self.fireworks.add(s.entity_id);
                    }
                }
            }
            LatencyTask::MoveEntityDelta(mv) => {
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
                        ent.interpolation.begin(new_pos, mv.yaw, mv.pitch, steps);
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
            LatencyTask::TeleportEntity(tp) => {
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
                        ent.interpolation.begin(pos, Some(yaw), Some(pitch), steps);
                    }
                    if self.entities.self_entity.riding == Some(tp.entity_id) {
                        self.vehicle_data
                            .vehicle_teleports
                            .push_back((self.tx.last_sent_id(), pos));
                    }
                }
            }
            LatencyTask::SyncEntityPos(sync) => {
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
                    ent.interpolation
                        .begin(sync.pos, Some(sync.yaw), Some(sync.pitch), steps);
                }
                if self.entities.self_entity.riding == Some(sync.entity_id) {
                    self.vehicle_data
                        .vehicle_teleports
                        .push_back((self.tx.last_sent_id(), sync.pos));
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
                    self.fireworks.remove(id);
                    self.entities.entities_removed_this_tick.insert(id);
                }
            }
            LatencyTask::SetPassengers {
                vehicle_id,
                passengers,
            } => {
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
                self.world.set_dimension(min_y, height);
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
                }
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
                if direct {
                    if let Some(idx) = crate::entities::CompensatedInventory::map_direct_slot(slot) {
                        self.inventory.set_slot(idx, item);
                    }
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
                }
            }
            LatencyTask::SetHeldSlot(slot) => {
                if (0..=8).contains(&slot) {
                    self.inventory.selected_slot = slot as usize;
                    self.packet_state.last_slot_selected = slot;
                }
            }
            LatencyTask::CloseContainer => {
                self.inventory.open_window_id = 0;
            }
            LatencyTask::InitBorder(border) => {
                self.world.border.center_x = border.center_x;
                self.world.border.center_z = border.center_z;
                self.world.border.set_lerp_ticks(
                    border.old_diameter,
                    border.new_diameter,
                    border.speed_ticks,
                );
            }
            LatencyTask::SetRaining(raining) => {
                self.world.is_raining = raining;
            }
            LatencyTask::SetAbilities { can_fly, is_flying } => {
                self.physics.can_fly = can_fly;
                self.physics.is_flying = is_flying;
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
                marked_tx,
            } => {
                if let Some(g) = is_gliding {
                    if g != self.physics.is_gliding {
                        self.packet_state.gliding_change_transaction = marked_tx;
                        self.physics.point_three.is_gliding = g;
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
                let reverted = self.world.confirm_prediction(seq);
                if let Some((_, _, snap_pos)) = reverted.last() {
                    self.physics.last_x = self.physics.x;
                    self.physics.last_y = self.physics.y;
                    self.physics.last_z = self.physics.z;
                    self.physics.x = snap_pos.x;
                    self.physics.y = snap_pos.y;
                    self.physics.z = snap_pos.z;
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

    /// Flush all queued check flags through `PunishmentManager` and emit any requested side effects.
    pub fn flush_flags(
        &mut self,
        alerts: &AlertManager,
        datastore: &ViolationStore,
        discord: &DiscordWebhook,
        proxy_send: bool,
        enforcement: &EnforcementConfig,
        effects: &mut Vec<SideEffect>,
    ) {
        let flags = std::mem::take(&mut self.pending_flags);
        if flags.is_empty() {
            return;
        }
        // Join/spawn grace: ignore false flags while chunks, teleports, and first pong settle.
        if now_millis().saturating_sub(self.tx.join_time_ms) < enforcement.join_grace_ms
            || self.tx.last_received_id() < 1
        {
            return;
        }
        let mut need_setback = false;
        let mut need_snap_back = false;
        let mut last_logged: Option<(String, usize)> = None;
        let ping_ms = self.tx.transaction_ping_ms();
        for f in flags {
            // Never let teleport-echo desync feedback loops escalate into kick/ban.
            if f.check_name == "BadPacketsN" {
                continue;
            }
            if f.request_setback {
                need_setback = true;
            }
            let actions = self.punishments.handle_violation(
                &self.name,
                f.check_name,
                f.alt_name,
                &f.display_name,
                f.experimental,
                &f.verbose,
            );
            for act in actions {
                match act {
                    PunishmentAction::Alert { formatted } => {
                        let (targets, log_console) = alerts.collect_alert();
                        effects.push(SideEffect::BroadcastAlert {
                            targets,
                            log_console,
                            message: formatted,
                        });
                    }
                    PunishmentAction::Log { check_name, vl, verbose } => {
                        self.session_logged_vl = self.session_logged_vl.saturating_add(1);
                        last_logged = Some((check_name.clone(), self.session_logged_vl));
                        if enforcement.setback_on_log {
                            need_snap_back = true;
                        }
                        datastore.record(ViolationRecord::new(
                            self.uuid,
                            self.name.clone(),
                            check_name,
                            vl,
                            verbose,
                            ping_ms,
                        ));
                    }
                    PunishmentAction::Webhook { check_name, vl, verbose, .. } => {
                        discord.send_violation(
                            self.name.clone(),
                            check_name,
                            vl,
                            verbose,
                            ping_ms,
                            self.brand.clone(),
                        );
                    }
                    PunishmentAction::Proxy { formatted } => {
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
                    PunishmentAction::Command { command } => {
                        effects.push(SideEffect::PunishmentCommand {
                            player_name: self.name.clone(),
                            command,
                        });
                    }
                }
            }
        }
        if need_snap_back {
            let now = now_millis();
            if now.saturating_sub(self.last_snap_setback_ms) >= enforcement.setback_cooldown_ms {
                self.last_snap_setback_ms = now;
                if self.setback.last_known_good_position.is_none() {
                    self.setback.last_known_good_position =
                        Some(crate::setback::SetbackPosWithVector {
                            pos: Vec3d::new(self.physics.x, self.physics.y, self.physics.z),
                            vector: Vec3d::ZERO,
                        });
                }
                self.execute_setback(false, true, effects);
            }
        } else if need_setback {
            self.execute_setback(true, false, effects);
        }
        if !self.enforcement_punished
            && let Some((check_name, total_vl)) = last_logged
        {
            let was_kicked = datastore.was_kicked(self.uuid);
            if was_kicked
                && enforcement.repeat_ban_vl_threshold > 0
                && total_vl >= enforcement.repeat_ban_vl_threshold
            {
                self.enforcement_punished = true;
                let reason = enforcement
                    .ban_message
                    .replace("%check%", &check_name)
                    .replace("%vl%", &total_vl.to_string());
                let (targets, log_console) = alerts.collect_alert();
                effects.push(SideEffect::BroadcastAlert {
                    targets,
                    log_console,
                    message: format!(
                        "[Grim] Banned {} (repeat offender: {check_name} x{total_vl})",
                        self.name
                    ),
                });
                effects.push(SideEffect::Ban {
                    uuid: self.uuid,
                    name: self.name.clone(),
                    reason,
                });
            } else if !was_kicked
                && enforcement.kick_vl_threshold > 0
                && total_vl >= enforcement.kick_vl_threshold
            {
                self.enforcement_punished = true;
                datastore.mark_kicked(self.uuid);
                let reason = enforcement
                    .kick_message
                    .replace("%check%", &check_name)
                    .replace("%vl%", &total_vl.to_string());
                let (targets, log_console) = alerts.collect_alert();
                effects.push(SideEffect::BroadcastAlert {
                    targets,
                    log_console,
                    message: format!(
                        "[Grim] Kicked {} ({check_name} x{total_vl}) - repeat offense will BAN",
                        self.name
                    ),
                });
                effects.push(SideEffect::Kick {
                    uuid: self.uuid,
                    reason,
                });
            }
        }
    }

    pub fn execute_setback(
        &mut self,
        simulate_next_tick: bool,
        is_resync: bool,
        effects: &mut Vec<SideEffect>,
    ) {
        let action = self.setback.build_setback(
            &self.world,
            simulate_next_tick,
            is_resync,
            self.tx.last_sent_id(),
            self.physics.is_flying,
            self.entities.self_entity.riding.is_some(),
            self.physics.pose.width(),
            self.physics.pose.height(),
            self.physics.gravity,
            self.disable_grim,
            self.no_setback_perm,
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
                ..
            } => {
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
                self.send_transaction(effects);
                let mut payload = Vec::with_capacity(64);
                if pkt
                    .write_packet_data(&mut payload, &JavaMinecraftVersion::V_26_4_1)
                    .is_ok()
                {
                    effects.push(SideEffect::SendRawPacket {
                        uuid: self.uuid,
                        packet_id: pumpkin_data::packet::clientbound::play::PLAYER_POSITION.0,
                        payload,
                    });
                }
                self.send_transaction(effects);
            }
        }
    }

    /// Periodic async heartbeat (`GrimPlayer.pollData`).
    pub fn poll_data(&mut self, uuid: Uuid, timeout_msg: &str, effects: &mut Vec<SideEffect>) {
        let now_ms = now_millis();
        let last_sent_ms = self.tx.last_sent_ms.load(Ordering::Relaxed);
        if last_sent_ms != 0 && last_sent_ms + 80 < now_ms {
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
        self.checks.scaffolding.on_block_place(
            &mut c,
            &self.world,
            &self.block_history,
            self.current_tick,
            Vec3d::new(self.physics.x, self.physics.y, self.physics.z),
            self.physics.yaw,
            self.physics.pitch,
            self.physics.last_yaw,
            self.physics.last_pitch,
            &eyes,
            reach,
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
            let can_gm = is_creative && self.entities.self_entity.op_level >= 2;
            let _ = crate::block_place::apply_predicted_placement(
                &mut self.world,
                &c,
                self.physics.yaw,
                self.physics.is_sneaking,
                can_gm,
                Vec3d::new(self.physics.x, self.physics.y, self.physics.z),
            );
        }
        cancel
    }
}
