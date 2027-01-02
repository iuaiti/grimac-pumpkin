use std::borrow::Cow;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use grimac_core::block_place::{BlockPlaceRule, predict_placement};
use grimac_core::collisions::{Collisions, chorus_plant_boxes};
use grimac_core::config::DiscordConfig;
use grimac_core::data::{BlockPlaceContext, Hand};
use grimac_core::datastore::{ViolationRecord, ViolationStore};
use grimac_core::discord::DiscordWebhook;
use grimac_core::math::{Aabb, Vec3d};
use grimac_core::outbound::{decode_entity_metadata_flags, tracked_from_item_stack};
use grimac_core::punishment::AlertManager;
use grimac_core::world::{ChunkColumn, CompensatedWorld};
use pumpkin_data::block_properties::Half;
use pumpkin_data::data_component::DataComponent;
use pumpkin_data::data_component_impl::{
    AttackRangeImpl, ConsumableImpl, ConsumeAnimation, DataComponentImpl, EnchantmentsImpl,
    GliderImpl, MaxDamageImpl, MinimumAttackChargeImpl,
};
use pumpkin_data::enchantment::Enchantment;
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::meta_data_type::MetaDataType;
use pumpkin_data::{Block, BlockDirection, Property, PropertyKey};
use pumpkin_protocol::VarInt;
use pumpkin_protocol::ser::NetworkWriteExt;
use pumpkin_util::math::position::BlockPos;
use uuid::Uuid;

fn make_world_with_chunk(cx: i32, cz: i32) -> CompensatedWorld {
    let mut world = CompensatedWorld::default();
    world.set_dimension(0, 64);
    world.add_column(ChunkColumn::new(cx, cz, 4, 0));
    world
}

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "grimac_pumpkin_{tag}_{}_{nanos}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[test]
fn tracked_item_reads_real_data_components() {
    let patch: Vec<(DataComponent, Option<Box<dyn DataComponentImpl>>)> = vec![
        (
            DataComponent::MaxDamage,
            Some(Box::new(MaxDamageImpl { max_damage: 1561 })),
        ),
        (DataComponent::Glider, Some(Box::new(GliderImpl))),
        (
            DataComponent::AttackRange,
            Some(Box::new(AttackRangeImpl {
                min_reach: 0.0,
                max_reach: 4.5,
                min_creative_reach: 0.0,
                max_creative_reach: 6.0,
                hitbox_margin: 0.25,
                mob_factor: 1.0,
            })),
        ),
        (
            DataComponent::MinimumAttackCharge,
            Some(Box::new(MinimumAttackChargeImpl { charge: 0.75 })),
        ),
        (
            DataComponent::Consumable,
            Some(Box::new(ConsumableImpl::new(
                1.6,
                ConsumeAnimation::Eat,
                None,
                true,
                Cow::Borrowed(&[]),
            ))),
        ),
        (
            DataComponent::Enchantments,
            Some(Box::new(EnchantmentsImpl {
                enchantment: Cow::Owned(vec![
                    (&Enchantment::RIPTIDE, 3),
                    (&Enchantment::KNOCKBACK, 2),
                    (&Enchantment::EFFICIENCY, 5),
                    (&Enchantment::DEPTH_STRIDER, 3),
                    (&Enchantment::SWIFT_SNEAK, 2),
                    (&Enchantment::AQUA_AFFINITY, 1),
                    (&Enchantment::SOUL_SPEED, 3),
                ]),
            })),
        ),
    ];

    let stack = ItemStack::new_with_component(1, &Item::TRIDENT, patch);
    let tracked = tracked_from_item_stack(&stack);
    assert_eq!(tracked.item_id, Item::TRIDENT.id);
    assert_eq!(tracked.count, 1);
    assert_eq!(tracked.max_damage, 1561);
    assert!(tracked.has_glider);
    assert_eq!(tracked.attack_range, Some((4500, 250)));
    assert_eq!(tracked.min_attack_charge, Some(750));
    assert!(tracked.is_consumable);
    assert_eq!(tracked.riptide_level, 3);
    assert_eq!(tracked.knockback_level, 2);
    assert_eq!(tracked.efficiency_level, 5);
    assert_eq!(tracked.depth_strider_level, 3);
    assert_eq!(tracked.swift_sneak_level, 2);
    assert!(tracked.has_aqua_affinity);
    assert!(tracked.has_soul_speed);

    let elytra = ItemStack::new(1, &Item::ELYTRA);
    assert!(tracked_from_item_stack(&elytra).has_glider);
    assert_eq!(tracked_from_item_stack(ItemStack::EMPTY).item_id, 0);
}

#[test]
fn metadata_skips_component_and_optional_component_nbt() {
    let mut raw = Vec::new();
    assert!(raw.write_var_int(&VarInt(77)).is_ok());

    // Index 2: OPTIONAL_COMPONENT present = true, unnamed Compound { text: "hi", lvl: 5, list: [1, 2] }
    assert!(raw.write_u8(2).is_ok());
    assert!(raw.write_var_int(&VarInt(MetaDataType::OPTIONAL_COMPONENT.id)).is_ok());
    assert!(raw.write_bool(true).is_ok());
    assert!(raw.write_u8(10).is_ok()); // TAG_Compound
    assert!(raw.write_u8(8).is_ok()); // TAG_String
    assert!(raw.write_u16_be(4).is_ok());
    raw.extend_from_slice(b"text");
    assert!(raw.write_u16_be(2).is_ok());
    raw.extend_from_slice(b"hi");
    assert!(raw.write_u8(3).is_ok()); // TAG_Int
    assert!(raw.write_u16_be(3).is_ok());
    raw.extend_from_slice(b"lvl");
    assert!(raw.write_i32_be(5).is_ok());
    assert!(raw.write_u8(9).is_ok()); // TAG_List
    assert!(raw.write_u16_be(4).is_ok());
    raw.extend_from_slice(b"list");
    assert!(raw.write_u8(3).is_ok()); // elem type TAG_Int
    assert!(raw.write_i32_be(2).is_ok());
    assert!(raw.write_i32_be(1).is_ok());
    assert!(raw.write_i32_be(2).is_ok());
    assert!(raw.write_u8(0).is_ok()); // TAG_End

    // Index 3: COMPONENT (non-optional), unnamed String "ok"
    assert!(raw.write_u8(3).is_ok());
    assert!(raw.write_var_int(&VarInt(MetaDataType::COMPONENT.id)).is_ok());
    assert!(raw.write_u8(8).is_ok()); // TAG_String
    assert!(raw.write_u16_be(2).is_ok());
    raw.extend_from_slice(b"ok");

    // Trailing fields must still decode cleanly!
    assert!(raw.write_u8(5).is_ok()); // NoGravity = true => has_gravity = false
    assert!(raw.write_var_int(&VarInt(MetaDataType::BOOLEAN.id)).is_ok());
    assert!(raw.write_bool(true).is_ok());
    assert!(raw.write_u8(9).is_ok()); // Health = 12.5
    assert!(raw.write_var_int(&VarInt(MetaDataType::FLOAT.id)).is_ok());
    assert!(raw.write_f32_be(12.5).is_ok());
    assert!(raw.write_u8(0xFF).is_ok());

    let mut slice = raw.as_slice();
    let parsed = decode_entity_metadata_flags(&mut slice);
    let Some((eid, patch)) = parsed else {
        assert!(parsed.is_some());
        return;
    };
    assert_eq!(eid, 77);
    assert_eq!(patch.has_gravity, Some(false));
    assert_eq!(patch.health, Some(12.5));
}

#[test]
fn dynamic_scaffolding_chorus_and_fence_gate_collisions() {
    let mut world = make_world_with_chunk(0, 0);
    let pos = Vec3d::ZERO;

    // Scaffolding with bottom=true, distance=1 gives bottom slab when entering from above 0.125
    let scaff = Block::SCAFFOLDING;
    let s0 = scaff.default_state.id;
    let s1 = scaff.with_property(s0, Property::Bottom(true)).unwrap_or(s0);
    let s2 = scaff.with_property(s1, Property::Distance(1)).unwrap_or(s1);
    let _ = world.update_block(1, 10, 1, s2, pos);

    let query = Aabb::new(1.2, 10.0, 1.2, 1.8, 11.2, 1.8);
    let mut boxes = Vec::new();
    let _ = Collisions::get_collision_boxes(&world, query, 1.5, 11.5, 1.5, false, false, 0.0, false, false, &mut boxes);
    assert!(!boxes.is_empty());
    assert!((boxes[0].min_y - (10.0 + 14.0 / 16.0)).abs() < 1e-6);

    boxes.clear();
    let _ = Collisions::get_collision_boxes(&world, query, 1.5, 10.5, 1.5, false, false, 0.0, false, false, &mut boxes);
    assert!(!boxes.is_empty());
    assert!((boxes[0].max_y - (10.0 + 2.0 / 16.0)).abs() < 1e-6);

    // Overhanging scaffolding (`bottom=true, distance=1`) keeps its bottom 2px slab EVEN WHEN SNEAKING
    // (verbatim GrimAC `CollisionData.java:334-336`), while supported scaffolding (`bottom=false, distance=0`)
    // becomes empty when sneaking.
    boxes.clear();
    let _ = Collisions::get_collision_boxes(&world, query, 1.5, 11.5, 1.5, true, false, 0.0, false, false, &mut boxes);
    assert_eq!(boxes.len(), 1);
    assert!((boxes[0].max_y - (10.0 + 2.0 / 16.0)).abs() < 1e-6);

    let _ = world.update_block(1, 10, 1, s0, pos);
    boxes.clear();
    let _ = Collisions::get_collision_boxes(&world, query, 1.5, 11.5, 1.5, true, false, 0.0, false, false, &mut boxes);
    assert!(boxes.is_empty());

    // Chorus plant connects down to end_stone and north to another chorus_plant
    let _ = world.update_block(5, 9, 5, Block::END_STONE.default_state.id, pos);
    let _ = world.update_block(5, 10, 5, Block::CHORUS_PLANT.default_state.id, pos);
    let _ = world.update_block(5, 10, 4, Block::CHORUS_PLANT.default_state.id, pos);
    let cboxes = chorus_plant_boxes(&world, 5, 10, 5);
    assert_eq!(cboxes.len(), 3); // center + down + north

    // Open fence gate has empty collision; closed fence gate collides
    let fg = Block::OAK_FENCE_GATE;
    let fg_open = fg
        .with_property(fg.default_state.id, Property::Open(true))
        .unwrap_or(fg.default_state.id);
    let _ = world.update_block(8, 10, 8, fg_open, pos);
    let fg_q = Aabb::new(8.2, 10.0, 8.2, 8.8, 11.5, 8.8);
    boxes.clear();
    let _ = Collisions::get_collision_boxes(&world, fg_q, 8.5, 10.0, 8.5, false, false, 0.0, false, false, &mut boxes);
    assert!(boxes.is_empty());

    let fg_closed = fg
        .with_property(fg.default_state.id, Property::Open(false))
        .unwrap_or(fg.default_state.id);
    let _ = world.update_block(8, 10, 8, fg_closed, pos);
    boxes.clear();
    let _ = Collisions::get_collision_boxes(&world, fg_q, 8.5, 10.0, 8.5, false, false, 0.0, false, false, &mut boxes);
    assert!(!boxes.is_empty());
}

#[test]
fn block_place_rules_stairs_scaffolding_and_concrete_powder() {
    assert_eq!(BlockPlaceRule::ALL_COUNT, 73);
    assert_eq!(BlockPlaceRule::classify_item("oak_stairs"), BlockPlaceRule::Stairs);
    assert_eq!(BlockPlaceRule::classify_item("scaffolding"), BlockPlaceRule::Scaffolding);
    assert_eq!(
        BlockPlaceRule::classify_item("white_concrete_powder"),
        BlockPlaceRule::ConcretePowder
    );
    assert_eq!(BlockPlaceRule::classify_item("anvil"), BlockPlaceRule::Anvil);
    assert_eq!(BlockPlaceRule::classify_item("oak_door"), BlockPlaceRule::Door);
    assert_eq!(BlockPlaceRule::classify_item("red_bed"), BlockPlaceRule::Bed);

    let mut world = make_world_with_chunk(0, 0);
    let _ = world.update_block(3, 5, 3, Block::STONE.default_state.id, Vec3d::ZERO);

    // Stairs placed against underside of block => top half
    let stair_ctx = BlockPlaceContext {
        position: BlockPos::new(3, 5, 3),
        face_id: BlockDirection::Down.to_index() as i32,
        face: Some(BlockDirection::Down),
        hand: Hand::MainHand,
        cursor: Vec3d::new(0.5, 0.0, 0.5),
        inside_block: false,
        sequence: 1,
        against_state_id: Block::STONE.default_state.id,
        item_id: Item::OAK_STAIRS.id,
        is_block: true,
        cancelled: false,
        replace_clicked: false,
    };
    let stair_out = predict_placement(&world, &stair_ctx, 0.0, false, false);
    let Some(stair_out) = stair_out else {
        assert!(stair_out.is_some());
        return;
    };
    assert_eq!(stair_out.primary_pos, BlockPos::new(3, 4, 3));
    assert_eq!(
        Block::OAK_STAIRS.get_property(stair_out.primary_state, PropertyKey::Half),
        Some(Property::Half(Half::Top))
    );

    // Scaffolding placed on side of stone with air below => bottom=true
    let scaff_ctx = BlockPlaceContext {
        position: BlockPos::new(3, 5, 3),
        face_id: BlockDirection::East.to_index() as i32,
        face: Some(BlockDirection::East),
        hand: Hand::MainHand,
        cursor: Vec3d::new(1.0, 0.5, 0.5),
        inside_block: false,
        sequence: 2,
        against_state_id: Block::STONE.default_state.id,
        item_id: Item::SCAFFOLDING.id,
        is_block: true,
        cancelled: false,
        replace_clicked: false,
    };
    let scaff_out = predict_placement(&world, &scaff_ctx, 0.0, false, false);
    let Some(scaff_out) = scaff_out else {
        assert!(scaff_out.is_some());
        return;
    };
    assert_eq!(scaff_out.primary_pos, BlockPos::new(4, 5, 3));
    assert_eq!(
        Block::SCAFFOLDING.get_property(scaff_out.primary_state, PropertyKey::Bottom),
        Some(Property::Bottom(true))
    );

    // Concrete powder next to water hardens to white_concrete
    let _ = world.update_block(4, 6, 3, Block::WATER.default_state.id, Vec3d::ZERO);
    let cp_ctx = BlockPlaceContext {
        position: BlockPos::new(3, 5, 3),
        face_id: BlockDirection::Up.to_index() as i32,
        face: Some(BlockDirection::Up),
        hand: Hand::MainHand,
        cursor: Vec3d::new(0.5, 1.0, 0.5),
        inside_block: false,
        sequence: 3,
        against_state_id: Block::STONE.default_state.id,
        item_id: Item::WHITE_CONCRETE_POWDER.id,
        is_block: true,
        cancelled: false,
        replace_clicked: false,
    };
    let cp_out = predict_placement(&world, &cp_ctx, 0.0, false, false);
    let Some(cp_out) = cp_out else {
        assert!(cp_out.is_some());
        return;
    };
    assert_eq!(cp_out.primary_state.to_block().name, "white_concrete");
}

#[test]
fn violation_store_jsonl_copy_and_migrate() {
    let dir = temp_dir("datastore");
    let main_path = dir.join("violations.jsonl");
    let export_path = dir.join("export.jsonl");
    let migrated_dir = temp_dir("datastore_mig");
    let migrated_path = migrated_dir.join("violations.jsonl");

    let store = ViolationStore::open(main_path.clone());
    assert_eq!(store.total_count(), 0);
    store.record(ViolationRecord::new(
        Uuid::nil(),
        "Steve".to_owned(),
        "Simulation".to_owned(),
        3,
        "offset=0.12".to_owned(),
        45,
    ));
    store.record(ViolationRecord::new(
        Uuid::nil(),
        "Alex".to_owned(),
        "TimerA".to_owned(),
        1,
        "drift=52".to_owned(),
        22,
    ));
    assert_eq!(store.total_count(), 2);

    let (logs, total) = store.recent_logs(1, 10);
    assert_eq!(total, 2);
    assert_eq!(logs[0].player_name, "Alex");

    let (steve_hist, steve_total) = store.history("steve", 1, 10);
    assert_eq!(steve_total, 1);
    assert_eq!(steve_hist[0].check_name, "Simulation");

    let copied = store.copy_to(&export_path);
    assert_eq!(copied, Ok(2));

    let store2 = ViolationStore::open(migrated_path);
    let imported = store2.migrate_from(&export_path);
    assert_eq!(imported, Ok(2));
    assert_eq!(store2.total_count(), 2);

    let reloaded = ViolationStore::open(main_path);
    assert_eq!(reloaded.total_count(), 2);

    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(migrated_dir);
}

#[test]
fn discord_webhook_and_proxy_payload_framing() {
    assert!(DiscordWebhook::is_valid_webhook_url(
        "https://discord.com/api/webhooks/123/abc",
        false
    ));
    assert!(DiscordWebhook::is_valid_webhook_url(
        "https://canary.discord.com/api/v10/webhooks/123/abc_1-2?thread_id=456",
        false
    ));
    assert!(!DiscordWebhook::is_valid_webhook_url("https://example.com/hook", false));
    assert!(!DiscordWebhook::is_valid_webhook_url("http://127.0.0.1:8080/hook", true));
    assert!(DiscordWebhook::is_valid_webhook_url("https://example.com/hook", true));
    assert_eq!(DiscordWebhook::parse_hex_color("#00FFFF"), 0x0000_FFFF);
    assert_eq!(DiscordWebhook::parse_hex_color("FF00AA"), 0x00FF_00AA);

    let cfg = DiscordConfig {
        enabled: true,
        include_verbose: true,
        backtick_replacement_char: "'".to_owned(),
        ..DiscordConfig::default()
    };
    let payload = DiscordWebhook::build_payload(
        &cfg,
        "Bad`Name",
        "Simulation",
        4,
        "off=`0.5`",
        30,
        "fab`ric",
    );
    let desc = payload["embeds"][0]["description"].as_str().unwrap_or("");
    assert!(desc.contains("Bad'Name"));
    assert!(desc.contains("Simulation"));
    assert!(desc.contains("fab'ric"));
    assert!(desc.contains("off='0.5'"));

    let wire = AlertManager::encode_proxy_alert_payload("hello proxy");
    let read_utf = |buf: &[u8], off: &mut usize| -> String {
        let len = u16::from_be_bytes([buf[*off], buf[*off + 1]]) as usize;
        *off += 2;
        let s = String::from_utf8_lossy(&buf[*off..*off + len]).into_owned();
        *off += len;
        s
    };
    let mut off = 0;
    assert_eq!(read_utf(&wire, &mut off), "Forward");
    assert_eq!(read_utf(&wire, &mut off), "ALL");
    assert_eq!(read_utf(&wire, &mut off), "GrimAC");
    let inner_len = u16::from_be_bytes([wire[off], wire[off + 1]]) as usize;
    off += 2;
    assert_eq!(inner_len, "hello proxy".len() + 2);
    assert_eq!(read_utf(&wire, &mut off), "hello proxy");
    assert_eq!(off, wire.len());
}

#[test]
fn op_auto_alerts_snap_setback_and_kick_then_ban_escalation() {
    use grimac_core::config::GrimConfig;
    use grimac_core::flag_config::FlagConfig;
    use grimac_core::{GrimRuntime, SideEffect};
    use pumpkin_util::GameMode;

    let dir = temp_dir("enforcement");
    let cfg_path = dir.join("config.toml");
    let flags_path = dir.join("flags.toml");
    let cfg = GrimConfig::default();
    let mut fc = FlagConfig::default();
    fc.commands.repeat_ban_vl = 2;
    fc.global.global_kick_vl = 3;
    fc.global.global_ban_vl = 0;
    fc.ping_optimization.setback_cooldown_ms = 0;
    if let Some(sim) = fc.flags.get_mut("Simulation") {
        sim.alert_vl = 1;
        sim.alert_interval = 1;
        sim.warn_vl = 2;
        sim.setback = true;
        sim.setback_vl = 2;
        sim.kick_vl = 3;
        sim.ban_vl = 0;
    }

    let op_uuid = Uuid::from_u128(1);
    let mut rt = GrimRuntime::with_flag_config(cfg_path.clone(), flags_path.clone(), cfg.clone(), fc.clone());
    let join_fx = rt.on_join(
        op_uuid,
        "AdminOp".to_owned(),
        10,
        GameMode::Survival,
        Vec3d::new(10.0, 64.0, 10.0),
        true,
    );
    assert!(rt.alerts.collect_alert().0.contains(&op_uuid));
    assert!(
        join_fx
            .iter()
            .any(|fx| matches!(fx, SideEffect::BroadcastAlert { targets, .. } if targets.contains(&op_uuid)))
    );
    // Direct ping sent on join must be tracked so returning SPlayPong(0) succeeds!
    assert_eq!(rt.players.get(&op_uuid).map(|gp| gp.tx.last_sent_id()), Some(1));
    // During join grace (before first pong & < join_grace_ms), zero flags/setbacks/kicks/bans fire.
    let mut grace_fx = Vec::new();
    if let Some(gp) = rt.players.get_mut(&op_uuid) {
        assert!(!gp.disable_grim);
        assert!(!gp.no_setback_perm);
        let _ = gp.checks.prediction.simulation.flag(
            &mut gp.pending_flags,
            "offset=0.5",
            false,
            false,
            false,
            false,
        );
        gp.flush_flags(
            &rt.alerts,
            &rt.datastore,
            &rt.discord,
            false,
            &rt.config.messages.prefix,
            &rt.config.messages.experimental_symbol,
            &rt.flag_config,
            &mut grace_fx,
        );
    }
    assert!(grace_fx.is_empty(), "Expected no enforcement during join grace, got {grace_fx:?}");

    // Acknowledge initial direct ping (id 0) and disable join grace to test active enforcement.
    rt.flag_config.ping_optimization.join_grace_ms = 0;
    assert_eq!(
        rt.players
            .get(&op_uuid)
            .and_then(|gp| gp.tx.on_receive_transaction(0)),
        Some(0)
    );
    assert_eq!(rt.players.get(&op_uuid).map(|gp| gp.tx.last_received_id()), Some(1));

    // BadPacketsN is disabled in flags.toml and must never escalate into kick/ban.
    let mut n_fx = Vec::new();
    if let Some(gp) = rt.players.get_mut(&op_uuid) {
        for _ in 0..5 {
            let _ = gp.checks.badpackets.n.flag(&mut gp.pending_flags, "", false, false, false, false);
        }
        gp.flush_flags(
            &rt.alerts,
            &rt.datastore,
            &rt.discord,
            false,
            &rt.config.messages.prefix,
            &rt.config.messages.experimental_symbol,
            &rt.flag_config,
            &mut n_fx,
        );
        assert_eq!(gp.session_logged_vl, 0);
    }
    assert!(n_fx.is_empty());

    // Flag #1 => alert only, NO setback yet (setback_vl=2 avoids 1-tick micro-glitch rubberbands)
    let mut fx = Vec::new();
    if let Some(gp) = rt.players.get_mut(&op_uuid) {
        let _ = gp.checks.prediction.simulation.flag(
            &mut gp.pending_flags,
            "offset=0.5",
            false,
            false,
            false,
            false,
        );
        gp.flush_flags(
            &rt.alerts,
            &rt.datastore,
            &rt.discord,
            false,
            &rt.config.messages.prefix,
            &rt.config.messages.experimental_symbol,
            &rt.flag_config,
            &mut fx,
        );
    }
    assert!(
        fx.iter()
            .any(|e| matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Simulation"))),
        "Expected alert on flag #1, got {fx:?}"
    );
    assert!(
        !fx.iter()
            .any(|e| matches!(e, SideEffect::SendRawPacket { packet_id: 74, .. })),
        "Expected NO setback before setback_vl=2, got {fx:?}"
    );

    // Flag #2 => WarnPlayer + snap-back PLAYER_POSITION (74)
    fx.clear();
    if let Some(gp) = rt.players.get_mut(&op_uuid) {
        let _ = gp.checks.prediction.simulation.flag(
            &mut gp.pending_flags,
            "offset=0.55",
            false,
            false,
            false,
            false,
        );
        gp.flush_flags(
            &rt.alerts,
            &rt.datastore,
            &rt.discord,
            false,
            &rt.config.messages.prefix,
            &rt.config.messages.experimental_symbol,
            &rt.flag_config,
            &mut fx,
        );
    }
    assert!(
        fx.iter().any(|e| matches!(e, SideEffect::WarnPlayer { uuid, .. } if *uuid == op_uuid)),
        "Expected player warning at warn_vl=2, got {fx:?}"
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, SideEffect::SendRawPacket { packet_id: 74, .. })),
        "Expected setback PLAYER_POSITION at setback_vl=2, got {fx:?}"
    );

    // Flag #3 => KICK + persisted to offenders.json (clear inflight tp first so flag isn't suppressed)
    fx.clear();
    if let Some(gp) = rt.players.get_mut(&op_uuid) {
        gp.setback.pending_teleports.clear();
        gp.setback.post_teleport_grace_ticks = 0;
        let _ = gp.checks.prediction.simulation.flag(
            &mut gp.pending_flags,
            "offset=0.6",
            false,
            false,
            false,
            false,
        );
        gp.flush_flags(
            &rt.alerts,
            &rt.datastore,
            &rt.discord,
            false,
            &rt.config.messages.prefix,
            &rt.config.messages.experimental_symbol,
            &rt.flag_config,
            &mut fx,
        );
    }
    assert!(fx.iter().any(|e| matches!(e, SideEffect::Kick { uuid, .. } if *uuid == op_uuid)));
    assert!(rt.datastore.was_kicked(op_uuid));

    // Rejoin in fresh GrimRuntime (reloaded from offenders.json) => ack ping => 2 flags => BAN
    fc.ping_optimization.join_grace_ms = 0;
    let mut rt2 = GrimRuntime::with_flag_config(cfg_path, flags_path, cfg, fc);
    assert!(rt2.datastore.was_kicked(op_uuid));
    let _ = rt2.on_join(
        op_uuid,
        "AdminOp".to_owned(),
        11,
        GameMode::Survival,
        Vec3d::new(0.0, 64.0, 0.0),
        true,
    );
    assert_eq!(
        rt2.players
            .get(&op_uuid)
            .and_then(|gp| gp.tx.on_receive_transaction(0)),
        Some(0)
    );
    let mut fx2 = Vec::new();
    if let Some(gp) = rt2.players.get_mut(&op_uuid) {
        for _ in 0..2 {
            let _ = gp.checks.prediction.simulation.flag(
                &mut gp.pending_flags,
                "offset=0.8",
                false,
                false,
                false,
                false,
            );
        }
        gp.flush_flags(
            &rt2.alerts,
            &rt2.datastore,
            &rt2.discord,
            false,
            &rt2.config.messages.prefix,
            &rt2.config.messages.experimental_symbol,
            &rt2.flag_config,
            &mut fx2,
        );
    }
    assert!(
        fx2.iter()
            .any(|e| matches!(e, SideEffect::Ban { uuid, .. } if *uuid == op_uuid)),
        "Expected BAN on repeat offense after kick, got {fx2:?}"
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn flags_toml_template_parses_and_high_ping_protection_works() {
    use grimac_core::config::GrimConfig;
    use grimac_core::flag_config::FlagConfig;
    use grimac_core::{GrimRuntime, SideEffect};
    use pumpkin_util::GameMode;
    use std::sync::atomic::Ordering;

    // 1. Default commented template must parse cleanly into FlagConfig.
    let parsed: Result<FlagConfig, _> = toml::from_str(FlagConfig::default_template_toml());
    assert!(parsed.is_ok(), "flags.toml template failed to parse: {parsed:?}");
    let mut fc = parsed.unwrap_or_default();
    fc.normalize();

    let (cat_sim, r_sim) = fc.resolve_rule("Simulation", "Simulation", "UNKNOWN");
    assert_eq!(cat_sim, "Simulation");
    assert!(r_sim.enabled && r_sim.setback && r_sim.ping_sensitive);

    let (cat_crash, r_crash) = fc.resolve_rule("CrashA", "CrashA", "UNKNOWN");
    assert_eq!(cat_crash, "Crash");
    assert!(!r_crash.ping_sensitive && !r_crash.setback && r_crash.ban_vl == 5);

    let (_, r_flight) = fc.resolve_rule("FlightA", "FlightA", "UNKNOWN");
    assert!(!r_flight.enabled);

    let (_, r_tick) = fc.resolve_rule("TickTimer", "TickTimer", "UNKNOWN");
    assert!(!r_tick.setback && r_tick.ban_vl == 0 && r_tick.vl_weight == 0);

    // 2. High-ping auto-ban protection skips auto-ban for ping-sensitive Simulation,
    //    but STILL executes custom ban_command for non-ping-sensitive CrashA!
    let dir = temp_dir("high_ping_guard");
    let cfg_path = dir.join("config.toml");
    let flags_path = dir.join("flags.toml");
    fc.ping_optimization.join_grace_ms = 0;
    fc.ping_optimization.max_ping_for_auto_ban_ms = 350;
    fc.commands.ban_command = "tempban %player% 7d Hack %check% x%vl%".to_owned();
    if let Some(sim) = fc.flags.get_mut("Simulation") {
        sim.ban_vl = 3;
        sim.kick_vl = 0;
        sim.setback = false;
    }
    if let Some(cr) = fc.flags.get_mut("Crash") {
        cr.ban_vl = 2;
    }

    let mut rt = GrimRuntime::with_flag_config(cfg_path, flags_path, GrimConfig::default(), fc);
    let uid = Uuid::from_u128(42);
    let _ = rt.on_join(uid, "LaggyUser".to_owned(), 20, GameMode::Survival, Vec3d::ZERO, false);
    if let Some(gp) = rt.players.get_mut(&uid) {
        let _ = gp.tx.on_receive_transaction(0);
        // Simulate 420ms smoothed ping (> 350ms threshold).
        gp.tx.smoothed_ping_nanos.store(420_000_000, Ordering::Relaxed);
        gp.tx.transaction_ping_nanos.store(420_000_000, Ordering::Relaxed);

        let mut fx = Vec::new();
        for _ in 0..8 {
            let _ = gp.checks.prediction.simulation.flag(&mut gp.pending_flags, "o=0.3", false, false, false, false);
        }
        gp.flush_flags(
            &rt.alerts,
            &rt.datastore,
            &rt.discord,
            false,
            &rt.config.messages.prefix,
            &rt.config.messages.experimental_symbol,
            &rt.flag_config,
            &mut fx,
        );
        assert!(
            !fx.iter().any(|e| matches!(e, SideEffect::Ban { .. } | SideEffect::PunishmentCommand { .. })),
            "Expected high-ping auto-ban protection for Simulation, got {fx:?}"
        );
        assert!(
            fx.iter().any(|e| matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Auto-ban skipped"))),
            "Expected high-ping skip alert, got {fx:?}"
        );

        // Now trigger blatant non-ping CrashA => MUST execute custom ban_command immediately!
        fx.clear();
        for _ in 0..2 {
            let _ = gp.checks.crash.a.flag(&mut gp.pending_flags, "oob", false, false, false, false);
        }
        gp.flush_flags(
            &rt.alerts,
            &rt.datastore,
            &rt.discord,
            false,
            &rt.config.messages.prefix,
            &rt.config.messages.experimental_symbol,
            &rt.flag_config,
            &mut fx,
        );
        assert!(
            fx.iter().any(|e| matches!(
                e,
                SideEffect::PunishmentCommand { command, .. }
                    if command == "tempban LaggyUser 7d Hack CrashA x2"
            )),
            "Expected custom ban command for CrashA even at 420ms ping, got {fx:?}"
        );
    }

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cross_channel_pings_and_pumpkinvia_teleport_confirm_never_loop() {
    use grimac_core::data::RelativeFlags;
    use grimac_core::latency::{PingChannel, TransactionTracker};
    use grimac_core::setback::SetbackTeleportUtil;

    // 1. Cross-channel pings (RawDirect vs ExtraPacket) arriving out of order must NOT flag skipped > 0
    //    and must keep both pings valid.
    let tx = TransactionTracker::new();
    let p_raw = tx.next_transaction_id();
    tx.mark_sent_with_channel(p_raw, PingChannel::RawDirect);
    let p_extra = tx.next_transaction_id();
    tx.mark_sent_with_channel(p_extra, PingChannel::ExtraPacket);

    // Writer flushes p_extra BEFORE p_raw -> client returns p_extra first, then p_raw.
    assert_eq!(tx.on_receive_transaction(i32::from(p_extra)), Some(0));
    assert_eq!(tx.on_receive_transaction(i32::from(p_raw)), Some(0));
    assert_eq!(tx.last_received_id(), 2);

    // 2. Teleport confirmation for 1.21.11 via PumpkinVia:
    //    tx_received ALREADY advanced past tp.transaction before ACCEPT_TELEPORTATION arrives.
    //    Matching by teleport_id must accept cleanly with zero BadPacketsN or resend loops!
    let mut sb = SetbackTeleportUtil::default();
    sb.add_sent_teleport(
        Vec3d::new(100.5, 64.0, -50.5),
        0.0,
        0.0,
        Some(Vec3d::ZERO),
        10,
        RelativeFlags::YAW.or(RelativeFlags::PITCH),
        false,
        -1,
    );
    sb.block_offsets = true;

    let (accept, actions) = sb.check_teleport_queue(
        -1,
        Vec3d::new(100.0, 64.0, -50.0),
        Vec3d::new(100.5, 64.0, -50.5),
        90.0,
        15.0,
        12, // tx_received > tp.transaction (10)
        0.0002,
        280, // high ping 280ms
        5,
    );
    assert!(accept.is_teleport, "Teleport must be accepted by teleport_id");
    assert!(actions.is_empty(), "Must not flag BadPacketsN or resend teleport: {actions:?}");
    assert!(!sb.block_offsets, "block_offsets must clear on accept");
    assert!(sb.has_accepted_spawn_teleport);
    assert!(sb.required_setback.as_ref().is_some_and(|r| r.is_complete));
    assert!(sb.in_post_teleport_grace());
}

#[test]
fn deop_immediately_revokes_all_alert_subscriptions() {
    let dir = std::env::temp_dir().join("grimac_deop_alert_test");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let mut rt = grimac_core::GrimRuntime::new(
        dir.join("config.toml"),
        grimac_core::config::GrimConfig::default(),
    );
    let u = Uuid::from_u128(0xDEAD_BEEF_0000_0001);

    let join_fx = rt.on_join(u, "Staff".to_owned(), 1, pumpkin_util::GameMode::Survival, Vec3d::ZERO, true);
    assert!(!join_fx.is_empty());
    let _ = rt.alerts.toggle_verbose(u);
    let _ = rt.alerts.toggle_brands(u);
    assert!(rt.alerts.collect_alert().0.contains(&u));
    assert!(rt.alerts.collect_verbose().0.contains(&u));
    assert!(rt.alerts.collect_brands().0.contains(&u));

    let deop_fx = rt.sync_op_status(u, false);
    assert!(deop_fx.is_empty());
    assert!(!rt.known_ops.contains(&u));
    assert!(!rt.alerts.collect_alert().0.contains(&u));
    assert!(!rt.alerts.collect_verbose().0.contains(&u));
    assert!(!rt.alerts.collect_brands().0.contains(&u));
    let _ = std::fs::remove_dir_all(&dir);
}
