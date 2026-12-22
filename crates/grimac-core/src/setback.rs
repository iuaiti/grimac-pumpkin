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

    #[must_use]
    pub fn inside_unloaded_chunk(&self, world: &CompensatedWorld, x: f64, z: f64, tx_received: i32, disable_grim: bool) -> bool {
        if disable_grim {
            return false;
        }
        let cx = (x.floor() as i32) >> 4;
        let cz = (z.floor() as i32) >> 4;
        match world.get_column(cx, cz) {
            None => true,
            Some(col) => col.transaction >= tx_received || !self.has_accepted_spawn_teleport,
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
        let data = TeleportData {
            location,
            yaw,
            pitch,
            velocity,
            flags,
            transaction,
            teleport_id,
        };
        self.pending_teleports.push_back(data.clone());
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

    /// Validate inbound teleport confirm (26.3+ / 26.4.1 includes echoed pos/yaw/pitch).
    pub fn check_teleport_queue(
        &mut self,
        player_pos: Vec3d,
        rx_pos: Vec3d,
        rx_yaw: f32,
        rx_pitch: f32,
        tx_received: i32,
        movement_threshold: f64,
    ) -> (TeleportAcceptData, Vec<SetbackAction>) {
        let mut actions = Vec::new();
        let mut accept = TeleportAcceptData::default();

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
                movement_threshold
            } else {
                0.0
            };
            let matches_pos = (expected.x - rx_pos.x).abs() <= threshold
                && (expected.y - rx_pos.y).abs() <= threshold
                && (expected.z - rx_pos.z).abs() <= threshold;

            if tx_received == tp.transaction && matches_pos && tp.is_valid_rotation(rx_yaw, rx_pitch)
            {
                let _ = self.pending_teleports.pop_front();
                self.has_accepted_spawn_teleport = true;
                self.block_offsets = false;
                if let Some(ref mut req) = self.required_setback
                    && req.teleport_data.transaction == tp.transaction
                {
                    req.is_complete = true;
                    accept.setback = Some(req.clone());
                }
                accept.is_teleport = true;
                accept.teleport_data = Some(tp);
                break;
            }
            if tx_received > tp.transaction {
                actions.push(SetbackAction::FlagBadPacketsN);
                let _ = self.pending_teleports.pop_front();
                if let Some(ref mut req) = self.required_setback {
                    req.is_plugin = false;
                }
                if self.pending_teleports.is_empty()
                    && let Some(ref req) = self.required_setback
                {
                    actions.push(SetbackAction::SendTeleport {
                        pos: req.teleport_data.location,
                        yaw: 0.0,
                        pitch: 0.0,
                        teleport_id: req.teleport_data.teleport_id,
                        flags: RelativeFlags::YAW.or(RelativeFlags::PITCH),
                        velocity: req.velocity,
                        eject_vehicle: req.vehicle,
                    });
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
        } else if self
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
    #[allow(clippy::too_many_arguments)]
    pub fn build_setback(
        &mut self,
        world: &CompensatedWorld,
        simulate_next_tick: bool,
        is_resync: bool,
        tx_sent: i32,
        is_flying: bool,
        in_vehicle: bool,
        pose_width: f32,
        pose_height: f32,
        gravity: f64,
        disable_grim: bool,
        no_setback_perm: bool,
    ) -> Option<SetbackAction> {
        if disable_grim || no_setback_perm {
            return None;
        }
        let good = self.last_known_good_position.clone()?;
        if let Some(ref mut req) = self.required_setback {
            req.is_plugin = false;
        }
        let now = now_millis();
        if self.is_pending_setback() && now.saturating_sub(self.last_world_resync_ms) < 500 {
            return None;
        }
        self.last_world_resync_ms = now;
        let mut target_pos = good.pos;
        let mut target_vel = good.vector;
        if simulate_next_tick {
            let bb = Aabb::from_pos_size(target_pos.x, target_pos.y, target_pos.z, pose_width, pose_height);
            let (moved, _) = Collisions::collide(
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
                false,
                0.0,
                in_vehicle,
                true,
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
        let on_ground = !Collisions::is_empty(
            world,
            Aabb::from_pos_size(target_pos.x, target_pos.y, target_pos.z, pose_width, 0.0)
                .expand_min(0.0, -1.0E-7, 0.0),
            target_pos.x,
            target_pos.y,
            target_pos.z,
            false,
            false,
            0.0,
            in_vehicle,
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
