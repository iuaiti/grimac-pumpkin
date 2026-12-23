//! Full `PredictionEngine` base + all subclasses (`Normal`, `Water`, `Lava`, `Elytra`,
//! `Boat`, `HappyGhast`, `NautilusWater`, `Rideable*`) ported 1:1 from GrimAC.

use crate::collisions::{
    BlockProperties, Collisions, effect_ids, jump_from_ground,
    riptide_velocity,
};
use crate::config::GrimConfig;
use crate::data::{
    PacketStateData, StuckSpeed, VectorData, VectorType, VehicleData, VelocityData,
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
        disallow_stepping: bool,
        on_kb_analysis: &mut impl FnMut(f64, bool),
        on_exp_analysis: &mut impl FnMut(f64, bool),
        on_noslow_analysis: &mut impl FnMut(f64),
    ) -> (Vec3d, bool) {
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
                    entities,
                );
                max_bounce = max_bounce.max(resolved.y.abs());
            }
            ps.uncertainty.next_tick_slime_block_uncertainty = max_bounce;
        }

        if !matches!(kind, EngineKind::Boat) && !ps.could_skip_tick {
            let pt3 = ps.point_three.clone();
            if pt3.determine_can_skip_tick(ps, speed, &init, world, entities, config) {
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
                inv,
                config,
                likely_exp,
                first_bread_exp,
            );
        }

        let (before_coll, stepped) = Self::do_predictions(
            &mut candidates,
            ps,
            world,
            entities,
            packet_state,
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
            v.y += ps.base_tick_applied.y;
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
            v.y += ps.base_tick_applied.y;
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
            let has_slow_falling = entities.entity_in_control().has_potion(effect_ids::SLOW_FALLING);
            for _ in 0..2 {
                let sy = sim.y;
                Self::static_normal_end_of_tick(ps, &mut sim, sy, None, has_slow_falling, air_mod);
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
                        v.vector += wp.normalize_vanilla() * 0.004_500_000_000_000_000_5;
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

        // Apply movement threshold (1.21.5+ / 26.4.1 combined XZ norm^2 < 9e-6)
        let min_thr = 0.003_f64;
        let in_vehicle = entities.self_entity.riding.is_some();
        let mut extra_edge = Vec::new();
        for v in &mut velocities {
            if !in_vehicle {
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

        // Water swimming Y transform
        if matches!(kind, EngineKind::Water { .. }) {
            Self::transform_swimming_vectors(ps, entities, &mut velocities);
        }

        // Jumps
        Self::add_jumps(kind, &mut velocities, ps, world, entities, packet_state);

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
        if !could_jump && !matches!(kind, EngineKind::Boat) {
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
                let snap = velocities.clone();
                for v in snap {
                    let mut jv = v.vector;
                    if ps.could_skip_tick && v.is_zero_point_zero_three {
                        jv.y = ps.actual_movement.y.clamp(jv.y, jv.y + 0.05_f32 as f64);
                    } else {
                        jv.y += 0.04_f32 as f64;
                    }
                    velocities.push(v.return_new_modified(jv, VectorType::Jump));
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
                                    let look = ReachUtils::get_look(ps.yaw, ps.pitch, &ps.trig).with_y(0.0).normalize_vanilla();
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
            || !(ps.was_eye_in_water || ps.is_swimming || ps.was_swimming)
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

    fn float_boat(
        ps: &mut PhysicsState,
        _world: &CompensatedWorld,
        _entities: &CompensatedEntities,
        vd: &mut VehicleData,
        velocities: &mut [VectorData],
    ) {
        use crate::data::BoatEntityStatus;
        let d1 = if ps.has_gravity { -(0.04_f32 as f64) } else { 0.0 };
        let mut d2 = 0.0_f64;
        let inv_friction: f32;
        match vd.status {
            BoatEntityStatus::InWater => {
                d2 = (vd.water_level - ps.last_y) / 0.5625;
                inv_friction = 0.9;
            }
            BoatEntityStatus::UnderFlowingWater => {
                inv_friction = 0.9;
            }
            BoatEntityStatus::UnderWater => {
                d2 = 0.01_f32 as f64;
                inv_friction = 0.45;
            }
            BoatEntityStatus::InAir => {
                inv_friction = 0.9;
            }
            BoatEntityStatus::OnLand => {
                inv_friction = vd.land_friction;
                vd.land_friction /= 2.0;
            }
        }
        for v in velocities {
            v.vector.x *= f64::from(inv_friction);
            v.vector.z *= f64::from(inv_friction);
            v.vector.y += if vd.status == BoatEntityStatus::UnderFlowingWater {
                -7.0E-4
            } else {
                d1
            };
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
                for _ in 0..2 {
                    ps.trig.toggle_fast_math();
                    for v in start_vectors {
                        let look = ReachUtils::get_look(ps.yaw, ps.pitch, &ps.trig);
                        let g = entities.self_entity.attributes.gravity.get();
                        let slow_falling = entities.self_entity.has_potion(effect_ids::SLOW_FALLING);
                        let mut nv = Self::get_elytra_movement(v.vector, look, ps.pitch, g, slow_falling, &ps.trig);
                        nv = nv.mul_components(0.99_f32 as f64, 0.98_f32 as f64, 0.99_f32 as f64);
                        out.push(v.return_new_modified(nv, VectorType::InputResult));
                    }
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
                let delta = ModernInputTransformer::movement_result_from_input(input, speed, ps.yaw, &ps.trig);
                for v in start_vectors {
                    Self::expand_stuck_speed(&mut out, v, v.vector + delta, input, ps, config, handle_climb, on_scaffolding);
                    // Horse rearing lenience: also allow zero-input branch.
                    Self::expand_stuck_speed(&mut out, v, v.vector, Vec3d::ZERO, ps, config, handle_climb, on_scaffolding);
                }
            }
            EngineKind::Normal | EngineKind::Water { .. } | EngineKind::Lava => {
                let handle_climb = matches!(kind, EngineKind::Normal);
                let ki = packet_state.known_input;
                let primary_fwd = if ki.forward == ki.backward {
                    if ps.is_sprinting && !ps.is_swimming && !ki.backward {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                } else if ki.forward {
                    1.0_f32
                } else {
                    -1.0_f32
                };
                let primary_strafe = if ki.left == ki.right {
                    0.0_f32
                } else if ki.left {
                    1.0_f32
                } else {
                    -1.0_f32
                };
                // Try the reported `known_input` first for O(1) early exit, then legal vanilla WASD
                // directions so 1-tick `SPlayerInput` desync across 1.21.4-26.4.1 / high ping never false-flags.
                let mut dirs: Vec<(f32, f32)> = Vec::with_capacity(9);
                dirs.push((primary_fwd, primary_strafe));
                let fwd_choices: &[f32] = if ps.is_sprinting && !ps.is_swimming {
                    &[1.0_f32, 0.0_f32]
                } else {
                    &[1.0_f32, 0.0_f32, -1.0_f32]
                };
                for &f in fwd_choices {
                    for &s in &[0.0_f32, 1.0_f32, -1.0_f32] {
                        if !dirs.contains(&(f, s)) {
                            dirs.push((f, s));
                        }
                    }
                }
                let in_vehicle = entities.self_entity.riding.is_some();
                let mut slow_flag = ps.is_slow_movement;
                for loop_slow in 0..2 {
                    let mut use_flag = packet_state.is_slowed_by_using_item();
                    for loop_use in 0..2 {
                        for &(fwd, strafe) in &dirs {
                            for v in start_vectors {
                                if loop_slow == 1 && !v.is_zero_point_zero_three && config.force_slow_movement {
                                    continue;
                                }
                                let inp = ModernInputTransformer::transform_inputs_to_vector(
                                    strafe,
                                    0.0,
                                    fwd,
                                    slow_flag,
                                    ps.sneaking_speed_multiplier,
                                    use_flag,
                                    in_vehicle,
                                );
                                let move_vec = ModernInputTransformer::movement_result_from_input(
                                    inp, speed, ps.yaw, &ps.trig,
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
        let mut mults = Vec::new();
        if ps.should_simulate_stuck_speed {
            if ps.min_stuck_speed_multiplier_mask == 0 || !config.force_stuck_speed {
                mults.push(StuckSpeed::NONE);
            }
            for s in StuckSpeed::all_non_none() {
                if (ps.stuck_speed_multiplier_mask & s.index) != 0 {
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
        inv: &CompensatedInventory,
        config: &GrimConfig,
        likely_exp: Option<&VelocityData>,
        first_bread_exp: Option<&VelocityData>,
    ) {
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
            && !Collisions::is_empty(
                world,
                ps.bounding_box.expand(0.4, 0.0, 0.4),
                ps.last_x,
                ps.last_y,
                ps.last_z,
                ps.is_sneaking,
                false,
                ps.fall_distance,
                entities.self_entity.riding.is_some(),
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

        // Climbable 0.03 possibility (`PredictionEngine.java:271-278`):
        // lets players pause/resume climbing on a ladder/vine/scaffolding without falsing Simulation.
        if ps.point_three.is_near_climbable {
            let mut hacky_climb = Vec3d::new(0.0, 0.2, 0.0);
            let ctrl = entities.entity_in_control();
            let lev = ctrl.potion_amplifier(effect_ids::LEVITATION);
            let sf = ctrl.has_potion(effect_ids::SLOW_FALLING);
            let air_mod = ctrl.attributes.air_drag_modifier.get() as f32;
            Self::static_normal_end_of_tick(ps, &mut hacky_climb, 0.2, lev, sf, air_mod);
            pt3.push(VectorData::new(hacky_climb, VectorType::ZeroPointZeroThree));
        }

        // Jumps and explosions from a 0.03 / stopped tick (`PredictionEngine.java:281-288`)
        Self::add_jumps(kind, &mut pt3, ps, world, entities, packet_state);
        Self::add_explosions(&mut pt3, likely_exp, first_bread_exp);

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
        levitation_amp: Option<i32>,
        has_slow_falling: bool,
        air_drag_mod: f32,
    ) {
        let mut adjusted_y = vec.y;
        if let Some(amp) = levitation_amp {
            adjusted_y += (0.05 * f64::from(amp + 1) - vec.y) * 0.2;
            ps.fall_distance = 0.0;
        } else if ps.has_gravity {
            let g = BlockProperties::effective_gravity(falling_y, ps.gravity, has_slow_falling);
            adjusted_y -= g;
        }
        let drag_y = f64::from(BlockProperties::modified_air_drag(0.98_f32, air_drag_mod));
        vec.x *= f64::from(ps.friction);
        vec.y = adjusted_y * drag_y;
        vec.z *= f64::from(ps.friction);
    }

    #[must_use]
    pub fn handle_starting_velocity_uncertainty(
        ps: &mut PhysicsState,
        data: &VectorData,
        target: Vec3d,
        entities: &CompensatedEntities,
    ) -> Vec3d {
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
        if ps.point_three.is_certainly_stuck_vertically()
            && !ps.last_on_ground
            && !ps.on_ground_uncertain
            && !ps.last_packet_was_ground_packet
        {
            add_v = 0.0;
        }

        let mut min_v = Vec3d::new(
            data.vector.x + ps.uncertainty.x_negative_uncertainty - add_h - avg_coll * 0.08,
            data.vector.y - bonus_y + ps.uncertainty.y_negative_uncertainty - add_v,
            data.vector.z + ps.uncertainty.z_negative_uncertainty - add_h - avg_coll * 0.08,
        );
        let mut max_v = Vec3d::new(
            data.vector.x + ps.uncertainty.x_positive_uncertainty + add_h + avg_coll * 0.08,
            data.vector.y + bonus_y + ps.uncertainty.y_positive_uncertainty + add_v,
            data.vector.z + ps.uncertainty.z_positive_uncertainty + add_h + avg_coll * 0.08,
        );

        let mut pt3 = ps.point_three.clone();
        let grav_off = pt3.additional_vertical_uncertainty(data, ps, entities);
        ps.point_three = pt3;
        if grav_off > 0.0 {
            max_v.y += grav_off;
        } else {
            min_v.y += grav_off;
        }
        min_v.y -= ps.point_three.vertical_fluid_uncertainty(data);
        let bub = ps.point_three.vertical_bubble_uncertainty(data);
        min_v.y -= bub;
        max_v.y += bub;
        if !ps.point_three.can_predict_next_vertical_movement() {
            min_v.y -= entities.self_entity.attributes.gravity.get();
        }
        if ps.uncertainty.influenced_by_bouncy_block()
            && ps.uncertainty.this_tick_slime_block_uncertainty != 0.0
            && !data.is_jump
        {
            max_v.y = max_v.y.max(ps.uncertainty.this_tick_slime_block_uncertainty);
            min_v.y = min_v.y.min(0.0);
        }
        if data.is_zero_point_zero_three && data.is_swim_hop {
            min_v.y -= 0.06;
        }
        min_v.x += ps.sneaking_estimator.hidden_min_x;
        max_v.x += ps.sneaking_estimator.hidden_max_x;
        min_v.z += ps.sneaking_estimator.hidden_min_z;
        max_v.z += ps.sneaking_estimator.hidden_max_z;
        if px != 0.0 {
            min_v.x = (min_v.x - px).min(px);
            max_v.x = (max_v.x + px).max(px);
        }
        if py != 0.0 {
            min_v.y = (min_v.y - py).min(py);
            max_v.y = (max_v.y + py).max(py);
        }
        if pz != 0.0 {
            min_v.z = (min_v.z - pz).min(pz);
            max_v.z = (max_v.z + pz).max(pz);
        }

        Aabb::new(min_v.x, min_v.y, min_v.z, max_v.x, max_v.y, max_v.z).cut_vector(target)
    }

    #[allow(clippy::too_many_arguments)]
    fn do_predictions(
        candidates: &mut [VectorData],
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        packet_state: &PacketStateData,
        disallow_stepping: bool,
        on_kb_analysis: &mut impl FnMut(f64, bool),
        on_exp_analysis: &mut impl FnMut(f64, bool),
        on_noslow_analysis: &mut impl FnMut(f64),
    ) -> (Vec3d, bool) {
        let in_vehicle = entities.self_entity.riding.is_some();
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

        let orig_bb = ps.bounding_box;
        let pt3_bb = Aabb::from_pos_size(ps.last_x, ps.last_y, ps.last_z, 0.6, 0.6);
        let step_h = ps.max_up_step(entities);
        let mut best_input = f64::MAX;
        let mut best_vel = VectorData::new(Vec3d::ZERO, VectorType::Normal);
        let mut best_before = Vec3d::ZERO;
        let mut best_real_before = Vec3d::ZERO;
        let mut best_stepped = false;
        ps.skipped_tick_in_actual_movement = false;

        for cand in candidates.iter() {
            let real_primary = Self::handle_starting_velocity_uncertainty(ps, cand, actual, entities);
            let test_bb = if cand.is_zero_point_zero_three {
                pt3_bb
            } else {
                orig_bb
            };
            // Seeking wall collisions with +-COLLISION_EPSILON
            let sx = real_primary.x.signum();
            let sz = real_primary.z.signum();
            let sy = if in_vehicle && cand.is_knockback && cand.vector.y == 0.0 {
                0.0
            } else if in_vehicle {
                real_primary.y.signum()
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
            let (mut out_vec, stepped) = Collisions::collide(
                world,
                test_bb,
                Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                actual,
                test_vec,
                cand.vector.y,
                step_h,
                ps.last_on_ground,
                cand.is_zero_point_zero_three,
                ps.is_sneaking,
                false,
                ps.fall_distance,
                in_vehicle,
                disallow_stepping,
            );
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
            if cand.is_knockback {
                on_kb_analysis(reduced, cand.is_first_bread_kb);
            }
            if cand.is_explosion {
                on_exp_analysis(reduced, cand.is_first_bread_explosion);
            }
            if packet_state.is_slowed_by_using_item() && !cand.is_flip_item {
                on_noslow_analysis(reduced);
            }

            if acc < best_input {
                let mut picked = cand.return_new_modified(out_vec, VectorType::BestVelPicked);
                picked.pre_uncertainty = Some(Box::new(cand.clone()));
                best_vel = picked;
                best_before = primary;
                best_real_before = real_primary;
                best_stepped = stepped;
                if ps.would_collision_result_flag_ground_spoof(primary.y, out_vec.y, in_vehicle, entities.self_entity.is_dead) {
                    acc += 0.0001 * 0.0001;
                }
                best_input = acc;
            }
            if best_input < 1.0E-5 * 1.0E-5 {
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
        (best_before, best_stepped)
    }

    #[must_use]
    pub fn can_swim_hop(ps: &PhysicsState, world: &CompensatedWorld, entities: &CompensatedEntities) -> bool {
        if entities.riding_entity().is_some_and(|r| r.kind == EntityKind::Boat) {
            return false;
        }
        if entities.self_entity.riding.is_none() && !ps.is_jumping && !ps.is_swimming {
            return false;
        }
        let old_bb = Aabb::from_pos_size(ps.last_x, ps.last_y, ps.last_z, 0.6, 1.8).expand_uniform(0.1);
        if !world.contains_liquid(old_bb) {
            return false;
        }
        let new_bb = Aabb::from_pos_size(ps.x, ps.y, ps.z, 0.6, 1.8).expand(0.5, 0.03, 0.5);
        ps.uncertainty.last_hard_colliding_lerping_entity.has_occurred_since(3)
            || !Collisions::is_empty(world, new_bb, ps.last_x, ps.last_y, ps.last_z, false, false, 0.0, entities.self_entity.riding.is_some())
    }
}
