//! Exact math, AABB collisions, ray-tracing, trig lookup tables, and running-mode
//! estimators ported from `ac.grim.grimac.utils.math` and `utils.collisions.datatypes`.

use std::collections::{HashMap, VecDeque};
use std::f64::consts::PI;
use std::ops::{Add, AddAssign, Mul, MulAssign, Sub, SubAssign};
use std::sync::LazyLock;

use pumpkin_data::BlockDirection;
use pumpkin_util::math::boundingbox::BoundingBox as PumpkinBox;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::version::JavaMinecraftVersion;

/// Exact GrimAC / vanilla AABB collision epsilon (`Collisions.COLLISION_EPSILON`).
pub const COLLISION_EPSILON: f64 = 1.0E-7;

/// GrimAC minimum divisor for mouse sensitivity GCD estimation.
pub const MINIMUM_DIVISOR: f64 = ((0.2_f32 as f64 * 0.2_f32 as f64 * 0.2_f32 as f64) * 8.0) * 0.15 - 1.0E-3;

/// `GrimMath.DEGREES_TO_RADIANS = (float) Math.PI / 180f`.
pub const DEGREES_TO_RADIANS: f32 = (PI as f32) / 180.0_f32;

/// Vanilla 1.21.11+ / 26.4 trig table scaling factor.
const TRIG_SCALE_MODERN: f64 = 10_430.378_350_470_453;

/// Mutable-friendly 3D `f64` vector matching GrimAC `Vector3dm`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vec3d {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3d {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    #[must_use]
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    #[must_use]
    pub const fn from_pumpkin(v: Vector3<f64>) -> Self {
        Self {
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }

    #[must_use]
    pub const fn to_pumpkin(self) -> Vector3<f64> {
        Vector3::new(self.x, self.y, self.z)
    }

    #[must_use]
    pub const fn with_x(mut self, x: f64) -> Self {
        self.x = x;
        self
    }

    #[must_use]
    pub const fn with_y(mut self, y: f64) -> Self {
        self.y = y;
        self
    }

    #[must_use]
    pub const fn with_z(mut self, z: f64) -> Self {
        self.z = z;
        self
    }

    #[must_use]
    pub const fn get_axis(self, axis: Axis) -> f64 {
        match axis {
            Axis::X => self.x,
            Axis::Y => self.y,
            Axis::Z => self.z,
        }
    }

    pub const fn set_axis(&mut self, axis: Axis, val: f64) {
        match axis {
            Axis::X => self.x = val,
            Axis::Y => self.y = val,
            Axis::Z => self.z = val,
        }
    }

    #[must_use]
    pub fn length_sq(self) -> f64 {
        self.x * self.x + self.y * self.y + self.z * self.z
    }

    #[must_use]
    pub fn length(self) -> f64 {
        self.length_sq().sqrt()
    }

    #[must_use]
    pub fn horiz_length_sq(self) -> f64 {
        self.x * self.x + self.z * self.z
    }

    #[must_use]
    pub fn horiz_length(self) -> f64 {
        self.horiz_length_sq().sqrt()
    }

    #[must_use]
    pub fn distance_sq(self, other: Self) -> f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        let dz = self.z - other.z;
        dx * dx + dy * dy + dz * dz
    }

    #[must_use]
    pub fn distance(self, other: Self) -> f64 {
        self.distance_sq(other).sqrt()
    }

    #[must_use]
    pub fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    #[must_use]
    pub fn mul_components(self, sx: f64, sy: f64, sz: f64) -> Self {
        Self::new(self.x * sx, self.y * sy, self.z * sz)
    }

    #[must_use]
    pub fn mul_scalar(self, s: f64) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    #[must_use]
    pub fn add_xyz(self, x: f64, y: f64, z: f64) -> Self {
        Self::new(self.x + x, self.y + y, self.z + z)
    }

    #[must_use]
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    #[must_use]
    pub fn is_zero(self) -> bool {
        self.x == 0.0 && self.y == 0.0 && self.z == 0.0
    }

    /// Version-aware `VectorUtils.getVanillaLength` (pre-1.17 casts sqrt to `f32`).
    #[must_use]
    pub fn vanilla_length(self, version: JavaMinecraftVersion) -> f64 {
        let length_squared = self.x * self.x + self.y * self.y + self.z * self.z;
        if version < JavaMinecraftVersion::V_1_17 {
            f64::from((length_squared.sqrt()) as f32)
        } else {
            length_squared.sqrt()
        }
    }

    /// Version-aware `VectorUtils.normalize` (1.21.2 threshold 1e-5, legacy 1e-4;
    /// pre-1.17 length computed through float sqrt).
    #[must_use]
    pub fn normalize_vanilla_versioned(self, version: JavaMinecraftVersion) -> Self {
        let d = self.vanilla_length(version);
        let threshold = if version >= JavaMinecraftVersion::V_1_21_2 {
            f64::from(1.0E-5_f32)
        } else {
            1.0E-4_f64
        };
        if d < threshold {
            Self::ZERO
        } else {
            Self::new(self.x / d, self.y / d, self.z / d)
        }
    }

    /// Vanilla 1.21.2+ `VectorUtils.normalize`.
    #[must_use]
    pub fn normalize_vanilla(self) -> Self {
        self.normalize_vanilla_versioned(JavaMinecraftVersion::V_26_4_1)
    }

    /// GrimAC `VectorUtils.clampVector`.
    #[must_use]
    pub fn clamp_world(self) -> Self {
        Self::new(
            self.x.clamp(-3.0E7, 3.0E7),
            self.y.clamp(-2.0E7, 2.0E7),
            self.z.clamp(-3.0E7, 3.0E7),
        )
    }

    #[must_use]
    pub fn block_pos(self) -> BlockPos {
        BlockPos::new(
            GrimMath::mojang_floor(self.x),
            GrimMath::mojang_floor(self.y),
            GrimMath::mojang_floor(self.z),
        )
    }
}

impl Add for Vec3d {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl AddAssign for Vec3d {
    fn add_assign(&mut self, rhs: Self) {
        self.x += rhs.x;
        self.y += rhs.y;
        self.z += rhs.z;
    }
}

impl Sub for Vec3d {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

impl SubAssign for Vec3d {
    fn sub_assign(&mut self, rhs: Self) {
        self.x -= rhs.x;
        self.y -= rhs.y;
        self.z -= rhs.z;
    }
}

impl Mul<f64> for Vec3d {
    type Output = Self;
    fn mul(self, rhs: f64) -> Self {
        self.mul_scalar(rhs)
    }
}

impl MulAssign<f64> for Vec3d {
    fn mul_assign(&mut self, rhs: f64) {
        self.x *= rhs;
        self.y *= rhs;
        self.z *= rhs;
    }
}

/// 2D `f32` vector matching GrimAC `Vec2`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vec2f {
    pub x: f32,
    pub y: f32,
}

impl Vec2f {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[must_use]
    pub const fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s)
    }

    #[must_use]
    pub fn length_sq(self) -> f32 {
        self.x * self.x + self.y * self.y
    }

    #[must_use]
    pub fn length(self) -> f32 {
        // GrimMath.sqrt(float) = (float) Math.sqrt((double) value)
        (f64::from(self.length_sq()).sqrt()) as f32
    }

    #[must_use]
    pub fn normalized(self) -> Self {
        let len = self.length();
        if len < 1.0E-4_f32 {
            Self::ZERO
        } else {
            Self::new(self.x / len, self.y / len)
        }
    }
}

/// Cardinal movement axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    X,
    Y,
    Z,
}

/// GrimAC `GrimMath` utility functions.
pub struct GrimMath;

impl GrimMath {
    #[must_use]
    pub fn gcd(mut a: f64, mut b: f64) -> f64 {
        if a == 0.0 {
            return 0.0;
        }
        if a < b {
            std::mem::swap(&mut a, &mut b);
        }
        while b > MINIMUM_DIVISOR {
            let temp = a - (a / b).floor() * b;
            a = b;
            b = temp;
        }
        a
    }

    #[must_use]
    pub fn floor(v: f64) -> i32 {
        v.floor() as i32
    }

    #[must_use]
    pub fn ceil(v: f64) -> i32 {
        v.ceil() as i32
    }

    #[must_use]
    pub fn mojang_floor(num: f64) -> i32 {
        let f = num as i32;
        if f64::from(f) == num {
            f
        } else {
            f - ((num.to_bits() >> 63) as i32)
        }
    }

    #[must_use]
    pub fn mojang_ceil(num: f64) -> i32 {
        let f = num as i32;
        if f64::from(f) == num {
            f
        } else {
            f + (((!num.to_bits()) >> 63) as i32)
        }
    }

    #[must_use]
    pub const fn lerp(t: f64, start: f64, end: f64) -> f64 {
        start + t * (end - start)
    }

    #[must_use]
    pub const fn lerp_f32(t: f32, start: f32, end: f32) -> f32 {
        start + t * (end - start)
    }

    #[must_use]
    pub fn equal(a: f64, b: f64) -> bool {
        (b - a).abs() < 1.0E-5_f32 as f64
    }

    #[must_use]
    pub fn radians(deg: f32) -> f32 {
        deg * DEGREES_TO_RADIANS
    }

    /// `GrimMath.movementInputYawRadians`: before 1.9 the multiply by PI is rounded
    /// to float before dividing by 180.
    #[must_use]
    pub fn movement_input_yaw_radians(yaw: f32, version: JavaMinecraftVersion) -> f32 {
        if version < JavaMinecraftVersion::V_1_9 {
            yaw * std::f32::consts::PI / 180.0_f32
        } else {
            Self::radians(yaw)
        }
    }

    #[must_use]
    pub fn square(v: f64) -> f64 {
        v * v
    }

    #[must_use]
    pub fn square_f32(v: f32) -> f32 {
        v * v
    }

    #[must_use]
    pub fn normalize_yaw(mut yaw: f32) -> f32 {
        yaw %= 360.0;
        if yaw >= 180.0 {
            yaw -= 360.0;
        } else if yaw < -180.0 {
            yaw += 360.0;
        }
        yaw
    }

    #[must_use]
    pub fn normalize_pitch(pitch: f32) -> f32 {
        pitch.clamp(-90.0, 90.0)
    }

    /// Packed 26/12/26 block coordinate key matching `GrimMath.asLong`.
    #[must_use]
    pub const fn as_long(x: i32, y: i32, z: i32) -> i64 {
        const MASK_H: i64 = (1_i64 << 26) - 1;
        const MASK_Y: i64 = (1_i64 << 12) - 1;
        ((x as i64 & MASK_H) << 38) | (y as i64 & MASK_Y) | ((z as i64 & MASK_H) << 12)
    }

    /// Vanilla offset hash matching `GrimMath.hashCode(x, y, z)`.
    #[must_use]
    pub fn hash_code(x: f64, y: i32, z: f64) -> i64 {
        let mut l = (x * 3_129_871.0) as i64 ^ ((z as i64).wrapping_mul(116_129_781)) ^ i64::from(y);
        l = l.wrapping_mul(l).wrapping_mul(42_317_861).wrapping_add(l.wrapping_mul(11));
        l >> 16
    }

    /// Preserves GrimAC's `1 / 640d` formula (note comment says 1/64).
    #[must_use]
    pub fn distance_to_horizontal_collision(position: f64) -> f64 {
        let rem = position % (1.0 / 640.0);
        rem.abs().min((rem.abs() - (1.0 / 640.0)).abs())
    }

    /// Java `Math.signum(double)`: returns `0.0` for `0.0` (unlike Rust `f64::signum(0.0) == 1.0`).
    #[inline]
    #[must_use]
    pub fn signum_java(v: f64) -> f64 {
        if v > 0.0 {
            1.0
        } else if v < 0.0 {
            -1.0
        } else {
            0.0
        }
    }

    /// `GrimMath.sign(double)` returning `-1`, `0`, or `1`.
    #[inline]
    #[must_use]
    pub fn sign(v: f64) -> i32 {
        if v > 0.0 {
            1
        } else if v < 0.0 {
            -1
        } else {
            0
        }
    }

    /// Fractional part matching `GrimMath.frac(double)` (`v - floor(v)`).
    #[inline]
    #[must_use]
    pub fn frac(v: f64) -> f64 {
        v - v.floor()
    }
}

/// Vanilla `1.21.4..=1.21.10` `SIN[65536]` table (`VanillaMath.java`).
static LEGACY_SIN: LazyLock<[f32; 65_536]> = LazyLock::new(|| {
    let mut table = [0.0_f32; 65_536];
    for (i, slot) in table.iter_mut().enumerate() {
        *slot = ((i as f64) * PI * 2.0 / 65_536.0).sin() as f32;
    }
    table
});

/// Vanilla `1.21.11..=26.3` `SIN[65536]` table (`V1_21_11VanillaMath.java`), no overrides.
static V1_21_11_SIN: LazyLock<[f32; 65_536]> = LazyLock::new(|| {
    let mut table = [0.0_f32; 65_536];
    for (i, slot) in table.iter_mut().enumerate() {
        *slot = (i as f64 / TRIG_SCALE_MODERN).sin() as f32;
    }
    table
});

/// Vanilla `26.4+` `SIN[65536]` table with exact cardinal overrides.
static V26_4_SIN: LazyLock<[f32; 65_536]> = LazyLock::new(|| {
    let mut table = [0.0_f32; 65_536];
    for (i, slot) in table.iter_mut().enumerate() {
        *slot = (i as f64 / TRIG_SCALE_MODERN).sin() as f32;
    }
    table[0] = 0.0;
    table[16_384] = 1.0;
    table[32_768] = 0.0;
    table[49_152] = -1.0;
    table
});

/// OptiFine pre-1.8 `SIN[4096]` table (`LegacyFastMath.java`).
static LEGACY_FAST_SIN: LazyLock<[f32; 4_096]> = LazyLock::new(|| {
    let mut table = [0.0_f32; 4_096];
    for (i, slot) in table.iter_mut().enumerate() {
        let angle = ((i as f32) + 0.5_f32) / 4096.0_f32 * (std::f32::consts::PI * 2.0_f32);
        *slot = f64::from(angle).sin() as f32;
    }
    for i in (0..360).step_by(90) {
        let idx = ((i as f32) * 11.377_778_f32) as i32 as usize & 4095;
        table[idx] = f64::from(GrimMath::radians(i as f32)).sin() as f32;
    }
    table
});

/// OptiFine fast-math `SIN[4096]` table.
static OPTIFINE_SIN: LazyLock<[f32; 4_096]> = LazyLock::new(|| {
    let mut table = [0.0_f32; 4_096];
    for (i, slot) in table.iter_mut().enumerate() {
        let s = (i as f64 * PI * 2.0 / 4096.0).sin();
        *slot = ((s * 1.0E8).round() / 1.0E8) as f32;
    }
    table
});

/// Per-player trig handler mirroring `TrigHandler` (auto-detects OptiFine FastMath
/// and matches exact `1.21.4..=1.21.10` vs `1.21.11..=26.4.1` vanilla sin tables).
#[derive(Debug, Clone)]
pub struct TrigHandler {
    pub is_vanilla_math: bool,
    pub client_version: JavaMinecraftVersion,
    buffer: f64,
}

impl Default for TrigHandler {
    fn default() -> Self {
        Self {
            is_vanilla_math: true,
            client_version: JavaMinecraftVersion::V_26_4_1,
            buffer: 0.0,
        }
    }
}

impl TrigHandler {
    #[must_use]
    pub fn sin(&self, angle: f32) -> f32 {
        if self.is_vanilla_math {
            if self.client_version >= JavaMinecraftVersion::V_26_4 {
                Self::vanilla_sin_26_4(f64::from(angle))
            } else if self.client_version >= JavaMinecraftVersion::V_1_21_11 {
                Self::vanilla_sin_1_21_11(f64::from(angle))
            } else {
                Self::vanilla_sin_legacy(angle)
            }
        } else if self.client_version >= JavaMinecraftVersion::V_1_8 {
            OPTIFINE_SIN[((angle * 651.8986_f32) as i32 as usize) & 4095]
        } else {
            LEGACY_FAST_SIN[((angle * 651.8986_f32) as i32 as usize) & 4095]
        }
    }

    #[must_use]
    pub fn cos(&self, angle: f32) -> f32 {
        if self.is_vanilla_math {
            if self.client_version >= JavaMinecraftVersion::V_26_4 {
                Self::vanilla_cos_26_4(f64::from(angle))
            } else if self.client_version >= JavaMinecraftVersion::V_1_21_11 {
                Self::vanilla_cos_1_21_11(f64::from(angle))
            } else {
                Self::vanilla_cos_legacy(angle)
            }
        } else if self.client_version >= JavaMinecraftVersion::V_1_8 {
            OPTIFINE_SIN[((angle * 651.8986_f32 + 1024.0_f32) as i32 as usize) & 4095]
        } else {
            let shifted = angle + (std::f32::consts::PI / 2.0_f32);
            LEGACY_FAST_SIN[((shifted * 651.8986_f32) as i32 as usize) & 4095]
        }
    }

    #[must_use]
    pub fn vanilla_sin_legacy(angle: f32) -> f32 {
        LEGACY_SIN[((angle * 10_430.378_f32) as i32 as usize) & 65_535]
    }

    #[must_use]
    pub fn vanilla_cos_legacy(angle: f32) -> f32 {
        LEGACY_SIN[((angle * 10_430.378_f32 + 16_384.0_f32) as i32 as usize) & 65_535]
    }

    /// Mirrors `V1_21_11VanillaMath.sin` (1.21.11 ..= 26.3).
    #[must_use]
    pub fn vanilla_sin_1_21_11(v: f64) -> f32 {
        let idx = ((v * TRIG_SCALE_MODERN) as i64 & 65_535) as usize;
        V1_21_11_SIN[idx]
    }

    /// Mirrors `V1_21_11VanillaMath.cos` (1.21.11 ..= 26.3).
    #[must_use]
    pub fn vanilla_cos_1_21_11(v: f64) -> f32 {
        let idx = ((v * TRIG_SCALE_MODERN + 16_384.0) as i64 & 65_535) as usize;
        V1_21_11_SIN[idx]
    }

    #[must_use]
    pub fn vanilla_sin_26_4(v: f64) -> f32 {
        if v >= 0.0 {
            let idx = ((v * TRIG_SCALE_MODERN + 0.5) as i64 & 65_535) as usize;
            V26_4_SIN[idx]
        } else {
            let idx = ((-v * TRIG_SCALE_MODERN + 0.5) as i64 & 65_535) as usize;
            -V26_4_SIN[idx]
        }
    }

    #[must_use]
    pub fn vanilla_cos_26_4(v: f64) -> f32 {
        let abs_v = v.abs();
        let idx = ((abs_v * TRIG_SCALE_MODERN + 16_384.0 + 0.5) as i64 & 65_535) as usize;
        V26_4_SIN[idx]
    }

    pub const fn toggle_fast_math(&mut self) {
        self.is_vanilla_math = !self.is_vanilla_math;
    }

    /// `TrigHandler.getVanillaMathMovement` / `getShitMathMovement` movement output.
    fn movement_from_angles(wanted_x: f64, wanted_z: f64, sin: f32, cos: f32, f: f32) -> (f64, f64) {
        let denom = sin * sin + cos * cos;
        let x = ((f64::from(sin) * wanted_z + f64::from(cos) * wanted_x) as f32) / denom / f;
        let z = ((-f64::from(sin) * wanted_x + f64::from(cos) * wanted_z) as f32) / denom / f;
        (f64::from(x), f64::from(z))
    }

    fn vanilla_movement(&self, wanted_x: f64, wanted_z: f64, yaw: f32) -> (f64, f64) {
        let rad = GrimMath::movement_input_yaw_radians(yaw, self.client_version);
        let (sin, cos) = if self.client_version >= JavaMinecraftVersion::V_26_4 {
            (Self::vanilla_sin_26_4(f64::from(rad)), Self::vanilla_cos_26_4(f64::from(rad)))
        } else if self.client_version >= JavaMinecraftVersion::V_1_21_11 {
            (Self::vanilla_sin_1_21_11(f64::from(rad)), Self::vanilla_cos_1_21_11(f64::from(rad)))
        } else {
            (Self::vanilla_sin_legacy(rad), Self::vanilla_cos_legacy(rad))
        };
        Self::movement_from_angles(wanted_x, wanted_z, sin, cos, 0.1_f32)
    }

    fn fast_movement(&self, wanted_x: f64, wanted_z: f64, yaw: f32) -> (f64, f64) {
        let rad = GrimMath::movement_input_yaw_radians(yaw, self.client_version);
        let (sin, cos) = if self.client_version >= JavaMinecraftVersion::V_1_8 {
            (
                OPTIFINE_SIN[((rad * 651.8986_f32) as i32 as usize) & 4095],
                OPTIFINE_SIN[((rad * 651.8986_f32 + 1024.0_f32) as i32 as usize) & 4095],
            )
        } else {
            let shifted = rad + (std::f32::consts::PI / 2.0_f32);
            (
                LEGACY_FAST_SIN[((rad * 651.8986_f32) as i32 as usize) & 4095],
                LEGACY_FAST_SIN[((shifted * 651.8986_f32) as i32 as usize) & 4095],
            )
        };
        Self::movement_from_angles(wanted_x, wanted_z, sin, cos, 0.1_f32)
    }

    /// Mirrors `TrigHandler.setOffset`.
    pub fn set_offset(&mut self, offset: f64, actual_movement: Vec3d, start_vel: Vec3d, yaw: f32) {
        if offset == 0.0 || offset > 1.0E-3 {
            return;
        }
        if offset > 1.0E-5 {
            let true_move = actual_movement - start_vel;
            let (cx, cz) = self.vanilla_movement(true_move.x, true_move.z, yaw);
            let (fx, fz) = self.fast_movement(true_move.x, true_move.z, yaw);
            let cx = cx.abs();
            let cz = cz.abs();
            let fx = fx.abs();
            let fz = fz.abs();
            let min_correct = cx.min(cz).min((cx - cz).abs());
            let min_fast = fx.min(fz).min((fx - fz).abs());
            if min_correct == min_fast {
                return;
            }
            let prefer_vanilla = min_correct < min_fast;
            if prefer_vanilla != self.is_vanilla_math {
                self.buffer += 1.0;
            } else {
                self.buffer -= 0.25;
            }
            if self.buffer > 5.0 {
                self.buffer = 0.0;
                self.is_vanilla_math = !self.is_vanilla_math;
            }
            self.buffer = self.buffer.max(0.0);
        }
    }
}

/// Axis-aligned bounding box matching GrimAC `SimpleCollisionBox`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min_x: f64,
    pub min_y: f64,
    pub min_z: f64,
    pub max_x: f64,
    pub max_y: f64,
    pub max_z: f64,
    pub is_full_block: bool,
}

impl Default for Aabb {
    fn default() -> Self {
        Self::new(0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
    }
}

impl Aabb {
    pub const ZERO: Self = Self {
        min_x: 0.0,
        min_y: 0.0,
        min_z: 0.0,
        max_x: 0.0,
        max_y: 0.0,
        max_z: 0.0,
        is_full_block: false,
    };

    #[must_use]
    pub fn new(min_x: f64, min_y: f64, min_z: f64, max_x: f64, max_y: f64, max_z: f64) -> Self {
        let is_full_block = min_x == 0.0
            && min_y == 0.0
            && min_z == 0.0
            && max_x == 1.0
            && max_y == 1.0
            && max_z == 1.0;
        Self {
            min_x,
            min_y,
            min_z,
            max_x,
            max_y,
            max_z,
            is_full_block,
        }
    }

    #[must_use]
    pub const fn unit_at(x: i32, y: i32, z: i32) -> Self {
        let xf = x as f64;
        let yf = y as f64;
        let zf = z as f64;
        Self {
            min_x: xf,
            min_y: yf,
            min_z: zf,
            max_x: xf + 1.0,
            max_y: yf + 1.0,
            max_z: zf + 1.0,
            is_full_block: true,
        }
    }

    #[must_use]
    pub const fn from_pos_size(x: f64, y: f64, z: f64, width: f32, height: f32) -> Self {
        let hw = width as f64 / 2.0;
        Self {
            min_x: x - hw,
            min_y: y,
            min_z: z - hw,
            max_x: x + hw,
            max_y: y + height as f64,
            max_z: z + hw,
            is_full_block: false,
        }
    }

    #[must_use]
    pub fn from_pumpkin(b: PumpkinBox) -> Self {
        Self::new(b.min.x, b.min.y, b.min.z, b.max.x, b.max.y, b.max.z)
    }

    #[must_use]
    pub fn sort(mut self) -> Self {
        if self.min_x > self.max_x {
            std::mem::swap(&mut self.min_x, &mut self.max_x);
        }
        if self.min_y > self.max_y {
            std::mem::swap(&mut self.min_y, &mut self.max_y);
        }
        if self.min_z > self.max_z {
            std::mem::swap(&mut self.min_z, &mut self.max_z);
        }
        self
    }

    #[must_use]
    pub fn expand(self, x: f64, y: f64, z: f64) -> Self {
        Self {
            min_x: self.min_x - x,
            min_y: self.min_y - y,
            min_z: self.min_z - z,
            max_x: self.max_x + x,
            max_y: self.max_y + y,
            max_z: self.max_z + z,
            is_full_block: false,
        }
        .sort()
    }

    #[must_use]
    pub const fn expand_uniform(self, d: f64) -> Self {
        Self {
            min_x: self.min_x - d,
            min_y: self.min_y - d,
            min_z: self.min_z - d,
            max_x: self.max_x + d,
            max_y: self.max_y + d,
            max_z: self.max_z + d,
            is_full_block: false,
        }
    }

    #[must_use]
    pub const fn expand_min(mut self, x: f64, y: f64, z: f64) -> Self {
        self.min_x += x;
        self.min_y += y;
        self.min_z += z;
        self.is_full_block = false;
        self
    }

    #[must_use]
    pub const fn expand_max(mut self, x: f64, y: f64, z: f64) -> Self {
        self.max_x += x;
        self.max_y += y;
        self.max_z += z;
        self.is_full_block = false;
        self
    }

    #[must_use]
    pub const fn expand_to_coordinate(mut self, x: f64, y: f64, z: f64) -> Self {
        if x < 0.0 {
            self.min_x += x;
        } else {
            self.max_x += x;
        }
        if y < 0.0 {
            self.min_y += y;
        } else {
            self.max_y += y;
        }
        if z < 0.0 {
            self.min_z += z;
        } else {
            self.max_z += z;
        }
        self.is_full_block = false;
        self
    }

    #[must_use]
    pub fn expand_to_absolute_coordinates(self, x: f64, y: f64, z: f64) -> Self {
        self.expand_to_coordinate(
            x - (self.min_x + self.max_x) / 2.0,
            y - (self.min_y + self.max_y) / 2.0,
            z - (self.min_z + self.max_z) / 2.0,
        )
    }

    #[must_use]
    pub fn combine_to_minimum(mut self, x: f64, y: f64, z: f64) -> Self {
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.min_z = self.min_z.min(z);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
        self.max_z = self.max_z.max(z);
        self.is_full_block = false;
        self
    }

    #[must_use]
    pub fn encompass(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.min(other.min_x),
            min_y: self.min_y.min(other.min_y),
            min_z: self.min_z.min(other.min_z),
            max_x: self.max_x.max(other.max_x),
            max_y: self.max_y.max(other.max_y),
            max_z: self.max_z.max(other.max_z),
            is_full_block: false,
        }
    }

    #[must_use]
    pub const fn offset(self, x: f64, y: f64, z: f64) -> Self {
        Self {
            min_x: self.min_x + x,
            min_y: self.min_y + y,
            min_z: self.min_z + z,
            max_x: self.max_x + x,
            max_y: self.max_y + y,
            max_z: self.max_z + z,
            is_full_block: self.is_full_block,
        }
    }

    #[must_use]
    pub fn center(self) -> Vec3d {
        Vec3d::new(
            GrimMath::lerp(0.5, self.min_x, self.max_x),
            GrimMath::lerp(0.5, self.min_y, self.max_y),
            GrimMath::lerp(0.5, self.min_z, self.max_z),
        )
    }

    /// Inclusive collision check (`SimpleCollisionBox.isCollided`).
    #[must_use]
    pub fn is_collided(self, other: Self) -> bool {
        other.max_x >= self.min_x
            && other.min_x <= self.max_x
            && other.max_y >= self.min_y
            && other.min_y <= self.max_y
            && other.max_z >= self.min_z
            && other.min_z <= self.max_z
    }

    /// Strict box intersection without epsilon (`SimpleCollisionBox.intersects`).
    #[must_use]
    pub fn intersects_strict(self, other: Self) -> bool {
        self.min_x < other.max_x
            && self.max_x > other.min_x
            && self.min_y < other.max_y
            && self.max_y > other.min_y
            && self.min_z < other.max_z
            && self.max_z > other.min_z
    }

    /// Epsilon-shrunk intersection (`SimpleCollisionBox.isIntersected`).
    #[must_use]
    pub fn is_intersected(self, other: Self) -> bool {
        other.max_x - COLLISION_EPSILON > self.min_x
            && other.min_x + COLLISION_EPSILON < self.max_x
            && other.max_y - COLLISION_EPSILON > self.min_y
            && other.min_y + COLLISION_EPSILON < self.max_y
            && other.max_z - COLLISION_EPSILON > self.min_z
            && other.min_z + COLLISION_EPSILON < self.max_z
    }

    /// Strict XZ, inclusive Y (`SimpleCollisionBox.collidesVertically`).
    #[must_use]
    pub fn collides_vertically(self, other: Self) -> bool {
        other.max_x > self.min_x
            && other.min_x < self.max_x
            && other.max_y >= self.min_y
            && other.min_y <= self.max_y
            && other.max_z > self.min_z
            && other.min_z < self.max_z
    }

    /// Obstacle `self` collides against moving entity `other` along X.
    #[must_use]
    pub fn collide_x(self, other: Self, offset_x: f64) -> f64 {
        if offset_x != 0.0
            && (other.min_y - self.max_y) < -COLLISION_EPSILON
            && (other.max_y - self.min_y) > COLLISION_EPSILON
            && (other.min_z - self.max_z) < -COLLISION_EPSILON
            && (other.max_z - self.min_z) > COLLISION_EPSILON
        {
            if offset_x >= 0.0 {
                let max_move = self.min_x - other.max_x;
                if max_move < -COLLISION_EPSILON {
                    offset_x
                } else {
                    max_move.min(offset_x)
                }
            } else {
                let max_move = self.max_x - other.min_x;
                if max_move > COLLISION_EPSILON {
                    offset_x
                } else {
                    max_move.max(offset_x)
                }
            }
        } else {
            offset_x
        }
    }

    /// Obstacle `self` collides against moving entity `other` along Y.
    #[must_use]
    pub fn collide_y(self, other: Self, offset_y: f64) -> f64 {
        if offset_y != 0.0
            && (other.min_x - self.max_x) < -COLLISION_EPSILON
            && (other.max_x - self.min_x) > COLLISION_EPSILON
            && (other.min_z - self.max_z) < -COLLISION_EPSILON
            && (other.max_z - self.min_z) > COLLISION_EPSILON
        {
            if offset_y >= 0.0 {
                let max_move = self.min_y - other.max_y;
                if max_move < -COLLISION_EPSILON {
                    offset_y
                } else {
                    max_move.min(offset_y)
                }
            } else {
                let max_move = self.max_y - other.min_y;
                if max_move > COLLISION_EPSILON {
                    offset_y
                } else {
                    max_move.max(offset_y)
                }
            }
        } else {
            offset_y
        }
    }

    /// Obstacle `self` collides against moving entity `other` along Z.
    #[must_use]
    pub fn collide_z(self, other: Self, offset_z: f64) -> f64 {
        if offset_z != 0.0
            && (other.min_x - self.max_x) < -COLLISION_EPSILON
            && (other.max_x - self.min_x) > COLLISION_EPSILON
            && (other.min_y - self.max_y) < -COLLISION_EPSILON
            && (other.max_y - self.min_y) > COLLISION_EPSILON
        {
            if offset_z >= 0.0 {
                let max_move = self.min_z - other.max_z;
                if max_move < -COLLISION_EPSILON {
                    offset_z
                } else {
                    max_move.min(offset_z)
                }
            } else {
                let max_move = self.max_z - other.min_z;
                if max_move > COLLISION_EPSILON {
                    offset_z
                } else {
                    max_move.max(offset_z)
                }
            }
        } else {
            offset_z
        }
    }

    #[must_use]
    pub fn collide_axis(self, other: Self, axis: Axis, offset: f64) -> f64 {
        match axis {
            Axis::X => self.collide_x(other, offset),
            Axis::Y => self.collide_y(other, offset),
            Axis::Z => self.collide_z(other, offset),
        }
    }

    /// `SimpleCollisionBox.getYPointPositions()` for 1.21+ step-up collection.
    #[must_use]
    pub fn y_point_positions(self) -> Vec<f64> {
        let sx = self.max_x - self.min_x;
        let sy = self.max_y - self.min_y;
        let sz = self.max_z - self.min_z;
        if sx < COLLISION_EPSILON || sy < COLLISION_EPSILON || sz < COLLISION_EPSILON {
            return Vec::new();
        }
        let find_bits = |min: f64, max: f64| -> i32 {
            if min < -COLLISION_EPSILON || max > 1.000_000_1 {
                return -1;
            }
            for bit_shift in 0..=3 {
                let factor = f64::from(1_i32 << bit_shift);
                let smin = min * factor;
                let smax = max * factor;
                if (smin - smin.round()).abs() < COLLISION_EPSILON * factor
                    && (smax - smax.round()).abs() < COLLISION_EPSILON * factor
                {
                    return bit_shift;
                }
            }
            -1
        };
        let xb = find_bits(self.min_x, self.max_x);
        let yb = find_bits(self.min_y, self.max_y);
        let zb = find_bits(self.min_z, self.max_z);
        if xb < 0 || yb < 0 || zb < 0 {
            return vec![self.min_y, self.max_y];
        }
        if xb == 0 && yb == 0 && zb == 0 {
            return vec![0.0, 1.0];
        }
        let steps = 1_i32 << yb;
        (0..=steps)
            .map(|i| f64::from(i) / f64::from(steps))
            .collect()
    }

    #[must_use]
    pub fn cut_vector(self, v: Vec3d) -> Vec3d {
        let s = self.sort_const();
        Vec3d::new(
            v.x.clamp(s.min_x, s.max_x),
            v.y.clamp(s.min_y, s.max_y),
            v.z.clamp(s.min_z, s.max_z),
        )
    }

    #[must_use]
    pub const fn sort_const(self) -> Self {
        let (min_x, max_x) = if self.min_x > self.max_x {
            (self.max_x, self.min_x)
        } else {
            (self.min_x, self.max_x)
        };
        let (min_y, max_y) = if self.min_y > self.max_y {
            (self.max_y, self.min_y)
        } else {
            (self.min_y, self.max_y)
        };
        let (min_z, max_z) = if self.min_z > self.max_z {
            (self.max_z, self.min_z)
        } else {
            (self.min_z, self.max_z)
        };
        Self {
            min_x,
            min_y,
            min_z,
            max_x,
            max_y,
            max_z,
            is_full_block: self.is_full_block,
        }
    }

    #[must_use]
    pub fn between_closed(self) -> Vec<BlockPos> {
        let s = self.sort_const();
        let mut out = Vec::new();
        let x0 = GrimMath::floor(s.min_x);
        let y0 = GrimMath::floor(s.min_y);
        let z0 = GrimMath::floor(s.min_z);
        let x1 = GrimMath::floor(s.max_x);
        let y1 = GrimMath::floor(s.max_y);
        let z1 = GrimMath::floor(s.max_z);
        for z in z0..=z1 {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    out.push(BlockPos::new(x, y, z));
                }
            }
        }
        out
    }

    /// Mirrors `SimpleCollisionBox.betweenCornersInDirection`.
    #[must_use]
    pub fn between_corners_in_direction(self, dir: Vec3d) -> Vec<BlockPos> {
        let s = self.sort();
        Self::between_corners_in_direction_bounds(
            GrimMath::floor(s.min_x),
            GrimMath::floor(s.min_y),
            GrimMath::floor(s.min_z),
            GrimMath::floor(s.max_x),
            GrimMath::floor(s.max_y),
            GrimMath::floor(s.max_z),
            dir,
        )
    }

    /// Mirrors `SimpleCollisionBox.betweenCornersInDirection(x0, y0, z0, x1, y1, z1, dir)`.
    #[must_use]
    pub fn between_corners_in_direction_bounds(
        ax: i32,
        ay: i32,
        az: i32,
        bx: i32,
        by: i32,
        bz: i32,
        dir: Vec3d,
    ) -> Vec<BlockPos> {
        let p0 = [ax.min(bx), ay.min(by), az.min(bz)];
        let p1 = [ax.max(bx), ay.max(by), az.max(bz)];
        let order = if dir.x.abs() < dir.z.abs() {
            [1_usize, 2, 0]
        } else {
            [1_usize, 0, 2]
        };
        let d = [dir.x, dir.y, dir.z];
        let mut start = [0_i32; 3];
        let mut end = [0_i32; 3];
        let mut step = [0_i32; 3];
        for i in 0..3 {
            if d[i] >= 0.0 {
                start[i] = p0[i];
                end[i] = p1[i];
                step[i] = 1;
            } else {
                start[i] = p1[i];
                end[i] = p0[i];
                step[i] = -1;
            }
        }
        let mut out = Vec::new();
        let [a, b, c] = order;
        let mut ia = start[a];
        loop {
            let mut ib = start[b];
            loop {
                let mut ic = start[c];
                loop {
                    let mut coord = [0_i32; 3];
                    coord[a] = ia;
                    coord[b] = ib;
                    coord[c] = ic;
                    out.push(BlockPos::new(coord[0], coord[1], coord[2]));
                    if ic == end[c] {
                        break;
                    }
                    ic += step[c];
                }
                if ib == end[b] {
                    break;
                }
                ib += step[b];
            }
            if ia == end[a] {
                break;
            }
            ia += step[a];
        }
        out
    }

    #[must_use]
    pub fn contains_strict(self, p: Vec3d) -> bool {
        p.x > self.min_x
            && p.x < self.max_x
            && p.y > self.min_y
            && p.y < self.max_y
            && p.z > self.min_z
            && p.z < self.max_z
    }
}

/// Ray record matching `ac.grim.grimac.utils.nmsutil.Ray`.
#[derive(Debug, Clone, Copy)]
pub struct Ray {
    pub origin: Vec3d,
    pub direction: Vec3d,
}

impl Ray {
    #[must_use]
    pub fn from_look(origin: Vec3d, yaw: f32, pitch: f32, trig: &TrigHandler) -> Self {
        Self {
            origin,
            direction: ReachUtils::get_look(yaw, pitch, trig),
        }
    }

    #[must_use]
    pub fn point_at(self, distance: f64) -> Vec3d {
        self.origin + self.direction * distance
    }
}

/// Ray/box reach utilities matching `ReachUtils`.
pub struct ReachUtils;

impl ReachUtils {
    /// Version-aware `ReachUtils.getLook` (`<= 1.12.2` legacy vs `1.13+` modern).
    #[must_use]
    pub fn get_look(yaw: f32, pitch: f32, trig: &TrigHandler) -> Vec3d {
        if trig.client_version <= JavaMinecraftVersion::V_1_12_2 {
            let yaw_rad = GrimMath::radians(-yaw) - (PI as f32);
            let pitch_rad = GrimMath::radians(-pitch);
            let pitch_cos = -trig.cos(pitch_rad);
            return Vec3d::new(
                f64::from(trig.sin(yaw_rad) * pitch_cos),
                f64::from(trig.sin(pitch_rad)),
                f64::from(trig.cos(yaw_rad) * pitch_cos),
            );
        }
        let pitch_rad = GrimMath::radians(pitch);
        let yaw_rad = GrimMath::radians(-yaw);
        let pitch_cos = trig.cos(pitch_rad);
        Vec3d::new(
            f64::from(trig.sin(yaw_rad) * pitch_cos),
            f64::from(-trig.sin(pitch_rad)),
            f64::from(trig.cos(yaw_rad) * pitch_cos),
        )
    }

    #[must_use]
    pub fn is_vec_inside(box_: Aabb, p: Vec3d) -> bool {
        box_.contains_strict(p)
    }

    /// MC 1.8 / GrimAC `calculateIntercept` returning `(hit_pos, face)`.
    #[must_use]
    pub fn calculate_intercept(
        box_: Aabb,
        origin: Vec3d,
        end: Vec3d,
    ) -> Option<(Vec3d, BlockDirection)> {
        const EPS_SQ: f64 = 1.000_000_011_686_097_4E-7;

        let dx = end.x - origin.x;
        let dy = end.y - origin.y;
        let dz = end.z - origin.z;

        let interp_x = |target_x: f64| -> Option<Vec3d> {
            if dx * dx < EPS_SQ {
                return None;
            }
            let t = (target_x - origin.x) / dx;
            if (0.0..=1.0).contains(&t) {
                let p = Vec3d::new(origin.x + dx * t, origin.y + dy * t, origin.z + dz * t);
                if p.y >= box_.min_y && p.y <= box_.max_y && p.z >= box_.min_z && p.z <= box_.max_z
                {
                    return Some(p);
                }
            }
            None
        };
        let interp_y = |target_y: f64| -> Option<Vec3d> {
            if dy * dy < EPS_SQ {
                return None;
            }
            let t = (target_y - origin.y) / dy;
            if (0.0..=1.0).contains(&t) {
                let p = Vec3d::new(origin.x + dx * t, origin.y + dy * t, origin.z + dz * t);
                if p.x >= box_.min_x && p.x <= box_.max_x && p.z >= box_.min_z && p.z <= box_.max_z
                {
                    return Some(p);
                }
            }
            None
        };
        let interp_z = |target_z: f64| -> Option<Vec3d> {
            if dz * dz < EPS_SQ {
                return None;
            }
            let t = (target_z - origin.z) / dz;
            if (0.0..=1.0).contains(&t) {
                let p = Vec3d::new(origin.x + dx * t, origin.y + dy * t, origin.z + dz * t);
                if p.x >= box_.min_x && p.x <= box_.max_x && p.y >= box_.min_y && p.y <= box_.max_y
                {
                    return Some(p);
                }
            }
            None
        };

        let candidates = [
            (interp_x(box_.min_x), BlockDirection::West),
            (interp_x(box_.max_x), BlockDirection::East),
            (interp_y(box_.min_y), BlockDirection::Down),
            (interp_y(box_.max_y), BlockDirection::Up),
            (interp_z(box_.min_z), BlockDirection::North),
            (interp_z(box_.max_z), BlockDirection::South),
        ];

        let mut best: Option<(Vec3d, BlockDirection)> = None;
        let mut best_dist_sq = f64::INFINITY;
        for (hit, face) in candidates {
            if let Some(p) = hit {
                let d_sq = origin.distance_sq(p);
                if best.is_none() || d_sq < best_dist_sq {
                    best_dist_sq = d_sq;
                    best = Some((p, face));
                }
            }
        }
        best
    }

    #[must_use]
    pub fn min_reach_to_box(x: f64, y: f64, z: f64, eye_heights: &[f64], target: Aabb) -> f64 {
        let mut min_sq = f64::MAX;
        for &eye in eye_heights {
            let origin = Vec3d::new(x, y + eye, z);
            let clamped = target.cut_vector(origin);
            min_sq = min_sq.min(origin.distance_sq(clamped));
        }
        min_sq.sqrt()
    }
}

/// Sliding-window mode estimator matching `RunningMode`.
#[derive(Debug, Clone)]
pub struct RunningMode {
    max_size: usize,
    queue: VecDeque<u64>,
    counts: HashMap<u64, usize>,
}

impl RunningMode {
    const THRESHOLD: f64 = 1.0E-3;

    #[must_use]
    pub fn new(max_size: usize) -> Self {
        Self {
            max_size,
            queue: VecDeque::with_capacity(max_size),
            counts: HashMap::new(),
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn add(&mut self, value: f64) {
        if self.max_size == 0 {
            return;
        }
        // Verbatim `RunningMode.add`: pop evicted canonical key BEFORE scanning `popularityMap`.
        if self.queue.len() >= self.max_size
            && let Some(old_key) = self.queue.pop_front()
            && let Some(count) = self.counts.get_mut(&old_key)
        {
            if *count <= 1 {
                self.counts.remove(&old_key);
            } else {
                *count -= 1;
            }
        }
        let bucket = Self::find_bucket(&self.counts, value).unwrap_or_else(|| value.to_bits());
        self.queue.push_back(bucket);
        *self.counts.entry(bucket).or_insert(0) += 1;
    }

    fn find_bucket(counts: &HashMap<u64, usize>, value: f64) -> Option<u64> {
        counts
            .keys()
            .copied()
            .find(|&k| (f64::from_bits(k) - value).abs() < Self::THRESHOLD)
    }

    #[must_use]
    pub fn mode(&self) -> (f64, usize) {
        let mut best_val = 0.0;
        let mut best_count = 0_usize;
        for (&bits, &count) in &self.counts {
            if count > best_count {
                best_count = count;
                best_val = f64::from_bits(bits);
            }
        }
        (best_val, best_count)
    }
}
