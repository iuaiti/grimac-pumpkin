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
    for _ in 0..99 {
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
