use grimac_core::checks::CheckSuite;
use grimac_core::checks::velocity::round_trip_lp_vector;
use grimac_core::config::GrimConfig;
use grimac_core::data::StuckSpeed;
use grimac_core::latency::{LatencyQueue, LatencyTask, TransactionTracker};
use grimac_core::math::{Aabb, GrimMath, RunningMode, TrigHandler, Vec3d};
use grimac_core::punishment::{PunishmentAction, PunishmentManager};
use grimac_core::world::BorderExtent;

#[test]
fn math_basics_and_quirks() {
    assert_eq!(GrimMath::mojang_floor(1.5), 1);
    assert_eq!(GrimMath::mojang_floor(-0.1), -1);
    assert_eq!(GrimMath::mojang_floor(-1.5), -2);
    assert_eq!(GrimMath::mojang_ceil(1.1), 2);
    assert_eq!(GrimMath::mojang_ceil(1.0), 1);
    assert_eq!(GrimMath::mojang_ceil(-1.1), -1);
    assert!((GrimMath::normalize_yaw(190.0) - (-170.0)).abs() < 1e-4);
    assert_eq!(GrimMath::as_long(0, 0, 0), 0);
    assert_ne!(GrimMath::as_long(1, 2, 3), GrimMath::as_long(3, 2, 1));
    assert!(GrimMath::distance_to_horizontal_collision(1.0 / 640.0) < 1e-12);
}

#[test]
fn aabb_collision_and_cut() {
    let wall = Aabb::unit_at(1, 0, 0);
    let player = Aabb::from_pos_size(0.2, 0.0, 0.5, 0.6, 1.8);
    let dx = wall.collide_x(player, 1.0);
    // Player width is f32 (0.6_f32), matching vanilla Minecraft IEEE-754 hitbox precision.
    let expected = 1.0 - (0.2 + f64::from(0.6_f32) / 2.0);
    assert!((dx - expected).abs() < 1e-12);

    let clamped = wall.cut_vector(Vec3d::new(5.0, -3.0, 0.5));
    assert_eq!(clamped, Vec3d::new(2.0, 0.0, 0.5));

    let combined = Aabb::unit_at(0, 0, 0).encompass(Aabb::unit_at(2, 1, 0));
    assert_eq!(combined.max_x, 3.0);
    assert_eq!(combined.max_y, 2.0);
}

#[test]
fn trig_and_running_mode() {
    assert!((TrigHandler::vanilla_sin_26_4(0.0)).abs() < 1e-6);
    assert!((TrigHandler::vanilla_cos_26_4(0.0) - 1.0).abs() < 1e-6);
    let mut trig = TrigHandler::default();
    assert!(trig.is_vanilla_math);
    trig.toggle_fast_math();
    assert!(!trig.is_vanilla_math);

    let mut rm = RunningMode::new(3);
    rm.add(1.0);
    rm.add(2.0);
    rm.add(1.0);
    assert_eq!(rm.mode().1, 2);
}

#[test]
fn latency_queue_two_pass_quirk() {
    let q = LatencyQueue::default();
    assert!(q.push_or_ready(2, 0, LatencyTask::SetRaining(true)).is_none());
    assert!(q.push_or_ready(1, 0, LatencyTask::SetFood(15)).is_none());

    // At tx == 1, task scheduled at tx == 2 must stay queued while tx == 1 drains.
    let ready = q.drain_ready(1);
    assert_eq!(ready.len(), 1);
    assert!(matches!(ready[0], LatencyTask::SetFood(15)));

    let ready2 = q.drain_ready(2);
    assert_eq!(ready2.len(), 1);
    assert!(matches!(ready2[0], LatencyTask::SetRaining(true)));
}

#[test]
fn transaction_tracker_order() {
    let tracker = TransactionTracker::new();
    let id1 = i32::from(tracker.next_transaction_id());
    let id2 = i32::from(tracker.next_transaction_id());
    assert_eq!(id1, 0);
    assert_eq!(id2, -1);
    assert!(tracker.on_send_transaction(id1));
    assert!(tracker.on_send_transaction(id2));
    assert_eq!(tracker.on_receive_transaction(id2), Some(1));
    assert_eq!(tracker.last_received_id(), 2);
}

#[test]
fn preserved_grim_quirks() {
    assert_eq!(StuckSpeed::COBWEB_WEAVING.name, "cobweb_waving");

    let mut extent = BorderExtent::TickBasedMoving {
        from: 10.0,
        to: 20.0,
        duration_ticks: 2,
        progress_ticks: 2,
        size: 10.0,
        previous_size: 10.0,
    };
    assert_eq!(extent.current_size(), 10.0);
    extent.tick();
    assert_eq!(extent.current_size(), 10.0);
    extent.tick();
    assert_eq!(extent.current_size(), 20.0);
}

#[test]
fn config_punishments_and_check_count() {
    let mut cfg = GrimConfig::default();
    cfg.max_transaction_time = 999;
    cfg.update_permission_ticks = 0;
    cfg.exploit.distance_to_check_for_ghostblocks = 99;
    cfg.simulation.max_advantage = -1.0;
    cfg.normalize();
    assert_eq!(cfg.max_transaction_time, 180);
    assert_eq!(cfg.update_permission_ticks, -1);
    assert_eq!(cfg.exploit.distance_to_check_for_ghostblocks, 2);
    assert_eq!(cfg.simulation.max_advantage, f64::MAX);

    let mut pm = PunishmentManager::from_config(&cfg);
    assert!(pm.is_check_enabled("Simulation", "UNKNOWN"));
    let actions = pm.handle_violation(
        "Steve",
        "Simulation",
        "UNKNOWN",
        "Simulation",
        "Moved differently than predicted movement simulation",
        "grim.prediction.simulation",
        false,
        "0.1",
    );
    assert!(actions.is_empty());
    for _ in 0..98 {
        let _ = pm.handle_violation(
            "Steve",
            "Simulation",
            "UNKNOWN",
            "Simulation",
            "Moved differently than predicted movement simulation",
            "grim.prediction.simulation",
            false,
            "0.1",
        );
    }
    let actions = pm.handle_violation(
        "Steve",
        "Simulation",
        "UNKNOWN",
        "Simulation",
        "Moved differently than predicted movement simulation",
        "grim.prediction.simulation",
        false,
        "0.1",
    );
    assert!(actions.iter().any(|a| matches!(a, PunishmentAction::Alert { .. })));
    assert!(actions.iter().any(|a| matches!(a, PunishmentAction::Webhook { .. })));
    assert!(actions.iter().any(|a| matches!(a, PunishmentAction::Proxy { .. })));

    let suite = CheckSuite::new(&cfg, &pm);
    assert_eq!(suite.total_check_count(), 129);
}

#[test]
fn lp_vector_round_trip() {
    let v = Vec3d::new(0.0, 0.42, 0.0);
    let rt = round_trip_lp_vector(v);
    assert!((rt.y - v.y).abs() < 1e-3);
    assert!(rt.x.abs() < 1e-3);
    assert!(rt.z.abs() < 1e-3);
}

#[test]
fn vanilla_normalize_is_version_aware() {
    use pumpkin_util::version::JavaMinecraftVersion as V;

    let small = Vec3d::new(5.0e-5, 0.0, 0.0);
    assert_eq!(small.normalize_vanilla_versioned(V::V_1_21), Vec3d::ZERO);
    assert_eq!(small.normalize_vanilla_versioned(V::V_1_21_2), Vec3d::new(1.0, 0.0, 0.0));
    assert_eq!(small.normalize_vanilla_versioned(V::V_26_4_1), Vec3d::new(1.0, 0.0, 0.0));

    let v = Vec3d::new(1.0 + 1.0e-7, 0.0, 0.0);
    let legacy_d = f64::from((v.length_sq().sqrt()) as f32);
    let legacy = v.normalize_vanilla_versioned(V::V_1_16_4);
    assert_eq!(legacy.x, v.x / legacy_d);
    let modern_d = v.length_sq().sqrt();
    let modern = v.normalize_vanilla_versioned(V::V_1_17);
    assert_eq!(modern.x, v.x / modern_d);
    assert_ne!(legacy.x, modern.x);
}

#[test]
fn input_transformers_match_grim_java_math() {
    use grimac_core::prediction::ModernInputTransformer;
    use pumpkin_util::version::JavaMinecraftVersion as V;

    // 1.7 - 1.13.2 FloatInputTransformer: clamp, item 0.2, *0.98f32, no normalization.
    let float_v = ModernInputTransformer::transform_inputs_to_vector_versioned(
        2.0, 0.0, 2.0, false, 0.3, false, false, V::V_1_13_2, 0.2,
    );
    assert_eq!(float_v.x, f64::from(0.98_f32));
    assert_eq!(float_v.z, f64::from(0.98_f32));

    // 1.14 - 1.21.4 DoubleInputTransformer: float-rounded 0.98 then normalize lengthSq > 1.
    let double_v = ModernInputTransformer::transform_inputs_to_vector_versioned(
        2.0, 0.0, 2.0, false, 0.3, false, false, V::V_1_21_4, 0.2,
    );
    let comp = f64::from(0.98_f32);
    let d0 = (comp * comp * 2.0_f64).sqrt();
    assert!((double_v.x - comp / d0).abs() < 1e-15);
    assert!((double_v.z - comp / d0).abs() < 1e-15);

    // 1.21.5+ ModernInputTransformer: normalized move vector, scale 0.98, square movement.
    let modern_v = ModernInputTransformer::transform_inputs_to_vector_versioned(
        1.0, 0.0, 1.0, false, 0.3, false, false, V::V_26_4_1, 0.2,
    );
    // Square movement lets diagonal input reach length 1 on both axes, so the 0.98-scaled
    // vector is rescaled back to unit length (0.7071...) rather than 0.98 / sqrt(2).
    let inv_sqrt2 = 1.0_f32 / (2.0_f32).sqrt();
    let expected = inv_sqrt2;
    assert!((modern_v.x - f64::from(expected)).abs() < 1e-7);
    assert!((modern_v.z - f64::from(expected)).abs() < 1e-7);

    // UseEffects speed multiplier applies only when slowed by item and not in a vehicle.
    let slow_02 = ModernInputTransformer::transform_inputs_to_vector_versioned(
        1.0, 0.0, 0.0, false, 0.3, true, false, V::V_26_4_1, 0.2,
    );
    let slow_05 = ModernInputTransformer::transform_inputs_to_vector_versioned(
        1.0, 0.0, 0.0, false, 0.3, true, false, V::V_26_4_1, 0.5,
    );
    let in_vehicle = ModernInputTransformer::transform_inputs_to_vector_versioned(
        1.0, 0.0, 0.0, false, 0.3, true, true, V::V_26_4_1, 0.5,
    );
    assert!((slow_05.x - slow_02.x * 2.5).abs() < 1e-7);
    assert!((in_vehicle.x - 0.98).abs() < 1e-7);
}

#[test]
fn movement_result_from_input_matches_grim_java_math() {
    use grimac_core::prediction::ModernInputTransformer;
    use pumpkin_util::version::JavaMinecraftVersion as V;

    let trig = TrigHandler::default();
    let input = Vec3d::new(0.98, 0.0, 0.98);

    // FloatInputTransformer normalizes the input length (minimum 1.0) before rotating.
    let float_res = ModernInputTransformer::movement_result_from_input_versioned(
        input, 0.1, 0.0, &trig, V::V_1_13_2,
    );
    let len = (0.98_f32 * 0.98_f32 + 0.98_f32 * 0.98_f32).sqrt();
    let scaled = 0.98_f32 * (0.1_f32 / len);
    assert!((float_res.x - f64::from(scaled)).abs() < 1e-7);
    assert!((float_res.z - f64::from(scaled)).abs() < 1e-7);

    // DoubleInputTransformer does not renormalize and multiplies doubles by the float speed.
    let double_res = ModernInputTransformer::movement_result_from_input_versioned(
        input, 0.1, 0.0, &trig, V::V_1_21_4,
    );
    let expected = input.x * f64::from(0.1_f32);
    assert!((double_res.x - expected).abs() < 1e-15);
    assert!((double_res.z - expected).abs() < 1e-15);

    // Pre-1.9 yaw rounds the PI multiply through f32 before dividing by 180.
    let legacy_yaw = GrimMath::movement_input_yaw_radians(45.0, V::V_1_8);
    assert_eq!(legacy_yaw, 45.0_f32 * std::f32::consts::PI / 180.0_f32);
    let modern_yaw = GrimMath::movement_input_yaw_radians(45.0, V::V_1_9);
    assert_eq!(modern_yaw, 45.0_f32 * ((std::f64::consts::PI as f32) / 180.0_f32));
}

#[test]
fn check_state_flag_and_setback_match_grim_check_java() {
    let cfg = GrimConfig::default();
    let pm = PunishmentManager::from_config(&cfg);
    let mut suite = CheckSuite::new(&cfg, &pm);
    let sim = &mut suite.prediction.simulation;
    assert_eq!(sim.setback_vl, 25.0);
    sim.violations = 25.0;
    assert!(!sim.should_setback(false), "shouldSetback is strictly greater than setbackVL");
    sim.violations = 25.000_001;
    assert!(sim.should_setback(false));
    assert!(!sim.should_setback(true));
    // recordFlag does not consult isEnabled; isEnabled only gates packet modification.
    sim.is_enabled = false;
    let mut flags = Vec::new();
    assert!(sim.flag(&mut flags, "verbose", false, false, false, false));
    assert_eq!(flags.len(), 1);
}
