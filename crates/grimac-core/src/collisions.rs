//! World collision queries, step-up collection, 1.21.10+/26.4 `BlockEffectsResolver`,
//! `BlockProperties` (reading `pumpkin_data::Block`), `JumpPower`, `Riptide`,
//! `FluidFallingAdjustedMovement`, `MainSupportingBlockPosFinder`, and `BlockBreakSpeed`.

use std::collections::HashSet;

use pumpkin_data::block_state::BlockState;
use pumpkin_data::effect::StatusEffect;
use pumpkin_data::tag::{Block as BlockTag, Taggable};
use pumpkin_data::{Block, Property, PropertyKey};
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::version::JavaMinecraftVersion;

use crate::data::{MainSupportingBlockData, Movement, StuckSpeed};
use crate::math::{Aabb, Axis, COLLISION_EPSILON, GrimMath, ReachUtils, TrigHandler, Vec3d};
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

/// Vanilla status effect numeric IDs (0-indexed `pumpkin_data::effect::StatusEffect` registry IDs!).
pub mod effect_ids {
    use super::StatusEffect;

    pub const SPEED: i32 = StatusEffect::SPEED.id as i32;
    pub const SLOWNESS: i32 = StatusEffect::SLOWNESS.id as i32;
    pub const HASTE: i32 = StatusEffect::HASTE.id as i32;
    pub const MINING_FATIGUE: i32 = StatusEffect::MINING_FATIGUE.id as i32;
    pub const JUMP_BOOST: i32 = StatusEffect::JUMP_BOOST.id as i32;
    pub const BLINDNESS: i32 = StatusEffect::BLINDNESS.id as i32;
    pub const LEVITATION: i32 = StatusEffect::LEVITATION.id as i32;
    pub const SLOW_FALLING: i32 = StatusEffect::SLOW_FALLING.id as i32;
    pub const CONDUIT_POWER: i32 = StatusEffect::CONDUIT_POWER.id as i32;
    pub const DOLPHINS_GRACE: i32 = StatusEffect::DOLPHINS_GRACE.id as i32;
    pub const WEAVING: i32 = StatusEffect::WEAVING.id as i32;
}

/// Static block property lookups backed by `pumpkin_data::Block` & `BlockState`.
pub struct BlockProperties;

impl BlockProperties {
    #[must_use]
    pub fn modified_friction_versioned(
        base: f32,
        friction_modifier: f32,
        client_version: JavaMinecraftVersion,
    ) -> f32 {
        if client_version < JavaMinecraftVersion::V_26_2 {
            return base;
        }
        (1.0_f32 - (1.0_f32 - base) * friction_modifier).clamp(0.0_f32, 1.0_f32)
    }

    #[must_use]
    pub fn modified_friction(base: f32, friction_modifier: f32) -> f32 {
        Self::modified_friction_versioned(base, friction_modifier, JavaMinecraftVersion::V_26_4_1)
    }

    #[must_use]
    pub fn modified_air_drag_versioned(
        base: f32,
        air_drag_modifier: f32,
        client_version: JavaMinecraftVersion,
    ) -> f32 {
        if client_version < JavaMinecraftVersion::V_26_2 {
            return base;
        }
        (1.0_f32 - (1.0_f32 - base) * air_drag_modifier).clamp(0.0_f32, 1.0_f32)
    }

    #[must_use]
    pub fn modified_air_drag(base: f32, air_drag_modifier: f32) -> f32 {
        Self::modified_air_drag_versioned(base, air_drag_modifier, JavaMinecraftVersion::V_26_4_1)
    }

    /// Version-exact `BlockProperties.getFrictionInfluencedSpeed`.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn friction_influenced_speed_versioned(
        block_friction: f32,
        speed: f64,
        last_on_ground: bool,
        in_rideable_air_vehicle: bool,
        is_flying: bool,
        fly_speed: f32,
        is_sprinting: bool,
        friction_modifier: f32,
        client_version: JavaMinecraftVersion,
    ) -> f32 {
        if last_on_ground {
            let bf = Self::modified_friction_versioned(block_friction, friction_modifier, client_version);
            if client_version >= JavaMinecraftVersion::V_26_2 && bf <= 0.6_f32 {
                speed as f32
            } else if client_version >= JavaMinecraftVersion::V_1_14 {
                (speed as f32) * (0.216_000_02_f32 / (bf * bf * bf))
            } else {
                let f = bf * 0.91_f32;
                let accel = if client_version < JavaMinecraftVersion::V_1_13 {
                    0.162_771_36_f32
                } else {
                    0.162_771_37_f32
                };
                (speed as f32) * (accel / (f * f * f))
            }
        } else if in_rideable_air_vehicle {
            (speed as f32) * 0.1_f32
        } else if is_flying {
            fly_speed * 20.0_f32 * if is_sprinting { 0.1_f32 } else { 0.05_f32 }
        } else if is_sprinting {
            if client_version >= JavaMinecraftVersion::V_1_19_4 {
                0.025_999_999_f32
            } else if client_version >= JavaMinecraftVersion::V_1_18_2 {
                0.02_f32 + 0.006_f32
            } else {
                (f64::from(0.02_f32) + 0.005_999_999_865_889_549_f64) as f32
            }
        } else {
            0.02_f32
        }
    }

    /// 26.2+/26.4.1 `BlockProperties.getFrictionInfluencedSpeed`.
    #[allow(clippy::too_many_arguments)]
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
        Self::friction_influenced_speed_versioned(
            block_friction,
            speed,
            last_on_ground,
            in_vehicle,
            is_flying,
            fly_speed,
            is_sprinting,
            friction_modifier,
            JavaMinecraftVersion::V_26_4_1,
        )
    }

    /// Version-exact `BlockProperties.getMaterialFriction`.
    #[must_use]
    pub fn material_friction_versioned(
        block: &'static Block,
        client_version: JavaMinecraftVersion,
    ) -> f32 {
        match block.name {
            "blue_ice" => {
                if client_version < JavaMinecraftVersion::V_1_13 {
                    0.98_f32
                } else {
                    0.989_f32
                }
            }
            "ice" | "packed_ice" | "frosted_ice" | "brittle_ice" => 0.98_f32,
            "packed_ice_bricks" | "chiseled_packed_ice" => {
                if client_version < JavaMinecraftVersion::V_26_4 {
                    0.98_f32
                } else {
                    block.slipperiness
                }
            }
            "slime_block" => {
                if client_version < JavaMinecraftVersion::V_1_8 {
                    0.6_f32
                } else {
                    0.8_f32
                }
            }
            "honey_block" => {
                if client_version < JavaMinecraftVersion::V_1_15 {
                    0.8_f32
                } else {
                    block.slipperiness
                }
            }
            _ => block.slipperiness,
        }
    }

    /// `BlockProperties.getMaterialFriction` reading `pumpkin_data::Block::slipperiness`.
    #[must_use]
    pub fn material_friction(block: &'static Block) -> f32 {
        Self::material_friction_versioned(block, JavaMinecraftVersion::V_26_4_1)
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
            let is_fence = b.name.ends_with("_fence");
            let is_wall_or_gate =
                b.name.ends_with("_wall") || b.name.ends_with("_fence_gate");
            if is_wall_or_gate || (is_fence && search_below <= 0.5_f32) {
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
        GrimMath::lerp(f64::from(movement_efficiency), f64::from(factor), 1.0) as f32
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
        let below = Self::get_on_pos(pos, supporting, world, 0.500_001_f32);
        world.get_block_pos(below).name == "honey_block"
    }

    /// `BlockProperties.getBlockBounceRestitution` across `1.21.4..=26.4.1`.
    #[must_use]
    pub fn bounce_restitution_versioned(
        block: &'static Block,
        client_version: JavaMinecraftVersion,
    ) -> f32 {
        match block.name {
            "slime_block" => {
                if client_version < JavaMinecraftVersion::V_1_8 {
                    0.0_f32
                } else {
                    1.0_f32
                }
            }
            "honey_block" => {
                if client_version >= JavaMinecraftVersion::V_1_8
                    && client_version <= JavaMinecraftVersion::V_1_14_4
                {
                    1.0_f32
                } else {
                    0.0_f32
                }
            }
            "straw_bed" => {
                if client_version >= JavaMinecraftVersion::V_26_3 {
                    0.0_f32
                } else if client_version >= JavaMinecraftVersion::V_26_2 {
                    0.75_f32
                } else if client_version >= JavaMinecraftVersion::V_1_12 {
                    0.66_f32
                } else {
                    0.0_f32
                }
            }
            "shelf_mushroom" => {
                if client_version >= JavaMinecraftVersion::V_26_3 {
                    0.75_f32
                } else {
                    0.0_f32
                }
            }
            name if name.ends_with("_bed") => {
                if client_version >= JavaMinecraftVersion::V_26_2 {
                    0.75_f32
                } else if client_version >= JavaMinecraftVersion::V_1_12 {
                    0.66_f32
                } else {
                    0.0_f32
                }
            }
            _ => {
                if client_version >= JavaMinecraftVersion::V_26_2 {
                    block.bounce_restitution
                } else {
                    0.0_f32
                }
            }
        }
    }

    /// `26.4.1` wrapper for `bounce_restitution_versioned`.
    #[must_use]
    pub fn bounce_restitution(block: &'static Block) -> f32 {
        Self::bounce_restitution_versioned(block, JavaMinecraftVersion::V_26_4_1)
    }

    /// `BlockTags.SUPPRESSES_BOUNCE` (`26.2+`: honey_block).
    #[must_use]
    pub fn suppresses_bounce(block: &'static Block, client_version: JavaMinecraftVersion) -> bool {
        client_version >= JavaMinecraftVersion::V_26_2 && block.name == "honey_block"
    }

    /// 26.2+ horizontal collision bounce formula.
    #[must_use]
    pub fn velocity_after_horizontal_collision(vel: f64, bounciness: f32) -> f64 {
        -vel * f64::from(bounciness)
    }

    /// Version-exact vertical collision bounce formula (`<26.2`, `26.2`, `>=26.3`).
    #[must_use]
    pub fn velocity_after_vertical_collision_versioned(
        vel: f64,
        move_y: f64,
        restitution: f32,
        effective_gravity: f64,
        air_drag_modifier: f32,
        client_version: JavaMinecraftVersion,
    ) -> f64 {
        if restitution <= 0.0_f32 {
            return 0.0;
        }
        if client_version < JavaMinecraftVersion::V_26_2 {
            return -vel * f64::from(restitution);
        }
        let suppressed_by_gravity = if client_version == JavaMinecraftVersion::V_26_2 {
            vel < 0.0 && -vel < effective_gravity
        } else {
            vel < 0.0 && -vel <= effective_gravity
        };
        if suppressed_by_gravity {
            return 0.0;
        }
        let p = if vel == 0.0 { 0.0 } else { move_y / vel };
        let drag = f64::from(Self::modified_air_drag(0.98_f32, air_drag_modifier));
        (p * effective_gravity - vel) * GrimMath::lerp(p, 1.0, drag) * f64::from(restitution)
    }

    /// `26.4.1` wrapper for `velocity_after_vertical_collision_versioned`.
    #[must_use]
    pub fn velocity_after_vertical_collision(
        vel: f64,
        move_y: f64,
        restitution: f32,
        effective_gravity: f64,
        air_drag_modifier: f32,
    ) -> f64 {
        Self::velocity_after_vertical_collision_versioned(
            vel,
            move_y,
            restitution,
            effective_gravity,
            air_drag_modifier,
            JavaMinecraftVersion::V_26_4_1,
        )
    }

    #[must_use]
    pub fn effective_gravity_versioned(
        vy: f64,
        base_gravity: f64,
        has_slow_falling: bool,
        client_version: JavaMinecraftVersion,
    ) -> f64 {
        if vy <= 0.0 && has_slow_falling {
            if client_version < JavaMinecraftVersion::V_1_20_5 {
                0.01
            } else {
                base_gravity.min(0.01)
            }
        } else {
            base_gravity
        }
    }

    #[must_use]
    pub fn effective_gravity(vy: f64, base_gravity: f64, has_slow_falling: bool) -> f64 {
        Self::effective_gravity_versioned(
            vy,
            base_gravity,
            has_slow_falling,
            JavaMinecraftVersion::V_26_4_1,
        )
    }
}

/// Version-exact `FluidFallingAdjustedMovement.getFluidFallingAdjustedMovement`
/// (`FluidFallingAdjustedMovement.java:16-19`: `< 1.14` uses `vel.y < 0.0` instead of `is_falling`).
#[must_use]
pub fn fluid_falling_adjusted_movement_versioned(
    gravity: f64,
    is_falling: bool,
    vel: Vec3d,
    has_gravity: bool,
    is_sprinting: bool,
    client_version: JavaMinecraftVersion,
) -> Vec3d {
    if !has_gravity || is_sprinting {
        return vel;
    }
    let falling = if client_version >= JavaMinecraftVersion::V_1_14 {
        is_falling
    } else {
        vel.y < 0.0
    };
    let new_y = if falling && (vel.y - 0.005).abs() >= 0.003 && (vel.y - gravity / 16.0).abs() < 0.003 {
        -0.003
    } else {
        vel.y - gravity / 16.0
    };
    vel.with_y(new_y)
}

/// `FluidFallingAdjustedMovement` (1.14+ / 26.4.1).
#[must_use]
pub fn fluid_falling_adjusted_movement(
    gravity: f64,
    is_falling: bool,
    vel: Vec3d,
    has_gravity: bool,
    is_sprinting: bool,
) -> Vec3d {
    fluid_falling_adjusted_movement_versioned(
        gravity,
        is_falling,
        vel,
        has_gravity,
        is_sprinting,
        JavaMinecraftVersion::V_26_4_1,
    )
}

/// Version-exact `JumpPower.jumpFromGround` (`JumpPower.java:18-56`).
#[allow(clippy::too_many_arguments)]
pub fn jump_from_ground_versioned(
    vel: &mut Vec3d,
    jump_strength: f32,
    on_honey: bool,
    jump_boost_amp: Option<i32>,
    is_sprinting: bool,
    yaw: f32,
    trig: &TrigHandler,
    client_version: JavaMinecraftVersion,
) {
    let base_strength = if client_version < JavaMinecraftVersion::V_1_20_5 {
        0.42_f32
    } else {
        jump_strength
    };
    let mut jump_power = base_strength * if on_honey { 0.5_f32 } else { 1.0_f32 };
    if client_version < JavaMinecraftVersion::V_1_14 {
        let mut jump_velocity = f64::from(jump_power);
        if let Some(amp) = jump_boost_amp {
            jump_velocity += f64::from((amp + 1) as f32 * 0.1_f32);
        }
        vel.y = jump_velocity;
    } else {
        if let Some(amp) = jump_boost_amp {
            jump_power += 0.1_f32 * (amp + 1) as f32;
        }
        if client_version >= JavaMinecraftVersion::V_1_20_5 && jump_power <= 1.0E-5_f32 {
            return;
        }
        vel.y = if client_version < JavaMinecraftVersion::V_1_21_2 {
            f64::from(jump_power)
        } else {
            vel.y.max(f64::from(jump_power))
        };
    }
    if is_sprinting {
        let rad = GrimMath::radians(yaw);
        if client_version >= JavaMinecraftVersion::V_1_20_5 {
            vel.x += f64::from(-trig.sin(rad)) * 0.2;
            vel.z += f64::from(trig.cos(rad)) * 0.2;
        } else {
            vel.x += f64::from(-trig.sin(rad) * 0.2_f32);
            vel.z += f64::from(trig.cos(rad) * 0.2_f32);
        }
    }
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
    jump_from_ground_versioned(
        vel,
        jump_strength,
        on_honey,
        jump_boost_amp,
        is_sprinting,
        yaw,
        trig,
        JavaMinecraftVersion::V_26_4_1,
    );
}

/// `Riptide.getRiptideVelocity` (exact `f32` intermediate math matching `Riptide.java:29-43`).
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
    let x = -trig.sin(yaw_rad) * pc;
    let y = -trig.sin(pitch_rad);
    let z = trig.cos(yaw_rad) * pc;
    let len = f64::from(x * x + y * y + z * z).sqrt() as f32;
    if len == 0.0_f32 {
        return Vec3d::ZERO;
    }
    let mult = 3.0_f32 * ((1.0_f32 + riptide_level as f32) / 4.0_f32) / len;
    Vec3d::new(
        f64::from(x * mult),
        if vertical_collision { 0.0 } else { f64::from(y * mult) },
        f64::from(z * mult),
    )
}

/// `Collisions` engine backed directly by `pumpkin_data::BlockState::get_block_collision_shapes_at`.
pub struct Collisions;

impl Collisions {
    #[must_use]
    fn shape_exceeds_cube(name: &str) -> bool {
        name.ends_with("_fence")
            || name.ends_with("_fence_gate")
            || name.ends_with("_wall")
            || name == "piston_head"
            || name == "moving_piston"
            || name.ends_with("shulker_box")
            || name == "lectern"
            || name == "bamboo"
            || name == "scaffolding"
            || name == "sniffer_egg"
            || name == "pitcher_crop"
    }

    /// `Collisions.addWorldBorder`: returns `true` if `only_check_collide` hit a border wall.
    pub fn add_world_border_boxes_versioned(
        world: &CompensatedWorld,
        wanted: Aabb,
        last_x: f64,
        last_z: f64,
        client_version: JavaMinecraftVersion,
        only_check_collide: bool,
        out: &mut Vec<Aabb>,
    ) -> bool {
        if client_version < JavaMinecraftVersion::V_1_8 {
            return false;
        }
        let b = &world.border;
        let min_x = b.min_x().floor();
        let max_x = b.max_x().ceil();
        let min_z = b.min_z().floor();
        let max_z = b.max_z().ceil();
        if last_x > min_x
            && last_x < max_x
            && last_z > min_z
            && last_z < max_z
            && ((last_x - min_x).abs() < 16.0
                || (max_x - last_x).abs() < 16.0
                || (last_z - min_z).abs() < 16.0
                || (max_z - last_z).abs() < 16.0)
        {
            let walls = [
                Aabb::new(min_x - 10.0, f64::NEG_INFINITY, max_z, max_x + 10.0, f64::INFINITY, max_z),
                Aabb::new(min_x - 10.0, f64::NEG_INFINITY, min_z, max_x + 10.0, f64::INFINITY, min_z),
                Aabb::new(max_x, f64::NEG_INFINITY, min_z - 10.0, max_x, f64::INFINITY, max_z + 10.0),
                Aabb::new(min_x, f64::NEG_INFINITY, min_z - 10.0, min_x, f64::INFINITY, max_z + 10.0),
            ];
            for wall in walls {
                if only_check_collide {
                    if wall.is_collided(wanted) {
                        return true;
                    }
                } else {
                    out.push(wall);
                }
            }
        }
        false
    }

    pub fn add_world_border_boxes(
        world: &CompensatedWorld,
        last_x: f64,
        last_z: f64,
        out: &mut Vec<Aabb>,
    ) {
        let _ = Self::add_world_border_boxes_versioned(
            world,
            Aabb::ZERO,
            last_x,
            last_z,
            JavaMinecraftVersion::V_26_4_1,
            false,
            out,
        );
    }

    /// Collect collision boxes for a SINGLE block `(x, y, z)` without scanning any neighbors.
    /// Returns `true` immediately when `only_check_collide && box.is_collided(wanted)`.
    #[allow(clippy::too_many_arguments)]
    pub fn get_single_block_collision_boxes(
        world: &CompensatedWorld,
        x: i32,
        y: i32,
        z: i32,
        wanted: Aabb,
        last_y: f64,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        fall_distance: f64,
        in_vehicle: bool,
        client_version: JavaMinecraftVersion,
        only_check_collide: bool,
        out: &mut Vec<Aabb>,
    ) -> bool {
        let st = world.get_block_state(x, y, z);
        if st.is_air() {
            return false;
        }
        let block = st.id.to_block();
        let pos = BlockPos::new(x, y, z);
        if block.name == "powder_snow" {
            // GrimAC `CollisionData.java:1006-1024`: `fallDistance > 2.5` is checked FIRST!
            if client_version <= JavaMinecraftVersion::V_1_16_4 {
                let b = Aabb::unit_at(x, y, z);
                return if only_check_collide {
                    b.is_collided(wanted)
                } else {
                    out.push(b);
                    false
                };
            }
            let b_opt = if fall_distance > 2.5 {
                if client_version == JavaMinecraftVersion::V_1_21_4 {
                    Some(Aabb::unit_at(x, y, z))
                } else {
                    Some(Aabb::new(
                        f64::from(x),
                        f64::from(y),
                        f64::from(z),
                        f64::from(x + 1),
                        f64::from(y) + 0.9,
                        f64::from(z + 1),
                    ))
                }
            } else if last_y > f64::from(y) + 1.0 - 1.0E-5
                && wearing_leather_boots
                && !is_sneaking
                && !in_vehicle
            {
                Some(Aabb::unit_at(x, y, z))
            } else {
                None
            };
            if let Some(b) = b_opt {
                if only_check_collide {
                    return b.is_collided(wanted);
                }
                out.push(b);
            }
            return false;
        }
        if block.name == "scaffolding" {
            let is_bottom = matches!(
                block.get_property(state_id_of(st), PropertyKey::Bottom),
                Some(Property::Bottom(true))
            );
            let distance = match block.get_property(state_id_of(st), PropertyKey::Distance) {
                Some(Property::Distance(d)) => d,
                _ => 0,
            };
            let xf = f64::from(x);
            let yf = f64::from(y);
            let zf = f64::from(z);
            if !is_sneaking && last_y > yf + 1.0 - 1.0E-5 {
                let parts = [
                    Aabb::new(xf, yf + 14.0 / 16.0, zf, xf + 1.0, yf + 1.0, zf + 1.0),
                    Aabb::new(xf, yf, zf, xf + 2.0 / 16.0, yf + 1.0, zf + 2.0 / 16.0),
                    Aabb::new(xf + 14.0 / 16.0, yf, zf, xf + 1.0, yf + 1.0, zf + 2.0 / 16.0),
                    Aabb::new(xf, yf, zf + 14.0 / 16.0, xf + 2.0 / 16.0, yf + 1.0, zf + 1.0),
                    Aabb::new(xf + 14.0 / 16.0, yf, zf + 14.0 / 16.0, xf + 1.0, yf + 1.0, zf + 1.0),
                ];
                for part in parts {
                    if only_check_collide {
                        if part.is_collided(wanted) {
                            return true;
                        }
                    } else {
                        out.push(part);
                    }
                }
            } else if distance != 0 && is_bottom && last_y > yf - 1.0E-5 {
                let bottom = Aabb::new(xf, yf, zf, xf + 1.0, yf + 2.0 / 16.0, zf + 1.0);
                if only_check_collide {
                    if bottom.is_collided(wanted) {
                        return true;
                    }
                } else {
                    out.push(bottom);
                }
            }
            return false;
        }
        if block.name == "icicle" && client_version < JavaMinecraftVersion::V_26_4 {
            let (off_x, off_z) = match (
                Block::POINTED_DRIPSTONE.default_state.get_block_collision_shapes().next(),
                Block::POINTED_DRIPSTONE
                    .default_state
                    .get_block_collision_shapes_at(&pos)
                    .next(),
            ) {
                (Some(base), Some(shifted)) => (
                    shifted.min.x - base.min.x - 0.125,
                    shifted.min.z - base.min.z - 0.125,
                ),
                _ => (0.0, 0.0),
            };
            for shape in st.get_block_collision_shapes() {
                let b = Aabb::from_pumpkin(shape).offset(
                    f64::from(x) + off_x,
                    f64::from(y),
                    f64::from(z) + off_z,
                );
                if only_check_collide {
                    if b.is_collided(wanted) {
                        return true;
                    }
                } else {
                    out.push(b);
                }
            }
            return false;
        }
        if block.name == "straw_bed" && client_version < JavaMinecraftVersion::V_26_3 {
            let b = Aabb::new(
                f64::from(x),
                f64::from(y),
                f64::from(z),
                f64::from(x + 1),
                f64::from(y) + 9.0 / 16.0,
                f64::from(z + 1),
            );
            if only_check_collide {
                return b.is_collided(wanted);
            }
            out.push(b);
            return false;
        }
        if block.name == "shelf_mushroom" && client_version < JavaMinecraftVersion::V_26_3 {
            // ViaBackwards replaces `shelf_mushroom` with `cocoa` facing the opposite direction (`CollisionData.java:703`).
            let age = match block.get_property(state_id_of(st), PropertyKey::Age) {
                Some(Property::Age(a)) => a.min(2),
                _ => 0,
            };
            let facing = match block.get_property(state_id_of(st), PropertyKey::Facing) {
                Some(Property::Facing(f)) => f,
                _ => pumpkin_data::block_properties::Facing::North,
            };
            let (x0, y0, z0, x1, y1, z1) = match (facing, age) {
                // Opposite of West => East cocoa
                (pumpkin_data::block_properties::Facing::West, 0) => (11.0, 7.0, 6.0, 15.0, 12.0, 10.0),
                (pumpkin_data::block_properties::Facing::West, 1) => (9.0, 5.0, 5.0, 15.0, 12.0, 11.0),
                (pumpkin_data::block_properties::Facing::West, _) => (7.0, 3.0, 4.0, 15.0, 12.0, 12.0),
                // Opposite of East => West cocoa
                (pumpkin_data::block_properties::Facing::East, 0) => (1.0, 7.0, 6.0, 5.0, 12.0, 10.0),
                (pumpkin_data::block_properties::Facing::East, 1) => (1.0, 5.0, 5.0, 7.0, 12.0, 11.0),
                (pumpkin_data::block_properties::Facing::East, _) => (1.0, 3.0, 4.0, 9.0, 12.0, 12.0),
                // Opposite of South => North cocoa
                (pumpkin_data::block_properties::Facing::South, 0) => (6.0, 7.0, 1.0, 10.0, 12.0, 5.0),
                (pumpkin_data::block_properties::Facing::South, 1) => (5.0, 5.0, 1.0, 11.0, 12.0, 7.0),
                (pumpkin_data::block_properties::Facing::South, _) => (4.0, 3.0, 1.0, 12.0, 12.0, 9.0),
                // Opposite of North (default) => South cocoa
                (_, 0) => (6.0, 7.0, 11.0, 10.0, 12.0, 15.0),
                (_, 1) => (5.0, 5.0, 9.0, 11.0, 12.0, 15.0),
                (_, _) => (4.0, 3.0, 7.0, 12.0, 12.0, 15.0),
            };
            let b = Aabb::new(
                f64::from(x) + x0 / 16.0,
                f64::from(y) + y0 / 16.0,
                f64::from(z) + z0 / 16.0,
                f64::from(x) + x1 / 16.0,
                f64::from(y) + y1 / 16.0,
                f64::from(z) + z1 / 16.0,
            );
            if only_check_collide {
                return b.is_collided(wanted);
            }
            out.push(b);
            return false;
        }
        if block.name == "chorus_plant" {
            for b in chorus_plant_boxes(world, x, y, z) {
                if only_check_collide {
                    if b.is_collided(wanted) {
                        return true;
                    }
                } else {
                    out.push(b);
                }
            }
            return false;
        }
        if block.name.ends_with("_fence_gate")
            && matches!(
                block.get_property(state_id_of(st), PropertyKey::Open),
                Some(Property::Open(true))
            )
        {
            return false;
        }

        for shape in st.get_block_collision_shapes_at(&pos) {
            let b = Aabb::from_pumpkin(shape).offset(f64::from(x), f64::from(y), f64::from(z));
            if only_check_collide {
                if b.is_collided(wanted) {
                    return true;
                }
            } else {
                out.push(b);
            }
        }
        false
    }

    /// Collect collision boxes intersecting `wanted`, honoring dynamic scaffolding, powder snow,
    /// chorus plant, open fence gates, version-specific bed shapes, and Tuinity `edgeCount` filtering (`Collisions.java:323-336`).
    #[allow(clippy::too_many_arguments)]
    pub fn get_collision_boxes_versioned(
        world: &CompensatedWorld,
        wanted: Aabb,
        last_x: f64,
        last_y: f64,
        last_z: f64,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        fall_distance: f64,
        in_vehicle: bool,
        client_version: JavaMinecraftVersion,
        only_check_collide: bool,
        out: &mut Vec<Aabb>,
    ) -> bool {
        if Self::add_world_border_boxes_versioned(
            world,
            wanted,
            last_x,
            last_z,
            client_version,
            only_check_collide,
            out,
        ) {
            return true;
        }
        let min_x = GrimMath::floor(wanted.min_x - COLLISION_EPSILON) - 1;
        let max_x = GrimMath::floor(wanted.max_x + COLLISION_EPSILON) + 1;
        let raw_min_y = GrimMath::floor(wanted.min_y - COLLISION_EPSILON) - 1;
        let raw_max_y = GrimMath::floor(wanted.max_y + COLLISION_EPSILON) + 1;
        let min_y = raw_min_y.max(world.min_height);
        let max_y = raw_max_y.min(world.max_height - 1);
        let min_z = GrimMath::floor(wanted.min_z - COLLISION_EPSILON) - 1;
        let max_z = GrimMath::floor(wanted.max_z + COLLISION_EPSILON) + 1;

        for x in min_x..=max_x {
            let ex = i32::from(x == min_x || x == max_x);
            for z in min_z..=max_z {
                if !world.is_chunk_loaded(x >> 4, z >> 4) {
                    continue;
                }
                let ez = i32::from(z == min_z || z == max_z);
                for y in min_y..=max_y {
                    let edge_count = ex + ez + i32::from(y == raw_min_y || y == raw_max_y);
                    if edge_count == 3 {
                        continue;
                    }
                    let st = world.get_block_state(x, y, z);
                    if st.is_air() {
                        continue;
                    }
                    let bname = st.id.to_block().name;
                    if (edge_count == 1 && !Self::shape_exceeds_cube(bname))
                        || (edge_count == 2 && bname != "piston_head")
                    {
                        continue;
                    }
                    if Self::get_single_block_collision_boxes(
                        world,
                        x,
                        y,
                        z,
                        wanted,
                        last_y,
                        is_sneaking,
                        wearing_leather_boots,
                        fall_distance,
                        in_vehicle,
                        client_version,
                        only_check_collide,
                        out,
                    ) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// `26.4.1` wrapper for `get_collision_boxes_versioned`.
    #[allow(clippy::too_many_arguments)]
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
        Self::get_collision_boxes_versioned(
            world,
            wanted,
            last_x,
            last_y,
            last_z,
            is_sneaking,
            wearing_leather_boots,
            fall_distance,
            in_vehicle,
            JavaMinecraftVersion::V_26_4_1,
            only_check_collide,
            out,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn is_empty_versioned(
        world: &CompensatedWorld,
        box_: Aabb,
        last_x: f64,
        last_y: f64,
        last_z: f64,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        fall_distance: f64,
        in_vehicle: bool,
        client_version: JavaMinecraftVersion,
    ) -> bool {
        let mut dummy = Vec::new();
        !Self::get_collision_boxes_versioned(
            world,
            box_,
            last_x,
            last_y,
            last_z,
            is_sneaking,
            wearing_leather_boots,
            fall_distance,
            in_vehicle,
            client_version,
            true,
            &mut dummy,
        )
    }

    #[allow(clippy::too_many_arguments)]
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
        Self::is_empty_versioned(
            world,
            box_,
            last_x,
            last_y,
            last_z,
            is_sneaking,
            wearing_leather_boots,
            fall_distance,
            in_vehicle,
            JavaMinecraftVersion::V_26_4_1,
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

    /// Full `Collisions.collide` matching `Collisions.java:128-186` verbatim:
    /// - Sets `*is_step_movement = true` immediately upon entering the step-up branch (sticky across axis orders).
    /// - Adds `+1.0` ground-spoof accuracy penalty when `check_ground_spoof(desired.y, res.y)` is true.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn collide_ex(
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
        client_version: JavaMinecraftVersion,
        is_step_movement: &mut bool,
        mut check_ground_spoof: impl FnMut(f64, f64, bool) -> bool,
    ) -> (Vec3d, bool) {
        if desired.is_zero() {
            return (Vec3d::ZERO, *is_step_movement);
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
        let _ = Self::get_collision_boxes_versioned(
            world,
            grab,
            last_pos.x,
            last_pos.y,
            last_pos.z,
            is_sneaking,
            wearing_leather_boots,
            fall_distance,
            in_vehicle,
            client_version,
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

        for &order in orders {
            let mut res = Self::collide_bounding_box_legacy(desired, player_bb, &boxes, order);
            let moving_into_ground_real =
                res.y != desired.y && (desired.y < 0.0 || client_vel_y < 0.0);
            let moving_into_ground = last_on_ground || moving_into_ground_real;

            if !disallow_stepping
                && step_up_height > 0.0_f32
                && moving_into_ground
                && (res.x != desired.x || res.z != desired.z)
            {
                // Verbatim `Collisions.java:136`: sticky immediately upon entering step-up branch!
                *is_step_movement = true;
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
                let _ = Self::get_collision_boxes_versioned(
                    world,
                    offset_box,
                    last_pos.x,
                    last_pos.y,
                    last_pos.z,
                    is_sneaking,
                    wearing_leather_boots,
                    fall_distance,
                    in_vehicle,
                    client_version,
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
                        break;
                    }
                }
            }

            let mut acc = res.distance_sq(best_theoretical);
            if check_ground_spoof(desired.y, res.y, *is_step_movement) {
                acc += 1.0;
            }
            if acc < best_acc {
                best_acc = acc;
                best_res = res;
            }
            if best_acc < 1.0E-10 || zero_count >= 2 {
                break;
            }
        }
        (best_res, *is_step_movement)
    }

    /// Backwards-compatible `Collisions.collide` wrapper (`26.4.1`).
    #[allow(clippy::too_many_arguments)]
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
        let mut step = false;
        Self::collide_ex(
            world,
            player_bb,
            last_pos,
            actual_movement,
            desired,
            client_vel_y,
            step_up_height,
            last_on_ground,
            is_003,
            is_sneaking,
            wearing_leather_boots,
            fall_distance,
            in_vehicle,
            disallow_stepping,
            JavaMinecraftVersion::V_26_4_1,
            &mut step,
            |_, _, _| false,
        )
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
    pub fn on_climbable_versioned(
        world: &CompensatedWorld,
        x: f64,
        y: f64,
        z: f64,
        is_gliding: bool,
        client_version: JavaMinecraftVersion,
    ) -> bool {
        let bx = GrimMath::floor(x);
        let by = GrimMath::floor(y);
        let bz = GrimMath::floor(z);
        let state_id = world.get_block_state_id(bx, by, bz);
        let block = state_id.to_block();
        // Vanilla 1.21.11+ `minecraft:can_glide_through` tag (vines only, not ladders/scaffolding).
        if client_version >= JavaMinecraftVersion::V_1_21_11
            && is_gliding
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

    #[must_use]
    pub fn on_climbable(
        world: &CompensatedWorld,
        x: f64,
        y: f64,
        z: f64,
        is_gliding: bool,
    ) -> bool {
        Self::on_climbable_versioned(world, x, y, z, is_gliding, JavaMinecraftVersion::V_26_4_1)
    }

    /// Mirrors `Collisions.doesBlockSuffocate` for `moveTowardsClosestSpace`.
    #[must_use]
    pub fn does_block_suffocate(world: &CompensatedWorld, x: i32, y: i32, z: i32) -> bool {
        let st = world.get_block_state(x, y, z);
        if st.is_air() || st.is_liquid() {
            return false;
        }
        st.is_suffocating()
    }

    /// Mirrors `Collisions.suffocatesAt` for `PlayerBaseTick.moveTowardsClosestSpaceModern`.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn suffocates_at(
        world: &CompensatedWorld,
        player_bb: Aabb,
        _last_x: f64,
        last_y: f64,
        _last_z: f64,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        fall_distance: f64,
        in_vehicle: bool,
        client_version: JavaMinecraftVersion,
    ) -> bool {
        let min_y = GrimMath::floor(player_bb.min_y);
        let max_y = GrimMath::ceil(player_bb.max_y);
        let min_z = GrimMath::floor(player_bb.min_z);
        let max_z = GrimMath::ceil(player_bb.max_z);
        let min_x = GrimMath::floor(player_bb.min_x);
        let max_x = GrimMath::ceil(player_bb.max_x);
        let mut boxes = Vec::new();
        for y in min_y..max_y {
            for z in min_z..max_z {
                for x in min_x..max_x {
                    if Self::does_block_suffocate(world, x, y, z) {
                        if client_version < JavaMinecraftVersion::V_1_16 {
                            return true;
                        }
                        boxes.clear();
                        let _ = Self::get_single_block_collision_boxes(
                            world,
                            x,
                            y,
                            z,
                            player_bb,
                            last_y,
                            is_sneaking,
                            wearing_leather_boots,
                            fall_distance,
                            in_vehicle,
                            client_version,
                            false,
                            &mut boxes,
                        );
                        if boxes.iter().any(|b| b.is_intersected(player_bb)) {
                            return true;
                        }
                    }
                }
            }
        }
        false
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

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn slow_could_point_three_hit_ground_ex(
        world: &CompensatedWorld,
        x: f64,
        y: f64,
        z: f64,
        threshold: f64,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        client_version: JavaMinecraftVersion,
    ) -> bool {
        let bb = Aabb::from_pos_size(x, y, z, 0.6, 0.06);
        let last = Vec3d::new(x, y, z);
        for (dx, dz) in [
            (threshold, threshold),
            (-threshold, threshold),
            (threshold, -threshold),
            (-threshold, -threshold),
        ] {
            let mut step = false;
            let (res, _) = Self::collide_ex(
                world,
                bb,
                last,
                Vec3d::ZERO,
                Vec3d::new(dx, -threshold, dz),
                -threshold,
                0.0,
                false,
                false,
                is_sneaking,
                wearing_leather_boots,
                0.0,
                false,
                true,
                client_version,
                &mut step,
                |_, _, _| false,
            );
            if res.y != -threshold {
                return true;
            }
        }
        false
    }

    #[must_use]
    pub fn slow_could_point_three_hit_ground(
        world: &CompensatedWorld,
        x: f64,
        y: f64,
        z: f64,
        threshold: f64,
    ) -> bool {
        Self::slow_could_point_three_hit_ground_ex(
            world,
            x,
            y,
            z,
            threshold,
            false,
            false,
            JavaMinecraftVersion::V_26_4_1,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn is_above_ground_ex(
        world: &CompensatedWorld,
        bb: Aabb,
        last_pos: Vec3d,
        last_on_ground: bool,
        fall_distance: f64,
        max_up_step: f32,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        client_version: JavaMinecraftVersion,
    ) -> bool {
        if last_on_ground {
            return true;
        }
        let step = f64::from(max_up_step);
        fall_distance < step
            && !Self::can_fall_at_least_ex(
                world,
                bb,
                last_pos,
                0.0,
                0.0,
                step - fall_distance,
                is_sneaking,
                wearing_leather_boots,
                client_version,
            )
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
        Self::is_above_ground_ex(
            world,
            bb,
            last_pos,
            last_on_ground,
            fall_distance,
            max_up_step,
            false,
            false,
            JavaMinecraftVersion::V_26_4_1,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn can_fall_at_least_ex(
        world: &CompensatedWorld,
        bb: Aabb,
        last_pos: Vec3d,
        dx: f64,
        dz: f64,
        height: f64,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        client_version: JavaMinecraftVersion,
    ) -> bool {
        let eps_y = if client_version <= JavaMinecraftVersion::V_1_21_4 {
            1.0E-5_f32 as f64
        } else {
            COLLISION_EPSILON
        };
        let probe = Aabb::new(
            bb.min_x + COLLISION_EPSILON + dx,
            bb.min_y - height - eps_y,
            bb.min_z + COLLISION_EPSILON + dz,
            bb.max_x - COLLISION_EPSILON + dx,
            bb.min_y - COLLISION_EPSILON,
            bb.max_z - COLLISION_EPSILON + dz,
        );
        Self::is_empty_versioned(
            world,
            probe,
            last_pos.x,
            last_pos.y,
            last_pos.z,
            is_sneaking,
            wearing_leather_boots,
            0.0,
            false,
            client_version,
        )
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
        Self::can_fall_at_least_ex(
            world,
            bb,
            last_pos,
            dx,
            dz,
            height,
            false,
            false,
            JavaMinecraftVersion::V_26_4_1,
        )
    }

    /// `Collisions.maybeBackOffFromEdge` (returns clamped `(dx, dz)`).
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn maybe_back_off_from_edge_ex(
        world: &CompensatedWorld,
        bb: Aabb,
        last_pos: Vec3d,
        mut dx: f64,
        mut dz: f64,
        max_up_step: f32,
        last_on_ground: bool,
        fall_distance: f64,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        client_version: JavaMinecraftVersion,
    ) -> (f64, f64) {
        if !Self::is_above_ground_ex(
            world,
            bb,
            last_pos,
            last_on_ground,
            fall_distance,
            max_up_step,
            is_sneaking,
            wearing_leather_boots,
            client_version,
        ) {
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
        while dx != 0.0
            && Self::can_fall_at_least_ex(
                world,
                bb,
                last_pos,
                dx,
                0.0,
                step,
                is_sneaking,
                wearing_leather_boots,
                client_version,
            )
        {
            dx = step_down(dx);
        }
        while dz != 0.0
            && Self::can_fall_at_least_ex(
                world,
                bb,
                last_pos,
                0.0,
                dz,
                step,
                is_sneaking,
                wearing_leather_boots,
                client_version,
            )
        {
            dz = step_down(dz);
        }
        while dx != 0.0
            && dz != 0.0
            && Self::can_fall_at_least_ex(
                world,
                bb,
                last_pos,
                dx,
                dz,
                step,
                is_sneaking,
                wearing_leather_boots,
                client_version,
            )
        {
            dx = step_down(dx);
            dz = step_down(dz);
        }
        (dx, dz)
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn maybe_back_off_from_edge(
        world: &CompensatedWorld,
        bb: Aabb,
        last_pos: Vec3d,
        dx: f64,
        dz: f64,
        max_up_step: f32,
        last_on_ground: bool,
        fall_distance: f64,
    ) -> (f64, f64) {
        Self::maybe_back_off_from_edge_ex(
            world,
            bb,
            last_pos,
            dx,
            dz,
            max_up_step,
            last_on_ground,
            fall_distance,
            false,
            false,
            JavaMinecraftVersion::V_26_4_1,
        )
    }

    /// `MainSupportingBlockPosFinder` matching `MainSupportingBlockPosFinder.java:16-60`:
    /// - Searches `floor(min - 1e-7) - 1 ..= floor(max + 1e-7) + 1` (finds 1.5-tall fences/walls/gates!).
    /// - Uses dynamic `get_collision_boxes_versioned` (honors powder snow, scaffolding, open fence gates).
    /// - Measures distance from `(player_pos.x, player_pos.y, player_pos.z)` (not `search_box.center()`).
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn find_main_supporting_block_ex(
        world: &CompensatedWorld,
        bb: Aabb,
        player_pos: Vec3d,
        last_pos: Vec3d,
        is_on_ground: bool,
        is_sneaking: bool,
        wearing_leather_boots: bool,
        fall_distance: f64,
        in_vehicle: bool,
        client_version: JavaMinecraftVersion,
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
            let min_x = GrimMath::floor(search_box.min_x - COLLISION_EPSILON) - 1;
            let min_y = (GrimMath::floor(search_box.min_y - COLLISION_EPSILON) - 1).max(world.min_height);
            let min_z = GrimMath::floor(search_box.min_z - COLLISION_EPSILON) - 1;
            let max_x = GrimMath::floor(search_box.max_x + COLLISION_EPSILON) + 1;
            let max_y = (GrimMath::floor(search_box.max_y + COLLISION_EPSILON) + 1).min(world.max_height - 1);
            let max_z = GrimMath::floor(search_box.max_z + COLLISION_EPSILON) + 1;
            let mut single_boxes = Vec::new();
            for y in min_y..=max_y {
                for z in min_z..=max_z {
                    if !world.is_chunk_loaded(min_x >> 4, z >> 4)
                        && !world.is_chunk_loaded(max_x >> 4, z >> 4)
                    {
                        continue;
                    }
                    for x in min_x..=max_x {
                        let st = world.get_block_state(x, y, z);
                        if st.is_air() {
                            continue;
                        }
                        let pos = BlockPos::new(x, y, z);
                        let block = st.id.to_block();
                        let hit = if matches!(
                            block.name,
                            "powder_snow"
                                | "scaffolding"
                                | "chorus_plant"
                                | "straw_bed"
                                | "shelf_mushroom"
                                | "icicle"
                        ) || block.name.ends_with("_fence_gate")
                        {
                            single_boxes.clear();
                            let _ = Self::get_single_block_collision_boxes(
                                world,
                                x,
                                y,
                                z,
                                search_box,
                                last_pos.y,
                                is_sneaking,
                                wearing_leather_boots,
                                fall_distance,
                                in_vehicle,
                                client_version,
                                false,
                                &mut single_boxes,
                            );
                            single_boxes.iter().any(|b| b.is_intersected(search_box))
                        } else {
                            st.get_block_collision_shapes_at(&pos).any(|s| {
                                Aabb::from_pumpkin(s)
                                    .offset(f64::from(x), f64::from(y), f64::from(z))
                                    .is_intersected(search_box)
                            })
                        };
                        if hit {
                            let d = player_pos.distance_sq(Vec3d::new(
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

    #[must_use]
    pub fn find_main_supporting_block(
        world: &CompensatedWorld,
        bb: Aabb,
        is_on_ground: bool,
        last_supporting: MainSupportingBlockData,
        last_movement: Option<Vec3d>,
    ) -> MainSupportingBlockData {
        let ppos = Vec3d::new(
            (bb.min_x + bb.max_x) * 0.5,
            bb.min_y,
            (bb.min_z + bb.max_z) * 0.5,
        );
        Self::find_main_supporting_block_ex(
            world,
            bb,
            ppos,
            ppos,
            is_on_ground,
            false,
            false,
            0.0,
            false,
            JavaMinecraftVersion::V_26_4_1,
            last_supporting,
            last_movement,
        )
    }

    /// `BlockCollisions.axisStepOrder`.
    #[must_use]
    fn axis_step_order(v: Vec3d) -> [Axis; 3] {
        if v.x.abs() < v.z.abs() {
            [Axis::Y, Axis::Z, Axis::X]
        } else {
            [Axis::Y, Axis::X, Axis::Z]
        }
    }

    /// Exact `BlockCollisions.getFurthestCorner` (`BlockCollisions.java:19-30`).
    #[must_use]
    pub fn furthest_corner(dir: Vec3d) -> (i32, i32, i32) {
        let x_dot = dir.x.abs();
        let y_dot = dir.y.abs();
        let z_dot = dir.z.abs();
        let x_sign = if dir.x >= 0.0 { 1 } else { -1 };
        let y_sign = if dir.y >= 0.0 { 1 } else { -1 };
        let z_sign = if dir.z >= 0.0 { 1 } else { -1 };
        if x_dot <= y_dot && x_dot <= z_dot {
            (-x_sign, -z_sign, y_sign)
        } else if y_dot <= z_dot {
            (z_sign, -y_sign, -x_sign)
        } else {
            (-y_sign, x_sign, -z_sign)
        }
    }

    /// Exact `BlockCollisions.clip` (`BlockCollisions.java:33-108`).
    #[must_use]
    pub fn clip_unit_box(bx: i32, by: i32, bz: i32, start: Vec3d, end: Vec3d) -> Option<Vec3d> {
        let min_x = f64::from(bx);
        let min_y = f64::from(by);
        let min_z = f64::from(bz);
        let max_x = min_x + 1.0;
        let max_y = min_y + 1.0;
        let max_z = min_z + 1.0;
        let dx = end.x - start.x;
        let dy = end.y - start.y;
        let dz = end.z - start.z;
        let mut min_dist = 1.0_f64;
        let mut hit = false;

        let mut clip_point = |d_side: f64,
                              d_a: f64,
                              d_b: f64,
                              plane: f64,
                              min_a: f64,
                              max_a: f64,
                              min_b: f64,
                              max_b: f64,
                              s_side: f64,
                              s_a: f64,
                              s_b: f64| {
            let side_dist = (plane - s_side) / d_side;
            let other_a = s_a + side_dist * d_a;
            let other_b = s_b + side_dist * d_b;
            if side_dist > 0.0
                && side_dist < min_dist
                && min_a - COLLISION_EPSILON < other_a
                && other_a < max_a + COLLISION_EPSILON
                && min_b - COLLISION_EPSILON < other_b
                && other_b < max_b + COLLISION_EPSILON
            {
                min_dist = side_dist;
                hit = true;
            }
        };

        if dx > COLLISION_EPSILON {
            clip_point(dx, dy, dz, min_x, min_y, max_y, min_z, max_z, start.x, start.y, start.z);
        } else if dx < -COLLISION_EPSILON {
            clip_point(dx, dy, dz, max_x, min_y, max_y, min_z, max_z, start.x, start.y, start.z);
        }
        if dy > COLLISION_EPSILON {
            clip_point(dy, dz, dx, min_y, min_z, max_z, min_x, max_x, start.y, start.z, start.x);
        } else if dy < -COLLISION_EPSILON {
            clip_point(dy, dz, dx, max_y, min_z, max_z, min_x, max_x, start.y, start.z, start.x);
        }
        if dz > COLLISION_EPSILON {
            clip_point(dz, dx, dy, min_z, min_x, max_x, min_y, max_y, start.z, start.x, start.y);
        } else if dz < -COLLISION_EPSILON {
            clip_point(dz, dx, dy, max_z, min_x, max_x, min_y, max_y, start.z, start.x, start.y);
        }

        if hit {
            Some(Vec3d::new(
                start.x + min_dist * dx,
                start.y + min_dist * dy,
                start.z + min_dist * dz,
            ))
        } else {
            None
        }
    }

    /// `BlockEffectsResolverV1_21_10.collidedAlongVector`.
    #[must_use]
    fn collided_along_vector(
        from: Vec3d,
        to: Vec3d,
        pose_width: f32,
        pose_height: f32,
        shape: Aabb,
    ) -> bool {
        let box_ = Aabb::from_pos_size(from.x, from.y, from.z, pose_width, pose_height);
        let hx = (box_.max_x - box_.min_x) * 0.5;
        let hy = (box_.max_y - box_.min_y) * 0.5;
        let hz = (box_.max_z - box_.min_z) * 0.5;
        let center = Vec3d::new(box_.min_x + hx, box_.min_y + hy, box_.min_z + hz);
        let end = center + (to - from);
        let inflated = shape.expand(hx - COLLISION_EPSILON, hy - COLLISION_EPSILON, hz - COLLISION_EPSILON);
        ReachUtils::is_vec_inside(inflated, end)
            || ReachUtils::is_vec_inside(inflated, center)
            || ReachUtils::calculate_intercept(inflated, center, end).is_some()
    }

    /// Exact port of `BlockEffectsResolverV1_21_10.addCollisionsAlongTravel`.
    fn add_collisions_along_travel(
        already_visited: &mut HashSet<i64>,
        dir: Vec3d,
        bb: Aabb,
        visitor: &mut impl FnMut(BlockPos, i32) -> bool,
    ) -> i32 {
        let size_x = bb.max_x - bb.min_x;
        let size_y = bb.max_y - bb.min_y;
        let size_z = bb.max_z - bb.min_z;
        let (fx, fy, fz) = Self::furthest_corner(dir);
        let center = bb.center();
        let end = Vec3d::new(
            center.x + size_x * 0.5 * f64::from(fx),
            center.y + size_y * 0.5 * f64::from(fy),
            center.z + size_z * 0.5 * f64::from(fz),
        );
        let start = end - dir;
        let mut cur_x = GrimMath::floor(start.x);
        let mut cur_y = GrimMath::floor(start.y);
        let mut cur_z = GrimMath::floor(start.z);
        let step_x = GrimMath::sign(dir.x);
        let step_y = GrimMath::sign(dir.y);
        let step_z = GrimMath::sign(dir.z);
        let t_max_x = if step_x == 0 { f64::MAX } else { f64::from(step_x) / dir.x };
        let t_max_y = if step_y == 0 { f64::MAX } else { f64::from(step_y) / dir.y };
        let t_max_z = if step_z == 0 { f64::MAX } else { f64::from(step_z) / dir.z };
        let mut t_delta_x = t_max_x * if step_x > 0 { 1.0 - GrimMath::frac(start.x) } else { GrimMath::frac(start.x) };
        let mut t_delta_y = t_max_y * if step_y > 0 { 1.0 - GrimMath::frac(start.y) } else { GrimMath::frac(start.y) };
        let mut t_delta_z = t_max_z * if step_z > 0 { 1.0 - GrimMath::frac(start.z) } else { GrimMath::frac(start.z) };
        let mut iter_count = 0_i32;

        while t_delta_x <= 1.0 || t_delta_y <= 1.0 || t_delta_z <= 1.0 {
            if t_delta_x < t_delta_y {
                if t_delta_x < t_delta_z {
                    cur_x += step_x;
                    t_delta_x += t_max_x;
                } else {
                    cur_z += step_z;
                    t_delta_z += t_max_z;
                }
            } else if t_delta_y < t_delta_z {
                cur_y += step_y;
                t_delta_y += t_max_y;
            } else {
                cur_z += step_z;
                t_delta_z += t_max_z;
            }
            if let Some(hit) = Self::clip_unit_box(cur_x, cur_y, cur_z, start, end) {
                iter_count += 1;
                let eps = 1.0E-5_f32 as f64;
                let cx = hit.x.clamp(f64::from(cur_x) + eps, f64::from(cur_x) + 1.0 - eps);
                let cy = hit.y.clamp(f64::from(cur_y) + eps, f64::from(cur_y) + 1.0 - eps);
                let cz = hit.z.clamp(f64::from(cur_z) + eps, f64::from(cur_z) + 1.0 - eps);
                let ex = GrimMath::floor(cx - size_x * f64::from(fx));
                let ey = GrimMath::floor(cy - size_y * f64::from(fy));
                let ez = GrimMath::floor(cz - size_z * f64::from(fz));
                for bp in Aabb::between_corners_in_direction_bounds(cur_x, cur_y, cur_z, ex, ey, ez, dir) {
                    if already_visited.insert(GrimMath::as_long(bp.0.x, bp.0.y, bp.0.z))
                        && !visitor(bp, iter_count)
                    {
                        return -1;
                    }
                }
            }
        }
        iter_count
    }

    fn for_each_block_intersected_between(
        start: Vec3d,
        end: Vec3d,
        bb: Aabb,
        visitor: &mut impl FnMut(BlockPos, i32) -> bool,
    ) {
        let dir = end - start;
        if dir.length_sq() < f64::from(GrimMath::square_f32(1.0E-5_f32)) {
            for bp in bb.between_closed() {
                if !visitor(bp, 0) {
                    return;
                }
            }
            return;
        }
        let mut already_visited = HashSet::new();
        for bp in bb.offset(-dir.x, -dir.y, -dir.z).between_corners_in_direction(dir) {
            if !visitor(bp, 0) {
                return;
            }
            already_visited.insert(GrimMath::as_long(bp.0.x, bp.0.y, bp.0.z));
        }
        let iter_count = Self::add_collisions_along_travel(&mut already_visited, dir, bb, visitor);
        if iter_count < 0 {
            return;
        }
        for bp in bb.between_corners_in_direction(dir) {
            if already_visited.insert(GrimMath::as_long(bp.0.x, bp.0.y, bp.0.z))
                && !visitor(bp, iter_count + 1)
            {
                return;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_inside_blocks_v1_21_10(
        world: &CompensatedWorld,
        from: Vec3d,
        to: Vec3d,
        visited: &mut HashSet<i64>,
        max_steps: i32,
        pose_width: f32,
        pose_height: f32,
        is_living: bool,
        has_weaving: bool,
        is_boat: bool,
        only_apply_velocity: bool,
        on_ground: bool,
        player_pos: Vec3d,
        client_version: JavaMinecraftVersion,
        client_velocity: &mut Vec3d,
        fall_distance: &mut f64,
        stuck_speed: &mut StuckSpeed,
        intersected_portal: &mut bool,
        touched_water_while_moving: &mut bool,
    ) -> i32 {
        let bb = Aabb::from_pos_size(to.x, to.y, to.z, pose_width, pose_height)
            .expand_uniform(-(1.0E-5_f32 as f64));
        let far_enough = from.distance_sq(to) > GrimMath::square(0.999_990_000_000_252_6);
        let pre_1_21_10 = client_version <= JavaMinecraftVersion::V_1_21_7;
        let is_26_4_plus = client_version >= JavaMinecraftVersion::V_26_4;
        let mut last_step = 0_i32;

        Self::for_each_block_intersected_between(from, to, bb, &mut |bp, local_step| {
            if local_step >= max_steps {
                return false;
            }
            last_step = local_step;
            let st = world.get_block_state(bp.0.x, bp.0.y, bp.0.z);
            if st.is_air() {
                return true;
            }
            let key = GrimMath::as_long(bp.0.x, bp.0.y, bp.0.z);
            if visited.insert(key) {
                let magic = pre_1_21_10
                    || far_enough
                    || bb.intersects_strict(Aabb::unit_at(bp.0.x, bp.0.y, bp.0.z));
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
                if !only_apply_velocity && !*touched_water_while_moving && is_26_4_plus {
                    let wh = world.get_water_fluid_level_at(bp.0.x, bp.0.y, bp.0.z);
                    if wh > 0.0_f32 {
                        let water_box = Aabb::new(
                            f64::from(bp.0.x),
                            f64::from(bp.0.y),
                            f64::from(bp.0.z),
                            f64::from(bp.0.x + 1),
                            f64::from(bp.0.y) + f64::from(wh),
                            f64::from(bp.0.z + 1),
                        );
                        if Self::collided_along_vector(from, to, pose_width, pose_height, water_box) {
                            *touched_water_while_moving = true;
                        }
                    }
                }
            }
            true
        });
        last_step + 1
    }

    /// Full verbatim `BlockEffectsResolverV1_21_10` (axis stepping + 3D voxel DDA + air-skip + fallback).
    #[allow(clippy::too_many_arguments)]
    pub fn apply_block_effects_v1_21_10_ex(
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
        client_version: JavaMinecraftVersion,
        client_velocity: &mut Vec3d,
        fall_distance: &mut f64,
        stuck_speed: &mut StuckSpeed,
        intersected_portal: &mut bool,
        touched_water_while_moving: &mut bool,
    ) {
        let mut visited: HashSet<i64> = HashSet::new();
        for mv in movements {
            let mut from = mv.from;
            let delta = mv.to - mv.from;
            let mut iter_budget = 16_i32;

            if let Some(orig) = mv.axis_dependent_original_movement
                && delta.length_sq() > 0.0
            {
                for axis in Self::axis_step_order(orig) {
                    let val = delta.get_axis(axis);
                    if val != 0.0 {
                        let mut next = from;
                        next.set_axis(axis, from.get_axis(axis) + val);
                        iter_budget -= Self::check_inside_blocks_v1_21_10(
                            world,
                            from,
                            next,
                            &mut visited,
                            iter_budget,
                            pose_width,
                            pose_height,
                            is_living,
                            has_weaving,
                            is_boat,
                            only_apply_velocity,
                            on_ground,
                            player_pos,
                            client_version,
                            client_velocity,
                            fall_distance,
                            stuck_speed,
                            intersected_portal,
                            touched_water_while_moving,
                        );
                        from = next;
                    }
                }
            } else {
                iter_budget -= Self::check_inside_blocks_v1_21_10(
                    world,
                    mv.from,
                    mv.to,
                    &mut visited,
                    16,
                    pose_width,
                    pose_height,
                    is_living,
                    has_weaving,
                    is_boat,
                    only_apply_velocity,
                    on_ground,
                    player_pos,
                    client_version,
                    client_velocity,
                    fall_distance,
                    stuck_speed,
                    intersected_portal,
                    touched_water_while_moving,
                );
            }

            if iter_budget <= 0 {
                let _ = Self::check_inside_blocks_v1_21_10(
                    world,
                    mv.to,
                    mv.to,
                    &mut visited,
                    1,
                    pose_width,
                    pose_height,
                    is_living,
                    has_weaving,
                    is_boat,
                    only_apply_velocity,
                    on_ground,
                    player_pos,
                    client_version,
                    client_velocity,
                    fall_distance,
                    stuck_speed,
                    intersected_portal,
                    touched_water_while_moving,
                );
            }
        }
    }

    /// `26.4.1` wrapper for `apply_block_effects_v1_21_10_ex`.
    #[allow(clippy::too_many_arguments)]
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
        Self::apply_block_effects_v1_21_10_ex(
            world,
            movements,
            pose_width,
            pose_height,
            is_living,
            has_weaving,
            is_boat,
            only_apply_velocity,
            on_ground,
            player_pos,
            JavaMinecraftVersion::V_26_4_1,
            client_velocity,
            fall_distance,
            stuck_speed,
            intersected_portal,
            touched_water_while_moving,
        );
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
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn get_block_damage_versioned(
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
        client_version: JavaMinecraftVersion,
    ) -> f32 {
        if is_creative {
            return if held_item_name.ends_with("_sword")
                || held_item_name == "trident"
                || (held_item_name == "debug_stick" && client_version >= JavaMinecraftVersion::V_1_13)
                || (held_item_name == "mace" && client_version >= JavaMinecraftVersion::V_1_20_5)
            {
                0.0_f32
            } else {
                1.0_f32
            };
        }
        let mut hardness = block.hardness;
        // Verbatim `BlockBreakSpeed.java:113-131` version-specific hardness overrides:
        if matches!(block.name, "piston" | "piston_head" | "sticky_piston")
            && client_version <= JavaMinecraftVersion::V_1_15_2
        {
            hardness = 0.5_f32;
        } else if matches!(
            block.name,
            "end_stone_bricks"
                | "end_stone_brick_stairs"
                | "end_stone_brick_slab"
                | "end_stone_brick_wall"
        ) && client_version <= JavaMinecraftVersion::V_1_14_4
        {
            hardness = 0.8_f32;
        } else if matches!(
            block.name,
            "infested_stone"
                | "infested_cobblestone"
                | "infested_stone_bricks"
                | "infested_mossy_stone_bricks"
                | "infested_cracked_stone_bricks"
                | "infested_chiseled_stone_bricks"
        ) {
            if client_version <= JavaMinecraftVersion::V_1_12_2 {
                hardness = 0.75_f32;
            } else if client_version <= JavaMinecraftVersion::V_1_16_4 {
                hardness = 0.0_f32;
            }
        }
        if hardness < 0.0_f32 {
            return 0.0_f32;
        }

        let tier_info = |name: &str| -> Option<(u8, f32)> {
            if name.starts_with("wooden_") {
                Some((0, 2.0_f32))
            } else if name.starts_with("stone_") {
                Some((1, 4.0_f32))
            } else if name.starts_with("copper_") {
                Some((1, 5.0_f32))
            } else if name.starts_with("iron_") {
                Some((2, 6.0_f32))
            } else if name.starts_with("diamond_") {
                Some((3, 8.0_f32))
            } else if name.starts_with("netherite_") {
                Some((4, 9.0_f32))
            } else if name.starts_with("golden_") {
                Some((0, 12.0_f32))
            } else {
                None
            }
        };

        let mut speed = 1.0_f32;
        let mut can_harvest = !block.default_state.tool_required();

        let (tool_matches_mineable, tool_tier, tool_speed) = if held_item_name.ends_with("_pickaxe") {
            let (tier, spd) = tier_info(held_item_name).unwrap_or((0, 1.0_f32));
            (block.has_tag(&BlockTag::MINECRAFT_MINEABLE_PICKAXE), tier, spd)
        } else if held_item_name.ends_with("_axe") {
            let (tier, spd) = tier_info(held_item_name).unwrap_or((0, 1.0_f32));
            (block.has_tag(&BlockTag::MINECRAFT_MINEABLE_AXE), tier, spd)
        } else if held_item_name.ends_with("_shovel") {
            let (tier, spd) = tier_info(held_item_name).unwrap_or((0, 1.0_f32));
            (block.has_tag(&BlockTag::MINECRAFT_MINEABLE_SHOVEL), tier, spd)
        } else if held_item_name.ends_with("_hoe") {
            let (tier, spd) = tier_info(held_item_name).unwrap_or((0, 1.0_f32));
            (block.has_tag(&BlockTag::MINECRAFT_MINEABLE_HOE), tier, spd)
        } else {
            (false, 0, 1.0_f32)
        };

        if tool_matches_mineable {
            speed = tool_speed;
            let tier_ok = if block.has_tag(&BlockTag::MINECRAFT_NEEDS_DIAMOND_TOOL) {
                tool_tier >= 3
            } else if block.has_tag(&BlockTag::MINECRAFT_NEEDS_IRON_TOOL) {
                tool_tier >= 2
            } else if block.has_tag(&BlockTag::MINECRAFT_NEEDS_STONE_TOOL) {
                tool_tier >= 1
            } else {
                true
            };
            if tier_ok {
                can_harvest = true;
            }
        } else if held_item_name == "shears" {
            if block.name == "cobweb" || block.has_tag(&BlockTag::MINECRAFT_LEAVES) {
                speed = 15.0_f32;
                can_harvest = true;
            } else if block.has_tag(&BlockTag::MINECRAFT_WOOL) {
                speed = 5.0_f32;
                can_harvest = true;
            } else if block.name == "vine" || block.name == "glow_lichen" {
                speed = 2.0_f32;
                can_harvest = true;
            } else if block.name == "redstone_wire" || block.name == "tripwire" {
                can_harvest = true;
            }
        } else if held_item_name.ends_with("_sword") {
            if block.name == "cobweb" {
                speed = 15.0_f32;
                can_harvest = true;
            } else if block.has_tag(&BlockTag::MINECRAFT_SWORD_EFFICIENT) {
                speed = 1.5_f32;
            }
        }

        if speed > 1.0_f32 {
            speed += mining_efficiency_attr as f32;
        }
        if let Some(level) = haste_or_conduit_amp {
            speed *= 1.0_f32 + (level + 1) as f32 * 0.2_f32;
        }
        if let Some(level) = mining_fatigue_amp {
            if client_version < JavaMinecraftVersion::V_26_3 {
                speed *= match level {
                    0 => 0.3_f32,
                    1 => 0.09_f32,
                    2 => 0.0027_f32,
                    _ => 0.00081_f32,
                };
            } else {
                speed *= 0.3_f64.powi(level + 1) as f32;
            }
        }
        speed *= block_break_speed_attr as f32;
        if eye_in_water {
            speed *= submerged_mining_speed_attr as f32;
        }
        if !on_ground {
            speed /= 5.0_f32;
        }
        if speed.is_nan() || speed <= 0.0_f32 {
            return 0.0_f32;
        }
        if hardness == 0.0_f32 {
            return 1.0_f32;
        }
        (speed / hardness) / if can_harvest { 30.0_f32 } else { 100.0_f32 }
    }

    #[allow(clippy::too_many_arguments)]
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
        Self::get_block_damage_versioned(
            block,
            is_creative,
            held_item_name,
            mining_efficiency_attr,
            block_break_speed_attr,
            submerged_mining_speed_attr,
            haste_or_conduit_amp,
            mining_fatigue_amp,
            eye_in_water,
            on_ground,
            JavaMinecraftVersion::V_26_4_1,
        )
    }
}
