//! Per-player `GrimPlayer` uniting physics state, latency compensation,
//! world/entity/inventory replicas, setback utility, and all check suites.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use pumpkin_core::entity::player::Player;
use pumpkin_core::net::DisconnectReason;
use pumpkin_core::server::Server;
use pumpkin_data::BlockStateId;
use pumpkin_protocol::java::client::play::{CPlayPing, CPlayerPosition};
use pumpkin_protocol::{ClientPacket, PositionFlag, VarInt};
use pumpkin_util::GameMode;
use pumpkin_util::text::TextComponent;
use pumpkin_util::version::JavaMinecraftVersion;
use uuid::Uuid;

use crate::checks::{CheckSuite, FlagEvent};
use crate::config::GrimConfig;
use crate::data::{
    BlockBreakContext, BlockPlaceContext, BlockPlaceSnapshot, PacketStateData, PlayerBlockHistory,
    RelativeFlags, RotationData, VehicleData,
};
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
    pub queued_places: VecDeque<BlockPlaceSnapshot>,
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
            queued_places: VecDeque::new(),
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

    /// Encode a raw Java `CPlayPing` packet with the next negative `i16` transaction ID.
    #[must_use]
    pub fn build_ping_packet(&self) -> Option<(i32, Vec<u8>)> {
        let id = i32::from(self.tx.next_transaction_id());
        let pkt = CPlayPing::new(id);
        let mut payload = Vec::with_capacity(4);
        pkt.write_packet_data(&mut payload, &JavaMinecraftVersion::V_26_4_1)
            .ok()?;
        Some((pumpkin_data::packet::clientbound::play::PING.0, payload))
    }

    /// Send a transaction ping directly via Pumpkin's unobserved raw packet API.
    pub fn send_transaction(&self, player: &Player) {
        if let Some((pid, payload)) = self.build_ping_packet()
            && let pumpkin_core::net::ClientPlatform::Java(ref java) = *player.client
        {
            let _ = java.try_enqueue_raw_packet_direct(pid, &payload);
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

    /// Increment spam counter and kick player when exceeding `packet-spam-threshold`.
    pub fn on_packet_cancel(&self, player: &Player, disconnect_msg: &str) {
        if self.spam_threshold == -1 {
            return;
        }
        if self.cancelled_packets.fetch_add(1, Ordering::Relaxed) + 1 > self.spam_threshold {
            self.cancelled_packets.store(0, Ordering::Relaxed);
            player.kick(
                DisconnectReason::Unknown,
                &TextComponent::text(disconnect_msg.to_owned()),
            );
        }
    }

    /// Flush all queued check flags through `PunishmentManager` and execute any requested setbacks.
    pub fn flush_flags(
        &mut self,
        server: &Arc<Server>,
        player: &Player,
        alerts: &AlertManager,
    ) {
        let flags = std::mem::take(&mut self.pending_flags);
        let mut need_setback = false;
        for f in flags {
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
                        alerts.broadcast_alert(server, &formatted);
                    }
                    PunishmentAction::Log { check_name, vl, verbose } => {
                        tracing::debug!(player = %self.name, check = check_name, vl, verbose = %verbose, "grim flag");
                    }
                    PunishmentAction::Webhook { formatted } | PunishmentAction::Proxy { formatted } => {
                        tracing::debug!(player = %self.name, msg = %formatted, "grim webhook/proxy event");
                    }
                    PunishmentAction::Command { command } => {
                        tracing::info!(player = %self.name, command = %command, "grim punishment command queued");
                    }
                }
            }
        }
        if need_setback {
            self.execute_setback(player, true, false);
        }
    }

    pub fn execute_setback(&mut self, player: &Player, simulate_next_tick: bool, is_resync: bool) {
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
            self.dispatch_setback_action(player, act);
        }
    }

    pub fn dispatch_setback_action(&mut self, player: &Player, action: SetbackAction) {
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
                self.send_transaction(player);
                player.send_teleport_packet(&pkt);
                self.send_transaction(player);
            }
        }
    }

    /// Periodic async heartbeat (`GrimPlayer.pollData`).
    pub fn poll_data(&mut self, player: &Player, timeout_msg: &str) {
        let now_ms = now_millis();
        let last_sent_ms = self.tx.last_sent_ms.load(Ordering::Relaxed);
        if last_sent_ms != 0 && last_sent_ms + 80 < now_ms {
            self.send_transaction(player);
        }
        let elapsed_ns = now_nanos().saturating_sub(self.tx.player_clock_at_least());
        if elapsed_ns > i64::from(self.max_transaction_time_secs) * 1_000_000_000 {
            player.kick(
                DisconnectReason::Unknown,
                &TextComponent::text(timeout_msg.to_owned()),
            );
        }
    }

    pub fn push_place_snapshot(&mut self, snap: BlockPlaceSnapshot) {
        self.queued_places.push_back(snap);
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
        cancel
    }
}
