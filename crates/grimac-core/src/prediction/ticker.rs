//! `MovementTicker` base + player and all rideable subclasses
//! (`Horse`, `Camel`, `HappyGhast`, `Nautilus`, `Pig`, `Strider`).

use pumpkin_util::version::JavaMinecraftVersion;

use crate::collisions::{
    BlockProperties, Collisions, effect_ids, fluid_falling_adjusted_movement,
};
use crate::config::GrimConfig;
use crate::data::{Movement, PacketStateData, StuckSpeed, VehicleData, VelocityData};
use crate::entities::{CompensatedEntities, CompensatedFireworks, CompensatedInventory, EntityKind};
use crate::math::{Aabb, GrimMath, Vec3d};
use crate::world::CompensatedWorld;

use super::engines::{EngineKind, PredictionEngine};
use super::{ModernInputTransformer, PhysicsState};

pub struct MovementTicker;

impl MovementTicker {
    #[allow(clippy::too_many_arguments)]
    pub fn run_player_tick(
        ps: &mut PhysicsState,
        world: &mut CompensatedWorld,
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
    ) {
        Self::handle_entity_collisions(ps, entities);
        let old_y = ps.client_velocity.y;
        let old_y_jump = old_y + f64::from(ps.fly_speed * 3.0_f32);

        Self::living_entity_travel(
            ps,
            world,
            entities,
            packet_state,
            vehicle_data,
            fireworks,
            inv,
            config,
            None,
            likely_kb,
            first_bread_kb,
            likely_exp,
            first_bread_exp,
            kb_offset_to_flag,
            exp_offset_to_flag,
            disallow_stepping,
            on_kb_analysis,
            on_exp_analysis,
            on_noslow_analysis,
        );

        if ps.is_flying && entities.self_entity.riding.is_none() {
            let act_y = ps.actual_movement.y;
            if ps.predicted_velocity.is_knockback
                || ps.predicted_velocity.is_trident
                || ps.uncertainty.y_positive_uncertainty != 0.0
                || ps.uncertainty.y_negative_uncertainty != 0.0
                || ps.is_gliding
            {
                ps.client_velocity.y = act_y * 0.6;
            } else if (old_y - act_y).abs() < (old_y_jump - act_y) {
                ps.client_velocity.y = old_y * 0.6;
            } else {
                ps.client_velocity.y = old_y_jump * 0.6;
            }
        }
        ps.uncertainty.zero_axis_uncertainties();
        if ps.uncertainty.last_teleport_ticks.has_occurred_since(0) {
            ps.uncertainty.y_negative_uncertainty -= 0.02;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run_vehicle_tick(
        ps: &mut PhysicsState,
        world: &mut CompensatedWorld,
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
    ) {
        let Some(riding) = entities.riding_entity() else {
            return;
        };
        let kind = riding.kind;
        if kind == EntityKind::Boat {
            let (before, stepped) = PredictionEngine::guess_best_movement(
                EngineKind::Boat,
                0.1_f32,
                ps,
                world,
                entities,
                packet_state,
                vehicle_data,
                fireworks,
                inv,
                config,
                likely_kb,
                first_bread_kb,
                likely_exp,
                first_bread_exp,
                kb_offset_to_flag,
                exp_offset_to_flag,
                disallow_stepping,
                on_kb_analysis,
                on_exp_analysis,
                on_noslow_analysis,
            );
            Self::move_entity(ps, world, entities, inv, before, ps.predicted_velocity.vector, stepped);
            Self::apply_end_of_tick_blocks(ps, world, entities);
            return;
        }

        let input = match kind {
            EntityKind::Horse => {
                let h = vehicle_data.vehicle_horizontal * 0.5_f32;
                let f = if vehicle_data.vehicle_forward <= 0.0 {
                    vehicle_data.vehicle_forward * 0.25_f32
                } else {
                    vehicle_data.vehicle_forward
                };
                ps.speed = riding.attributes.movement_speed.get();
                Vec3d::new(f64::from(h), 0.0, f64::from(f))
            }
            EntityKind::Camel => {
                let h = vehicle_data.vehicle_horizontal * 0.5_f32;
                let f = if vehicle_data.vehicle_forward <= 0.0 {
                    vehicle_data.vehicle_forward * 0.25_f32
                } else {
                    vehicle_data.vehicle_forward
                };
                let extra = if vehicle_data.camel_sprinting_state != crate::data::SprintingState::Stopped
                    && riding.dash_cooldown <= 0
                    && !riding.is_dashing
                {
                    0.1
                } else {
                    0.0
                };
                ps.speed = riding.attributes.movement_speed.get() + extra;
                Vec3d::new(f64::from(h), 0.0, f64::from(f))
            }
            EntityKind::Pig => {
                let mut f = riding.attributes.movement_speed.get() as f32 * 0.225_f32;
                if riding.boost_time_max > 0 && riding.current_boost_time < riding.boost_time_max {
                    f += f * 1.15_f32 * ps.trig.sin(riding.current_boost_time as f32 / riding.boost_time_max as f32 * std::f32::consts::PI);
                }
                ps.speed = f64::from(f);
                Vec3d::new(0.0, 0.0, 1.0)
            }
            EntityKind::Strider => {
                let cold = 0.35_f32;
                let mut f = riding.attributes.movement_speed.get() as f32
                    * if riding.is_shaking { cold } else { 0.55_f32 };
                if riding.boost_time_max > 0 && riding.current_boost_time < riding.boost_time_max {
                    f += f * 1.15_f32 * ps.trig.sin(riding.current_boost_time as f32 / riding.boost_time_max as f32 * std::f32::consts::PI);
                }
                ps.speed = f64::from(f);
                Vec3d::new(0.0, 0.0, 1.0)
            }
            EntityKind::HappyGhast => {
                ps.speed = riding.attributes.flying_speed.get() * 5.0 / 3.0;
                let mut fwd = 0.0_f32;
                let mut up = if ps.last_jumping { 0.5_f32 } else { 0.0_f32 };
                if vehicle_data.vehicle_forward != 0.0 {
                    let xr = GrimMath::radians(ps.pitch * 2.0);
                    fwd = xr.cos();
                    up = -xr.sin();
                    if vehicle_data.vehicle_forward < 0.0 {
                        fwd *= -0.5;
                        up *= -0.5;
                    }
                }
                let mult = 3.9 * riding.attributes.flying_speed.get();
                Vec3d::new(
                    f64::from(vehicle_data.vehicle_horizontal) * mult,
                    f64::from(up) * mult,
                    f64::from(fwd) * mult,
                )
            }
            EntityKind::Nautilus => {
                ps.speed = (if ps.was_touching_water { 0.0325 } else { 0.02 })
                    * riding.attributes.movement_speed.get();
                let mut fwd = 0.0_f32;
                let mut up = 0.0_f32;
                if vehicle_data.vehicle_forward != 0.0 {
                    let xr = GrimMath::radians(ps.pitch * 2.0);
                    fwd = xr.cos();
                    up = -xr.sin();
                    if vehicle_data.vehicle_forward < 0.0 {
                        fwd *= -0.5;
                        up *= -0.5;
                    }
                }
                Vec3d::new(
                    f64::from(vehicle_data.vehicle_horizontal),
                    f64::from(up),
                    f64::from(fwd),
                )
            }
            _ => Vec3d::ZERO,
        };

        Self::living_entity_travel(
            ps,
            world,
            entities,
            packet_state,
            vehicle_data,
            fireworks,
            inv,
            config,
            Some((kind, input)),
            likely_kb,
            first_bread_kb,
            likely_exp,
            first_bread_exp,
            kb_offset_to_flag,
            exp_offset_to_flag,
            disallow_stepping,
            on_kb_analysis,
            on_exp_analysis,
            on_noslow_analysis,
        );

        // Strider lava float
        if kind == EntityKind::Strider && ps.was_touching_lava {
            let above_lava = world.get_lava_fluid_level_at(
                GrimMath::floor(ps.x),
                GrimMath::floor(ps.y + 1.0),
                GrimMath::floor(ps.z),
            );
            if ps.y > ps.y.floor() + 0.5 - 1.0E-5_f32 as f64 && above_lava == 0.0 {
                ps.on_ground = true;
            } else {
                ps.client_velocity = ps.client_velocity * 0.5;
                ps.client_velocity.y += 0.05;
            }
        }
        ps.uncertainty.zero_axis_uncertainties();
    }

    fn handle_entity_collisions(ps: &mut PhysicsState, entities: &CompensatedEntities) {
        let mut riptide_count = 0_i32;
        let mut push_count = 0_i32;
        let bb = Aabb::from_pos_size(ps.last_x, ps.last_y, ps.last_z, 0.6, 1.8)
            .encompass(Aabb::from_pos_size(ps.x, ps.y, ps.z, 0.6, 1.8).expand_uniform(ps.movement_threshold()))
            .expand_uniform(0.2);
        for e in entities.entity_map.values() {
            if e.possible_collision_boxes().is_collided(bb) {
                riptide_count += 1;
                if e.is_pushable() {
                    push_count += 1;
                }
            }
        }
        if ps.is_gliding && push_count > 0 {
            ps.uncertainty.y_negative_uncertainty -= 0.05;
            ps.uncertainty.y_positive_uncertainty += 0.05;
        }
        if ps.uncertainty.riptide_entities.len() >= 3 {
            ps.uncertainty.riptide_entities.pop_front();
        }
        if ps.uncertainty.colliding_entities.len() >= 3 {
            ps.uncertainty.colliding_entities.pop_front();
        }
        ps.uncertainty.riptide_entities.push_back(riptide_count);
        ps.uncertainty.colliding_entities.push_back(push_count);
    }

    #[allow(clippy::too_many_arguments)]
    fn living_entity_travel(
        ps: &mut PhysicsState,
        world: &mut CompensatedWorld,
        entities: &CompensatedEntities,
        packet_state: &mut PacketStateData,
        vehicle_data: &mut VehicleData,
        fireworks: &CompensatedFireworks,
        inv: &CompensatedInventory,
        config: &GrimConfig,
        vehicle: Option<(EntityKind, Vec3d)>,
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
    ) {
        let ctrl = entities.entity_in_control();
        let base_g = ctrl.attributes.gravity.get();
        let is_falling = ps.actual_movement.y <= 0.0;
        let has_slow_falling = ctrl.has_potion(effect_ids::SLOW_FALLING);
        let has_levitation = ctrl.potion_amplifier(effect_ids::LEVITATION);
        let has_dolphins = ctrl.has_potion(effect_ids::DOLPHINS_GRACE);
        let air_drag_mod = ctrl.attributes.air_drag_modifier.get() as f32;
        let friction_mod = ctrl.attributes.friction_modifier.get() as f32;
        let g = BlockProperties::effective_gravity(if is_falling { 0.0 } else { 1.0 }, base_g, has_slow_falling);
        if is_falling && has_slow_falling {
            ps.fall_distance = 0.0;
        }
        ps.gravity = g;

        let can_stand_lava = vehicle.is_some_and(|(k, _)| k == EntityKind::Strider);
        let lava_level = if can_stand_lava {
            world.get_lava_fluid_level_at(
                GrimMath::floor(ps.last_x),
                GrimMath::floor(ps.last_y),
                GrimMath::floor(ps.last_z),
            )
        } else {
            0.0
        };

        let in_vehicle = vehicle.is_some();

        // Branch A: Water
        if ps.was_touching_water && !ps.is_flying {
            let mut swim_friction = if ps.is_sprinting { 0.9_f32 } else { 0.8_f32 };
            let mut swim_speed = 0.02_f32;
            let mut ds = ps.depth_strider_level;
            if !ps.last_on_ground {
                ds *= 0.5_f32;
            }
            if ds > 0.0_f32 {
                swim_friction += (0.546_000_06_f32 - swim_friction) * ds;
                swim_speed += (ps.speed as f32 - swim_speed) * ds;
            }
            if has_dolphins {
                swim_friction = 0.96_f32;
            }
            ps.friction = swim_friction;
            let engine = match vehicle {
                Some((EntityKind::HappyGhast, inp)) => EngineKind::HappyGhast { input: inp, drag: 0.8 },
                Some((EntityKind::Nautilus, inp)) => EngineKind::NautilusWater { input: inp, drag: 0.9 },
                Some((_, inp)) => EngineKind::RideableWater { input: inp, swim_friction },
                None => EngineKind::Water { swim_friction },
            };
            let (before, stepped) = PredictionEngine::guess_best_movement(
                engine,
                swim_speed,
                ps,
                world,
                entities,
                packet_state,
                vehicle_data,
                fireworks,
                inv,
                config,
                likely_kb,
                first_bread_kb,
                likely_exp,
                first_bread_exp,
                kb_offset_to_flag,
                exp_offset_to_flag,
                disallow_stepping,
                on_kb_analysis,
                on_exp_analysis,
                on_noslow_analysis,
            );
            Self::move_entity(ps, world, entities, inv, before, ps.predicted_velocity.vector, stepped);
            ps.last_was_climbing = 0.0;
            ps.can_swim_hop = PredictionEngine::can_swim_hop(ps, world, entities, inv);
            ps.client_velocity = ps.client_velocity.mul_components(
                f64::from(swim_friction),
                0.8_f32 as f64,
                f64::from(swim_friction),
            );
            ps.client_velocity = fluid_falling_adjusted_movement(g, is_falling, ps.client_velocity, ps.has_gravity, ps.is_sprinting);
            ps.is_climbing = Collisions::on_climbable_versioned(world, ps.x, ps.y, ps.z, ps.is_gliding, ps.client_version);
            if ps.is_climbing || ps.point_three.is_near_climbable {
                ps.last_was_climbing = fluid_falling_adjusted_movement(
                    g,
                    is_falling,
                    ps.client_velocity.with_y(0.2 * (0.8_f32 as f64)),
                    ps.has_gravity,
                    ps.is_sprinting,
                )
                .y;
            }
        }
        // Branch B: Lava
        else if ps.was_touching_lava && !ps.is_flying && !(lava_level > 0.0 && can_stand_lava) {
            ps.can_float_while_ridden = false;
            ps.friction = 0.5_f32;
            let engine = match vehicle {
                Some((EntityKind::HappyGhast, inp)) => EngineKind::HappyGhast { input: inp, drag: 0.5 },
                Some((_, inp)) => EngineKind::RideableLava { input: inp },
                None => EngineKind::Lava,
            };
            let (before, stepped) = PredictionEngine::guess_best_movement(
                engine,
                0.02_f32,
                ps,
                world,
                entities,
                packet_state,
                vehicle_data,
                fireworks,
                inv,
                config,
                likely_kb,
                first_bread_kb,
                likely_exp,
                first_bread_exp,
                kb_offset_to_flag,
                exp_offset_to_flag,
                disallow_stepping,
                on_kb_analysis,
                on_exp_analysis,
                on_noslow_analysis,
            );
            Self::move_entity(ps, world, entities, inv, before, ps.predicted_velocity.vector, stepped);
            ps.last_was_climbing = 0.0;
            ps.can_swim_hop = PredictionEngine::can_swim_hop(ps, world, entities, inv);
            if ps.fluid_height_lava <= 0.4 {
                ps.client_velocity = ps.client_velocity.mul_components(0.5, 0.800_000_011_920_929, 0.5);
                ps.client_velocity = fluid_falling_adjusted_movement(g, is_falling, ps.client_velocity, ps.has_gravity, ps.is_sprinting);
            } else {
                ps.client_velocity *= 0.5;
            }
            if ps.has_gravity {
                ps.client_velocity.y += -g / 4.0;
            }
        }
        // Branch C: Elytra gliding
        else if ps.is_gliding {
            ps.can_float_while_ridden = false;
            if Collisions::on_climbable_versioned(world, ps.last_x, ps.last_y, ps.last_z, ps.is_gliding, ps.client_version) {
                let on_pos = BlockProperties::get_on_pos(
                    Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                    ps.main_supporting_block,
                    world,
                    0.500_001_f32,
                );
                let bf = BlockProperties::material_friction(world.get_block_pos(on_pos));
                let air_drag = BlockProperties::modified_air_drag(0.91_f32, air_drag_mod);
                ps.friction = if ps.last_on_ground {
                    BlockProperties::modified_friction(bf, friction_mod) * air_drag
                } else {
                    air_drag
                };
                let speed = BlockProperties::friction_influenced_speed(bf, ps.speed, ps.last_on_ground, false, false, ps.fly_speed, ps.is_sprinting, friction_mod);
                let (before, stepped) = PredictionEngine::guess_best_movement(
                    EngineKind::Normal, speed, ps, world, entities, packet_state, vehicle_data, fireworks, inv, config,
                    likely_kb, first_bread_kb, likely_exp, first_bread_exp, kb_offset_to_flag, exp_offset_to_flag, disallow_stepping,
                    on_kb_analysis, on_exp_analysis, on_noslow_analysis,
                );
                Self::move_entity(ps, world, entities, inv, before, ps.predicted_velocity.vector, stepped);
                ps.last_was_climbing = 0.0;
                ps.is_gliding = false;
                ps.point_three.is_gliding = true;
                ps.can_swim_hop = PredictionEngine::can_swim_hop(ps, world, entities, inv);
                ps.is_climbing = Collisions::on_climbable_versioned(world, ps.x, ps.y, ps.z, false, ps.client_version);
                let pre_end_y = ps.client_velocity.y;
                if ps.point_three.is_near_climbable || ps.is_climbing {
                    let mut lv = ps.client_velocity.with_y(0.2);
                    PredictionEngine::static_normal_end_of_tick(ps, &mut lv, pre_end_y, base_g, has_levitation, has_slow_falling, air_drag_mod);
                    ps.last_was_climbing = lv.y;
                }
                let mut next_vel = ps.client_velocity;
                PredictionEngine::static_normal_end_of_tick(ps, &mut next_vel, pre_end_y, base_g, has_levitation, has_slow_falling, air_drag_mod);
                ps.client_velocity = next_vel;
            } else {
                ps.friction = 0.99_f32;
                if ps.client_velocity.y > -0.5 {
                    ps.fall_distance = 1.0;
                }
                let (before, stepped) = PredictionEngine::guess_best_movement(
                    EngineKind::Elytra, 0.0, ps, world, entities, packet_state, vehicle_data, fireworks, inv, config,
                    likely_kb, first_bread_kb, likely_exp, first_bread_exp, kb_offset_to_flag, exp_offset_to_flag, disallow_stepping,
                    on_kb_analysis, on_exp_analysis, on_noslow_analysis,
                );
                Self::move_entity(ps, world, entities, inv, before, ps.predicted_velocity.vector, stepped);
                ps.last_was_climbing = 0.0;
                ps.can_swim_hop = PredictionEngine::can_swim_hop(ps, world, entities, inv);
            }
        }
        // Branch D: Normal ground/air
        else {
            ps.can_float_while_ridden = false;
            let on_pos = BlockProperties::get_on_pos(
                Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                ps.main_supporting_block,
                world,
                0.500_001_f32,
            );
            let bf = BlockProperties::material_friction(world.get_block_pos(on_pos));
            let air_drag = BlockProperties::modified_air_drag(0.91_f32, air_drag_mod);
            ps.friction = if ps.last_on_ground {
                BlockProperties::modified_friction(bf, friction_mod) * air_drag
            } else {
                air_drag
            };
            let speed = BlockProperties::friction_influenced_speed(bf, ps.speed, ps.last_on_ground, in_vehicle, ps.is_flying, ps.fly_speed, ps.is_sprinting, friction_mod);
            let engine = match vehicle {
                Some((EntityKind::HappyGhast, inp)) => EngineKind::HappyGhast { input: inp, drag: 0.91 },
                Some((_, inp)) => EngineKind::RideableNormal { input: inp },
                None => EngineKind::Normal,
            };
            let (before, stepped) = PredictionEngine::guess_best_movement(
                engine, speed, ps, world, entities, packet_state, vehicle_data, fireworks, inv, config,
                likely_kb, first_bread_kb, likely_exp, first_bread_exp, kb_offset_to_flag, exp_offset_to_flag, disallow_stepping,
                on_kb_analysis, on_exp_analysis, on_noslow_analysis,
            );
            Self::move_entity(ps, world, entities, inv, before, ps.predicted_velocity.vector, stepped);

            ps.last_was_climbing = 0.0;
            ps.can_swim_hop = PredictionEngine::can_swim_hop(ps, world, entities, inv);
            let walking_on_powder_snow = !in_vehicle
                && world
                    .get_block(
                        GrimMath::floor(ps.x),
                        GrimMath::floor(ps.y),
                        GrimMath::floor(ps.z),
                    )
                    .name
                    == "powder_snow"
                && inv.boots().item_id == pumpkin_data::item::Item::LEATHER_BOOTS.id;
            ps.is_climbing = Collisions::on_climbable_versioned(world, ps.x, ps.y, ps.z, ps.is_gliding, ps.client_version);
            let pre_end_y = ps.client_velocity.y;
            if ps.point_three.is_near_climbable || ps.is_climbing || walking_on_powder_snow {
                let mut lv = ps.client_velocity.with_y(0.2);
                PredictionEngine::static_normal_end_of_tick(ps, &mut lv, pre_end_y, base_g, has_levitation, has_slow_falling, air_drag_mod);
                ps.last_was_climbing = lv.y;
            }
            let mut next_vel = ps.client_velocity;
            PredictionEngine::static_normal_end_of_tick(ps, &mut next_vel, pre_end_y, base_g, has_levitation, has_slow_falling, air_drag_mod);
            ps.client_velocity = next_vel;
        }

        // Post-travel block effects (1.21.2+ / 26.4.1)
        Self::apply_end_of_tick_blocks(ps, world, entities);
    }

    fn move_entity(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        inv: &CompensatedInventory,
        input_vel: Vec3d,
        mut collide: Vec3d,
        stepped: bool,
    ) {
        if ps.stuck_speed_multiplier.x < 0.99 {
            ps.client_velocity = Vec3d::ZERO;
        }
        let delta = ps.client_velocity;
        let in_vehicle = entities.self_entity.riding.is_some();
        let wearing_boots = ps.wearing_leather_boots(inv, in_vehicle);
        let x_axis = !GrimMath::equal(input_vel.x, collide.x);
        let z_axis = !GrimMath::equal(input_vel.z, collide.z);
        ps.horizontal_collision = x_axis || z_axis;
        ps.soft_horizontal_collision = ps.horizontal_collision && Self::is_horizontal_collision_soft(ps, collide);
        ps.vertical_collision = input_vel.y != collide.y;
        ps.uncertainty.is_step_movement |= stepped;

        let mut calc_ground = ps.vertical_collision && input_vel.y < 0.0;
        if input_vel.y == -crate::math::COLLISION_EPSILON
            && collide.y > -crate::math::COLLISION_EPSILON
            && collide.y <= 0.0
            && !in_vehicle
        {
            calc_ground = ps.on_ground;
        }
        ps.client_claims_last_on_ground = ps.on_ground;
        if in_vehicle && ps.client_controlled_vertical_collision && stepped && (input_vel.y <= 0.0 || ps.predicted_velocity.is_swim_hop) {
            calc_ground = true;
        }
        if in_vehicle || !ps.exempt_on_ground(in_vehicle, entities.self_entity.is_dead) {
            ps.on_ground = calc_ground;
        }

        let scale = entities.self_entity.attributes.scale.get() as f32;
        ps.bounding_box = Aabb::from_pos_size(ps.x, ps.y, ps.z, ps.pose.width() * scale, ps.pose.height() * scale);
        if ps.on_ground {
            ps.fall_distance = 0.0;
        } else if collide.y < 0.0 {
            ps.fall_distance -= collide.y;
        }

        let ctrl = entities.entity_in_control();
        let entity_bounciness = if ps.is_sneaking || !ctrl.is_living || ps.client_version < JavaMinecraftVersion::V_26_2 {
            0.0_f32
        } else {
            ctrl.attributes.bounciness.get() as f32
        };
        if x_axis {
            ps.client_velocity.x = BlockProperties::velocity_after_horizontal_collision(ps.client_velocity.x, entity_bounciness);
        }
        if z_axis {
            ps.client_velocity.z = BlockProperties::velocity_after_horizontal_collision(ps.client_velocity.z, entity_bounciness);
        }

        ps.main_supporting_block = Collisions::find_main_supporting_block_ex(
            world,
            ps.bounding_box,
            Vec3d::new(ps.x, ps.y, ps.z),
            Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
            ps.on_ground,
            ps.is_sneaking,
            wearing_boots,
            ps.fall_distance,
            in_vehicle,
            ps.client_version,
            ps.main_supporting_block,
            Some(collide),
        );
        let on_pos = BlockProperties::get_on_pos(
            Vec3d::new(ps.x, ps.y, ps.z),
            ps.main_supporting_block,
            world,
            0.2_f32,
        );
        let on_block = world.get_block_pos(on_pos);
        if ps.vertical_collision {
            let mut block_rest = BlockProperties::bounce_restitution_versioned(on_block, ps.client_version);
            if entities.riding_entity().is_some_and(|r| !r.is_living) {
                block_rest *= 0.8_f32;
            }
            let suppresses = BlockProperties::suppresses_bounce(on_block, ps.client_version);
            let effective_entity_bounce = if suppresses { 0.0_f32 } else { entity_bounciness };
            let rest = if ps.is_sneaking {
                0.0_f32
            } else {
                block_rest.max(effective_entity_bounce)
            };

            if rest > 0.0_f32 {
                let mut cur_y = ps.client_velocity.y;
                if let Some(ref pre) = ps.predicted_velocity.pre_uncertainty
                    && pre.vector.y < cur_y
                {
                    cur_y = pre.vector.y;
                }
                if cur_y < 0.0 {
                    let eff_g = BlockProperties::effective_gravity(
                        cur_y,
                        ctrl.attributes.gravity.get(),
                        ctrl.has_potion(effect_ids::SLOW_FALLING),
                    );
                    let air_mod = ctrl.attributes.air_drag_modifier.get() as f32;
                    ps.client_velocity.y = BlockProperties::velocity_after_vertical_collision_versioned(
                        cur_y,
                        collide.y,
                        rest,
                        eff_g,
                        air_mod,
                        ps.client_version,
                    );
                } else if ps.client_version >= JavaMinecraftVersion::V_26_2 && effective_entity_bounce > 0.0_f32 {
                    ps.client_velocity.y = -cur_y * f64::from(effective_entity_bounce);
                } else if ps.client_version >= JavaMinecraftVersion::V_26_2 {
                    ps.client_velocity.y = 0.0;
                }
            } else {
                ps.client_velocity.y = 0.0;
            }
        }

        if collide.length_sq() <= 1.0E-7 && input_vel.length_sq() - collide.length_sq() >= 1.0E-7 {
            collide = Vec3d::ZERO;
        } else {
            ps.add_movement_this_tick(Movement {
                from: Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                to: Vec3d::new(ps.x, ps.y, ps.z),
                axis_dependent_original_movement: Some(delta),
            });
        }
        // CRITICAL FIX (`MovementTicker.java:234`): preserve ALL lineage flags on `predicted_velocity`!
        let vtype = ps.predicted_velocity.vector_type;
        ps.predicted_velocity = ps.predicted_velocity.return_new_modified(collide, vtype);
        let mov_eff = entities.self_entity.attributes.movement_efficiency.get() as f32;
        let factor = BlockProperties::get_block_speed_factor(
            Vec3d::new(ps.x, ps.y, ps.z),
            ps.main_supporting_block,
            world,
            ps.is_gliding,
            ps.is_flying,
            mov_eff,
        );
        ps.client_velocity.x *= f64::from(factor);
        ps.client_velocity.z *= f64::from(factor);
    }

    fn is_horizontal_collision_soft(ps: &PhysicsState, collide: Vec3d) -> bool {
        let h_sq = collide.horiz_length_sq();
        if h_sq < 1.0E-5_f32 as f64 {
            return false;
        }
        let Some(inp) = ps.predicted_velocity.input else {
            return false;
        };
        let rad = GrimMath::radians(ps.yaw);
        let sin = f64::from(ps.trig.sin(rad));
        let cos = f64::from(ps.trig.cos(rad));
        let g = inp.x * cos - inp.z * sin;
        let h = inp.z * cos + inp.x * sin;
        let i = g * g + h * h;
        if i < 1.0E-5_f32 as f64 {
            return false;
        }
        let dot = g * collide.x + h * collide.z;
        let angle = (dot / (i * h_sq).sqrt()).clamp(-1.0, 1.0).acos();
        angle < f64::from(0.139_626_34_f32)
    }

    fn apply_end_of_tick_blocks(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
    ) {
        ps.reset_stuck_speed();
        ps.final_movements_this_tick.clear();
        ps.final_movements_this_tick.extend_from_slice(&ps.movement_this_tick);
        ps.movement_this_tick.clear();
        let curr = Vec3d::new(ps.x, ps.y, ps.z);
        if ps.final_movements_this_tick.is_empty() {
            ps.final_movements_this_tick.push(Movement {
                from: Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                to: curr,
                axis_dependent_original_movement: None,
            });
        } else if let Some(last_mv) = ps.final_movements_this_tick.last()
            && last_mv.to.distance_sq(curr) > f64::from(9.999_999_4E-11_f32)
        {
            let from = last_mv.to;
            ps.final_movements_this_tick.push(Movement {
                from,
                to: curr,
                axis_dependent_original_movement: None,
            });
        }

        ps.touched_water_while_moving = false;
        let is_boat = entities.riding_entity().is_some_and(|r| r.kind == EntityKind::Boat);
        let is_living = entities.riding_entity().is_none_or(|r| r.is_living);
        let has_weaving = entities.self_entity.has_potion(effect_ids::WEAVING);
        let scale = entities.self_entity.attributes.scale.get() as f32;
        Collisions::apply_block_effects_v1_21_10_ex(
            world,
            &ps.final_movements_this_tick,
            ps.pose.width() * scale,
            ps.pose.height() * scale,
            is_living,
            has_weaving,
            is_boat,
            false,
            ps.on_ground,
            curr,
            ps.client_version,
            &mut ps.client_velocity,
            &mut ps.fall_distance,
            &mut ps.stuck_speed_multiplier,
            &mut ps.intersected_with_nether_portal,
            &mut ps.touched_water_while_moving,
        );
        if ps.touched_water_while_moving || ps.was_touching_water {
            ps.fall_distance = 0.0;
        } else if ps.was_touching_lava && ps.client_version >= JavaMinecraftVersion::V_26_4 {
            ps.fall_distance *= 0.5;
        }
        if ps.stuck_speed_multiplier.x < 0.9 {
            ps.fall_distance = 0.0;
        }
        if ps.is_flying {
            ps.stuck_speed_multiplier = StuckSpeed::NONE;
        }
        let _ = ModernInputTransformer::transform_inputs_to_vector;
    }
}
