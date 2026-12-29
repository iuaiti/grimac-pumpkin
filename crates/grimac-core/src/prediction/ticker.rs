//! `MovementTicker` base + player and all rideable subclasses
//! (`Horse`, `Camel`, `HappyGhast`, `Nautilus`, `Pig`, `Strider`).

use pumpkin_util::version::JavaMinecraftVersion;

use crate::collisions::{
    BlockProperties, Collisions, effect_ids, fluid_falling_adjusted_movement_versioned,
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
        entities: &mut CompensatedEntities,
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
        entities: &mut CompensatedEntities,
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
        let Some(kind) = entities.riding_entity().map(|r| r.kind) else {
            return;
        };
        if kind == EntityKind::Boat {
            Self::boat_init_status(ps, world, vehicle_data);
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
            Self::move_entity(ps, world, entities, vehicle_data, inv, before, ps.predicted_velocity.vector, stepped);
            ps.last_was_climbing = 0.0;
            ps.can_swim_hop = false;
            // Verbatim `PredictionEngineBoat.java:229-230`: boats apply block effects twice!
            Self::apply_end_of_tick_blocks(ps, world, entities);
            Self::apply_end_of_tick_blocks(ps, world, entities);
            ps.uncertainty.zero_axis_uncertainties();
            return;
        }

        let normalize_double_input = |raw: Vec3d| -> Vec3d {
            let len_sq = raw.length_sq();
            if len_sq > 1.0 {
                let d0 = if ps.client_version < JavaMinecraftVersion::V_1_17 {
                    f64::from((len_sq.sqrt()) as f32)
                } else {
                    len_sq.sqrt()
                };
                Vec3d::new(raw.x / d0, raw.y / d0, raw.z / d0)
            } else {
                raw
            }
        };

        let input = match kind {
            EntityKind::Horse => {
                let Some(riding) = entities.riding_entity() else {
                    return;
                };
                let h = vehicle_data.vehicle_horizontal * 0.5_f32;
                let f = if vehicle_data.vehicle_forward <= 0.0 {
                    vehicle_data.vehicle_forward * 0.25_f32
                } else {
                    vehicle_data.vehicle_forward
                };
                ps.speed = f64::from(riding.attributes.movement_speed.get() as f32);
                normalize_double_input(Vec3d::new(f64::from(h), 0.0, f64::from(f)))
            }
            EntityKind::Camel => {
                let Some(riding) = entities.riding_entity() else {
                    return;
                };
                let h = vehicle_data.vehicle_horizontal * 0.5_f32;
                let f = if vehicle_data.vehicle_forward <= 0.0 {
                    vehicle_data.vehicle_forward * 0.25_f32
                } else {
                    vehicle_data.vehicle_forward
                };
                let wants_to_jump = riding.jump_power > 0.0 && !riding.is_jumping && ps.last_on_ground;
                let extra = if !wants_to_jump
                    && vehicle_data.camel_sprinting_state != crate::data::SprintingState::Stopped
                    && riding.dash_cooldown <= 0
                    && !riding.is_dashing
                {
                    0.1
                } else {
                    0.0
                };
                ps.speed = if wants_to_jump {
                    0.0
                } else {
                    f64::from((riding.attributes.movement_speed.get() + extra) as f32)
                };
                normalize_double_input(Vec3d::new(f64::from(h), 0.0, f64::from(f)))
            }
            EntityKind::Pig => {
                let mut f = entities
                    .riding_entity()
                    .map_or(0.0_f32, |r| r.attributes.movement_speed.get() as f32 * 0.225_f32);
                let vid = entities.self_entity.riding;
                if let Some(id) = vid
                    && let Some(r_mut) = entities.entity_map.get_mut(&id)
                {
                    let prev = r_mut.current_boost_time;
                    r_mut.current_boost_time += 1;
                    if prev < r_mut.boost_time_max && r_mut.boost_time_max > 0 {
                        f += f
                            * 1.15_f32
                            * ps.trig.sin(
                                r_mut.current_boost_time as f32
                                    / r_mut.boost_time_max as f32
                                    * std::f32::consts::PI,
                            );
                    }
                }
                ps.speed = f64::from(f);
                Vec3d::new(0.0, 0.0, 1.0)
            }
            EntityKind::Strider => {
                let cold = if ps.client_version >= JavaMinecraftVersion::V_1_20 {
                    0.35_f32
                } else {
                    0.23_f32
                };
                let mut f = entities.riding_entity().map_or(0.0_f32, |r| {
                    r.attributes.movement_speed.get() as f32
                        * if r.is_shaking { cold } else { 0.55_f32 }
                });
                let vid = entities.self_entity.riding;
                if let Some(id) = vid
                    && let Some(r_mut) = entities.entity_map.get_mut(&id)
                {
                    let prev = r_mut.current_boost_time;
                    r_mut.current_boost_time += 1;
                    if prev < r_mut.boost_time_max && r_mut.boost_time_max > 0 {
                        f += f
                            * 1.15_f32
                            * ps.trig.sin(
                                r_mut.current_boost_time as f32
                                    / r_mut.boost_time_max as f32
                                    * std::f32::consts::PI,
                            );
                    }
                }
                ps.speed = f64::from(f);
                Vec3d::new(0.0, 0.0, 1.0)
            }
            EntityKind::HappyGhast => {
                let Some(riding) = entities.riding_entity() else {
                    return;
                };
                // Verbatim `MovementTickerHappyGhast.java:18-45`:
                // use `ps.trig`, ADD `+0.5` for `last_jumping` AFTER pitch calc, and normalize via `DoubleInput`!
                ps.speed = riding.attributes.flying_speed.get() * 5.0 / 3.0;
                let sideways = vehicle_data.vehicle_horizontal;
                let mut fwd = 0.0_f32;
                let mut up = 0.0_f32;
                if vehicle_data.vehicle_forward != 0.0 {
                    let xr = GrimMath::radians(ps.pitch * 2.0);
                    let mut calc_fwd = ps.trig.cos(xr);
                    let mut calc_up = -ps.trig.sin(xr);
                    if vehicle_data.vehicle_forward < 0.0 {
                        calc_fwd *= -0.5;
                        calc_up *= -0.5;
                    }
                    up = calc_up;
                    fwd = calc_fwd;
                }
                if ps.last_jumping {
                    up += 0.5_f32;
                }
                let mult = f64::from(3.9_f32) * riding.attributes.flying_speed.get();
                normalize_double_input(Vec3d::new(
                    f64::from(sideways) * mult,
                    f64::from(up) * mult,
                    f64::from(fwd) * mult,
                ))
            }
            EntityKind::Nautilus => {
                let Some(riding) = entities.riding_entity() else {
                    return;
                };
                ps.speed = (if ps.was_touching_water { 0.0325 } else { 0.02 })
                    * riding.attributes.movement_speed.get();
                let mut fwd = 0.0_f32;
                let mut up = 0.0_f32;
                if vehicle_data.vehicle_forward != 0.0 {
                    let xr = GrimMath::radians(ps.pitch * 2.0);
                    fwd = ps.trig.cos(xr);
                    up = -ps.trig.sin(xr);
                    if vehicle_data.vehicle_forward < 0.0 {
                        fwd *= -0.5;
                        up *= -0.5;
                    }
                }
                normalize_double_input(Vec3d::new(
                    f64::from(vehicle_data.vehicle_horizontal),
                    f64::from(up),
                    f64::from(fwd),
                ))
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

    /// Verbatim `PredictionEngineBoat` constructor (`PredictionEngineBoat.java:27-145`):
    /// updates `old_status`, `status`, `water_level`, `land_friction`, and `boat_underwater`.
    fn boat_init_status(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        vd: &mut VehicleData,
    ) {
        use crate::data::BoatEntityStatus;
        if ps.uncertainty.colliding_entities.len() >= 3 {
            ps.uncertainty.colliding_entities.pop_front();
        }
        ps.uncertainty.colliding_entities.push_back(0);
        vd.mid_tick_y = 0.0;
        vd.old_status = vd.status;

        let bb = ps.bounding_box;
        // 1. isUnderwater
        let max_box_y = bb.max_y + 0.001;
        let min_x = GrimMath::floor(bb.min_x);
        let max_x = GrimMath::ceil(bb.max_x);
        let min_y = GrimMath::floor(bb.max_y);
        let max_y = GrimMath::ceil(max_box_y);
        let min_z = GrimMath::floor(bb.min_z);
        let max_z = GrimMath::ceil(bb.max_z);
        let mut underwater = false;
        let mut under_flowing = false;
        'uw: for x in min_x..max_x {
            for y in min_y..max_y {
                for z in min_z..max_z {
                    let lvl = f64::from(world.get_water_fluid_level_at(x, y, z));
                    if max_box_y < f64::from(y) + lvl {
                        if !world.is_water_source_block(x, y, z) {
                            under_flowing = true;
                            break 'uw;
                        }
                        underwater = true;
                    }
                }
            }
        }
        if under_flowing {
            vd.water_level = bb.max_y;
            vd.boat_underwater = true;
            vd.status = BoatEntityStatus::UnderFlowingWater;
            return;
        }
        if underwater {
            vd.water_level = bb.max_y;
            vd.boat_underwater = true;
            vd.status = BoatEntityStatus::UnderWater;
            return;
        }
        vd.boat_underwater = false;

        // 2. checkInWater
        let w_min_y = GrimMath::floor(bb.min_y);
        let w_max_y = GrimMath::ceil(bb.min_y + 0.001);
        let mut in_water = false;
        vd.water_level = f64::NEG_INFINITY;
        for x in min_x..max_x {
            for y in w_min_y..w_max_y {
                for z in min_z..max_z {
                    let lvl = world.get_water_fluid_level_at(x, y, z);
                    if lvl > 0.0_f32 {
                        let top = f64::from(y as f32 + lvl);
                        vd.water_level = vd.water_level.max(top);
                        if bb.min_y < top {
                            in_water = true;
                        }
                    }
                }
            }
        }
        if in_water {
            vd.status = BoatEntityStatus::InWater;
            return;
        }

        // 3. getGroundFriction
        let probe = Aabb::new(bb.min_x, bb.min_y - 0.001, bb.min_z, bb.max_x, bb.min_y, bb.max_z);
        let gx0 = GrimMath::floor(probe.min_x) - 1;
        let gx1 = GrimMath::ceil(probe.max_x) + 1;
        let gy0 = GrimMath::floor(probe.min_y) - 1;
        let gy1 = GrimMath::ceil(probe.max_y) + 1;
        let gz0 = GrimMath::floor(probe.min_z) - 1;
        let gz1 = GrimMath::ceil(probe.max_z) + 1;
        let mut friction_sum = 0.0_f32;
        let mut block_count = 0_i32;
        for x in gx0..gx1 {
            for z in gz0..gz1 {
                let edge_xz = usize::from(x == gx0 || x == gx1 - 1)
                    + usize::from(z == gz0 || z == gz1 - 1);
                if edge_xz == 2 {
                    continue;
                }
                for y in gy0..gy1 {
                    if edge_xz == 1 && (y == gy0 || y == gy1 - 1) {
                        continue;
                    }
                    let st = world.get_block_state(x, y, z);
                    if st.is_air() {
                        continue;
                    }
                    let blk = st.id.to_block();
                    if blk.name == "lily_pad" {
                        continue;
                    }
                    let pos = pumpkin_util::math::position::BlockPos::new(x, y, z);
                    let hits = st.get_block_collision_shapes_at(&pos).any(|s| {
                        Aabb::from_pumpkin(s)
                            .offset(f64::from(x), f64::from(y), f64::from(z))
                            .is_intersected(probe)
                    });
                    if hits {
                        friction_sum += BlockProperties::material_friction_versioned(blk, ps.client_version);
                        block_count += 1;
                    }
                }
            }
        }
        if block_count > 0 {
            let f = friction_sum / (block_count as f32);
            if f > 0.0_f32 {
                vd.land_friction = f;
                vd.status = BoatEntityStatus::OnLand;
                return;
            }
        }
        vd.status = BoatEntityStatus::InAir;
    }

    fn handle_entity_collisions(ps: &mut PhysicsState, entities: &CompensatedEntities) {
        let mut riptide_count = 0_i32;
        let mut push_count = 0_i32;
        let (w, h) = ps.entity_dimensions(entities);
        let bb = Aabb::from_pos_size(ps.last_x, ps.last_y, ps.last_z, w, h)
            .encompass(Aabb::from_pos_size(ps.x, ps.y, ps.z, w, h).expand_uniform(ps.movement_threshold()))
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
        entities: &mut CompensatedEntities,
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
        let g = BlockProperties::effective_gravity_versioned(
            if is_falling { 0.0 } else { 1.0 },
            base_g,
            has_slow_falling,
            ps.client_version,
        );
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
            let mut swim_friction = if ps.is_sprinting && ps.client_version >= JavaMinecraftVersion::V_1_13 {
                0.9_f32
            } else {
                0.8_f32
            };
            let mut swim_speed = 0.02_f32;
            let mut ds = ps.depth_strider_level;
            if ps.client_version < JavaMinecraftVersion::V_1_21 && ds > 3.0_f32 {
                ds = 3.0_f32;
            }
            if !ps.last_on_ground {
                ds *= 0.5_f32;
            }
            if ds > 0.0_f32 {
                let divisor = if ps.client_version >= JavaMinecraftVersion::V_1_21 {
                    1.0_f32
                } else {
                    3.0_f32
                };
                swim_friction += (0.546_000_06_f32 - swim_friction) * ds / divisor;
                swim_speed += (ps.speed as f32 - swim_speed) * ds / divisor;
            }
            if has_dolphins {
                swim_friction = 0.96_f32;
            }
            ps.friction = swim_friction;
            let is_happy_ghast = matches!(vehicle, Some((EntityKind::HappyGhast, _)));
            let is_nautilus = matches!(vehicle, Some((EntityKind::Nautilus, _)));
            let engine = match vehicle {
                Some((EntityKind::HappyGhast, inp)) => EngineKind::HappyGhast { input: inp, drag: 0.8 },
                Some((EntityKind::Nautilus, inp)) => EngineKind::NautilusWater { input: inp, drag: 0.9 },
                Some((_, inp)) => EngineKind::RideableWater { input: inp, swim_friction },
                None => EngineKind::Water { swim_friction },
            };
            let eff_speed = if is_happy_ghast || is_nautilus {
                ps.speed as f32
            } else {
                swim_speed
            };
            let (before, stepped) = PredictionEngine::guess_best_movement(
                engine,
                eff_speed,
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
            Self::move_entity(ps, world, entities, vehicle_data, inv, before, ps.predicted_velocity.vector, stepped);
            ps.last_was_climbing = 0.0;
            ps.can_swim_hop = PredictionEngine::can_swim_hop(ps, world, entities, inv);
            ps.can_float_while_ridden = false;
            if is_happy_ghast {
                ps.client_velocity *= f64::from(0.8_f32);
            } else if is_nautilus {
                // Exact `PredictionEngineNautilusWater.endOfTick` (`0.9` uniform drag, no gravity/falling adj).
                ps.client_velocity *= 0.9;
            } else {
                ps.client_velocity = ps.client_velocity.mul_components(
                    f64::from(swim_friction),
                    0.8_f32 as f64,
                    f64::from(swim_friction),
                );
                ps.client_velocity = fluid_falling_adjusted_movement_versioned(
                    g,
                    is_falling,
                    ps.client_velocity,
                    ps.has_gravity,
                    ps.is_sprinting,
                    ps.client_version,
                );
                // `MovementTicker.floatInLiquidWhileRidden` (`>= 1.21.11` for horses & camels in water > 0.4)
                if ps.client_version >= JavaMinecraftVersion::V_1_21_11
                    && matches!(vehicle, Some((EntityKind::Horse | EntityKind::Camel, _)))
                    && ps.fluid_height_water > 0.4
                {
                    ps.can_float_while_ridden = true;
                    ps.client_velocity.y += 0.039_999_999_105_930_33;
                }
            }
            ps.is_climbing = Collisions::on_climbable_versioned(world, ps.x, ps.y, ps.z, ps.is_gliding, ps.client_version);
            if !is_happy_ghast
                && !is_nautilus
                && ps.client_version >= JavaMinecraftVersion::V_1_14
                && ps.is_climbing
            {
                ps.last_was_climbing = fluid_falling_adjusted_movement_versioned(
                    g,
                    is_falling,
                    ps.client_velocity.with_y(0.2 * (0.8_f32 as f64)),
                    ps.has_gravity,
                    ps.is_sprinting,
                    ps.client_version,
                )
                .y;
            }
        }
        // Branch B: Lava
        else if ps.was_touching_lava && !ps.is_flying && !(lava_level > 0.0 && can_stand_lava) {
            ps.can_float_while_ridden = false;
            ps.friction = 0.5_f32;
            let is_happy_ghast = matches!(vehicle, Some((EntityKind::HappyGhast, _)));
            let engine = match vehicle {
                Some((EntityKind::HappyGhast, inp)) => EngineKind::HappyGhast { input: inp, drag: 0.5 },
                Some((_, inp)) => EngineKind::RideableLava { input: inp },
                None => EngineKind::Lava,
            };
            let eff_speed = if is_happy_ghast { ps.speed as f32 } else { 0.02_f32 };
            let (before, stepped) = PredictionEngine::guess_best_movement(
                engine,
                eff_speed,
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
            Self::move_entity(ps, world, entities, vehicle_data, inv, before, ps.predicted_velocity.vector, stepped);
            ps.last_was_climbing = 0.0;
            ps.can_swim_hop = PredictionEngine::can_swim_hop(ps, world, entities, inv);
            if is_happy_ghast {
                ps.client_velocity *= 0.5;
            } else {
                if ps.client_version >= JavaMinecraftVersion::V_1_16 && ps.fluid_height_lava <= 0.4 {
                    ps.client_velocity = ps.client_velocity.mul_components(0.5, 0.800_000_011_920_929, 0.5);
                    ps.client_velocity = fluid_falling_adjusted_movement_versioned(
                    g,
                    is_falling,
                    ps.client_velocity,
                    ps.has_gravity,
                    ps.is_sprinting,
                    ps.client_version,
                );
                } else {
                    ps.client_velocity *= 0.5;
                }
                if ps.has_gravity {
                    ps.client_velocity.y += -g / 4.0;
                }
                if ps.client_version >= JavaMinecraftVersion::V_26_3
                    && matches!(vehicle, Some((EntityKind::Horse | EntityKind::Camel, _)))
                    && ps.fluid_height_water.max(ps.fluid_height_lava) > 0.4
                {
                    ps.can_float_while_ridden = true;
                    ps.client_velocity.y += 0.039_999_999_105_930_33;
                }
            }
        }
        // Branch C: Elytra gliding
        else if ps.is_gliding {
            ps.can_float_while_ridden = false;
            if ps.client_version >= JavaMinecraftVersion::V_1_21_5
                && Collisions::on_climbable_versioned(world, ps.last_x, ps.last_y, ps.last_z, ps.is_gliding, ps.client_version)
            {
                let on_pos = BlockProperties::get_on_pos(
                    Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                    ps.main_supporting_block,
                    world,
                    0.500_001_f32,
                );
                let bf = BlockProperties::material_friction_versioned(world.get_block_pos(on_pos), ps.client_version);
                let air_drag = BlockProperties::modified_air_drag_versioned(0.91_f32, air_drag_mod, ps.client_version);
                ps.friction = if ps.last_on_ground {
                    BlockProperties::modified_friction_versioned(bf, friction_mod, ps.client_version) * air_drag
                } else {
                    air_drag
                };
                let speed = BlockProperties::friction_influenced_speed_versioned(
                    bf,
                    ps.speed,
                    ps.last_on_ground,
                    false,
                    false,
                    ps.fly_speed,
                    ps.is_sprinting,
                    friction_mod,
                    ps.client_version,
                );
                let (before, stepped) = PredictionEngine::guess_best_movement(
                    EngineKind::Normal, speed, ps, world, entities, packet_state, vehicle_data, fireworks, inv, config,
                    likely_kb, first_bread_kb, likely_exp, first_bread_exp, kb_offset_to_flag, exp_offset_to_flag, disallow_stepping,
                    on_kb_analysis, on_exp_analysis, on_noslow_analysis,
                );
                Self::move_entity(ps, world, entities, vehicle_data, inv, before, ps.predicted_velocity.vector, stepped);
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
                Self::move_entity(ps, world, entities, vehicle_data, inv, before, ps.predicted_velocity.vector, stepped);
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
            let bf = BlockProperties::material_friction_versioned(world.get_block_pos(on_pos), ps.client_version);
            let air_drag = BlockProperties::modified_air_drag_versioned(0.91_f32, air_drag_mod, ps.client_version);
            ps.friction = if ps.last_on_ground {
                BlockProperties::modified_friction_versioned(bf, friction_mod, ps.client_version) * air_drag
            } else {
                air_drag
            };
            let is_happy_ghast = matches!(vehicle, Some((EntityKind::HappyGhast, _)));
            let speed = if is_happy_ghast {
                ps.speed as f32
            } else {
                BlockProperties::friction_influenced_speed_versioned(
                    bf,
                    ps.speed,
                    ps.last_on_ground,
                    in_vehicle,
                    ps.is_flying,
                    ps.fly_speed,
                    ps.is_sprinting,
                    friction_mod,
                    ps.client_version,
                )
            };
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
            Self::move_entity(ps, world, entities, vehicle_data, inv, before, ps.predicted_velocity.vector, stepped);

            ps.last_was_climbing = 0.0;
            ps.can_swim_hop = PredictionEngine::can_swim_hop(ps, world, entities, inv);
            if is_happy_ghast {
                // Verbatim `PredictionEngineHappyGhast.endOfTick`: uniform `0.91F` drag, NO gravity!
                ps.client_velocity *= f64::from(0.91_f32);
            } else {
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
        }

        // Post-travel block effects (1.21.2+ / 26.4.1)
        Self::apply_end_of_tick_blocks(ps, world, entities);
    }

    #[allow(clippy::too_many_arguments)]
    fn move_entity(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        vehicle_data: &mut VehicleData,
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

        // Verbatim `MovementTicker.java:199`: use vehicle dimensions when mounted (`GetBoundingBox`).
        ps.bounding_box = ps.collision_box_for_player(entities, ps.x, ps.y, ps.z);
        // Verbatim `MovementTicker.java:203-214`: mid-move fluid interaction for `1.21.5..=26.3`.
        let is_boat_or_ghast = entities
            .riding_entity()
            .is_some_and(|r| matches!(r.kind, EntityKind::Boat | EntityKind::HappyGhast));
        if ps.client_version >= JavaMinecraftVersion::V_1_21_5
            && ps.client_version < JavaMinecraftVersion::V_26_4
            && !ps.was_touching_water
            && !is_boat_or_ghast
        {
            if ps.client_version <= JavaMinecraftVersion::V_1_21_11 {
                super::PlayerBaseTick::update_water_only_mid_move(ps, world, entities);
            } else {
                // Mid-move update on `26.1..=26.3` must NOT overwrite `was_eye_in_water` a second time!
                super::PlayerBaseTick::update_fluid_interaction_ex(ps, world, entities, false);
            }
        }
        if ps.on_ground {
            ps.fall_distance = 0.0;
        } else if collide.y < 0.0 {
            ps.fall_distance -= collide.y;
            vehicle_data.last_yd = collide.y;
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
                // Exact `MovementTicker.java:225-232`: check `client_velocity.y < 0.0` BEFORE `pre_uncertainty`.
                if ps.client_velocity.y < 0.0 {
                    let mut cur_y = ps.client_velocity.y;
                    if let Some(ref pre) = ps.predicted_velocity.pre_uncertainty
                        && pre.vector.y < cur_y
                    {
                        cur_y = pre.vector.y;
                    }
                    let eff_g = BlockProperties::effective_gravity_versioned(
                        cur_y,
                        ctrl.attributes.gravity.get(),
                        ctrl.has_potion(effect_ids::SLOW_FALLING),
                        ps.client_version,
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
        if ps.stuck_speed_multiplier.x < 0.99 {
            ps.uncertainty.last_stuck_speed_multiplier_ticks.reset();
        }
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
        let (eff_w, eff_h) = ps.entity_dimensions(entities);
        Collisions::apply_block_effects_v1_21_10_ex(
            world,
            &ps.final_movements_this_tick,
            eff_w,
            eff_h,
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
