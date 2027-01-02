//! Comprehensive dual-scenario (Legit vs Cheat) packet-level E2E test suite
//! covering native Java `26.4` / `26.4.1` AND **all 9 PumpkinVia versions**
//! (`1.21.4`, `1.21.5`, `1.21.6`, `1.21.7`, `1.21.9`, `1.21.11`, `26.1`, `26.2`, `26.3`)
//! in BOTH plugin load orders (`GrimBeforeVia` and `ViaBeforeGrim`).

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use grimac_core::config::GrimConfig;
use grimac_core::flag_config::FlagConfig;
use grimac_core::math::Vec3d;
use grimac_core::outbound::{
    decode_chunk_column, decode_chunk_column_versioned, decode_entity_metadata_flags_versioned,
    decode_entity_pos_delta_versioned, decode_entity_position_sync_versioned,
    decode_explode_versioned, decode_set_container_content_versioned,
};
use grimac_core::packets::{
    handle_inbound_for_version, handle_outbound_for_version,
    is_watched_inbound_packet_for_version, is_watched_outbound_packet_for_version,
};
use grimac_core::protocol_compat::{
    ALL_VIA_VERSIONS, ViaOrder, detect_outbound_via_order, remap_attribute_to_host,
    remap_block_state_to_host, remap_cb_from_host, remap_data_component_to_host,
    remap_entity_type_to_host, remap_item_to_host, remap_sb_from_host, remap_sb_to_host,
};
use grimac_core::{GrimRuntime, SideEffect};
use pumpkin_data::attributes::Attributes;
use pumpkin_data::block_properties::Facing;
use pumpkin_data::data_component::DataComponent;
use pumpkin_data::enchantment::Enchantment;
use pumpkin_data::entity::EntityType;
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::packet::{clientbound, serverbound};
use pumpkin_data::{Block, BlockStateId, Property};
use pumpkin_protocol::codec::item_stack_seralizer::ItemStackSerializer;
use pumpkin_protocol::java::client::play::{
    CPlayerAbilities, CPlayerPosition, CSpawnEntity,
};
use pumpkin_protocol::java::server::play::{
    Action as PlayerCmdAction, SAttack, SConfirmTeleport, SInteract, SPlayPong, SPlayerAbilities,
    SPlayerAction, SPlayerCommand, SPlayerInput, SPlayerPosition, SPlayerPositionRotation,
    SPlayerRotation, SSetPlayerGround, SSwingArm, SUseItem,
};
use pumpkin_protocol::ser::{NetworkReadExt, NetworkWriteExt};
use pumpkin_protocol::{ClientPacket, VarInt};
use pumpkin_util::GameMode;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::version::JavaMinecraftVersion;
use uuid::Uuid;

const V2641: JavaMinecraftVersion = JavaMinecraftVersion::V_26_4_1;
const V12111: JavaMinecraftVersion = JavaMinecraftVersion::V_1_21_11;
const V1214: JavaMinecraftVersion = JavaMinecraftVersion::V_1_21_4;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "grimac_e2e_{tag}_{}_{}",
        std::process::id(),
        grimac_core::latency::now_nanos()
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn enc(pkt: &impl ClientPacket, ver: JavaMinecraftVersion) -> Vec<u8> {
    let mut buf = Vec::new();
    let res = pkt.write_packet_data(&mut buf, &ver);
    assert!(res.is_ok(), "encode failed: {res:?}");
    buf
}

/// Find the client wire serverbound ID that maps to `host_sb_id` for `version`.
fn client_sb_id(version: JavaMinecraftVersion, host_sb_id: i32) -> i32 {
    if version >= JavaMinecraftVersion::V_26_4 {
        return host_sb_id;
    }
    for raw in 0..80 {
        if remap_sb_to_host(version, raw) == Some(host_sb_id) {
            return raw;
        }
    }
    host_sb_id
}

/// Encode a `LEVEL_CHUNK_WITH_LIGHT` packet for `(cx, cz)` with a flat solid stone layer at `y = 63`
/// (and optional solid stone wall at `x = 10, y = 64..66`) using a REAL multi-biome palette!
/// Supports `26.4.1` (4096-entry 16×16×16 biome palette + `liquid_count`),
/// `1.21.11` (64-entry 4×4×4 biome palette, no `liquid_count`),
/// and `1.21.4` (NBT heightmap + `VarInt` long count prefix).
fn encode_flat_chunk_packet(
    cx: i32,
    cz: i32,
    wall_at_local_x: Option<usize>,
    wire_ver: JavaMinecraftVersion,
) -> Vec<u8> {
    let stone = Block::STONE.default_state.id.as_u16();
    let is_1_21_4 = wire_ver <= V1214;
    let has_liquid = wire_ver >= JavaMinecraftVersion::V_26_1;
    let biome_4096 = wire_ver >= JavaMinecraftVersion::V_26_4;

    // Overworld -64..320 => 24 sections; section 7 covers y = 48..63, section 8 covers y = 64..79.
    let mut sections = Vec::new();
    for sec in 0..24_usize {
        if sec == 7 {
            // Top layer (ly = 15 => world y = 63) is solid stone across the entire 16x16 chunk!
            let non_air = 256_i16;
            assert!(sections.write_i16_be(non_air).is_ok());
            if has_liquid {
                assert!(sections.write_i16_be(0).is_ok());
            }
            // Indirect 4-bit block palette: [0 = air, 1 = stone]
            assert!(sections.write_u8(4).is_ok());
            assert!(sections.write_var_int(&VarInt(2)).is_ok());
            assert!(sections.write_var_int(&VarInt(0)).is_ok());
            assert!(sections.write_var_int(&VarInt(i32::from(stone))).is_ok());
            if is_1_21_4 {
                assert!(sections.write_var_int(&VarInt(256)).is_ok());
            }
            // 4096 entries at 4 bits => 16 entries/long => 256 longs.
            // Indices 0..3840 (ly=0..14) are air (0); indices 3840..4096 (ly=15) are stone (1).
            for long_idx in 0..256_usize {
                let word: u64 = if long_idx >= 240 {
                    0x1111_1111_1111_1111_u64
                } else {
                    0_u64
                };
                assert!(sections.write_i64_be(word as i64).is_ok());
            }
        } else if sec == 8 && let Some(wx) = wall_at_local_x {
            // Solid stone wall at local x = wx, ly = 0..=2 (world y = 64..=66), all lz = 0..16
            let non_air = (3 * 16) as i16;
            assert!(sections.write_i16_be(non_air).is_ok());
            if has_liquid {
                assert!(sections.write_i16_be(0).is_ok());
            }
            assert!(sections.write_u8(4).is_ok());
            assert!(sections.write_var_int(&VarInt(2)).is_ok());
            assert!(sections.write_var_int(&VarInt(0)).is_ok());
            assert!(sections.write_var_int(&VarInt(i32::from(stone))).is_ok());
            if is_1_21_4 {
                assert!(sections.write_var_int(&VarInt(256)).is_ok());
            }
            for long_idx in 0..256_usize {
                let mut word = 0_u64;
                for slot in 0..16_usize {
                    let idx = long_idx * 16 + slot;
                    let ly = (idx >> 8) & 0xF;
                    let lx = idx & 0xF;
                    if ly <= 2 && lx == wx {
                        word |= 1_u64 << (slot * 4);
                    }
                }
                assert!(sections.write_i64_be(word as i64).is_ok());
            }
        } else {
            // Empty air section
            assert!(sections.write_i16_be(0).is_ok());
            if has_liquid {
                assert!(sections.write_i16_be(0).is_ok());
            }
            assert!(sections.write_u8(0).is_ok());
            assert!(sections.write_var_int(&VarInt(0)).is_ok());
            if is_1_21_4 {
                assert!(sections.write_var_int(&VarInt(0)).is_ok());
            }
        }

        // Write a REAL heterogeneous multi-biome palette on section 7 (2 bits/entry, 3 biomes)
        // to stress-test 4096-entry (26.4.1) vs 64-entry (<=26.3) biome skipping!
        if sec == 7 {
            assert!(sections.write_u8(2).is_ok());
            assert!(sections.write_var_int(&VarInt(3)).is_ok());
            assert!(sections.write_var_int(&VarInt(1)).is_ok());
            assert!(sections.write_var_int(&VarInt(2)).is_ok());
            assert!(sections.write_var_int(&VarInt(3)).is_ok());
            let entries = if biome_4096 { 4096_usize } else { 64_usize };
            let long_count = entries.div_ceil(32); // 64 / 2 = 32 entries per long
            if is_1_21_4 {
                assert!(sections.write_var_int(&VarInt(long_count as i32)).is_ok());
            }
            for _ in 0..long_count {
                assert!(sections.write_i64_be(0).is_ok());
            }
        } else {
            assert!(sections.write_u8(0).is_ok());
            assert!(sections.write_var_int(&VarInt(1)).is_ok());
            if is_1_21_4 {
                assert!(sections.write_var_int(&VarInt(0)).is_ok());
            }
        }
    }

    let mut raw = Vec::new();
    assert!(raw.write_i32_be(cx).is_ok());
    assert!(raw.write_i32_be(cz).is_ok());
    if is_1_21_4 {
        // Empty nameless NBT compound (tag_id=10, end=0)
        assert!(raw.write_u8(10).is_ok());
        assert!(raw.write_u8(0).is_ok());
    } else {
        assert!(raw.write_var_int(&VarInt(1)).is_ok());
        assert!(raw.write_var_int(&VarInt(4)).is_ok());
        assert!(raw.write_var_int(&VarInt(1)).is_ok());
        assert!(raw.write_i64_be(0).is_ok());
    }
    assert!(raw.write_var_int(&VarInt(sections.len() as i32)).is_ok());
    raw.extend_from_slice(&sections);
    raw
}

/// Encode a minimal valid `LOGIN` packet for `wire_ver` (Overworld `-64..320`, Survival).
fn encode_login_packet(entity_id: i32, wire_ver: JavaMinecraftVersion) -> Vec<u8> {
    let mut buf = Vec::new();
    assert!(buf.write_i32_be(entity_id).is_ok());
    assert!(buf.write_bool(false).is_ok()); // hardcore
    assert!(buf.write_var_int(&VarInt(1)).is_ok());
    assert!(buf.write_string("minecraft:overworld").is_ok());
    assert!(buf.write_var_int(&VarInt(20)).is_ok()); // max_players
    assert!(buf.write_var_int(&VarInt(8)).is_ok()); // view_distance
    assert!(buf.write_var_int(&VarInt(8)).is_ok()); // sim_distance
    assert!(buf.write_bool(false).is_ok()); // reduced_debug
    assert!(buf.write_bool(true).is_ok()); // respawn_screen
    assert!(buf.write_bool(false).is_ok()); // limited_crafting
    assert!(buf.write_var_int(&VarInt(0)).is_ok()); // dim_id
    assert!(buf.write_string("minecraft:overworld").is_ok());
    if wire_ver <= JavaMinecraftVersion::V_26_3 {
        assert!(buf.write_i64_be(0).is_ok()); // hashed_seed
    }
    if wire_ver >= JavaMinecraftVersion::V_26_3 {
        assert!(buf.write_var_int(&VarInt(0)).is_ok()); // gamemode Survival
    } else {
        assert!(buf.write_u8(0).is_ok()); // gamemode Survival
    }
    buf
}

/// Simulated packet harness exercising GrimRuntime end-to-end for any `(version, via_order)`.
struct SessionHarness {
    dir: PathBuf,
    rt: GrimRuntime,
    uuid: Uuid,
    client_ver: JavaMinecraftVersion,
    via_order: ViaOrder,
    pending_pings: Vec<i32>,
}

impl SessionHarness {
    fn new(
        tag: &str,
        name: &str,
        client_ver: JavaMinecraftVersion,
        via_order: ViaOrder,
        is_op: bool,
        wall_at_local_x: Option<usize>,
        mut customize_flags: impl FnMut(&mut FlagConfig),
    ) -> Self {
        let dir = temp_dir(tag);
        let cfg_path = dir.join("config.toml");
        let flags_path = dir.join("flags.toml");
        let cfg = GrimConfig::default();
        let mut fc = FlagConfig::default();
        // Zero join grace so tests run instantaneously without sleeping 3.5 seconds!
        fc.ping_optimization.join_grace_ms = 0;
        fc.ping_optimization.respawn_grace_ms = 0;
        customize_flags(&mut fc);

        let mut rt = GrimRuntime::with_flag_config(cfg_path, flags_path, cfg, fc);
        let uuid = Uuid::from_u128(0xABCD_0001);
        let spawn = Vec3d::new(8.5, 64.0, 8.5);
        // Simulate real PumpkinMC order: `ensure_player` on first outbound `CLogin` BEFORE `PlayerJoinEvent`!
        rt.ensure_player(
            uuid,
            name.to_owned(),
            100,
            GameMode::Survival,
            spawn,
            is_op,
            client_ver,
        );

        let mut h = Self {
            dir,
            rt,
            uuid,
            client_ver,
            via_order,
            pending_pings: Vec::new(),
        };

        // 1. Outbound LOGIN
        let out_ver = h.outbound_wire_version();
        let login_bytes = encode_login_packet(100, out_ver);
        h.send_outbound(clientbound::play::LOGIN.0, &login_bytes);

        // 2. Outbound spawn CPlayerPosition (tp_id = 1, pos = 8.5, 64.0, 8.5)
        let tp_pkt = CPlayerPosition::new(
            VarInt(1),
            Vector3::new(8.5, 64.0, 8.5),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            Vec::new(),
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_pkt, V2641));

        // 3. Outbound CPlayerAbilities (Survival: cannot fly)
        let abil = CPlayerAbilities::new(0, 0.05, 0.1);
        h.send_outbound(clientbound::play::PLAYER_ABILITIES.0, &enc(&abil, V2641));

        // 4. Outbound LEVEL_CHUNK_WITH_LIGHT (0, 0) & (1, 0) with multi-biome stone floor at y=63
        let c00 = encode_flat_chunk_packet(0, 0, wall_at_local_x, out_ver);
        h.send_outbound(clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0, &c00);
        let c10 = encode_flat_chunk_packet(1, 0, None, out_ver);
        h.send_outbound(clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0, &c10);

        // 5. PlayerJoinEvent fires AFTER spawn packets (exact PumpkinMC lifecycle!)
        let join_fx = h.rt.on_join_with_version(
            uuid,
            name.to_owned(),
            100,
            GameMode::Survival,
            spawn,
            is_op,
            client_ver,
        );
        h.capture_pings_from_effects(&join_fx);

        // 6. Client replies to all queued PINGs and confirms spawn teleport (tp_id = 1)
        h.ack_all_pings();
        let _ = h.confirm_teleport(1, 8.5, 64.0, 8.5, 0.0, 0.0);

        // Clear post-teleport settle ticks (exactly 5 ticks matching post_teleport_grace_ticks = 5)
        for _ in 0..5 {
            let _ = h.send_pos_ground(8.5, 64.0, 8.5, true);
            let _ = h.send_tick_end();
        }
        if let Some(gp) = h.rt.players.get_mut(&uuid) {
            gp.checks.timer.reset_for_teleport();
        }
        h
    }

    const fn outbound_wire_version(&self) -> JavaMinecraftVersion {
        match self.via_order {
            ViaOrder::ViaBeforeGrim => self.client_ver,
            ViaOrder::Native
            | ViaOrder::GrimBeforeVia
            | ViaOrder::HostTranslated
            | ViaOrder::Unknown => V2641,
        }
    }

    const fn inbound_wire_version(&self) -> JavaMinecraftVersion {
        match self.via_order {
            ViaOrder::GrimBeforeVia => self.client_ver,
            ViaOrder::Native
            | ViaOrder::ViaBeforeGrim
            | ViaOrder::HostTranslated
            | ViaOrder::Unknown => V2641,
        }
    }

    fn capture_pings_from_effects(&mut self, fx: &[SideEffect]) {
        for e in fx {
            if let SideEffect::SendRawPacket {
                packet_id, payload, ..
            } = e
                && *packet_id == clientbound::play::PING.0
                && payload.len() == 4
            {
                let id = i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
                self.pending_pings.push(id);
            }
        }
    }

    fn send_outbound(&mut self, host_cb_id: i32, payload: &[u8]) {
        let raw_id = match self.via_order {
            ViaOrder::ViaBeforeGrim => {
                remap_cb_from_host(self.client_ver, host_cb_id).unwrap_or(host_cb_id)
            }
            _ => host_cb_id,
        };
        assert!(
            is_watched_outbound_packet_for_version(self.client_ver, raw_id),
            "outbound packet host={host_cb_id} raw={raw_id} must be watched for {:?}",
            self.client_ver
        );
        let extras = handle_outbound_for_version(
            &mut self.rt,
            self.uuid,
            raw_id,
            payload,
            self.client_ver,
            true,
        );
        for (pid, pbytes) in extras {
            if pid == clientbound::play::PING.0 && pbytes.len() == 4 {
                let id = i32::from_be_bytes([pbytes[0], pbytes[1], pbytes[2], pbytes[3]]);
                self.pending_pings.push(id);
            }
        }
    }

    fn send_inbound_raw(&mut self, host_sb_id: i32, payload: &[u8]) -> (bool, Vec<SideEffect>) {
        let raw_id = match self.via_order {
            ViaOrder::GrimBeforeVia => client_sb_id(self.client_ver, host_sb_id),
            _ => host_sb_id,
        };
        assert!(
            is_watched_inbound_packet_for_version(self.client_ver, raw_id),
            "inbound packet host={host_sb_id} raw={raw_id} must be watched for {:?}",
            self.client_ver
        );
        let res = handle_inbound_for_version(
            &mut self.rt,
            self.uuid,
            raw_id,
            payload,
            self.client_ver,
        );
        self.capture_pings_from_effects(&res.effects);
        (res.cancelled, res.effects)
    }

    fn ack_all_pings(&mut self) {
        let pings = std::mem::take(&mut self.pending_pings);
        let ver = self.inbound_wire_version();
        for id in pings {
            let pkt = SPlayPong { id };
            let _ = self.send_inbound_raw(serverbound::play::PONG.0, &enc(&pkt, ver));
        }
    }

    fn confirm_teleport(
        &mut self,
        tp_id: i32,
        x: f64,
        y: f64,
        z: f64,
        yaw: f32,
        pitch: f32,
    ) -> Vec<SideEffect> {
        let ver = self.inbound_wire_version();
        if ver <= JavaMinecraftVersion::V_26_2 {
            // Pre-26.3 clients (e.g. 1.21.11) send ACCEPT_TELEPORTATION(tp_id) then MOVE_PLAYER_POS_ROT.
            let mut tp_buf = Vec::new();
            assert!(tp_buf.write_var_int(&VarInt(tp_id)).is_ok());
            let (_, mut fx) =
                self.send_inbound_raw(serverbound::play::ACCEPT_TELEPORTATION.0, &tp_buf);
            let pos_rot = SPlayerPositionRotation {
                position: Vector3::new(x, y, z),
                yaw,
                pitch,
                collision: 0,
            };
            let (_, fx2) =
                self.send_inbound_raw(serverbound::play::MOVE_PLAYER_POS_ROT.0, &enc(&pos_rot, ver));
            fx.extend(fx2);
            fx
        } else {
            let pkt = SConfirmTeleport {
                teleport_id: VarInt(tp_id),
                position: Vector3::new(x, y, z),
                yaw,
                pitch,
            };
            let (_, fx) =
                self.send_inbound_raw(serverbound::play::ACCEPT_TELEPORTATION.0, &enc(&pkt, ver));
            fx
        }
    }

    fn sleep_tick() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    fn send_pos_ground(&mut self, x: f64, y: f64, z: f64, ground: bool) -> (bool, Vec<SideEffect>) {
        let ver = self.inbound_wire_version();
        let pkt = SPlayerPosition {
            position: Vector3::new(x, y, z),
            collision: u8::from(ground),
        };
        self.send_inbound_raw(serverbound::play::MOVE_PLAYER_POS.0, &enc(&pkt, ver))
    }

    fn send_pos_rot(
        &mut self,
        x: f64,
        y: f64,
        z: f64,
        yaw: f32,
        pitch: f32,
        ground: bool,
    ) -> (bool, Vec<SideEffect>) {
        let ver = self.inbound_wire_version();
        let pkt = SPlayerPositionRotation {
            position: Vector3::new(x, y, z),
            yaw,
            pitch,
            collision: u8::from(ground),
        };
        self.send_inbound_raw(serverbound::play::MOVE_PLAYER_POS_ROT.0, &enc(&pkt, ver))
    }

    fn send_tick_end(&mut self) -> (bool, Vec<SideEffect>) {
        self.send_inbound_raw(serverbound::play::CLIENT_TICK_END.0, &[])
    }

    fn send_input(&mut self, forward: bool, jump: bool, sprint: bool) {
        let ver = self.inbound_wire_version();
        let mut bits = 0_u8;
        if forward {
            bits |= 1 << 0;
        }
        if jump {
            bits |= 1 << 4;
        }
        if sprint {
            bits |= 1 << 6;
        }
        let pkt = SPlayerInput { input: bits as i8 };
        let _ = self.send_inbound_raw(serverbound::play::PLAYER_INPUT.0, &enc(&pkt, ver));
    }

    fn set_sprinting(&mut self, sprinting: bool) {
        let ver = self.inbound_wire_version();
        let pkt = SPlayerCommand {
            entity_id: VarInt(100),
            action: if sprinting {
                PlayerCmdAction::StartSprinting
            } else {
                PlayerCmdAction::StopSprinting
            },
            jump_boost: VarInt(0),
        };
        let _ = self.send_inbound_raw(serverbound::play::PLAYER_COMMAND.0, &enc(&pkt, ver));
    }
}

impl Drop for SessionHarness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn decode_setback_pos(payload: &[u8]) -> Option<(i32, Vec3d)> {
    let mut s = payload;
    let tp_id = s.get_var_int().ok()?.0;
    let x = s.get_f64_be().ok()?;
    let y = s.get_f64_be().ok()?;
    let z = s.get_f64_be().ok()?;
    Some((tp_id, Vec3d::new(x, y, z)))
}

// ============================================================================
// TEST 1: Multi-biome 26.4.1 (4096-entry) + 1.21.11 + 1.21.4 chunk decoding
// ============================================================================
#[test]
fn chunk_decoding_multi_biome_26_4_1_and_legacy_versions() {
    let stone = Block::STONE.default_state.id.as_u16();
    for ver in [V2641, V12111, V1214] {
        let raw = encode_flat_chunk_packet(0, 0, Some(10), ver);
        let mut slice = raw.as_slice();
        let col = if ver == V2641 {
            decode_chunk_column(&mut slice, -64, 320, 1)
        } else {
            decode_chunk_column_versioned(&mut slice, -64, 320, 1, ver)
        };
        let Some(col) = col else {
            assert!(col.is_some(), "decode_chunk_column failed for {ver:?}");
            return;
        };
        assert_eq!(col.sections.len(), 24);
        // Section 7 ly=15 (y=63) must be stone; section 8 lx=10 ly=0..=2 (y=64..=66) must be stone!
        assert_eq!(
            col.sections[7].as_ref().map(|s| s.get(8, 15, 8).as_u16()),
            Some(stone),
            "stone floor missing for {ver:?}"
        );
        assert_eq!(
            col.sections[8].as_ref().map(|s| s.get(10, 0, 8).as_u16()),
            Some(stone),
            "stone wall AFTER multi-biome section 7 missing for {ver:?} (biome skip desync!)"
        );
        assert_eq!(
            col.sections[8].as_ref().map(|s| s.get(8, 0, 8).as_u16()),
            Some(0),
            "air beside wall wrong for {ver:?}"
        );
    }
}

// ============================================================================
// TEST 2: LEGIT low-ping player (walk, sprint, jump, idle 20 ticks, resume, sword right-click)
// ============================================================================
#[test]
fn legit_low_ping_gameplay_has_zero_false_flags_and_zero_setbacks() {
    let mut h = SessionHarness::new(
        "legit_low",
        "LegitLow",
        V2641,
        ViaOrder::Native,
        true,
        None,
        |_| {},
    );

    // Ensure chunk (0,0) actually loaded and pong acknowledged!
    let gp = h.rt.players.get(&h.uuid);
    assert!(gp.is_some_and(|p| p.world.is_chunk_loaded(0, 0)));
    assert!(gp.is_some_and(|p| p.tx.last_received_id() >= 1));

    let x = 8.5_f64;
    let mut y = 64.0_f64;
    let mut z = 8.5_f64;
    let mut vz = 0.0_f64;
    let mut all_fx = Vec::new();

    // Phase A: Walk forward (+Z, yaw=0) on stone for 10 ticks at real 20 TPS (50ms/tick).
    // Like vanilla MC, send POS_ROT only when rotation changes, and POS when moving straight.
    h.send_input(true, false, false);
    for tick in 0..10 {
        SessionHarness::sleep_tick();
        vz += 0.1_f64 * 0.98_f32 as f64;
        z += vz;
        let (_, fx) = if tick == 0 {
            h.send_pos_rot(x, y, z, 0.0, 0.0, true)
        } else {
            h.send_pos_ground(x, y, z, true)
        };
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        vz *= 0.6_f32 as f64 * 0.91_f32 as f64;
        if vz.abs() < 0.003 {
            vz = 0.0;
        }
    }

    // Phase B: Sprint forward for 8 ticks at real 20 TPS
    h.set_sprinting(true);
    h.send_input(true, false, true);
    for _ in 0..8 {
        SessionHarness::sleep_tick();
        vz += (0.1_f64 * 1.3_f64) * 0.98_f32 as f64;
        z += vz;
        let (_, fx) = h.send_pos_ground(x, y, z, true);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        vz *= 0.6_f32 as f64 * 0.91_f32 as f64;
    }

    // Decelerate cleanly to rest before jumping (obeying real vanilla ground friction)
    h.set_sprinting(false);
    h.send_input(false, false, false);
    for _ in 0..7 {
        SessionHarness::sleep_tick();
        if vz.abs() < 0.003 {
            vz = 0.0;
        }
        z += vz;
        let (_, fx) = h.send_pos_ground(x, y, z, true);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        vz *= 0.6_f32 as f64 * 0.91_f32 as f64;
        if vz.abs() < 0.003 {
            vz = 0.0;
        }
    }

    // Phase C: Full vanilla jump arc (vy = 0.42) landing cleanly back at y = 64.0
    h.send_input(false, true, false);
    let mut vy = 0.42_f32 as f64;
    for tick in 0..14 {
        SessionHarness::sleep_tick();
        let next_y = y + vy;
        let landed = next_y <= 64.0;
        y = if landed { 64.0 } else { next_y };
        let (_, fx) = h.send_pos_ground(x, y, z, landed);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        if tick == 0 {
            h.send_input(false, false, false);
        }
        if landed {
            break;
        }
        vy = (vy - 0.08) * (0.98_f32 as f64);
        if vy.abs() < 0.003 {
            vy = 0.0;
        }
    }

    // Phase D: Stand idle for 10 ticks (1.21.2+ sends only CLIENT_TICK_END), then right-click empty hand
    for _ in 0..10 {
        SessionHarness::sleep_tick();
        let (_, fx) = h.send_tick_end();
        all_fx.extend(fx);
    }
    let use_pkt = SUseItem {
        hand: VarInt(0),
        sequence: VarInt(1),
        yaw: 0.0,
        pitch: 0.0,
    };
    let (use_cancel, fx_use) =
        h.send_inbound_raw(serverbound::play::USE_ITEM.0, &enc(&use_pkt, V2641));
    assert!(!use_cancel, "Legit right-click with empty hand must not cancel");
    all_fx.extend(fx_use);

    // Phase E: Resume walking cleanly after idle pause
    h.send_input(true, false, false);
    for _ in 0..6 {
        SessionHarness::sleep_tick();
        vz += 0.1_f64 * 0.98_f32 as f64;
        z += vz;
        let (_, fx) = h.send_pos_ground(x, y, z, true);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        vz *= 0.6_f32 as f64 * 0.91_f32 as f64;
    }

    assert_eq!(
        h.rt.datastore.total_count(),
        0,
        "Legit low-ping player must have 0 recorded flags, logs={:?}, effects={all_fx:?}",
        h.rt.datastore.recent_logs(1, 20).0
    );
    assert!(
        !all_fx.iter().any(|e| matches!(
            e,
            SideEffect::WarnPlayer { .. }
                | SideEffect::Kick { .. }
                | SideEffect::Ban { .. }
                | SideEffect::PunishmentCommand { .. }
                | SideEffect::SendRawPacket { packet_id: 74, .. }
        )),
        "Legit low-ping player must never be warned, setback, kicked, or banned: {all_fx:?}"
    );
}

// ============================================================================
// TEST 3: LEGIT high-ping (260ms + jitter + lag spike) on 1.21.11 in BOTH ViaOrders
// ============================================================================
#[test]
fn legit_high_ping_1_21_11_both_via_orders_zero_false_flags() {
    for order in [ViaOrder::GrimBeforeVia, ViaOrder::ViaBeforeGrim] {
        let mut h = SessionHarness::new(
            &format!("legit_hp_{order:?}"),
            "HighPingVia",
            V12111,
            order,
            false,
            None,
            |_| {},
        );
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            assert_eq!(gp.via_order, order, "ViaOrder must auto-detect {order:?}");
            assert!(gp.world.is_chunk_loaded(0, 0), "1.21.11 chunk must load in {order:?}");
            assert!(gp.tx.last_received_id() >= 1, "1.21.11 pong must ack in {order:?}");
            // Simulate 260ms smoothed ping + 55ms jitter
            gp.tx.smoothed_ping_nanos.store(260_000_000, Ordering::Relaxed);
            gp.tx.transaction_ping_nanos.store(260_000_000, Ordering::Relaxed);
            gp.tx.ping_jitter_nanos.store(55_000_000, Ordering::Relaxed);
        }

        let mut z = 8.5_f64;
        let mut vz = 0.0_f64;
        let mut all_fx = Vec::new();

        // Walk cleanly at real 20 TPS before lag spike
        h.send_input(true, false, false);
        for _ in 0..6 {
            SessionHarness::sleep_tick();
            vz += 0.1_f64 * 0.98_f32 as f64;
            z += vz;
            let (_, fx) = h.send_pos_ground(8.5, 64.0, z, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= 0.6_f32 as f64 * 0.91_f32 as f64;
        }

        // Simulate genuine 450ms network freeze (silence on BOTH movement & tick_end)
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.last_client_tick_ms = gp.last_client_tick_ms.saturating_sub(450);
        }
        // Burst of 5 normal catch-up packets arriving back-to-back after freeze
        for _ in 0..5 {
            vz += 0.1_f64 * 0.98_f32 as f64;
            z += vz;
            let (_, fx) = h.send_pos_ground(8.5, 64.0, z, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= 0.6_f32 as f64 * 0.91_f32 as f64;
        }

        assert_eq!(
            h.rt.datastore.total_count(),
            0,
            "High-ping 1.21.11 ({order:?}) must have 0 false flags after lag spike, logs={:?}, fx={all_fx:?}",
            h.rt.datastore.recent_logs(1, 20).0
        );
        assert!(
            !all_fx.iter().any(|e| matches!(
                e,
                SideEffect::WarnPlayer { .. }
                    | SideEffect::Kick { .. }
                    | SideEffect::Ban { .. }
                    | SideEffect::SendRawPacket { packet_id: 74, .. }
            )),
            "High-ping 1.21.11 ({order:?}) must never false-rubberband or punish: {all_fx:?}"
        );
    }
}

// ============================================================================
// TEST 4: CHEAT FLY caught on 26.4.1 AND 1.21.11 (BOTH ViaOrders!)
//         with real setback snapping BACK to ground Y (NOT cheated air Y!),
//         OP alert, player warning, kick, and repeat-offender ban!
// ============================================================================
#[test]
fn cheat_fly_detected_on_26_4_1_and_1_21_11_both_via_orders_with_real_setback() {
    for (ver, order) in [
        (V2641, ViaOrder::Native),
        (V12111, ViaOrder::GrimBeforeVia),
        (V12111, ViaOrder::ViaBeforeGrim),
    ] {
        let mut h = SessionHarness::new(
            &format!("cheat_fly_{ver:?}_{order:?}"),
            "FlyHacker",
            ver,
            order,
            true, // OP is ALSO checked & alerted!
            None,
            |fc| {
                // Shorten setback cooldown so we can test full escalation quickly in unit test
                fc.ping_optimization.setback_cooldown_ms = 100;
                if let Some(sim) = fc.flags.get_mut("Simulation") {
                    sim.alert_vl = 2;
                    sim.setback_vl = 3;
                    sim.warn_vl = 5;
                    sim.kick_vl = 12;
                    sim.ban_vl = 25;
                }
            },
        );

        let mut y = 64.0_f64;
        let mut saw_alert = false;
        let mut saw_warn = false;
        let mut saw_kick = false;
        let mut setback_target_y: Option<f64> = None;

        // Blatant Survival Fly at normal 20 TPS: climb +0.5 blocks every tick with no fly permission!
        for _ in 0..20 {
            SessionHarness::sleep_tick();
            y += 0.5;
            let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
            let _ = h.send_tick_end();
            for e in &fx {
                match e {
                    SideEffect::BroadcastAlert { message, .. } if message.contains("Simulation") => {
                        saw_alert = true;
                    }
                    SideEffect::WarnPlayer { message, .. } if message.contains("Warning!") => {
                        saw_warn = true;
                    }
                    SideEffect::Kick { .. } => {
                        saw_kick = true;
                    }
                    SideEffect::SendRawPacket {
                        packet_id: 74,
                        payload,
                        ..
                    } => {
                        if let Some((tp_id, pos)) = decode_setback_pos(payload) {
                            assert!(tp_id < 0, "Setback teleport_id must be negative");
                            if setback_target_y.is_none() {
                                setback_target_y = Some(pos.y);
                            }
                            // Simulate client accepting setback & clearing grace to continue cheating
                            h.ack_all_pings();
                            let _ = h.confirm_teleport(tp_id, pos.x, pos.y, pos.z, 0.0, 0.0);
                            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                                gp.setback.post_teleport_grace_ticks = 0;
                                gp.last_snap_setback_ms = 0;
                                gp.setback.last_world_resync_ms = 0;
                            }
                            y = pos.y;
                        }
                    }
                    _ => {}
                }
            }
            if saw_kick {
                break;
            }
        }

        assert!(saw_alert, "Fly cheat must alert OP/console on ({ver:?}, {order:?})");
        assert!(saw_warn, "Fly cheat must warn player on ({ver:?}, {order:?})");
        assert!(saw_kick, "Sustained Fly cheat must kick player on ({ver:?}, {order:?})");
        let Some(sb_y) = setback_target_y else {
            assert!(
                setback_target_y.is_some(),
                "Fly cheat must send CPlayerPosition setback on ({ver:?}, {order:?})"
            );
            return;
        };
        assert!(
            sb_y <= 64.5,
            "Setback must snap FlyHacker BACK to clean ground (~64.0), NOT cheated air! got y={sb_y:.3} on ({ver:?}, {order:?})"
        );
    }
}

// ============================================================================
// TEST 5: CHEAT Speed, HighJump, Phase, GroundSpoof/NoFall, NoSlow, Timer all caught
// ============================================================================
#[test]
fn cheat_speed_highjump_phase_groundspoof_noslow_timer_all_detected() {
    // 5A. Speed hack (moving 1.2 blocks/tick horizontally on ground)
    {
        let mut h = SessionHarness::new("cheat_speed", "Speeder", V2641, ViaOrder::Native, false, None, |_| {});
        let mut z = 8.5_f64;
        let mut saw_sim = false;
        let mut saw_sb = false;
        for _ in 0..8 {
            z += 1.2;
            let (_, fx) = h.send_pos_ground(8.5, 64.0, z, true);
            let _ = h.send_tick_end();
            for e in &fx {
                if matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Simulation")) {
                    saw_sim = true;
                }
                if matches!(e, SideEffect::SendRawPacket { packet_id: 74, .. }) {
                    saw_sb = true;
                }
            }
        }
        assert!(saw_sim, "Speed hack must flag Simulation");
        assert!(saw_sb, "Speed hack must trigger movement setback");
    }

    // 5B. HighJump / Step hack (+1.6 blocks up in one tick)
    {
        let mut h = SessionHarness::new("cheat_highjump", "HighJumper", V2641, ViaOrder::Native, false, None, |_| {});
        let mut saw_sim = false;
        let mut y = 64.0_f64;
        for _ in 0..6 {
            y += 1.6;
            let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
            let _ = h.send_tick_end();
            if fx.iter().any(|e| matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Simulation"))) {
                saw_sim = true;
            }
        }
        assert!(saw_sim, "HighJump hack must flag Simulation");
    }

    // 5C. Phase hack (clipping straight into solid stone wall at x = 10, y = 64..=66)
    {
        let mut h = SessionHarness::new("cheat_phase", "Phaser", V2641, ViaOrder::Native, false, Some(10), |_| {});
        let mut saw_phase = false;
        // Walk to edge of wall, then clip directly inside x = 10.5
        for &nx in &[9.5, 10.5, 10.5, 10.5] {
            let (_, fx) = h.send_pos_ground(nx, 64.0, 8.5, true);
            let _ = h.send_tick_end();
            if fx.iter().any(|e| matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Phase"))) {
                saw_phase = true;
            }
        }
        assert!(saw_phase, "Phase into solid stone wall must flag Phase");
    }

    // 5D. GroundSpoof / NoFall (claiming on_ground=true while floating in air at y=75)
    {
        let mut h = SessionHarness::new("cheat_nofall", "NoFaller", V2641, ViaOrder::Native, false, None, |_| {});
        // Server teleports player to y=75 in midair, player confirms teleport
        let tp_pkt = CPlayerPosition::new(
            VarInt(99),
            Vector3::new(8.5, 75.0, 8.5),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            Vec::new(),
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_pkt, V2641));
        h.ack_all_pings();
        let _ = h.confirm_teleport(99, 8.5, 75.0, 8.5, 0.0, 0.0);
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.setback.post_teleport_grace_ticks = 0;
        }

        // Send non-position ground=true packets in midair => force-resync + NoFall must flag!
        let mut saw_nofall = false;
        let mut saw_resync = false;
        for _ in 0..5 {
            let pkt = SSetPlayerGround {
                on_ground: true,
                horizontal_collision: false,
            };
            let (_, fx) = h.send_inbound_raw(serverbound::play::MOVE_PLAYER_STATUS_ONLY.0, &enc(&pkt, V2641));
            let _ = h.send_tick_end();
            for e in &fx {
                if matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("NoFall")) {
                    saw_nofall = true;
                }
                if let SideEffect::SendRawPacket {
                    packet_id: 74,
                    payload,
                    ..
                } = e
                    && let Some((tp_id, pos)) = decode_setback_pos(payload)
                {
                    saw_resync = true;
                    // Real client confirms the force-resync teleport (`CheckManagerListener.java:838`)
                    // and then continues spoofing on_ground=true in midair.
                    h.ack_all_pings();
                    let _ = h.confirm_teleport(tp_id, pos.x, pos.y, pos.z, 0.0, 0.0);
                    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                        gp.setback.post_teleport_grace_ticks = 0;
                        gp.last_snap_setback_ms = 0;
                    }
                }
            }
        }
        assert!(saw_resync, "Spoofing on_ground=true in midair must trigger force-resync");
        assert!(saw_nofall, "Spoofing on_ground=true in midair must flag NoFall");
    }

    // 5E. NoSlow (sprinting at full speed while drawing a bow)
    {
        let mut h = SessionHarness::new("cheat_noslow", "NoSlower", V2641, ViaOrder::Native, false, None, |_| {});
        // Equip bow in hotbar slot 0 (inventory slot 36) via SET_PLAYER_INVENTORY
        let bow = ItemStack::new(1, &Item::BOW);
        let mut inv_buf = Vec::new();
        assert!(inv_buf.write_var_int(&VarInt(0)).is_ok()); // hotbar slot 0
        assert!(ItemStackSerializer::from(bow).write_with_version(&mut inv_buf, &V2641).is_ok());
        h.send_outbound(clientbound::play::SET_PLAYER_INVENTORY.0, &inv_buf);
        h.ack_all_pings();

        let use_pkt = SUseItem {
            hand: VarInt(0),
            sequence: VarInt(1),
            yaw: 0.0,
            pitch: 0.0,
        };
        let _ = h.send_inbound_raw(serverbound::play::USE_ITEM.0, &enc(&use_pkt, V2641));
        h.set_sprinting(true);
        h.send_input(true, false, true);

        let mut z = 8.5_f64;
        let mut saw_flag = false;
        for _ in 0..8 {
            z += 0.28; // full sprint speed while pulling bow!
            let (_, fx) = h.send_pos_ground(8.5, 64.0, z, true);
            let _ = h.send_tick_end();
            if fx.iter().any(|e| {
                matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("NoSlow") || message.contains("Simulation"))
            }) {
                saw_flag = true;
            }
        }
        assert!(saw_flag, "Sprinting while pulling bow must flag NoSlow or Simulation");
    }

    // 5F. Timer hack (blasting 25 ticks instantly with zero elapsed wall time)
    {
        let mut h = SessionHarness::new("cheat_timer", "TimerHacker", V2641, ViaOrder::Native, false, None, |_| {});
        let mut saw_timer = false;
        for _ in 0..25 {
            let (_, fx) = h.send_pos_ground(8.5, 64.0, 8.5, true);
            let _ = h.send_tick_end();
            if fx.iter().any(|e| matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Timer"))) {
                saw_timer = true;
            }
        }
        assert!(saw_timer, "Sending 25 ticks instantly must flag Timer");
    }
}

// ============================================================================
// TEST 6: CHEAT Reach (both 26.4.1 SAttack & 1.21.11 SInteract action=1)
//         AND blatant exploits (BadPacketsI, BadPacketsD, CrashA) even at 450ms ping!
// ============================================================================
#[test]
fn cheat_reach_and_blatant_exploits_caught_on_26_4_1_and_1_21_11() {
    for (ver, order) in [(V2641, ViaOrder::Native), (V12111, ViaOrder::GrimBeforeVia)] {
        let mut h = SessionHarness::new(
            &format!("cheat_combat_{ver:?}"),
            "CombatCheater",
            ver,
            order,
            false,
            None,
            |fc| {
                fc.commands.ban_command = "ban %player% [Grim] Hack %check% x%vl%".to_owned();
            },
        );
        // Spawn target player (entity_id = 200) at (8.5, 64.0, 14.5) => 6.0 blocks ahead (+Z, yaw=0)
        let spawn = CSpawnEntity::new(
            VarInt(200),
            Uuid::from_u128(200),
            VarInt(i32::from(EntityType::PLAYER.id)),
            Vector3::new(8.5, 64.0, 14.5),
            0.0,
            0.0,
            0.0,
            VarInt(0),
            Vector3::new(0.0, 0.0, 0.0),
        );
        h.send_outbound(clientbound::play::ADD_ENTITY.0, &enc(&spawn, V2641));
        h.ack_all_pings();

        // Face target (+Z => yaw=0, pitch=0) and attack from 6.0 blocks away!
        let _ = h.send_pos_rot(8.5, 64.0, 8.5, 0.0, 0.0, true);
        let _ = h.send_tick_end();

        let mut saw_reach = false;
        for _ in 0..3 {
            let (cancelled, fx) = if ver == V2641 {
                let atk = SAttack { entity_id: VarInt(200) };
                h.send_inbound_raw(serverbound::play::ATTACK.0, &enc(&atk, V2641))
            } else {
                // 1.21.11 raw SInteract with action=1 (Attack)
                let atk = SInteract {
                    entity_id: VarInt(200),
                    r#type: VarInt(1),
                    target_position: None,
                    hand: None,
                    sneaking: false,
                };
                h.send_inbound_raw(serverbound::play::INTERACT.0, &enc(&atk, V12111))
            };
            let (_, fx2) = h.send_pos_rot(8.5, 64.0, 8.5, 0.0, 0.0, true);
            let _ = h.send_tick_end();
            if cancelled
                || fx.iter().chain(&fx2).any(|e| matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Reach")))
            {
                saw_reach = true;
            }
        }
        assert!(saw_reach, "6.0-block Reach must be detected on ({ver:?}, {order:?})");
    }

    // Blatant exploits at 450ms ping: BadPacketsI (fly spoof), BadPacketsD (pitch=120), CrashA (1e8)
    let mut h = SessionHarness::new(
        "cheat_exploits_hp",
        "ExploitLag",
        V2641,
        ViaOrder::Native,
        false,
        None,
        |fc| {
            fc.commands.ban_command = "ban %player% [Grim] Exploit %check% x%vl%".to_owned();
            if let Some(bp) = fc.flags.get_mut("BadPacketsI") {
                bp.kick_vl = 0;
                bp.ban_vl = 2;
            }
        },
    );
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.tx.smoothed_ping_nanos.store(450_000_000, Ordering::Relaxed);
    }

    // BadPacketsD: illegal pitch = 120.0 -> immediately cancelled + flagged
    let (pitch_cancel, pitch_fx) = h.send_pos_rot(8.5, 64.0, 8.5, 0.0, 120.0, true);
    assert!(pitch_cancel, "Pitch > 90 must be cancelled immediately");
    assert!(
        pitch_fx.iter().any(|e| matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("BadPacketsD"))),
        "Pitch > 90 must alert BadPacketsD immediately even at 450ms ping: {pitch_fx:?}"
    );

    // BadPacketsI: claiming fly in survival without can_fly -> immediately cancelled + custom ban command!
    let mut saw_ban_cmd = false;
    for _ in 0..2 {
        let abil = SPlayerAbilities::new(0x02, None, None);
        let (c, fx) = h.send_inbound_raw(serverbound::play::PLAYER_ABILITIES.0, &enc(&abil, V2641));
        assert!(c, "Fly spoof without permission must be cancelled");
        if fx.iter().any(|e| {
            matches!(e, SideEffect::PunishmentCommand { command, .. } if command.starts_with("ban ExploitLag [Grim] Exploit BadPacketsI"))
        }) {
            saw_ban_cmd = true;
        }
    }
    assert!(saw_ban_cmd, "BadPacketsI must trigger custom ban_command even at 450ms ping");
}

// ============================================================================
// TEST 7: Idle pause (`CLIENT_TICK_END` every 50ms) does NOT grant cheat immunity!
// ============================================================================
#[test]
fn idle_pause_with_tick_end_does_not_bypass_fly_detection() {
    let mut h = SessionHarness::new(
        "idle_no_bypass",
        "IdleFlyer",
        V2641,
        ViaOrder::Native,
        false,
        None,
        |_| {},
    );
    // Simulate player standing idle for 1 second while sending CLIENT_TICK_END (1.21.2+ vanilla!)
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.last_move_packet_ms = gp.last_move_packet_ms.saturating_sub(1_200);
        // `last_client_tick_ms` stays fresh because CLIENT_TICK_END arrived 50ms ago!
        gp.last_client_tick_ms = grimac_core::latency::now_millis().saturating_sub(50);
    }
    let _ = h.send_tick_end();

    // Now immediately cheat-fly upward at 20 TPS -> lag_spike_grace_ticks MUST be 0 and Fly MUST flag!
    let mut y = 64.0_f64;
    let mut saw_sim = false;
    for _ in 0..4 {
        SessionHarness::sleep_tick();
        y += 0.5;
        let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
        let _ = h.send_tick_end();
        if fx.iter().any(|e| matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Simulation"))) {
            saw_sim = true;
        }
    }
    assert!(
        h.rt.players.get(&h.uuid).is_some_and(|gp| gp.lag_spike_grace_ticks == 0),
        "Idle pause with CLIENT_TICK_END must not activate lag_spike_grace_ticks"
    );
    assert!(saw_sim, "Fly right after standing idle must be caught immediately");
}

// ============================================================================
// TEST 8: ALL 9 PumpkinVia versions (1.21.4..=26.3) packet + registry tables
// ============================================================================
#[test]
fn all_pumpkinvia_versions_registry_and_packet_remaps_1_21_4_to_26_3() {
    // Exact PumpkinVia downgraded IDs across 1.21.4..=26.3 for real 26.4.1 constants.
    let slime_host = Block::SLIME_BLOCK.default_state.id.as_u16();
    let slime_client: [u16; 9] = [11243, 11253, 11253, 11253, 12330, 12330, 12532, 12532, 14379];
    let player_host = i32::from(EntityType::PLAYER.id);
    let player_client: [i32; 9] = [147, 148, 149, 149, 151, 155, 155, 156, 159];
    let move_speed_host = i32::from(Attributes::MOVEMENT_SPEED.id);
    let move_speed_client: [i32; 9] = [21, 21, 22, 22, 22, 22, 22, 26, 26];

    for (idx, ver) in ALL_VIA_VERSIONS.into_iter().enumerate() {
        // 1. Registry o2n remaps (ViaBeforeGrim fidelity)
        assert_eq!(
            remap_block_state_to_host(ver, slime_client[idx]),
            slime_host,
            "slime_block o2n mismatch on {ver:?}"
        );
        assert_eq!(
            remap_entity_type_to_host(ver, player_client[idx]),
            player_host,
            "player entity o2n mismatch on {ver:?}"
        );
        assert_eq!(
            remap_attribute_to_host(ver, move_speed_client[idx]),
            move_speed_host,
            "movement_speed attr o2n mismatch on {ver:?}"
        );

        // 2. Outbound ViaOrder auto-detection works for EVERY version (incl. 26.3!)
        //    both on first LOGIN packet AND via fixed-size PING (4B) / ABILITIES (9B) fallback.
        let login_cli = remap_cb_from_host(ver, clientbound::play::LOGIN.0);
        assert!(login_cli.is_some(), "LOGIN missing on {ver:?}");
        let login_cli = login_cli.unwrap_or(-1);
        assert_eq!(
            detect_outbound_via_order(ver, clientbound::play::LOGIN.0, 64, true),
            ViaOrder::GrimBeforeVia,
            "LOGIN GrimBeforeVia detection failed on {ver:?}"
        );
        assert_eq!(
            detect_outbound_via_order(ver, login_cli, 64, true),
            ViaOrder::ViaBeforeGrim,
            "LOGIN ViaBeforeGrim detection failed on {ver:?}"
        );
        let ping_cli = remap_cb_from_host(ver, clientbound::play::PING.0).unwrap_or(-1);
        assert_eq!(
            detect_outbound_via_order(ver, clientbound::play::PING.0, 4, false),
            ViaOrder::GrimBeforeVia,
            "PING fallback GrimBeforeVia failed on {ver:?}"
        );
        assert_eq!(
            detect_outbound_via_order(ver, ping_cli, 4, false),
            ViaOrder::ViaBeforeGrim,
            "PING fallback ViaBeforeGrim failed on {ver:?}"
        );

        // 3. Every critical watched SB/CB packet maps cleanly on all 9 versions.
        for host_cb in [
            clientbound::play::LOGIN.0,
            clientbound::play::PING.0,
            clientbound::play::PLAYER_POSITION.0,
            clientbound::play::PLAYER_ABILITIES.0,
            clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0,
            clientbound::play::BLOCK_UPDATE.0,
            clientbound::play::EXPLODE.0,
            clientbound::play::ADD_ENTITY.0,
            clientbound::play::SET_ENTITY_MOTION.0,
        ] {
            let cli = remap_cb_from_host(ver, host_cb);
            assert!(cli.is_some(), "host CB {host_cb} unmapped on {ver:?}");
            assert!(
                is_watched_outbound_packet_for_version(ver, cli.unwrap_or(-1)),
                "client CB for host {host_cb} not watched on {ver:?}"
            );
        }
        for host_sb in [
            serverbound::play::ACCEPT_TELEPORTATION.0,
            serverbound::play::MOVE_PLAYER_POS.0,
            serverbound::play::MOVE_PLAYER_POS_ROT.0,
            serverbound::play::MOVE_PLAYER_ROT.0,
            serverbound::play::CLIENT_TICK_END.0,
            serverbound::play::PONG.0,
            serverbound::play::INTERACT.0,
            serverbound::play::PLAYER_ACTION.0,
            serverbound::play::PLAYER_COMMAND.0,
            serverbound::play::SWING.0,
        ] {
            let cli = remap_sb_from_host(ver, host_sb);
            assert!(cli.is_some(), "host SB {host_sb} unmapped on {ver:?}");
            assert!(
                is_watched_inbound_packet_for_version(ver, cli.unwrap_or(-1)),
                "client SB for host {host_sb} not watched on {ver:?}"
            );
        }
    }
}

// ============================================================================
// TEST 9: ALL 9 PumpkinVia versions (1.21.4..=26.3) x BOTH load orders + 26.4:
//         Chunk + block-state o2n remap + Legit (0 flags) + Fly cheat (caught!)
// ============================================================================
#[test]
fn all_9_pumpkinvia_versions_x_both_load_orders_legit_and_fly_cheat() {
    let slime_client: [u16; 9] = [11243, 11253, 11253, 11253, 12330, 12330, 12532, 12532, 14379];
    let slime_host = Block::SLIME_BLOCK.default_state.id.as_u16();

    let mut cases: Vec<(JavaMinecraftVersion, ViaOrder, u16)> = Vec::new();
    for (idx, ver) in ALL_VIA_VERSIONS.into_iter().enumerate() {
        cases.push((ver, ViaOrder::GrimBeforeVia, slime_host));
        cases.push((ver, ViaOrder::ViaBeforeGrim, slime_client[idx]));
    }
    cases.push((JavaMinecraftVersion::V_26_4, ViaOrder::Native, slime_host));

    for (ver, order, wire_slime_id) in cases {
        let mut h = SessionHarness::new(
            &format!("matrix_{ver:?}_{order:?}"),
            "MatrixPlayer",
            ver,
            order,
            false,
            None,
            |_| {},
        );

        // 1. Verify ViaOrder locked accurately on EVERY version (1.21.4..=26.4)
        assert_eq!(
            h.rt.players.get(&h.uuid).map(|p| p.via_order),
            Some(order),
            "ViaOrder auto-detection mismatch on ({ver:?}, {order:?})"
        );

        // 2. Verify BLOCK_UPDATE remaps client-version slime_block back to exact 26.4.1 slime_block!
        let mut bu = Vec::new();
        assert!(bu.write_block_pos(&BlockPos::new(12, 64, 8), &h.outbound_wire_version()).is_ok());
        assert!(bu.write_var_int(&VarInt(i32::from(wire_slime_id))).is_ok());
        h.send_outbound(clientbound::play::BLOCK_UPDATE.0, &bu);
        h.ack_all_pings();
        assert_eq!(
            h.rt.players.get(&h.uuid).map(|p| p.world.get_block(8, 63, 8).name),
            Some("stone"),
            "chunk floor must decode to stone on ({ver:?}, {order:?})"
        );
        assert_eq!(
            h.rt.players.get(&h.uuid).map(|p| p.world.get_block(12, 64, 8).name),
            Some("slime_block"),
            "BLOCK_UPDATE must o2n-remap to slime_block on ({ver:?}, {order:?})"
        );

        // 3. Legit high-ping (210ms) walking on stone -> 0 flags, 0 setbacks!
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.tx.smoothed_ping_nanos.store(210_000_000, Ordering::Relaxed);
            gp.tx.ping_jitter_nanos.store(25_000_000, Ordering::Relaxed);
            gp.checks.timer.reset_for_teleport();
        }
        let mut z = 8.5_f64;
        let mut vz = 0.0_f64;
        h.send_input(true, false, false);
        for tick in 0..6 {
            vz += 0.1_f64 * 0.98_f32 as f64;
            z += vz;
            let (_, fx) = if tick == 0 {
                h.send_pos_rot(8.5, 64.0, z, 0.0, 0.0, true)
            } else {
                h.send_pos_ground(8.5, 64.0, z, true)
            };
            let _ = h.send_tick_end();
            assert!(
                !fx.iter().any(|e| matches!(e, SideEffect::BroadcastAlert { .. } | SideEffect::WarnPlayer { .. })),
                "Legit walk falsely flagged on ({ver:?}, {order:?}): {fx:?}"
            );
            vz *= 0.6_f32 as f64 * 0.91_f32 as f64;
        }
        h.send_input(false, false, false);
        assert_eq!(
            h.rt.players.get(&h.uuid).map_or(999, |p| p.flag_tracker.global_vl()),
            0,
            "Legit walk left non-zero VL on ({ver:?}, {order:?})"
        );

        // 4. Survival Fly cheat (y += 0.5/tick) -> caught with alert + ground-snapping setback!
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.tx.smoothed_ping_nanos.store(40_000_000, Ordering::Relaxed);
            gp.tx.ping_jitter_nanos.store(5_000_000, Ordering::Relaxed);
            gp.checks.timer.reset_for_teleport();
        }
        let mut y = 64.0_f64;
        let mut saw_alert = false;
        let mut saw_setback = false;
        for _ in 0..10 {
            y += 0.5;
            let (_, fx) = h.send_pos_ground(8.5, y, z, false);
            let _ = h.send_tick_end();
            for e in &fx {
                if let SideEffect::BroadcastAlert { message, .. } = e
                    && message.contains("Simulation")
                {
                    saw_alert = true;
                }
                if let SideEffect::SendRawPacket { packet_id, payload, .. } = e
                    && *packet_id == clientbound::play::PLAYER_POSITION.0
                    && let Some((tp_id, sp)) = decode_setback_pos(payload)
                    && tp_id < 0
                    && sp.y <= y - 0.5 + 1.0E-6
                {
                    saw_setback = true;
                }
            }
            if saw_alert && saw_setback {
                break;
            }
        }
        assert!(saw_alert, "Fly alert missed on ({ver:?}, {order:?})");
        assert!(saw_setback, "Fly ground setback missed on ({ver:?}, {order:?})");
    }
}

// ============================================================================
// TEST 10: ALL 9 PumpkinVia versions combat (ADD_ENTITY + SYNC + Reach),
//          EXPLODE knockback (<=26.3), and 1.21.4..26.3 legacy inbound packets
// ============================================================================
#[test]
fn all_9_pumpkinvia_versions_combat_explode_and_legacy_packets() {
    let player_client: [i32; 9] = [147, 148, 149, 149, 151, 155, 155, 156, 159];

    for (idx, ver) in ALL_VIA_VERSIONS.into_iter().enumerate() {
        // --- Part A: ViaBeforeGrim outbound ADD_ENTITY (o2n entity ID + legacy i16 vs LpVec3),
        //     ENTITY_POSITION_SYNC, MOVE_ENTITY_POS, EXPLODE knockback, SET_ENTITY_DATA ---
        let mut h = SessionHarness::new(
            &format!("vbg_proto_{ver:?}"),
            "ProtoBot",
            ver,
            ViaOrder::ViaBeforeGrim,
            false,
            None,
            |_| {},
        );

        // Encode version-accurate ADD_ENTITY for a remote Player (entity 200) at (8.5, 64.0, 14.5)
        let mut add_buf = Vec::new();
        assert!(add_buf.write_var_int(&VarInt(200)).is_ok());
        assert!(add_buf.write_uuid(&Uuid::from_u128(200)).is_ok());
        assert!(add_buf.write_var_int(&VarInt(player_client[idx])).is_ok());
        assert!(add_buf.write_f64_be(8.5).is_ok());
        assert!(add_buf.write_f64_be(64.0).is_ok());
        assert!(add_buf.write_f64_be(14.5).is_ok());
        if ver >= JavaMinecraftVersion::V_1_21_9 {
            assert!(add_buf.write_u8(0).is_ok()); // LpVector3d zero
            assert!(add_buf.write_u8(0).is_ok()); // pitch
            assert!(add_buf.write_u8(0).is_ok()); // yaw
            assert!(add_buf.write_u8(0).is_ok()); // head_yaw
            assert!(add_buf.write_var_int(&VarInt(0)).is_ok()); // data
        } else {
            assert!(add_buf.write_u8(0).is_ok()); // pitch
            assert!(add_buf.write_u8(0).is_ok()); // yaw
            assert!(add_buf.write_u8(0).is_ok()); // head_yaw
            assert!(add_buf.write_var_int(&VarInt(0)).is_ok()); // data
            assert!(add_buf.write_i16_be(0).is_ok()); // vx
            assert!(add_buf.write_i16_be(0).is_ok()); // vy
            assert!(add_buf.write_i16_be(0).is_ok()); // vz
        }
        h.send_outbound(clientbound::play::ADD_ENTITY.0, &add_buf);
        h.ack_all_pings();

        // Confirm entity 200 was remapped to real 26.4.1 EntityKind::Player (width=0.6, height=1.8)!
        assert!(
            h.rt.players
                .get(&h.uuid)
                .and_then(|p| p.entities.entity_map.get(&200))
                .is_some_and(|e| e.kind == grimac_core::entities::EntityKind::Player),
            "ADD_ENTITY player o2n classification failed on {ver:?}"
        );

        // Version-accurate ENTITY_POSITION_SYNC decoding
        let mut sync_buf = Vec::new();
        assert!(sync_buf.write_var_int(&VarInt(200)).is_ok());
        if ver <= JavaMinecraftVersion::V_26_2 {
            assert!(sync_buf.write_f64_be(8.5).is_ok());
            assert!(sync_buf.write_f64_be(64.0).is_ok());
            assert!(sync_buf.write_f64_be(14.5).is_ok());
            assert!(sync_buf.write_f64_be(0.0).is_ok());
            assert!(sync_buf.write_f64_be(0.0).is_ok());
            assert!(sync_buf.write_f64_be(0.0).is_ok());
            assert!(sync_buf.write_f32_be(0.0).is_ok());
            assert!(sync_buf.write_f32_be(0.0).is_ok());
            assert!(sync_buf.write_bool(true).is_ok());
        } else {
            // 26.3: path_type=0, x, y, z, yaw, pitch, on_ground (no head_yaw!)
            assert!(sync_buf.write_var_int(&VarInt(0)).is_ok());
            assert!(sync_buf.write_f64_be(8.5).is_ok());
            assert!(sync_buf.write_f64_be(64.0).is_ok());
            assert!(sync_buf.write_f64_be(14.5).is_ok());
            assert!(sync_buf.write_f32_be(0.0).is_ok());
            assert!(sync_buf.write_f32_be(0.0).is_ok());
            assert!(sync_buf.write_bool(true).is_ok());
        }
        assert!(
            decode_entity_position_sync_versioned(&mut sync_buf.as_slice(), ver)
                .is_some_and(|s| s.entity_id == 200 && (s.pos.z - 14.5).abs() < 1e-6),
            "ENTITY_POSITION_SYNC decode failed on {ver:?}"
        );

        // Version-accurate MOVE_ENTITY_POS (including 26.3 stepped path with 1 step!)
        let mut mv_buf = Vec::new();
        assert!(mv_buf.write_var_int(&VarInt(200)).is_ok());
        if ver >= JavaMinecraftVersion::V_26_3 {
            // props: on_ground=1 | (steps=1 << 1) = 3; no start_imm on 26.3; delay=1, dx=4096, dy=0, dz=0
            assert!(mv_buf.write_var_int(&VarInt(3)).is_ok());
            assert!(mv_buf.write_var_int(&VarInt(1)).is_ok());
            assert!(mv_buf.write_i16_be(4096).is_ok());
            assert!(mv_buf.write_i16_be(0).is_ok());
            assert!(mv_buf.write_i16_be(0).is_ok());
        } else {
            assert!(mv_buf.write_i16_be(4096).is_ok());
            assert!(mv_buf.write_i16_be(0).is_ok());
            assert!(mv_buf.write_i16_be(0).is_ok());
            assert!(mv_buf.write_bool(true).is_ok());
        }
        assert!(
            decode_entity_pos_delta_versioned(&mut mv_buf.as_slice(), false, ver)
                .is_some_and(|m| m.entity_id == 200 && (m.dx - 1.0).abs() < 1e-6 && m.on_ground),
            "MOVE_ENTITY_POS decode failed on {ver:?}"
        );

        // Version-accurate EXPLODE knockback (<= 26.3 carries optional knockback inside EXPLODE!)
        let mut exp_buf = Vec::new();
        assert!(exp_buf.write_f64_be(8.5).is_ok());
        assert!(exp_buf.write_f64_be(64.0).is_ok());
        assert!(exp_buf.write_f64_be(8.5).is_ok());
        if ver >= JavaMinecraftVersion::V_1_21_9 {
            assert!(exp_buf.write_f32_be(4.0).is_ok());
            assert!(exp_buf.write_i32_be(12).is_ok());
        }
        assert!(exp_buf.write_bool(true).is_ok());
        assert!(exp_buf.write_f64_be(0.5).is_ok());
        assert!(exp_buf.write_f64_be(0.8).is_ok());
        assert!(exp_buf.write_f64_be(-0.3).is_ok());
        let decoded_exp = decode_explode_versioned(&mut exp_buf.as_slice(), ver);
        assert!(
            decoded_exp.is_some_and(|e| e.knockback.is_some_and(|k| (k.y - 0.8).abs() < 1e-6)),
            "EXPLODE knockback decode failed on {ver:?}"
        );
        h.send_outbound(clientbound::play::EXPLODE.0, &exp_buf);
        assert!(
            h.rt.players.get(&h.uuid).is_some_and(|p| !p.checks.velocity.exp_first_bread_map.is_empty()),
            "EXPLODE knockback was not queued into velocity tracker on {ver:?}"
        );

        // --- Part B: GrimBeforeVia raw inbound combat + action + swing + container click ---
        let mut g = SessionHarness::new(
            &format!("gbv_proto_{ver:?}"),
            "GbvBot",
            ver,
            ViaOrder::GrimBeforeVia,
            false,
            None,
            |_| {},
        );
        let spawn = CSpawnEntity::new(
            VarInt(200),
            Uuid::from_u128(200),
            VarInt(i32::from(EntityType::PLAYER.id)),
            Vector3::new(8.5, 64.0, 14.5),
            0.0,
            0.0,
            0.0,
            VarInt(0),
            Vector3::new(0.0, 0.0, 0.0),
        );
        g.send_outbound(clientbound::play::ADD_ENTITY.0, &enc(&spawn, V2641));
        g.ack_all_pings();
        let _ = g.send_pos_rot(8.5, 64.0, 8.5, 0.0, 0.0, true);
        let _ = g.send_tick_end();

        // 1. 6.0-block Reach must be caught on ALL 9 versions (SInteract <=1.21.11, SAttack 26.1..26.3)!
        let mut saw_reach = false;
        for _ in 0..3 {
            let (cancelled, fx) = if ver >= JavaMinecraftVersion::V_26_1 {
                let atk = SAttack { entity_id: VarInt(200) };
                g.send_inbound_raw(serverbound::play::ATTACK.0, &enc(&atk, ver))
            } else {
                let atk = SInteract {
                    entity_id: VarInt(200),
                    r#type: VarInt(1),
                    target_position: None,
                    hand: None,
                    sneaking: false,
                };
                g.send_inbound_raw(serverbound::play::INTERACT.0, &enc(&atk, ver))
            };
            let (_, fx2) = g.send_pos_rot(8.5, 64.0, 8.5, 0.0, 0.0, true);
            let _ = g.send_tick_end();
            if cancelled
                || fx.iter().chain(&fx2).any(|e| {
                    matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Reach"))
                })
            {
                saw_reach = true;
            }
        }
        assert!(saw_reach, "6.0-block Reach must be detected in GrimBeforeVia on {ver:?}");

        // 2. PLAYER_ACTION ReleaseItemInUse clears item slow across 1.21.4..26.2 (wire 5) & 26.3 (wire 6)!
        if let Some(gp) = g.rt.players.get_mut(&g.uuid) {
            gp.packet_state.set_slowed_by_using_item(true);
        }
        let rel_pkt = SPlayerAction {
            status: VarInt(5), // Pumpkin internal Status::ReleaseItemInUse = 5 -> write_packet_data maps to wire 5 (<=26.2) or 6 (26.3)!
            position: BlockPos::new(0, 0, 0),
            face: 0,
            sequence: VarInt(0),
        };
        let _ = g.send_inbound_raw(serverbound::play::PLAYER_ACTION.0, &enc(&rel_pkt, ver));
        assert!(
            g.rt.players.get(&g.uuid).is_some_and(|p| !p.packet_state.is_slowed_by_using_item()),
            "PLAYER_ACTION ReleaseItemInUse failed to clear item slow on {ver:?}"
        );

        // 3. SWING (<=26.2 VarInt hand) / PUNCH (26.3 empty) decodes cleanly without false flag
        let swing_pkt = SSwingArm { hand: VarInt(0) };
        let (swing_cancel, _) =
            g.send_inbound_raw(serverbound::play::SWING.0, &enc(&swing_pkt, ver));
        assert!(!swing_cancel, "Legit SWING/PUNCH cancelled on {ver:?}");

        // 4. CONTAINER_CLICK header decodes cleanly even with 1.21.4 non-hashed trailing bytes!
        let mut click_buf = Vec::new();
        assert!(click_buf.write_var_int(&VarInt(0)).is_ok()); // sync_id
        assert!(click_buf.write_var_int(&VarInt(1)).is_ok()); // revision
        assert!(click_buf.write_i16_be(9).is_ok()); // slot
        assert!(click_buf.write_i8(0).is_ok()); // button
        assert!(click_buf.write_var_int(&VarInt(0)).is_ok()); // mode = Pickup
        assert!(click_buf.write_var_int(&VarInt(0)).is_ok()); // 0 changed slots
        assert!(click_buf.write_var_int(&VarInt(0)).is_ok()); // empty 1.21.4 Slot (VarInt count=0)
        let (click_cancel, _) =
            g.send_inbound_raw(serverbound::play::CONTAINER_CLICK.0, &click_buf);
        assert!(!click_cancel, "Legit CONTAINER_CLICK cancelled on {ver:?}");

        // 5. SET_ENTITY_DATA with 1.21.4..1.21.7 legacy CompoundTag (type 16) followed by health (idx 9, float)
        if ver <= JavaMinecraftVersion::V_1_21_7 {
            let mut md = Vec::new();
            assert!(md.write_var_int(&VarInt(100)).is_ok());
            // idx 19: legacy shoulder parrot CompoundTag (type 16, empty nameless compound: 10, 0)
            assert!(md.write_u8(19).is_ok());
            assert!(md.write_var_int(&VarInt(16)).is_ok());
            assert!(md.write_u8(10).is_ok());
            assert!(md.write_u8(0).is_ok());
            // idx 9: health float (type 3) = 15.0 -> proves decoder skipped CompoundTag 16 cleanly!
            assert!(md.write_u8(9).is_ok());
            assert!(md.write_var_int(&VarInt(3)).is_ok());
            assert!(md.write_f32_be(15.0).is_ok());
            assert!(md.write_u8(0xFF).is_ok());
            let decoded_md = decode_entity_metadata_flags_versioned(&mut md.as_slice(), ver);
            assert!(
                decoded_md.is_some_and(|(eid, p)| eid == 100 && p.health == Some(15.0)),
                "SET_ENTITY_DATA legacy CompoundTag(16) skip failed on {ver:?}"
            );
        }
    }
}

// ============================================================================
// TEST 11: ALL 9 PumpkinVia versions (`1.21.4`..=`26.3`) ViaBeforeGrim item &
//          data-component o2n decoding (Bow/Elytra/GoldenApple/Sword + Enchants
//          + 1.21.4 legacy flags + NoSlow cheat detection)
// ============================================================================
#[test]
fn all_9_pumpkinvia_versions_viabeforegrim_item_and_component_o2n() {
    let bow_client: [i32; 9] = [832, 841, 858, 858, 894, 894, 895, 922, 1008];
    let elytra_client: [i32; 9] = [802, 809, 826, 826, 862, 862, 863, 890, 974];
    let gapple_client: [i32; 9] = [915, 924, 941, 941, 986, 986, 987, 1014, 1100];
    let sword_client: [i32; 9] = [869, 878, 895, 895, 936, 936, 937, 964, 1050];
    let comp_ench_client: [i32; 9] = [10, 10, 10, 10, 10, 13, 13, 13, 13];
    let comp_glider_client: [i32; 9] = [30, 30, 30, 30, 30, 34, 34, 34, 34];

    assert_eq!(
        remap_data_component_to_host(V1214, 15),
        None,
        "1.21.4 removed hide_additional_tooltip must map to None"
    );
    assert_eq!(
        remap_data_component_to_host(V1214, 16),
        None,
        "1.21.4 removed hide_tooltip must map to None"
    );

    for (idx, ver) in ALL_VIA_VERSIONS.into_iter().enumerate() {
        // 1. Direct o2n table checks for items & data components
        assert_eq!(remap_item_to_host(ver, bow_client[idx]), Item::BOW.id);
        assert_eq!(remap_item_to_host(ver, elytra_client[idx]), Item::ELYTRA.id);
        assert_eq!(
            remap_item_to_host(ver, gapple_client[idx]),
            Item::GOLDEN_APPLE.id
        );
        assert_eq!(
            remap_item_to_host(ver, sword_client[idx]),
            Item::DIAMOND_SWORD.id
        );
        assert_eq!(
            remap_data_component_to_host(ver, comp_ench_client[idx]),
            Some(DataComponent::Enchantments.to_id())
        );
        assert_eq!(
            remap_data_component_to_host(ver, comp_glider_client[idx]),
            Some(DataComponent::Glider.to_id())
        );

        let is_1_21_4 = ver <= V1214;

        // 2. Multi-slot CONTAINER_SET_CONTENT with 1.21.4 legacy hide_tooltip(16),
        //    Enchantments(riptide=3), and Elytra with Glider + Damage!
        let mut cbuf = Vec::new();
        assert!(cbuf.write_var_int(&VarInt(0)).is_ok()); // window_id = 0
        assert!(cbuf.write_var_int(&VarInt(1)).is_ok()); // state_id = 1
        assert!(cbuf.write_var_int(&VarInt(3)).is_ok()); // 3 slots
        // Slot 0: enchanted trident-like sword with Riptide 3 (+ 1.21.4 hide_tooltip=16)
        assert!(cbuf.write_var_int(&VarInt(1)).is_ok()); // count = 1
        assert!(cbuf.write_var_int(&VarInt(sword_client[idx])).is_ok());
        let add_cnt = if is_1_21_4 { 2 } else { 1 };
        assert!(cbuf.write_var_int(&VarInt(add_cnt)).is_ok());
        assert!(cbuf.write_var_int(&VarInt(0)).is_ok()); // 0 removed
        if is_1_21_4 {
            assert!(cbuf.write_var_int(&VarInt(16)).is_ok()); // 0-byte hide_tooltip
        }
        assert!(cbuf.write_var_int(&VarInt(comp_ench_client[idx])).is_ok());
        assert!(cbuf.write_var_int(&VarInt(1)).is_ok()); // 1 enchantment
        assert!(cbuf.write_var_int(&VarInt(i32::from(Enchantment::RIPTIDE.id))).is_ok());
        assert!(cbuf.write_var_int(&VarInt(3)).is_ok()); // level 3
        if is_1_21_4 {
            assert!(cbuf.write_bool(true).is_ok()); // 1.21.4 show_in_tooltip
        }
        // Slot 1: Elytra with Damage=12 and explicit Glider
        assert!(cbuf.write_var_int(&VarInt(1)).is_ok());
        assert!(cbuf.write_var_int(&VarInt(elytra_client[idx])).is_ok());
        assert!(cbuf.write_var_int(&VarInt(2)).is_ok()); // Damage + Glider
        assert!(cbuf.write_var_int(&VarInt(0)).is_ok());
        assert!(cbuf.write_var_int(&VarInt(3)).is_ok()); // Damage = 3 across all versions
        assert!(cbuf.write_var_int(&VarInt(12)).is_ok());
        assert!(cbuf.write_var_int(&VarInt(comp_glider_client[idx])).is_ok()); // 0-byte Glider
        // Slot 2: Golden Apple (0 patch components)
        assert!(cbuf.write_var_int(&VarInt(4)).is_ok());
        assert!(cbuf.write_var_int(&VarInt(gapple_client[idx])).is_ok());
        assert!(cbuf.write_var_int(&VarInt(0)).is_ok());
        assert!(cbuf.write_var_int(&VarInt(0)).is_ok());
        // Carried item: empty
        assert!(cbuf.write_var_int(&VarInt(0)).is_ok());

        let decoded_content = decode_set_container_content_versioned(&mut cbuf.as_slice(), ver);
        assert!(
            decoded_content.is_some(),
            "CONTAINER_SET_CONTENT decode failed on {ver:?}"
        );
        if let Some((win, st, items)) = decoded_content {
            assert_eq!((win, st, items.len()), (0, 1, 3));
            assert_eq!(items[0].item_id, Item::DIAMOND_SWORD.id);
            assert_eq!(items[0].riptide_level, 3, "Riptide enchant missed on {ver:?}");
            assert_eq!(items[1].item_id, Item::ELYTRA.id);
            assert!(items[1].has_glider, "Elytra glider flag missed on {ver:?}");
            assert_eq!(items[1].damage, 12, "Elytra damage missed on {ver:?}");
            assert!(items[1].max_damage > 0, "Elytra default max_damage missed on {ver:?}");
            assert_eq!(items[2].item_id, Item::GOLDEN_APPLE.id);
            assert!(items[2].is_consumable, "Golden Apple consumable default missed on {ver:?}");
        }

        // 3. End-to-end ViaBeforeGrim NoSlow cheat caught with remapped client-version Bow!
        let mut h = SessionHarness::new(
            &format!("vbg_item_noslow_{ver:?}"),
            "ViaBowBot",
            ver,
            ViaOrder::ViaBeforeGrim,
            false,
            None,
            |_| {},
        );
        // Send SET_PLAYER_INVENTORY(slot 0 = client-version Bow, 0 patch components)
        let mut inv_buf = Vec::new();
        assert!(inv_buf.write_var_int(&VarInt(0)).is_ok());
        assert!(inv_buf.write_var_int(&VarInt(1)).is_ok());
        assert!(inv_buf.write_var_int(&VarInt(bow_client[idx])).is_ok());
        assert!(inv_buf.write_var_int(&VarInt(0)).is_ok());
        assert!(inv_buf.write_var_int(&VarInt(0)).is_ok());
        h.send_outbound(clientbound::play::SET_PLAYER_INVENTORY.0, &inv_buf);
        h.ack_all_pings();

        assert_eq!(
            h.rt.players.get(&h.uuid).map(|p| p.inventory.held_item().item_id),
            Some(Item::BOW.id),
            "ViaBeforeGrim SET_PLAYER_INVENTORY bow o2n failed on {ver:?}"
        );

        let use_pkt = SUseItem {
            hand: VarInt(0),
            sequence: VarInt(1),
            yaw: 0.0,
            pitch: 0.0,
        };
        let _ = h.send_inbound_raw(serverbound::play::USE_ITEM.0, &enc(&use_pkt, V2641));
        assert!(
            h.rt.players.get(&h.uuid).is_some_and(|p| p.packet_state.is_slowed_by_using_item()),
            "Remapped bow on {ver:?} must activate slowed_by_using_item"
        );
        h.set_sprinting(true);
        h.send_input(true, false, true);
        let mut z = 8.5_f64;
        let mut saw_flag = false;
        for _ in 0..8 {
            z += 0.28;
            let (_, fx) = h.send_pos_ground(8.5, 64.0, z, true);
            let _ = h.send_tick_end();
            if fx.iter().any(|e| {
                matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("NoSlow") || message.contains("Simulation"))
            }) {
                saw_flag = true;
            }
        }
        assert!(
            saw_flag,
            "NoSlow cheat with ViaBeforeGrim remapped Bow must flag on {ver:?}"
        );
    }
}

fn encode_block_update_host(pos: BlockPos, state_id: BlockStateId) -> Vec<u8> {
    let mut buf = Vec::new();
    assert!(buf.write_block_pos(&pos, &V2641).is_ok());
    assert!(buf.write_var_int(&VarInt(i32::from(state_id.as_u16()))).is_ok());
    buf
}

fn encode_movement_speed_attr(
    entity_id: i32,
    with_sprinting: bool,
    wire_ver: JavaMinecraftVersion,
) -> Vec<u8> {
    let host_attr = i32::from(Attributes::MOVEMENT_SPEED.id);
    let raw_attr = if wire_ver >= JavaMinecraftVersion::V_26_4 {
        host_attr
    } else {
        (0..40)
            .find(|&raw| remap_attribute_to_host(wire_ver, raw) == host_attr)
            .unwrap_or(host_attr)
    };
    let mut buf = Vec::new();
    assert!(buf.write_var_int(&VarInt(entity_id)).is_ok());
    assert!(buf.write_var_int(&VarInt(1)).is_ok());
    assert!(buf.write_var_int(&VarInt(raw_attr)).is_ok());
    assert!(buf.write_f64_be(0.1).is_ok());
    if with_sprinting {
        assert!(buf.write_var_int(&VarInt(1)).is_ok());
        assert!(buf.write_string("minecraft:sprinting").is_ok());
        assert!(buf.write_f64_be(0.300_000_011_920_928_96).is_ok());
        assert!(buf.write_u8(2).is_ok()); // MultiplyTotal
    } else {
        assert!(buf.write_var_int(&VarInt(0)).is_ok());
    }
    buf
}

fn encode_self_sprinting_metadata(entity_id: i32, sprinting: bool) -> Vec<u8> {
    let mut buf = Vec::new();
    assert!(buf.write_var_int(&VarInt(entity_id)).is_ok());
    assert!(buf.write_u8(0).is_ok()); // shared flags index 0
    assert!(buf.write_var_int(&VarInt(0)).is_ok()); // MetaDataType::BYTE
    assert!(buf.write_u8(if sprinting { 1 << 3 } else { 0 }).is_ok());
    assert!(buf.write_u8(0xFF).is_ok());
    buf
}

// ============================================================================
// TEST 12: LEGIT Ladder Climbing (enter, 20-tick climb, pause/sneak/rotate,
//          open trapdoor above ladder, controlled descent) has 0 false flags,
//          while FastClimb cheat (+0.35/tick) STILL flags Simulation!
// ============================================================================
#[test]
fn legit_ladder_and_trapdoor_climbing_zero_false_flags_and_fastclimb_caught() {
    let ladder_north = Block::LADDER
        .with_property(Block::LADDER.default_state.id, Property::Facing(Facing::North))
        .unwrap_or(Block::LADDER.default_state.id);
    let trapdoor_north_open = Block::OAK_TRAPDOOR
        .with_property(
            Block::OAK_TRAPDOOR.default_state.id,
            Property::Facing(Facing::North),
        )
        .and_then(|s| Block::OAK_TRAPDOOR.with_property(s, Property::Open(true)))
        .unwrap_or(Block::OAK_TRAPDOOR.default_state.id);
    let stone = Block::STONE.default_state.id;

    for (ver, order) in [
        (V2641, ViaOrder::Native),
        (V12111, ViaOrder::GrimBeforeVia),
        (V1214, ViaOrder::GrimBeforeVia),
    ] {
        let mut h = SessionHarness::new(
            &format!("legit_ladder_{ver:?}"),
            "LadderBot",
            ver,
            order,
            true,
            None,
            |_| {},
        );

        // Build solid support wall at (8, 64..=69, 10), ladders facing North at (8, 64..=67, 9),
        // and an open oak trapdoor facing North at (8, 68, 9) directly above the top ladder.
        for by in 64..=69 {
            h.send_outbound(
                clientbound::play::BLOCK_UPDATE.0,
                &encode_block_update_host(BlockPos::new(8, by, 10), stone),
            );
        }
        for by in 64..=67 {
            h.send_outbound(
                clientbound::play::BLOCK_UPDATE.0,
                &encode_block_update_host(BlockPos::new(8, by, 9), ladder_north),
            );
        }
        h.send_outbound(
            clientbound::play::BLOCK_UPDATE.0,
            &encode_block_update_host(BlockPos::new(8, 68, 9), trapdoor_north_open),
        );
        h.ack_all_pings();

        let x = 8.5_f64;
        let mut y = 64.0_f64;
        let mut z = 8.5_f64;
        let mut vz = 0.0_f64;
        let mut all_fx = Vec::new();
        let climb_dy = (0.2_f64 - 0.08_f64) * (0.98_f32 as f64); // 0.1176 vanilla climb speed

        // Phase A: Walk forward (+Z) from z=8.5 until colliding cleanly against the ladder wall face
        h.send_input(true, false, false);
        let max_z = 9.8125_f64 - 0.3_f64;
        for tick in 0..8 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            vz += 0.1_f64 * 0.98_f32 as f64;
            if z >= 9.0 {
                // Inside ladder block: vanilla `handleOnClimbable` clamps horizontal velocity to 0.15
                vz = vz.min(0.15_f32 as f64);
            }
            let next_z = z + vz;
            if next_z >= max_z {
                z = max_z;
                vz = 0.0;
            } else {
                z = next_z;
                vz *= 0.6_f32 as f64 * 0.91_f32 as f64;
            }
            let (_, fx) = if tick == 0 {
                h.send_pos_rot(x, y, z, 0.0, 0.0, true)
            } else {
                h.send_pos_ground(x, y, z, true)
            };
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            if (z - max_z).abs() < 1e-9 {
                break;
            }
        }
        assert!(
            (z - max_z).abs() < 1e-9,
            "Player must have walked cleanly up to the ladder face (z={z})"
        );

        // Phase B: Climb UP continuously for 20 consecutive ticks at vanilla +0.1176/tick
        // (regression test: previously every 2nd tick wiped last_was_climbing and flagged Simulation!)
        h.send_input(true, true, false);
        for _ in 0..20 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            y += climb_dy;
            let (_, fx) = h.send_pos_ground(x, y, z, false);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
        }

        // Phase C: Pause mid-ladder holding Sneak (silent CLIENT_TICK_END ticks + head rotation + heartbeat)
        let ver_in = h.inbound_wire_version();
        let sneak_pkt = SPlayerInput {
            input: (1 << 5) as i8, // SNEAK
        };
        let _ = h.send_inbound_raw(serverbound::play::PLAYER_INPUT.0, &enc(&sneak_pkt, ver_in));
        for _ in 0..8 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            let (_, fx) = h.send_tick_end();
            all_fx.extend(fx);
        }
        // Look around while sneaking on the ladder (`MOVE_PLAYER_ROT`)
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.checks.timer.reset_for_teleport();
        }
        let rot_pkt = SPlayerRotation {
            yaw: 25.0,
            pitch: -15.0,
            ground: false,
            horizontal_collision: false,
        };
        let (_, fx_rot) =
            h.send_inbound_raw(serverbound::play::MOVE_PLAYER_ROT.0, &enc(&rot_pkt, ver_in));
        all_fx.extend(fx_rot);
        let _ = h.send_tick_end();
        // Heartbeat position packet at the exact same position while sneaking on the ladder
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.checks.timer.reset_for_teleport();
        }
        let (_, fx_hb) = h.send_pos_ground(x, y, z, false);
        all_fx.extend(fx_hb);
        let _ = h.send_tick_end();

        // Phase D: Release Sneak, face the +Z ladder again (yaw=0), and resume climbing UP
        // through the open oak trapdoor at y = 68!
        h.send_input(true, true, false);
        let mut phase_d_tick = 0_usize;
        while y < 68.55 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            y += climb_dy;
            let (_, fx) = if phase_d_tick == 0 {
                h.send_pos_rot(x, y, z, 0.0, 0.0, false)
            } else {
                h.send_pos_ground(x, y, z, false)
            };
            phase_d_tick += 1;
            all_fx.extend(fx);
            let _ = h.send_tick_end();
        }
        assert!(
            y >= 68.55,
            "Player must have climbed cleanly through open trapdoor above ladder (y={y})"
        );

        // Phase E: Release keys and slide DOWN the ladder at vanilla terminal descent (-0.15/tick)
        h.send_input(false, false, false);
        let mut vy = climb_dy;
        for _ in 0..14 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            let step_y = vy.max(-(0.15_f32 as f64));
            y += step_y;
            let (_, fx) = h.send_pos_ground(x, y, z, false);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vy = (step_y - 0.08_f64) * (0.98_f32 as f64);
        }

        assert_eq!(
            h.rt.datastore.total_count(),
            0,
            "Legit ladder + open-trapdoor climbing must have 0 flags on {ver:?}, logs={:?}, fx={all_fx:?}",
            h.rt.datastore.recent_logs(1, 20).0
        );
        assert!(
            !all_fx.iter().any(|e| matches!(
                e,
                SideEffect::BroadcastAlert { .. }
                    | SideEffect::WarnPlayer { .. }
                    | SideEffect::Kick { .. }
                    | SideEffect::Ban { .. }
                    | SideEffect::SendRawPacket { packet_id: 74, .. }
            )),
            "Legit ladder climbing must never alert, setback, or punish on {ver:?}: {all_fx:?}"
        );

        // Phase F (Negative test): FastClimb cheat (+0.35/tick) on the same ladder MUST still flag!
        h.send_input(true, true, false);
        let mut saw_sim_alert = false;
        let mut saw_setback = false;
        for _ in 0..8 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            y += 0.35;
            let (_, fx) = h.send_pos_ground(x, y, z, false);
            let _ = h.send_tick_end();
            for e in fx {
                match e {
                    SideEffect::BroadcastAlert { ref message, .. }
                        if message.contains("Simulation") =>
                    {
                        saw_sim_alert = true;
                    }
                    SideEffect::SendRawPacket { packet_id: 74, .. } => {
                        saw_setback = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(
            saw_sim_alert && saw_setback,
            "FastClimb cheat (+0.35/tick) on ladder must STILL trigger Simulation alert + setback on {ver:?}"
        );
    }
}

// ============================================================================
// TEST 13: LEGIT Run -> Stand Still Repeatedly (with PumpkinMC MC-69459
//          delayed UPDATE_ATTRIBUTES & SET_ENTITY_DATA, silent CLIENT_TICK_END,
//          20-tick heartbeats, braking into <0.0002 skipped tick, mouse turns,
//          ledge step-off after ROT, and sprint-jump after pause) = 0 false flags!
// ============================================================================
#[test]
fn legit_run_then_stand_still_repeatedly_zero_false_flags() {
    for (ver, order) in [
        (V2641, ViaOrder::Native),
        (V12111, ViaOrder::GrimBeforeVia),
        (V12111, ViaOrder::ViaBeforeGrim),
        (V1214, ViaOrder::GrimBeforeVia),
    ] {
        let mut h = SessionHarness::new(
            &format!("legit_run_stop_{ver:?}_{order:?}"),
            "RunStopBot",
            ver,
            order,
            true,
            None,
            |_| {},
        );
        let out_ver = h.outbound_wire_version();
        let in_ver = h.inbound_wire_version();
        // Load extra chunks along +Z so multi-cycle sprinting stays on solid loaded stone floor
        for cz in 1..=3 {
            let chunk = encode_flat_chunk_packet(0, cz, None, out_ver);
            h.send_outbound(clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0, &chunk);
        }
        h.ack_all_pings();

        let x = 8.5_f64;
        let mut y = 64.0_f64;
        let mut z = 8.5_f64;
        let mut vz = 0.0_f64;
        let mut all_fx = Vec::new();
        let ground_fric = 0.6_f32 as f64 * 0.91_f32 as f64; // 0.546

        // 5 cycles of sprint -> stop -> decelerate -> stand still (1, 5, 19, 25, 45 idle ticks)
        // interleaved with realistic PumpkinMC outbound SET_ENTITY_DATA + UPDATE_ATTRIBUTES
        let idle_counts = [1_usize, 5, 19, 25, 45];
        for (cycle, &idle_ticks) in idle_counts.iter().enumerate() {
            // Start sprinting!
            h.set_sprinting(true);
            h.send_input(true, false, true);
            // Server emits SET_ENTITY_DATA(sprinting=true) + UPDATE_ATTRIBUTES([minecraft:sprinting])
            h.send_outbound(
                clientbound::play::SET_ENTITY_DATA.0,
                &encode_self_sprinting_metadata(100, true),
            );
            h.send_outbound(
                clientbound::play::UPDATE_ATTRIBUTES.0,
                &encode_movement_speed_attr(100, true, out_ver),
            );
            if cycle % 2 == 0 {
                // Low-ping case: client acks before moving
                h.ack_all_pings();
            }

            for tick in 0..8 {
                if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                    gp.checks.timer.reset_for_teleport();
                }
                if cycle % 2 == 1 && tick == 2 {
                    // Delayed-RTT case: ack arrives mid-sprint
                    h.ack_all_pings();
                }
                vz += (0.1_f64 * 1.3_f64) * 0.98_f32 as f64;
                z += vz;
                let (_, fx) = h.send_pos_ground(x, y, z, true);
                all_fx.extend(fx);
                let _ = h.send_tick_end();
                vz *= ground_fric;
            }

            // Stop sprinting and release keys!
            h.set_sprinting(false);
            h.send_input(false, false, false);
            h.send_outbound(
                clientbound::play::SET_ENTITY_DATA.0,
                &encode_self_sprinting_metadata(100, false),
            );
            h.send_outbound(
                clientbound::play::UPDATE_ATTRIBUTES.0,
                &encode_movement_speed_attr(100, false, out_ver),
            );

            if cycle == 2 {
                // Cycle 2: Brake with S so velocity cancels to < 0.0002 -> client skips position packet!
                // First decelerate 2 ticks until vz ~ 0.083, then tap S to cancel into skipped tick.
                for _ in 0..2 {
                    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                        gp.checks.timer.reset_for_teleport();
                    }
                    z += vz;
                    let (_, fx) = h.send_pos_ground(x, y, z, true);
                    all_fx.extend(fx);
                    let _ = h.send_tick_end();
                    vz *= ground_fric;
                }
                h.ack_all_pings();
                // Client taps backward (S) so net delta is <= 0.0002 -> sends ONLY CLIENT_TICK_END!
                let back_pkt = SPlayerInput {
                    input: (1 << 1) as i8, // BACKWARD
                };
                let _ =
                    h.send_inbound_raw(serverbound::play::PLAYER_INPUT.0, &enc(&back_pkt, in_ver));
                if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                    gp.checks.timer.reset_for_teleport();
                }
                let (_, fx_skip) = h.send_tick_end();
                all_fx.extend(fx_skip);
                vz = 0.0;
                h.send_input(false, false, false);
            } else {
                // Normal vanilla deceleration to rest
                while vz.abs() >= 0.003 {
                    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                        gp.checks.timer.reset_for_teleport();
                    }
                    z += vz;
                    let (_, fx) = h.send_pos_ground(x, y, z, true);
                    all_fx.extend(fx);
                    let _ = h.send_tick_end();
                    vz *= ground_fric;
                }
                vz = 0.0;
                h.ack_all_pings();
            }

            // Stand completely still for `idle_ticks` (1.21.2+ sends ONLY CLIENT_TICK_END,
            // with a MOVE_PLAYER_POS heartbeat every 20 ticks, plus an occasional head rotation).
            for idle in 1..=idle_ticks {
                if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                    gp.checks.timer.reset_for_teleport();
                }
                if idle % 20 == 0 {
                    let (_, fx_hb) = h.send_pos_ground(x, y, z, true);
                    all_fx.extend(fx_hb);
                } else if idle == 7 {
                    let rot_pkt = SPlayerRotation {
                        yaw: 0.0,
                        pitch: 5.0 + (cycle as f32) * 3.0,
                        ground: true,
                        horizontal_collision: false,
                    };
                    let (_, fx_rot) = h.send_inbound_raw(
                        serverbound::play::MOVE_PLAYER_ROT.0,
                        &enc(&rot_pkt, in_ver),
                    );
                    all_fx.extend(fx_rot);
                } else if idle == 13 {
                    let gnd_pkt = SSetPlayerGround {
                        on_ground: true,
                        horizontal_collision: false,
                    };
                    let (_, fx_g) = h.send_inbound_raw(
                        serverbound::play::MOVE_PLAYER_STATUS_ONLY.0,
                        &enc(&gnd_pkt, in_ver),
                    );
                    all_fx.extend(fx_g);
                }
                let (_, fx_te) = h.send_tick_end();
                all_fx.extend(fx_te);
            }
        }

        // MC-69459 exact race test: player starts sprinting (tick 0 at 0.13 speed so
        // `last_sprinting == true`), then delayed UPDATE_ATTRIBUTES([]) from the prior stop
        // arrives mid-sprint, dropping client speed to 0.10 despite is_sprinting=true!
        h.set_sprinting(true);
        h.send_input(true, false, true);
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.checks.timer.reset_for_teleport();
        }
        vz += (0.1_f64 * 1.3_f64) * 0.98_f32 as f64;
        z += vz;
        let (_, fx_sp0) = h.send_pos_ground(x, y, z, true);
        all_fx.extend(fx_sp0);
        let _ = h.send_tick_end();
        vz *= ground_fric;
        // Delayed UPDATE_ATTRIBUTES([]) (no sprinting modifier) arrives mid-sprint!
        h.send_outbound(
            clientbound::play::UPDATE_ATTRIBUTES.0,
            &encode_movement_speed_attr(100, false, out_ver),
        );
        h.ack_all_pings();
        for _ in 0..5 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            // Client moves at non-sprinting 0.10 speed because MC-69459 wiped its sprinting modifier!
            vz += 0.1_f64 * 0.98_f32 as f64;
            z += vz;
            let (_, fx) = h.send_pos_ground(x, y, z, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= ground_fric;
        }
        // Cleanly stop again
        h.set_sprinting(false);
        h.send_input(false, false, false);
        while vz.abs() >= 0.003 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            z += vz;
            let (_, fx) = h.send_pos_ground(x, y, z, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= ground_fric;
        }

        // Rotate mouse while standing still (`MOVE_PLAYER_ROT`), then immediately sprint-jump!
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.checks.timer.reset_for_teleport();
        }
        let rot_pkt = SPlayerRotation {
            yaw: 0.0,
            pitch: 0.0,
            ground: true,
            horizontal_collision: false,
        };
        let (_, fx_r) =
            h.send_inbound_raw(serverbound::play::MOVE_PLAYER_ROT.0, &enc(&rot_pkt, in_ver));
        all_fx.extend(fx_r);
        let _ = h.send_tick_end();

        // Sprint-jump right out of a 0.03/ROT tick (`add_jumps` inside `add_zero_point_three_possibilities`!)
        h.set_sprinting(true);
        h.send_input(true, true, true);
        let mut vy = 0.42_f32 as f64;
        // Vanilla sprint-jump adds +0.2f in facing direction (+Z for yaw=0) + 0.13f*0.98f ground accel
        vz = (0.2_f32 as f64) + (0.13_f32 as f64) * (0.98_f32 as f64);
        for tick in 0..14 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            if tick > 0 {
                // Air sprint accel: 0.025999999 * 0.98
                vz += (0.025_999_999_f32 as f64) * (0.98_f32 as f64);
            }
            z += vz;
            let next_y = y + vy;
            let landed = next_y <= 64.0;
            y = if landed { 64.0 } else { next_y };
            let (_, fx) = h.send_pos_ground(x, y, z, landed);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            if tick == 0 {
                h.send_input(true, false, true);
                vz *= ground_fric; // tick 0 started on ground -> ground friction
            } else {
                vz *= 0.91_f32 as f64;
            }
            if landed {
                break;
            }
            vy = (vy - 0.08_f64) * (0.98_f32 as f64);
            if vy.abs() < 0.003 {
                vy = 0.0;
            }
        }

        assert_eq!(
            h.rt.datastore.total_count(),
            0,
            "Legit repeated run->stand still + MC-69459 must have 0 flags on {ver:?} ({order:?}), logs={:?}, fx={all_fx:?}",
            h.rt.datastore.recent_logs(1, 20).0
        );
        assert!(
            !all_fx.iter().any(|e| matches!(
                e,
                SideEffect::BroadcastAlert { .. }
                    | SideEffect::WarnPlayer { .. }
                    | SideEffect::Kick { .. }
                    | SideEffect::Ban { .. }
                    | SideEffect::SendRawPacket { packet_id: 74, .. }
            )),
            "Legit repeated run->stand still must never alert, setback, or punish on {ver:?} ({order:?}): {all_fx:?}"
        );
    }
}

// ============================================================================
// TEST 14: Real-time 20 TPS paced run -> stand still -> run cycle verifying
//          Timer / TimerLimit / TickTimer / NegativeTimer stay 100% flag-free
//          across standalone CLIENT_TICK_END idle windows!
// ============================================================================
#[test]
fn legit_realtime_run_and_stand_still_timer_stability() {
    let mut h = SessionHarness::new(
        "legit_rt_run_stop",
        "RtRunStop",
        V2641,
        ViaOrder::Native,
        true,
        None,
        |_| {},
    );
    let c01 = encode_flat_chunk_packet(0, 1, None, V2641);
    h.send_outbound(clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0, &c01);
    h.ack_all_pings();
    let x = 8.5_f64;
    let y = 64.0_f64;
    let mut z = 8.5_f64;
    let mut vz = 0.0_f64;
    let ground_fric = 0.6_f32 as f64 * 0.91_f32 as f64;
    let mut all_fx = Vec::new();

    for _cycle in 0..2 {
        // Sprint 6 ticks at real 20 TPS
        h.set_sprinting(true);
        h.send_input(true, false, true);
        for _ in 0..6 {
            SessionHarness::sleep_tick();
            vz += (0.1_f64 * 1.3_f64) * 0.98_f32 as f64;
            z += vz;
            let (_, fx) = h.send_pos_ground(x, y, z, true);
            all_fx.extend(fx);
            let (_, fx_te) = h.send_tick_end();
            all_fx.extend(fx_te);
            vz *= ground_fric;
        }
        // Stop & decelerate to rest
        h.set_sprinting(false);
        h.send_input(false, false, false);
        while vz.abs() >= 0.003 {
            SessionHarness::sleep_tick();
            z += vz;
            let (_, fx) = h.send_pos_ground(x, y, z, true);
            all_fx.extend(fx);
            let (_, fx_te) = h.send_tick_end();
            all_fx.extend(fx_te);
            vz *= ground_fric;
        }
        vz = 0.0;
        // Stand completely still for 22 ticks (19 silent CLIENT_TICK_END + 1 heartbeat + 2 silent)
        for idle in 1..=22 {
            SessionHarness::sleep_tick();
            if idle == 20 {
                let (_, fx_hb) = h.send_pos_ground(x, y, z, true);
                all_fx.extend(fx_hb);
            }
            let (_, fx_te) = h.send_tick_end();
            all_fx.extend(fx_te);
        }
    }

    assert_eq!(
        h.rt.datastore.total_count(),
        0,
        "Real-time run->stand still->run must have 0 flags, logs={:?}, fx={all_fx:?}",
        h.rt.datastore.recent_logs(1, 20).0
    );
}

/// Find the client-version entity type ID that maps to `host_entity_type_id` via `o2n` hops.
fn client_entity_type_id(wire_ver: JavaMinecraftVersion, host_entity_type_id: i32) -> i32 {
    if wire_ver >= JavaMinecraftVersion::V_26_4 {
        return host_entity_type_id;
    }
    for raw in 0..256 {
        if remap_entity_type_to_host(wire_ver, raw) == host_entity_type_id {
            return raw;
        }
    }
    host_entity_type_id
}

/// Encode a version-accurate `ADD_ENTITY` packet for `wire_ver` (`1.21.4`..=`26.4.1`).
fn encode_add_entity_versioned(
    entity_id: i32,
    host_type_id: i32,
    x: f64,
    y: f64,
    z: f64,
    wire_ver: JavaMinecraftVersion,
) -> Vec<u8> {
    let type_id = client_entity_type_id(wire_ver, host_type_id);
    let mut buf = Vec::new();
    assert!(buf.write_var_int(&VarInt(entity_id)).is_ok());
    assert!(buf.write_uuid(&Uuid::from_u128(entity_id as u128)).is_ok());
    assert!(buf.write_var_int(&VarInt(type_id)).is_ok());
    assert!(buf.write_f64_be(x).is_ok());
    assert!(buf.write_f64_be(y).is_ok());
    assert!(buf.write_f64_be(z).is_ok());
    if wire_ver >= JavaMinecraftVersion::V_1_21_9 {
        assert!(buf.write_u8(0).is_ok()); // LpVector3d zero
        assert!(buf.write_u8(0).is_ok()); // pitch
        assert!(buf.write_u8(0).is_ok()); // yaw
        assert!(buf.write_u8(0).is_ok()); // head_yaw
        assert!(buf.write_var_int(&VarInt(0)).is_ok()); // data
    } else {
        assert!(buf.write_u8(0).is_ok()); // pitch
        assert!(buf.write_u8(0).is_ok()); // yaw
        assert!(buf.write_u8(0).is_ok()); // head_yaw
        assert!(buf.write_var_int(&VarInt(0)).is_ok()); // data
        assert!(buf.write_i16_be(0).is_ok()); // vx
        assert!(buf.write_i16_be(0).is_ok()); // vy
        assert!(buf.write_i16_be(0).is_ok()); // vz
    }
    buf
}

/// Encode a version-accurate `MOVE_ENTITY_POS` packet for `wire_ver` (`1.21.4`..=`26.4.1`).
fn encode_move_entity_pos_versioned(
    entity_id: i32,
    dx: f64,
    dy: f64,
    dz: f64,
    on_ground: bool,
    wire_ver: JavaMinecraftVersion,
) -> Vec<u8> {
    let qx = (dx * 4096.0).round() as i16;
    let qy = (dy * 4096.0).round() as i16;
    let qz = (dz * 4096.0).round() as i16;
    let mut buf = Vec::new();
    assert!(buf.write_var_int(&VarInt(entity_id)).is_ok());
    if wire_ver >= JavaMinecraftVersion::V_26_3 {
        // props: on_ground bit (1) | (steps=0 << 1) -> direct linear delta
        assert!(buf.write_var_int(&VarInt(i32::from(on_ground))).is_ok());
        assert!(buf.write_i16_be(qx).is_ok());
        assert!(buf.write_i16_be(qy).is_ok());
        assert!(buf.write_i16_be(qz).is_ok());
    } else {
        assert!(buf.write_i16_be(qx).is_ok());
        assert!(buf.write_i16_be(qy).is_ok());
        assert!(buf.write_i16_be(qz).is_ok());
        assert!(buf.write_bool(on_ground).is_ok());
    }
    buf
}

/// Encode `SET_ENTITY_DATA` with `health` (index 9, FLOAT) and/or Slime `size` (index 18 on 26.2+, 16 on <=26.1, INT).
fn encode_mob_metadata_versioned(
    entity_id: i32,
    health: Option<f32>,
    slime_size: Option<i32>,
    wire_ver: JavaMinecraftVersion,
) -> Vec<u8> {
    use pumpkin_data::meta_data_type::MetaDataType;
    let mut buf = Vec::new();
    assert!(buf.write_var_int(&VarInt(entity_id)).is_ok());
    if let Some(hp) = health {
        assert!(buf.write_u8(9).is_ok());
        assert!(buf.write_var_int(&VarInt(MetaDataType::FLOAT.id)).is_ok());
        assert!(buf.write_f32_be(hp).is_ok());
    }
    if let Some(sz) = slime_size {
        let size_idx = if wire_ver >= JavaMinecraftVersion::V_26_2 { 18 } else { 16 };
        assert!(buf.write_u8(size_idx).is_ok());
        assert!(buf.write_var_int(&VarInt(MetaDataType::INT.id)).is_ok());
        assert!(buf.write_var_int(&VarInt(sz)).is_ok());
    }
    assert!(buf.write_u8(0xFF).is_ok());
    buf
}

/// Send a version-accurate attack (`SAttack` on 26.1+, `SInteract(1)` on <=1.21.11) + mainhand `SWING`/`PUNCH`.
fn send_attack_and_swing(h: &mut SessionHarness, target_id: i32) -> (bool, Vec<SideEffect>) {
    let in_ver = h.inbound_wire_version();
    let (c1, mut fx) = if in_ver >= JavaMinecraftVersion::V_26_1 {
        let atk = SAttack {
            entity_id: VarInt(target_id),
        };
        h.send_inbound_raw(serverbound::play::ATTACK.0, &enc(&atk, in_ver))
    } else {
        let atk = SInteract {
            entity_id: VarInt(target_id),
            r#type: VarInt(1),
            target_position: None,
            hand: None,
            sneaking: false,
        };
        h.send_inbound_raw(serverbound::play::INTERACT.0, &enc(&atk, in_ver))
    };
    let swing = SSwingArm { hand: VarInt(0) };
    let (c2, fx2) = h.send_inbound_raw(serverbound::play::SWING.0, &enc(&swing, in_ver));
    fx.extend(fx2);
    (c1 || c2, fx)
}

// ============================================================================
// TEST 15: LEGIT Jump-Crit & Sprint-Jump Attacking Mobs (Zombie, Knocked-Back
//          Moving Mob at High Ping, Large Slime size=4, Dying Mob health=0,
//          and Stationary/Apex Hit + Standalone CLIENT_TICK_END) = 0 false flags!
// ============================================================================
#[test]
fn legit_jump_attack_mobs_zero_false_flags() {
    for (ver, order) in [
        (V2641, ViaOrder::Native),
        (V12111, ViaOrder::GrimBeforeVia),
        (V12111, ViaOrder::ViaBeforeGrim),
        (V1214, ViaOrder::GrimBeforeVia),
    ] {
        let mut h = SessionHarness::new(
            &format!("legit_jump_atk_{ver:?}_{order:?}"),
            "JumpCritBot",
            ver,
            order,
            true,
            None,
            |_| {},
        );
        let out_ver = h.outbound_wire_version();
        let in_ver = h.inbound_wire_version();
        for cz in 1..=2 {
            let chunk = encode_flat_chunk_packet(0, cz, None, out_ver);
            h.send_outbound(clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0, &chunk);
        }
        h.ack_all_pings();

        let x = 8.5_f64;
        let mut y = 64.0_f64;
        let mut z = 8.5_f64;
        let mut vz = 0.0_f64;
        let ground_fric = 0.6_f32 as f64 * 0.91_f32 as f64;
        let air_fric = 0.91_f32 as f64;
        let mut all_fx = Vec::new();

        // --- Scenario A: Legit forward jump-crit on a Zombie (NOT sprinting, NO client slow!) ---
        let zombie_id = 301;
        let zombie_z = 11.4_f64;
        h.send_outbound(
            clientbound::play::ADD_ENTITY.0,
            &encode_add_entity_versioned(
                zombie_id,
                i32::from(EntityType::ZOMBIE.id),
                8.5,
                64.0,
                zombie_z,
                out_ver,
            ),
        );
        h.ack_all_pings();

        // Walk forward 2 ticks on ground
        h.send_input(true, false, false);
        for _ in 0..2 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            vz += 0.1_f64 * (0.98_f32 as f64);
            z += vz;
            let (_, fx) = h.send_pos_ground(x, y, z, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= ground_fric;
        }

        // Jump up and hit the Zombie while falling (classic Minecraft jump-crit!)
        h.send_input(true, true, false);
        let mut vy = 0.42_f32 as f64;
        let mut did_crit = false;
        for tick in 0..14 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            if tick == 0 {
                vz += 0.1_f64 * (0.98_f32 as f64);
            } else {
                vz += (0.02_f32 as f64) * (0.98_f32 as f64);
            }
            let prev_y = y;
            let prev_z = z;
            z += vz;
            let next_y = y + vy;
            let landed = next_y <= 64.0;
            y = if landed { 64.0 } else { next_y };

            // Tick 6: player is falling (vy < 0) and ~1.6 blocks from Zombie -> jump-crit hit!
            let pitch = if tick == 6 && !did_crit {
                did_crit = true;
                let eye_y = prev_y + (1.62_f32 as f64);
                let aim_pitch = (eye_y - 65.1).atan2(zombie_z - prev_z).to_degrees() as f32;
                let (c, fx_atk) = send_attack_and_swing(&mut h, zombie_id);
                assert!(!c, "Legit jump-crit attack must not be cancelled on {ver:?} ({order:?})");
                all_fx.extend(fx_atk);
                aim_pitch
            } else {
                5.0 + (tick as f32) * 0.5
            };

            let (_, fx) = h.send_pos_rot(x, y, z, 0.0, pitch, landed);
            all_fx.extend(fx);
            let _ = h.send_tick_end();

            if tick == 0 {
                h.send_input(true, false, false);
                vz *= ground_fric;
            } else {
                vz *= air_fric;
            }
            if landed {
                break;
            }
            vy = (vy - 0.08_f64) * (0.98_f32 as f64);
            if vy.abs() < 0.003 {
                vy = 0.0;
            }
        }
        assert!(did_crit);
        // Stop cleanly
        h.send_input(false, false, false);
        while vz.abs() >= 0.003 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            z += vz;
            let (_, fx) = h.send_pos_ground(x, y, z, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= ground_fric;
        }

        // --- Scenario B: Sprint-jump hit on Zombie + delayed-RTT sideways knockback ---
        let zombie2_id = 304;
        let zombie2_z = z + 2.4;
        h.send_outbound(
            clientbound::play::ADD_ENTITY.0,
            &encode_add_entity_versioned(
                zombie2_id,
                i32::from(EntityType::ZOMBIE.id),
                x,
                64.0,
                zombie2_z,
                out_ver,
            ),
        );
        h.ack_all_pings();

        // Sprint-jump toward Zombie 304
        h.set_sprinting(true);
        h.send_input(true, true, true);
        let mut vy2 = 0.42_f32 as f64;
        vz = (0.2_f32 as f64) + (0.13_f32 as f64) * (0.98_f32 as f64);
        let mut knocked_back = false;
        let mut hit_delayed_old_pos = false;
        for tick in 0..14 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            if tick > 0 {
                vz += (0.025_999_999_f32 as f64) * (0.98_f32 as f64);
            }
            let prev_y = y;
            let prev_z = z;
            z += vz;
            let next_y = y + vy2;
            let landed = next_y <= 64.0;
            y = if landed { 64.0 } else { next_y };

            let mut pitch = 10.0 + (tick as f32) * 0.5;
            if tick == 1 && !knocked_back {
                knocked_back = true;
                // Sprint-hit Zombie in mid-air (vanilla client does NOT slow down on living mobs!)
                let eye_y = prev_y + (1.62_f32 as f64);
                pitch = (eye_y - 65.0).atan2(zombie2_z - prev_z).to_degrees() as f32;
                let (c, fx_atk) = send_attack_and_swing(&mut h, zombie2_id);
                assert!(!c, "Legit sprint-jump hit on Zombie must not be cancelled");
                all_fx.extend(fx_atk);
                // Server knocks Zombie sideways by dx = +1.2 (disjoint X box!) WITHOUT client ACKing ping yet!
                h.send_outbound(
                    clientbound::play::MOVE_ENTITY_POS.0,
                    &encode_move_entity_pos_versioned(zombie2_id, 1.2, 0.0, 0.0, true, out_ver),
                );
                assert!(
                    !h.pending_pings.is_empty(),
                    "MOVE_ENTITY_POS must emit a post-move confirmation ping when caught up"
                );
            } else if tick == 5 && !hit_delayed_old_pos {
                hit_delayed_old_pos = true;
                // 4 ticks later (200ms RTT, ping STILL un-ACKed!), client still sees Zombie at old X=8.5
                // and attacks straight ahead (yaw=0 -> ray at X=8.5, completely outside new X=[9.4..10.0])!
                let eye_y = prev_y + (1.62_f32 as f64);
                pitch = (eye_y - 65.0).atan2((zombie2_z - prev_z).max(0.5)).to_degrees() as f32;
                let (c, fx_atk) = send_attack_and_swing(&mut h, zombie2_id);
                assert!(!c, "Delayed-RTT hit at pre-knockback mob pos must not be cancelled");
                all_fx.extend(fx_atk);
            }

            let (_, fx) = h.send_pos_rot(x, y, z, 0.0, pitch, landed);
            all_fx.extend(fx);
            let _ = h.send_tick_end();

            if tick == 0 {
                h.send_input(true, false, true);
                vz *= ground_fric;
            } else {
                vz *= air_fric;
            }
            if landed {
                break;
            }
            vy2 = (vy2 - 0.08_f64) * (0.98_f32 as f64);
            if vy2.abs() < 0.003 {
                vy2 = 0.0;
            }
        }
        assert!(knocked_back && hit_delayed_old_pos);
        h.ack_all_pings();
        h.set_sprinting(false);
        h.send_input(false, false, false);
        while vz.abs() >= 0.003 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            z += vz;
            let (_, fx) = h.send_pos_ground(x, y, z, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= ground_fric;
        }

        // --- Scenario C: Large Slime (size = 4, hitbox 2.08 x 2.08) hit on outer edge ---
        let slime_id = 302;
        let slime_z = z + 2.2;
        h.send_outbound(
            clientbound::play::ADD_ENTITY.0,
            &encode_add_entity_versioned(
                slime_id,
                i32::from(EntityType::SLIME.id),
                x + 0.9, // center at +0.9X -> default size=1 box [x+0.64..x+1.16] misses ray at X=x!
                64.0,
                slime_z,
                out_ver,
            ),
        );
        h.send_outbound(
            clientbound::play::SET_ENTITY_DATA.0,
            &encode_mob_metadata_versioned(slime_id, None, Some(4), out_ver),
        );
        h.ack_all_pings();
        // Verify size=4 scaled hitbox encompasses X=x (width=2.08 => [x-0.14..x+1.94])
        {
            let gp = h.rt.players.get(&h.uuid);
            let slime = gp.and_then(|p| p.entities.entity_map.get(&slime_id));
            assert!(
                slime.is_some_and(|e| e.size == 4 && e.possible_collision_boxes().min_x < x),
                "Slime size=4 metadata must scale hitbox on {ver:?} ({order:?})"
            );
        }
        // Jump straight up and hit the edge of the large Slime at yaw=0
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.checks.timer.reset_for_teleport();
        }
        h.send_input(false, true, false);
        let (c_slime, fx_slime_atk) = send_attack_and_swing(&mut h, slime_id);
        assert!(!c_slime, "Large Slime edge hit must not be cancelled");
        all_fx.extend(fx_slime_atk);
        let mut vy3 = 0.42_f32 as f64;
        for tick in 0..14 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            let next_y = y + vy3;
            let landed = next_y <= 64.0;
            y = if landed { 64.0 } else { next_y };
            let (_, fx) = h.send_pos_rot(x, y, z, 0.0, 20.0 + (tick as f32) * 0.3, landed);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            if tick == 0 {
                h.send_input(false, false, false);
            }
            if landed {
                break;
            }
            vy3 = (vy3 - 0.08_f64) * (0.98_f32 as f64);
            if vy3.abs() < 0.003 {
                vy3 = 0.0;
            }
        }

        // --- Scenario D: Dying Zombie (SET_ENTITY_DATA health=0.0) never flags Hitboxes/Reach ---
        h.send_outbound(
            clientbound::play::SET_ENTITY_DATA.0,
            &encode_mob_metadata_versioned(zombie_id, Some(0.0), None, out_ver),
        );
        h.ack_all_pings();
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.checks.timer.reset_for_teleport();
        }
        let (_, fx_dead) = send_attack_and_swing(&mut h, zombie_id);
        all_fx.extend(fx_dead);
        let rot_away = SPlayerRotation {
            yaw: 180.0,
            pitch: 0.0,
            ground: true,
            horizontal_collision: false,
        };
        let (_, fx_rot1) =
            h.send_inbound_raw(serverbound::play::MOVE_PLAYER_ROT.0, &enc(&rot_away, in_ver));
        all_fx.extend(fx_rot1);
        let _ = h.send_tick_end();

        // --- Scenario E: Stationary/apex attack drained on standalone CLIENT_TICK_END before turning away ---
        let zombie3_id = 303;
        h.send_outbound(
            clientbound::play::ADD_ENTITY.0,
            &encode_add_entity_versioned(
                zombie3_id,
                i32::from(EntityType::ZOMBIE.id),
                x,
                64.0,
                z + 1.8,
                out_ver,
            ),
        );
        h.ack_all_pings();
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.checks.timer.reset_for_teleport();
        }
        // Face Zombie 303 directly
        let rot_face = SPlayerRotation {
            yaw: 0.0,
            pitch: 15.0,
            ground: true,
            horizontal_collision: false,
        };
        let (_, fx_rot2) =
            h.send_inbound_raw(serverbound::play::MOVE_PLAYER_ROT.0, &enc(&rot_face, in_ver));
        all_fx.extend(fx_rot2);
        let _ = h.send_tick_end();
        // Attack + SWING + standalone CLIENT_TICK_END (NO MOVE_PLAYER_* on this tick!)
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.checks.timer.reset_for_teleport();
        }
        let (c_apex, fx_apex) = send_attack_and_swing(&mut h, zombie3_id);
        assert!(!c_apex);
        all_fx.extend(fx_apex);
        let (_, fx_te) = h.send_tick_end();
        all_fx.extend(fx_te);
        // Next tick: turn 180 degrees away -> must NOT flag Hitboxes because attack was already checked!
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.checks.timer.reset_for_teleport();
        }
        let rot_back = SPlayerRotation {
            yaw: 175.0,
            pitch: -5.0,
            ground: true,
            horizontal_collision: false,
        };
        let (_, fx_rot3) =
            h.send_inbound_raw(serverbound::play::MOVE_PLAYER_ROT.0, &enc(&rot_back, in_ver));
        all_fx.extend(fx_rot3);
        let _ = h.send_tick_end();

        assert_eq!(
            h.rt.datastore.total_count(),
            0,
            "Legit jump-crit/sprint-jump/slime/dying/standalone-tick mob combat must have 0 flags on {ver:?} ({order:?}), logs={:?}, fx={all_fx:?}",
            h.rt.datastore.recent_logs(1, 20).0
        );
        assert!(
            !all_fx.iter().any(|e| matches!(
                e,
                SideEffect::BroadcastAlert { .. }
                    | SideEffect::WarnPlayer { .. }
                    | SideEffect::Kick { .. }
                    | SideEffect::Ban { .. }
                    | SideEffect::SendRawPacket { packet_id: 74, .. }
            )),
            "Legit jump-attack mob combat must never alert, setback, or punish on {ver:?} ({order:?}): {all_fx:?}"
        );
    }
}

// ============================================================================
// TEST 16: CHEAT Jump-Reach (6.0 blocks mid-air) & PvP KeepSprint (sprint-hit
//          Player with full cooldown without slowing 0.6x) MUST STILL FLAG!
// ============================================================================
#[test]
fn cheat_jump_reach_and_keepsprint_still_flagged() {
    // Part 1: Jumping 6.0-block Reach on a Zombie must still flag Reach
    {
        let mut h = SessionHarness::new(
            "cheat_jump_reach",
            "JumpReachHacker",
            V2641,
            ViaOrder::Native,
            true,
            None,
            |_| {},
        );
        h.send_outbound(
            clientbound::play::ADD_ENTITY.0,
            &encode_add_entity_versioned(
                400,
                i32::from(EntityType::ZOMBIE.id),
                8.5,
                64.0,
                14.5, // 6.0 blocks ahead
                V2641,
            ),
        );
        h.ack_all_pings();

        let mut saw_reach = false;
        let mut y = 64.0_f64;
        let mut vy = 0.42_f32 as f64;
        h.send_input(false, true, false);
        for tick in 0..4 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            y += vy;
            let (cancelled, fx1) = send_attack_and_swing(&mut h, 400);
            let (_, fx2) = h.send_pos_rot(8.5, y, 8.5, 0.0, 5.0 + (tick as f32), false);
            let _ = h.send_tick_end();
            if cancelled
                || fx1
                    .iter()
                    .chain(&fx2)
                    .any(|e| matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Reach")))
            {
                saw_reach = true;
            }
            if tick == 0 {
                h.send_input(false, false, false);
            }
            vy = (vy - 0.08_f64) * (0.98_f32 as f64);
        }
        assert!(
            saw_reach,
            "Mid-air 6.0-block Reach cheat must STILL be detected"
        );
    }

    // Part 2: PvP KeepSprint cheat (sprint-hit a remote Player with full cooldown
    // without applying 0.6x attack slowdown) must STILL trigger Simulation alert!
    {
        let mut h = SessionHarness::new(
            "cheat_pvp_keepsprint",
            "KeepSprintHacker",
            V2641,
            ViaOrder::Native,
            true,
            None,
            |_| {},
        );
        let c01 = encode_flat_chunk_packet(0, 1, None, V2641);
        h.send_outbound(clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0, &c01);
        h.send_outbound(
            clientbound::play::ADD_ENTITY.0,
            &encode_add_entity_versioned(
                401,
                i32::from(EntityType::PLAYER.id),
                8.5,
                64.0,
                11.8,
                V2641,
            ),
        );
        h.ack_all_pings();

        let x = 8.5_f64;
        let y = 64.0_f64;
        let mut z = 8.5_f64;
        let mut vz = 0.0_f64;
        let ground_fric = 0.6_f32 as f64 * 0.91_f32 as f64;
        h.set_sprinting(true);
        h.send_input(true, false, true);

        // Build full sprint speed over 6 ticks (ensuring attack_cooldown_ticks >= 6 -> progress = 1.0 > 0.9)
        for _ in 0..6 {
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            vz += (0.13_f32 as f64) * (0.98_f32 as f64);
            z += vz;
            let _ = h.send_pos_ground(x, y, z, true);
            let _ = h.send_tick_end();
            vz *= ground_fric;
        }

        // Perform 2 KeepSprint hits (6 ticks apart so attack cooldown refills > 0.9 each time),
        // moving remote Player 401 ahead between hits and refusing to apply 0.6x attack slow!
        let mut fx_all = Vec::new();
        for hit_round in 0..2 {
            if hit_round > 0 {
                // Move target Player 401 forward so it stays ~2.0 blocks ahead without colliding
                h.send_outbound(
                    clientbound::play::MOVE_ENTITY_POS.0,
                    &encode_move_entity_pos_versioned(401, 0.0, 0.0, 2.0, true, V2641),
                );
                h.ack_all_pings();
                for _ in 0..6 {
                    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                        gp.checks.timer.reset_for_teleport();
                    }
                    vz += (0.13_f32 as f64) * (0.98_f32 as f64);
                    z += vz;
                    let _ = h.send_pos_ground(x, y, z, true);
                    let _ = h.send_tick_end();
                    vz *= ground_fric;
                }
            }
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.checks.timer.reset_for_teleport();
            }
            let _ = send_attack_and_swing(&mut h, 401);
            vz += (0.13_f32 as f64) * (0.98_f32 as f64); // KeepSprint: skips `vz *= 0.6`!
            z += vz;
            let (_, fx) = h.send_pos_rot(x, y, z, 0.0, 2.0 + (hit_round as f32), true);
            fx_all.extend(fx);
            let _ = h.send_tick_end();
            vz *= ground_fric;
        }

        let sim_vl = h
            .rt
            .players
            .get(&h.uuid)
            .map_or(0.0, |p| p.checks.prediction.simulation.violations);
        let saw_sim = sim_vl > 0.0
            && (fx_all.iter().any(|e| {
                matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Simulation"))
            }) || h
                .rt
                .datastore
                .recent_logs(1, 10)
                .0
                .iter()
                .any(|r| r.check_name == "Simulation"));
        assert!(
            saw_sim,
            "PvP KeepSprint cheat (sprint-hitting Player without 0.6x slowdown) must STILL flag Simulation (sim_vl={sim_vl}); fx={fx_all:?}, logs={:?}",
            h.rt.datastore.recent_logs(1, 10).0
        );
    }
}

// ============================================================================
// PARITY TEST HELPERS FOR ALL 7 USER-REPORTED FALSE-FLAG SCENARIOS
// ============================================================================

fn send_block_update(h: &mut SessionHarness, x: i32, y: i32, z: i32, state_id: BlockStateId) {
    let mut buf = Vec::new();
    let pos = BlockPos::new(x, y, z);
    let out_ver = h.outbound_wire_version();
    assert!(buf.write_block_pos(&pos, &out_ver).is_ok());
    assert!(buf.write_var_int(&VarInt(i32::from(state_id.as_u16()))).is_ok());
    h.send_outbound(clientbound::play::BLOCK_UPDATE.0, &buf);
}

fn send_set_player_inventory_slot(h: &mut SessionHarness, direct_slot: i32, stack: ItemStack) {
    let mut buf = Vec::new();
    assert!(buf.write_var_int(&VarInt(direct_slot)).is_ok());
    assert!(ItemStackSerializer::from(stack).write_with_version(&mut buf, &V2641).is_ok());
    h.send_outbound(clientbound::play::SET_PLAYER_INVENTORY.0, &buf);
    h.ack_all_pings();
}

fn assert_no_false_flags(h: &SessionHarness, all_fx: &[SideEffect], scenario: &str) {
    let bad_fx: Vec<&SideEffect> = all_fx
        .iter()
        .filter(|e| {
            matches!(
                e,
                SideEffect::BroadcastAlert { .. }
                    | SideEffect::WarnPlayer { .. }
                    | SideEffect::Kick { .. }
                    | SideEffect::Ban { .. }
                    | SideEffect::SendRawPacket { packet_id: 74, .. }
            )
        })
        .collect();
    let logs = h.rt.datastore.recent_logs(1, 20).0;
    assert!(
        bad_fx.is_empty() && logs.is_empty(),
        "Scenario '{scenario}' must produce ZERO false flags/setbacks! bad_fx={bad_fx:?}, logs={logs:?}"
    );
}

fn reset_timer(h: &mut SessionHarness) {
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.checks.timer.reset_for_teleport();
    }
}

// ============================================================================
// PARITY 1: Swimming, 2-deep still water (0 phantom current), Dolphin's Grace
//           (0-indexed effect IDs), shallow-water jump, ROT while floating,
//           and water step-out across 26.4.1 & 1.21.11!
// ============================================================================
#[test]
fn parity_1_swimming_water_still_pool_shallow_jump_dolphins_grace_and_surface() {
    // 1A. Verify 0-indexed StatusEffect IDs match pumpkin_data verbatim!
    assert_eq!(
        grimac_core::collisions::effect_ids::SPEED,
        i32::from(pumpkin_data::effect::StatusEffect::SPEED.id)
    );
    assert_eq!(
        grimac_core::collisions::effect_ids::DOLPHINS_GRACE,
        i32::from(pumpkin_data::effect::StatusEffect::DOLPHINS_GRACE.id)
    );
    assert_eq!(
        grimac_core::collisions::effect_ids::SLOW_FALLING,
        i32::from(pumpkin_data::effect::StatusEffect::SLOW_FALLING.id)
    );
    assert_eq!(
        grimac_core::collisions::effect_ids::LEVITATION,
        i32::from(pumpkin_data::effect::StatusEffect::LEVITATION.id)
    );
    assert_eq!(
        grimac_core::collisions::effect_ids::WEAVING,
        i32::from(pumpkin_data::effect::StatusEffect::WEAVING.id)
    );
    assert_eq!(
        grimac_core::collisions::effect_ids::JUMP_BOOST,
        i32::from(pumpkin_data::effect::StatusEffect::JUMP_BOOST.id)
    );

    // 1B. Verify 2-deep still water pool next to 1-deep ledge produces ZERO phantom current!
    for ver in [V2641, V12111] {
        let order = if ver == V2641 {
            ViaOrder::Native
        } else {
            ViaOrder::GrimBeforeVia
        };
        let mut h = SessionHarness::new(
            &format!("parity_swim_{ver:?}"),
            "SwimmerLegit",
            ver,
            order,
            true,
            None,
            |_| {},
        );
        let water_src = Block::WATER.default_state.id;
        // Carve a 2-deep still water pool at x=6..=10, z=6..=12, y=62..=64 (stone floor at y=61, ledge at x=11, y=64)
        for x in 6..=10 {
            for z in 6..=12 {
                send_block_update(&mut h, x, 61, z, Block::STONE.default_state.id);
                send_block_update(&mut h, x, 62, z, water_src);
                send_block_update(&mut h, x, 63, z, water_src);
                send_block_update(&mut h, x, 64, z, water_src);
            }
        }
        // Adjacent 1-deep water at x=11, y=64 on stone y=63
        for z in 6..=12 {
            send_block_update(&mut h, 11, 63, z, Block::STONE.default_state.id);
            send_block_update(&mut h, 11, 64, z, water_src);
        }
        h.ack_all_pings();

        // Check `get_fluid_flow_versioned` in still 2-deep water next to 1-deep water is ZERO!
        let flow = h
            .rt
            .players
            .get(&h.uuid)
            .map_or(Vec3d::ZERO, |gp| gp.world.get_fluid_flow_versioned(10, 64, 8, ver));
        assert!(
            flow.length_sq() < 1.0E-12,
            "Still 2-deep water next to 1-deep water must have ZERO flow (got {flow:?})"
        );

        // Give Dolphin's Grace (0-indexed ID = 29) via UPDATE_MOB_EFFECT
        let mut eff_buf = Vec::new();
        assert!(eff_buf.write_var_int(&VarInt(100)).is_ok()); // entity_id
        assert!(
            eff_buf
                .write_var_int(&VarInt(i32::from(
                    pumpkin_data::effect::StatusEffect::DOLPHINS_GRACE.id
                )))
                .is_ok()
        );
        assert!(eff_buf.write_var_int(&VarInt(0)).is_ok()); // amp 0
        assert!(eff_buf.write_var_int(&VarInt(200)).is_ok()); // duration
        assert!(eff_buf.write_u8(0).is_ok()); // flags
        h.send_outbound(clientbound::play::UPDATE_MOB_EFFECT.0, &eff_buf);
        h.ack_all_pings();

        // Teleport player into the water pool (y=63.2, eyes submerged at 63.2+1.62=64.82 < 64.888)
        let tp = CPlayerPosition::new(
            VarInt(10),
            Vector3::new(8.5, 63.2, 8.5),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            Vec::new(),
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
        h.ack_all_pings();
        let _ = h.confirm_teleport(10, 8.5, 63.2, 8.5, 0.0, 0.0);
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.setback.post_teleport_grace_ticks = 0;
        }

        let mut all_fx = Vec::new();
        // Rotate camera in water (ROT-only packet must NOT corrupt client_velocity!)
        let rot = SPlayerRotation {
            yaw: 0.0,
            pitch: 5.0,
            ground: false,
            horizontal_collision: false,
        };
        let in_ver = h.inbound_wire_version();
        let (_, fx) = h.send_inbound_raw(serverbound::play::MOVE_PLAYER_ROT.0, &enc(&rot, in_ver));
        all_fx.extend(fx);
        let _ = h.send_tick_end();

        // Sprint-swim horizontally forward (+Z) with Dolphin's Grace (0.96 friction!)
        h.set_sprinting(true);
        h.send_input(true, false, false);
        let mut y = 63.2_f64;
        let mut z = 8.5_f64;
        let mut vy = 0.0_f64;
        let mut vz = 0.0_f64;
        for tick in 0..8 {
            reset_timer(&mut h);
            let accel = 0.02_f32 as f64 * 0.98_f32 as f64;
            vz += accel;
            // Looking pitch=0 => look_y=0; after tick 1 enters Pose::Swimming
            if tick >= 2 {
                vy += (0.0 - vy) * 0.06;
            }
            z += vz;
            y += vy;
            let (_, fx) = if tick == 0 {
                h.send_pos_rot(8.5, y, z, 0.0, 0.0, false)
            } else {
                h.send_pos_ground(8.5, y, z, false)
            };
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= 0.96_f32 as f64; // Dolphin's Grace!
            vy *= 0.8_f32 as f64;
        }

        // Verify pose switched to Swimming AND bounding_box height was immediately updated to 0.6!
        if let Some(gp) = h.rt.players.get(&h.uuid) {
            let bb_h = gp.physics.bounding_box.max_y - gp.physics.bounding_box.min_y;
            assert!(
                (bb_h - 0.6).abs() < 0.05,
                "Swimming pose must immediately update bounding_box height to 0.6 (got {bb_h:.3}, pose={:?})",
                gp.physics.pose
            );
        }

        assert_no_false_flags(&h, &all_fx, &format!("parity_1_swimming_{ver:?}"));
    }

    // 1C. Shallow-water ground jump (`fluidHeight <= 0.4`, `jump_from_ground = 0.42`) must produce 0 flags!
    {
        let mut h = SessionHarness::new("parity_shallow_jump", "ShallowJumper", V2641, ViaOrder::Native, true, None, |_| {});
        // Flowing shallow water (level 6 -> height ~0.222 <= 0.4) at (8, 64, 8)
        let shallow_water = Block::WATER
            .with_property(Block::WATER.default_state.id, Property::Level(6))
            .unwrap_or(Block::WATER.default_state.id);
        // Surround with same level so flow = 0
        for dx in -1..=1 {
            for dz in -1..=1 {
                send_block_update(&mut h, 8 + dx, 64, 8 + dz, shallow_water);
            }
        }
        h.ack_all_pings();

        let mut all_fx = Vec::new();
        // Tick 1: stand on ground in shallow water so `was_touching_water = true, fluid_height <= 0.4`
        reset_timer(&mut h);
        let (_, fx) = h.send_pos_ground(8.5, 64.0, 8.5, true);
        all_fx.extend(fx);
        let _ = h.send_tick_end();

        // Tick 2: press Jump -> vanilla `jump_from_ground` gives `vy = 0.42`!
        reset_timer(&mut h);
        h.send_input(false, true, false);
        let (_, fx) = h.send_pos_ground(8.5, 64.42_f32 as f64, 8.5, false);
        all_fx.extend(fx);
        let _ = h.send_tick_end();

        assert_no_false_flags(&h, &all_fx, "parity_1_shallow_water_jump");
    }
}

// ============================================================================
// PARITY 2: Landing on Hay Bale, Bed (26.4.1 `0.75` & 1.21.11 `0.66` + sneak),
//           Slime Block (bounce + slow walk), Cobweb (enter + exit), and
//           Overhanging Scaffolding (`bottom=true, distance=1` while sneaking)!
// ============================================================================
#[test]
fn parity_2_fall_damage_blocks_bed_hay_slime_honey_cobweb_scaffolding() {
    // 2A. Bed bounce on BOTH 26.4.1 (26.3+ 0.75 restitution) AND 1.21.11 (<26.2 0.66 restitution)
    for ver in [V2641, V12111] {
        let order = if ver == V2641 {
            ViaOrder::Native
        } else {
            ViaOrder::GrimBeforeVia
        };
        let mut h = SessionHarness::new(
            &format!("parity_bed_{ver:?}"),
            "BedBouncer",
            ver,
            order,
            true,
            None,
            |_| {},
        );
        send_block_update(&mut h, 8, 64, 8, Block::RED_BED.default_state.id);
        h.ack_all_pings();

        // Teleport 4 blocks above bed (`y = 68.5625`)
        let tp = CPlayerPosition::new(
            VarInt(20),
            Vector3::new(8.5, 68.5625, 8.5),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            Vec::new(),
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
        h.ack_all_pings();
        let _ = h.confirm_teleport(20, 8.5, 68.5625, 8.5, 0.0, 0.0);
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.setback.post_teleport_grace_ticks = 0;
        }

        let mut all_fx = Vec::new();
        let bed_top = 64.5625_f64;
        let mut y = 68.5625_f64;
        let mut vy = 0.0_f64;
        let drag = 0.98_f32 as f64;
        let mut bounced = false;
        for _ in 0..16 {
            reset_timer(&mut h);
            let next_y = y + vy;
            if next_y <= bed_top && vy < 0.0 {
                let move_y = bed_top - y;
                y = bed_top;
                let (_, fx) = h.send_pos_ground(8.5, y, 8.5, true);
                all_fx.extend(fx);
                let _ = h.send_tick_end();
                // Version-exact vanilla bed bounce velocity!
                let after_bounce = if ver >= JavaMinecraftVersion::V_26_3 {
                    let p = move_y / vy;
                    (p * 0.08 - vy) * (1.0 + p * (drag - 1.0)) * 0.75
                } else {
                    -vy * 0.66
                };
                vy = (after_bounce - 0.08) * drag;
                bounced = true;
            } else {
                y = next_y;
                let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
                all_fx.extend(fx);
                let _ = h.send_tick_end();
                vy = (vy - 0.08) * drag;
            }
            if bounced && vy < 0.0 {
                break;
            }
        }
        assert!(bounced, "Must have completed bed impact and bounce on {ver:?}");
        assert_no_false_flags(&h, &all_fx, &format!("parity_2_bed_bounce_{ver:?}"));
    }

    // 2B. Hay Bale fall landing + Slime Block slow walk + Cobweb entry & EXIT tick
    {
        let mut h = SessionHarness::new("parity_hay_slime_web", "ParkourLegit", V2641, ViaOrder::Native, true, None, |_| {});
        // Hay bale at (8, 63, 8), slime blocks at z=9..=11 y=63, cobweb at (8, 64, 12)
        send_block_update(&mut h, 8, 63, 8, Block::HAY_BLOCK.default_state.id);
        for z in 9..=11 {
            send_block_update(&mut h, 8, 63, z, Block::SLIME_BLOCK.default_state.id);
        }
        send_block_update(&mut h, 8, 64, 12, Block::COBWEB.default_state.id);
        h.ack_all_pings();

        let mut all_fx = Vec::new();
        // Walk onto slime block and move with vanilla SlimeBlock.stepOn slowdown (`* 0.4`)!
        h.send_input(true, false, false);
        let mut z = 8.5_f64;
        let mut vz = 0.0_f64;
        for _ in 0..8 {
            reset_timer(&mut h);
            let on_slime = z >= 9.0 && z < 12.0;
            let bf = if on_slime { 0.8_f32 } else { 0.6_f32 };
            let speed = if bf <= 0.6 {
                0.1_f32
            } else {
                0.1_f32 * (0.216_000_02_f32 / (bf * bf * bf))
            };
            vz += f64::from(speed * 0.98_f32);
            z += vz;
            let (_, fx) = h.send_pos_ground(8.5, 64.0, z, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= f64::from(bf * 0.91_f32);
            if on_slime {
                // Vanilla `SlimeBlock.stepOn`: slows horizontal velocity to `0.4 + |vy| * 0.2`
                vz *= 0.4;
            }
        }
        assert_no_false_flags(&h, &all_fx, "parity_2_slime_walk");

        // Cobweb entry and EXIT test: teleport inside cobweb at z=12.6, move slowly out to z=13.35
        let tp = CPlayerPosition::new(
            VarInt(21),
            Vector3::new(8.5, 64.0, 12.6),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            Vec::new(),
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
        h.ack_all_pings();
        let _ = h.confirm_teleport(21, 8.5, 64.0, 12.6, 0.0, 0.0);
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.setback.post_teleport_grace_ticks = 0;
        }
        let mut cz = 12.6_f64;
        let mut cvz = 0.0_f64;
        let mut stuck_active = true;
        let ground_fric = 0.6_f32 as f64 * 0.91_f32 as f64;
        // First settle one grounded tick inside the cobweb so vanilla `applyEffectsFromBlocks`
        // sets `stuckSpeedMultiplier` (0.25) and `onGround = true` before walking forward.
        h.send_input(false, false, false);
        reset_timer(&mut h);
        let (_, fx_settle) = h.send_pos_ground(8.5, 64.0, cz, true);
        all_fx.extend(fx_settle);
        let _ = h.send_tick_end();
        h.send_input(true, false, false);
        for _ in 0..45 {
            reset_timer(&mut h);
            let prev_z = cz;
            cvz += 0.1_f32 as f64 * 0.98_f32 as f64;
            let step = if stuck_active { cvz * 0.25 } else { cvz };
            cz += step;
            let (_, fx) = h.send_pos_ground(8.5, 64.0, cz, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            // Vanilla `Entity.move`: if `stuckSpeedMultiplier` was active, velocity resets to 0;
            // then `applyEffectsFromBlocks` checks if travel `[prev_z, cz]` still overlapped cobweb at z=12..13.
            cvz = if stuck_active { 0.0 } else { cvz * ground_fric };
            stuck_active = (prev_z - 0.3) < 13.0 || (cz - 0.3) < 13.0;
            if cz > 13.55 {
                break;
            }
        }
        assert!(cz > 13.5, "Player must have exited cobweb cleanly (cz={cz:.3})");
        assert_no_false_flags(&h, &all_fx, "parity_2_cobweb_enter_and_exit");
    }

    // 2C. Overhanging Scaffolding (`distance=1, bottom=true`) while SNEAKING stops at `y + 0.125`!
    {
        let mut h = SessionHarness::new("parity_scaff_bottom", "ScaffSneaker", V2641, ViaOrder::Native, true, None, |_| {});
        let scaff_base = Block::SCAFFOLDING.default_state.id;
        let scaff_d1 = Block::SCAFFOLDING
            .with_property(scaff_base, Property::Distance(1))
            .unwrap_or(scaff_base);
        let scaff_overhang = Block::SCAFFOLDING
            .with_property(scaff_d1, Property::Bottom(true))
            .unwrap_or(scaff_d1);
        send_block_update(&mut h, 8, 65, 8, scaff_overhang);
        h.ack_all_pings();

        let tp = CPlayerPosition::new(
            VarInt(22),
            Vector3::new(8.5, 65.5, 8.5),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            Vec::new(),
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
        h.ack_all_pings();
        let _ = h.confirm_teleport(22, 8.5, 65.5, 8.5, 0.0, 0.0);
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.setback.post_teleport_grace_ticks = 0;
        }

        let mut all_fx = Vec::new();
        h.send_input(false, false, false);
        // Hold sneak while descending onto overhanging scaffolding bottom slab (`y = 65.125`)!
        let in_ver = h.inbound_wire_version();
        let sneak_pkt = SPlayerInput { input: 1 << 5 }; // shift
        let _ = h.send_inbound_raw(serverbound::play::PLAYER_INPUT.0, &enc(&sneak_pkt, in_ver));
        let mut y = 65.5_f64;
        let mut vy = 0.0_f64;
        for _ in 0..8 {
            reset_timer(&mut h);
            // Scaffolding is climbable: vanilla `LivingEntity.handleOnClimbable` clamps downward `vy` to `-0.15`.
            let eff_vy = vy.max(-0.15);
            let next_y = y + eff_vy;
            let landed = next_y <= 65.125;
            y = next_y.max(65.125);
            let (_, fx) = h.send_pos_ground(8.5, y, 8.5, landed);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vy = if landed {
                -0.08 * (0.98_f32 as f64)
            } else {
                (eff_vy - 0.08) * (0.98_f32 as f64)
            };
        }
        assert_no_false_flags(&h, &all_fx, "parity_2_scaffolding_bottom_sneak");
    }
}

// ============================================================================
// PARITY 3: Wind Charge launch on 26.4.1 (`ADD_ENTITY_MOTION`), 1.21.11
//           (`EXPLODE` knockback), and 1.21.4 (`SET_ENTITY_MOTION` i16/8000),
//           PLUS verifying ignoring a Wind Charge STILL flags AntiExplosion!
// ============================================================================
#[test]
fn parity_3_wind_charge_launch_26_4_1_1_21_11_1_21_4_and_antiexplosion_cheat() {
    // 3A. Legit 26.4.1 Wind Charge via `ADD_ENTITY_MOTION`
    {
        let mut h = SessionHarness::new("parity_wind_2641", "WindLegit2641", V2641, ViaOrder::Native, true, None, |_| {});
        let mut buf = Vec::new();
        assert!(buf.write_var_int(&VarInt(100)).is_ok()); // self entity_id
        assert!(
            pumpkin_protocol::codec::lp_vector_3d::LpVector3d(Vector3::new(0.0, 1.25, 0.0))
                .write(&mut buf)
                .is_ok()
        );
        h.send_outbound(clientbound::play::ADD_ENTITY_MOTION.0, &buf);
        h.ack_all_pings();

        let mut all_fx = Vec::new();
        let mut y = 64.0_f64;
        // Ground end-of-tick gravity `-0.0784` + Wind Charge `+1.25` (additive!)
        let mut vy = (-0.08_f64 * 0.98_f32 as f64) + 1.25_f64;
        for tick in 0..8 {
            reset_timer(&mut h);
            y += vy;
            let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            // Also rotate camera mid-air on tick 3 (must NOT corrupt velocity!)
            if tick == 3 {
                let rot = SPlayerRotation {
                    yaw: 45.0,
                    pitch: -10.0,
                    ground: false,
                    horizontal_collision: false,
                };
                let (_, rfx) = h.send_inbound_raw(serverbound::play::MOVE_PLAYER_ROT.0, &enc(&rot, V2641));
                all_fx.extend(rfx);
                let _ = h.send_tick_end();
            }
            vy = (vy - 0.08_f64) * (0.98_f32 as f64);
        }
        assert_no_false_flags(&h, &all_fx, "parity_3_wind_charge_2641");
    }

    // 3B. Legit 1.21.4 Wind Charge via PumpkinMC `SET_ENTITY_MOTION` (legacy `i16 / 8000` quantization!)
    {
        let mut h = SessionHarness::new(
            "parity_wind_1214",
            "WindLegit1214",
            V1214,
            ViaOrder::ViaBeforeGrim,
            true,
            None,
            |_| {},
        );
        // Legacy 1.21.4 SET_ENTITY_MOTION: VarInt(entity_id) + 3x i16(v * 8000)
        let mut buf = Vec::new();
        assert!(buf.write_var_int(&VarInt(100)).is_ok());
        assert!(buf.write_i16_be(0).is_ok());
        assert!(buf.write_i16_be(9_600).is_ok()); // 1.20 exact in legacy i16/8000
        assert!(buf.write_i16_be(0).is_ok());
        h.send_outbound(clientbound::play::SET_ENTITY_MOTION.0, &buf);
        h.ack_all_pings();

        let mut all_fx = Vec::new();
        let mut y = 64.0_f64;
        let mut vy = 9_600.0_f64 / 8000.0_f64;
        for _ in 0..6 {
            reset_timer(&mut h);
            y += vy;
            let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vy = (vy - 0.08_f64) * (0.98_f32 as f64);
        }
        assert_no_false_flags(&h, &all_fx, "parity_3_wind_charge_1214");
    }

    // 3C. CHEAT check: ignoring a required Wind Charge explosion MUST STILL flag AntiExplosion!
    {
        let mut h = SessionHarness::new("cheat_antiexp", "AntiExpCheater", V2641, ViaOrder::Native, true, None, |_| {});
        let mut buf = Vec::new();
        assert!(buf.write_var_int(&VarInt(100)).is_ok());
        assert!(
            pumpkin_protocol::codec::lp_vector_3d::LpVector3d(Vector3::new(0.0, 1.25, 0.0))
                .write(&mut buf)
                .is_ok()
        );
        h.send_outbound(clientbound::play::ADD_ENTITY_MOTION.0, &buf);
        h.ack_all_pings();

        let mut saw_exp_flag = false;
        for _ in 0..4 {
            reset_timer(&mut h);
            let (_, fx) = h.send_pos_ground(8.5, 64.0, 8.5, true);
            let _ = h.send_tick_end();
            if fx.iter().any(|e| matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("AntiExplosion")))
                || h.rt.datastore.recent_logs(1, 10).0.iter().any(|r| r.check_name == "AntiExplosion")
            {
                saw_exp_flag = true;
            }
        }
        assert!(saw_exp_flag, "Ignoring Wind Charge explosion must STILL flag AntiExplosion!");
    }
}

// ============================================================================
// PARITY 4: Elytra equip (direct slot 38 AND shift-click CONTAINER_CLICK),
//           midair takeoff, Firework Rocket boost (`SET_ENTITY_DATA` index 9),
//           and 1.21.11+/26.4.1 gliding through vines (`can_glide_through`)!
// ============================================================================
#[test]
fn parity_4_elytra_equip_takeoff_firework_boost_and_vine_glide() {
    let mut h = SessionHarness::new("parity_elytra", "ElytraFlier", V2641, ViaOrder::Native, true, None, |_| {});

    // 4A. Verify direct armor slot mapping (`36=FEET->8`, `37=LEGS->7`, `38=CHEST->6`, `39=HEAD->5`)!
    assert_eq!(grimac_core::entities::CompensatedInventory::map_direct_slot(36), Some(8));
    assert_eq!(grimac_core::entities::CompensatedInventory::map_direct_slot(37), Some(7));
    assert_eq!(grimac_core::entities::CompensatedInventory::map_direct_slot(38), Some(6));
    assert_eq!(grimac_core::entities::CompensatedInventory::map_direct_slot(39), Some(5));

    // Put Elytra into hotbar slot 0 (inventory slot 36) then shift-click it into chestplate (slot 6)!
    send_set_player_inventory_slot(&mut h, 0, ItemStack::new(1, &Item::ELYTRA));
    let mut click_buf = Vec::new();
    assert!(click_buf.write_var_int(&VarInt(0)).is_ok()); // window 0
    assert!(click_buf.write_var_int(&VarInt(1)).is_ok()); // revision
    assert!(click_buf.write_i16_be(36).is_ok()); // hotbar slot 0
    assert!(click_buf.write_i8(0).is_ok()); // left click
    assert!(click_buf.write_var_int(&VarInt(1)).is_ok()); // QUICK_MOVE (shift-click)
    let _ = h.send_inbound_raw(serverbound::play::CONTAINER_CLICK.0, &click_buf);
    assert!(
        h.rt.players.get(&h.uuid).is_some_and(|gp| gp.physics.can_glide(&gp.inventory)),
        "Shift-clicking Elytra in inventory must equip it into chestplate immediately!"
    );

    // Place a vine at (8, 80, 12) so gliding through it verifies `can_glide_through`!
    send_block_update(&mut h, 8, 80, 12, Block::VINE.default_state.id);
    h.ack_all_pings();

    // Teleport player high in midair (`y = 82.0`) and fall 2 ticks so `on_ground == false && last_on_ground == false`
    let tp = CPlayerPosition::new(
        VarInt(40),
        Vector3::new(8.5, 82.0, 8.5),
        Vector3::new(0.0, 0.0, 0.0),
        0.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
    h.ack_all_pings();
    let _ = h.confirm_teleport(40, 8.5, 82.0, 8.5, 0.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
    }

    let mut all_fx = Vec::new();
    let mut y = 82.0_f64;
    let mut z = 8.5_f64;
    let mut vy = 0.0_f64;
    let mut vz = 0.0_f64;

    // 2 falling ticks (not holding jump)
    for _ in 0..2 {
        reset_timer(&mut h);
        y += vy;
        let (_, fx) = h.send_pos_ground(8.5, y, z, false);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        vy = (vy - 0.08_f64) * (0.98_f32 as f64);
    }

    // Start gliding: `StartFlyingElytra` followed by `PLAYER_INPUT(jump=true)` (vanilla order!)
    let start_cmd = SPlayerCommand {
        entity_id: VarInt(100),
        action: PlayerCmdAction::StartFlyingElytra,
        jump_boost: VarInt(0),
    };
    let (cancelled, fx) = h.send_inbound_raw(serverbound::play::PLAYER_COMMAND.0, &enc(&start_cmd, V2641));
    assert!(!cancelled, "Legit mid-air StartFlyingElytra must NOT be cancelled!");
    all_fx.extend(fx);
    h.send_input(false, true, false);

    // Glide 3 unboosted ticks with exact vanilla `get_elytra_movement`!
    let trig = grimac_core::math::TrigHandler::default();
    let look = grimac_core::math::ReachUtils::get_look(0.0, 0.0, &trig);
    for _ in 0..3 {
        reset_timer(&mut h);
        let mut vel = grimac_core::prediction::engines::PredictionEngine::get_elytra_movement(
            Vec3d::new(0.0, vy, vz),
            look,
            0.0,
            0.08,
            false,
            &trig,
        );
        vel = vel.mul_components(0.99_f32 as f64, 0.98_f32 as f64, 0.99_f32 as f64);
        vy = vel.y;
        vz = vel.z;
        y += vy;
        z += vz;
        let (_, fx) = h.send_pos_ground(8.5, y, z, false);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
    }

    // Spawn a FireworkRocket (entity_id=501, data=0 like PumpkinMC!) and attach via `SET_ENTITY_DATA` index 9!
    h.send_outbound(
        clientbound::play::ADD_ENTITY.0,
        &encode_add_entity_versioned(501, i32::from(EntityType::FIREWORK_ROCKET.id), 8.5, y, z, V2641),
    );
    let mut fw_meta = Vec::new();
    assert!(fw_meta.write_var_int(&VarInt(501)).is_ok()); // firework entity_id
    assert!(fw_meta.write_u8(9).is_ok()); // index 9 = ATTACHED_TO_TARGET
    assert!(
        fw_meta
            .write_var_int(&VarInt(pumpkin_data::meta_data_type::MetaDataType::OPTIONAL_UNSIGNED_INT.id))
            .is_ok()
    );
    assert!(fw_meta.write_var_int(&VarInt(100 + 1)).is_ok()); // VarInt(player_id + 1)
    assert!(fw_meta.write_u8(0xFF).is_ok());
    h.send_outbound(clientbound::play::SET_ENTITY_DATA.0, &fw_meta);
    h.ack_all_pings();

    assert!(
        h.rt.players.get(&h.uuid).is_some_and(|gp| gp.fireworks.has_firework(501)),
        "FireworkRocket attached via SET_ENTITY_DATA index 9 must be tracked in CompensatedFireworks!"
    );

    // One unboosted tick populates `fireworks.possible_velocities` in `on_prediction_complete`,
    // then 4 firework-boosted ticks fly forward smoothly!
    for tick in 0..5 {
        reset_timer(&mut h);
        let start_vel = if tick >= 1 {
            grimac_core::entities::CompensatedFireworks::boost(Vec3d::new(0.0, vy, vz), look)
        } else {
            Vec3d::new(0.0, vy, vz)
        };
        let mut vel = grimac_core::prediction::engines::PredictionEngine::get_elytra_movement(
            start_vel,
            look,
            0.0,
            0.08,
            false,
            &trig,
        );
        vel = vel.mul_components(0.99_f32 as f64, 0.98_f32 as f64, 0.99_f32 as f64);
        vy = vel.y;
        vz = vel.z;
        y += vy;
        z += vz;
        let (_, fx) = h.send_pos_ground(8.5, y, z, false);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
    }

    assert_no_false_flags(&h, &all_fx, "parity_4_elytra_and_firework_boost");
}

// ============================================================================
// PARITY 5: Step-up / step-down 1 block, standing & walking straight next to
//           a slab (regression for `f64::signum(0.0) == 1.0` phantom step-up!),
//           0.5-block slab step-up, 1-block jump up & step down, and fence support!
// ============================================================================
#[test]
fn parity_5_step_up_step_down_1_block_slabs_and_fences() {
    let mut h = SessionHarness::new("parity_step", "StepLegit", V2641, ViaOrder::Native, true, None, |_| {});
    // Bottom oak_slab at (9, 64, 8) (right next to player on +X!) and at (8, 64, 10)
    send_block_update(&mut h, 9, 64, 8, Block::OAK_SLAB.default_state.id);
    send_block_update(&mut h, 9, 64, 9, Block::OAK_SLAB.default_state.id);
    send_block_update(&mut h, 8, 64, 10, Block::OAK_SLAB.default_state.id);
    // Full stone block ledge at (8, 64, 11) and (8, 64, 12)
    send_block_update(&mut h, 8, 64, 11, Block::STONE.default_state.id);
    send_block_update(&mut h, 8, 64, 12, Block::STONE.default_state.id);
    // Fence at (12, 64, 14) (inside chunk (0,0), 1.5 tall => top at y = 65.5!), well clear of the x=8.5 walk path
    send_block_update(&mut h, 12, 64, 14, Block::OAK_FENCE.default_state.id);
    h.ack_all_pings();

    let mut all_fx = Vec::new();
    // 5A. REGRESSION TEST for `f64::signum(0.0) == +1.0` phantom step-up!
    // Stand flush against the +X slab (`x = 8.7`, `player max_x = 9.0 == slab min_x`) and walk straight along +Z (`dx = 0`)!
    let tp = CPlayerPosition::new(
        VarInt(50),
        Vector3::new(8.7, 64.0, 8.2),
        Vector3::new(0.0, 0.0, 0.0),
        0.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
    h.ack_all_pings();
    let _ = h.confirm_teleport(50, 8.7, 64.0, 8.2, 0.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
    }

    // Stand completely still (`dx=0, dz=0`) flush against +X slab for 3 ticks
    for _ in 0..3 {
        reset_timer(&mut h);
        let (_, fx) = h.send_pos_ground(8.7, 64.0, 8.2, true);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
    }

    // Walk straight along +Z (`dx = 0`) flush against the +X slab!
    let ground_fric = 0.6_f32 as f64 * 0.91_f32 as f64;
    let mut z = 8.2_f64;
    let mut vz = 0.0_f64;
    h.send_input(true, false, false);
    for _ in 0..5 {
        reset_timer(&mut h);
        vz += 0.1_f32 as f64 * 0.98_f32 as f64;
        z += vz;
        let (_, fx) = h.send_pos_ground(8.7, 64.0, z, true);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        vz *= ground_fric;
    }

    // 5B. Step UP 0.5 blocks onto slab at z=10, then step UP 0.5 more onto stone at z=11, then step DOWN 1 block off z=12!
    let tp2 = CPlayerPosition::new(
        VarInt(51),
        Vector3::new(8.5, 64.0, 9.4),
        Vector3::new(0.0, 0.0, 0.0),
        0.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp2, V2641));
    h.ack_all_pings();
    let _ = h.confirm_teleport(51, 8.5, 64.0, 9.4, 0.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
    }

    // Establish grounded state on stone floor before approaching the slab (vanilla cannot step up while `last_on_ground == false` and `vy == 0`).
    h.send_input(false, false, false);
    reset_timer(&mut h);
    let (_, fx0) = h.send_pos_ground(8.5, 64.0, 9.4, true);
    all_fx.extend(fx0);
    let _ = h.send_tick_end();
    h.send_input(true, false, false);

    let floor_at = |pz: f64| -> f64 {
        if pz + 0.3 > 11.0 && pz - 0.3 < 13.0 {
            65.0
        } else if pz + 0.3 > 10.0 && pz - 0.3 < 11.0 {
            64.5
        } else {
            64.0
        }
    };
    let mut y = 64.0_f64;
    z = 9.4_f64;
    vz = 0.0_f64;
    let mut vy = -0.08 * (0.98_f32 as f64);
    let mut was_on_g = true;
    let mut landed_after_ledge = false;
    for _ in 0..40 {
        reset_timer(&mut h);
        let accel = if was_on_g {
            0.1_f32 as f64 * 0.98_f32 as f64
        } else {
            0.02_f32 as f64 * 0.98_f32 as f64
        };
        vz += accel;
        // Exact vanilla Y-first collision order: collide Y at current Z (coyote tick!), then Z + step-up!
        let cur_floor = floor_at(z);
        let hit_ground_y = (y + vy <= cur_floor) && vy < 0.0;
        let y_after_y = if hit_ground_y { cur_floor } else { y + vy };
        let next_z = z + vz;
        let next_floor = floor_at(next_z);
        let (next_y, next_g) =
            if next_floor > y_after_y && (was_on_g || hit_ground_y) && next_floor - y_after_y <= 0.6
            {
                (next_floor, true)
            } else {
                (y_after_y, hit_ground_y)
            };
        z = next_z;
        y = next_y;
        let (_, fx) = h.send_pos_ground(8.5, y, z, next_g);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        vz *= if was_on_g { ground_fric } else { 0.91_f32 as f64 };
        vy = if next_g {
            -0.08 * (0.98_f32 as f64)
        } else {
            (vy - 0.08) * (0.98_f32 as f64)
        };
        was_on_g = next_g;
        if z > 13.8 && next_g && (y - 64.0).abs() < 1e-6 {
            landed_after_ledge = true;
            break;
        }
    }
    assert!(landed_after_ledge, "Must have stepped up slab+ledge and dropped cleanly back to y=64");

    // 5C. Verify `MainSupportingBlockPosFinder` finds 1.5-block-tall `oak_fence` at y=64 when standing at y=65.5!
    let fence_support = h.rt.players.get(&h.uuid).map(|gp| {
        let bb = grimac_core::math::Aabb::from_pos_size(12.5, 65.5, 14.5, 0.6, 1.8);
        grimac_core::collisions::Collisions::find_main_supporting_block_ex(
            &gp.world,
            bb,
            Vec3d::new(12.5, 65.5, 14.5),
            Vec3d::new(12.5, 65.5, 14.5),
            true,
            false,
            false,
            0.0,
            false,
            V2641,
            grimac_core::data::MainSupportingBlockData::AIR_OFF_GROUND,
            None,
        )
    });
    assert_eq!(
        fence_support.and_then(|s| s.block_pos),
        Some(BlockPos::new(12, 64, 14)),
        "MainSupportingBlockPosFinder must find 1.5-tall oak_fence at (12, 64, 14)!"
    );

    assert_no_false_flags(&h, &all_fx, "parity_5_step_up_down_slabs_fences");
}

// ============================================================================
// PARITY 6: Corner lag / L-corner collision + sneak-edge backoff (`SneakingEstimator`)
//           + client door opening (`tick_openable`) + non-teleporting `ConfirmPrediction`!
// ============================================================================
#[test]
fn parity_6_corner_lag_sneak_edge_and_door_open() {
    let mut h = SessionHarness::new(
        "parity_corner",
        "CornerLegit",
        V2641,
        ViaOrder::Native,
        true,
        Some(10), // stone wall at x = 10, y = 64..=66
        |_| {},
    );
    // Build perpendicular stone wall at z = 10, x = 8..=10, y = 64..=66 (L-corner!)
    for x in 8..=10 {
        for y in 64..=66 {
            send_block_update(&mut h, x, y, 10, Block::STONE.default_state.id);
        }
    }
    // Closed oak door at (8, 64, 6) + upper half at (8, 65, 6)
    send_block_update(&mut h, 8, 64, 6, Block::OAK_DOOR.default_state.id);
    if let Some(upper) = Block::OAK_DOOR.with_property(
        Block::OAK_DOOR.default_state.id,
        Property::DoubleBlockHalf(pumpkin_data::block_properties::DoubleBlockHalf::Upper),
    ) {
        send_block_update(&mut h, 8, 65, 6, upper);
    }
    h.ack_all_pings();

    let mut all_fx = Vec::new();
    // 6A. Walk diagonally right into the L-corner at (9.7, 64.0, 9.7) (clamped by both walls!)
    let tp = CPlayerPosition::new(
        VarInt(60),
        Vector3::new(9.5, 64.0, 9.5),
        Vector3::new(0.0, 0.0, 0.0),
        -45.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
    h.ack_all_pings();
    let _ = h.confirm_teleport(60, 9.5, 64.0, 9.5, -45.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
    }

    h.send_input(true, false, false);
    let trig = grimac_core::math::TrigHandler::default();
    let rad = grimac_core::math::GrimMath::radians(-45.0_f32);
    let s = f64::from(trig.sin(rad));
    let c = f64::from(trig.cos(rad));
    let accel = 0.1_f32 as f64 * 0.98_f32 as f64;
    let ground_fric = 0.6_f32 as f64 * 0.91_f32 as f64;
    let mut cx = 9.5_f64;
    let mut cz = 9.5_f64;
    let mut cvx = 0.0_f64;
    let mut cvz = 0.0_f64;
    for _ in 0..8 {
        reset_timer(&mut h);
        // Vanilla horizontal movement at yaw=-45.0: `dx = -sin(yaw)*fwd`, `dz = cos(yaw)*fwd`
        cvx += -s * accel;
        cvz += c * accel;
        let next_x = (cx + cvx).min(9.7);
        let next_z = (cz + cvz).min(9.7);
        let hit_x = (cx + cvx) > 9.7;
        let hit_z = (cz + cvz) > 9.7;
        cx = next_x;
        cz = next_z;
        let (_, fx) = h.send_pos_ground(cx, 64.0, cz, true);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        cvx = if hit_x { 0.0 } else { cvx * ground_fric };
        cvz = if hit_z { 0.0 } else { cvz * ground_fric };
    }
    assert!((cx - 9.7).abs() < 1e-6 && (cz - 9.7).abs() < 1e-6, "Must have pressed cleanly into L-corner");

    // 6B. Right-click closed oak door at (8, 64, 6) (`USE_ITEM_ON`) from outside (`z=7.4`, `min_z=7.1 > 7.0`)!
    h.send_input(false, false, false);
    let tp_door = CPlayerPosition::new(
        VarInt(61),
        Vector3::new(8.5, 64.0, 7.4),
        Vector3::new(0.0, 0.0, 0.0),
        180.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_door, V2641));
    h.ack_all_pings();
    let _ = h.confirm_teleport(61, 8.5, 64.0, 7.4, 180.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
    }
    reset_timer(&mut h);
    let (_, fx_door_g) = h.send_pos_ground(8.5, 64.0, 7.4, true);
    all_fx.extend(fx_door_g);
    let _ = h.send_tick_end();

    let use_door = pumpkin_protocol::java::server::play::SUseItemOn {
        hand: VarInt(0),
        position: BlockPos::new(8, 64, 6),
        face: VarInt(3), // South
        cursor_pos: Vector3::new(0.5_f32, 0.5_f32, 1.0_f32),
        inside_block: false,
        is_against_world_border: false,
        sequence: VarInt(7),
    };
    let (cancelled, fx) = h.send_inbound_raw(serverbound::play::USE_ITEM_ON.0, &enc(&use_door, V2641));
    assert!(!cancelled, "Opening oak door must not be cancelled");
    all_fx.extend(fx);
    assert!(
        h.rt.players.get(&h.uuid).is_some_and(|gp| {
            let sid = gp.world.get_block_state_id(8, 64, 6);
            matches!(
                sid.to_block().get_property(sid, pumpkin_data::PropertyKey::Open),
                Some(Property::Open(true))
            )
        }),
        "Right-clicking door must predict Open(true) via tick_openable!"
    );

    // 6C. ConfirmPrediction on non-colliding reverted block must NOT teleport player backwards!
    let mut ack_buf = Vec::new();
    assert!(ack_buf.write_var_int(&VarInt(7)).is_ok());
    let before_pos = h
        .rt
        .players
        .get(&h.uuid)
        .map_or(Vec3d::ZERO, |gp| Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z));
    // Walk slightly backwards away from the door (`yaw=180`, backward=+Z -> `z=7.498`, `min_z=7.198 > 7.0`)
    send_full_input(&mut h, false, true, false, false, false, false, false);
    reset_timer(&mut h);
    let (_, fx) = h.send_pos_ground(8.5, 64.0, 7.498, true);
    all_fx.extend(fx);
    let _ = h.send_tick_end();
    h.send_outbound(clientbound::play::BLOCK_CHANGED_ACK.0, &ack_buf);
    h.ack_all_pings();
    let after_pos = h
        .rt
        .players
        .get(&h.uuid)
        .map_or(Vec3d::ZERO, |gp| Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z));
    assert!(
        (after_pos.z - 7.498).abs() < 1e-6 && (after_pos.z - before_pos.z).abs() > 0.05,
        "ConfirmPrediction on non-colliding block must NOT snap physics.z backwards! got {after_pos:?}"
    );

    assert_no_false_flags(&h, &all_fx, "parity_6_corner_door_ack");
}

// ============================================================================
// PARITY 7: Walking on TOP of Powder Snow + Climbing UP & Exiting Powder Snow
//           with Leather Boots (`SET_PLAYER_INVENTORY` direct slot 36 -> 8)!
// ============================================================================
#[test]
fn parity_7_powder_snow_walk_climb_and_exit_with_leather_boots() {
    let mut h = SessionHarness::new(
        "parity_powder_snow",
        "SnowClimber",
        V2641,
        ViaOrder::Native,
        true,
        None,
        |_| {},
    );

    // Equip Leather Boots via `SET_PLAYER_INVENTORY` direct slot 36 (FEET -> container slot 8)!
    send_set_player_inventory_slot(&mut h, 36, ItemStack::new(1, &Item::LEATHER_BOOTS));
    assert_eq!(
        h.rt.players.get(&h.uuid).map(|gp| gp.inventory.boots().item_id),
        Some(Item::LEATHER_BOOTS.id),
        "SET_PLAYER_INVENTORY slot 36 must equip Leather Boots into SLOT_BOOTS (8)!"
    );

    // Build a 3-block-tall Powder Snow column at (8, 64..=66, 8) and a walk platform at (8, 64, 9..=11)
    for y in 64..=66 {
        send_block_update(&mut h, 8, y, 8, Block::POWDER_SNOW.default_state.id);
    }
    for z in 9..=11 {
        send_block_update(&mut h, 8, 64, z, Block::POWDER_SNOW.default_state.id);
    }
    h.ack_all_pings();

    // 7A. Walk ON TOP of Powder Snow platform (`y = 65.0`, `on_ground = true`) with Leather Boots!
    let tp_top = CPlayerPosition::new(
        VarInt(70),
        Vector3::new(8.5, 65.0, 9.5),
        Vector3::new(0.0, 0.0, 0.0),
        0.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_top, V2641));
    h.ack_all_pings();
    let _ = h.confirm_teleport(70, 8.5, 65.0, 9.5, 0.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
    }

    let mut all_fx = Vec::new();
    h.send_input(true, false, false);
    let ground_fric = 0.6_f32 as f64 * 0.91_f32 as f64;
    let mut z = 9.5_f64;
    let mut vz = 0.0_f64;
    for _ in 0..8 {
        reset_timer(&mut h);
        vz += 0.1_f32 as f64 * 0.98_f32 as f64;
        z += vz;
        let (_, fx) = h.send_pos_ground(8.5, 65.0, z, true);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        vz *= ground_fric;
    }
    assert_no_false_flags(&h, &all_fx, "parity_7_powder_snow_walk_on_top");

    // 7B. Climb UP inside the Powder Snow column (`y = 64.0 -> 67.0`) and EXIT out the top!
    let tp_in = CPlayerPosition::new(
        VarInt(71),
        Vector3::new(8.5, 64.0, 8.5),
        Vector3::new(0.0, 0.0, 0.0),
        0.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_in, V2641));
    h.ack_all_pings();
    let _ = h.confirm_teleport(71, 8.5, 64.0, 8.5, 0.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
    }

    h.send_input(false, true, false); // holding Jump to climb inside powder snow!
    let mut y = 64.0_f64;
    // Tick 1 inside powder snow: arm `stuck_speed = POWDER_SNOW` and `last_was_climbing = (0.2 - 0.08) * 0.98 = 0.1176`
    reset_timer(&mut h);
    let (_, fx) = h.send_pos_ground(8.5, y, 8.5, true);
    all_fx.extend(fx);
    let _ = h.send_tick_end();

    let climb_step = ((0.2_f64 - 0.08_f64) * (0.98_f32 as f64)) * 1.5_f64; // 0.1176 * 1.5 = 0.1764
    for _ in 0..18 {
        reset_timer(&mut h);
        y += climb_step;
        let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        if y >= 67.0 {
            break;
        }
    }
    assert!(y >= 67.0, "Player must have climbed out the top of powder snow column (y={y:.3})");
    assert_no_false_flags(&h, &all_fx, "parity_7_powder_snow_climb_and_exit");
}

// ============================================================================
// M46–M53 REGRESSION HELPERS & E2E TESTS
// ============================================================================

fn encode_set_passengers_buf(vehicle_id: i32, passengers: &[i32]) -> Vec<u8> {
    let mut buf = Vec::new();
    assert!(buf.write_var_int(&VarInt(vehicle_id)).is_ok());
    assert!(buf.write_var_int(&VarInt(passengers.len() as i32)).is_ok());
    for &p in passengers {
        assert!(buf.write_var_int(&VarInt(p)).is_ok());
    }
    buf
}

fn send_full_input(
    h: &mut SessionHarness,
    forward: bool,
    backward: bool,
    left: bool,
    right: bool,
    jump: bool,
    shift: bool,
    sprint: bool,
) {
    let ver = h.inbound_wire_version();
    let mut bits = 0_u8;
    if forward {
        bits |= 1 << 0;
    }
    if backward {
        bits |= 1 << 1;
    }
    if left {
        bits |= 1 << 2;
    }
    if right {
        bits |= 1 << 3;
    }
    if jump {
        bits |= 1 << 4;
    }
    if shift {
        bits |= 1 << 5;
    }
    if sprint {
        bits |= 1 << 6;
    }
    let pkt = SPlayerInput { input: bits as i8 };
    let _ = h.send_inbound_raw(serverbound::play::PLAYER_INPUT.0, &enc(&pkt, ver));
}

fn send_vehicle_move(
    h: &mut SessionHarness,
    x: f64,
    y: f64,
    z: f64,
    yaw: f32,
    pitch: f32,
    on_ground: bool,
) -> (bool, Vec<SideEffect>) {
    let ver = h.inbound_wire_version();
    let pkt = pumpkin_protocol::java::server::play::SMoveVehicle {
        x,
        y,
        z,
        yaw,
        pitch,
        on_ground,
    };
    h.send_inbound_raw(serverbound::play::MOVE_VEHICLE.0, &enc(&pkt, ver))
}

fn send_paddle_boat(h: &mut SessionHarness, left: bool, right: bool) -> (bool, Vec<SideEffect>) {
    let ver = h.inbound_wire_version();
    let pkt = pumpkin_protocol::java::server::play::SPaddleBoat {
        left_paddle: left,
        right_paddle: right,
    };
    h.send_inbound_raw(serverbound::play::PADDLE_BOAT.0, &enc(&pkt, ver))
}

fn send_player_rot(
    h: &mut SessionHarness,
    yaw: f32,
    pitch: f32,
    ground: bool,
) -> (bool, Vec<SideEffect>) {
    let ver = h.inbound_wire_version();
    let pkt = SPlayerRotation {
        yaw,
        pitch,
        ground,
        horizontal_collision: false,
    };
    h.send_inbound_raw(serverbound::play::MOVE_PLAYER_ROT.0, &enc(&pkt, ver))
}

// ============================================================================
// M46: Boat Mount, Float, Row, Land & Dismount — ZERO Kicks, Setbacks, or Flags
// ============================================================================
#[test]
fn m46_boat_mount_and_row_no_kick_or_flag() {
    for (ver, order) in [
        (V2641, ViaOrder::Native),
        (V12111, ViaOrder::GrimBeforeVia),
    ] {
        let mut h = SessionHarness::new(
            &format!("m46_boat_{ver:?}"),
            "BoatRower",
            ver,
            order,
            true,
            None,
            |_| {},
        );

        // Build a water channel at y = 63 (stone floor at y = 62) from z = 6..=15
        for x in 6..=11 {
            for z in 6..=15 {
                send_block_update(&mut h, x, 62, z, Block::STONE.default_state.id);
                send_block_update(&mut h, x, 63, z, Block::WATER.default_state.id);
            }
        }
        h.ack_all_pings();

        // Spawn OAK_BOAT (entity 300) floating at (8.5, 63.6, 8.5)
        let boat_spawn = CSpawnEntity::new(
            VarInt(300),
            Uuid::from_u128(300),
            VarInt(i32::from(EntityType::OAK_BOAT.id)),
            Vector3::new(8.5, 63.6, 8.5),
            0.0,
            0.0,
            0.0,
            VarInt(0),
            Vector3::new(0.0, 0.0, 0.0),
        );
        h.send_outbound(clientbound::play::ADD_ENTITY.0, &enc(&boat_spawn, V2641));
        h.ack_all_pings();

        // Exact PumpkinMC `add_passenger` wire sequence:
        // 1) CPlayerPosition(seat)  2) CSetPassengers(300, [100])
        let tp_seat = CPlayerPosition::new(
            VarInt(101),
            Vector3::new(8.5, 63.225, 8.5),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            vec![pumpkin_protocol::PositionFlag::YRot, pumpkin_protocol::PositionFlag::XRot],
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_seat, V2641));

        let pass_buf = encode_set_passengers_buf(300, &[100]);
        let extras = handle_outbound_for_version(
            &mut h.rt,
            h.uuid,
            clientbound::play::SET_PASSENGERS.0,
            &pass_buf,
            ver,
            true,
        );
        let mut saw_zero_vel = false;
        let mut saw_ping = false;
        for (pid, pbytes) in extras {
            if pid == clientbound::play::SET_ENTITY_MOTION.0 {
                saw_zero_vel = true;
            }
            if pid == clientbound::play::PING.0 && pbytes.len() == 4 {
                saw_ping = true;
                h.pending_pings.push(i32::from_be_bytes([
                    pbytes[0], pbytes[1], pbytes[2], pbytes[3],
                ]));
            }
        }
        assert!(saw_zero_vel, "SET_PASSENGERS mount must emit zero-velocity CEntityVelocity on {ver:?}");
        assert!(saw_ping, "SET_PASSENGERS mount must emit sync PING before scheduling on {ver:?}");
        // Must NOT mount before client's PONG returns!
        assert_eq!(
            h.rt.players.get(&h.uuid).and_then(|gp| gp.entities.self_entity.riding),
            None,
            "Player must NOT mount before SET_PASSENGERS sync PONG arrives on {ver:?}"
        );

        let mut all_fx = Vec::new();
        all_fx.extend(h.confirm_teleport(101, 8.5, 63.225, 8.5, 0.0, 0.0));
        h.ack_all_pings();
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.setback.post_teleport_grace_ticks = 0;
            assert_eq!(gp.entities.self_entity.riding, Some(300));
            assert!(gp.vehicle_data.was_vehicle_switch);
        }

        // Simulate 16 ticks in boat: tick 1 floating mount + ticks 2..=16 rowing forward (+Z)
        let water_level = f64::from(63.0_f32 + (8.0_f32 / 9.0_f32));
        let mut bx = 8.5_f64;
        let mut by = 63.6_f64;
        let mut bz = 8.5_f64;
        let mut vx = 0.0_f64;
        let mut vy = 0.0_f64;
        let mut vz = 0.0_f64;

        for tick in 0..16_usize {
            reset_timer(&mut h);
            // Vanilla sends SPlayerRotation (even with ground=true on mount tick!), SPlayerInput, then SMoveVehicle + SPaddleBoat + TickEnd
            let (_, fx_r) = send_player_rot(&mut h, 0.0, 0.0, tick == 0);
            all_fx.extend(fx_r);
            if tick == 1 {
                send_full_input(&mut h, true, false, false, false, false, false, false);
            }

            // Boat tick physics (`AbstractBoat.floatBoat` + `controlBoat`)
            let d1 = -(0.04_f32 as f64);
            let d2 = (water_level - by) / f64::from(0.5625_f32);
            vx *= f64::from(0.9_f32);
            vz *= f64::from(0.9_f32);
            vy += d1;
            if d2 > 0.0 {
                vy = (vy + d2 * 0.061_538_460_162_969_73) * 0.75;
            }
            let rowing = tick >= 2;
            if rowing {
                vz += f64::from(0.04_f32);
            }
            bx += vx;
            by += vy;
            bz += vz;

            let (mc, fx_m) = send_vehicle_move(&mut h, bx, by, bz, 0.0, 0.0, false);
            assert!(!mc, "Legit boat SMoveVehicle cancelled at tick {tick} on {ver:?}");
            all_fx.extend(fx_m);

            if tick == 0 {
                let bb = h.rt.players.get(&h.uuid).map(|gp| gp.physics.bounding_box);
                assert!(
                    bb.is_some_and(|b| ((b.max_x - b.min_x) - 1.375).abs() < 0.02
                        && ((b.max_y - b.min_y) - 0.5625).abs() < 0.02),
                    "Boat bounding box must use 1.375x0.5625 vehicle dims, got {bb:?}"
                );
            }

            let (pc, fx_p) = send_paddle_boat(&mut h, tick >= 1, tick >= 1);
            assert!(!pc, "Legit SPaddleBoat cancelled at tick {tick} on {ver:?}");
            all_fx.extend(fx_p);
            let (_, fx_t) = h.send_tick_end();
            all_fx.extend(fx_t);
        }

        // Dismount cleanly
        send_full_input(&mut h, false, false, false, false, false, false, false);
        let dismount_buf = encode_set_passengers_buf(300, &[]);
        h.send_outbound(clientbound::play::SET_PASSENGERS.0, &dismount_buf);
        let tp_out = CPlayerPosition::new(
            VarInt(102),
            Vector3::new(8.5, 64.0, 8.5),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            Vec::new(),
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_out, V2641));
        h.ack_all_pings();
        all_fx.extend(h.confirm_teleport(102, 8.5, 64.0, 8.5, 0.0, 0.0));

        assert_no_false_flags(&h, &all_fx, &format!("m46_boat_mount_and_row_{ver:?}"));
    }
}

// ============================================================================
// M47: Happy Ghast Mount, Hover, Pitch-Controlled Flight, Diagonal & Dismount
// ============================================================================
#[test]
fn m47_happy_ghast_mount_fly_and_dismount() {
    for (ver, order) in [
        (V2641, ViaOrder::Native),
        (V12111, ViaOrder::GrimBeforeVia),
    ] {
        let mut h = SessionHarness::new(
            &format!("m47_ghast_{ver:?}"),
            "GhastPilot",
            ver,
            order,
            true,
            None,
            |_| {},
        );

        let ghast_spawn = CSpawnEntity::new(
            VarInt(301),
            Uuid::from_u128(301),
            VarInt(i32::from(EntityType::HAPPY_GHAST.id)),
            Vector3::new(8.5, 72.0, 8.5),
            0.0,
            0.0,
            0.0,
            VarInt(0),
            Vector3::new(0.0, 0.0, 0.0),
        );
        h.send_outbound(clientbound::play::ADD_ENTITY.0, &enc(&ghast_spawn, V2641));
        h.ack_all_pings();

        assert!(
            h.rt.players
                .get(&h.uuid)
                .and_then(|gp| gp.entities.entity_map.get(&301))
                .is_some_and(|e| e.kind == grimac_core::entities::EntityKind::HappyGhast
                    && (e.attributes.flying_speed.get() - 0.05).abs() < 1e-6
                    && (e.scaled_dimensions().0 - 4.0).abs() < 0.05),
            "HappyGhast must initialize with flying_speed=0.05 and 4x4 scaled dims"
        );

        let tp_mount = CPlayerPosition::new(
            VarInt(111),
            Vector3::new(8.5, 75.8, 8.5),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            vec![pumpkin_protocol::PositionFlag::YRot, pumpkin_protocol::PositionFlag::XRot],
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_mount, V2641));
        h.send_outbound(
            clientbound::play::SET_PASSENGERS.0,
            &encode_set_passengers_buf(301, &[100]),
        );
        let mut all_fx = Vec::new();
        all_fx.extend(h.confirm_teleport(111, 8.5, 75.8, 8.5, 0.0, 0.0));
        h.ack_all_pings();
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.setback.post_teleport_grace_ticks = 0;
        }

        let mut gx = 8.5_f64;
        let mut gy = 72.0_f64;
        let mut gz = 8.5_f64;
        let mut vx = 0.0_f64;
        let mut vy = 0.0_f64;
        let mut vz = 0.0_f64;
        let drag = f64::from(0.91_f32);
        // Exact vanilla `HappyGhast.travelInAir` (`MovementTickerHappyGhast.java:18-45`):
        // speed = flying_speed * 5 / 3, input multiplier = 3.9 * flying_speed.
        let eff_speed = f64::from(0.05_f32 * 5.0_f32 / 3.0_f32);
        let input_mult = f64::from(3.9_f32) * 0.05_f64;

        // Phase A: Hover 4 ticks (zero gravity!)
        for _ in 0..4 {
            reset_timer(&mut h);
            let (_, fx_r) = send_player_rot(&mut h, 0.0, 0.0, false);
            all_fx.extend(fx_r);
            let (_, fx_m) = send_vehicle_move(&mut h, gx, gy, gz, 0.0, 0.0, false);
            all_fx.extend(fx_m);
            let _ = h.send_tick_end();
        }

        // Queue W input (applies on next tick via `vehicle_forward = next_vehicle_forward`)
        send_full_input(&mut h, true, false, false, false, false, false, false);
        // One transition tick before `vehicle_forward` rotates
        reset_timer(&mut h);
        let (_, fx_r) = send_player_rot(&mut h, 0.0, 0.0, false);
        all_fx.extend(fx_r);
        let (_, fx_m) = send_vehicle_move(&mut h, gx, gy, gz, 0.0, 0.0, false);
        all_fx.extend(fx_m);
        let _ = h.send_tick_end();

        // Phase B: Fly straight forward (yaw=0, pitch=0) for 6 ticks
        for _ in 0..6 {
            reset_timer(&mut h);
            let (_, fx_r) = send_player_rot(&mut h, 0.0, 0.0, false);
            all_fx.extend(fx_r);
            // Input vector: (0, 0, 1.0 * 3.9 * 0.05), yaw = 0 => +Z
            vz += input_mult * eff_speed;
            gx += vx;
            gy += vy;
            gz += vz;
            let (_, fx_m) = send_vehicle_move(&mut h, gx, gy, gz, 0.0, 0.0, false);
            all_fx.extend(fx_m);
            let _ = h.send_tick_end();
            vx *= drag;
            vy *= drag;
            vz *= drag;
        }

        // Phase C: Ascend with pitch=-30 deg + W + Space for 6 ticks
        // Note: `last_jumping` reflects previous tick's `known_input.jump`, so tick 0 has `last_jumping=false`
        // and ticks 1..6 have `last_jumping=true` (`up += 0.5`).
        send_full_input(&mut h, true, false, false, false, true, false, false);
        for tick in 0..6_usize {
            reset_timer(&mut h);
            let pitch = -30.0_f32;
            let (_, fx_r) = send_player_rot(&mut h, 0.0, pitch, false);
            all_fx.extend(fx_r);
            let x_rot = pitch * 2.0_f32;
            let fwd = f64::from((x_rot * (std::f32::consts::PI / 180.0)).cos());
            let mut up = f64::from(-(x_rot * (std::f32::consts::PI / 180.0)).sin());
            if tick >= 1 {
                up += 0.5_f64;
            }
            let raw_fwd = fwd * input_mult;
            let raw_up = up * input_mult;
            let len = (raw_fwd * raw_fwd + raw_up * raw_up).sqrt();
            let nfwd = if len > 1.0 { raw_fwd / len } else { raw_fwd };
            let nup = if len > 1.0 { raw_up / len } else { raw_up };
            vy += nup * eff_speed;
            vz += nfwd * eff_speed;
            gx += vx;
            gy += vy;
            gz += vz;
            let (_, fx_m) = send_vehicle_move(&mut h, gx, gy, gz, 0.0, pitch, false);
            all_fx.extend(fx_m);
            let _ = h.send_tick_end();
            vx *= drag;
            vy *= drag;
            vz *= drag;
        }

        // Phase D: Dismount cleanly
        send_full_input(&mut h, false, false, false, false, false, false, false);
        h.send_outbound(
            clientbound::play::SET_PASSENGERS.0,
            &encode_set_passengers_buf(301, &[]),
        );
        let tp_land = CPlayerPosition::new(
            VarInt(112),
            Vector3::new(8.5, 64.0, 8.5),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            Vec::new(),
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_land, V2641));
        h.ack_all_pings();
        all_fx.extend(h.confirm_teleport(112, 8.5, 64.0, 8.5, 0.0, 0.0));

        assert_no_false_flags(&h, &all_fx, &format!("m47_happy_ghast_{ver:?}"));
    }
}

// ============================================================================
// M48: Descending / Landing onto Partial-Collision Blocks While Holding Shift
//      (26.4.1 via PLAYER_INPUT.shift AND 1.21.4 via PLAYER_COMMAND StartSneaking)
// ============================================================================
#[test]
fn m48_partial_collision_sneak_descend() {
    let bottom_slab = Block::OAK_SLAB
        .with_property(
            Block::OAK_SLAB.default_state.id,
            Property::SlabType(pumpkin_data::block_properties::SlabType::Bottom),
        )
        .unwrap_or(Block::OAK_SLAB.default_state.id);
    let snow_4 = Block::SNOW
        .with_property(Block::SNOW.default_state.id, Property::Layers(4))
        .unwrap_or(Block::SNOW.default_state.id);
    let hanging_scaff = Block::SCAFFOLDING
        .with_property(Block::SCAFFOLDING.default_state.id, Property::Bottom(true))
        .and_then(|s| Block::SCAFFOLDING.with_property(s, Property::Distance(1)))
        .unwrap_or(Block::SCAFFOLDING.default_state.id);

    let targets: [(&str, BlockStateId, f64); 6] = [
        ("oak_slab", bottom_slab, 64.5),
        ("red_bed", Block::RED_BED.default_state.id, 64.5625),
        ("white_carpet", Block::WHITE_CARPET.default_state.id, 64.0625),
        // Vanilla Snow(layers=4) collision height is `(layers - 1) * 2/16 = 0.375` (top layer is soft!).
        ("snow_4", snow_4, 64.375),
        ("soul_sand", Block::SOUL_SAND.default_state.id, 64.875),
        ("hanging_scaffolding", hanging_scaff, 64.125),
    ];

    for (ver, order) in [
        (V2641, ViaOrder::Native),
        (V1214, ViaOrder::GrimBeforeVia),
    ] {
        let mut h = SessionHarness::new(
            &format!("m48_partial_sneak_{ver:?}"),
            "SneakLander",
            ver,
            order,
            true,
            None,
            |_| {},
        );
        let mut all_fx = Vec::new();
        let mut tp_id = 120_i32;

        // Enable sneaking using the exact protocol packet for each client version!
        if ver >= JavaMinecraftVersion::V_1_21_6 {
            send_full_input(&mut h, false, false, false, false, false, true, false);
        } else {
            let cmd = SPlayerCommand {
                entity_id: VarInt(100),
                action: PlayerCmdAction::StartSneaking,
                jump_boost: VarInt(0),
            };
            let _ = h.send_inbound_raw(serverbound::play::PLAYER_COMMAND.0, &enc(&cmd, ver));
        }
        assert!(
            h.rt.players.get(&h.uuid).is_some_and(|gp| gp.physics.is_sneaking),
            "Sneaking must be active on {ver:?}"
        );

        for (label, sid, top_y) in targets {
            send_block_update(&mut h, 8, 64, 8, sid);
            h.ack_all_pings();

            tp_id += 1;
            let tp = CPlayerPosition::new(
                VarInt(tp_id),
                Vector3::new(8.5, 66.0, 8.5),
                Vector3::new(0.0, 0.0, 0.0),
                0.0,
                0.0,
                Vec::new(),
            );
            h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
            h.ack_all_pings();
            all_fx.extend(h.confirm_teleport(tp_id, 8.5, 66.0, 8.5, 0.0, 0.0));
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.setback.post_teleport_grace_ticks = 0;
            }

            let mut y = 66.0_f64;
            let mut vy = 0.0_f64;
            for _ in 0..24 {
                reset_timer(&mut h);
                // Vanilla scaffolding is climbable: sneaking inside scaffolding clamps descent to -0.15/tick!
                if label == "hanging_scaffolding" && y < 65.0 {
                    vy = vy.max(-0.15);
                }
                let next_y = y + vy;
                let (ny, grounded) = if next_y <= top_y {
                    vy = 0.0;
                    (top_y, true)
                } else {
                    vy = (vy - 0.08) * f64::from(0.98_f32);
                    (next_y, false)
                };
                y = ny;
                let (_, fx) = h.send_pos_ground(8.5, y, 8.5, grounded);
                all_fx.extend(fx);
                let _ = h.send_tick_end();
                if grounded {
                    // Stay crouched on top for 3 more ticks
                    for _ in 0..3 {
                        reset_timer(&mut h);
                        let (_, fx2) = h.send_pos_ground(8.5, top_y, 8.5, true);
                        all_fx.extend(fx2);
                        let _ = h.send_tick_end();
                    }
                    break;
                }
            }
            assert_no_false_flags(&h, &all_fx, &format!("m48_{label}_{ver:?}"));
        }
    }
}

// ============================================================================
// M49: Lava Movement at Depths 1, 2, and 3 + Pumpkin DamageType::LAVA Hurt Vel
// ============================================================================
#[test]
fn m49_lava_movement_depth_1_to_3() {
    for (ver, order) in [
        (V2641, ViaOrder::Native),
        (JavaMinecraftVersion::V_26_3, ViaOrder::GrimBeforeVia),
        (V12111, ViaOrder::GrimBeforeVia),
    ] {
        for depth in 1..=3_i32 {
            let mut h = SessionHarness::new(
                &format!("m49_lava_d{depth}_{ver:?}"),
                "LavaSwimmer",
                ver,
                order,
                true,
                None,
                |_| {},
            );

            // Stone basin floor at y = 64 - depth, filled with LAVA from y = (65 - depth)..=64
            let floor_y = 64 - depth;
            for x in 6..=11 {
                for z in 6..=15 {
                    send_block_update(&mut h, x, floor_y, z, Block::STONE.default_state.id);
                    for ly in (floor_y + 1)..=64 {
                        send_block_update(&mut h, x, ly, z, Block::LAVA.default_state.id);
                    }
                }
            }
            h.ack_all_pings();

            let start_y = f64::from(floor_y + 1);
            let tp = CPlayerPosition::new(
                VarInt(130 + depth),
                Vector3::new(8.5, start_y, 8.5),
                Vector3::new(0.0, 0.0, 0.0),
                0.0,
                0.0,
                Vec::new(),
            );
            h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
            h.ack_all_pings();
            let mut all_fx = h.confirm_teleport(130 + depth, 8.5, start_y, 8.5, 0.0, 0.0);
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.setback.post_teleport_grace_ticks = 0;
            }

            // Swim forward (+Z) and bob upward in lava for 12 ticks, including Pumpkin's
            // DamageType::LAVA `CEntityVelocity` hurt sync packet on tick 5!
            send_full_input(&mut h, true, false, false, false, true, false, false);
            let mut y = start_y;
            let mut z = 8.5_f64;
            let mut vy = 0.0_f64;
            let mut vz = 0.0_f64;
            let lava_top = 64.0 + f64::from(8.0_f32 / 9.0_f32);

            for tick in 0..12_usize {
                reset_timer(&mut h);
                if tick == 5 {
                    let hurt_vel = pumpkin_protocol::java::client::play::CEntityVelocity::new(
                        VarInt(100),
                        Vector3::new(0.0, vy, vz),
                    );
                    h.send_outbound(
                        clientbound::play::SET_ENTITY_MOTION.0,
                        &enc(&hurt_vel, V2641),
                    );
                    h.ack_all_pings();
                    let q = grimac_core::checks::velocity::round_trip_lp_vector(Vec3d::new(0.0, vy, vz));
                    vy = q.y;
                    vz = q.z;
                }

                // Vanilla `LivingEntity.aiStep` zeroes tiny velocity components (`< 0.003`) BEFORE fluid inputs!
                if vy.abs() < 0.003 {
                    vy = 0.0;
                }
                if vz.abs() < 0.003 {
                    vz = 0.0;
                }

                // Vanilla lava physics:
                // 1) Space adds +0.04f, W adds +0.02f * 0.98f along +Z
                let fluid_h = (lava_top - y).max(0.0);
                if tick >= 1 {
                    vy += f64::from(0.04_f32);
                }
                vz += f64::from(0.02_f32) * f64::from(0.98_f32);
                let mut next_y = y + vy;
                let grounded = if next_y <= start_y {
                    next_y = start_y;
                    true
                } else {
                    false
                };
                y = next_y;
                z += vz;

                let (_, fx) = h.send_pos_ground(8.5, y, z, grounded);
                all_fx.extend(fx);
                let _ = h.send_tick_end();

                // End-of-tick lava drag (`fluid_height <= 0.4` vs `> 0.4`)
                if grounded {
                    vy = 0.0;
                }
                if fluid_h <= 0.4 {
                    vz *= 0.5;
                    vy *= 0.8;
                    vy -= 0.02;
                } else {
                    vz *= 0.5;
                    vy *= 0.5;
                    vy -= 0.02;
                }
            }
            assert_no_false_flags(&h, &all_fx, &format!("m49_lava_depth{depth}_{ver:?}"));
        }
    }
}

// ============================================================================
// M50: Pointed Dripstone — Protocol Remap (NOT Icicle!), Placement & Jump-Exit
// ============================================================================
#[test]
fn m50_pointed_dripstone_land_jump_and_exit() {
    // 50A. Verify 26.3 pointed_dripstone (`33566..=33585`) maps to 26.4.1 `pointed_dripstone` (NOT `icicle`!)
    for cid in 33566_u16..=33585_u16 {
        let mapped = remap_block_state_to_host(JavaMinecraftVersion::V_26_3, cid);
        assert_eq!(
            BlockStateId::new_or_air(mapped).to_block().name,
            "pointed_dripstone",
            "26.3 pointed_dripstone state {cid} must map to 26.4.1 pointed_dripstone, got {}",
            BlockStateId::new_or_air(mapped).to_block().name
        );
    }

    // 50B. Verify `BlockPlaceRule::PointedDripstone` computes exact `VerticalDirection` & `SpeleothemThickness`
    let mut h = SessionHarness::new(
        "m50_dripstone",
        "CaveJumper",
        V2641,
        ViaOrder::Native,
        true,
        None,
        |_| {},
    );
    let drip_item = Item::POINTED_DRIPSTONE.id;
    let place_ctx = grimac_core::data::BlockPlaceContext {
        position: BlockPos::new(8, 63, 8),
        face_id: 1,
        face: Some(pumpkin_data::BlockDirection::Up),
        hand: grimac_core::data::Hand::MainHand,
        cursor: Vec3d::new(0.5, 1.0, 0.5),
        inside_block: false,
        sequence: 1,
        against_state_id: Block::STONE.default_state.id,
        item_id: drip_item,
        is_block: true,
        cancelled: false,
        replace_clicked: false,
    };
    let placed = grimac_core::block_place::predict_placement_versioned(
        &h.rt.players[&h.uuid].world,
        &place_ctx,
        0.0,
        45.0, // looking down => nearest vertical is Down => dripstone points Up
        false,
        false,
        V2641,
    );
    assert!(
        placed.is_some(),
        "Pointed dripstone placement on stone must succeed"
    );
    let Some(outcome) = placed else {
        return;
    };
    assert_eq!(outcome.primary_pos, BlockPos::new(8, 64, 8));
    let pb = outcome.primary_state.to_block();
    assert_eq!(pb.name, "pointed_dripstone");
    assert_eq!(
        pb.get_property(outcome.primary_state, pumpkin_data::PropertyKey::VerticalDirection),
        Some(Property::VerticalDirection(
            pumpkin_data::block_properties::VerticalDirection::Up
        ))
    );
    assert_eq!(
        pb.get_property(outcome.primary_state, pumpkin_data::PropertyKey::Thickness),
        Some(Property::Thickness(
            pumpkin_data::block_properties::SpeleothemThickness::Tip
        ))
    );

    // 50C. Place upward pointed dripstone tip at (8, 64, 8), land on its offset top,
    //      then jump UP (`vy = 0.42`) and move horizontally OFF it!
    send_block_update(&mut h, 8, 64, 8, outcome.primary_state);
    h.ack_all_pings();

    // Read exact offset collision box directly for the pointed dripstone at (8, 64, 8)
    let drip_pos = BlockPos::new(8, 64, 8);
    let drip_boxes: Vec<grimac_core::math::Aabb> = outcome
        .primary_state
        .to_state()
        .get_block_collision_shapes_at(&drip_pos)
        .map(|s| grimac_core::math::Aabb::from_pumpkin(s).offset(8.0, 64.0, 8.0))
        .collect();
    assert!(!drip_boxes.is_empty(), "Pointed dripstone must have non-empty collision box");
    let top_y = drip_boxes.iter().map(|b| b.max_y).fold(64.0_f64, f64::max);
    let cx = f64::midpoint(drip_boxes[0].min_x, drip_boxes[0].max_x);
    let cz = f64::midpoint(drip_boxes[0].min_z, drip_boxes[0].max_z);
    let drip_max_z = drip_boxes[0].max_z;

    let tp = CPlayerPosition::new(
        VarInt(140),
        Vector3::new(cx, top_y, cz),
        Vector3::new(0.0, 0.0, 0.0),
        0.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
    h.ack_all_pings();
    let mut all_fx = h.confirm_teleport(140, cx, top_y, cz, 0.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
    }

    // Stand 2 ticks on tip, then jump up and move off horizontally (+Z)
    for _ in 0..2 {
        reset_timer(&mut h);
        let (_, fx) = h.send_pos_ground(cx, top_y, cz, true);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
    }

    h.send_input(true, true, false);
    let mut y = top_y;
    let mut z = cz;
    let mut vy = f64::from(0.42_f32);
    let mut vz = f64::from(0.1_f32) * f64::from(0.98_f32);
    for tick in 0..8_usize {
        reset_timer(&mut h);
        if tick > 0 {
            vz += f64::from(0.02_f32) * f64::from(0.98_f32);
        }
        let next_y = y + vy;
        let (ny, grounded) = if next_y <= 64.0 && z > drip_max_z + 0.3 {
            vy = 0.0;
            (64.0, true)
        } else {
            vy = (vy - 0.08) * f64::from(0.98_f32);
            (next_y, false)
        };
        y = ny;
        z += vz;
        let (_, fx) = h.send_pos_ground(cx, y, z, grounded);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        vz *= if tick == 0 || grounded {
            f64::from(0.6_f32) * f64::from(0.91_f32)
        } else {
            f64::from(0.91_f32)
        };
        if tick == 0 {
            h.send_input(true, false, false);
        }
    }
    assert_no_false_flags(&h, &all_fx, "m50_pointed_dripstone_jump_and_exit");
}

// ============================================================================
// M51: Spawn Protection — Mining Dirt Reverted by Server Must NOT Flag
//      `AirLiquidBreak (block=air)`, While Real Air Mining STILL Flags!
// ============================================================================
#[test]
fn m51_spawn_protection_mine_dirt_no_air_break() {
    let mut h = SessionHarness::new(
        "m51_spawn_protect",
        "SpawnMiner",
        V2641,
        ViaOrder::Native,
        true,
        None,
        |_| {},
    );
    // Place DIRT at (8, 64, 10) right in front of player at (8.5, 64.0, 8.5)
    send_block_update(&mut h, 8, 64, 10, Block::DIRT.default_state.id);
    h.ack_all_pings();

    let mut all_fx = Vec::new();
    // 51A. Player mines dirt (StartedDigging seq=1 -> FinishedDigging seq=2)
    let start1 = SPlayerAction {
        status: VarInt(0),
        position: BlockPos::new(8, 64, 10),
        face: 2, // North
        sequence: VarInt(1),
    };
    let (c1, fx1) = h.send_inbound_raw(serverbound::play::PLAYER_ACTION.0, &enc(&start1, V2641));
    assert!(!c1);
    all_fx.extend(fx1);

    let finish1 = SPlayerAction {
        status: VarInt(2),
        position: BlockPos::new(8, 64, 10),
        face: 2,
        sequence: VarInt(2),
    };
    let (c2, fx2) = h.send_inbound_raw(serverbound::play::PLAYER_ACTION.0, &enc(&finish1, V2641));
    assert!(!c2);
    all_fx.extend(fx2);

    // Server (Spawn Protection) rejects break: sends BLOCK_UPDATE(DIRT) + BLOCK_CHANGED_ACK(seq=2)
    send_block_update(&mut h, 8, 64, 10, Block::DIRT.default_state.id);
    let mut ack_buf = Vec::new();
    assert!(ack_buf.write_var_int(&VarInt(2)).is_ok());
    h.send_outbound(clientbound::play::BLOCK_CHANGED_ACK.0, &ack_buf);

    // BEFORE PONG returns (continuous hold-click race!), player immediately mines (8, 64, 10) again!
    let start2 = SPlayerAction {
        status: VarInt(0),
        position: BlockPos::new(8, 64, 10),
        face: 2,
        sequence: VarInt(3),
    };
    let (c3, fx3) = h.send_inbound_raw(serverbound::play::PLAYER_ACTION.0, &enc(&start2, V2641));
    assert!(!c3, "Legit re-dig inside spawn protection must not be cancelled");
    all_fx.extend(fx3);

    h.ack_all_pings();
    assert_eq!(
        h.rt.players[&h.uuid].world.get_block(8, 64, 10).name,
        "dirt",
        "After BLOCK_CHANGED_ACK PONG, dirt must be restored in CompensatedWorld"
    );
    assert_no_false_flags(&h, &all_fx, "m51_spawn_protection_legit_dirt");

    // 51B. Real cheat verification: mining actual AIR at (8, 65, 10) MUST still flag AirLiquidBreak!
    let air_dig = SPlayerAction {
        status: VarInt(0),
        position: BlockPos::new(8, 65, 10),
        face: 2,
        sequence: VarInt(4),
    };
    let (air_cancel, air_fx) =
        h.send_inbound_raw(serverbound::play::PLAYER_ACTION.0, &enc(&air_dig, V2641));
    let logs = h.rt.datastore.recent_logs(1, 20).0;
    let flagged_air = air_cancel
        || air_fx.iter().any(|e| {
            matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("AirLiquidBreak"))
        })
        || logs.iter().any(|l| l.check_name == "AirLiquidBreak");
    assert!(
        flagged_air,
        "Real air mining must STILL trigger AirLiquidBreak! logs={logs:?}, fx={air_fx:?}"
    );
}

// ============================================================================
// M52: Falling Blocks (Sand, Gravel, Concrete Powder) + Soul Sand Under Feet
// ============================================================================
#[test]
fn m52_falling_block_on_soul_sand() {
    let mut h = SessionHarness::new(
        "m52_falling_soul_sand",
        "SoulWalker",
        V2641,
        ViaOrder::Native,
        true,
        None,
        |_| {},
    );

    // 3x3 Soul Sand floor at y = 63 (top collision y = 63.875)
    for x in 7..=9 {
        for z in 7..=11 {
            send_block_update(&mut h, x, 63, z, Block::SOUL_SAND.default_state.id);
        }
    }
    h.ack_all_pings();

    // Teleport player onto Soul Sand at y = 63.875
    let tp = CPlayerPosition::new(
        VarInt(150),
        Vector3::new(8.5, 63.875, 8.5),
        Vector3::new(0.0, 0.0, 0.0),
        0.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
    h.ack_all_pings();
    let mut all_fx = h.confirm_teleport(150, 8.5, 63.875, 8.5, 0.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
    }

    // 52A. Attempting to place Sand onto Soul Sand directly under player's feet (intersecting legs)
    //      must NOT insert a ghost solid Sand block inside the player's bounding box!
    //      Look down at the Soul Sand block at (8, 63, 8) just like a real vanilla client so RotationPlace passes.
    reset_timer(&mut h);
    let (_, fx_look) = h.send_pos_rot(8.5, 63.875, 8.5, 0.0, 85.0, true);
    all_fx.extend(fx_look);
    let _ = h.send_tick_end();
    send_set_player_inventory_slot(&mut h, 0, ItemStack::new(16, &Item::SAND));
    let use_under_feet = pumpkin_protocol::java::server::play::SUseItemOn {
        hand: VarInt(0),
        position: BlockPos::new(8, 63, 8),
        face: VarInt(1), // Up -> targets (8, 64, 8), which intersects player_bb [63.875..65.675]!
        cursor_pos: Vector3::new(0.5_f32, 1.0_f32, 0.5_f32),
        inside_block: false,
        is_against_world_border: false,
        sequence: VarInt(1),
    };
    let (_, fx_u) =
        h.send_inbound_raw(serverbound::play::USE_ITEM_ON.0, &enc(&use_under_feet, V2641));
    all_fx.extend(fx_u);
    assert_eq!(
        h.rt.players[&h.uuid].world.get_block(8, 64, 8).name,
        "air",
        "Entity-intersecting placement on Soul Sand must NOT predict a ghost solid block!"
    );

    // 52B. Sand, Gravel, and Red Concrete Powder falling onto/beside Soul Sand while player walks!
    let mut z = 8.5_f64;
    let mut vz = 0.0_f64;
    let soul_drag = f64::from(0.6_f32) * f64::from(0.91_f32);
    let falling_blocks = [
        (Block::SAND.default_state.id, 401_i32),
        (Block::GRAVEL.default_state.id, 402_i32),
        (Block::RED_CONCRETE_POWDER.default_state.id, 403_i32),
    ];

    h.send_input(true, false, false);
    for (idx, (blk_sid, fb_eid)) in falling_blocks.into_iter().enumerate() {
        // Server spawns block at y = 66, then converts to AIR + FALLING_BLOCK entity, then breaks/lands
        send_block_update(&mut h, 8, 66, 9, blk_sid);
        h.ack_all_pings();

        send_block_update(&mut h, 8, 66, 9, BlockStateId::AIR);
        let fb_spawn = CSpawnEntity::new(
            VarInt(fb_eid),
            Uuid::from_u128(fb_eid as u128),
            VarInt(i32::from(EntityType::FALLING_BLOCK.id)),
            Vector3::new(8.5, 66.0, 9.5),
            0.0,
            0.0,
            0.0,
            VarInt(i32::from(blk_sid.as_u16())),
            Vector3::new(0.0, -0.04, 0.0),
        );
        h.send_outbound(clientbound::play::ADD_ENTITY.0, &enc(&fb_spawn, V2641));
        // Walk 2 ticks BEFORE PONG returns (testing ping-before-schedule on BLOCK_UPDATE!)
        for _ in 0..2 {
            reset_timer(&mut h);
            // Vanilla `Entity.move`: apply input accel, move, THEN apply Soul Sand speed factor (0.4) & drag!
            vz += f64::from(0.1_f32) * f64::from(0.98_f32);
            z += vz;
            let (_, fx) = h.send_pos_ground(8.5, 63.875, z, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= 0.4;
            vz *= soul_drag;
        }
        h.ack_all_pings();

        // Falling block lands adjacent at (9, 64, 9 + idx as i32) and triggers PointThreeEstimator
        send_block_update(&mut h, 9, 64, 9 + idx as i32, blk_sid);
        h.ack_all_pings();
        reset_timer(&mut h);
        vz += f64::from(0.1_f32) * f64::from(0.98_f32);
        z += vz;
        let (_, fx) = h.send_pos_ground(8.5, 63.875, z, true);
        all_fx.extend(fx);
        let _ = h.send_tick_end();
        vz *= 0.4;
        vz *= soul_drag;
    }

    assert_no_false_flags(&h, &all_fx, "m52_falling_block_on_soul_sand");
}

// ============================================================================
// M53: Flowing Water — Walking / Wading / Swimming Upstream Against Current
// ============================================================================
#[test]
fn m53_flowing_water_walk_upstream() {
    for (ver, order) in [
        (V2641, ViaOrder::Native),
        (JavaMinecraftVersion::V_26_3, ViaOrder::GrimBeforeVia),
        (V12111, ViaOrder::GrimBeforeVia),
    ] {
        let mut h = SessionHarness::new(
            &format!("m53_upstream_{ver:?}"),
            "SalmonWalker",
            ver,
            order,
            true,
            None,
            |_| {},
        );

        // Build a 1-wide flowing water channel along +Z (z = 6..=13, level 0..=7) at y = 64
        // with stone walls at x = 7 and x = 9 and stone floor at y = 63!
        for z in 6..=13_i32 {
            send_block_update(&mut h, 7, 64, z, Block::STONE.default_state.id);
            send_block_update(&mut h, 9, 64, z, Block::STONE.default_state.id);
            let lvl = (z - 6) as u8;
            let wsid = Block::WATER
                .with_property(Block::WATER.default_state.id, Property::Level(lvl))
                .unwrap_or(Block::WATER.default_state.id);
            send_block_update(&mut h, 8, 64, z, wsid);
        }
        h.ack_all_pings();

        // Confirm flow points strongly along +Z (`flow.z > 0.5`)
        let flow = h.rt.players[&h.uuid]
            .world
            .get_fluid_flow_versioned(8, 64, 9, ver);
        assert!(
            flow.z > 0.5 && flow.x.abs() < 1e-6,
            "Flowing channel must push in +Z on {ver:?}, got {flow:?}"
        );

        // Teleport player into the flowing stream at z = 11.5, facing North (yaw = 180.0 => -Z upstream!)
        let tp = CPlayerPosition::new(
            VarInt(160),
            Vector3::new(8.5, 64.0, 11.5),
            Vector3::new(0.0, 0.0, 0.0),
            180.0,
            0.0,
            Vec::new(),
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
        h.ack_all_pings();
        let mut all_fx = h.confirm_teleport(160, 8.5, 64.0, 11.5, 180.0, 0.0);
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.setback.post_teleport_grace_ticks = 0;
        }

        // Walk UPSTREAM (-Z) against +Z water current for 18 ticks!
        h.send_input(true, false, false);
        let mut z = 11.5_f64;
        let mut vz = 0.0_f64;
        let height_base = if ver >= JavaMinecraftVersion::V_26_3 {
            64.0_f64
        } else {
            64.001_f64
        };
        for _ in 0..18 {
            reset_timer(&mut h);
            // Exact vanilla fluid pushing (`EntityFluidInteraction` / `PlayerBaseTick`):
            // includes `if water_h < 0.4 { flow *= water_h }`, `0.0045` minimum push, and `0.003` cutoff!
            let z0 = grimac_core::math::GrimMath::floor(z - 0.3 + 0.001);
            let z1 = grimac_core::math::GrimMath::ceil(z + 0.3 - 0.001) - 1;
            let mut water_h = 0.0_f64;
            let mut push_z = 0.0_f64;
            let mut count = 0_usize;
            for bz in z0..=z1 {
                let wh = h.rt.players[&h.uuid].world.get_water_fluid_level_at(8, 64, bz);
                if wh > 0.0_f32 {
                    let top = 64.0 + f64::from(wh);
                    if top >= 64.001 {
                        water_h = water_h.max(top - height_base);
                        let mut f = h.rt.players[&h.uuid]
                            .world
                            .get_fluid_flow_versioned(8, 64, bz, ver)
                            .z;
                        if water_h < 0.4 {
                            f *= water_h;
                        }
                        push_z += f;
                        count += 1;
                    }
                }
            }
            if count > 0 && push_z * push_z >= f64::from(1.0E-5_f32) {
                let mut imp = (push_z / count as f64) * 0.014_f64;
                let bump = if ver >= JavaMinecraftVersion::V_26_4 {
                    let next_z = vz + imp;
                    next_z * next_z < 9.0E-6
                        && imp.abs() > f64::from(1.0E-5_f32)
                        && imp.abs() < 0.004_500_000_000_000_000_5
                } else {
                    vz.abs() < 0.003 && imp.abs() < 0.004_500_000_000_000_000_5
                };
                if bump {
                    imp = imp.signum() * 0.004_500_000_000_000_000_5;
                }
                vz += imp;
            }
            if vz.abs() < 0.003 {
                vz = 0.0;
            }
            // Water walking acceleration upstream (-Z, yaw = 180 deg): -0.02 * 0.98
            vz -= f64::from(0.02_f32) * f64::from(0.98_f32);
            z += vz;

            let (_, fx) = h.send_pos_ground(8.5, 64.0, z, true);
            all_fx.extend(fx);
            let _ = h.send_tick_end();
            vz *= f64::from(0.8_f32);
        }
        assert!(
            z < 11.2,
            "Player must make genuine upstream progress against current (z={z:.3}) on {ver:?}"
        );
        assert_no_false_flags(&h, &all_fx, &format!("m53_flowing_water_upstream_{ver:?}"));
    }
}

/// Helper: send a `BLOCK_UPDATE` for a `26.4.1` host `BlockStateId`, automatically translating
/// the wire block state ID when testing `ViaOrder::ViaBeforeGrim`.
fn send_block_update_versioned(
    h: &mut SessionHarness,
    x: i32,
    y: i32,
    z: i32,
    host_state_id: BlockStateId,
) -> bool {
    let out_ver = h.outbound_wire_version();
    let wire_id = if out_ver >= JavaMinecraftVersion::V_26_4 || host_state_id == BlockStateId::AIR {
        host_state_id.as_u16()
    } else {
        let target = host_state_id.as_u16();
        let Some(found) = (1_u16..40_000_u16)
            .find(|&cand| remap_block_state_to_host(out_ver, cand) == target)
        else {
            return false;
        };
        found
    };
    let mut buf = Vec::new();
    let pos = BlockPos::new(x, y, z);
    assert!(buf.write_block_pos(&pos, &out_ver).is_ok());
    assert!(buf.write_var_int(&VarInt(i32::from(wire_id))).is_ok());
    h.send_outbound(clientbound::play::BLOCK_UPDATE.0, &buf);
    true
}

// ============================================================================
// M54: Creative Fly Up Continuously -> Stop Flying -> Drop From Height Onto
//      Flowers, Grass, Snow, Carpets, Slabs & All Non-Full / Partial Blocks
// ============================================================================
#[test]
fn m54_fly_up_and_drop_onto_flowers_grass_and_partial_blocks() {
    let snow_l1 = Block::SNOW
        .with_property(Block::SNOW.default_state.id, Property::Layers(1))
        .unwrap_or(Block::SNOW.default_state.id);
    let snow_l2 = Block::SNOW
        .with_property(Block::SNOW.default_state.id, Property::Layers(2))
        .unwrap_or(Block::SNOW.default_state.id);
    let snow_l4 = Block::SNOW
        .with_property(Block::SNOW.default_state.id, Property::Layers(4))
        .unwrap_or(Block::SNOW.default_state.id);

    // (label, floor_y63_block, plant_or_partial_y64_block, expected_landing_y, climb_ticks)
    // `climb_ticks = 90` reaches ~34 blocks high so the fall takes >30 ticks (expiring
    // `last_flying_status_change` BEFORE touchdown, exercising GroundSpoof, Phase, NoFall & Simulation!).
    let cases: &[(&str, BlockStateId, BlockStateId, f64, usize)] = &[
        ("short_grass", Block::GRASS_BLOCK.default_state.id, Block::SHORT_GRASS.default_state.id, 64.0, 90),
        ("dandelion", Block::GRASS_BLOCK.default_state.id, Block::DANDELION.default_state.id, 64.0, 90),
        ("poppy", Block::GRASS_BLOCK.default_state.id, Block::POPPY.default_state.id, 64.0, 45),
        ("tall_grass", Block::GRASS_BLOCK.default_state.id, Block::TALL_GRASS.default_state.id, 64.0, 45),
        ("wildflowers", Block::GRASS_BLOCK.default_state.id, Block::WILDFLOWERS.default_state.id, 64.0, 45),
        ("leaf_litter", Block::GRASS_BLOCK.default_state.id, Block::LEAF_LITTER.default_state.id, 64.0, 45),
        ("snow_layer_1", Block::GRASS_BLOCK.default_state.id, snow_l1, 64.0, 90),
        ("snow_layer_2", Block::GRASS_BLOCK.default_state.id, snow_l2, 64.125, 45),
        ("snow_layer_4", Block::GRASS_BLOCK.default_state.id, snow_l4, 64.375, 45),
        ("white_carpet", Block::GRASS_BLOCK.default_state.id, Block::WHITE_CARPET.default_state.id, 64.0625, 90),
        ("moss_carpet", Block::GRASS_BLOCK.default_state.id, Block::MOSS_CARPET.default_state.id, 64.0625, 45),
        ("oak_slab", Block::STONE.default_state.id, Block::OAK_SLAB.default_state.id, 64.5, 90),
        ("flower_pot", Block::STONE.default_state.id, Block::FLOWER_POT.default_state.id, 64.375, 45),
        ("lily_pad", Block::STONE.default_state.id, Block::LILY_PAD.default_state.id, 64.09375, 45),
        ("big_dripleaf", Block::GRASS_BLOCK.default_state.id, Block::BIG_DRIPLEAF.default_state.id, 64.9375, 45),
        ("azalea", Block::GRASS_BLOCK.default_state.id, Block::AZALEA.default_state.id, 65.0, 45),
        ("sweet_berry_bush", Block::GRASS_BLOCK.default_state.id, Block::SWEET_BERRY_BUSH.default_state.id, 64.0, 45),
        ("farmland", Block::FARMLAND.default_state.id, BlockStateId::AIR, 63.9375, 90),
        ("dirt_path", Block::DIRT_PATH.default_state.id, BlockStateId::AIR, 63.9375, 45),
        ("soul_sand", Block::SOUL_SAND.default_state.id, BlockStateId::AIR, 63.875, 45),
    ];

    for (ver, order) in [
        (V2641, ViaOrder::Native),
        (V12111, ViaOrder::GrimBeforeVia),
        (V12111, ViaOrder::ViaBeforeGrim),
        (V1214, ViaOrder::GrimBeforeVia),
    ] {
        let mut h = SessionHarness::new(
            &format!("m54_fly_drop_{ver:?}_{order:?}"),
            "SkyDropper",
            ver,
            order,
            true,
            None,
            |_| {},
        );
        let ver_in = h.inbound_wire_version();
        let mut all_fx = Vec::new();

        // Grant creative flight ability (`allow_flying = 0x04`).
        let grant_fly = CPlayerAbilities::new(0x04, 0.05, 0.1);
        h.send_outbound(clientbound::play::PLAYER_ABILITIES.0, &enc(&grant_fly, V2641));
        // Toggle flight immediately BEFORE PONG returns -> must NOT false-flag `BadPacketsI`!
        let (c_imm, fx_imm) = h.send_inbound_raw(
            serverbound::play::PLAYER_ABILITIES.0,
            &enc(&SPlayerAbilities::new(0x02, None, None), ver_in),
        );
        assert!(
            !c_imm,
            "Immediate fly toggle after CPlayerAbilities(allow_flying) must not cancel ({ver:?}/{order:?})"
        );
        all_fx.extend(fx_imm);
        h.ack_all_pings();
        // Turn flight back off cleanly before entering the block loop
        let (_, fx_off0) = h.send_inbound_raw(
            serverbound::play::PLAYER_ABILITIES.0,
            &enc(&SPlayerAbilities::new(0x00, None, None), ver_in),
        );
        all_fx.extend(fx_off0);

        for (idx, &(label, floor_sid, top_sid, landing_y, climb_ticks)) in cases.iter().enumerate() {
            // Skip blocks that did not exist on 1.21.4 when testing ViaBeforeGrim
            if !send_block_update_versioned(&mut h, 8, 63, 8, floor_sid) {
                continue;
            }
            if !send_block_update_versioned(&mut h, 8, 64, 8, top_sid) {
                continue;
            }
            let _ = send_block_update_versioned(&mut h, 8, 65, 8, BlockStateId::AIR);
            h.ack_all_pings();

            // Place player squarely standing on top of the landing surface
            let tp_id = 500 + idx as i32;
            let tp = CPlayerPosition::new(
                VarInt(tp_id),
                Vector3::new(8.5, landing_y, 8.5),
                Vector3::new(0.0, 0.0, 0.0),
                0.0,
                0.0,
                Vec::new(),
            );
            h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
            h.ack_all_pings();
            all_fx.extend(h.confirm_teleport(tp_id, 8.5, landing_y, 8.5, 0.0, 0.0));
            if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
                gp.setback.post_teleport_grace_ticks = 0;
            }

            // 1. Start flying (`SPlayerAbilities(0x02)`) and climb continuously with NO idle ticks!
            let (_, fx_fly_on) = h.send_inbound_raw(
                serverbound::play::PLAYER_ABILITIES.0,
                &enc(&SPlayerAbilities::new(0x02, None, None), ver_in),
            );
            all_fx.extend(fx_fly_on);
            // Simulate PumpkinMC echoing `CPlayerAbilities(can_fly | is_flying)`
            let echo_on = CPlayerAbilities::new(0x06, 0.05, 0.1);
            h.send_outbound(clientbound::play::PLAYER_ABILITIES.0, &enc(&echo_on, V2641));
            h.ack_all_pings();

            let mut y = landing_y;
            let mut vy = 0.0_f64;
            h.send_input(false, true, false);
            for _ in 0..climb_ticks {
                reset_timer(&mut h);
                vy += f64::from(0.05_f32 * 3.0_f32);
                y += vy;
                let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
                all_fx.extend(fx);
                let _ = h.send_tick_end();
                vy *= 0.6;
            }

            // Verify `bounding_box` and `last_known_good_position` tracked the player up while flying!
            let bb_min_y = h.rt.players[&h.uuid].physics.bounding_box.min_y;
            assert!(
                (bb_min_y - y).abs() < 1e-6,
                "bounding_box must stay synced while flying ({label}, {ver:?}): bb_min_y={bb_min_y} vs y={y}"
            );
            let lkg_y = h.rt.players[&h.uuid]
                .setback
                .last_known_good_position
                .as_ref()
                .map_or(0.0, |p| p.pos.y);
            assert!(
                (lkg_y - y).abs() < 1e-6,
                "last_known_good_position must update while flying ({label}, {ver:?}): lkg_y={lkg_y} vs y={y}"
            );

            // Release Space for 3 flying ticks (still moving >0.0002, NO idle tick).
            // On odd indices, also tap Shift for 1 tick so Drop Tick 1 starts with `vy < 0`
            // (directly catching any stale ground-level `bounding_box` on the very first drop tick!).
            h.send_input(false, false, false);
            for _ in 0..3 {
                reset_timer(&mut h);
                y += vy;
                let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
                all_fx.extend(fx);
                let _ = h.send_tick_end();
                vy *= 0.6;
            }
            if idx % 2 == 1 {
                reset_timer(&mut h);
                vy -= f64::from(0.05_f32 * 3.0_f32);
                y += vy;
                let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
                all_fx.extend(fx);
                let _ = h.send_tick_end();
                vy *= 0.6;
            }

            // 2. Stop flying (`SPlayerAbilities(0x00)`) and drop straight onto the non-full block!
            let (_, fx_fly_off) = h.send_inbound_raw(
                serverbound::play::PLAYER_ABILITIES.0,
                &enc(&SPlayerAbilities::new(0x00, None, None), ver_in),
            );
            all_fx.extend(fx_fly_off);
            let echo_off = CPlayerAbilities::new(0x04, 0.05, 0.1);
            h.send_outbound(clientbound::play::PLAYER_ABILITIES.0, &enc(&echo_off, V2641));
            h.ack_all_pings();

            let mut landed = false;
            let mut fall_ticks = 0_usize;
            for _ in 0..160 {
                reset_timer(&mut h);
                if vy.abs() < 0.003 {
                    vy = 0.0;
                }
                let prev_y = y;
                let next_y = y + vy;
                let on_ground = next_y <= landing_y;
                if on_ground {
                    y = landing_y;
                } else {
                    y = next_y;
                }
                if (y - prev_y).abs() > 0.0002 {
                    let (_, fx) = h.send_pos_ground(8.5, y, 8.5, on_ground);
                    all_fx.extend(fx);
                } else if on_ground {
                    let st = SSetPlayerGround {
                        on_ground: true,
                        horizontal_collision: false,
                    };
                    let (_, fx) = h.send_inbound_raw(
                        serverbound::play::MOVE_PLAYER_STATUS_ONLY.0,
                        &enc(&st, ver_in),
                    );
                    all_fx.extend(fx);
                }
                let _ = h.send_tick_end();
                fall_ticks += 1;
                if on_ground {
                    vy = 0.0;
                    vy = (vy - 0.08) * f64::from(0.98_f32);
                    landed = true;
                    break;
                }
                vy = (vy - 0.08) * f64::from(0.98_f32);
            }
            assert!(
                landed,
                "Player must have landed on {label} ({ver:?}/{order:?}), y={y}"
            );
            if climb_ticks >= 90 {
                assert!(
                    fall_ticks > 30,
                    "Long drop onto {label} must exceed 30 ticks so last_flying_status_change expires (ticks={fall_ticks})"
                );
            }

            // 3. Post-landing camera rotations (`MOVE_PLAYER_ROT` with `on_ground = true` -> exercises `NoFall`!)
            for rot_i in 1..=3 {
                reset_timer(&mut h);
                let rot_pkt = SPlayerRotation {
                    yaw: (rot_i as f32) * 15.0,
                    pitch: 20.0,
                    ground: true,
                    horizontal_collision: false,
                };
                let (_, fx_rot) =
                    h.send_inbound_raw(serverbound::play::MOVE_PLAYER_ROT.0, &enc(&rot_pkt, ver_in));
                all_fx.extend(fx_rot);
                let _ = h.send_tick_end();
            }

            assert_no_false_flags(
                &h,
                &all_fx,
                &format!("m54_fly_drop_{label}_{ver:?}_{order:?}"),
            );
        }
    }
}

// ============================================================================
// M55: Creative Fly Down Auto-Touchdown (Custom fly_speed) + Real Cheat Guard
// ============================================================================
#[test]
fn m55_fly_down_touchdown_and_real_cheat_detection_after_drop() {
    let snow_l2 = Block::SNOW
        .with_property(Block::SNOW.default_state.id, Property::Layers(2))
        .unwrap_or(Block::SNOW.default_state.id);

    let mut h = SessionHarness::new(
        "m55_fly_down_touchdown",
        "TouchdownTester",
        V2641,
        ViaOrder::Native,
        true,
        None,
        |_| {},
    );
    let mut all_fx = Vec::new();

    // 55A. Grant flight with custom `fly_speed = 0.1` (2x vanilla default) and verify decoding!
    let custom_fly = CPlayerAbilities::new(0x04, 0.1, 0.1);
    h.send_outbound(clientbound::play::PLAYER_ABILITIES.0, &enc(&custom_fly, V2641));
    h.ack_all_pings();
    assert!(
        (h.rt.players[&h.uuid].physics.fly_speed - 0.1_f32).abs() < 1e-6,
        "CPlayerAbilities must update physics.fly_speed"
    );

    let surfaces: &[(&str, BlockStateId, f64)] = &[
        ("short_grass", Block::SHORT_GRASS.default_state.id, 64.0),
        ("dandelion", Block::DANDELION.default_state.id, 64.0),
        ("white_carpet", Block::WHITE_CARPET.default_state.id, 64.0625),
        ("snow_layer_2", snow_l2, 64.125),
        ("oak_slab", Block::OAK_SLAB.default_state.id, 64.5),
    ];

    for (idx, &(label, top_sid, landing_y)) in surfaces.iter().enumerate() {
        send_block_update(&mut h, 8, 63, 8, Block::GRASS_BLOCK.default_state.id);
        send_block_update(&mut h, 8, 64, 8, top_sid);
        h.ack_all_pings();

        let tp_id = 600 + idx as i32;
        let tp = CPlayerPosition::new(
            VarInt(tp_id),
            Vector3::new(8.5, 80.0, 8.5),
            Vector3::new(0.0, 0.0, 0.0),
            0.0,
            0.0,
            Vec::new(),
        );
        h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp, V2641));
        h.ack_all_pings();
        all_fx.extend(h.confirm_teleport(tp_id, 8.5, 80.0, 8.5, 0.0, 0.0));
        if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
            gp.setback.post_teleport_grace_ticks = 0;
        }

        // Start flying and hover 2 idle ticks at y = 80.0 (updates bounding_box to mid-air y = 80.0)
        let (_, fx_on) = h.send_inbound_raw(
            serverbound::play::PLAYER_ABILITIES.0,
            &enc(&SPlayerAbilities::new(0x02, None, None), V2641),
        );
        all_fx.extend(fx_on);
        for _ in 0..2 {
            reset_timer(&mut h);
            let (_, fx_te) = h.send_tick_end();
            all_fx.extend(fx_te);
        }

        // Fly continuously DOWN holding Shift (`vy -= fly_speed * 3.0`, drag `0.6`) until touching `landing_y`!
        let mut y = 80.0_f64;
        let mut vy = 0.0_f64;
        let mut touched = false;
        for _ in 0..80 {
            reset_timer(&mut h);
            vy -= f64::from(0.1_f32 * 3.0_f32);
            let next_y = y + vy;
            if next_y <= landing_y {
                y = landing_y;
                // Exact vanilla `LocalPlayer.aiStep()` touchdown order:
                // sends `SPlayerAbilities(flying = false)` BEFORE `MOVE_PLAYER_POS(on_ground = true)`!
                let (_, fx_off) = h.send_inbound_raw(
                    serverbound::play::PLAYER_ABILITIES.0,
                    &enc(&SPlayerAbilities::new(0x00, None, None), V2641),
                );
                all_fx.extend(fx_off);
                let (_, fx_pos) = h.send_pos_ground(8.5, y, 8.5, true);
                all_fx.extend(fx_pos);
                let _ = h.send_tick_end();
                touched = true;
                break;
            }
            y = next_y;
            let (_, fx_pos) = h.send_pos_ground(8.5, y, 8.5, false);
            all_fx.extend(fx_pos);
            let _ = h.send_tick_end();
            vy *= 0.6;
        }
        assert!(touched, "Must touch down on {label}");
        assert_no_false_flags(&h, &all_fx, &format!("m55_fly_down_touchdown_{label}"));
    }

    // 55B. Revoke flight (`can_fly = false`) and verify real Survival Fly & NoFall STILL flag!
    let revoke_fly = CPlayerAbilities::new(0x00, 0.05, 0.1);
    h.send_outbound(clientbound::play::PLAYER_ABILITIES.0, &enc(&revoke_fly, V2641));
    h.ack_all_pings();

    let tp_surv = CPlayerPosition::new(
        VarInt(650),
        Vector3::new(8.5, 64.5, 8.5),
        Vector3::new(0.0, 0.0, 0.0),
        0.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_surv, V2641));
    h.ack_all_pings();
    let _ = h.confirm_teleport(650, 8.5, 64.5, 8.5, 0.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
    }

    let mut cheat_fx = Vec::new();
    let mut y = 64.5_f64;
    for _ in 0..10 {
        reset_timer(&mut h);
        y += 0.4;
        let (_, fx) = h.send_pos_ground(8.5, y, 8.5, false);
        cheat_fx.extend(fx);
        let _ = h.send_tick_end();
    }
    let logs = h.rt.datastore.recent_logs(1, 30).0;
    let flagged_sim = cheat_fx.iter().any(|e| {
        matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("Simulation"))
    }) || logs.iter().any(|l| l.check_name == "Simulation");
    assert!(
        flagged_sim,
        "Real Survival Fly after revoking creative flight MUST still flag Simulation!"
    );

    // Real NoFall spoof high in mid-air (`y = 75.0`, `MOVE_PLAYER_ROT` claiming `on_ground = true`)
    let tp_air = CPlayerPosition::new(
        VarInt(651),
        Vector3::new(8.5, 75.0, 8.5),
        Vector3::new(0.0, 0.0, 0.0),
        0.0,
        0.0,
        Vec::new(),
    );
    h.send_outbound(clientbound::play::PLAYER_POSITION.0, &enc(&tp_air, V2641));
    h.ack_all_pings();
    let _ = h.confirm_teleport(651, 8.5, 75.0, 8.5, 0.0, 0.0);
    if let Some(gp) = h.rt.players.get_mut(&h.uuid) {
        gp.setback.post_teleport_grace_ticks = 0;
        gp.setback.block_offsets = false;
    }
    let mut nofall_fx = Vec::new();
    for i in 1..=4 {
        reset_timer(&mut h);
        let rot = SPlayerRotation {
            yaw: (i as f32) * 10.0,
            pitch: 0.0,
            ground: true,
            horizontal_collision: false,
        };
        let (_, fx) =
            h.send_inbound_raw(serverbound::play::MOVE_PLAYER_ROT.0, &enc(&rot, V2641));
        nofall_fx.extend(fx);
        let _ = h.send_tick_end();
    }
    let logs2 = h.rt.datastore.recent_logs(1, 30).0;
    let flagged_nofall = nofall_fx.iter().any(|e| {
        matches!(e, SideEffect::BroadcastAlert { message, .. } if message.contains("NoFall"))
    }) || logs2.iter().any(|l| l.check_name == "NoFall");
    assert!(
        flagged_nofall,
        "Real mid-air NoFall ground spoof MUST still flag NoFall!"
    );
}
