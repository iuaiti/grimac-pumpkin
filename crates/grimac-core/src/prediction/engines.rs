//! Full `PredictionEngine` base + all subclasses (`Normal`, `Water`, `Lava`, `Elytra`,
//! `Boat`, `HappyGhast`, `NautilusWater`, `Rideable*`) ported 1:1 from GrimAC.

use pumpkin_util::version::JavaMinecraftVersion;

use crate::collisions::{
    BlockProperties, Collisions, effect_ids, jump_from_ground,
    riptide_velocity,
};
use crate::config::GrimConfig;
use crate::data::{
    Hand, PacketStateData, StuckSpeed, VectorData, VectorType, VehicleData, VelocityData,
};
use crate::entities::{CompensatedEntities, CompensatedFireworks, CompensatedInventory, EntityKind};
use crate::math::{Aabb, COLLISION_EPSILON, GrimMath, ReachUtils, TrigHandler, Vec3d};
use crate::world::CompensatedWorld;

use super::{ModernInputTransformer, PhysicsState};

/// Engine specialization selector replacing Java subclass hierarchy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EngineKind {
    Normal,
    Water { swim_friction: f32 },
    Lava,
    Elytra,
    Boat,
    HappyGhast { input: Vec3d, drag: f32 },
    NautilusWater { input: Vec3d, drag: f64 },
    RideableNormal { input: Vec3d },
    RideableWater { input: Vec3d, swim_friction: f32 },
    RideableLava { input: Vec3d },
}

pub struct PredictionEngine;

impl PredictionEngine {
    /// Full `guessBestMovement(speed, player)`.
    #[allow(clippy::too_many_arguments)]
    pub fn guess_best_movement(
        kind: EngineKind,
        speed: f32,
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        packet_state: &mut PacketStateData,
        vehicle_data: &mut VehicleData,
        fireworks: &CompensatedFireworks,
        inv: &CompensatedInventory,
        config: &GrimConfig,
        likely_kb: Option<&VelocityData>,
        first_bread_kb: Option<&VelocityData>,
        likely_exp: Option<&VelocityData>,
        first_bread_exp: Option<&VelocityData>,
        kb_offset_to_flag: f64,
        exp_offset_to_flag: f64,
        disallow_stepping: bool,
        on_kb_analysis: &mut impl FnMut(f64, bool),
        on_exp_analysis: &mut impl FnMut(f64, bool),
        on_noslow_analysis: &mut impl FnMut(f64),
    ) -> (Vec3d, bool) {
        let in_vehicle = entities.self_entity.riding.is_some();
        let wearing_boots = ps.wearing_leather_boots(inv, in_vehicle);

        let mut init = Self::fetch_possible_start_tick_vectors(
            kind,
            ps,
            world,
            entities,
            packet_state,
            vehicle_data,
            fireworks,
            inv,
            likely_kb,
            first_bread_kb,
            likely_exp,
            first_bread_exp,
        );

        if ps.uncertainty.influenced_by_bouncy_block() {
            let mut max_bounce = ps.uncertainty.next_tick_slime_block_uncertainty;
            for v in &init {
                let resolved = Self::handle_starting_velocity_uncertainty(
                    ps,
                    v,
                    Vec3d::new(0.0, -1.0E9, 0.0),
                    world,
                    entities,
                    wearing_boots,
                );
                max_bounce = max_bounce.max(resolved.y.abs());
            }
            ps.uncertainty.next_tick_slime_block_uncertainty = max_bounce;
        }

        if !matches!(kind, EngineKind::Boat) && !ps.could_skip_tick {
            let pt3 = ps.point_three.clone();
            if pt3.determine_can_skip_tick(
                ps,
                speed,
                &init,
                world,
                entities,
                inv,
                packet_state.did_last_movement_include_position,
                config,
            ) {
                ps.could_skip_tick = true;
            }
        }

        let mut candidates = Self::apply_inputs(
            kind,
            &init,
            speed,
            ps,
            world,
            entities,
            inv,
            packet_state,
            vehicle_data,
            config,
        );

        if ps.could_skip_tick && !matches!(kind, EngineKind::Boat) {
            Self::add_zero_point_three_possibilities(
                kind,
                speed,
                &mut candidates,
                ps,
                world,
                entities,
                packet_state,
                vehicle_data,
                fireworks,
                inv,
                config,
                likely_exp,
                first_bread_exp,
            );
        }

        let (before_coll, stepped) = Self::do_predictions(
            &mut candidates,
            speed,
            ps,
            world,
            entities,
            inv,
            packet_state,
            config,
            likely_kb.is_some(),
            likely_exp.is_some(),
            kb_offset_to_flag,
            exp_offset_to_flag,
            disallow_stepping,
            on_kb_analysis,
            on_exp_analysis,
            on_noslow_analysis,
        );
        init.clear();
        (before_coll, stepped)
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_possible_start_tick_vectors(
        kind: EngineKind,
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        packet_state: &PacketStateData,
        vehicle_data: &mut VehicleData,
        fireworks: &CompensatedFireworks,
        inv: &CompensatedInventory,
        likely_kb: Option<&VelocityData>,
        first_bread_kb: Option<&VelocityData>,
        likely_exp: Option<&VelocityData>,
        first_bread_exp: Option<&VelocityData>,
    ) -> Vec<VectorData> {
        let mut velocities = Vec::new();
        if let Some(fb) = first_bread_kb {
            velocities.push(VectorData::new(fb.vector, VectorType::FirstBreadKnockback));
        }
        if let Some(kb) = likely_kb {
            velocities.push(VectorData::new(kb.vector, VectorType::Knockback));
        }
        velocities.push(VectorData::new(ps.client_velocity, VectorType::Normal));
        for fw in &fireworks.possible_velocities {
            velocities.push(VectorData::new(*fw, VectorType::Firework));
        }

        // Helper: replay post-move velocity-only block effects onto Swimhop/Climbable candidates
        // matching `GrimPlayer.java:381-415` (honey slide / bubble columns).
        let replay_velocity_effects = |v: &mut Vec3d, ps: &PhysicsState| {
            if ps.final_movements_this_tick.is_empty() {
                return;
            }
            let is_boat = entities.riding_entity().is_some_and(|r| r.kind == EntityKind::Boat);
            let is_living = entities.riding_entity().is_none_or(|r| r.is_living);
            let has_weaving = entities.self_entity.has_potion(effect_ids::WEAVING);
            let scale = entities.self_entity.attributes.scale.get() as f32;
            let mut dummy_fall = ps.fall_distance;
            let mut dummy_stuck = ps.stuck_speed_multiplier;
            let mut dummy_portal = false;
            let mut dummy_water = false;
            Collisions::apply_block_effects_v1_21_10_ex(
                world,
                &ps.final_movements_this_tick,
                ps.pose.width() * scale,
                ps.pose.height() * scale,
                is_living,
                has_weaving,
                is_boat,
                true,
                ps.on_ground,
                Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                ps.client_version,
                v,
                &mut dummy_fall,
                &mut dummy_stuck,
                &mut dummy_portal,
                &mut dummy_water,
            );
        };

        // Swimhop candidate
        if ps.can_swim_hop && !ps.on_ground && !matches!(kind, EngineKind::Boat) {
            let mut v = ps.client_velocity.with_y(
                0.300_000_011_920_928_96
                    + if ps.can_float_while_ridden {
                        0.039_999_999_105_930_33
                    } else {
                        0.0
                    },
            );
            replay_velocity_effects(&mut v, ps);
            v += ps.base_tick_applied;
            velocities.push(VectorData::new(v, VectorType::Swimhop));
        }

        // Riptide collision bounce
        if ps.riptide_spin_attack_ticks >= 0 && ps.uncertainty.max_riptide() > 0 {
            velocities.push(VectorData::new(ps.client_velocity * -0.2, VectorType::Trident));
        }

        // Water "hacky" climbing when entering a ladder within 0.03 movement (`PredictionEngineWater.java:105`)
        if matches!(kind, EngineKind::Water { .. })
            && ps.last_was_climbing == 0.0
            && ps.point_three.is_near_climbable
        {
            let is_falling = ps.actual_movement.y <= 0.0;
            ps.last_was_climbing = crate::collisions::fluid_falling_adjusted_movement(
                ps.gravity,
                is_falling,
                ps.client_velocity.with_y(0.2 * (0.8_f32 as f64)),
                ps.has_gravity,
                ps.is_sprinting,
            )
            .y;
        }

        // Climbing candidate
        if ps.last_was_climbing != 0.0 {
            let mut v = ps.client_velocity.with_y(ps.last_was_climbing);
            replay_velocity_effects(&mut v, ps);
            v += ps.base_tick_applied;
            velocities.push(VectorData::new(v, VectorType::Climbable));
        }

        // Slime piston bounces
        if !ps.uncertainty.slime_piston_bounces.is_empty() {
            let base = velocities.clone();
            for item in base {
                for &dir in &ps.uncertainty.slime_piston_bounces {
                    let off = dir.to_offset();
                    let mut nv = item.vector;
                    if off.x != 0 {
                        nv.x = f64::from(off.x);
                    }
                    if off.y != 0 {
                        nv.y = f64::from(off.y);
                    }
                    if off.z != 0 {
                        nv.z = f64::from(off.z);
                    }
                    velocities.push(item.return_new_modified(nv, VectorType::SlimePistonBounce));
                }
            }
        }

        // Hidden stuck reset lenience
        if ps.could_have_hidden_stuck_reset {
            let mut sim = Vec3d::ZERO;
            let air_mod = entities.self_entity.attributes.air_drag_modifier.get() as f32;
            let base_g = entities.entity_in_control().attributes.gravity.get();
            let has_slow_falling = entities.entity_in_control().has_potion(effect_ids::SLOW_FALLING);
            for _ in 0..2 {
                let sy = sim.y;
                Self::static_normal_end_of_tick(ps, &mut sim, sy, base_g, None, has_slow_falling, air_mod);
                velocities.push(VectorData::new(sim, VectorType::Lenience));
            }
        }

        // Explosions
        Self::add_explosions(&mut velocities, likely_exp, first_bread_exp);

        // Active riptide launch
        if packet_state.trying_to_riptide {
            let lvl = inv.held_item().riptide_level.max(inv.off_hand().riptide_level);
            let rip = riptide_velocity(lvl, ps.yaw, ps.pitch, ps.vertical_collision, &ps.trig);
            velocities.push(VectorData::new(ps.client_velocity + rip, VectorType::Trident));
        }

        // Fluid pushing onto KB vectors
        for v in &mut velocities {
            if v.is_knockback {
                if !ps.base_tick_addition.is_zero() {
                    v.vector += ps.base_tick_addition;
                }
                if !ps.base_tick_water_pushing.is_zero() {
                    let wp = ps.base_tick_water_pushing;
                    if v.vector.x.abs() < 0.003
                        && v.vector.z.abs() < 0.003
                        && wp.length() < 0.004_500_000_000_000_000_5
                    {
                        v.vector += wp.normalize_vanilla_versioned(ps.client_version) * 0.004_500_000_000_000_000_5;
                    } else {
                        v.vector += wp;
                    }
                }
            }
        }

        // Attack slow (up to 5 hits per tick, *0.6 XZ)
        let mut min_slow = ps.min_attack_slow;
        for _ in 0..ps.max_attack_slow.min(5) {
            let snap = velocities.clone();
            if min_slow > 0 {
                for v in &mut velocities {
                    v.vector.x *= 0.6;
                    v.vector.z *= 0.6;
                    v.add_vector_type(VectorType::AttackSlow);
                }
                min_slow -= 1;
            } else {
                for s in snap {
                    let mut nv = s.vector;
                    nv.x *= 0.6;
                    nv.z *= 0.6;
                    velocities.push(s.return_new_modified(nv, VectorType::AttackSlow));
                }
            }
        }

        // Non-effective AI for vehicles on `<= 1.21.4` (`PredictionEngine.java:398`)
        if entities.self_entity.riding.is_some()
            && ps.client_version <= JavaMinecraftVersion::V_1_21_4
            && !matches!(kind, EngineKind::Boat)
        {
            for v in &mut velocities {
                v.vector *= 0.98;
            }
        }

        // Apply movement threshold:
        // - `1.21.5+`: combined XZ norm^2 < 9e-6 (`!in_vehicle`)
        // - `<= 1.21.4` or `in_vehicle`: independent `abs(x) < 0.003` and `abs(z) < 0.003`
        let min_thr = 0.003_f64;
        let in_vehicle = entities.self_entity.riding.is_some();
        let combined_xz_threshold = !in_vehicle && ps.client_version >= JavaMinecraftVersion::V_1_21_5;
        let mut extra_edge = Vec::new();
        for v in &mut velocities {
            if combined_xz_threshold {
                if v.vector.x * v.vector.x + v.vector.z * v.vector.z < 9.0E-6 {
                    if ps.uncertainty.stuck_on_edge.has_occurred_since(2) {
                        let mut kept = v.clone();
                        if kept.vector.y.abs() < min_thr {
                            kept.vector.y = 0.0;
                        }
                        extra_edge.push(kept);
                    }
                    v.vector.x = 0.0;
                    v.vector.z = 0.0;
                }
            } else {
                if v.vector.x.abs() < min_thr {
                    v.vector.x = 0.0;
                }
                if v.vector.z.abs() < min_thr {
                    v.vector.z = 0.0;
                }
            }
            if v.vector.y.abs() < min_thr {
                v.vector.y = 0.0;
            }
        }
        velocities.extend(extra_edge);

        // Boat buoyancy
        if matches!(kind, EngineKind::Boat) {
            Self::float_boat(ps, world, entities, vehicle_data, &mut velocities);
        }

        // Jumps BEFORE `transform_swimming_vectors` verbatim from `PredictionEngineWater.java:103-112`!
        Self::add_jumps(kind, &mut velocities, ps, world, entities, packet_state);

        // Water swimming Y transform AFTER `add_jumps`!
        if matches!(kind, EngineKind::Water { .. }) {
            Self::transform_swimming_vectors(ps, entities, &mut velocities);
        }

        velocities
    }

    fn add_explosions(
        velocities: &mut Vec<VectorData>,
        likely_exp: Option<&VelocityData>,
        first_bread_exp: Option<&VelocityData>,
    ) {
        if likely_exp.is_none() && first_bread_exp.is_none() {
            return;
        }
        let snap = velocities.clone();
        for v in snap {
            if let Some(exp) = likely_exp {
                velocities.push(v.return_new_modified(v.vector + exp.vector, VectorType::Explosion));
            }
            if let Some(fb) = first_bread_exp {
                velocities.push(
                    v.return_new_modified(v.vector + fb.vector, VectorType::FirstBreadExplosion),
                );
            }
        }
    }

    fn add_jumps(
        kind: EngineKind,
        velocities: &mut Vec<VectorData>,
        ps: &PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        packet_state: &PacketStateData,
    ) {
        let could_jump = packet_state.known_input.jump
            || packet_state.had_jump_input
            || (ps.last_on_ground && !ps.on_ground && ps.actual_movement.y > 0.05);
        // Verbatim `PredictionEngineLava.java:14`: lava NEVER gates `+0.04f` on `known_input.jump`!
        if !could_jump && !matches!(kind, EngineKind::Boat | EngineKind::Lava) {
            return;
        }
        match kind {
            EngineKind::Normal | EngineKind::Elytra | EngineKind::HappyGhast { .. } => {
                if !ps.is_flying {
                    let jump_boost = entities.entity_in_control().potion_amplifier(effect_ids::JUMP_BOOST);
                    let left_ground_no_pos = ps.on_ground_uncertain && !ps.client_claims_last_on_ground;
                    if ((jump_boost.is_none_or(|a| a >= 0)) && ps.on_ground)
                        || (!ps.last_on_ground && !left_ground_no_pos)
                    {
                        return;
                    }
                    let on_honey = BlockProperties::on_honey_block(
                        Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                        ps.main_supporting_block,
                        world,
                    );
                    let jump_strength = entities.self_entity.attributes.jump_strength.get() as f32;
                    let snap = velocities.clone();
                    for v in snap {
                        let mut jv = v.vector;
                        jump_from_ground(&mut jv, jump_strength, on_honey, jump_boost, ps.is_sprinting, ps.yaw, &ps.trig);
                        velocities.push(v.return_new_modified(jv, VectorType::Jump));
                    }
                } else {
                    let snap = velocities.clone();
                    for v in snap {
                        let mut jv = v.vector;
                        jv.y += f64::from(ps.fly_speed * 3.0_f32);
                        velocities.push(v.return_new_modified(jv, VectorType::Jump));
                    }
                }
            }
            EngineKind::Water { .. } | EngineKind::Lava => {
                let is_water = matches!(kind, EngineKind::Water { .. });
                // Verbatim `GrimPlayer.getFluidJumpHeight` (`>= 26.4` uses max of all fluids).
                let fluid_h = if ps.client_version >= JavaMinecraftVersion::V_26_4 {
                    ps.fluid_height_water.max(ps.fluid_height_lava)
                } else if is_water {
                    ps.fluid_height_water
                } else {
                    ps.fluid_height_lava
                };
                let can_shallow_jump = fluid_h <= 0.4 && ps.last_on_ground && !ps.on_ground;
                let jump_boost = entities.entity_in_control().potion_amplifier(effect_ids::JUMP_BOOST);
                let on_honey = if can_shallow_jump {
                    BlockProperties::on_honey_block(
                        Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                        ps.main_supporting_block,
                        world,
                    )
                } else {
                    false
                };
                let jump_strength = entities.self_entity.attributes.jump_strength.get() as f32;
                let snap = velocities.clone();
                for v in snap {
                    let mut jv = v.vector;
                    if ps.could_skip_tick && v.is_zero_point_zero_three {
                        jv.y = ps.actual_movement.y.clamp(jv.y, jv.y + 0.05_f32 as f64);
                    } else {
                        jv.y += 0.04_f32 as f64;
                    }
                    velocities.push(v.return_new_modified(jv, VectorType::Jump));
                    // Shallow water/lava ground jump (`PredictionEngineWater.java:86-90`, `PredictionEngineLava.java:22-26`)
                    if can_shallow_jump {
                        let mut sjv = v.vector;
                        jump_from_ground(
                            &mut sjv,
                            jump_strength,
                            on_honey,
                            jump_boost,
                            ps.is_sprinting,
                            ps.yaw,
                            &ps.trig,
                        );
                        velocities.push(v.return_new_modified(sjv, VectorType::Jump));
                    }
                }
            }
            EngineKind::Boat => {}
            EngineKind::NautilusWater { .. }
            | EngineKind::RideableNormal { .. }
            | EngineKind::RideableWater { .. }
            | EngineKind::RideableLava { .. } => {
                // Rideable jump power is handled by `apply_pending_jumps` + horse/camel/nautilus impulse.
                if let Some(riding) = entities.riding_entity()
                    && riding.jump_power > 0.0
                    && !riding.is_jumping
                {
                    let snap = velocities.clone();
                    for v in snap {
                        let mut jv = v.vector;
                        let fwd = if ps.is_jumping { 1.0_f32 } else { 0.0_f32 };
                        let jp = riding.jump_power;
                        let js = riding.attributes.jump_strength.get() as f32;
                        match riding.kind {
                            EntityKind::Horse => {
                                if ps.last_on_ground {
                                    jv.y = f64::from(js * jp);
                                    if fwd > 0.0 {
                                        let rad = GrimMath::radians(ps.yaw);
                                        jv.x -= f64::from(ps.trig.sin(rad) * 0.4_f32 * jp);
                                        jv.z += f64::from(ps.trig.cos(rad) * 0.4_f32 * jp);
                                    }
                                    velocities.push(v.return_new_modified(jv, VectorType::Jump));
                                }
                            }
                            EntityKind::Camel => {
                                if ps.last_on_ground && riding.dash_cooldown <= 0 {
                                    let look = ReachUtils::get_look(ps.yaw, ps.pitch, &ps.trig).with_y(0.0).normalize_vanilla_versioned(ps.client_version);
                                    let spd = riding.attributes.movement_speed.get();
                                    jv += look * (f64::from(22.2222_f32 * jp) * spd);
                                    jv.y += f64::from(1.4285_f32 * jp * js);
                                    velocities.push(v.return_new_modified(jv, VectorType::Jump));
                                }
                            }
                            EntityKind::Nautilus => {
                                if riding.dash_cooldown <= 0 {
                                    let look = ReachUtils::get_look(ps.yaw, ps.pitch, &ps.trig);
                                    let mult = if ps.was_touching_water { 1.2_f32 } else { 0.5_f32 };
                                    jv += look * f64::from(mult * jp * riding.attributes.movement_speed.get() as f32);
                                    velocities.push(v.return_new_modified(jv, VectorType::Jump));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    fn transform_swimming_vectors(
        ps: &PhysicsState,
        entities: &CompensatedEntities,
        velocities: &mut Vec<VectorData>,
    ) {
        if entities.self_entity.riding.is_some()
            || !(ps.was_eye_in_water || ps.eye_in_water_current || ps.is_swimming || ps.was_swimming)
        {
            return;
        }
        let look_y = ReachUtils::get_look(ps.yaw, ps.pitch, &ps.trig).y;
        let scalar = if look_y < -0.2 { 0.085 } else { 0.06 };
        let mut next = Vec::with_capacity(velocities.len() * 2);
        for v in velocities.iter() {
            let swimming_y = v.vector.y + (look_y - v.vector.y) * scalar;
            next.push(v.return_new_modified(v.vector.with_y(swimming_y), VectorType::SwimmingSpace));
            next.push(v.return_new_modified(v.vector, VectorType::SurfaceSwimming));
        }
        *velocities = next;
    }

    fn get_water_level_above(ps: &PhysicsState, world: &CompensatedWorld, vd: &VehicleData) -> f32 {
        let bb = ps.bounding_box;
        let min_x = GrimMath::floor(bb.min_x);
        let max_x = GrimMath::ceil(bb.max_x);
        let min_y = GrimMath::floor(bb.max_y);
        let max_y = GrimMath::ceil(bb.max_y - vd.last_yd);
        let min_z = GrimMath::floor(bb.min_z);
        let max_z = GrimMath::ceil(bb.max_z);

        'outer: for y in min_y..max_y {
            let mut max_lvl = 0.0_f32;
            for x in min_x..max_x {
                for z in min_z..max_z {
                    let lvl = world.get_water_fluid_level_at(x, y, z);
                    max_lvl = max_lvl.max(lvl);
                    if max_lvl >= 1.0_f32 {
                        continue 'outer;
                    }
                }
            }
            if max_lvl < 1.0_f32 {
                return y as f32 + max_lvl;
            }
        }
        (max_y + 1) as f32
    }

    fn float_boat(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        vd: &mut VehicleData,
        velocities: &mut [VectorData],
    ) {
        use crate::data::BoatEntityStatus;
        let base_d1 = if ps.has_gravity { -(0.04_f32 as f64) } else { 0.0 };
        let snap_from_air = vd.old_status == BoatEntityStatus::InAir
            && vd.status != BoatEntityStatus::InAir
            && vd.status != BoatEntityStatus::OnLand
            && vd.status != BoatEntityStatus::Unknown;
        if snap_from_air {
            vd.water_level = ps.last_y + ps.bounding_box.max_y - ps.bounding_box.min_y;
            let above = f64::from(Self::get_water_level_above(ps, world, vd));
            ps.last_y = above - f64::from(0.5625_f32) + 0.101;
            ps.bounding_box = ps.collision_box_for_player(entities, ps.last_x, ps.last_y, ps.last_z);
            ps.actual_movement = Vec3d::new(ps.x - ps.last_x, ps.y - ps.last_y, ps.z - ps.last_z);
            for v in velocities {
                v.vector.y = 0.0;
            }
            vd.last_yd = 0.0;
            vd.status = BoatEntityStatus::InWater;
            return;
        }
        let bb_h = (ps.bounding_box.max_y - ps.bounding_box.min_y).max(0.5625);
        let land_fric_snap = vd.land_friction;
        if vd.status == BoatEntityStatus::OnLand {
            vd.land_friction /= 2.0;
        }
        for v in velocities {
            let mut d1 = base_d1;
            let mut d2 = 0.0_f64;
            let inv_friction: f32 = match vd.status {
                BoatEntityStatus::InWater => {
                    d2 = (vd.water_level - ps.last_y) / bb_h;
                    0.9
                }
                BoatEntityStatus::UnderFlowingWater => {
                    d1 = -7.0E-4;
                    0.9
                }
                BoatEntityStatus::UnderWater => {
                    d2 = 0.01_f32 as f64;
                    0.45
                }
                BoatEntityStatus::InAir | BoatEntityStatus::Unknown => 0.9,
                BoatEntityStatus::OnLand => land_fric_snap,
            };
            v.vector.x *= f64::from(inv_friction);
            v.vector.y += d1;
            v.vector.z *= f64::from(inv_friction);
            if d2 > 0.0 {
                v.vector.y = (v.vector.y + d2 * 0.061_538_460_162_969_73) * 0.75;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_inputs(
        kind: EngineKind,
        start_vectors: &[VectorData],
        speed: f32,
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        inv: &CompensatedInventory,
        packet_state: &mut PacketStateData,
        vd: &VehicleData,
        config: &GrimConfig,
    ) -> Vec<VectorData> {
        let mut out = Vec::new();
        let on_scaffolding = world
            .get_block(
                GrimMath::floor(ps.last_x),
                GrimMath::floor(ps.last_y),
                GrimMath::floor(ps.last_z),
            )
            .name
            == "scaffolding";
        match kind {
            EngineKind::Elytra => {
                // Verbatim `PredictionEngineElytra.java:78-119`: apply stuck-speed BEFORE `(0.99, 0.98, 0.99)` drag!
                let mut mults = Vec::with_capacity(5);
                if ps.should_simulate_stuck_speed {
                    if ps.min_stuck_speed_multiplier_mask == 0 || !config.force_stuck_speed {
                        mults.push(StuckSpeed::NONE);
                    }
                    if !mults.iter().any(|m| m.index == ps.stuck_speed_multiplier.index) {
                        mults.push(ps.stuck_speed_multiplier);
                    }
                    for s in StuckSpeed::all_non_none() {
                        if (ps.stuck_speed_multiplier_mask & s.index) != 0
                            && !mults.iter().any(|m| m.index == s.index)
                        {
                            mults.push(s);
                        }
                    }
                } else {
                    mults.push(ps.stuck_speed_multiplier);
                    if !config.force_stuck_speed && ps.stuck_speed_multiplier.index != 0 {
                        mults.push(StuckSpeed::NONE);
                    }
                }
                for _ in 0..2 {
                    let look = ReachUtils::get_look(ps.yaw, ps.pitch, &ps.trig);
                    let g = entities.self_entity.attributes.gravity.get();
                    let slow_falling = entities.self_entity.has_potion(effect_ids::SLOW_FALLING);
                    for v in start_vectors {
                        let base_vec = Self::get_elytra_movement(v.vector, look, ps.pitch, g, slow_falling, &ps.trig);
                        let base_res = v.return_new_modified(base_vec, VectorType::InputResult);
                        for &m in &mults {
                            let mut cand = if m.index != 0 {
                                base_res.return_new_modified(
                                    base_res.vector.mul_components(m.x, m.y, m.z),
                                    VectorType::StuckMultiplier,
                                )
                            } else {
                                base_res.clone()
                            };
                            cand.stuck_speed_multiplier = m;
                            let dragged = cand.vector.mul_components(0.99_f32 as f64, 0.98_f32 as f64, 0.99_f32 as f64);
                            out.push(cand.return_new_modified(dragged, VectorType::InputResult));
                        }
                    }
                    ps.trig.toggle_fast_math();
                }
            }
            EngineKind::Boat => {
                let intermediates: &[bool] = if vd.vehicle_forward == 0.0 {
                    &[true, false]
                } else {
                    &[false]
                };
                for &inter in intermediates {
                    let mut f = 0.0_f32;
                    if vd.vehicle_horizontal != 0.0 && !inter && vd.vehicle_forward == 0.0 {
                        f += 0.005;
                    }
                    if inter || vd.vehicle_forward > 0.1 {
                        f += 0.04;
                    }
                    if inter || vd.vehicle_forward < -0.01 {
                        f -= 0.005;
                    }
                    let ax = f64::from(ps.trig.sin(GrimMath::radians(-ps.yaw)) * f);
                    let az = f64::from(ps.trig.cos(GrimMath::radians(ps.yaw)) * f);
                    for v in start_vectors {
                        Self::expand_stuck_speed(&mut out, v, v.vector.add_xyz(ax, 0.0, az), Vec3d::ZERO, ps, config, false, on_scaffolding);
                    }
                }
            }
            EngineKind::HappyGhast { input, .. }
            | EngineKind::NautilusWater { input, .. }
            | EngineKind::RideableNormal { input }
            | EngineKind::RideableWater { input, .. }
            | EngineKind::RideableLava { input } => {
                let handle_climb = matches!(kind, EngineKind::RideableNormal { .. });
                let delta = ModernInputTransformer::movement_result_from_input_versioned(
                    input, speed, ps.yaw, &ps.trig, ps.client_version,
                );
                for v in start_vectors {
                    Self::expand_stuck_speed(&mut out, v, v.vector + delta, input, ps, config, handle_climb, on_scaffolding);
                    // Horse rearing lenience: also allow zero-input branch.
                    Self::expand_stuck_speed(&mut out, v, v.vector, Vec3d::ZERO, ps, config, handle_climb, on_scaffolding);
                }
            }
            EngineKind::Normal | EngineKind::Water { .. } | EngineKind::Lava => {
                let handle_climb = matches!(kind, EngineKind::Normal);
                let mut forward_min: i32 = if ps.is_sprinting && !ps.is_swimming { 1 } else { -1 };
                let mut forward_max: i32 = 1;
                let mut strafe_min: i32 = -1;
                let mut strafe_max: i32 = 1;
                if ps.client_version >= JavaMinecraftVersion::V_1_21_2 {
                    forward_min = 0;
                    forward_max = 0;
                    strafe_min = 0;
                    strafe_max = 0;
                    let known_input = packet_state.known_input;
                    if known_input.forward || (ps.is_sprinting && !ps.is_swimming) {
                        forward_max += 1;
                        forward_min += 1;
                    }
                    if known_input.backward && (!ps.is_sprinting || ps.is_swimming) {
                        forward_max -= 1;
                        forward_min -= 1;
                    }
                    if known_input.left {
                        strafe_max += 1;
                        strafe_min += 1;
                    }
                    if known_input.right {
                        strafe_max -= 1;
                        strafe_min -= 1;
                    }
                }
                let in_vehicle = entities.self_entity.riding.is_some();
                let item_use_speed_multiplier = if ps.client_version >= JavaMinecraftVersion::V_1_21_11 {
                    let item = match packet_state.item_in_use_hand {
                        Hand::MainHand => inv.held_item(),
                        Hand::OffHand => inv.off_hand(),
                    };
                    item.use_effects_speed_multiplier.unwrap_or(0.2_f32)
                } else {
                    0.2_f32
                };
                let mut slow_flag = ps.is_slow_movement;
                for loop_slow in 0..2 {
                    let mut use_flag = packet_state.is_slowed_by_using_item();
                    for loop_use in 0..2 {
                        for v in start_vectors {
                            if loop_slow == 1 && !v.is_zero_point_zero_three && config.force_slow_movement {
                                continue;
                            }
                            for strafe in strafe_min..=strafe_max {
                                for forward in forward_min..=forward_max {
                                    let inp = ModernInputTransformer::transform_inputs_to_vector_versioned(
                                        strafe as f32,
                                        0.0_f32,
                                        forward as f32,
                                        slow_flag,
                                        ps.sneaking_speed_multiplier,
                                        use_flag,
                                        in_vehicle,
                                        ps.client_version,
                                        item_use_speed_multiplier,
                                    );
                                    let move_vec = ModernInputTransformer::movement_result_from_input_versioned(
                                        inp, speed, ps.yaw, &ps.trig, ps.client_version,
                                    );
                                    let mut cand = v.return_new_modified(v.vector + move_vec, VectorType::InputResult);
                                    cand.input = Some(inp);
                                    if loop_use == 1 {
                                        cand.add_vector_type(VectorType::FlipUseItem);
                                    }
                                    if loop_slow == 1 {
                                        cand.add_vector_type(VectorType::FlipSneaking);
                                    }
                                    Self::expand_stuck_speed(&mut out, &cand, cand.vector, inp, ps, config, handle_climb, on_scaffolding);
                                }
                            }
                        }
                        use_flag = !use_flag;
                    }
                    slow_flag = !slow_flag;
                }
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn expand_stuck_speed(
        out: &mut Vec<VectorData>,
        base: &VectorData,
        vel: Vec3d,
        input: Vec3d,
        ps: &mut PhysicsState,
        config: &GrimConfig,
        handle_climb: bool,
        on_scaffolding: bool,
    ) {
        let mut mults = Vec::with_capacity(5);
        if ps.should_simulate_stuck_speed {
            if ps.min_stuck_speed_multiplier_mask == 0 || !config.force_stuck_speed {
                mults.push(StuckSpeed::NONE);
            }
            // Verbatim `PredictionEngine.java:835`: ALWAYS include current `ps.stuck_speed_multiplier`
            // (crucial when exiting cobweb / sweet berry bush / powder snow!).
            if !mults.iter().any(|m| m.index == ps.stuck_speed_multiplier.index) {
                mults.push(ps.stuck_speed_multiplier);
            }
            for s in StuckSpeed::all_non_none() {
                if (ps.stuck_speed_multiplier_mask & s.index) != 0
                    && !mults.iter().any(|m| m.index == s.index)
                {
                    mults.push(s);
                }
            }
        } else {
            mults.push(ps.stuck_speed_multiplier);
            if !config.force_stuck_speed && ps.stuck_speed_multiplier.index != 0 {
                mults.push(StuckSpeed::NONE);
            }
        }
        for m in mults {
            let mut v = vel.mul_components(m.x, m.y, m.z);
            if handle_climb && ps.is_climbing {
                ps.fall_distance = 0.0;
                v.x = v.x.clamp(-(0.15_f32 as f64), 0.15_f32 as f64);
                v.z = v.z.clamp(-(0.15_f32 as f64), 0.15_f32 as f64);
                v.y = v.y.max(-(0.15_f32 as f64));
                if v.y < 0.0 && !on_scaffolding && ps.is_sneaking && !ps.is_flying {
                    v.y = 0.0;
                }
            }
            let mut d = base.return_new_modified(v, VectorType::StuckMultiplier);
            d.input = Some(input);
            d.stuck_speed_multiplier = m;
            out.push(d);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_zero_point_three_possibilities(
        kind: EngineKind,
        speed: f32,
        out: &mut Vec<VectorData>,
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        packet_state: &mut PacketStateData,
        vd: &VehicleData,
        fireworks: &CompensatedFireworks,
        inv: &CompensatedInventory,
        config: &GrimConfig,
        likely_exp: Option<&VelocityData>,
        first_bread_exp: Option<&VelocityData>,
    ) {
        let in_vehicle = entities.self_entity.riding.is_some();
        let wearing_boots = ps.wearing_leather_boots(inv, in_vehicle);
        let mut pt3 = vec![VectorData::new(
            if ps.point_three.controls_vertical_movement(ps) {
                Vec3d::ZERO
            } else {
                Vec3d::new(0.0, ps.client_velocity.y, 0.0)
            },
            VectorType::ZeroPointZeroThree,
        )];
        if ps.point_three.controls_vertical_movement(ps) {
            pt3.push(VectorData::new(
                Vec3d::new(0.0, ps.client_velocity.y, 0.0),
                VectorType::ZeroPointZeroThree,
            ));
        }

        // Swim-hop inside 0.03 (`PredictionEngine.java:256`)
        if ps.point_three.is_near_fluid
            && !ps.on_ground
            && !Collisions::is_empty_versioned(
                world,
                ps.bounding_box.expand(0.4, 0.0, 0.4),
                ps.last_x,
                ps.last_y,
                ps.last_z,
                ps.is_sneaking,
                wearing_boots,
                ps.fall_distance,
                in_vehicle,
                ps.client_version,
            )
        {
            pt3.push(VectorData::new(
                Vec3d::new(0.0, 0.3, 0.0),
                VectorType::ZeroPointZeroThree,
            ));
        }

        // Swimming vertical transform (`PredictionEngine.java:261`)
        if ps.is_swimming {
            Self::transform_swimming_vectors(ps, entities, &mut pt3);
        }

        // Climbable 0.03 possibility (`PredictionEngine.java:271-278`)
        if ps.point_three.is_near_climbable {
            let mut hacky_climb = Vec3d::new(0.0, 0.2, 0.0);
            let ctrl = entities.entity_in_control();
            let lev = ctrl.potion_amplifier(effect_ids::LEVITATION);
            let sf = ctrl.has_potion(effect_ids::SLOW_FALLING);
            let air_mod = ctrl.attributes.air_drag_modifier.get() as f32;
            let base_g = ctrl.attributes.gravity.get();
            Self::static_normal_end_of_tick(ps, &mut hacky_climb, 0.2, base_g, lev, sf, air_mod);
            pt3.push(VectorData::new(hacky_climb, VectorType::ZeroPointZeroThree));
        }

        // Jumps, explosions, fireworks, and riptide from a 0.03 / stopped tick (`PredictionEngine.java:281-290`)
        Self::add_jumps(kind, &mut pt3, ps, world, entities, packet_state);
        Self::add_explosions(&mut pt3, likely_exp, first_bread_exp);

        // Firework boost possibilities on 0.03 ticks (`PredictionEngine.java:344-374`)
        let max_fw = fireworks.max_fireworks_applied_possible().min(8);
        if max_fw > 0 && ps.is_gliding {
            let snap = pt3.clone();
            let look = ReachUtils::get_look(ps.yaw, ps.pitch, &ps.trig);
            for v in snap {
                let mut cur = v.vector;
                for _ in 0..max_fw {
                    cur = CompensatedFireworks::boost(cur, look);
                    pt3.push(v.return_new_modified(cur, VectorType::Firework));
                }
            }
        }

        if packet_state.trying_to_riptide {
            let lvl = inv.held_item().riptide_level.max(inv.off_hand().riptide_level);
            let rip = riptide_velocity(lvl, ps.yaw, ps.pitch, ps.vertical_collision, &ps.trig);
            let mut d = VectorData::new(ps.client_velocity + rip, VectorType::Trident);
            d.add_vector_type(VectorType::ZeroPointZeroThree);
            pt3.push(d);
        }

        out.extend(Self::apply_inputs(
            kind,
            &pt3,
            speed,
            ps,
            world,
            entities,
            inv,
            packet_state,
            vd,
            config,
        ));
    }

    /// Exact 1.21.2+/26.4.1 `PredictionEngineElytra.getElytraMovement`.
    #[must_use]
    pub fn get_elytra_movement(
        mut vector: Vec3d,
        look: Vec3d,
        pitch: f32,
        gravity: f64,
        has_slow_falling: bool,
        trig: &TrigHandler,
    ) -> Vec3d {
        let pitch_rad = GrimMath::radians(pitch);
        let horiz_sqrt = (look.x * look.x + look.z * look.z).sqrt();
        let horiz_len = (vector.x * vector.x + vector.z * vector.z).sqrt();
        let cos_p = f64::from(pitch_rad).cos();
        let vert_cos = cos_p * cos_p;
        let g = BlockProperties::effective_gravity(vector.y, gravity, has_slow_falling);
        vector.y += g * (-1.0 + vert_cos * 0.75);
        if vector.y < 0.0 && horiz_sqrt > 0.0 {
            let d5 = vector.y * -0.1 * vert_cos;
            vector.x += look.x * d5 / horiz_sqrt;
            vector.y += d5;
            vector.z += look.z * d5 / horiz_sqrt;
        }
        if pitch_rad < 0.0_f32 && horiz_sqrt > 0.0 {
            let d5 = horiz_len * f64::from(-trig.sin(pitch_rad)) * 0.04;
            vector.x -= look.x * d5 / horiz_sqrt;
            vector.y += d5 * 3.2;
            vector.z -= look.z * d5 / horiz_sqrt;
        }
        if horiz_sqrt > 0.0 {
            vector.x += (look.x / horiz_sqrt * horiz_len - vector.x) * 0.1;
            vector.z += (look.z / horiz_sqrt * horiz_len - vector.z) * 0.1;
        }
        vector
    }

    pub fn static_normal_end_of_tick(
        ps: &mut PhysicsState,
        vec: &mut Vec3d,
        falling_y: f64,
        base_gravity: f64,
        levitation_amp: Option<i32>,
        has_slow_falling: bool,
        air_drag_mod: f32,
    ) {
        let mut adjusted_y = vec.y;
        if let Some(amp) = levitation_amp {
            adjusted_y += (0.05 * f64::from(amp + 1) - vec.y) * 0.2;
            ps.fall_distance = 0.0;
        } else if ps.has_gravity {
            let g = BlockProperties::effective_gravity(falling_y, base_gravity, has_slow_falling);
            adjusted_y -= g;
        }
        let drag_y = f64::from(BlockProperties::modified_air_drag(0.98_f32, air_drag_mod));
        vec.x *= f64::from(ps.friction);
        vec.y = adjusted_y * drag_y;
        vec.z *= f64::from(ps.friction);
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn handle_starting_velocity_uncertainty(
        ps: &mut PhysicsState,
        data: &VectorData,
        target: Vec3d,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        wearing_boots: bool,
    ) -> Vec3d {
        let in_vehicle = entities.self_entity.riding.is_some();
        let riding_is_living = entities.riding_entity().is_some_and(|r| r.is_living);
        let avg_coll = f64::from(ps.uncertainty.max_colliding());
        let mut add_h = ps.uncertainty.offset_horizontal(data, ps) + ps.uncertainty.last_horizontal_offset;
        let mut add_v = ps.uncertainty.offset_vertical(data, ps) + ps.uncertainty.last_vertical_offset;
        let mut bonus_y = 0.0_f64;

        if ps.uncertainty.last_flying_status_change.has_occurred_since(4) {
            add_h += 0.3;
            bonus_y += 0.3;
        }
        if ps.uncertainty.last_underwater_flying_hack.has_occurred_since(9) {
            bonus_y += 0.2;
        }
        if ps.uncertainty.last_hard_colliding_lerping_entity.has_occurred_since(2) {
            add_h += 0.1;
            bonus_y += 0.1;
        }
        let px = ps.uncertainty.max_piston_x();
        let py = ps.uncertainty.max_piston_y();
        let pz = ps.uncertainty.max_piston_z();
        if px != 0.0 || py != 0.0 || pz != 0.0 {
            add_h += 0.1;
            bonus_y += 0.1;
        }
        add_h += ps.point_three.horizontal_fluid_uncertainty(data);
        if ps.point_three.is_certainly_stuck_vertically(ps, data)
            && !ps.last_on_ground
            && !ps.on_ground_uncertain
            && !ps.last_packet_was_ground_packet
        {
            add_v = 0.0;
        }

        let mut box_ = Aabb::new(
            data.vector.x + ps.uncertainty.x_negative_uncertainty - add_h - avg_coll * 0.08,
            data.vector.y - bonus_y + ps.uncertainty.y_negative_uncertainty - add_v,
            data.vector.z + ps.uncertainty.z_negative_uncertainty - add_h - avg_coll * 0.08,
            data.vector.x + ps.uncertainty.x_positive_uncertainty + add_h + avg_coll * 0.08,
            data.vector.y + bonus_y + ps.uncertainty.y_positive_uncertainty + add_v,
            data.vector.z + ps.uncertainty.z_positive_uncertainty + add_h + avg_coll * 0.08,
        );

        // 1. `onGroundUncertain` landing Y-reset (`PredictionEngine.java:604-612`)
        if ps.on_ground_uncertain && data.vector.y < 0.0 {
            box_ = box_.expand_to_absolute_coordinates(box_.min_x, 0.0, box_.min_z);
        }

        // 2. Levitation bounds (`PredictionEngine.java:652-659`)
        if ps.point_three.max_positive_levitation != i32::MIN {
            let py_lev = ps.point_three.positive_levitation(data.vector.y);
            box_ = box_.combine_to_minimum(data.vector.x, py_lev, data.vector.z);
        }
        if ps.point_three.min_negative_levitation != i32::MAX {
            let ny_lev = ps.point_three.negative_levitation(data.vector.y);
            box_ = box_.combine_to_minimum(data.vector.x, ny_lev, data.vector.z);
        }

        // 3. Fishing rod pull box (`PredictionEngine.java:661-667`)
        if let Some(rod) = ps.uncertainty.fishing_rod_pull_box {
            box_.min_x += rod.min_x;
            box_.min_y += rod.min_y;
            box_.min_z += rod.min_z;
            box_.max_x += rod.max_x;
            box_.max_y += rod.max_y;
            box_.max_z += rod.max_z;
        }

        // 4. CRITICAL: Slime horizontal slowdown & sneak-edge backoff (`PredictionEngine.java:669-675`)
        if ps.uncertainty.stuck_on_edge.has_occurred_since(0) || ps.uncertainty.influenced_by_slime() {
            box_ = box_.expand_to_absolute_coordinates(0.0, box_.max_y, 0.0);
        }

        let mut pt3 = ps.point_three.clone();
        let grav_off = pt3.additional_vertical_uncertainty(data, ps, entities);
        ps.point_three = pt3;
        if grav_off > 0.0 {
            box_.max_y += grav_off;
        } else {
            box_.min_y += grav_off;
        }
        box_.min_y -= ps.point_three.vertical_fluid_uncertainty(data);
        let bub = ps.point_three.vertical_bubble_uncertainty(data);
        box_.min_y -= bub;
        box_.max_y += bub;
        if !ps.point_three.can_predict_next_vertical_movement() {
            box_.min_y -= entities.self_entity.attributes.gravity.get();
        }
        if ps.uncertainty.influenced_by_bouncy_block()
            && ps.uncertainty.this_tick_slime_block_uncertainty != 0.0
            && !data.is_jump
            && !(in_vehicle && riding_is_living)
        {
            box_.max_y = box_.max_y.max(ps.uncertainty.this_tick_slime_block_uncertainty);
            box_.min_y = box_.min_y.min(0.0);
        }
        if data.is_zero_point_zero_three && data.is_swim_hop {
            box_.min_y -= 0.06;
        }
        box_.min_x += ps.sneaking_estimator.hidden_min_x;
        box_.max_x += ps.sneaking_estimator.hidden_max_x;
        box_.min_z += ps.sneaking_estimator.hidden_min_z;
        box_.max_z += ps.sneaking_estimator.hidden_max_z;

        // 5. Vehicle switch / hard-colliding entity / 0.03 ceiling-hit (`PredictionEngine.java:699-701`)
        let ceiling_003 = !in_vehicle
            && data.vector.y > 0.0
            && data.is_zero_point_zero_three
            && !Collisions::is_empty_versioned(
                world,
                ps.bounding_box
                    .expand(ps.movement_threshold(), 0.0, ps.movement_threshold())
                    .offset(0.0, data.vector.y, 0.0),
                ps.last_x,
                ps.last_y,
                ps.last_z,
                ps.is_sneaking,
                wearing_boots,
                ps.fall_distance,
                false,
                ps.client_version,
            );
        if ps.uncertainty.last_vehicle_switch.has_occurred_since(0)
            || ps.uncertainty.last_hard_colliding_lerping_entity.has_occurred_since(3)
            || ceiling_003
        {
            box_ = box_.expand_to_absolute_coordinates(0.0, 0.0, 0.0);
        }

        // Handle missing a tick with friction in vehicles (`PredictionEngine.java:727-745`)
        if ps.uncertainty.last_vehicle_switch.has_occurred_since(1) {
            let air_mod = entities.entity_in_control().attributes.air_drag_modifier.get() as f32;
            let air_drag = f64::from(BlockProperties::modified_air_drag(0.91_f32, air_mod));
            let true_friction = if ps.was_touching_lava {
                0.5_f64
            } else if ps.was_touching_water {
                0.96_f64
            } else if ps.last_on_ground {
                f64::from(ps.friction)
            } else {
                air_drag
            };
            let max_y = box_.max_y.max(box_.max_y + (box_.max_y - ps.gravity) * air_drag);
            let min_y = box_.min_y.min(box_.min_y + (box_.min_y - ps.gravity) * air_drag);
            let min_x = box_.min_x.min(box_.min_x - ps.speed * true_friction);
            let min_z = box_.min_z.min(box_.min_z - ps.speed * true_friction);
            let max_x = box_.max_x.max(box_.max_x + ps.speed * true_friction);
            let max_z = box_.max_z.max(box_.max_z + ps.speed * true_friction);
            box_ = Aabb::new(min_x, min_y, min_z, max_x, max_y, max_z).expand(0.05, 0.0, 0.05);
        }

        if ps.uncertainty.last_vehicle_switch.has_occurred_since(10) {
            box_ = box_.expand_uniform(0.001);
        }

        if px != 0.0 {
            box_.min_x = (box_.min_x - px).min(px);
            box_.max_x = (box_.max_x + px).max(px);
        }
        if py != 0.0 {
            box_.min_y = (box_.min_y - py).min(py);
            box_.max_y = (box_.max_y + py).max(py);
        }
        if pz != 0.0 {
            box_.min_z = (box_.min_z - pz).min(pz);
            box_.max_z = (box_.max_z + pz).max(pz);
        }

        box_.cut_vector(target)
    }

    #[allow(clippy::too_many_arguments)]
    fn do_predictions(
        candidates: &mut [VectorData],
        speed: f32,
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        inv: &CompensatedInventory,
        packet_state: &PacketStateData,
        config: &GrimConfig,
        has_likely_kb: bool,
        has_likely_exp: bool,
        kb_offset_to_flag: f64,
        exp_offset_to_flag: f64,
        disallow_stepping: bool,
        on_kb_analysis: &mut impl FnMut(f64, bool),
        on_exp_analysis: &mut impl FnMut(f64, bool),
        on_noslow_analysis: &mut impl FnMut(f64),
    ) -> (Vec3d, bool) {
        let in_vehicle = entities.self_entity.riding.is_some();
        let self_dead = entities.self_entity.is_dead;
        let wearing_boots = ps.wearing_leather_boots(inv, in_vehicle);
        let actual = ps.actual_movement;
        candidates.sort_by(|a, b| {
            let score = |v: &VectorData| -> i32 {
                let mut s = 0;
                if v.is_explosion { s -= 5; }
                if v.is_knockback { s -= 5; }
                if v.is_first_bread_explosion { s += 1; }
                if v.is_first_bread_kb { s += 1; }
                if v.is_flip_item { s += 3; }
                if v.is_zero_point_zero_three { s -= 1; }
                if (if in_vehicle { ps.client_controlled_vertical_collision } else { ps.on_ground }) && v.vector.y >= 0.0 {
                    s += 2;
                }
                s
            };
            score(a)
                .cmp(&score(b))
                .then_with(|| a.vector.distance_sq(actual).total_cmp(&b.vector.distance_sq(actual)))
        });

        // Verbatim `PredictionEngine.java:86`: record candidate velocities for `SneakingEstimator`.
        ps.sneaking_estimator.store_possible_velocities(candidates);

        let orig_bb = ps.bounding_box;
        let pt3_bb = Aabb::from_pos_size(ps.last_x, ps.last_y, ps.last_z, 0.6, 0.6);
        let step_h = ps.max_up_step(entities);
        let original_client_vel_y = ps.start_tick_client_vel.y;
        let mut best_input = f64::MAX;
        let mut best_vel = VectorData::new(Vec3d::ZERO, VectorType::Normal);
        let mut best_before = Vec3d::ZERO;
        let mut best_real_before = Vec3d::ZERO;
        let mut best_kb_offset = f64::MAX;
        let mut best_exp_offset = f64::MAX;
        ps.skipped_tick_in_actual_movement = false;

        for cand in candidates.iter() {
            let real_primary = Self::handle_starting_velocity_uncertainty(
                ps,
                cand,
                actual,
                world,
                entities,
                wearing_boots,
            );
            let test_bb = if cand.is_zero_point_zero_three {
                pt3_bb
            } else {
                orig_bb
            };
            // CRITICAL FIX: Java `Math.signum(0.0) == 0.0` (NOT Rust `f64::signum(0.0) == 1.0`!)
            let sx = GrimMath::signum_java(real_primary.x);
            let sz = GrimMath::signum_java(real_primary.z);
            let sy = if in_vehicle && cand.is_knockback && cand.vector.y == 0.0 {
                0.0
            } else if in_vehicle {
                GrimMath::signum_java(real_primary.y)
            } else if real_primary.y > 0.0 {
                1.0
            } else {
                -1.0
            };
            let test_vec = Vec3d::new(
                real_primary.x + sx * COLLISION_EPSILON,
                real_primary.y + sy * COLLISION_EPSILON,
                real_primary.z + sz * COLLISION_EPSILON,
            );
            let mut is_step = ps.uncertainty.is_step_movement;
            let (mut out_vec, _) = Collisions::collide_ex(
                world,
                test_bb,
                Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                actual,
                test_vec,
                original_client_vel_y,
                step_h,
                ps.last_on_ground,
                cand.is_zero_point_zero_three,
                ps.is_sneaking,
                wearing_boots,
                ps.fall_distance,
                in_vehicle,
                disallow_stepping,
                ps.client_version,
                &mut is_step,
                |dy, ry, stepped_now| {
                    if stepped_now {
                        false
                    } else {
                        ps.would_collision_result_flag_ground_spoof(dy, ry, in_vehicle, self_dead)
                    }
                },
            );
            // Sticky `is_step_movement` across candidates verbatim from `Collisions.java:136`!
            ps.uncertainty.is_step_movement = is_step;

            let mut primary = test_vec;
            if out_vec.x == test_vec.x {
                primary.x -= sx * COLLISION_EPSILON;
                out_vec.x -= sx * COLLISION_EPSILON;
            }
            if out_vec.y == test_vec.y {
                primary.y -= sy * COLLISION_EPSILON;
                out_vec.y -= sy * COLLISION_EPSILON;
            }
            if out_vec.z == test_vec.z {
                primary.z -= sz * COLLISION_EPSILON;
                out_vec.z -= sz * COLLISION_EPSILON;
            }

            let mut acc = out_vec.distance_sq(actual);
            if cand.is_zero_point_zero_three && acc < 0.001 * 0.001 {
                ps.skipped_tick_in_actual_movement = true;
            }
            let reduced = ps.uncertainty.reduce_offset(acc.sqrt(), in_vehicle, false);
            let mut ignore_for_prediction = false;
            if cand.is_knockback {
                on_kb_analysis(reduced, cand.is_first_bread_kb);
                if !cand.is_first_bread_kb {
                    best_kb_offset = best_kb_offset.min(reduced);
                } else if reduced > kb_offset_to_flag {
                    ignore_for_prediction = true;
                }
                if !ps.kb_point_three && reduced <= kb_offset_to_flag {
                    let pt3 = ps.point_three.clone();
                    if pt3.determine_can_skip_tick(
                        ps,
                        speed,
                        std::slice::from_ref(cand),
                        world,
                        entities,
                        inv,
                        false,
                        config,
                    ) {
                        ps.kb_point_three = true;
                    }
                }
            }
            if cand.is_explosion {
                on_exp_analysis(reduced, cand.is_first_bread_explosion);
                if !cand.is_first_bread_explosion {
                    best_exp_offset = best_exp_offset.min(reduced);
                } else if reduced > exp_offset_to_flag {
                    ignore_for_prediction = true;
                }
                if !ps.exp_point_three && reduced <= exp_offset_to_flag {
                    let pt3 = ps.point_three.clone();
                    if pt3.determine_can_skip_tick(
                        ps,
                        speed,
                        std::slice::from_ref(cand),
                        world,
                        entities,
                        inv,
                        false,
                        config,
                    ) {
                        ps.exp_point_three = true;
                    }
                }
            }
            if packet_state.is_slowed_by_using_item() && !cand.is_flip_item {
                on_noslow_analysis(reduced);
            }

            if !ignore_for_prediction && acc < best_input {
                let mut picked = cand.return_new_modified(out_vec, VectorType::BestVelPicked);
                picked.pre_uncertainty = Some(Box::new(cand.clone()));
                best_vel = picked;
                best_before = primary;
                best_real_before = real_primary;
                if ps.would_collision_result_flag_ground_spoof(primary.y, out_vec.y, in_vehicle, self_dead) {
                    acc += 0.0001 * 0.0001;
                }
                best_input = acc;
            }
            let kb_would_flag = has_likely_kb && best_kb_offset > kb_offset_to_flag;
            let exp_would_flag = has_likely_exp && best_exp_offset > exp_offset_to_flag;
            if best_input < 1.0E-5 * 1.0E-5 && !kb_would_flag && !exp_would_flag {
                break;
            }
        }

        ps.client_velocity = best_real_before;
        ps.predicted_velocity = best_vel;
        ps.stuck_speed_multiplier = ps.predicted_velocity.stuck_speed_multiplier;
        ps.bounding_box = orig_bb;
        if ps.predicted_velocity.is_zero_point_zero_three {
            ps.skipped_tick_in_actual_movement = true;
        }
        (best_before, ps.uncertainty.is_step_movement)
    }

    #[must_use]
    pub fn can_swim_hop(
        ps: &PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        inv: &CompensatedInventory,
    ) -> bool {
        if entities.riding_entity().is_some_and(|r| r.kind == EntityKind::Boat) {
            return false;
        }
        let in_vehicle = entities.self_entity.riding.is_some();
        // Verbatim `PredictionEngine.java:891-893`: `!isJumping && !isSwimming` gate is `>= 26.4` ONLY!
        if !in_vehicle
            && ps.client_version >= JavaMinecraftVersion::V_26_4
            && !ps.is_jumping
            && !ps.is_swimming
        {
            return false;
        }
        let scale = entities.self_entity.attributes.scale.get() as f32;
        let (w, h) = if let Some(r) = entities.riding_entity() {
            (r.width, r.height)
        } else {
            (ps.pose.width() * scale, ps.pose.height() * scale)
        };
        let old_bb = Aabb::from_pos_size(ps.last_x, ps.last_y, ps.last_z, w, h).expand_uniform(0.1);
        if !world.contains_liquid(old_bb) {
            return false;
        }
        let new_bb = Aabb::from_pos_size(ps.x, ps.y, ps.z, w, h).expand(0.5, 0.03, 0.5);
        let wearing_boots = ps.wearing_leather_boots(inv, in_vehicle);
        ps.uncertainty.last_hard_colliding_lerping_entity.has_occurred_since(3)
            || !Collisions::is_empty_versioned(
                world,
                new_bb,
                ps.last_x,
                ps.last_y,
                ps.last_z,
                ps.is_sneaking,
                wearing_boots,
                ps.fall_distance,
                in_vehicle,
                ps.client_version,
            )
    }
}
