//! World collision queries, step-up collection, 1.21.10+/26.4 `BlockEffectsResolver`,
//! `BlockProperties` (reading `pumpkin_data::Block`), `JumpPower`, `Riptide`,
//! `FluidFallingAdjustedMovement`, `MainSupportingBlockPosFinder`, and `BlockBreakSpeed`.

use std::collections::HashSet;

use pumpkin_data::block_state::BlockState;
use pumpkin_data::{Block, Property, PropertyKey};
use pumpkin_util::math::position::BlockPos;

use crate::data::{MainSupportingBlockData, Movement, StuckSpeed};
use crate::math::{Aabb, Axis, COLLISION_EPSILON, GrimMath, TrigHandler, Vec3d};
use crate::world::CompensatedWorld;

#[inline]
const fn state_id_of(st: &'static BlockState) -> pumpkin_data::BlockStateId {
    st.id
}

/// Neighbor-connected collision boxes matching GrimAC `DynamicChorusPlant`.
#[must_use]
pub fn chorus_plant_boxes(world: &CompensatedWorld, x: i32, y: i32, z: i32) -> Vec<Aabb> {
    let connects = |nx: i32, ny: i32, nz: i32, allow_end_stone: bool| {
        let name = world.get_block(nx, ny, nz).name;
        name == "chorus_plant"
            || name == "chorus_flower"
            || (allow_end_stone && name == "end_stone")
    };
    let xf = f64::from(x);
    let yf = f64::from(y);
    let zf = f64::from(z);
    let mut boxes = Vec::with_capacity(7);
    boxes.push(Aabb::new(
        xf + 0.1875,
        yf + 0.1875,
        zf + 0.1875,
        xf + 0.8125,
        yf + 0.8125,
        zf + 0.8125,
    ));
    if connects(x, y - 1, z, true) {
        boxes.push(Aabb::new(xf + 0.1875, yf, zf + 0.1875, xf + 0.8125, yf + 0.1875, zf + 0.8125));
    }
    if connects(x, y + 1, z, false) {
        boxes.push(Aabb::new(xf + 0.1875, yf + 0.8125, zf + 0.1875, xf + 0.8125, yf + 1.0, zf + 0.8125));
    }
    if connects(x, y, z - 1, false) {
        boxes.push(Aabb::new(xf + 0.1875, yf + 0.1875, zf, xf + 0.8125, yf + 0.8125, zf + 0.1875));
    }
    if connects(x, y, z + 1, false) {
        boxes.push(Aabb::new(xf + 0.1875, yf + 0.1875, zf + 0.8125, xf + 0.8125, yf + 0.8125, zf + 1.0));
    }
    if connects(x - 1, y, z, false) {
        boxes.push(Aabb::new(xf, yf + 0.1875, zf + 0.1875, xf + 0.1875, yf + 0.8125, zf + 0.8125));
    }
    if connects(x + 1, y, z, false) {
        boxes.push(Aabb::new(xf + 0.8125, yf + 0.1875, zf + 0.1875, xf + 1.0, yf + 0.8125, zf + 0.8125));
    }
    boxes
}

/// Normal axis orders (`YXZ`, `YZX`) and all 6 orders for `0.03` ticks.
pub const NORMAL_AXIS_ORDERS: [[Axis; 3]; 2] = [
    [Axis::Y, Axis::X, Axis::Z],
    [Axis::Y, Axis::Z, Axis::X],
];
pub const ALL_AXIS_ORDERS: [[Axis; 3]; 6] = [
    [Axis::Y, Axis::X, Axis::Z],
    [Axis::Y, Axis::Z, Axis::X],
    [Axis::X, Axis::Y, Axis::Z],
    [Axis::X, Axis::Z, Axis::Y],
    [Axis::Z, Axis::X, Axis::Y],
    [Axis::Z, Axis::Y, Axis::X],
];

/// Vanilla status effect numeric IDs (26.4.1 registry order).
pub mod effect_ids {
    pub const SPEED: i32 = 1;
    pub const SLOWNESS: i32 = 2;
    pub const HASTE: i32 = 3;
    pub const MINING_FATIGUE: i32 = 4;
    pub const JUMP_BOOST: i32 = 8;
    pub const BLINDNESS: i32 = 15;
    pub const LEVITATION: i32 = 25;
    pub const SLOW_FALLING: i32 = 28;
    pub const CONDUIT_POWER: i32 = 29;
    pub const DOLPHINS_GRACE: i32 = 30;
    pub const WEAVING: i32 = 38;
}

/// Static block property lookups backed by `pumpkin_data::Block` & `BlockState`.
pub struct BlockProperties;

impl BlockProperties {
    #[must_use]
    pub fn modified_friction(base: f32, friction_modifier: f32) -> f32 {
        (1.0_f32 - (1.0_f32 - base) * friction_modifier).clamp(0.0_f32, 1.0_f32)
    }

    #[must_use]
    pub fn modified_air_drag(base: f32, air_drag_modifier: f32) -> f32 {
        (1.0_f32 - (1.0_f32 - base) * air_drag_modifier).clamp(0.0_f32, 1.0_f32)
    }

    /// 26.2+/26.4.1 `BlockProperties.getFrictionInfluencedSpeed`.
    #[must_use]
    pub fn friction_influenced_speed(
        block_friction: f32,
        speed: f64,
        last_on_ground: bool,
        in_vehicle: bool,
        is_flying: bool,
        fly_speed: f32,
        is_sprinting: bool,
        friction_modifier: f32,
    ) -> f32 {
        if last_on_ground {
            let bf = Self::modified_friction(block_friction, friction_modifier);
            if bf <= 0.6_f32 {
                speed as f32
            } else {
                (speed as f32) * (0.216_000_02_f32 / (bf * bf * bf))
            }
        } else if in_vehicle {
            (speed as f32) * 0.1_f32
        } else if is_flying {
            fly_speed * 20.0_f32 * if is_sprinting { 0.1_f32 } else { 0.05_f32 }
        } else if is_sprinting {
            0.025_999_999_f32
        } else {
            0.02_f32
        }
    }

    /// `BlockProperties.getMaterialFriction` reading `pumpkin_data::Block::slipperiness`.
    #[must_use]
    pub fn material_friction(block: &'static Block) -> f32 {
        match block.name {
            "blue_ice" => 0.989_f32,
            "ice" | "packed_ice" | "frosted_ice" | "brittle_ice" => 0.98_f32,
            _ => block.slipperiness,
        }
    }

    #[must_use]
    pub fn get_on_pos(
        pos: Vec3d,
        supporting: MainSupportingBlockData,
        world: &CompensatedWorld,
        search_below: f32,
    ) -> BlockPos {
        if let Some(bp) = supporting.block_pos {
            let b = world.get_block_pos(bp);
            let is_fence_like = b.name.ends_with("_fence")
                || b.name.ends_with("_wall")
                || b.name.ends_with("_fence_gate");
            if is_fence_like && search_below <= 0.5_f32 {
                return bp;
            }
            BlockPos::new(
                bp.0.x,
                GrimMath::floor(pos.y - f64::from(search_below)),
                bp.0.z,
            )
        } else {
            BlockPos::new(
                GrimMath::floor(pos.x),
                GrimMath::floor(pos.y - f64::from(search_below)),
                GrimMath::floor(pos.z),
            )
        }
    }

    #[must_use]
    pub fn get_block_speed_factor(
        pos: Vec3d,
        supporting: MainSupportingBlockData,
        world: &CompensatedWorld,
        is_gliding: bool,
        is_flying: bool,
        movement_efficiency: f32,
    ) -> f32 {
        if is_gliding || is_flying {
            return 1.0_f32;
        }
        let here = world.get_block(
            GrimMath::floor(pos.x),
            GrimMath::floor(pos.y),
            GrimMath::floor(pos.z),
        );
        let factor = if here.velocity_multiplier != 1.0_f32
            || here.name == "water"
            || here.name == "bubble_column"
        {
            here.velocity_multiplier
        } else {
            let below = Self::get_on_pos(pos, supporting, world, 0.500_001_f32);
            world.get_block_pos(below).velocity_multiplier
        };
        GrimMath::lerp_f32(movement_efficiency, factor, 1.0_f32)
    }

    #[must_use]
    pub fn on_honey_block(
        pos: Vec3d,
        supporting: MainSupportingBlockData,
        world: &CompensatedWorld,
    ) -> bool {
        let here = world.get_block(
            GrimMath::floor(pos.x),
            GrimMath::floor(pos.y),
            GrimMath::floor(pos.z),
        );
        if here.name == "honey_block" {
            return true;
        }
        let below = Self::get_on_pos(pos, supporting, world, 0.2_f32);
        world.get_block_pos(below).name == "honey_block"
    }

    /// `BlockProperties.getBlockBounceRestitution` (26.3+ / 26.4.1).
    #[must_use]
    pub fn bounce_restitution(block: &'static Block) -> f32 {
        match block.name {
            "straw_bed" => 0.0_f32,
            "shelf_mushroom" => 0.75_f32,
            "slime_block" => 1.0_f32,
            name if name.ends_with("_bed") => 0.75_f32,
            _ => block.bounce_restitution,
        }
    }

    /// 26.2+ horizontal collision bounce formula.
    #[must_use]
    pub fn velocity_after_horizontal_collision(vel: f64, bounciness: f32) -> f64 {
        -vel * f64::from(bounciness)
    }

    /// 26.3+/26.4.1 vertical collision bounce formula.
    #[must_use]
    pub fn velocity_after_vertical_collision(
        vel: f64,
        move_y: f64,
        restitution: f32,
        effective_gravity: f64,
        air_drag_modifier: f32,
    ) -> f64 {
        if restitution <= 0.0_f32 || (vel < 0.0 && -vel <= effective_gravity) {
            return 0.0;
        }
        let p = if vel == 0.0 { 0.0 } else { move_y / vel };
        let drag = f64::from(Self::modified_air_drag(0.98_f32, air_drag_modifier));
        (p * effective_gravity - vel) * GrimMath::lerp(p, 1.0, drag) * f64::from(restitution)
    }

    #[must_use]
    pub fn effective_gravity(vy: f64, base_gravity: f64, has_slow_falling: bool) -> f64 {
        if vy <= 0.0 && has_slow_falling {
            base_gravity.min(0.01)
        } else {
            base_gravity
        }
    }
}

/// `FluidFallingAdjustedMovement`.
#[must_use]
pub fn fluid_falling_adjusted_movement(
    gravity: f64,
    is_falling: bool,
    vel: Vec3d,
    has_gravity: bool,
    is_sprinting: bool,
) -> Vec3d {
    if !has_gravity || is_sprinting {
        return vel;
    }
    let new_y = if is_falling && (vel.y - 0.005).abs() >= 0.003 && (vel.y - gravity / 16.0).abs() < 0.003 {
        -0.003
    } else {
        vel.y - gravity / 16.0
    };
    vel.with_y(new_y)
}

/// `JumpPower.jumpFromGround` (26.4.1 / 1.21.2+).
pub fn jump_from_ground(
    vel: &mut Vec3d,
    jump_strength: f32,
    on_honey: bool,
    jump_boost_amp: Option<i32>,
    is_sprinting: bool,
    yaw: f32,
    trig: &TrigHandler,
) {
    let mut jump_power = jump_strength * if on_honey { 0.5_f32 } else { 1.0_f32 };
    if let Some(amp) = jump_boost_amp {
        jump_power += 0.1_f32 * (amp + 1) as f32;
    }
    if jump_power <= 1.0E-5_f32 {
        return;
    }
    vel.y = vel.y.max(f64::from(jump_power));
    if is_sprinting {
        let rad = GrimMath::radians(yaw);
        vel.x -= f64::from(trig.sin(rad)) * 0.2;
        vel.z += f64::from(trig.cos(rad)) * 0.2;
    }
}

/// `Riptide.getRiptideVelocity`.
#[must_use]
pub fn riptide_velocity(
    riptide_level: i32,
    yaw: f32,
    pitch: f32,
    vertical_collision: bool,
    trig: &TrigHandler,
) -> Vec3d {
    if riptide_level <= 0 {
        return Vec3d::ZERO;
    }
    let yaw_rad = GrimMath::radians(yaw);
    let pitch_rad = GrimMath::radians(pitch);
    let pc = trig.cos(pitch_rad);
    let x = f64::from(-trig.sin(yaw_rad) * pc);
    let y = f64::from(-trig.sin(pitch_rad));
    let z = f64::from(trig.cos(yaw_rad) * pc);
    let len = (x * x + y * y + z * z).sqrt() as f32;
    if len == 0.0_f32 {
        return Vec3d::ZERO;
    }
    let mult = (3.0_f32 * ((1.0_f32 + riptide_level as f32) / 4.0_f32) / len) as f64;
    Vec3d::new(x * mult, if vertical_collision { 0.0 } else { y * mult }, z * mult)
}

/// `Collisions` engine backed directly by `pumpkin_data::BlockState::get_block_collision_shapes_at`.
pub struct Collisions;

impl Collisions {
    pub fn add_world_border_boxes(
        world: &CompensatedWorld,
        last_x: f64,
        last_z: f64,
        out: &mut Vec<Aabb>,
    ) {
        let b = &world.border;
        let min_x = b.min_x();
        let max_x = b.max_x();
        let min_z = b.min_z();
        let max_z = b.max_z();
        if last_x > min_x.floor()
            && last_x < max_x.ceil()
            && last_z > min_z.floor()
            && last_z < max_z.ceil()
            && ((last_x - min_x).abs() < 16.0
                || (max_x - last_x).abs() < 16.0
                || (last_z - min_z).abs() < 16.0
                || (max_z - last_z).abs() < 16.0)
        {
            out.push(Aabb::new(min_x - 10.0, -1.0E9, min_z - 10.0, min_x, 1.0E9, max_z + 10.0));
            out.push(Aabb::new(max_x, -1.0E9, min_z - 10.0, max_x + 10.0, 1.0E9, max_z + 10.0));
            out.push(Aabb::new(min_x - 10.0, -1.0E9, min_z - 10.0, max_x + 10.0, 1.0E9, min_z));
            out.push(Aabb::new(min_x - 10.0, -1.0E9, max_z, max_x + 10.0, 1.0E9, max_z + 10.0));
        }
    }

    /// Collect collision boxes intersecting `wanted`, honoring dynamic scaffolding & powder snow.
    pub fn get_collision_boxes(
        world: &CompensatedWorld,
        wanted: Aabb,
        last_x: f64,
        last_y: f64,
        last_z: f64,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        fall_distance: f64,
        in_vehicle: bool,
        only_check_collide: bool,
        out: &mut Vec<Aabb>,
    ) -> bool {
        if !only_check_collide {
            Self::add_world_border_boxes(world, last_x, last_z, out);
        }
        let min_x = GrimMath::floor(wanted.min_x - COLLISION_EPSILON) - 1;
        let max_x = GrimMath::floor(wanted.max_x + COLLISION_EPSILON) + 1;
        let min_y = (GrimMath::floor(wanted.min_y - COLLISION_EPSILON) - 1).max(world.min_height);
        let max_y = (GrimMath::floor(wanted.max_y + COLLISION_EPSILON) + 1).min(world.max_height - 1);
        let min_z = GrimMath::floor(wanted.min_z - COLLISION_EPSILON) - 1;
        let max_z = GrimMath::floor(wanted.max_z + COLLISION_EPSILON) + 1;

        for x in min_x..=max_x {
            for z in min_z..=max_z {
                if !world.is_chunk_loaded(x >> 4, z >> 4) {
                    continue;
                }
                let mut y = min_y;
                while y <= max_y {
                    let st = world.get_block_state(x, y, z);
                    if st.is_air() {
                        y += 1;
                        continue;
                    }
                    let block = st.id.to_block();
                    let pos = BlockPos::new(x, y, z);
                    if block.name == "powder_snow" {
                        let solid_snow = fall_distance > 2.5
                            || (last_y > f64::from(y) + 1.0 - COLLISION_EPSILON
                                && wearing_leather_boots
                                && !is_sneaking
                                && !in_vehicle);
                        if solid_snow {
                            let b = if fall_distance > 2.5 {
                                Aabb::new(
                                    f64::from(x),
                                    f64::from(y),
                                    f64::from(z),
                                    f64::from(x + 1),
                                    f64::from(y) + 0.9,
                                    f64::from(z + 1),
                                )
                            } else {
                                Aabb::unit_at(x, y, z)
                            };
                            if only_check_collide {
                                if b.is_collided(wanted) {
                                    return true;
                                }
                            } else {
                                out.push(b);
                            }
                        }
                        y += 1;
                        continue;
                    }
                    if block.name == "scaffolding" {
                        let is_bottom = matches!(
                            block.get_property(state_id_of(st), PropertyKey::Bottom),
                            Some(Property::Bottom(true))
                        );
                        let _distance = match block.get_property(state_id_of(st), PropertyKey::Distance) {
                            Some(Property::Distance(d)) => d,
                            _ => 0,
                        };
                        if !is_sneaking && last_y > f64::from(y) + 1.0 - COLLISION_EPSILON {
                            let top = Aabb::new(
                                f64::from(x),
                                f64::from(y) + 14.0 / 16.0,
                                f64::from(z),
                                f64::from(x + 1),
                                f64::from(y + 1),
                                f64::from(z + 1),
                            );
                            if only_check_collide {
                                if top.is_collided(wanted) {
                                    return true;
                                }
                            } else {
                                out.push(top);
                            }
                        } else if is_bottom && !is_sneaking && last_y > f64::from(y) + 0.125 - COLLISION_EPSILON {
                            let bottom = Aabb::new(
                                f64::from(x),
                                f64::from(y),
                                f64::from(z),
                                f64::from(x + 1),
                                f64::from(y) + 2.0 / 16.0,
                                f64::from(z + 1),
                            );
                            if only_check_collide {
                                if bottom.is_collided(wanted) {
                                    return true;
                                }
                            } else {
                                out.push(bottom);
                            }
                        }
                        y += 1;
                        continue;
                    }
                    if block.name == "chorus_plant" {
                        let mut hit = false;
                        for b in chorus_plant_boxes(world, x, y, z) {
                            if only_check_collide {
                                if b.is_collided(wanted) {
                                    hit = true;
                                    break;
                                }
                            } else {
                                out.push(b);
                            }
                        }
                        if hit {
                            return true;
                        }
                        y += 1;
                        continue;
                    }
                    if block.name.ends_with("_fence_gate")
                        && matches!(
                            block.get_property(state_id_of(st), PropertyKey::Open),
                            Some(Property::Open(true))
                        )
                    {
                        y += 1;
                        continue;
                    }

                    for shape in st.get_block_collision_shapes_at(&pos) {
                        let b = Aabb::from_pumpkin(shape).offset(
                            f64::from(x),
                            f64::from(y),
                            f64::from(z),
                        );
                        if only_check_collide {
                            if b.is_collided(wanted) {
                                return true;
                            }
                        } else {
                            out.push(b);
                        }
                    }
                    y += 1;
                }
            }
        }
        false
    }

    #[must_use]
    pub fn is_empty(
        world: &CompensatedWorld,
        box_: Aabb,
        last_x: f64,
        last_y: f64,
        last_z: f64,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        fall_distance: f64,
        in_vehicle: bool,
    ) -> bool {
        let mut dummy = Vec::new();
        !Self::get_collision_boxes(
            world,
            box_,
            last_x,
            last_y,
            last_z,
            is_sneaking,
            wearing_leather_boots,
            fall_distance,
            in_vehicle,
            true,
            &mut dummy,
        )
    }

    #[must_use]
    pub fn collide_bounding_box_legacy(
        desired: Vec3d,
        mut moving: Aabb,
        boxes: &[Aabb],
        order: [Axis; 3],
    ) -> Vec3d {
        let mut res = desired;
        for axis in order {
            let mut val = res.get_axis(axis);
            if val != 0.0 {
                for obstacle in boxes {
                    val = obstacle.collide_axis(moving, axis, val);
                }
                moving = match axis {
                    Axis::X => moving.offset(val, 0.0, 0.0),
                    Axis::Y => moving.offset(0.0, val, 0.0),
                    Axis::Z => moving.offset(0.0, 0.0, val),
                };
                res.set_axis(axis, val);
            }
        }
        res
    }

    /// Collect candidate step-up heights for 1.21+ / 26.4.1 (`Collisions.collectStepHeights`).
    #[must_use]
    pub fn collect_step_heights(
        starting_box: Aabb,
        step_boxes: &[Aabb],
        step_up_height: f32,
        collide_y: f32,
    ) -> Vec<f32> {
        let mut heights = Vec::new();
        for obstacle in step_boxes {
            for py in obstacle.y_point_positions() {
                let diff = (py - starting_box.min_y) as f32;
                if diff < 0.0_f32 || diff == collide_y {
                    continue;
                }
                if diff > step_up_height {
                    break;
                }
                heights.push(diff);
            }
        }
        heights.sort_unstable_by(f32::total_cmp);
        heights.dedup();
        heights
    }

    /// Full `Collisions.collide` with 1.21+ step-up and `YXZ`/`YZX` (or all 6 for `0.03`).
    #[must_use]
    pub fn collide(
        world: &CompensatedWorld,
        player_bb: Aabb,
        last_pos: Vec3d,
        actual_movement: Vec3d,
        desired: Vec3d,
        client_vel_y: f64,
        step_up_height: f32,
        last_on_ground: bool,
        is_003: bool,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        fall_distance: f64,
        in_vehicle: bool,
        disallow_stepping: bool,
    ) -> (Vec3d, bool) {
        if desired.is_zero() {
            return (Vec3d::ZERO, false);
        }

        let grab = if desired.x == 0.0 && desired.z == 0.0 {
            if desired.y > 0.0 {
                player_bb.expand_max(0.0, desired.y, 0.0)
            } else {
                player_bb.expand_min(0.0, desired.y, 0.0)
            }
        } else if step_up_height > 0.0_f32 && (last_on_ground || desired.y < 0.0 || client_vel_y < 0.0)
        {
            if desired.y <= 0.0 {
                player_bb
                    .expand_to_coordinate(desired.x, desired.y, desired.z)
                    .expand_max(0.0, f64::from(step_up_height), 0.0)
            } else {
                player_bb.expand_to_coordinate(
                    desired.x,
                    f64::from(step_up_height).max(desired.y),
                    desired.z,
                )
            }
        } else {
            player_bb.expand_to_coordinate(desired.x, desired.y, desired.z)
        };

        let mut boxes = Vec::new();
        let _ = Self::get_collision_boxes(
            world,
            grab,
            last_pos.x,
            last_pos.y,
            last_pos.z,
            is_sneaking,
            wearing_leather_boots,
            fall_distance,
            in_vehicle,
            false,
            &mut boxes,
        );

        let theoretical_box = Aabb::new(
            0.0,
            0.0_f64.min(desired.y),
            0.0,
            desired.x,
            f64::from(step_up_height).max(desired.y),
            desired.z,
        )
        .sort();
        let best_theoretical = theoretical_box.cut_vector(actual_movement);
        let zero_count = usize::from(desired.x == 0.0)
            + usize::from(desired.y == 0.0)
            + usize::from(desired.z == 0.0);

        let orders: &[[Axis; 3]] = if is_003 {
            &ALL_AXIS_ORDERS
        } else {
            &NORMAL_AXIS_ORDERS
        };

        let mut best_res = desired;
        let mut best_acc = f64::MAX;
        let mut stepped = false;

        for &order in orders {
            let mut res = Self::collide_bounding_box_legacy(desired, player_bb, &boxes, order);
            let moving_into_ground_real =
                res.y != desired.y && (desired.y < 0.0 || client_vel_y < 0.0);
            let moving_into_ground = last_on_ground || moving_into_ground_real;
            let mut did_step = false;

            if !disallow_stepping
                && step_up_height > 0.0_f32
                && moving_into_ground
                && (res.x != desired.x || res.z != desired.z)
            {
                let start_box = if moving_into_ground_real {
                    player_bb.offset(0.0, res.y, 0.0)
                } else {
                    player_bb
                };
                let mut offset_box =
                    start_box.expand_to_coordinate(desired.x, f64::from(step_up_height), desired.z);
                if !moving_into_ground_real {
                    offset_box = offset_box.expand_to_coordinate(0.0, -1.0E-5_f32 as f64, 0.0);
                }
                let mut step_boxes = Vec::new();
                let _ = Self::get_collision_boxes(
                    world,
                    offset_box,
                    last_pos.x,
                    last_pos.y,
                    last_pos.z,
                    is_sneaking,
                    wearing_leather_boots,
                    fall_distance,
                    in_vehicle,
                    false,
                    &mut step_boxes,
                );
                let heights = Self::collect_step_heights(
                    start_box,
                    &step_boxes,
                    step_up_height,
                    res.y as f32,
                );
                let base_h_sq = res.horiz_length_sq();
                for h in heights {
                    let cand = Self::collide_bounding_box_legacy(
                        Vec3d::new(desired.x, f64::from(h), desired.z),
                        start_box,
                        &step_boxes,
                        order,
                    );
                    if cand.horiz_length_sq() > base_h_sq {
                        res = cand.add_xyz(0.0, -(player_bb.min_y - start_box.min_y), 0.0);
                        did_step = true;
                        break;
                    }
                }
            }

            let acc = res.distance_sq(best_theoretical);
            if acc < best_acc {
                best_acc = acc;
                best_res = res;
                stepped = did_step;
            }
            if best_acc < 1.0E-10 || zero_count >= 2 {
                break;
            }
        }
        (best_res, stepped)
    }

    #[must_use]
    pub fn is_climbable_block(name: &str) -> bool {
        matches!(
            name,
            "ladder"
                | "vine"
                | "scaffolding"
                | "weeping_vines"
                | "weeping_vines_plant"
                | "twisting_vines"
                | "twisting_vines_plant"
                | "cave_vines"
                | "cave_vines_plant"
        )
    }

    #[must_use]
    pub fn trapdoor_usable_as_ladder(
        world: &CompensatedWorld,
        x: i32,
        y: i32,
        z: i32,
        block: &'static Block,
        state_id: pumpkin_data::BlockStateId,
    ) -> bool {
        if !block.name.ends_with("_trapdoor") {
            return false;
        }
        if !matches!(
            block.get_property(state_id, PropertyKey::Open),
            Some(Property::Open(true))
        ) {
            return false;
        }
        let below_id = world.get_block_state_id(x, y - 1, z);
        let below_block = below_id.to_block();
        if below_block.name != "ladder" {
            return false;
        }
        let trap_facing = block.get_property(state_id, PropertyKey::Facing);
        let ladder_facing = below_block.get_property(below_id, PropertyKey::Facing);
        trap_facing.is_some() && trap_facing == ladder_facing
    }

    #[must_use]
    pub fn on_climbable(
        world: &CompensatedWorld,
        x: f64,
        y: f64,
        z: f64,
        is_gliding: bool,
    ) -> bool {
        let bx = GrimMath::floor(x);
        let by = GrimMath::floor(y);
        let bz = GrimMath::floor(z);
        let state_id = world.get_block_state_id(bx, by, bz);
        let block = state_id.to_block();
        // Vanilla 1.21.11+ `minecraft:can_glide_through` tag (vines only, not ladders/scaffolding).
        if is_gliding
            && matches!(
                block.name,
                "vine"
                    | "twisting_vines"
                    | "twisting_vines_plant"
                    | "weeping_vines"
                    | "weeping_vines_plant"
                    | "cave_vines"
                    | "cave_vines_plant"
            )
        {
            return false;
        }
        if Self::is_climbable_block(block.name) {
            return true;
        }
        Self::trapdoor_usable_as_ladder(world, bx, by, bz, block, state_id)
    }

    /// `StuckSpeed.checkStuckSpeed`.
    #[must_use]
    pub fn check_stuck_speed(
        world: &CompensatedWorld,
        player_bb: Aabb,
        pos: Vec3d,
        expand: f64,
        is_living: bool,
        has_weaving: bool,
    ) -> u8 {
        let box_ = player_bb.expand_uniform(expand);
        let min_x = GrimMath::floor(box_.min_x);
        let min_y = GrimMath::floor(box_.min_y);
        let min_z = GrimMath::floor(box_.min_z);
        let max_x = GrimMath::floor(box_.max_x);
        let max_y = GrimMath::floor(box_.max_y);
        let max_z = GrimMath::floor(box_.max_z);
        if world.are_chunks_unloaded_at(min_x, min_y, min_z, max_x, max_y, max_z) {
            return 0;
        }
        let pbx = GrimMath::floor(pos.x);
        let pby = GrimMath::floor(pos.y);
        let pbz = GrimMath::floor(pos.z);
        let mut mask = 0_u8;
        for x in min_x..=max_x {
            for y in min_y..=max_y {
                for z in min_z..=max_z {
                    match world.get_block(x, y, z).name {
                        "cobweb" => {
                            if is_living && has_weaving {
                                mask |= StuckSpeed::COBWEB_WEAVING.index;
                            } else {
                                mask |= StuckSpeed::COBWEB.index;
                            }
                        }
                        "sweet_berry_bush" if is_living => {
                            mask |= StuckSpeed::SWEET_BERRY_BUSH.index;
                        }
                        "powder_snow" if x == pbx && y == pby && z == pbz => {
                            mask |= StuckSpeed::POWDER_SNOW.index;
                        }
                        _ => {}
                    }
                }
            }
        }
        mask
    }

    #[must_use]
    pub fn slow_could_point_three_hit_ground(
        world: &CompensatedWorld,
        x: f64,
        y: f64,
        z: f64,
        threshold: f64,
    ) -> bool {
        let bb = Aabb::from_pos_size(x, y, z, 0.6, 0.06);
        let last = Vec3d::new(x, y, z);
        for (dx, dz) in [
            (threshold, threshold),
            (-threshold, threshold),
            (threshold, -threshold),
            (-threshold, -threshold),
        ] {
            let (res, _) = Self::collide(
                world,
                bb,
                last,
                Vec3d::ZERO,
                Vec3d::new(dx, -threshold, dz),
                -threshold,
                0.0,
                false,
                false,
                false,
                false,
                0.0,
                false,
                true,
            );
            if res.y != -threshold {
                return true;
            }
        }
        false
    }

    #[must_use]
    pub fn is_above_ground(
        world: &CompensatedWorld,
        bb: Aabb,
        last_pos: Vec3d,
        last_on_ground: bool,
        fall_distance: f64,
        max_up_step: f32,
    ) -> bool {
        if last_on_ground {
            return true;
        }
        let step = f64::from(max_up_step);
        fall_distance < step
            && !Self::can_fall_at_least(world, bb, last_pos, 0.0, 0.0, step - fall_distance)
    }

    #[must_use]
    pub fn can_fall_at_least(
        world: &CompensatedWorld,
        bb: Aabb,
        last_pos: Vec3d,
        dx: f64,
        dz: f64,
        height: f64,
    ) -> bool {
        let probe = Aabb::new(
            bb.min_x + COLLISION_EPSILON + dx,
            bb.min_y - height - COLLISION_EPSILON,
            bb.min_z + COLLISION_EPSILON + dz,
            bb.max_x - COLLISION_EPSILON + dx,
            bb.min_y - COLLISION_EPSILON,
            bb.max_z - COLLISION_EPSILON + dz,
        );
        Self::is_empty(world, probe, last_pos.x, last_pos.y, last_pos.z, false, false, 0.0, false)
    }

    /// `Collisions.maybeBackOffFromEdge` (returns clamped `(dx, dz)`).
    #[must_use]
    pub fn maybe_back_off_from_edge(
        world: &CompensatedWorld,
        bb: Aabb,
        last_pos: Vec3d,
        mut dx: f64,
        mut dz: f64,
        max_up_step: f32,
        last_on_ground: bool,
        fall_distance: f64,
    ) -> (f64, f64) {
        if !Self::is_above_ground(world, bb, last_pos, last_on_ground, fall_distance, max_up_step) {
            return (dx, dz);
        }
        let step = f64::from(max_up_step);
        let step_down = |v: f64| {
            if (0.0..=0.05).contains(&v) {
                0.0
            } else if (-0.05..0.0).contains(&v) {
                0.0
            } else if v > 0.0 {
                v - 0.05
            } else {
                v + 0.05
            }
        };
        while dx != 0.0 && Self::can_fall_at_least(world, bb, last_pos, dx, 0.0, step) {
            dx = step_down(dx);
        }
        while dz != 0.0 && Self::can_fall_at_least(world, bb, last_pos, 0.0, dz, step) {
            dz = step_down(dz);
        }
        while dx != 0.0 && dz != 0.0 && Self::can_fall_at_least(world, bb, last_pos, dx, dz, step) {
            dx = step_down(dx);
            dz = step_down(dz);
        }
        (dx, dz)
    }

    /// `MainSupportingBlockPosFinder`.
    #[must_use]
    pub fn find_main_supporting_block(
        world: &CompensatedWorld,
        bb: Aabb,
        is_on_ground: bool,
        last_supporting: MainSupportingBlockData,
        last_movement: Option<Vec3d>,
    ) -> MainSupportingBlockData {
        if !is_on_ground {
            return MainSupportingBlockData::AIR_OFF_GROUND;
        }
        let probe = Aabb::new(bb.min_x, bb.min_y - 1.0E-6, bb.min_z, bb.max_x, bb.min_y, bb.max_z);
        let find_in = |search_box: Aabb| -> Option<BlockPos> {
            let mut best: Option<BlockPos> = None;
            let mut best_dist = f64::MAX;
            let min_x = GrimMath::floor(search_box.min_x);
            let min_y = GrimMath::floor(search_box.min_y);
            let min_z = GrimMath::floor(search_box.min_z);
            let max_x = GrimMath::floor(search_box.max_x);
            let max_y = GrimMath::floor(search_box.max_y);
            let max_z = GrimMath::floor(search_box.max_z);
            let center = search_box.center();
            for y in min_y..=max_y {
                for z in min_z..=max_z {
                    for x in min_x..=max_x {
                        let st = world.get_block_state(x, y, z);
                        let pos = BlockPos::new(x, y, z);
                        let hit = st.get_block_collision_shapes_at(&pos).any(|s| {
                            Aabb::from_pumpkin(s)
                                .offset(f64::from(x), f64::from(y), f64::from(z))
                                .is_intersected(search_box)
                        });
                        if hit {
                            let d = center.distance_sq(Vec3d::new(
                                f64::from(x) + 0.5,
                                f64::from(y) + 0.5,
                                f64::from(z) + 0.5,
                            ));
                            if d < best_dist
                                || (d == best_dist
                                    && best.is_some_and(|b| {
                                        if y < b.0.y {
                                            true
                                        } else {
                                            let sum = (b.0.x - x) + (b.0.z - z);
                                            if sum == 0 {
                                                b.0.x - x < 0
                                            } else {
                                                sum < 0
                                            }
                                        }
                                    }))
                            {
                                best_dist = d;
                                best = Some(pos);
                            }
                        }
                    }
                }
            }
            best
        };

        let found = find_in(probe).or_else(|| {
            if !last_supporting.last_on_ground_and_no_block()
                && let Some(mv) = last_movement
            {
                find_in(probe.offset(-mv.x, 0.0, -mv.z))
            } else {
                None
            }
        });
        MainSupportingBlockData {
            block_pos: found,
            on_ground: true,
        }
    }

    /// Context passed into `BlockEffectsResolverV1_21_10` + `on_inside_block`.
    pub fn apply_block_effects_v1_21_10(
        world: &CompensatedWorld,
        movements: &[Movement],
        pose_width: f32,
        pose_height: f32,
        is_living: bool,
        has_weaving: bool,
        is_boat: bool,
        only_apply_velocity: bool,
        on_ground: bool,
        player_pos: Vec3d,
        client_velocity: &mut Vec3d,
        fall_distance: &mut f64,
        stuck_speed: &mut StuckSpeed,
        intersected_portal: &mut bool,
        touched_water_while_moving: &mut bool,
    ) {
        let mut visited: HashSet<i64> = HashSet::new();
        for mv in movements {
            let dir = mv.to - mv.from;
            let far_enough = mv.from.distance_sq(mv.to) > GrimMath::square(0.999_990_000_000_252_6);
            let bb = Aabb::from_pos_size(mv.to.x, mv.to.y, mv.to.z, pose_width, pose_height)
                .expand_uniform(-(1.0E-5_f32 as f64));
            let positions = if dir.length_sq() < f64::from(GrimMath::square_f32(1.0E-5_f32)) {
                bb.between_closed()
            } else {
                let mut v = bb.offset(-dir.x, -dir.y, -dir.z).between_corners_in_direction(dir);
                v.extend(bb.between_corners_in_direction(dir));
                v
            };

            let mut budget = 16_i32;
            for bp in positions {
                if budget <= 0 {
                    break;
                }
                let key = GrimMath::as_long(bp.0.x, bp.0.y, bp.0.z);
                if !visited.insert(key) {
                    continue;
                }
                budget -= 1;
                let magic = far_enough || bb.is_intersected(Aabb::unit_at(bp.0.x, bp.0.y, bp.0.z));
                let st = world.get_block_state(bp.0.x, bp.0.y, bp.0.z);
                if !only_apply_velocity && !*touched_water_while_moving {
                    let wh = world.get_water_fluid_level_at(bp.0.x, bp.0.y, bp.0.z);
                    if wh > 0.0_f32 {
                        *touched_water_while_moving = true;
                    }
                }
                Self::on_inside_block(
                    world,
                    bp,
                    st,
                    magic,
                    pose_width,
                    is_living,
                    has_weaving,
                    is_boat,
                    only_apply_velocity,
                    on_ground,
                    player_pos,
                    client_velocity,
                    fall_distance,
                    stuck_speed,
                    intersected_portal,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_inside_block(
        world: &CompensatedWorld,
        pos: BlockPos,
        state: &'static BlockState,
        magic: bool,
        pose_width: f32,
        is_living: bool,
        has_weaving: bool,
        is_boat: bool,
        only_apply_velocity: bool,
        on_ground: bool,
        player_pos: Vec3d,
        vel: &mut Vec3d,
        fall_distance: &mut f64,
        stuck_speed: &mut StuckSpeed,
        intersected_portal: &mut bool,
    ) {
        let name = state.id.to_block().name;
        match name {
            "nether_portal" => {
                *intersected_portal = true;
            }
            "cobweb" if !only_apply_velocity => {
                *stuck_speed = if is_living && has_weaving {
                    StuckSpeed::COBWEB_WEAVING
                } else {
                    StuckSpeed::COBWEB
                };
            }
            "sweet_berry_bush" if !only_apply_velocity && is_living => {
                *stuck_speed = StuckSpeed::SWEET_BERRY_BUSH;
            }
            "powder_snow"
                if !only_apply_velocity
                    && pos.0.x == GrimMath::floor(player_pos.x)
                    && pos.0.y == GrimMath::floor(player_pos.y)
                    && pos.0.z == GrimMath::floor(player_pos.z) =>
            {
                *stuck_speed = StuckSpeed::POWDER_SNOW;
            }
            "bubble_column" if magic => {
                let above_air = world.get_block_state(pos.0.x, pos.0.y + 1, pos.0.z).is_air();
                let is_drag = matches!(
                    state.id.to_block().get_property(state.id, PropertyKey::Drag),
                    Some(Property::Drag(true))
                );
                if is_boat {
                    if !above_air {
                        vel.y = if is_drag {
                            (-0.3_f64).max(vel.y - 0.03)
                        } else {
                            0.7_f64.min(vel.y + 0.06)
                        };
                    }
                } else if above_air {
                    vel.y = if is_drag {
                        (-0.9_f64).max(vel.y - 0.03)
                    } else {
                        1.8_f64.min(vel.y + 0.1)
                    };
                } else {
                    vel.y = if is_drag {
                        (-0.3_f64).max(vel.y - 0.03)
                    } else {
                        0.7_f64.min(vel.y + 0.06)
                    };
                }
                if !only_apply_velocity {
                    *fall_distance = 0.0;
                }
            }
            "honey_block" => {
                let old_dy = vel.y / (0.98_f32 as f64) + 0.08;
                let sliding = !on_ground
                    && player_pos.y <= f64::from(pos.0.y) + 0.9375 - COLLISION_EPSILON
                    && old_dy < -0.08
                    && ((f64::from(pos.0.x) + 0.5 - player_pos.x).abs() + COLLISION_EPSILON
                        > 0.4375 + f64::from(pose_width) / 2.0
                        || (f64::from(pos.0.z) + 0.5 - player_pos.z).abs() + COLLISION_EPSILON
                            > 0.4375 + f64::from(pose_width) / 2.0);
                if sliding {
                    if old_dy < -0.13 {
                        let d0 = -0.05 / old_dy;
                        vel.x *= d0;
                        vel.z *= d0;
                    }
                    vel.y = (-0.05 - 0.08) * (0.98_f32 as f64);
                }
                if !only_apply_velocity {
                    *fall_distance = 0.0;
                }
            }
            _ => {}
        }
    }
}

/// `BlockBreakSpeed` calculation for `FastBreak`, `WrongBreak`, and instant-break prediction.
pub struct BlockBreakSpeed;

impl BlockBreakSpeed {
    #[must_use]
    pub fn get_block_damage(
        block: &'static Block,
        is_creative: bool,
        held_item_name: &str,
        mining_efficiency_attr: f64,
        block_break_speed_attr: f64,
        submerged_mining_speed_attr: f64,
        haste_or_conduit_amp: Option<i32>,
        mining_fatigue_amp: Option<i32>,
        eye_in_water: bool,
        on_ground: bool,
    ) -> f32 {
        if is_creative {
            return if matches!(
                held_item_name,
                "wooden_sword"
                    | "stone_sword"
                    | "iron_sword"
                    | "golden_sword"
                    | "diamond_sword"
                    | "netherite_sword"
                    | "trident"
                    | "debug_stick"
                    | "mace"
            ) {
                0.0_f32
            } else {
                1.0_f32
            };
        }
        let hardness = block.hardness;
        if hardness < 0.0_f32 {
            return 0.0_f32;
        }
        if hardness == 0.0_f32 {
            return 1.0_f32;
        }

        let mut speed = 1.0_f32;
        let mut can_harvest = !block.default_state.tool_required();

        if held_item_name.ends_with("_pickaxe") || held_item_name.ends_with("_axe") || held_item_name.ends_with("_shovel") || held_item_name.ends_with("_hoe") {
            let tier_speed = if held_item_name.starts_with("wooden_") {
                2.0_f32
            } else if held_item_name.starts_with("stone_") {
                4.0_f32
            } else if held_item_name.starts_with("iron_") {
                6.0_f32
            } else if held_item_name.starts_with("diamond_") {
                8.0_f32
            } else if held_item_name.starts_with("golden_") {
                12.0_f32
            } else if held_item_name.starts_with("netherite_") {
                9.0_f32
            } else {
                1.0_f32
            };
            speed = tier_speed;
            can_harvest = true;
        } else if held_item_name == "shears" {
            if block.name == "cobweb" || block.name.ends_with("_leaves") {
                speed = 15.0_f32;
                can_harvest = block.name == "cobweb";
            } else if block.name.ends_with("_wool") {
                speed = 5.0_f32;
            }
        } else if held_item_name.ends_with("_sword") && block.name == "cobweb" {
            speed = 15.0_f32;
            can_harvest = true;
        }

        if speed > 1.0_f32 {
            speed += mining_efficiency_attr as f32;
        }
        if let Some(level) = haste_or_conduit_amp {
            speed *= 1.0_f32 + (level + 1) as f32 * 0.2_f32;
        }
        if let Some(level) = mining_fatigue_amp {
            speed *= 0.3_f32.powi(level + 1);
        }
        speed *= block_break_speed_attr as f32;
        if eye_in_water {
            speed *= submerged_mining_speed_attr as f32;
        }
        if !on_ground {
            speed /= 5.0_f32;
        }
        if speed <= 0.0_f32 {
            return 0.0_f32;
        }
        (speed / hardness) / if can_harvest { 30.0_f32 } else { 100.0_f32 }
    }
}
