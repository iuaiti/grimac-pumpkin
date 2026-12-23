//! Prediction, ground-spoof, phase, NoFall, NoSlow, and FlightA checks.

use std::sync::atomic::{AtomicI32, Ordering};

use pumpkin_util::version::JavaMinecraftVersion;

use crate::collisions::Collisions;
use crate::config::GrimConfig;
use crate::data::PredictionComplete;
use crate::entities::{CompensatedEntities, EntityKind};
use crate::math::Aabb;
use crate::prediction::PhysicsState;
use crate::punishment::PunishmentManager;
use crate::world::CompensatedWorld;

use super::{CheckMeta, CheckState, FlagEvent};

static SIM_FLAG_COUNTER: AtomicI32 = AtomicI32::new(0);

#[derive(Debug)]
pub struct PredictionChecks {
    // Simulation (OffsetHandler)
    pub simulation: CheckState,
    pub sim_decay_multiplier: f64,
    pub sim_threshold: f64,
    pub sim_immediate_setback: f64,
    pub sim_max_advantage: f64,
    pub sim_max_ceiling: f64,
    pub sim_setback_vl_threshold: f64,
    pub advantage_gained: f64,

    // GroundSpoof
    pub ground_spoof: CheckState,

    // Phase
    pub phase: CheckState,
    pub phase_old_bb: Aabb,

    // NoFall
    pub no_fall: CheckState,
    pub flip_player_ground_status: bool,

    // NoSlow
    pub no_slow: CheckState,
    pub no_slow_threshold: f64,
    pub no_slow_best_offset: f64,
    pub no_slow_flagged_last_tick: bool,

    // FlightA
    pub flight_a: CheckState,

    // Debug
    pub debug_console: bool,
}

impl PredictionChecks {
    #[must_use]
    pub fn new(cfg: &GrimConfig) -> Self {
        Self {
            simulation: CheckState::new(
                CheckMeta {
                    name: "Simulation",
                    config_name: "Simulation",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.prediction.simulation",
                    description: "Moved differently than predicted movement simulation",
                    default_decay: 0.02,
                    default_setback_vl: 25.0,
                    experimental: false,
                },
                -1,
            ),
            sim_decay_multiplier: cfg.simulation.setback_decay_multiplier,
            sim_threshold: cfg.simulation.threshold,
            sim_immediate_setback: cfg.simulation.immediate_setback_threshold,
            sim_max_advantage: cfg.simulation.max_advantage,
            sim_max_ceiling: cfg.simulation.max_ceiling,
            sim_setback_vl_threshold: cfg.simulation.setback_violation_threshold,
            advantage_gained: 0.0,
            ground_spoof: CheckState::new(
                CheckMeta {
                    name: "GroundSpoof",
                    config_name: "GroundSpoof",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.groundspoof.fake",
                    description: "Claimed to be on ground when predicted otherwise",
                    default_decay: 0.01,
                    default_setback_vl: 10.0,
                    experimental: false,
                },
                -1,
            ),
            phase: CheckState::new(
                CheckMeta {
                    name: "Phase",
                    config_name: "Phase",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.prediction.phase",
                    description: "Moved into a solid block during movement prediction",
                    default_decay: 0.005,
                    default_setback_vl: 1.0,
                    experimental: false,
                },
                -1,
            ),
            phase_old_bb: Aabb::from_pos_size(0.0, 0.0, 0.0, 0.6, 1.8),
            no_fall: CheckState::new(
                CheckMeta {
                    name: "NoFall",
                    config_name: "NoFall",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.groundspoof.no_fall",
                    description: "Sent an on-ground packet while not colliding with the ground",
                    default_decay: 0.05,
                    default_setback_vl: 10.0,
                    experimental: false,
                },
                -1,
            ),
            flip_player_ground_status: false,
            no_slow: CheckState::new(
                CheckMeta {
                    name: "NoSlow",
                    config_name: "NoSlow",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.movement.noslow",
                    description: "Was not slowed while using an item",
                    default_decay: 0.05,
                    default_setback_vl: 5.0,
                    experimental: false,
                },
                -1,
            ),
            no_slow_threshold: cfg.no_slow.threshold,
            no_slow_best_offset: 1.0,
            no_slow_flagged_last_tick: false,
            flight_a: CheckState::new(
                CheckMeta {
                    name: "FlightA",
                    config_name: "FlightA",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.flight.flight_a",
                    description: "Sent flying packet without fly permission",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: false,
                },
                -1,
            ),
            debug_console: false,
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, punishments: &PunishmentManager) {
        self.simulation.reload(cfg, punishments);
        self.sim_decay_multiplier = cfg.simulation.setback_decay_multiplier;
        self.sim_threshold = cfg.simulation.threshold;
        self.sim_immediate_setback = cfg.simulation.immediate_setback_threshold;
        self.sim_max_advantage = cfg.simulation.max_advantage;
        self.sim_max_ceiling = cfg.simulation.max_ceiling;
        self.sim_setback_vl_threshold = cfg.simulation.setback_violation_threshold;
        self.ground_spoof.reload(cfg, punishments);
        self.phase.reload(cfg, punishments);
        self.phase.setback_vl = cfg.phase.setback_vl;
        self.phase.decay = cfg.phase.decay;
        self.no_fall.reload(cfg, punishments);
        self.no_slow.reload(cfg, punishments);
        self.no_slow_threshold = cfg.no_slow.threshold;
        self.no_slow.setback_vl = cfg.no_slow.setback_vl;
        self.no_slow.decay = cfg.no_slow.decay;
        self.flight_a.reload(cfg, punishments);
    }

    #[must_use]
    pub fn format_offset(offset: f64) -> String {
        if offset < 0.001 {
            format!("{offset:.4E}").replace("E-0", "E-")
        } else {
            format!("{offset:.6}").replace("0.", ".")
        }
    }

    /// `OffsetHandler.onPredictionComplete` with clean-tick reward decay and high-ping lenience.
    #[allow(clippy::too_many_arguments)]
    pub fn on_offset(
        &mut self,
        complete: &mut PredictionComplete,
        ps: &mut PhysicsState,
        smoothed_ping_ms: i64,
        high_ping_threshold_ms: i64,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
        global_no_setback: bool,
    ) -> bool {
        if !complete.checked {
            return false;
        }
        let mut need_setback = false;
        let offset = complete.offset;
        let ping_extra = if smoothed_ping_ms > high_ping_threshold_ms {
            ((smoothed_ping_ms - high_ping_threshold_ms) as f64 * 0.000_04).min(0.015)
        } else {
            0.0
        };
        let eff_threshold = self.sim_threshold + ping_extra;
        let eff_immediate = self.sim_immediate_setback + ping_extra * 2.0;

        if offset >= eff_threshold || offset >= eff_immediate {
            self.advantage_gained += offset;
            let minimized = offset.min(1.0);
            ps.uncertainty.last_horizontal_offset = minimized;
            ps.uncertainty.last_vertical_offset = minimized;
            let flag_id = (SIM_FLAG_COUNTER.load(Ordering::Relaxed) & 255) + 1;
            let verbose = format!("{} /gl {flag_id}", Self::format_offset(offset));
            if self.simulation.flag(flags, verbose, disable_grim, exp_enabled, false, global_no_setback) {
                SIM_FLAG_COUNTER.fetch_add(1, Ordering::Relaxed);
                complete.identifier = flag_id;
                if (self.advantage_gained >= self.sim_max_advantage || offset >= eff_immediate)
                    && !global_no_setback
                    && !self.simulation.no_setback_perm
                    && self.simulation.setback_vl < f64::MAX
                    && self.simulation.violations >= self.sim_setback_vl_threshold
                {
                    need_setback = true;
                }
            }
            self.advantage_gained = self.advantage_gained.min(self.sim_max_ceiling);
        } else {
            self.advantage_gained *= self.sim_decay_multiplier;
            self.simulation.reward();
        }
        // Verbatim GrimAC behavior: clears offset lenience at end of same call.
        ps.uncertainty.last_horizontal_offset = 0.0;
        ps.uncertainty.last_vertical_offset = 0.0;
        need_setback
    }

    /// `GroundSpoof.onPredictionComplete`.
    #[allow(clippy::too_many_arguments)]
    pub fn on_ground_spoof(
        &mut self,
        complete: &PredictionComplete,
        ps: &PhysicsState,
        is_spectator: bool,
        in_vehicle: bool,
        self_dead: bool,
        block_offsets: bool,
        last_was_teleport: bool,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
        global_no_setback: bool,
        global_no_modify: bool,
    ) {
        if is_spectator
            || ps.exempt_on_ground(in_vehicle, self_dead)
            || !complete.checked
            || block_offsets
            || last_was_teleport
        {
            return;
        }
        let claimed = ps.client_claims_last_on_ground;
        if claimed != ps.on_ground {
            if self.ground_spoof.flag(
                flags,
                format!("claimed {claimed}"),
                disable_grim,
                exp_enabled,
                true,
                global_no_setback,
            ) && self.ground_spoof.should_modify_packets(disable_grim, global_no_modify)
            {
                self.flip_player_ground_status = true;
            }
        } else {
            self.ground_spoof.reward();
        }
    }

    /// `Phase.onPredictionComplete`.
    #[allow(clippy::too_many_arguments)]
    pub fn on_phase(
        &mut self,
        complete: &PredictionComplete,
        ps: &PhysicsState,
        world: &CompensatedWorld,
        block_offsets: bool,
        in_vehicle: bool,
        wearing_leather_boots: bool,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
        global_no_setback: bool,
    ) {
        if !block_offsets && !complete.data.is_teleport && complete.checked {
            let new_bb = ps.bounding_box;
            let mut boxes = Vec::new();
            let _ = Collisions::get_collision_boxes_versioned(
                world,
                new_bb,
                ps.last_x,
                ps.last_y,
                ps.last_z,
                ps.is_sneaking,
                wearing_leather_boots,
                ps.fall_distance,
                in_vehicle,
                client_version,
                false,
                &mut boxes,
            );
            for b in boxes {
                if new_bb.is_intersected(b) && !self.phase_old_bb.is_intersected(b) {
                    let _ = self.phase.flag(flags, "", disable_grim, exp_enabled, true, global_no_setback);
                    return; // Note: intentionally does not update phase_old_bb on flag.
                }
            }
        }
        self.phase_old_bb = ps.bounding_box;
        self.phase.reward();
    }

    /// `NoFall` check on non-position flying packets.
    #[allow(clippy::too_many_arguments)]
    pub fn on_no_fall_packet(
        &mut self,
        on_ground_claimed: bool,
        has_pos_changed: bool,
        block_offsets: bool,
        inside_unloaded: bool,
        ps: &PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        in_vehicle: bool,
        wearing_leather_boots: bool,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
        global_no_setback: bool,
        global_no_modify: bool,
    ) -> Option<bool> {
        let mut rewrite_ground = None;
        if on_ground_claimed && !has_pos_changed && !in_vehicle && !inside_unloaded && !block_offsets {
            let scale = entities.self_entity.attributes.scale.get() as f32;
            let feet_bb = Aabb::from_pos_size(ps.x, ps.y, ps.z, 0.6 * scale, 0.001)
                .expand_uniform(ps.movement_threshold());
            let mut boxes = Vec::new();
            let _ = Collisions::get_collision_boxes_versioned(
                world,
                feet_bb,
                ps.last_x,
                ps.last_y,
                ps.last_z,
                ps.is_sneaking,
                wearing_leather_boots,
                ps.fall_distance,
                in_vehicle,
                client_version,
                false,
                &mut boxes,
            );
            let hard_area = feet_bb.expand_uniform(4.0);
            let near_hard_entity = entities.entity_map.values().any(|e| {
                matches!(e.kind, EntityKind::Boat | EntityKind::Shulker | EntityKind::HappyGhast)
                    && e.possible_collision_boxes().is_collided(hard_area)
            });
            let near = boxes.iter().any(|b| feet_bb.collides_vertically(*b))
                || world.is_near_hard_entity_blocks(hard_area)
                || near_hard_entity;
            if !near {
                let _ = self.no_fall.flag(flags, "", disable_grim, exp_enabled, true, global_no_setback);
                if self.no_fall.should_modify_packets(disable_grim, global_no_modify)
                    && self.no_fall.should_setback(global_no_setback)
                {
                    rewrite_ground = Some(false);
                }
            } else {
                self.no_fall.reward();
            }
        }
        if self.flip_player_ground_status {
            self.flip_player_ground_status = false;
            rewrite_ground = Some(!on_ground_claimed);
        }
        rewrite_ground
    }

    /// `NoSlow.onPredictionComplete`.
    pub fn on_no_slow(
        &mut self,
        complete: &PredictionComplete,
        is_slowed_by_using_item: bool,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
        global_no_setback: bool,
    ) {
        if !complete.checked {
            return;
        }
        if is_slowed_by_using_item {
            if self.no_slow_best_offset > self.no_slow_threshold {
                if self.no_slow_flagged_last_tick {
                    let _ = self.no_slow.flag(
                        flags,
                        format!("o: {:.5}", self.no_slow_best_offset),
                        disable_grim,
                        exp_enabled,
                        true,
                        global_no_setback,
                    );
                }
                self.no_slow_flagged_last_tick = true;
            } else {
                self.no_slow.reward();
                self.no_slow_flagged_last_tick = false;
            }
        } else {
            self.no_slow_flagged_last_tick = false;
        }
        self.no_slow_best_offset = 1.0;
    }

    pub fn on_no_slow_analysis(&mut self, offset: f64) {
        self.no_slow_best_offset = self.no_slow_best_offset.min(offset);
    }
}
