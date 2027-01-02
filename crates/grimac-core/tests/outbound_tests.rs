use grimac_core::entities::{EntityKind, ModifierOp};
use grimac_core::outbound::{
    decode_add_entity_motion, decode_chunk_column, decode_entity_metadata_flags,
    decode_entity_pos_delta, decode_entity_position_sync, decode_entity_rot,
    decode_initialize_border, decode_remove_entities, decode_remove_mob_effect, decode_respawn,
    decode_section_blocks_update, decode_set_camera, decode_set_held_slot, decode_set_passengers,
    decode_spawn_entity, decode_teleport_entity, decode_update_attributes, decode_update_mob_effect,
};
use pumpkin_data::attributes::Attributes;
use pumpkin_data::dimension::Dimension;
use pumpkin_data::entity::EntityType;
use pumpkin_data::meta_data_type::MetaDataType;
use pumpkin_data::{Block, Property, PropertyKey};
use pumpkin_protocol::codec::var_long::VarLong;
use pumpkin_protocol::java::client::play::{
    AttributeModifier, CAddEntityMotion, CEntityPositionSync, CInitializeWorldBorder,
    CMultiBlockUpdate, CRemoveEntities, CRemoveMobEffect, CRespawn, CSetCamera, CSetPassengers,
    CSetSelectedSlot, CSpawnEntity, CTeleportEntity, CUpdateAttributes, CUpdateEntityPos,
    CUpdateEntityPosRot, CUpdateEntityRot, CUpdateMobEffect, PlayerSpawnData,
    Property as AttrProperty,
};
use pumpkin_protocol::ser::NetworkWriteExt;
use pumpkin_protocol::{ClientPacket, PositionFlag, VarInt};
use pumpkin_util::GameMode;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::version::JavaMinecraftVersion;
use uuid::Uuid;

const V26_4_1: JavaMinecraftVersion = JavaMinecraftVersion::V_26_4_1;

fn encode(pkt: &impl ClientPacket) -> Vec<u8> {
    let mut buf = Vec::new();
    let res = pkt.write_packet_data(&mut buf, &V26_4_1);
    assert!(res.is_ok(), "encode failed: {res:?}");
    buf
}

#[test]
fn chunk_column_single_indirect_and_direct_sections() {
    let stone = Block::STONE.default_state.id.as_u16();
    let dirt = Block::DIRT.default_state.id.as_u16();

    let mut sections = Vec::new();
    // Section 0: single-value stone (non_air=4096, liquid=0)
    assert!(sections.write_i16_be(4096).is_ok());
    assert!(sections.write_i16_be(0).is_ok());
    assert!(sections.write_u8(0).is_ok());
    assert!(sections.write_var_int(&VarInt(i32::from(stone))).is_ok());
    // Biome palette: single-value 0
    assert!(sections.write_u8(0).is_ok());
    assert!(sections.write_var_int(&VarInt(0)).is_ok());

    // Section 1: indirect 4-bit palette [air=0, dirt] with index 0 = dirt
    assert!(sections.write_i16_be(1).is_ok());
    assert!(sections.write_i16_be(0).is_ok());
    assert!(sections.write_u8(4).is_ok());
    assert!(sections.write_var_int(&VarInt(2)).is_ok());
    assert!(sections.write_var_int(&VarInt(0)).is_ok());
    assert!(sections.write_var_int(&VarInt(i32::from(dirt))).is_ok());
    // 4096 entries at 4 bits => 16 entries/long => 256 longs; set entry 0 = palette idx 1
    for i in 0..256 {
        let word = if i == 0 { 1_i64 } else { 0_i64 };
        assert!(sections.write_i64_be(word).is_ok());
    }
    assert!(sections.write_u8(0).is_ok());
    assert!(sections.write_var_int(&VarInt(0)).is_ok());

    // Section 2: direct 16-bit palette with entry 0 = stone
    assert!(sections.write_i16_be(1).is_ok());
    assert!(sections.write_i16_be(0).is_ok());
    assert!(sections.write_u8(16).is_ok());
    // 4096 entries at 16 bits => 4 entries/long => 1024 longs
    for i in 0..1024 {
        let word = if i == 0 { i64::from(stone) } else { 0_i64 };
        assert!(sections.write_i64_be(word).is_ok());
    }
    assert!(sections.write_u8(0).is_ok());
    assert!(sections.write_var_int(&VarInt(0)).is_ok());

    // Wrap into LEVEL_CHUNK_WITH_LIGHT payload (min_y = 0, max_y = 48 => 3 sections)
    let mut raw = Vec::new();
    assert!(raw.write_i32_be(3).is_ok());
    assert!(raw.write_i32_be(-2).is_ok());
    assert!(raw.write_var_int(&VarInt(0)).is_ok()); // 0 heightmaps
    assert!(raw.write_var_int(&VarInt(sections.len() as i32)).is_ok());
    raw.extend_from_slice(&sections);

    let mut slice = raw.as_slice();
    let col = decode_chunk_column(&mut slice, 0, 48, 7);
    let Some(col) = col else {
        assert!(col.is_some());
        return;
    };
    assert_eq!(col.x, 3);
    assert_eq!(col.z, -2);
    assert_eq!(col.transaction, 7);
    assert_eq!(col.sections.len(), 3);
    assert_eq!(
        col.sections[0].as_ref().map(|s| s.get(5, 5, 5).as_u16()),
        Some(stone)
    );
    assert_eq!(
        col.sections[1].as_ref().map(|s| s.get(0, 0, 0).as_u16()),
        Some(dirt)
    );
    assert_eq!(
        col.sections[1].as_ref().map(|s| s.get(1, 0, 0).as_u16()),
        Some(0)
    );
    assert_eq!(
        col.sections[2].as_ref().map(|s| s.get(0, 0, 0).as_u16()),
        Some(stone)
    );

    // Verify lazy expansion on `set()` for Single, Indirect, and Direct sections.
    let mut col = col;
    if let Some(sec0) = col.sections[0].as_mut() {
        let old = sec0.set(5, 5, 5, pumpkin_data::BlockStateId::new_or_air(dirt));
        assert_eq!(old.as_u16(), stone);
        assert_eq!(sec0.get(5, 5, 5).as_u16(), dirt);
        assert_eq!(sec0.get(4, 5, 5).as_u16(), stone);
    }
    if let Some(sec1) = col.sections[1].as_mut() {
        // No-op set keeps compact storage and returns same ID.
        let same = sec1.set(0, 0, 0, pumpkin_data::BlockStateId::new_or_air(dirt));
        assert_eq!(same.as_u16(), dirt);
        let old = sec1.set(1, 0, 0, pumpkin_data::BlockStateId::new_or_air(stone));
        assert_eq!(old.as_u16(), 0);
        assert_eq!(sec1.get(0, 0, 0).as_u16(), dirt);
        assert_eq!(sec1.get(1, 0, 0).as_u16(), stone);
    }
    if let Some(sec2) = col.sections[2].as_mut() {
        let old = sec2.set(2, 3, 4, pumpkin_data::BlockStateId::new_or_air(dirt));
        assert_eq!(old.as_u16(), 0);
        assert_eq!(sec2.get(0, 0, 0).as_u16(), stone);
        assert_eq!(sec2.get(2, 3, 4).as_u16(), dirt);
    }
}

#[test]
fn chunk_column_skips_empty_sections_and_handles_5bit_indirect_and_burst() {
    let stone = Block::STONE.default_state.id.as_u16();
    let dirt = Block::DIRT.default_state.id.as_u16();
    let water = Block::WATER.default_state.id.as_u16();

    let mut sections = Vec::new();
    // 14 empty sections (non_air=0) with indirect 4-bit payload -> skipped in O(1)
    for _ in 0..14 {
        assert!(sections.write_i16_be(0).is_ok());
        assert!(sections.write_i16_be(0).is_ok());
        assert!(sections.write_u8(0).is_ok());
        assert!(sections.write_var_int(&VarInt(0)).is_ok());
        assert!(sections.write_u8(0).is_ok());
        assert!(sections.write_var_int(&VarInt(0)).is_ok());
    }
    // 9 single-value stone sections
    for _ in 0..9 {
        assert!(sections.write_i16_be(4096).is_ok());
        assert!(sections.write_i16_be(0).is_ok());
        assert!(sections.write_u8(0).is_ok());
        assert!(sections.write_var_int(&VarInt(i32::from(stone))).is_ok());
        assert!(sections.write_u8(0).is_ok());
        assert!(sections.write_var_int(&VarInt(0)).is_ok());
    }
    // 1 non-power-of-two 5-bit indirect section (12 entries/long => 342 longs)
    // Put palette [0, stone, dirt, water], place dirt at idx=12 (word 1, slot 0) and water at idx=4095 (word 341, slot 3).
    assert!(sections.write_i16_be(2).is_ok());
    assert!(sections.write_i16_be(1).is_ok());
    assert!(sections.write_u8(5).is_ok());
    assert!(sections.write_var_int(&VarInt(4)).is_ok());
    for id in [0, stone, dirt, water] {
        assert!(sections.write_var_int(&VarInt(i32::from(id))).is_ok());
    }
    for w in 0..342_usize {
        let word: u64 = if w == 1 {
            2_u64 // slot 0 => idx 12 => dirt
        } else if w == 341 {
            3_u64 << (3 * 5) // slot 3 => 341*12 + 3 = 4095 => water
        } else {
            0
        };
        assert!(sections.write_i64_be(word as i64).is_ok());
    }
    assert!(sections.write_u8(0).is_ok());
    assert!(sections.write_var_int(&VarInt(0)).is_ok());

    let mut raw = Vec::new();
    assert!(raw.write_i32_be(10).is_ok());
    assert!(raw.write_i32_be(-4).is_ok());
    assert!(raw.write_var_int(&VarInt(0)).is_ok());
    assert!(raw.write_var_int(&VarInt(sections.len() as i32)).is_ok());
    raw.extend_from_slice(&sections);

    // Decode 100 full 24-section chunks in a row (simulating join burst).
    for i in 0..100 {
        let mut slice = raw.as_slice();
        let col = decode_chunk_column(&mut slice, -64, 320, i);
        let Some(col) = col else {
            assert!(col.is_some());
            return;
        };
        assert_eq!(col.sections.len(), 24);
        assert!(col.sections[0].is_none());
        assert!(col.sections[13].is_none());
        assert_eq!(
            col.sections[14].as_ref().map(|s| s.get(7, 8, 9).as_u16()),
            Some(stone)
        );
        let sec23 = col.sections[23].as_ref();
        assert!(sec23.is_some_and(grimac_core::world::ChunkSection::has_fluid));
        // idx 12 => (y=0, z=0, x=12); idx 4095 => (y=15, z=15, x=15)
        assert_eq!(sec23.map(|s| s.get(12, 0, 0).as_u16()), Some(dirt));
        assert_eq!(sec23.map(|s| s.get(15, 15, 15).as_u16()), Some(water));
        assert_eq!(sec23.map(|s| s.get(0, 0, 0).as_u16()), Some(0));
    }
}

#[test]
fn section_blocks_update_round_trip() {
    let pos = BlockPos::new(18, -5, -31);
    let state = Block::STONE.default_state.id;
    let updates = [(pos, state)];
    let pkt = CMultiBlockUpdate::new(&updates);
    let bytes = encode(&pkt);
    let mut slice = bytes.as_slice();
    let decoded = decode_section_blocks_update(&mut slice);
    assert_eq!(decoded, Some(vec![(18, -5, -31, state.as_u16())]));
}

#[test]
fn entity_spawn_move_rot_teleport_sync_round_trip() {
    let uuid = Uuid::from_u128(0x1234_5678);
    let spawn = CSpawnEntity::new(
        VarInt(42),
        uuid,
        VarInt(i32::from(EntityType::PLAYER.id)),
        Vector3::new(10.5, 64.0, -20.25),
        45.0,
        90.0,
        90.0,
        VarInt(0),
        Vector3::new(0.0, 0.0, 0.0),
    );
    let bytes = encode(&spawn);
    let ds = decode_spawn_entity(&mut bytes.as_slice());
    let Some(ds) = ds else {
        assert!(ds.is_some());
        return;
    };
    assert_eq!(ds.entity_id, 42);
    assert_eq!(ds.uuid, uuid);
    assert_eq!(ds.kind, EntityKind::Player);
    assert!((ds.pos.x - 10.5).abs() < 1e-9);
    assert!((ds.width - 0.6).abs() < 1e-4);

    let mv = CUpdateEntityPos::new(VarInt(42), Vector3::new(4096, -2048, 0), true);
    let dm = decode_entity_pos_delta(&mut encode(&mv).as_slice(), false);
    assert!(dm.is_some_and(|m| m.entity_id == 42 && m.on_ground && (m.dx - 1.0).abs() < 1e-9 && (m.dy + 0.5).abs() < 1e-9));

    let mvr = CUpdateEntityPosRot::new(VarInt(42), Vector3::new(0, 0, 4096), 64, 32, false);
    let dmr = decode_entity_pos_delta(&mut encode(&mvr).as_slice(), true);
    assert!(dmr.is_some_and(|m| !m.on_ground && (m.dz - 1.0).abs() < 1e-9 && m.yaw.is_some_and(|y| (y - 90.0).abs() < 1e-3)));

    let rot = CUpdateEntityRot::new(VarInt(42), 128, 64, true);
    let dr = decode_entity_rot(&mut encode(&rot).as_slice());
    assert!(dr.is_some_and(|(id, y, p, g)| id == 42 && g && (y - 180.0).abs() < 1e-3 && (p - 90.0).abs() < 1e-3));

    let flags = [PositionFlag::X];
    let tp = CTeleportEntity::new(
        VarInt(42),
        Vector3::new(1.0, 2.0, 3.0),
        Vector3::new(0.0, 0.1, 0.0),
        15.0,
        -5.0,
        &flags,
        true,
    );
    let dtp = decode_teleport_entity(&mut encode(&tp).as_slice());
    assert!(dtp.is_some_and(|t| t.entity_id == 42 && t.on_ground && (t.pos.y - 2.0).abs() < 1e-9 && t.flags.0 == 1));

    let sync = CEntityPositionSync::new(
        VarInt(42),
        Vector3::new(5.0, 70.0, -5.0),
        Vector3::new(0.0, 0.0, 0.0),
        30.0,
        10.0,
        35.0,
        true,
    );
    let dsync = decode_entity_position_sync(&mut encode(&sync).as_slice());
    assert!(dsync.is_some_and(|s| s.entity_id == 42 && (s.head_yaw - 35.0).abs() < 1e-4 && s.on_ground));
}

#[test]
fn remove_passengers_attrs_effects_motion_and_meta() {
    let rem = CRemoveEntities::new(&[VarInt(1), VarInt(2), VarInt(99)]);
    assert_eq!(decode_remove_entities(&mut encode(&rem).as_slice()), Some(vec![1, 2, 99]));

    let pass = CSetPassengers::new(VarInt(10), &[VarInt(42), VarInt(43)]);
    assert_eq!(decode_set_passengers(&mut encode(&pass).as_slice()), Some((10, vec![42, 43])));

    let attr_pkt = CUpdateAttributes::new(
        VarInt(42),
        vec![AttrProperty::new(
            VarInt(i32::from(Attributes::MOVEMENT_SPEED.id)),
            0.1,
            vec![AttributeModifier {
                id: "minecraft:test".to_owned(),
                amount: 0.2,
                operation: 1,
            }],
        )],
    );
    let attrs = decode_update_attributes(&mut encode(&attr_pkt).as_slice());
    assert!(attrs.is_some_and(|(id, list)| {
        id == 42
            && list.len() == 1
            && list[0].attr_id == i32::from(Attributes::MOVEMENT_SPEED.id)
            && list[0].modifiers.len() == 1
            && list[0].modifiers[0].op == ModifierOp::MultiplyBase
    }));

    let eff = CUpdateMobEffect::new(VarInt(42), VarInt(1), VarInt(2), VarInt(200), 0);
    assert_eq!(decode_update_mob_effect(&mut encode(&eff).as_slice()), Some((42, 1, 2, 200, 0)));

    let rem_eff = CRemoveMobEffect::new(VarInt(42), VarInt(1));
    assert_eq!(decode_remove_mob_effect(&mut encode(&rem_eff).as_slice()), Some((42, 1)));

    let motion = CAddEntityMotion::new(VarInt(42), Vector3::new(0.0, 0.75, -0.25));
    let dm = decode_add_entity_motion(&mut encode(&motion).as_slice());
    assert!(dm.is_some_and(|(id, v)| id == 42 && (v.y - 0.75).abs() < 1e-2 && (v.z + 0.25).abs() < 1e-2));

    // Raw SET_ENTITY_DATA payload: flags(0, BYTE)=sprinting|gliding, no_gravity(5, BOOL)=true,
    // ticks_frozen(7, INT)=40, living_flags(8, BYTE)=active|offhand|riptide, health(9, FLOAT)=12.5
    let mut meta = Vec::new();
    assert!(meta.write_var_int(&VarInt(42)).is_ok());
    assert!(meta.write_u8(0).is_ok());
    assert!(meta.write_var_int(&VarInt(MetaDataType::BYTE.id)).is_ok());
    assert!(meta.write_u8((1 << 3) | (1 << 7)).is_ok());
    assert!(meta.write_u8(5).is_ok());
    assert!(meta.write_var_int(&VarInt(MetaDataType::BOOLEAN.id)).is_ok());
    assert!(meta.write_bool(true).is_ok());
    assert!(meta.write_u8(7).is_ok());
    assert!(meta.write_var_int(&VarInt(MetaDataType::INT.id)).is_ok());
    assert!(meta.write_var_int(&VarInt(40)).is_ok());
    assert!(meta.write_u8(8).is_ok());
    assert!(meta.write_var_int(&VarInt(MetaDataType::BYTE.id)).is_ok());
    assert!(meta.write_u8(0x07).is_ok());
    assert!(meta.write_u8(9).is_ok());
    assert!(meta.write_var_int(&VarInt(MetaDataType::FLOAT.id)).is_ok());
    assert!(meta.write_f32_be(12.5).is_ok());
    assert!(meta.write_u8(0xFF).is_ok());
    let parsed = decode_entity_metadata_flags(&mut meta.as_slice());
    assert!(parsed.is_some_and(|(id, p)| {
        id == 42
            && p.is_sprinting == Some(true)
            && p.is_gliding == Some(true)
            && p.is_swimming == Some(false)
            && p.has_gravity == Some(false)
            && p.frozen_ticks == Some(40)
            && p.active_use == Some((true, true))
            && p.is_riptide == Some(true)
            && p.health == Some(12.5)
    }));
}

#[test]
fn border_respawn_camera_held_slot_and_bubble_drag() {
    let border = CInitializeWorldBorder {
        x: 10.0,
        z: -5.0,
        old_diameter: 100.0,
        new_diameter: 50.0,
        speed: VarLong(200),
        portal_teleport_boundary: VarInt(29_999_984),
        warning_blocks: VarInt(5),
        warning_time: VarInt(15),
    };
    let db = decode_initialize_border(&mut encode(&border).as_slice());
    assert!(db.is_some_and(|b| b.center_x == 10.0 && b.old_diameter == 100.0 && b.new_diameter == 50.0 && b.speed_ticks == 200));

    let respawn = CRespawn::new(
        PlayerSpawnData::new(Dimension::THE_NETHER, 0, 1, -1, false, false, None, VarInt(0), VarInt(63)),
        CRespawn::KEEP_ATTRIBUTES,
    );
    let dr = decode_respawn(&mut encode(&respawn).as_slice());
    assert_eq!(dr, Some((0, 256, GameMode::Creative, CRespawn::KEEP_ATTRIBUTES)));

    assert_eq!(decode_set_camera(&mut encode(&CSetCamera::new(VarInt(77))).as_slice()), Some(77));
    assert_eq!(decode_set_held_slot(&mut encode(&CSetSelectedSlot::new(5)).as_slice()), Some(5));

    // Verify real PropertyKey::Drag lookup on BUBBLE_COLUMN states.
    let states = Block::BUBBLE_COLUMN.states;
    assert_eq!(states.len(), 2);
    let drag_values: Vec<Option<Property>> = states
        .iter()
        .map(|s| Block::BUBBLE_COLUMN.get_property(s.id, PropertyKey::Drag))
        .collect();
    assert!(drag_values.contains(&Some(Property::Drag(true))));
    assert!(drag_values.contains(&Some(Property::Drag(false))));
}
