//! Bit-for-bit IEEE-754 & byte-for-byte behavioral parity tests against original GrimAC
//! (commit `509db8228f475b185881a7978fe093df2f1d7d9d`).
//!
//! All golden 32-bit (`u32`) and 64-bit (`u64`) IEEE-754 bit patterns and full-table
//! FNV-1a hashes were extracted directly by executing the pinned GrimAC Java classes
//! (`VanillaMath`, `V1_21_11VanillaMath`, `V26_4VanillaMath`, `OptifineFastMath`,
//! `LegacyFastMath`, `GrimMath`, `Vec2`, `VectorUtils`, `ReachUtils`, `Riptide`,
//! `JumpPower`, `PredictionEngineElytra`, `BlockProperties`, `BlockBreakSpeed`,
//! `FluidFallingAdjustedMovement`, `AimProcessor`, `CompensatedFireworks`).

use std::fs;
use std::path::{Path, PathBuf};

use grimac_core::checks::aim::AimChecks;
use grimac_core::checks::badpackets::BadPacketsChecks;
use grimac_core::checks::crash::CrashChecks;
use grimac_core::checks::elytra::ElytraChecks;
use grimac_core::checks::prediction::PredictionChecks;
use grimac_core::checks::velocity::{round_trip_legacy_vector, round_trip_lp_vector};
use grimac_core::collisions::{
    BlockBreakSpeed, BlockProperties, effect_ids, fluid_falling_adjusted_movement_versioned,
    jump_from_ground_versioned, riptide_velocity,
};
use grimac_core::config::GrimConfig;
use grimac_core::data::{PositionUpdate, PredictionComplete, RotationUpdate, StuckSpeed};
use grimac_core::discord::DiscordWebhook;
use grimac_core::entities::{CompensatedEntities, CompensatedFireworks};
use grimac_core::math::{
    Aabb, COLLISION_EPSILON, DEGREES_TO_RADIANS, GrimMath, MINIMUM_DIVISOR, ReachUtils,
    TrigHandler, Vec2f, Vec3d,
};
use grimac_core::prediction::engines::PredictionEngine;
use grimac_core::prediction::{ModernInputTransformer, PhysicsState};
use grimac_core::punishment::PunishmentManager;
use grimac_core::world::{BorderExtent, CompensatedWorldBorder};
use pumpkin_data::{Block, BlockDirection};
use pumpkin_util::version::JavaMinecraftVersion as V;
use uuid::Uuid;

fn fnv1a_f32(mut h: u64, v: f32) -> u64 {
    for b in v.to_bits().to_le_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn assert_vec3_bits(actual: Vec3d, expected: (u64, u64, u64), label: &str) {
    assert_eq!(
        (actual.x.to_bits(), actual.y.to_bits(), actual.z.to_bits()),
        expected,
        "{label}: actual=({:#018x}, {:#018x}, {:#018x}) expected=({:#018x}, {:#018x}, {:#018x})",
        actual.x.to_bits(),
        actual.y.to_bits(),
        actual.z.to_bits(),
        expected.0,
        expected.1,
        expected.2,
    );
}

fn make_trig(version: V, is_vanilla_math: bool) -> TrigHandler {
    let mut t = TrigHandler::default();
    t.client_version = version;
    t.is_vanilla_math = is_vanilla_math;
    t
}

fn grim_root() -> PathBuf {
    if let Ok(p) = std::env::var("GRIM_SRC") {
        return PathBuf::from(p);
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest.join("../../..").join("Grim")
}

// ============================================================================
// 1. ALL 5 TRIG TABLES — Full 65,536 / 4,096 table sweeps + edge angle bits
// ============================================================================

#[test]
fn trig_all_5_tables_full_sweep_and_edge_angles_bit_exact() {
    // Full-table FNV-1a hashes over all 65,536 / 4,096 sin & cos slots
    // (204,800 floats = 819,200 bytes verified bit-for-bit against GrimAC Java).
    let mut trig_legacy = make_trig(V::V_1_21_4, true);
    let mut trig_12111 = make_trig(V::V_1_21_11, true);
    let mut trig_264 = make_trig(V::V_26_4_1, true);
    let mut trig_opti = make_trig(V::V_1_21_4, false);
    let mut trig_lfast = make_trig(V::V_1_7_2, false);

    let mut h_leg = 0xcbf2_9ce4_8422_2325_u64;
    let mut h_12111 = 0xcbf2_9ce4_8422_2325_u64;
    let mut h_264 = 0xcbf2_9ce4_8422_2325_u64;
    for i in 0..65_536_u32 {
        let a_leg = (i as f32 + 0.5_f32) / 10_430.378_f32;
        h_leg = fnv1a_f32(h_leg, TrigHandler::vanilla_sin_legacy(a_leg));
        h_leg = fnv1a_f32(h_leg, TrigHandler::vanilla_cos_legacy(a_leg));

        let a_12111 = (f64::from(i) + 0.5) / 10_430.378_350_470_453;
        h_12111 = fnv1a_f32(h_12111, TrigHandler::vanilla_sin_1_21_11(a_12111));
        h_12111 = fnv1a_f32(h_12111, TrigHandler::vanilla_cos_1_21_11(a_12111));

        let a_264 = f64::from(i) / 10_430.378_350_470_453;
        h_264 = fnv1a_f32(h_264, TrigHandler::vanilla_sin_26_4(a_264));
        h_264 = fnv1a_f32(h_264, TrigHandler::vanilla_cos_26_4(a_264));
    }
    assert_eq!(h_leg, 0xc18b_98de_80da_98fd_u64, "VanillaMath full 65536-entry sin/cos sweep mismatch");
    assert_eq!(h_12111, 0xc18b_98de_80da_98fd_u64, "V1_21_11VanillaMath full 65536-entry sin/cos sweep mismatch");
    assert_eq!(h_264, 0xf08a_65cb_44b5_4ac5_u64, "V26_4VanillaMath full 65536-entry sin/cos sweep mismatch");

    let mut h_opti = 0xcbf2_9ce4_8422_2325_u64;
    let mut h_lfast = 0xcbf2_9ce4_8422_2325_u64;
    for i in 0..4_096_u32 {
        let a_fast = (i as f32 + 0.5_f32) / 651.8986_f32;
        h_opti = fnv1a_f32(h_opti, trig_opti.sin(a_fast));
        h_opti = fnv1a_f32(h_opti, trig_opti.cos(a_fast));

        h_lfast = fnv1a_f32(h_lfast, trig_lfast.sin(a_fast));
        h_lfast = fnv1a_f32(h_lfast, trig_lfast.cos(a_fast));
    }
    assert_eq!(h_opti, 0xf10b_43dd_0bfe_0835_u64, "OptifineFastMath full 4096-entry sin/cos sweep mismatch");
    assert_eq!(h_lfast, 0x71a8_d9e7_2871_ba19_u64, "LegacyFastMath full 4096-entry sin/cos sweep mismatch");

    // 18 edge & negative angles verified bit-for-bit across all 5 TrigHandler dispatch modes.
    #[allow(clippy::type_complexity)]
    let samples: [(u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32); 18] = [
        (0x0000_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000),
        (0x8000_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000),
        (0x3f00_0000, 0x3ef5_752e, 0x3f60_a9d2, 0x3ef5_752e, 0x3f60_a9d2, 0x3ef5_752e, 0x3f60_a9d2, 0x3ef4_cfb1, 0x3f60_d6f2, 0x3ef5_27f8, 0x3f60_bee3),
        (0xbf00_0000, 0xbef5_752e, 0x3f60_a6cf, 0xbef5_752e, 0x3f60_a6cf, 0xbef5_752e, 0x3f60_a9d2, 0xbef4_cfb1, 0x3f60_a6cf, 0xbef4_7762, 0x3f60_bee5),
        (0x3f80_0000, 0x3f57_695c, 0x3f0a_5341, 0x3f57_695c, 0x3f0a_5341, 0x3f57_695c, 0x3f0a_5341, 0x3f57_39c7, 0x3f0a_9d3d, 0x3f57_54fb, 0x3f0a_72f6),
        (0xbf80_0000, 0xbf57_695c, 0x3f0a_4df7, 0xbf57_695c, 0x3f0a_4df7, 0xbf57_695c, 0x3f0a_5341, 0xbf57_39c7, 0x3f0a_48ad, 0xbf57_1e8c, 0x3f0a_72f8),
        (0x3fc9_0fdb, 0x3f80_0000, 0x250d_3132, 0x3f80_0000, 0x250d_3132, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0xb3bb_bd2e),
        (0xbfc9_0fdb, 0xbf80_0000, 0x0000_0000, 0xbf80_0000, 0x0000_0000, 0xbf80_0000, 0x0000_0000, 0xbf80_0000, 0x0000_0000, 0xbf80_0000, 0x0000_0000),
        (0x4049_0fdb, 0x250d_3132, 0xbf80_0000, 0x250d_3132, 0xbf80_0000, 0x0000_0000, 0xbf80_0000, 0x0000_0000, 0xbf80_0000, 0xb3bb_bd2e, 0xbf80_0000),
        (0xc049_0fdb, 0x250d_3132, 0xbf80_0000, 0x250d_3132, 0xbf80_0000, 0x8000_0000, 0xbf80_0000, 0x0000_0000, 0xbf80_0000, 0xb3bb_bd2e, 0xbf80_0000),
        (0x40c9_0fdb, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000),
        (0x4145_87e6, 0xbe60_2b08, 0x3f79_ca5e, 0xbe60_2b08, 0x3f79_ca5e, 0xbe60_2b08, 0x3f79_ca5e, 0xbe60_5c13, 0x3f79_c79d, 0xbe5f_97d0, 0x3f79_d29c),
        (0xc2c5_87e6, 0x3f7b_2848, 0xbe46_3b4d, 0x3f7b_2848, 0xbe46_3b4d, 0x3f7b_297f, 0xbe46_22a5, 0x3f7b_2848, 0xbe46_3b4d, 0x3f7b_1e88, 0xbe47_0096),
        (0x3f49_0fdb, 0x3f35_04f3, 0x3f35_04f3, 0x3f35_04f3, 0x3f35_04f3, 0x3f35_04f3, 0x3f35_04f3, 0x3f35_04f3, 0x3f35_04f3, 0x3f35_287b, 0x3f34_e165),
        (0xc017_5ade, 0xbf33_6ee4, 0xbf36_977c, 0xbf33_6ee4, 0xbf36_977c, 0xbf33_6ee4, 0xbf36_977c, 0xbf33_a029, 0xbf36_6704, 0xbf33_c3f8, 0xbf36_43ba),
        (0x40c9_0fdb, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000, 0x0000_0000, 0x3f80_0000),
        (0x414a_872b, 0x3dbb_407e, 0x3f7e_ed7e, 0x3dbb_407e, 0x3f7e_ed7e, 0x3dbb_728c, 0x3f7e_eceb, 0x3db9_19dd, 0x3f7e_f3c7, 0x3dba_aa54, 0x3f7e_ef37),
        (0xc196_d05c, 0xbb0a_3ae0, 0x3f7f_ffdb, 0xbb0a_3ae0, 0x3f7f_ffdb, 0xbb10_835d, 0x3f7f_ffd7, 0xbac9_0fd4, 0x3f7f_ffec, 0xba48_f443, 0x3f7f_fffb),
    ];

    for (a_bits, ls, lc, s21, c21, s26, c26, os, oc, fs, fc) in samples {
        let a = f32::from_bits(a_bits);
        assert_eq!(trig_legacy.sin(a).to_bits(), ls, "legacy sin({a_bits:#x})");
        assert_eq!(trig_legacy.cos(a).to_bits(), lc, "legacy cos({a_bits:#x})");
        assert_eq!(trig_12111.sin(a).to_bits(), s21, "v1.21.11 sin({a_bits:#x})");
        assert_eq!(trig_12111.cos(a).to_bits(), c21, "v1.21.11 cos({a_bits:#x})");
        assert_eq!(trig_264.sin(a).to_bits(), s26, "v26.4 sin({a_bits:#x})");
        assert_eq!(trig_264.cos(a).to_bits(), c26, "v26.4 cos({a_bits:#x})");
        assert_eq!(trig_opti.sin(a).to_bits(), os, "optifine sin({a_bits:#x})");
        assert_eq!(trig_opti.cos(a).to_bits(), oc, "optifine cos({a_bits:#x})");
        assert_eq!(trig_lfast.sin(a).to_bits(), fs, "legacy_fast sin({a_bits:#x})");
        assert_eq!(trig_lfast.cos(a).to_bits(), fc, "legacy_fast cos({a_bits:#x})");
    }

    // Keep toggle_fast_math exercised
    trig_legacy.toggle_fast_math();
    assert!(!trig_legacy.is_vanilla_math);
    trig_12111.toggle_fast_math();
    assert!(!trig_12111.is_vanilla_math);
    trig_264.toggle_fast_math();
    assert!(!trig_264.is_vanilla_math);
    trig_opti.toggle_fast_math();
    assert!(trig_opti.is_vanilla_math);
    trig_lfast.toggle_fast_math();
    assert!(trig_lfast.is_vanilla_math);
}

// ============================================================================
// 2. GrimMath & Vec2f & Vec3d Bit-for-Bit Parity
// ============================================================================

#[test]
fn grim_math_bit_for_bit_match_grim_java() {
    assert_eq!(MINIMUM_DIVISOR.to_bits(), 0x3f81_9ce0_84b5_dcca_u64);
    assert_eq!(COLLISION_EPSILON, 1.0E-7);
    assert_eq!(DEGREES_TO_RADIANS.to_bits(), ((std::f64::consts::PI as f32) / 180.0_f32).to_bits());

    let gcd_cases: [(u64, u64, u64); 7] = [
        (0x0000_0000_0000_0000, 0x3ff8_0000_0000_0000, 0x0000_0000_0000_0000),
        (0x3ff8_0000_0000_0000, 0x0000_0000_0000_0000, 0x3ff8_0000_0000_0000),
        (0x3fd3_3333_3333_3333, 0x3fc3_3333_3333_3333, 0x3fc3_3333_3333_3333),
        (0x3fc3_3333_3333_3333, 0x3fd3_3333_3333_3333, 0x3fc3_3333_3333_3333),
        (0x3ff3_c0ca_2a5b_1d5d, 0x3fdd_3c08_596a_d561, 0x3f89_22f4_20ce_ada0),
        (0x3fb2_6e97_8d4f_df3b, 0x3fbb_a5e3_53f7_ced9, 0x3fa2_6e97_8d4f_df3a),
        (0x4003_3333_3333_3333, 0x400c_cccc_cccc_cccd, 0x3ff3_3333_3333_3332),
    ];
    for (a, b, exp) in gcd_cases {
        let got = GrimMath::gcd(f64::from_bits(a), f64::from_bits(b));
        assert_eq!(got.to_bits(), exp, "gcd({a:#x}, {b:#x})");
    }

    let d_cases: [(u64, i32, i32, i32, i32, u64, u64, i32); 8] = [
        (0xc00c_0000_0000_0000, -4, -3, -4, -3, 0x3fe0_0000_0000_0000, 0x3cac_0000_0000_0000, -1),
        (0xbff0_0000_0000_0000, -1, -1, -1, -1, 0x0000_0000_0000_0000, 0x3c90_0000_0000_0000, -1),
        (0xbf1a_36e2_eb1c_432d, -1, 0, -1, 0, 0x3fef_ff2e_48e8_a71e, 0x3f1a_36e2_eb1c_432d, -1),
        (0x0000_0000_0000_0000, 0, 0, 0, 0, 0x0000_0000_0000_0000, 0x0000_0000_0000_0000, 0),
        (0x3f1a_36e2_eb1c_432d, 0, 1, 0, 1, 0x3f1a_36e2_eb1c_432d, 0x3f1a_36e2_eb1c_432d, 1),
        (0x3ff0_0000_0000_0000, 1, 1, 1, 1, 0x0000_0000_0000_0000, 0x3c90_0000_0000_0000, 1),
        (0x4006_0000_0000_0000, 2, 3, 2, 3, 0x3fe8_0000_0000_0000, 0x3ca6_0000_0000_0000, 1),
        (0x4059_3fff_ff94_a036, 100, 101, 100, 101, 0x3fef_ffff_ca50_1b00, 0x3e7a_d7f2_9940_0000, 1),
    ];
    for (bits, fl, ce, mfl, mce, frac, hcoll, sign) in d_cases {
        let d = f64::from_bits(bits);
        assert_eq!(GrimMath::floor(d), fl, "floor({bits:#x})");
        assert_eq!(GrimMath::ceil(d), ce, "ceil({bits:#x})");
        assert_eq!(GrimMath::mojang_floor(d), mfl, "mojang_floor({bits:#x})");
        assert_eq!(GrimMath::mojang_ceil(d), mce, "mojang_ceil({bits:#x})");
        assert_eq!(GrimMath::frac(d).to_bits(), frac, "frac({bits:#x})");
        assert_eq!(
            GrimMath::distance_to_horizontal_collision(d).to_bits(),
            hcoll,
            "distance_to_horizontal_collision({bits:#x})"
        );
        assert_eq!(GrimMath::sign(d), sign, "sign({bits:#x})");
    }

    let pos_cases: [(i32, i32, i32, i64, i64); 4] = [
        (0, 0, 0, 0, 0),
        (100, -64, 200, 27_487_791_517_632, 6_979_507_695_959),
        (-30_000_000, 319, -30_000_000, -8_246_337_056_322_092_737, -31_700_545_879_300),
        (12_345, 64, -67_890, 3_393_642_361_053_248, -44_868_008_595_355),
    ];
    for (x, y, z, as_long, hash) in pos_cases {
        assert_eq!(GrimMath::as_long(x, y, z), as_long, "as_long({x},{y},{z})");
        assert_eq!(GrimMath::hash_code(f64::from(x), y, f64::from(z)), hash, "hash_code({x},{y},{z})");
    }

    // Pre-1.9 vs 1.9+ yaw radians (note -271.125 differs by 1 ULP: 0xc0976cbe vs 0xc0976cbd!)
    let yaw_cases: [(u32, u32, u32); 7] = [
        (0x0000_0000, 0x0000_0000, 0x0000_0000),
        (0x4234_0000, 0x3f49_0fdb, 0x3f49_0fdb),
        (0xc234_0000, 0xbf49_0fdb, 0xbf49_0fdb),
        (0x42b4_0000, 0x3fc9_0fdb, 0x3fc9_0fdb),
        (0x4309_599a, 0x4019_6be3, 0x4019_6be3),
        (0xc387_9000, 0xc097_6cbe, 0xc097_6cbd),
        (0x43b4_0000, 0x40c9_0fdb, 0x40c9_0fdb),
    ];
    for (yaw_bits, pre19, post19) in yaw_cases {
        let yaw = f32::from_bits(yaw_bits);
        assert_eq!(
            GrimMath::movement_input_yaw_radians(yaw, V::V_1_8).to_bits(),
            pre19,
            "pre-1.9 yaw radians ({yaw_bits:#x})"
        );
        assert_eq!(
            GrimMath::movement_input_yaw_radians(yaw, V::V_1_9).to_bits(),
            post19,
            "post-1.9 yaw radians ({yaw_bits:#x})"
        );
    }

    // Vec2f exact threshold 1.0E-4f
    assert_eq!(Vec2f::new(5.0e-5, 0.0).normalized(), Vec2f::ZERO);
    assert_eq!(Vec2f::new(1.0, 1.0).length().to_bits(), (2.0_f64.sqrt() as f32).to_bits());
}

// ============================================================================
// 3. ReachUtils::get_look & ReachUtils::calculate_intercept Bit-for-Bit Parity
// ============================================================================

#[test]
fn reach_utils_look_and_intercept_bit_exact() {
    let t_112 = make_trig(V::V_1_12_2, true);
    let t_1214 = make_trig(V::V_1_21_4, true);
    let t_12111 = make_trig(V::V_1_21_11, true);
    let t_264 = make_trig(V::V_26_4_1, true);
    let t_opti = make_trig(V::V_1_21_4, false);

    #[allow(clippy::type_complexity)]
    let look_cases: [(u32, u32, (u64, u64, u64), (u64, u64, u64), (u64, u64, u64), (u64, u64, u64), (u64, u64, u64)); 6] = [
        (
            0x0000_0000, 0x0000_0000,
            (0xbca1_a626_4000_0000, 0x0000_0000_0000_0000, 0x3ff0_0000_0000_0000),
            (0x0000_0000_0000_0000, 0x8000_0000_0000_0000, 0x3ff0_0000_0000_0000),
            (0x0000_0000_0000_0000, 0x8000_0000_0000_0000, 0x3ff0_0000_0000_0000),
            (0x0000_0000_0000_0000, 0x8000_0000_0000_0000, 0x3ff0_0000_0000_0000),
            (0x0000_0000_0000_0000, 0x8000_0000_0000_0000, 0x3ff0_0000_0000_0000),
        ),
        (
            0x4234_0000, 0xc1f0_0000,
            (0xbfe3_98a5_c000_0000, 0x3fdf_ff8b_e000_0000, 0x3fe3_98a5_c000_0000),
            (0xbfe3_985e_a000_0000, 0x3fdf_ff8b_e000_0000, 0x3fe3_985e_a000_0000),
            (0xbfe3_985e_a000_0000, 0x3fdf_ff8b_e000_0000, 0x3fe3_97e3_a000_0000),
            (0xbfe3_98a5_c000_0000, 0x3fdf_ff8b_e000_0000, 0x3fe3_98a5_c000_0000),
            (0xbfe3_9597_2000_0000, 0x3fdf_f8be_6000_0000, 0x3fe3_9597_2000_0000),
        ),
        (
            0xc307_c000, 0x42b3_0000,
            (0x3f78_ef3c_4000_0000, 0xbfef_ffae_6000_0000, 0xbf79_988c_8000_0000),
            (0x3f79_3603_6000_0000, 0xbfef_ffae_6000_0000, 0xbf79_e08d_6000_0000),
            (0x3f79_3603_6000_0000, 0xbfef_ffae_6000_0000, 0xbf79_e08d_6000_0000),
            (0x3f78_ef3c_4000_0000, 0xbfef_ffb0_2000_0000, 0xbf79_9929_2000_0000),
            (0x3f7a_53e9_4000_0000, 0xbfef_ffa7_2000_0000, 0xbf7a_fb65_c000_0000),
        ),
        (
            0x4334_0000, 0xc2b4_0000,
            (0x8000_0000_0000_0000, 0x3ff0_0000_0000_0000, 0xbca1_a626_4000_0000),
            (0x0000_0000_0000_0000, 0x3ff0_0000_0000_0000, 0x8000_0000_0000_0000),
            (0x0000_0000_0000_0000, 0x3ff0_0000_0000_0000, 0x8000_0000_0000_0000),
            (0x8000_0000_0000_0000, 0x3ff0_0000_0000_0000, 0x8000_0000_0000_0000),
            (0x0000_0000_0000_0000, 0x3ff0_0000_0000_0000, 0x8000_0000_0000_0000),
        ),
        (
            0x4387_1000, 0x4235_0000,
            (0x3fe6_8700_e000_0000, 0xbfe6_b98e_6000_0000, 0x3f58_53ed_0000_0000),
            (0x3fe6_878f_a000_0000, 0xbfe6_b98e_6000_0000, 0x3f58_5487_4000_0000),
            (0x3fe6_878f_a000_0000, 0xbfe6_b98e_6000_0000, 0x3f58_5487_4000_0000),
            (0x3fe6_8700_8000_0000, 0xbfe6_ba1b_e000_0000, 0x3f59_6f03_4000_0000),
            (0x3fe6_8ed0_2000_0000, 0xbfe6_b25c_e000_0000, 0x3f51_b787_e000_0000),
        ),
        (
            0xc3b3_f333, 0x4145_70a4,
            (0xbf5d_27bd_e000_0000, 0xbfcb_599d_4000_0000, 0x3fef_42a0_c000_0000),
            (0xbf5d_27e6_0000_0000, 0xbfcb_599d_4000_0000, 0x3fef_42cb_c000_0000),
            (0xbf5d_27e6_0000_0000, 0xbfcb_599d_4000_0000, 0x3fef_42cb_c000_0000),
            (0xbf5b_9f0f_e000_0000, 0xbfcb_599d_4000_0000, 0x3fef_42cc_2000_0000),
            (0xbf68_8e2d_a000_0000, 0xbfcb_4732_e000_0000, 0x3fef_43c6_e000_0000),
        ),
    ];

    for (yb, pb, e112, e1214, e12111, e264, eopti) in look_cases {
        let y = f32::from_bits(yb);
        let p = f32::from_bits(pb);
        assert_vec3_bits(ReachUtils::get_look(y, p, &t_112), e112, "get_look 1.12.2");
        assert_vec3_bits(ReachUtils::get_look(y, p, &t_1214), e1214, "get_look 1.21.4");
        assert_vec3_bits(ReachUtils::get_look(y, p, &t_12111), e12111, "get_look 1.21.11");
        assert_vec3_bits(ReachUtils::get_look(y, p, &t_264), e264, "get_look 26.4");
        assert_vec3_bits(ReachUtils::get_look(y, p, &t_opti), eopti, "get_look optifine");
    }

    // All 6 faces + miss verified bit-for-bit against ReachUtils.calculateIntercept
    let intercept_cases: [(Aabb, Vec3d, Vec3d, Option<((u64, u64, u64), BlockDirection)>); 7] = [
        (
            Aabb::new(1.0, 0.0, 0.0, 2.0, 1.0, 1.0),
            Vec3d::new(0.0, 0.5, 0.5),
            Vec3d::new(3.0, 0.5, 0.5),
            Some(((0x3ff0_0000_0000_0000, 0x3fe0_0000_0000_0000, 0x3fe0_0000_0000_0000), BlockDirection::West)),
        ),
        (
            Aabb::new(1.0, 0.0, 0.0, 2.0, 1.0, 1.0),
            Vec3d::new(3.0, 0.4, 0.6),
            Vec3d::new(0.0, 0.5, 0.5),
            Some(((0x4000_0000_0000_0000, 0x3fdb_bbbb_bbbb_bbbc, 0x3fe2_2222_2222_2222), BlockDirection::East)),
        ),
        (
            Aabb::new(0.0, 2.0, 0.0, 1.0, 3.0, 1.0),
            Vec3d::new(0.5, 0.0, 0.5),
            Vec3d::new(0.6, 4.0, 0.4),
            Some(((0x3fe1_9999_9999_999a, 0x4000_0000_0000_0000, 0x3fdc_cccc_cccc_cccd), BlockDirection::Down)),
        ),
        (
            Aabb::new(0.0, 2.0, 0.0, 1.0, 3.0, 1.0),
            Vec3d::new(0.3, 5.0, 0.7),
            Vec3d::new(0.5, 1.0, 0.5),
            Some(((0x3fd9_9999_9999_999a, 0x4008_0000_0000_0000, 0x3fe3_3333_3333_3333), BlockDirection::Up)),
        ),
        (
            Aabb::new(0.0, 0.0, 2.0, 1.0, 1.0, 3.0),
            Vec3d::new(0.5, 0.5, 0.0),
            Vec3d::new(0.4, 0.6, 4.0),
            Some(((0x3fdc_cccc_cccc_cccd, 0x3fe1_9999_9999_999a, 0x4000_0000_0000_0000), BlockDirection::North)),
        ),
        (
            Aabb::new(0.0, 0.0, 2.0, 1.0, 1.0, 3.0),
            Vec3d::new(0.5, 0.5, 5.0),
            Vec3d::new(0.6, 0.4, 1.0),
            Some(((0x3fe1_9999_9999_999a, 0x3fdc_cccc_cccc_cccd, 0x4008_0000_0000_0000), BlockDirection::South)),
        ),
        (
            Aabb::new(1.0, 1.0, 1.0, 2.0, 2.0, 2.0),
            Vec3d::new(0.0, 0.0, 0.0),
            Vec3d::new(0.0, 5.0, 0.0),
            None,
        ),
    ];

    for (box_, origin, end, exp) in intercept_cases {
        let got = ReachUtils::calculate_intercept(box_, origin, end);
        match (got, exp) {
            (None, None) => {}
            (Some((pt, face)), Some((exp_bits, exp_face))) => {
                assert_eq!(face, exp_face, "intercept face mismatch");
                assert_vec3_bits(pt, exp_bits, "intercept point");
            }
            other => {
                assert_eq!(other.0.is_some(), other.1.is_some(), "intercept presence mismatch: {other:?}");
            }
        }
    }
}

// ============================================================================
// 4. Input Transformers (Float / Double / Modern) Bit-for-Bit Parity
// ============================================================================

#[test]
fn input_transformers_and_movement_result_bit_exact() {
    #[allow(clippy::type_complexity)]
    let transform_cases: [(u32, u32, u32, bool, u32, bool, u32, (u64, u64, u64), (u64, u64, u64), (u64, u64, u64)); 5] = [
        (
            0x3f80_0000, 0x0000_0000, 0x3f80_0000, false, 0x3e99_999a, false, 0x3e4c_cccd,
            (0x3fef_5c29_0000_0000, 0x0000_0000_0000_0000, 0x3fef_5c29_0000_0000),
            (0x3fe6_a09e_667f_3bcd, 0x0000_0000_0000_0000, 0x3fe6_a09e_667f_3bcd),
            (0x3fe6_a09e_4000_0000, 0x0000_0000_0000_0000, 0x3fe6_a09e_4000_0000),
        ),
        (
            0x3f80_0000, 0x0000_0000, 0x3f80_0000, true, 0x3e99_999a, false, 0x3e4c_cccd,
            (0x3fd2_d0e5_8000_0000, 0x0000_0000_0000_0000, 0x3fd2_d0e5_8000_0000),
            (0x3fd2_d0e5_8000_0000, 0x0000_0000_0000_0000, 0x3fd2_d0e5_8000_0000),
            (0x3fd2_d0e5_8000_0000, 0x0000_0000_0000_0000, 0x3fd2_d0e5_8000_0000),
        ),
        (
            0x3f80_0000, 0x0000_0000, 0x3f80_0000, true, 0x3f40_0000, true, 0x3e4c_cccd,
            (0x3fc2_d0e5_8000_0000, 0x0000_0000_0000_0000, 0x3fc2_d0e5_8000_0000),
            (0x3fc2_d0e5_8000_0000, 0x0000_0000_0000_0000, 0x3fc2_d0e5_8000_0000),
            (0x3fc2_d0e5_8000_0000, 0x0000_0000_0000_0000, 0x3fc2_d0e5_8000_0000),
        ),
        (
            0xbf80_0000, 0x0000_0000, 0x3f80_0000, false, 0x3e99_999a, true, 0x3f00_0000,
            (0xbfc9_1687_4000_0000, 0x0000_0000_0000_0000, 0x3fc9_1687_4000_0000),
            (0xbfc9_1687_4000_0000, 0x0000_0000_0000_0000, 0x3fc9_1687_4000_0000),
            (0xbfdf_5c28_e000_0000, 0x0000_0000_0000_0000, 0x3fdf_5c28_e000_0000),
        ),
        (
            0x3f00_0000, 0x0000_0000, 0x3f4c_cccd, true, 0x3ee6_6666, true, 0x3eb3_3333,
            (0x3fa6_9446_6000_0000, 0x0000_0000_0000_0000, 0x3fb2_1038_6000_0000),
            (0x3fa6_9446_6000_0000, 0x0000_0000_0000_0000, 0x3fb2_1038_6000_0000),
            (0x3fb8_b22d_0000_0000, 0x0000_0000_0000_0000, 0x3fc3_c1bd_a000_0000),
        ),
    ];

    for (sb, vb, fb, slow, sneak_b, item_slow, use_b, exp_f, exp_d, exp_m) in transform_cases {
        let s = f32::from_bits(sb);
        let v = f32::from_bits(vb);
        let f = f32::from_bits(fb);
        let sneak = f32::from_bits(sneak_b);
        let use_mult = f32::from_bits(use_b);

        let got_f = ModernInputTransformer::transform_inputs_to_vector_versioned(
            s, v, f, slow, sneak, item_slow, false, V::V_1_13_2, use_mult,
        );
        let got_d = ModernInputTransformer::transform_inputs_to_vector_versioned(
            s, v, f, slow, sneak, item_slow, false, V::V_1_21_4, use_mult,
        );
        let got_m = ModernInputTransformer::transform_inputs_to_vector_versioned(
            s, v, f, slow, sneak, item_slow, false, V::V_26_4_1, use_mult,
        );
        assert_vec3_bits(got_f, exp_f, "FloatInputTransformer");
        assert_vec3_bits(got_d, exp_d, "DoubleInputTransformer");
        assert_vec3_bits(got_m, exp_m, "ModernInputTransformer");
    }

    // movementResultFromInput across 1.8, 1.13.2, 1.21.4, 26.4.1
    let t_legacy = make_trig(V::V_1_21_4, true);
    let t_264 = make_trig(V::V_26_4_1, true);

    let mri_cases: [(Vec3d, f32, (u64, u64, u64), (u64, u64, u64), (u64, u64, u64), (u64, u64, u64)); 3] = [
        (
            Vec3d::new(0.98, 0.0, 0.98), 37.5,
            (0x3f8a_bea7_8000_0000, 0x0000_0000_0000_0000, 0x3fb9_617a_8000_0000),
            (0x3f8a_bea7_8000_0000, 0x0000_0000_0000_0000, 0x3fb9_617a_8000_0000),
            (0x3f92_887d_4837_a056, 0x0000_0000_0000_0000, 0x3fc1_9685_d54b_01b5),
            (0x3f92_8509_5274_33fc, 0x0000_0000_0000_0000, 0x3fc1_9694_62dc_6dcc),
        ),
        (
            Vec3d::new(-0.294, 0.0, 0.98), -271.125,
            (0xbfb8_a8d6_a000_0000, 0x0000_0000_0000_0000, 0xbf9b_8028_4000_0000),
            (0xbfb8_a8d6_a000_0000, 0x0000_0000_0000_0000, 0xbf9b_8028_4000_0000),
            (0xbfb9_3afb_3541_a359, 0x0000_0000_0000_0000, 0xbf9c_2323_4911_cbae),
            (0xbfb9_3b27_7364_1673, 0x0000_0000_0000_0000, 0xbf9c_20a9_3af6_2490),
        ),
        (
            Vec3d::new(0.707_106_77, 0.0, 0.707_106_77), 135.25,
            (0xbfb9_998a_2000_0000, 0x0000_0000_0000_0000, 0xbf3c_4640_0000_0000),
            (0xbfb9_998a_2000_0000, 0x0000_0000_0000_0000, 0xbf3c_4640_0000_0000),
            (0xbfb9_998a_036d_ebbe, 0x0000_0000_0000_0000, 0xbf3c_463a_5443_e880),
            (0xbfb9_9989_4e68_f88c, 0x0000_0000_0000_0000, 0xbf3c_e706_2049_cc80),
        ),
    ];

    for (inp, yaw, e18, e1132, e1214, e264) in mri_cases {
        assert_vec3_bits(
            ModernInputTransformer::movement_result_from_input_versioned(inp, 0.1, yaw, &t_legacy, V::V_1_8),
            e18,
            "mri 1.8",
        );
        assert_vec3_bits(
            ModernInputTransformer::movement_result_from_input_versioned(inp, 0.1, yaw, &t_legacy, V::V_1_13_2),
            e1132,
            "mri 1.13.2",
        );
        assert_vec3_bits(
            ModernInputTransformer::movement_result_from_input_versioned(inp, 0.1, yaw, &t_legacy, V::V_1_21_4),
            e1214,
            "mri 1.21.4",
        );
        assert_vec3_bits(
            ModernInputTransformer::movement_result_from_input_versioned(inp, 0.1, yaw, &t_264, V::V_26_4_1),
            e264,
            "mri 26.4.1",
        );
    }
}

// ============================================================================
// 5. Physics Primitives (Riptide, JumpPower, Elytra, BlockProperties,
//    FluidFalling, Fireworks, BlockBreakSpeed, AimSensitivity) Bit-for-Bit
// ============================================================================

#[test]
fn physics_primitives_bit_for_bit_match_grim_java() {
    let t_264 = make_trig(V::V_26_4_1, true);
    let t_112 = make_trig(V::V_1_12_2, true);
    let t_118 = make_trig(V::V_1_18_2, true);

    // Riptide levels 1..=3 + vertical_collision
    let riptide_cases: [(i32, u32, u32, (u64, u64, u64)); 6] = [
        (1, 0x4216_0000, 0xc1b2_0000, (0xbfeb_0be3_e000_0000, 0x3fe2_2c4d_2000_0000, 0x3ff1_9f65_6000_0000)),
        (1, 0xc30c_0000, 0x4178_0000, (0x3fed_bb6f_e000_0000, 0xbfd9_a85b_6000_0000, 0xbff1_b748_6000_0000)),
        (2, 0x4216_0000, 0xc1b2_0000, (0xbff4_48ea_e000_0000, 0x3feb_4273_c000_0000, 0x3ffa_6f18_2000_0000)),
        (2, 0xc30c_0000, 0x4178_0000, (0x3ff6_4c94_0000_0000, 0xbfe3_3e44_a000_0000, 0xbffa_92ec_8000_0000)),
        (3, 0x4216_0000, 0xc1b2_0000, (0xbffb_0be3_e000_0000, 0x3ff2_2c4d_2000_0000, 0x4001_9f65_6000_0000)),
        (3, 0xc30c_0000, 0x4178_0000, (0x3ffd_bb6f_e000_0000, 0xbfe9_a85b_6000_0000, 0xc001_b748_6000_0000)),
    ];
    for (lvl, yb, pb, exp) in riptide_cases {
        let got = riptide_velocity(lvl, f32::from_bits(yb), f32::from_bits(pb), false, &t_264);
        assert_vec3_bits(got, exp, "riptide");
        let got_vc = riptide_velocity(lvl, f32::from_bits(yb), f32::from_bits(pb), true, &t_264);
        assert_eq!(got_vc.y, 0.0, "riptide vertical collision zeros Y");
    }

    // JumpPower 1.8 vs 26.4.1 (jump boost II + sprinting)
    let jump_cases: [(u32, (u64, u64, u64), (u64, u64, u64)); 3] = [
        (
            0x0000_0000,
            (0x0000_0000_0000_0000, 0x3fe3_d70a_3800_0000, 0x3fc9_9999_a000_0000),
            (0x0000_0000_0000_0000, 0x3fe3_d70a_4000_0000, 0x3fc9_9999_9999_999a),
        ),
        (
            0x4216_0000,
            (0xbfbf_2a7e_4000_0000, 0x3fe3_d70a_3800_0000, 0x3fc4_4f93_6000_0000),
            (0xbfbf_2b7d_6666_6667, 0x3fe3_d70a_4000_0000, 0x3fc4_4f31_6666_6667),
        ),
        (
            0xc2f6_8000,
            (0x3fc5_6905_a000_0000, 0x3fe3_d70a_3800_0000, 0xbfbc_118f_e000_0000),
            (0x3fc5_68ad_6666_6667, 0x3fe3_d70a_4000_0000, 0xbfbc_129c_cccc_cccd),
        ),
    ];
    for (yb, e18, e264) in jump_cases {
        let yaw = f32::from_bits(yb);
        let mut v18 = Vec3d::ZERO;
        jump_from_ground_versioned(&mut v18, 0.42, false, Some(1), true, yaw, &t_112, V::V_1_8);
        assert_vec3_bits(v18, e18, "jump 1.8");

        let mut v264 = Vec3d::ZERO;
        jump_from_ground_versioned(&mut v264, 0.42, false, Some(1), true, yaw, &t_264, V::V_26_4_1);
        assert_vec3_bits(v264, e264, "jump 26.4.1");
    }
    // 1.21.2+ preserves existing higher Y; <=1.21.1 overwrites Y
    let mut v_high_new = Vec3d::new(0.0, 0.9, 0.0);
    jump_from_ground_versioned(&mut v_high_new, 0.42, false, None, false, 0.0, &t_264, V::V_1_21_2);
    assert_eq!(v_high_new.y, 0.9);
    let mut v_high_old = Vec3d::new(0.0, 0.9, 0.0);
    jump_from_ground_versioned(&mut v_high_old, 0.42, false, None, false, 0.0, &t_118, V::V_1_21);
    assert_eq!(v_high_old.y, f64::from(0.42_f32));

    // Elytra movement 26.4.1, 1.12.2 (legacy trig), and 1.18.2 (Math.cos + lookLen + slow falling)
    let base_v = Vec3d::new(0.35, -0.15, -0.22);
    let elytra_264_cases: [(f32, f32, (u64, u64, u64)); 3] = [
        (35.0, -20.0, (0x3fd2_5012_0b68_0352, 0xbfc2_574a_77d1_449c, 0xbfc4_1179_57ea_d9c2)),
        (-110.5, 45.0, (0x3fd7_2d7f_7cb5_23c6, 0xbfc8_51eb_88bb_e5d3, 0xbfcb_99c2_5e03_7569)),
        (0.0, 0.0, (0x3fd4_28f5_c28f_5c29, 0xbfc3_9581_0624_dd2f, 0xbfc2_1815_2e32_bfaf)),
    ];
    for (yaw, pitch, exp) in elytra_264_cases {
        let look = ReachUtils::get_look(yaw, pitch, &t_264);
        let got = PredictionEngine::get_elytra_movement_versioned(
            base_v, look, pitch, 0.08, false, &t_264, V::V_26_4_1,
        );
        assert_vec3_bits(got, exp, "elytra 26.4.1");
    }
    let look_112 = ReachUtils::get_look(35.0, -20.0, &t_112);
    let got_e112 = PredictionEngine::get_elytra_movement_versioned(
        base_v, look_112, -20.0, 0.08, false, &t_112, V::V_1_12_2,
    );
    assert_vec3_bits(
        got_e112,
        (0x3fd2_501f_916e_fdf1, 0xbfc2_5776_9c02_fea1, 0xbfc4_1159_74b1_bdd7),
        "elytra 1.12.2",
    );
    let look_118 = ReachUtils::get_look(35.0, -20.0, &t_118);
    let got_e118 = PredictionEngine::get_elytra_movement_versioned(
        base_v, look_118, -20.0, 0.08, true, &t_118, V::V_1_18_2,
    );
    assert_vec3_bits(
        got_e118,
        (0x3fd2_61c1_c9a7_8acb, 0xbfbf_2a58_fc38_87c4, 0xbfc4_43cf_2d5a_cab8),
        "elytra 1.18.2 slow falling",
    );

    // BlockProperties::friction_influenced_speed_versioned (exact 1-ULP version splits!)
    let fis_cases: [(u32, u32, u32, u32, u32); 4] = [
        (0x3f19_999a, 0x3dcc_cccb, 0x3dcc_cccb, 0x3dcc_cccd, 0x3dcc_cccd),
        (0x3f4c_cccd, 0x3d2c_cccd, 0x3d2c_ccce, 0x3d2c_ccce, 0x3d2c_ccce),
        (0x3f7a_e148, 0x3cbc_00d8, 0x3cbc_00da, 0x3cbc_00d8, 0x3cbc_00d8),
        (0x3f7d_2f1b, 0x3cb6_ead6, 0x3cb6_ead7, 0x3cb6_ead6, 0x3cb6_ead6),
    ];
    for (bf_b, e112, e113, e114, e264) in fis_cases {
        let bf = f32::from_bits(bf_b);
        assert_eq!(
            BlockProperties::friction_influenced_speed_versioned(bf, 0.1, true, false, false, 0.05, false, 1.0, V::V_1_12_2).to_bits(),
            e112,
            "fis 1.12.2 ({bf_b:#x})"
        );
        assert_eq!(
            BlockProperties::friction_influenced_speed_versioned(bf, 0.1, true, false, false, 0.05, false, 1.0, V::V_1_13_2).to_bits(),
            e113,
            "fis 1.13.2 ({bf_b:#x})"
        );
        assert_eq!(
            BlockProperties::friction_influenced_speed_versioned(bf, 0.1, true, false, false, 0.05, false, 1.0, V::V_1_14).to_bits(),
            e114,
            "fis 1.14 ({bf_b:#x})"
        );
        assert_eq!(
            BlockProperties::friction_influenced_speed_versioned(bf, 0.1, true, false, false, 0.05, false, 1.0, V::V_26_4_1).to_bits(),
            e264,
            "fis 26.4.1 ({bf_b:#x})"
        );
    }
    // Air sprint exact 1-ULP splits across <1.18.2, 1.18.2..1.19.3, >=1.19.4
    assert_eq!(
        BlockProperties::friction_influenced_speed_versioned(0.6, 0.1, false, false, false, 0.05, true, 1.0, V::V_1_18).to_bits(),
        0x3cd4_fdf3_u32
    );
    assert_eq!(
        BlockProperties::friction_influenced_speed_versioned(0.6, 0.1, false, false, false, 0.05, true, 1.0, V::V_1_18_2).to_bits(),
        0x3cd4_fdf4_u32
    );
    assert_eq!(
        BlockProperties::friction_influenced_speed_versioned(0.6, 0.1, false, false, false, 0.05, true, 1.0, V::V_1_19_4).to_bits(),
        0x3cd4_fdf3_u32
    );

    // 26.2+ vertical bounce restitution formula
    let vb = BlockProperties::velocity_after_vertical_collision_versioned(
        -0.8, -0.35, 0.75, 0.08, 1.0, V::V_26_4_1,
    );
    assert_eq!(vb.to_bits(), 0x3fe3_dd59_b69e_b852_u64, "vbounce 26.4.1");

    // FluidFallingAdjustedMovement (<1.14 uses vel.y < 0, >=1.14 uses is_falling).
    // With slow falling (gravity = 0.01 => g/16 = 0.000625) and vel.y = 0.001:
    // |0.001 - 0.005| = 0.004 >= 0.003 and |0.001 - 0.000625| = 0.000375 < 0.003.
    let fv = Vec3d::new(0.0, 0.001, 0.0);
    let fl_old = fluid_falling_adjusted_movement_versioned(0.01, true, fv, true, false, V::V_1_13_2);
    let fl_new = fluid_falling_adjusted_movement_versioned(0.01, true, fv, true, false, V::V_1_14);
    assert_eq!(fl_old.y, 0.001 - 0.01 / 16.0, "<1.14 ignores is_falling when vel.y >= 0");
    assert_eq!(fl_new.y, -0.003, ">=1.14 clamps to -0.003 when is_falling");

    // CompensatedFireworks::boost exact IEEE-754 evaluation order
    let fw = CompensatedFireworks::boost(
        Vec3d::new(0.4123, -0.0876, 0.5512),
        Vec3d::new(0.6, 0.35, -0.719_374_728_496_907_9),
    );
    assert_vec3_bits(
        fw,
        (0x3fe6_eab3_67a0_f909, 0x3fd0_3c9e_ecbf_b15a, 0xbfd5_7ede_ac74_39e4),
        "CompensatedFireworks::boost",
    );

    // BlockBreakSpeed: mining fatigue III pre-26.3 (0.0027) vs 26.3+ (0.3^3 = 0.027)
    let dmg_pre263 = BlockBreakSpeed::get_block_damage_versioned(
        &Block::STONE, false, "diamond_pickaxe", 26.0, 1.0, 0.2, Some(1), Some(2), true, false, V::V_26_2,
    );
    let dmg_263 = BlockBreakSpeed::get_block_damage_versioned(
        &Block::STONE, false, "diamond_pickaxe", 26.0, 1.0, 0.2, Some(1), Some(2), true, false, V::V_26_3,
    );
    assert_eq!(dmg_pre263.to_bits(), 0x38ef_9422_u32, "BlockBreakSpeed pre-26.3 mining fatigue III");
    assert_eq!(dmg_263.to_bits(), 0x3a95_bc95_u32, "BlockBreakSpeed 26.3+ mining fatigue III");
    // Version hardness overrides + creative tool gates
    assert_eq!(
        BlockBreakSpeed::get_block_damage_versioned(
            &Block::INFESTED_STONE, false, "", 0.0, 1.0, 0.2, None, None, false, true, V::V_1_16_4,
        ),
        1.0_f32
    );
    assert_eq!(
        BlockBreakSpeed::get_block_damage_versioned(
            &Block::STONE, true, "mace", 0.0, 1.0, 0.2, None, None, false, true, V::V_1_20_5,
        ),
        0.0_f32
    );
    assert_eq!(
        BlockBreakSpeed::get_block_damage_versioned(
            &Block::STONE, true, "mace", 0.0, 1.0, 0.2, None, None, false, true, V::V_1_20_3,
        ),
        1.0_f32
    );

    // AimProcessor.convertToSensitivity exact 64-bit IEEE-754 parity
    let sens_cases: [(u64, u64); 4] = [
        (0x3f74_7ae1_47ae_147b, 0xbfb0_ad22_c79b_7526),
        (0x3f88_9374_bc6a_7efa, 0x3f9a_5b5a_0c16_f8e3),
        (0x3fc3_3333_3333_3333, 0x3fdf_ffff_d97b_427e),
        (0x3fd3_3333_3333_3333, 0x3fe6_ee64_dbd5_7835),
    ];
    for (inp_b, exp_b) in sens_cases {
        let got = AimChecks::convert_to_sensitivity(f64::from_bits(inp_b));
        assert_eq!(got.to_bits(), exp_b, "convert_to_sensitivity({inp_b:#x})");
    }
}

// ============================================================================
// 6. Check & Subsystem Behavioral Parity with Original GrimAC Java
// ============================================================================

#[test]
fn checks_behavioral_parity_matches_grim_java() {
    let cfg = GrimConfig::default();
    let pm = PunishmentManager::from_config(&cfg);

    // 6A. CrashA (vehicle exemption + !no_setback) & CrashH (UTF-16 code unit counting)
    let mut crash = CrashChecks::new();
    crash.reload(&cfg, &pm);
    let mut flags = Vec::new();
    let (c_veh, sb_veh) = crash.on_move_bounds(
        4.0e7, 64.0, 0.0, 0.0, 0.0, true, false, false, true, &mut flags, false, false, false,
    );
    assert!(!c_veh && !sb_veh && flags.is_empty(), "CrashA must exempt vehicle moves");
    let (c_oob, sb_oob) = crash.on_move_bounds(
        4.0e7, 64.0, 0.0, 0.0, 0.0, true, false, false, false, &mut flags, false, false, true,
    );
    assert!(c_oob && !sb_oob, "CrashA must respect no_setback flag");
    // 129 4-byte emoji = 258 UTF-16 code units (>256 Java String.length() -> must flag CrashH!)
    flags.clear();
    let emoji_258: String = "😀".repeat(129);
    assert_eq!(emoji_258.encode_utf16().count(), 258);
    let _ = crash.on_tab_complete(&emoji_258, false, &mut flags, false, false, false);
    assert!(flags.iter().any(|f| f.check_name == "CrashH"), "CrashH must count UTF-16 code units");
    // 32 emoji + ' ' + 32 emoji -> space at UTF-16 index 64 (>= 64 -> must flag CrashH!)
    flags.clear();
    let emoji_space_64 = format!("{} {}", "😀".repeat(32), "a".repeat(5));
    let _ = crash.on_tab_complete(&emoji_space_64, false, &mut flags, false, false, false);
    assert!(flags.iter().any(|f| f.check_name == "CrashH"), "CrashH space check must use UTF-16 index");

    // 6B. BadPacketsE (<=1.8 max 20, >=1.9 max 19; teleport does NOT reset) & BadPacketsW
    let mut bp = BadPacketsChecks::new();
    bp.reload(&cfg, &pm);
    flags.clear();
    for _ in 0..19 {
        bp.on_flying(false, false, false, V::V_1_9, &mut flags, false, false);
    }
    assert!(flags.is_empty(), "19 no-pos ticks on 1.9+ must not flag BadPacketsE");
    bp.on_teleport_reset(); // Must NOT reset e_no_reminder_ticks!
    bp.on_flying(false, false, false, V::V_1_9, &mut flags, false, false);
    assert!(flags.iter().any(|f| f.check_name == "BadPacketsE"), "20th no-pos tick on 1.9+ must flag even after teleport");

    // BadPacketsW: <1.21.2 rejects bit 1 (horizontal collision); >=1.21.2 allows 0b11
    flags.clear();
    let rw_old = bp.on_flying_flags(0b0000_0010, V::V_1_21, &mut flags, false, false, false);
    assert_eq!(rw_old, Some(1), "<1.21.2 BadPacketsW rewrites nonzero flags to 1");
    assert!(flags.iter().any(|f| f.check_name == "BadPacketsW"));
    flags.clear();
    let rw_new = bp.on_flying_flags(0b0000_0011, V::V_1_21_2, &mut flags, false, false, false);
    assert_eq!(rw_new, None, ">=1.21.2 allows 0b11 flags");
    assert!(flags.is_empty());

    // 6C. ElytraChecks version gates (<1.9 exempt, 1.15 water, 1.16 levitation, 1.21.2 input)
    let mut elytra = ElytraChecks::new();
    elytra.reload(&cfg, &pm);
    let mut ps = PhysicsState::default();
    let mut entities = CompensatedEntities::new(1, Uuid::nil());
    entities.self_entity.potions.insert(effect_ids::LEVITATION, 0);
    ps.was_touching_water = true;
    ps.is_gliding = true;
    ps.on_ground = true; // AlreadyGliding requires !on_ground && !last_on_ground!
    ps.client_version = V::V_1_14;
    flags.clear();
    let _ = elytra.on_start_gliding(&ps, &entities, true, true, &mut flags, false, false, false, false);
    assert!(
        !flags.iter().any(|f| matches!(
            f.check_name,
            "WaterElytra" | "LevitationElytra" | "ElytraInput" | "ElytraAlreadyGliding"
        )),
        "1.14 must exempt WaterElytra/LevitationElytra/ElytraInput, and on_ground exempts AlreadyGliding: {flags:?}"
    );
    ps.client_version = V::V_1_21_2;
    ps.on_ground = false;
    ps.last_on_ground = false;
    flags.clear();
    let _ = elytra.on_start_gliding(&ps, &entities, true, true, &mut flags, false, true, false, false);
    for expected in ["WaterElytra", "LevitationElytra", "ElytraInput", "ElytraAlreadyGliding"] {
        assert!(
            flags.iter().any(|f| f.check_name == expected),
            "1.21.2 must flag {expected}: {flags:?}"
        );
    }

    // 6D. AimModulo360 horseInteractCausedForcedRotation exemption
    let mut aim = AimChecks::new();
    aim.reload(&cfg, &pm);
    flags.clear();
    let ru = RotationUpdate { old_yaw: 0.0, old_pitch: 0.0, new_yaw: 350.0, new_pitch: 0.0 };
    aim.on_rotation(ru, 350.0, false, false, false, false, true, &mut flags, false, false);
    assert!(flags.is_empty(), "AimModulo360 must exempt horseInteractCausedForcedRotation");
    let ru_snap = RotationUpdate { old_yaw: 350.0, old_pitch: 0.0, new_yaw: 10.0, new_pitch: 0.0 };
    aim.on_rotation(
        RotationUpdate { old_yaw: 0.0, old_pitch: 0.0, new_yaw: 1.0, new_pitch: 0.0 },
        1.0, false, false, false, false, false, &mut flags, false, false,
    );
    aim.on_rotation(ru_snap, 10.0, false, false, false, false, false, &mut flags, false, false);
    assert!(flags.iter().any(|f| f.check_name == "AimModulo360"), "AimModulo360 must flag large yaw snap");

    // 6E. OffsetHandler (Simulation): advantage accumulation, ceiling, decay, immediate setback
    let mut pred = PredictionChecks::new(&cfg);
    pred.reload(&cfg, &pm);
    let mut ps_sim = PhysicsState::default();
    let base_pos_update = PositionUpdate {
        from: Vec3d::ZERO,
        to: Vec3d::ZERO,
        on_ground: true,
        setback: None,
        teleport_data: None,
        is_teleport: false,
    };
    let mut pc = PredictionComplete {
        offset: 0.002,
        data: base_pos_update.clone(),
        checked: true,
        identifier: 1,
    };
    flags.clear();
    let sb1 = pred.on_offset(&mut pc, &mut ps_sim, 0, 150, &mut flags, false, false, false);
    assert!(flags.iter().any(|f| f.check_name == "Simulation"), "offset >= threshold must flag");
    assert!(!sb1, "small offset below immediate threshold & maxAdvantage must not setback immediately");
    // Immediate setback on huge offset (> 0.1 default immediateSetbackThreshold)
    let mut pc_big = PredictionComplete {
        offset: 0.5,
        data: base_pos_update,
        checked: true,
        identifier: 2,
    };
    flags.clear();
    let sb_big = pred.on_offset(&mut pc_big, &mut ps_sim, 0, 150, &mut flags, false, false, false);
    assert!(sb_big, "offset >= immediateSetbackThreshold must trigger setback");

    // 6F. Velocity quantization (legacy 1/8000 Math.round + modern LpVector3d)
    let legacy_neg_half = round_trip_legacy_vector(Vec3d::new(-0.5 / 8000.0, 0.5 / 8000.0, 10.0));
    assert_eq!(legacy_neg_half.x, 0.0, "Java Math.round(-0.5) == 0");
    assert_eq!(legacy_neg_half.y, 1.0 / 8000.0, "Java Math.round(+0.5) == 1");
    assert_eq!(legacy_neg_half.z, f64::from(i16::MAX) / 8000.0, "legacy clamps to Short.MAX_VALUE");
    let lp_rt = round_trip_lp_vector(Vec3d::new(0.25, -0.42, 0.75));
    assert!((lp_rt.x - 0.25).abs() < 1e-3 && (lp_rt.y + 0.42).abs() < 1e-3);

    // 6G. DiscordWebhook URL regex parity with DiscordManager.java
    assert!(DiscordWebhook::is_valid_webhook_url("https://discord.com/api/webhooks/123456/tok_en-1", false));
    assert!(DiscordWebhook::is_valid_webhook_url("https://canary.discord.com/api/v10/webhooks/123456/tok?thread_id=99", false));
    assert!(!DiscordWebhook::is_valid_webhook_url("https://discordapp.com/api/webhooks/123/tok", false));
    assert!(!DiscordWebhook::is_valid_webhook_url("https://discord.com/api/webhooks/abc/tok", false));
    assert!(!DiscordWebhook::is_valid_webhook_url("http://custom.example/hook", true));
    assert!(DiscordWebhook::is_valid_webhook_url("https://custom.example/hook", true));
    assert!(!DiscordWebhook::is_valid_webhook_url("https://custom.example/has space", true));

    // 6H. WorldBorder versioned lerp (TickBasedMoving >= 1.21.11 vs RealTimeMoving < 1.21.11)
    let mut wb = CompensatedWorldBorder::default();
    wb.set_lerp_for_version(10.0, 30.0, 10, V::V_1_21_11);
    assert!(matches!(wb.extent, BorderExtent::TickBasedMoving { .. }));
    wb.set_lerp_for_version(10.0, 30.0, 10, V::V_1_21_9);
    assert!(matches!(wb.extent, BorderExtent::RealTimeMoving { .. }));

    // 6I. TrigHandler::set_offset FastMath auto-detection state machine (`TrigHandler.java:53-91`)
    let mut th = make_trig(V::V_1_21_4, true);
    let fast_ref = make_trig(V::V_1_21_4, false);
    let yaw = 37.5_f32;
    let rad = GrimMath::radians(yaw);
    // Pure forward movement computed with OptiFine FastMath trig
    let fast_move = Vec3d::new(
        f64::from(-fast_ref.sin(rad)) * 0.098,
        0.0,
        f64::from(fast_ref.cos(rad)) * 0.098,
    );
    // Offsets <= 1e-5 or > 1e-3 or == 0 are ignored
    for ignored in [0.0, 1.0e-5, 2.0e-3] {
        for _ in 0..10 {
            th.set_offset(ignored, fast_move, Vec3d::ZERO, yaw);
        }
        assert!(th.is_vanilla_math, "offset {ignored} must be ignored by TrigHandler::set_offset");
    }
    // 5 mismatched ticks bring buffer to 5.0 (not > 5.0); 6th tick flips to FastMath!
    for _ in 0..5 {
        th.set_offset(1.0e-4, fast_move, Vec3d::ZERO, yaw);
        assert!(th.is_vanilla_math, "must not flip before buffer > 5.0");
    }
    th.set_offset(1.0e-4, fast_move, Vec3d::ZERO, yaw);
    assert!(!th.is_vanilla_math, "6th mismatched tick (buffer=6.0 > 5.0) must flip to FastMath");
}

// ============================================================================
// 7. Live GrimAC Java Source Constants Cross-Check (runs against checked-out Grim/)
// ============================================================================

#[test]
fn grim_java_source_constants_match_rust_port() -> Result<(), String> {
    let root = grim_root();
    let read = |rel: &str| -> Result<String, String> {
        let p = root.join(rel);
        fs::read_to_string(&p).map_err(|e| format!("failed to read {}: {e}", p.display()))
    };

    let grim_math = read("common/src/main/java/ac/grim/grimac/utils/math/GrimMath.java")?;
    assert!(grim_math.contains("1 / 640d"), "GrimMath horizontal collision constant changed");
    assert!(grim_math.contains("1.0E-5F"), "GrimMath.equal epsilon changed");

    let scb = read("common/src/main/java/ac/grim/grimac/utils/collisions/datatypes/SimpleCollisionBox.java")?;
    assert!(scb.contains("COLLISION_EPSILON = 1.0E-7"), "COLLISION_EPSILON changed in Grim");

    let v264 = read("common/src/main/java/ac/grim/grimac/utils/math/V26_4VanillaMath.java")?;
    assert!(v264.contains("10430.378350470453"), "V26_4VanillaMath SIN_SCALE changed");
    assert!(v264.contains("SIN[0] = 0.0F"), "V26_4VanillaMath cardinal override changed");

    let stuck = read("common/src/main/java/ac/grim/grimac/utils/nmsutil/StuckSpeed.java")?;
    assert!(stuck.contains("\"cobweb_waving\""), "StuckSpeed COBWEB_WEAVING quirk changed");
    assert_eq!(StuckSpeed::COBWEB_WEAVING.name, "cobweb_waving");

    let bp = read("common/src/main/java/ac/grim/grimac/utils/nmsutil/BlockProperties.java")?;
    assert!(bp.contains("0.16277136F : 0.16277137F"), "BlockProperties 1.13 acceleration changed");
    assert!(bp.contains("0.21600002f"), "BlockProperties 1.14+ acceleration changed");

    let discord = read("common/src/main/java/ac/grim/grimac/manager/DiscordManager.java")?;
    assert!(
        discord.contains("^https://(?:canary\\\\.)?discord\\\\.com/api(?:/v\\\\d+)?/webhooks/\\\\d+/[\\\\w-]+(\\\\?thread_id=\\\\d+)?$"),
        "DiscordManager WEBHOOK_REGEX changed"
    );

    Ok(())
}
