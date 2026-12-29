//! Teleport queue, setback execution, and next-tick physics simulation
//! matching `SetbackTeleportUtil.java`.

use std::collections::VecDeque;

use crate::collisions::Collisions;
use crate::data::{RelativeFlags, SetBackData, TeleportAcceptData, TeleportData};
use crate::latency::now_millis;
use crate::math::{Aabb, Vec3d};
use crate::world::CompensatedWorld;

/// Last validated position + velocity pair (`SetbackPosWithVector`).
#[derive(Debug, Clone)]
pub struct SetbackPosWithVector {
    pub pos: Vec3d,
    pub vector: Vec3d,
}

/// Output instruction for `packets.rs` to transmit to the real Pumpkin `Player`.
#[derive(Debug, Clone)]
pub enum SetbackAction {
    SendTeleport {
        pos: Vec3d,
        yaw: f32,
        pitch: f32,
        teleport_id: i32,
        flags: RelativeFlags,
        velocity: Option<Vec3d>,
        eject_vehicle: bool,
    },
    FlagBadPacketsN,
}

/// Full `SetbackTeleportUtil` state machine.
#[derive(Debug, Default)]
pub struct SetbackTeleportUtil {
    pub pending_teleports: VecDeque<TeleportData>,
    pub has_accepted_spawn_teleport: bool,
    pub block_offsets: bool,
    pub last_known_good_position: Option<SetbackPosWithVector>,
    pub is_sending_setback: bool,
    pub cheat_vehicle_interpolation_delay: i32,
    pub required_setback: Option<SetBackData>,
    pub last_world_resync_ms: u64,
    pub last_teleport_sent_ms: u64,
    pub post_teleport_grace_ticks: i32,
}

impl SetbackTeleportUtil {
    #[must_use]
    pub fn is_pending_setback(&self) -> bool {
        self.required_setback.as_ref().is_some_and(|s| {
            !s.teleport_data.flags.has(RelativeFlags::X)
                && !s.teleport_data.flags.has(RelativeFlags::Y)
                && !s.teleport_data.flags.has(RelativeFlags::Z)
                && !s.is_complete
        })
    }

    /// Returns `true` while a teleport or setback is still within its expected RTT window.
    /// Used to avoid spamming stacked setback teleports while one is already in flight.
    #[must_use]
    pub fn has_inflight_teleport(&self, ping_ms: i64) -> bool {
        let Some(latest) = self.pending_teleports.back() else {
            return false;
        };
        let window_ms = ((ping_ms.max(0) as u64).saturating_mul(2).saturating_add(450)).clamp(700, 4_000);
        now_millis().saturating_sub(latest.sent_ms) < window_ms
    }

    /// Returns `true` while a server/plugin teleport (`teleport_id >= 0`, NOT a Grim
    /// violation setback) is still within its expected RTT window.
    ///
    /// Matches Grim `SetbackTeleportUtil`: violation setbacks do NOT set `blockOffsets`
    /// and must never exempt a cheater who ignores a setback from ongoing checks/alerts.
    #[must_use]
    pub fn has_inflight_server_teleport(&self, ping_ms: i64) -> bool {
        let Some(latest) = self
            .pending_teleports
            .iter()
            .rev()
            .find(|tp| tp.teleport_id >= 0)
        else {
            return false;
        };
        let window_ms = ((ping_ms.max(0) as u64).saturating_mul(2).saturating_add(450)).clamp(700, 4_000);
        now_millis().saturating_sub(latest.sent_ms) < window_ms
    }

    /// Returns `true` when post-teleport settle grace is active (after accepting a teleport).
    #[must_use]
    pub const fn in_post_teleport_grace(&self) -> bool {
        self.post_teleport_grace_ticks > 0
    }

    pub const fn tick_grace(&mut self) {
        if self.post_teleport_grace_ticks > 0 {
            self.post_teleport_grace_ticks -= 1;
        }
    }

    #[must_use]
    pub fn inside_unloaded_chunk(&self, world: &CompensatedWorld, x: f64, z: f64, tx_received: i32, disable_grim: bool) -> bool {
        if disable_grim {
            return false;
        }
        let cx = (x.floor() as i32) >> 4;
        let cz = (z.floor() as i32) >> 4;
        match world.get_column(cx, cz) {
            None => true,
            Some(col) => col.transaction > tx_received,
        }
    }

    #[must_use]
    pub fn should_block_movement(&self, world: &CompensatedWorld, x: f64, z: f64, tx_received: i32, disable_grim: bool) -> bool {
        self.inside_unloaded_chunk(world, x, z, tx_received, disable_grim)
            || self.block_offsets
            || self.required_setback.as_ref().is_some_and(|s| !s.is_complete)
    }

    pub fn add_sent_teleport(
        &mut self,
        location: Vec3d,
        yaw: f32,
        pitch: f32,
        velocity: Option<Vec3d>,
        transaction: i32,
        flags: RelativeFlags,
        plugin: bool,
        teleport_id: i32,
    ) {
        let now = now_millis();
        self.last_teleport_sent_ms = now;
        let data = TeleportData {
            location,
            yaw,
            pitch,
            velocity,
            flags,
            transaction,
            teleport_id,
            sent_ms: now,
        };
        while self.pending_teleports.len() >= 12 {
            let _ = self.pending_teleports.pop_front();
        }
        self.pending_teleports.push_back(data);
        let base = self
            .last_known_good_position
            .as_ref()
            .map_or(Vec3d::ZERO, |p| p.pos);
        let safe_pos = Vec3d::new(
            if flags.has(RelativeFlags::X) {
                base.x + location.x
            } else {
                location.x
            },
            if flags.has(RelativeFlags::Y) {
                base.y + location.y
            } else {
                location.y
            },
            if flags.has(RelativeFlags::Z) {
                base.z + location.z
            } else {
                location.z
            },
        );
        self.required_setback = Some(SetBackData {
            teleport_data: TeleportData {
                location: safe_pos,
                yaw: 0.0,
                pitch: 0.0,
                velocity,
                flags: RelativeFlags::YAW.or(RelativeFlags::PITCH),
                transaction,
                teleport_id,
                sent_ms: now,
            },
            yaw,
            pitch,
            velocity: None,
            vehicle: false,
            on_ground: false,
            is_complete: false,
            is_plugin: plugin,
            ticks_complete: 0,
        });
        self.last_known_good_position = Some(SetbackPosWithVector {
            pos: safe_pos,
            vector: Vec3d::ZERO,
        });
    }

    /// Validate inbound teleport confirm (`26.3+`/`26.4.1` native AND `1.21.4-26.2` via PumpkinVia).
    ///
    /// Matches by `teleport_id` first so older clients via PumpkinVia (where `SPlayPong` arrives
    /// before the synthesized `ACCEPT_TELEPORTATION`) and high-ping connections never get stuck
    /// in an infinite rubberband loop.
    #[allow(clippy::too_many_arguments)]
    pub fn check_teleport_queue(
        &mut self,
        teleport_id: i32,
        player_pos: Vec3d,
        rx_pos: Vec3d,
        rx_yaw: f32,
        rx_pitch: f32,
        tx_received: i32,
        movement_threshold: f64,
        ping_ms: i64,
        grace_ticks: i32,
    ) -> (TeleportAcceptData, Vec<SetbackAction>) {
        let mut actions = Vec::new();
        let mut accept = TeleportAcceptData::default();
        let now = now_millis();

        // 1. Primary match by exact `teleport_id` (works for both native 26.4.1 and PumpkinVia <= 26.2).
        if let Some(idx) = self
            .pending_teleports
            .iter()
            .position(|tp| tp.teleport_id == teleport_id)
        {
            let tp = self.pending_teleports[idx].clone();
            let expected = Vec3d::new(
                if tp.flags.has(RelativeFlags::X) {
                    player_pos.x + tp.location.x
                } else {
                    tp.location.x
                },
                if tp.flags.has(RelativeFlags::Y) {
                    player_pos.y + tp.location.y
                } else {
                    tp.location.y
                },
                if tp.flags.has(RelativeFlags::Z) {
                    player_pos.z + tp.location.z
                } else {
                    tp.location.z
                },
            )
            .clamp_world();
            let threshold = if tp.flags.is_relative_pos() {
                movement_threshold.max(0.05)
            } else {
                1.0E-3
            };
            let matches_pos = (expected.x - rx_pos.x).abs() <= threshold
                && (expected.y - rx_pos.y).abs() <= threshold
                && (expected.z - rx_pos.z).abs() <= threshold;
            // Accept by ID when position/rotation match, OR when it is a server/Via teleport
            // whose echoed position came from a relative flag or slightly older position.
            if matches_pos || tp.flags.is_relative_pos() || tp.is_valid_rotation(rx_yaw, rx_pitch) {
                for _ in 0..=idx {
                    let _ = self.pending_teleports.pop_front();
                }
                self.has_accepted_spawn_teleport = true;
                self.block_offsets = false;
                self.post_teleport_grace_ticks = self.post_teleport_grace_ticks.max(grace_ticks);
                if let Some(ref mut req) = self.required_setback
                    && (req.teleport_data.teleport_id == tp.teleport_id
                        || self.pending_teleports.is_empty())
                {
                    req.is_complete = true;
                    accept.setback = Some(req.clone());
                }
                self.last_known_good_position = Some(SetbackPosWithVector {
                    pos: rx_pos,
                    vector: Vec3d::ZERO,
                });
                accept.is_teleport = true;
                accept.teleport_data = Some(tp);
                return (accept, actions);
            }
        }

        // 2. Fallback: prune genuinely stale/ignored teleports without spawning an infinite resend loop.
        let stale_ms = (ping_ms.max(0) as u64).saturating_mul(3).saturating_add(2_500);
        while let Some(tp) = self.pending_teleports.front().cloned() {
            let expected = Vec3d::new(
                if tp.flags.has(RelativeFlags::X) {
                    player_pos.x + tp.location.x
                } else {
                    tp.location.x
                },
                if tp.flags.has(RelativeFlags::Y) {
                    player_pos.y + tp.location.y
                } else {
                    tp.location.y
                },
                if tp.flags.has(RelativeFlags::Z) {
                    player_pos.z + tp.location.z
                } else {
                    tp.location.z
                },
            )
            .clamp_world();
            let threshold = if tp.flags.is_relative_pos() {
                movement_threshold.max(0.05)
            } else {
                1.0E-3
            };
            let matches_pos = (expected.x - rx_pos.x).abs() <= threshold
                && (expected.y - rx_pos.y).abs() <= threshold
                && (expected.z - rx_pos.z).abs() <= threshold;

            if matches_pos && tp.is_valid_rotation(rx_yaw, rx_pitch) {
                let _ = self.pending_teleports.pop_front();
                self.has_accepted_spawn_teleport = true;
                self.block_offsets = false;
                self.post_teleport_grace_ticks = self.post_teleport_grace_ticks.max(grace_ticks);
                if let Some(ref mut req) = self.required_setback
                    && (req.teleport_data.transaction == tp.transaction
                        || self.pending_teleports.is_empty())
                {
                    req.is_complete = true;
                    accept.setback = Some(req.clone());
                }
                self.last_known_good_position = Some(SetbackPosWithVector {
                    pos: rx_pos,
                    vector: Vec3d::ZERO,
                });
                accept.is_teleport = true;
                accept.teleport_data = Some(tp);
                break;
            }
            if tx_received > tp.transaction + 6 && now.saturating_sub(tp.sent_ms) > stale_ms {
                actions.push(SetbackAction::FlagBadPacketsN);
                let _ = self.pending_teleports.pop_front();
                if self.pending_teleports.is_empty() {
                    self.block_offsets = false;
                    if let Some(ref mut req) = self.required_setback {
                        req.is_complete = true;
                    }
                }
            } else {
                break;
            }
        }
        (accept, actions)
    }

    pub fn check_vehicle_teleport_queue(
        &mut self,
        vehicle_teleports: &mut VecDeque<(i32, Vec3d)>,
        x: f64,
        y: f64,
        z: f64,
        tx_received: i32,
    ) -> bool {
        while let Some(&(tx, pos)) = vehicle_teleports.front() {
            if tx_received < tx {
                break;
            }
            if pos.x == x && pos.y == y && pos.z == z {
                let _ = vehicle_teleports.pop_front();
                return true;
            }
            if tx_received > tx + 1 {
                let _ = vehicle_teleports.pop_front();
            } else {
                break;
            }
        }
        false
    }

    pub fn on_prediction_complete(
        &mut self,
        has_setback_in_data: bool,
        clean_tick: bool,
        after_tick_pos: Vec3d,
        after_tick_vel: Vec3d,
    ) {
        if has_setback_in_data {
            if self.cheat_vehicle_interpolation_delay > 0 {
                self.cheat_vehicle_interpolation_delay = 10;
            }
            self.last_known_good_position = Some(SetbackPosWithVector {
                pos: after_tick_pos,
                vector: after_tick_vel,
            });
        } else if clean_tick
            && self
                .required_setback
                .as_ref()
                .is_none_or(|r| r.is_complete)
        {
            if self.cheat_vehicle_interpolation_delay > 0 {
                self.cheat_vehicle_interpolation_delay -= 1;
            }
            self.last_known_good_position = Some(SetbackPosWithVector {
                pos: after_tick_pos,
                vector: after_tick_vel,
            });
        }
        if let Some(ref mut req) = self.required_setback {
            req.tick();
        }
    }

    /// Build a violation or force-resync setback matching `blockMovementsUntilResync`.
    /// Uses ping-aware cooldowns and suppresses stacked setbacks while a teleport is already in flight.
    #[allow(clippy::too_many_arguments)]
    pub fn build_setback(
        &mut self,
        world: &CompensatedWorld,
        simulate_next_tick: bool,
        is_resync: bool,
        tx_sent: i32,
        is_flying: bool,
        in_vehicle: bool,
        wearing_leather_boots: bool,
        client_version: pumpkin_util::version::JavaMinecraftVersion,
        pose_width: f32,
        pose_height: f32,
        gravity: f64,
        disable_grim: bool,
        no_setback_perm: bool,
        ping_ms: i64,
        base_cooldown_ms: u64,
    ) -> Option<SetbackAction> {
        if disable_grim || no_setback_perm {
            return None;
        }
        let good = self.last_known_good_position.clone()?;
        let now = now_millis();
        let effective_cooldown = base_cooldown_ms
            .max((ping_ms.max(0) as u64).saturating_mul(2).saturating_add(300))
            .min(3_000);
        if now.saturating_sub(self.last_world_resync_ms) < effective_cooldown
            || self.has_inflight_teleport(ping_ms)
        {
            return None;
        }
        if let Some(ref mut req) = self.required_setback {
            req.is_plugin = false;
        }
        self.last_world_resync_ms = now;
        let mut target_pos = good.pos;
        let mut target_vel = good.vector;
        if simulate_next_tick {
            let bb = Aabb::from_pos_size(target_pos.x, target_pos.y, target_pos.z, pose_width, pose_height);
            let mut dummy_step = false;
            let (moved, _) = Collisions::collide_ex(
                world,
                bb,
                target_pos,
                target_vel,
                target_vel,
                target_vel.y,
                0.6,
                false,
                false,
                false,
                wearing_leather_boots,
                0.0,
                in_vehicle,
                true,
                client_version,
                &mut dummy_step,
                |_, _, _| false,
            );
            target_pos += moved;
            if moved.x != target_vel.x {
                target_vel.x = 0.0;
            }
            if moved.y != target_vel.y {
                target_vel.y = 0.0;
            }
            if moved.z != target_vel.z {
                target_vel.z = 0.0;
            }
            target_vel.y = (target_vel.y - gravity) * (0.98_f32 as f64);
            target_vel.x *= 0.91;
            target_vel.z *= 0.91;
        }
        let vel_opt = if !simulate_next_tick {
            // Hard snap-back: zero momentum so the player visibly stops/jerks back.
            Some(Vec3d::ZERO)
        } else if !self.has_accepted_spawn_teleport || is_flying {
            None
        } else if target_vel.length_sq() > 0.0 {
            Some(target_vel)
        } else {
            None
        };
        if is_resync {
            self.block_offsets = true;
        }
        let teleport_id = {
            use std::sync::atomic::{AtomicI32, Ordering};
            static NEXT_TP_ID: AtomicI32 = AtomicI32::new(-1);
            let id = NEXT_TP_ID.fetch_sub(1, Ordering::Relaxed);
            if id >= 0 {
                NEXT_TP_ID.store(-2, Ordering::Relaxed);
                -1
            } else {
                id
            }
        };
        let on_ground = !Collisions::is_empty_versioned(
            world,
            Aabb::from_pos_size(target_pos.x, target_pos.y, target_pos.z, pose_width, 0.0)
                .expand_min(0.0, -1.0E-7, 0.0),
            target_pos.x,
            target_pos.y,
            target_pos.z,
            false,
            wearing_leather_boots,
            0.0,
            in_vehicle,
            client_version,
        );
        self.add_sent_teleport(
            target_pos,
            0.0,
            0.0,
            vel_opt,
            tx_sent,
            RelativeFlags::YAW.or(RelativeFlags::PITCH),
            false,
            teleport_id,
        );
        if let Some(ref mut req) = self.required_setback {
            req.on_ground = on_ground;
            req.velocity = vel_opt;
            req.vehicle = in_vehicle;
        }
        if in_vehicle {
            self.cheat_vehicle_interpolation_delay = i32::MAX;
        }
        Some(SetbackAction::SendTeleport {
            pos: target_pos,
            yaw: 0.0,
            pitch: 0.0,
            teleport_id,
            flags: RelativeFlags::YAW.or(RelativeFlags::PITCH),
            velocity: vel_opt,
            eject_vehicle: in_vehicle,
        })
    }
}
