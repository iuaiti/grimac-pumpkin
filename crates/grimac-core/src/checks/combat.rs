//! All 8 combat checks: `Reach`, `Hitboxes`, `FastStab`, `InvalidInteractCursor`,
//! `InvalidInteractTarget`, `MultiInteractCursor`, `MultiInteractTarget`, `SelfInteract`.

use std::collections::HashMap;

use pumpkin_util::version::JavaMinecraftVersion;

use crate::config::GrimConfig;
use crate::entities::{CompensatedEntities, EntityKind};
use crate::math::{Aabb, Ray, ReachUtils, TrigHandler, Vec3d};
use crate::punishment::PunishmentManager;

use super::{CheckMeta, CheckState, FlagEvent};

#[derive(Debug, Clone)]
pub struct InteractionData {
    pub player_pos: Vec3d,
    pub has_attack_range: bool,
    pub item_max_reach: f64,
    pub item_hitbox_margin: f64,
    pub attack_range_movement: Option<Vec3d>,
    pub give_movement_threshold: bool,
}

#[derive(Debug)]
pub struct CombatChecks {
    pub reach: CheckState,
    pub reach_threshold: f64,
    pub block_impossible_hits: bool,
    pub attack_queue: HashMap<i32, InteractionData>,
    pub cancel_buffer: f64,

    pub hitboxes: CheckState,
    pub fast_stab: CheckState,
    pub invalid_interact_cursor: CheckState,
    pub invalid_interact_target: CheckState,
    pub multi_interact_cursor: CheckState,
    pub last_interact_cursor: Option<Vec3d>,
    pub multi_interact_target: CheckState,
    pub last_interact_entity: i32,
    pub last_interact_sneaking: bool,
    pub has_interacted_this_tick: bool,
    pub self_interact: CheckState,
}

impl CombatChecks {
    #[must_use]
    pub fn new(cfg: &GrimConfig) -> Self {
        Self {
            reach: CheckState::new(
                CheckMeta {
                    name: "Reach",
                    config_name: "Reach",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.combat.reach",
                    description: "Attacked an entity from too far away",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: false,
                },
                -1,
            ),
            reach_threshold: cfg.reach.threshold,
            block_impossible_hits: cfg.reach.block_impossible_hits,
            attack_queue: HashMap::new(),
            cancel_buffer: 0.0,
            hitboxes: CheckState::new(
                CheckMeta {
                    name: "Hitboxes",
                    config_name: "Hitboxes",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.combat.hitboxes",
                    description: "Tried to hit an entity outside its valid hitbox",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: false,
                },
                -1,
            ),
            fast_stab: CheckState::new(
                CheckMeta {
                    name: "FastStab",
                    config_name: "FastStab",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.combat.stab_before_charged",
                    description: "Stabbed before the weapon was charged",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: true,
                },
                -1,
            ),
            invalid_interact_cursor: CheckState::new(
                CheckMeta {
                    name: "InvalidInteractCursor",
                    config_name: "InvalidInteractCursor",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.badpackets.invalid_interact_vector",
                    description: "Sent an entity interaction vector outside the target player's hitbox",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: false,
                },
                -1,
            ),
            invalid_interact_target: CheckState::new(
                CheckMeta {
                    name: "InvalidInteractTarget",
                    config_name: "InvalidInteractTarget",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.badpackets.invalid_entity_target",
                    description: "Interacted with non-existent entity",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: true,
                },
                -1,
            ),
            multi_interact_cursor: CheckState::new(
                CheckMeta {
                    name: "MultiInteractCursor",
                    config_name: "MultiInteractCursor",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.multiinteract.interact_at_position_changed",
                    description: "Sent multiple entity interaction packets with different hit positions in one tick",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: true,
                },
                -1,
            ),
            last_interact_cursor: None,
            multi_interact_target: CheckState::new(
                CheckMeta {
                    name: "MultiInteractTarget",
                    config_name: "MultiInteractTarget",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.multiinteract.multiple_targets",
                    description: "Interacted with multiple entities in the same tick",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: true,
                },
                -1,
            ),
            last_interact_entity: 0,
            last_interact_sneaking: false,
            has_interacted_this_tick: false,
            self_interact: CheckState::new(
                CheckMeta {
                    name: "SelfInteract",
                    config_name: "SelfInteract",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.badpackets.self_hit",
                    description: "Interacted with self",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: false,
                },
                -1,
            ),
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, punishments: &PunishmentManager) {
        self.reach.reload(cfg, punishments);
        self.reach_threshold = cfg.reach.threshold;
        self.block_impossible_hits = cfg.reach.block_impossible_hits;
        self.hitboxes.reload(cfg, punishments);
        self.fast_stab.reload(cfg, punishments);
        self.invalid_interact_cursor.reload(cfg, punishments);
        self.invalid_interact_target.reload(cfg, punishments);
        self.multi_interact_cursor.reload(cfg, punishments);
        self.multi_interact_target.reload(cfg, punishments);
        self.self_interact.reload(cfg, punishments);
    }

    pub fn on_tick_reset(&mut self) {
        self.last_interact_cursor = None;
        self.has_interacted_this_tick = false;
    }

    /// `SelfInteract`, `InvalidInteractTarget`, `MultiInteractTarget`, `MultiInteractCursor`, `InvalidInteractCursor`.
    #[allow(clippy::too_many_arguments)]
    pub fn on_entity_interact(
        &mut self,
        entity_id: i32,
        target_cursor: Option<Vec3d>,
        sneaking: Option<bool>,
        self_id: i32,
        camera_is_self: bool,
        client_version: JavaMinecraftVersion,
        entities: &CompensatedEntities,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
        global_no_modify: bool,
    ) -> bool {
        let mut cancel = false;

        if camera_is_self
            && entity_id == self_id
            && self.self_interact.flag(flags, "", disable_grim, exp_enabled, false, true)
            && self.self_interact.should_modify_packets(disable_grim, global_no_modify)
        {
            cancel = true;
        }

        if !entities.entity_map.contains_key(&entity_id)
            && !entities.server_positions.contains_key(&entity_id)
            && self.invalid_interact_target.flag(flags, format!("entityId={entity_id}"), disable_grim, exp_enabled, false, true)
            && self.invalid_interact_target.should_modify_packets(disable_grim, global_no_modify)
        {
            cancel = true;
        }

        let eff_sneak = sneaking.unwrap_or(self.last_interact_sneaking);
        if self.has_interacted_this_tick
            && (entity_id != self.last_interact_entity || eff_sneak != self.last_interact_sneaking)
            && self.multi_interact_target.flag(
                flags,
                format!("lastEntity={}, entity={entity_id}", self.last_interact_entity),
                disable_grim,
                exp_enabled,
                false,
                true,
            )
            && self.multi_interact_target.should_modify_packets(disable_grim, global_no_modify)
        {
            cancel = true;
        }
        self.last_interact_entity = entity_id;
        self.last_interact_sneaking = eff_sneak;
        self.has_interacted_this_tick = true;

        if let Some(pos) = target_cursor {
            if let Some(last) = self.last_interact_cursor
                && last != pos
                && self.multi_interact_cursor.flag(
                    flags,
                    format!("pos={:.2},{:.2},{:.2}", pos.x, pos.y, pos.z),
                    disable_grim,
                    exp_enabled,
                    false,
                    true,
                )
                && self.multi_interact_cursor.should_modify_packets(disable_grim, global_no_modify)
            {
                cancel = true;
            }
            self.last_interact_cursor = Some(pos);

            if client_version >= JavaMinecraftVersion::V_1_8 {
                if !pos.is_finite() {
                    let _ = self.invalid_interact_cursor.flag(flags, "non-finite", disable_grim, exp_enabled, false, true);
                } else if let Some(ent) = entities.get_entity(entity_id)
                    && ent.kind == EntityKind::Player
                {
                    let expansion = if client_version < JavaMinecraftVersion::V_1_9 {
                        f64::from(0.1_f32)
                    } else {
                        0.0
                    };
                    let scale = ent.attributes.scale.get() as f32 as f64;
                    let ok = pos.y > (-0.0001 - expansion) * scale
                        && pos.y < (1.8001 + expansion) * scale
                        && pos.x.abs() < (0.3001 + expansion) * scale
                        && pos.z.abs() < (0.3001 + expansion) * scale;
                    if !ok {
                        let _ = self.invalid_interact_cursor.flag(
                            flags,
                            format!("{:.5}/{:.5}/{:.5}", pos.x, pos.y, pos.z),
                            disable_grim,
                            exp_enabled,
                            false,
                            true,
                        );
                    }
                }
            }
        }
        cancel
    }

    /// Queue attack or entity interact for angle/interpolation reach verification (`Reach.onInteract`).
    #[allow(clippy::too_many_arguments)]
    pub fn queue_attack(
        &mut self,
        entity_id: i32,
        player_pos: Vec3d,
        eye_heights: &[f64],
        attack_range: Option<(i32, i32)>,
        is_creative_or_spec: bool,
        in_vehicle: bool,
        client_version: JavaMinecraftVersion,
        movement_threshold: f64,
        give_movement_threshold_now: bool,
        give_movement_threshold_tick: bool,
        entities: &CompensatedEntities,
        disable_grim: bool,
        global_no_modify: bool,
        should_block_movement: bool,
        high_ping_extra_margin: f64,
    ) -> bool {
        if should_block_movement {
            return true;
        }
        let Some(ent) = entities.entity_map.get(&entity_id) else {
            return false;
        };
        if ent.is_dead || is_creative_or_spec || in_vehicle || ent.riding.is_some() {
            return false;
        }
        let too_many = self.attack_queue.len() > 10;
        let held = &entities.self_entity;
        let mut has_range = false;
        let mut max_reach = held.attributes.entity_interaction_range.get();
        let mut margin = self.reach_threshold + high_ping_extra_margin;
        if let Some((mr, hm)) = attack_range {
            has_range = true;
            max_reach = f64::from(mr) / 1000.0;
            margin += f64::from(hm) / 1000.0;
        } else if client_version < JavaMinecraftVersion::V_1_9 {
            margin += f64::from(0.1_f32);
        }
        if !too_many {
            self.attack_queue.insert(
                entity_id,
                InteractionData {
                    player_pos,
                    has_attack_range: has_range,
                    item_max_reach: max_reach,
                    item_hitbox_margin: margin,
                    attack_range_movement: None,
                    give_movement_threshold: give_movement_threshold_tick,
                },
            );
        }
        // Verbatim `Reach.isKnownInvalid` (`Reach.java:186-214`): exempt Boat/Shulker, cancel immediately
        // when impossible reach (NOT gated on `cancel_buffer >= 1.0`).
        let known_invalid = if matches!(ent.kind, EntityKind::Boat | EntityKind::Shulker)
            || (!ent.is_living && ent.kind != EntityKind::EndCrystal)
        {
            false
        } else {
            let expand = margin + if give_movement_threshold_now { movement_threshold } else { 0.0 };
            let target = if ent.kind == EntityKind::EndCrystal {
                let p = ent.possible_location_boxes().center();
                Aabb::new(p.x - 1.0, p.y, p.z - 1.0, p.x + 1.0, p.y + 2.0, p.z + 1.0)
                    .expand_uniform(expand)
            } else {
                ent.possible_collision_boxes().expand_uniform(expand)
            };
            ReachUtils::min_reach_to_box(player_pos.x, player_pos.y, player_pos.z, eye_heights, target) > max_reach
        };
        (self.reach.should_modify_packets(disable_grim, global_no_modify)
            && self.block_impossible_hits
            && known_invalid)
            || too_many
    }

    /// `Reach.tickBetterReachCheckWithAngle` (called on update packets).
    #[allow(clippy::too_many_arguments)]
    pub fn tick_reach(
        &mut self,
        yaw: f32,
        pitch: f32,
        last_yaw: f32,
        last_pitch: f32,
        eye_heights: &[f64],
        client_version: JavaMinecraftVersion,
        movement_threshold: f64,
        entities: &CompensatedEntities,
        trig: &TrigHandler,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
    ) {
        let queue: Vec<(i32, InteractionData)> = self.attack_queue.drain().collect();
        // Verbatim `Reach.java:272-286`: NEVER include `(yaw, last_pitch)`!
        let mut look_dirs = Vec::with_capacity(3);
        look_dirs.push((yaw, pitch));
        if client_version >= JavaMinecraftVersion::V_1_8 {
            look_dirs.push((last_yaw, pitch));
            if client_version >= JavaMinecraftVersion::V_1_9 {
                look_dirs.push((last_yaw, last_pitch));
            }
        }
        for (eid, data) in queue {
            let Some(ent) = entities.entity_map.get(&eid) else {
                continue;
            };
            if ent.is_dead
                || matches!(ent.kind, EntityKind::Boat | EntityKind::Shulker)
                || (!ent.is_living && ent.kind != EntityKind::EndCrystal)
            {
                continue;
            }
            let mut target_box = if ent.kind == EntityKind::EndCrystal {
                let p = ent.possible_location_boxes().center();
                Aabb::new(p.x - 1.0, p.y, p.z - 1.0, p.x + 1.0, p.y + 2.0, p.z + 1.0)
            } else {
                ent.possible_collision_boxes()
            };
            let max_reach = data.item_max_reach
                + data
                    .attack_range_movement
                    .map_or(0.0, |m| m.dot(ReachUtils::get_look(yaw, pitch, trig)).max(0.0));
            let expand = data.item_hitbox_margin
                + if data.give_movement_threshold {
                    movement_threshold
                } else {
                    0.0
                };
            target_box = target_box.expand_uniform(expand);
            let ray_len = max_reach + 3.0;
            let mut min_dist = f64::MAX;
            'outer: for &(ly, lp) in &look_dirs {
                for &eye in eye_heights {
                    let origin = Vec3d::new(data.player_pos.x, data.player_pos.y + eye, data.player_pos.z);
                    if ReachUtils::is_vec_inside(target_box, origin) {
                        min_dist = 0.0;
                        break 'outer;
                    }
                    let ray = Ray::from_look(origin, ly, lp, trig);
                    if let Some((hit, _)) = ReachUtils::calculate_intercept(target_box, origin, ray.point_at(ray_len)) {
                        min_dist = min_dist.min(origin.distance(hit));
                    }
                }
            }
            if min_dist == f64::MAX {
                self.cancel_buffer = 1.0;
                let _ = self.hitboxes.flag(flags, format!("type={:?}", ent.kind), disable_grim, exp_enabled, false, true);
            } else if min_dist > max_reach {
                self.cancel_buffer = 1.0;
                let _ = self.reach.flag(flags, format!("{min_dist:.5} blocks, type={:?}", ent.kind), disable_grim, exp_enabled, false, true);
            } else {
                self.cancel_buffer = (self.cancel_buffer - 0.25).max(0.0);
            }
        }
    }

    /// `FastStab` check on `SPlayerAction::SpearJab`.
    pub fn on_fast_stab(
        &mut self,
        charge: f32,
        min_charge: f32,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
        global_no_modify: bool,
    ) -> bool {
        if charge < min_charge
            && self.fast_stab.flag(
                flags,
                format!("charge={charge:.3}, minimum={min_charge:.2}"),
                disable_grim,
                exp_enabled,
                false,
                true,
            )
            && self.fast_stab.should_modify_packets(disable_grim, global_no_modify)
        {
            return true;
        }
        false
    }
}
