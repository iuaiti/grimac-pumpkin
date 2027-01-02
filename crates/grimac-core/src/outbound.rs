//! Zero-panic Java `26.4.1` outbound (`clientbound::play`) packet decoders backed by
//! PumpkinMC's exact wire layout and `pumpkin_data` registries.

use pumpkin_data::data_component::DataComponent;
use pumpkin_data::data_component_impl::{
    AttackRangeImpl, ConsumableImpl, EnchantmentsImpl, EquipmentSlot, EquippableImpl, GliderImpl,
    MaxDamageImpl, MinimumAttackChargeImpl, UseEffectsImpl,
};
use pumpkin_data::dimension::Dimension;
use pumpkin_data::enchantment::Enchantment;
use pumpkin_data::entity::EntityType;
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::meta_data_type::MetaDataType;
use pumpkin_protocol::ServerPacket;
use pumpkin_protocol::codec::item_stack_seralizer::ItemStackSerializer;
use pumpkin_protocol::codec::lp_vector_3d::LpVector3d;
use pumpkin_protocol::java::client::play::CRespawn;
use pumpkin_protocol::ser::{NetworkReadExt, NetworkReadSliceExt};
use pumpkin_util::GameMode;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::version::JavaMinecraftVersion;
use uuid::Uuid;

use crate::data::RelativeFlags;
use crate::entities::{AttributeModifier, EntityKind, ModifierOp, TrackedItem};
use crate::math::Vec3d;
use crate::world::{ChunkColumn, ChunkSection};

const VERSION: JavaMinecraftVersion = JavaMinecraftVersion::V_26_4_1;
const MAX_MULTI_BLOCK_UPDATES: i32 = 4096;
const MAX_ENTITY_BATCH: i32 = 65_536;
const MAX_ATTRIBUTES_PER_PACKET: i32 = 256;
const MAX_MODIFIERS_PER_ATTR: i32 = 256;
const MAX_CONTAINER_SLOTS: i32 = 256;

/// Decoded `ADD_ENTITY` payload.
#[derive(Debug, Clone)]
pub struct DecodedSpawnEntity {
    pub entity_id: i32,
    pub uuid: Uuid,
    pub entity_type_id: i32,
    pub kind: EntityKind,
    pub width: f32,
    pub height: f32,
    pub pos: Vec3d,
    pub velocity: Vec3d,
    pub yaw: f32,
    pub pitch: f32,
    pub data: i32,
}

/// Decoded `MOVE_ENTITY_POS` / `MOVE_ENTITY_POS_ROT` payload (`26.3+`/`26.4.1`).
#[derive(Debug, Clone, Copy)]
pub struct DecodedEntityMove {
    pub entity_id: i32,
    pub dx: f64,
    pub dy: f64,
    pub dz: f64,
    pub yaw: Option<f32>,
    pub pitch: Option<f32>,
    pub on_ground: bool,
    pub steps: i32,
}

/// Decoded `TELEPORT_ENTITY` payload.
#[derive(Debug, Clone, Copy)]
pub struct DecodedEntityTeleport {
    pub entity_id: i32,
    pub pos: Vec3d,
    pub delta: Vec3d,
    pub yaw: f32,
    pub pitch: f32,
    pub flags: RelativeFlags,
    pub on_ground: bool,
}

/// Decoded `ENTITY_POSITION_SYNC` payload (`26.4.1`).
#[derive(Debug, Clone, Copy)]
pub struct DecodedEntityPosSync {
    pub entity_id: i32,
    pub path_steps: i32,
    pub pos: Vec3d,
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub on_ground: bool,
}

/// Decoded attribute snapshot entry inside `UPDATE_ATTRIBUTES`.
#[derive(Debug, Clone)]
pub struct DecodedAttribute {
    pub attr_id: i32,
    pub base: f64,
    pub modifiers: Vec<AttributeModifier>,
}

/// Decoded `EXPLODE` metadata (`1.21.4`..=`26.4.1`; `<= 26.3` also carries optional knockback impulse).
#[derive(Debug, Clone, Copy)]
pub struct DecodedExplode {
    pub center: Vec3d,
    pub radius: f32,
    pub block_count: i32,
    pub knockback: Option<Vec3d>,
}

/// Decoded `INITIALIZE_BORDER` payload.
#[derive(Debug, Clone, Copy)]
pub struct DecodedInitBorder {
    pub center_x: f64,
    pub center_z: f64,
    pub old_diameter: f64,
    pub new_diameter: f64,
    pub speed_ticks: i64,
}

/// Subset of `SET_ENTITY_DATA` fields needed by GrimAC prediction & combat hitboxes.
#[derive(Debug, Clone, Copy, Default)]
pub struct MetadataPatch {
    pub is_gliding: Option<bool>,
    pub is_swimming: Option<bool>,
    pub is_sprinting: Option<bool>,
    pub has_gravity: Option<bool>,
    pub frozen_ticks: Option<i32>,
    pub is_riptide: Option<bool>,
    pub active_use: Option<(bool, bool)>,
    pub health: Option<f32>,
    pub slime_size: Option<i32>,
    /// Firework rocket `ATTACHED_TO_TARGET` (index `9`, `OPTIONAL_UNSIGNED_INT`).
    pub attached_entity_id: Option<i32>,
    /// LivingEntity `SLEEPING_POS_ID` (index `14`, `OPTIONAL_BLOCK_POS`).
    pub sleeping_pos: Option<Option<(f64, f64, f64)>>,
}

impl MetadataPatch {
    #[must_use]
    pub const fn has_any(&self) -> bool {
        self.is_gliding.is_some()
            || self.is_swimming.is_some()
            || self.is_sprinting.is_some()
            || self.has_gravity.is_some()
            || self.frozen_ticks.is_some()
            || self.is_riptide.is_some()
            || self.active_use.is_some()
            || self.health.is_some()
            || self.slime_size.is_some()
            || self.attached_entity_id.is_some()
            || self.sleeping_pos.is_some()
    }
}

/// Decoded `BLOCK_EVENT` payload (pistons, shulker boxes).
#[derive(Debug, Clone, Copy)]
pub struct DecodedBlockEvent {
    pub pos: BlockPos,
    pub action_id: u8,
    pub action_param: u8,
    pub block_id: u16,
}

/// Decode `BLOCK_EVENT` across `1.21.4..=26.4.1`.
pub fn decode_block_event_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<DecodedBlockEvent> {
    let pos = buf.get_block_pos(&wire_version).ok()?;
    let action_id = buf.get_u8().ok()?;
    let action_param = buf.get_u8().ok()?;
    let block_id = buf.get_var_int().ok()?.0 as u16;
    Some(DecodedBlockEvent {
        pos,
        action_id,
        action_param,
        block_id,
    })
}

/// Convert `pumpkin_data::entity::EntityType` into GrimAC `EntityKind` and `(width, height)`.
#[must_use]
pub fn classify_entity_type(type_id: i32) -> (EntityKind, f32, f32) {
    let Ok(raw) = u16::try_from(type_id) else {
        return (EntityKind::Generic, 0.6, 1.8);
    };
    let Some(et) = EntityType::from_raw(raw) else {
        return (EntityKind::Generic, 0.6, 1.8);
    };
    let kind = match et.resource_name {
        "player" => EntityKind::Player,
        n if n.ends_with("_boat") || n.ends_with("_raft") => EntityKind::Boat,
        n if n.ends_with("minecart") => EntityKind::Minecart,
        "armor_stand" => EntityKind::ArmorStand,
        "shulker" => EntityKind::Shulker,
        "horse" | "donkey" | "mule" | "skeleton_horse" | "zombie_horse" | "llama" | "trader_llama" => {
            EntityKind::Horse
        }
        "camel" => EntityKind::Camel,
        "pig" => EntityKind::Pig,
        "strider" => EntityKind::Strider,
        "happy_ghast" => EntityKind::HappyGhast,
        "nautilus" | "zombie_nautilus" => EntityKind::Nautilus,
        "end_crystal" => EntityKind::EndCrystal,
        "fishing_bobber" => EntityKind::FishingBobber,
        "ender_dragon" => EntityKind::EnderDragon,
        "firework_rocket" => EntityKind::FireworkRocket,
        "slime" | "magma_cube" | "sulfur_cube" => EntityKind::SlimeLike,
        "item" | "experience_orb" | "area_effect_cloud" | "marker" | "text_display"
        | "item_display" | "block_display" | "falling_block" | "tnt" | "lightning_bolt" => {
            EntityKind::UnHittable
        }
        _ => EntityKind::Generic,
    };
    (kind, et.dimension[0], et.dimension[1])
}

/// Convert `u8` protocol angle step to degrees.
#[inline]
#[must_use]
pub fn byte_angle_to_deg(angle: u8) -> f32 {
    f32::from(angle) * (360.0_f32 / 256.0_f32)
}

/// Map dimension ID (`0..=3`) to `(min_y, height)`.
#[must_use]
pub const fn dimension_bounds_by_id(id: i32) -> (i32, i32) {
    match id {
        1 => (Dimension::OVERWORLD_CAVES.min_y, Dimension::OVERWORLD_CAVES.height),
        2 => (Dimension::THE_END.min_y, Dimension::THE_END.height),
        3 => (Dimension::THE_NETHER.min_y, Dimension::THE_NETHER.height),
        _ => (Dimension::OVERWORLD.min_y, Dimension::OVERWORLD.height),
    }
}

/// Convert protocol gamemode ID to `GameMode`.
#[must_use]
pub const fn gamemode_from_id(id: u8) -> GameMode {
    match id {
        1 => GameMode::Creative,
        2 => GameMode::Adventure,
        3 => GameMode::Spectator,
        _ => GameMode::Survival,
    }
}

/// Skip `n` bytes from a borrowed slice cursor safely.
fn skip_bytes(buf: &mut &[u8], n: usize) -> Option<()> {
    if buf.len() < n {
        return None;
    }
    *buf = &buf[n..];
    Some(())
}

/// Zero-allocation skip for a Java unnamed NBT tag (used for `COMPONENT` metadata).
fn skip_nbt_payload(buf: &mut &[u8], tag_id: u8, depth: u8) -> Option<()> {
    if depth > 32 {
        return None;
    }
    match tag_id {
        0 => Some(()),
        1 => skip_bytes(buf, 1),
        2 => skip_bytes(buf, 2),
        3 | 5 => skip_bytes(buf, 4),
        4 | 6 => skip_bytes(buf, 8),
        7 => {
            let len = buf.get_i32_be().ok()?;
            if len < 0 || len > 1_048_576 {
                return None;
            }
            skip_bytes(buf, len as usize)
        }
        8 => {
            let len = buf.get_u16_be().ok()?;
            skip_bytes(buf, usize::from(len))
        }
        9 => {
            let elem_type = buf.get_u8().ok()?;
            let len = buf.get_i32_be().ok()?;
            if len < 0 || len > 65_536 {
                return None;
            }
            for _ in 0..len {
                skip_nbt_payload(buf, elem_type, depth + 1)?;
            }
            Some(())
        }
        10 => {
            loop {
                let child_type = buf.get_u8().ok()?;
                if child_type == 0 {
                    break;
                }
                let name_len = buf.get_u16_be().ok()?;
                skip_bytes(buf, usize::from(name_len))?;
                skip_nbt_payload(buf, child_type, depth + 1)?;
            }
            Some(())
        }
        11 => {
            let len = buf.get_i32_be().ok()?;
            if len < 0 || len > 262_144 {
                return None;
            }
            skip_bytes(buf, (len as usize).checked_mul(4)?)
        }
        12 => {
            let len = buf.get_i32_be().ok()?;
            if len < 0 || len > 131_072 {
                return None;
            }
            skip_bytes(buf, (len as usize).checked_mul(8)?)
        }
        _ => None,
    }
}

fn skip_unnamed_nbt(buf: &mut &[u8]) -> Option<()> {
    let tag_id = buf.get_u8().ok()?;
    skip_nbt_payload(buf, tag_id, 0)
}

/// Zero-allocation skip for a block `PalettedContainer` (4096 entries) when `non_air_count <= 0`.
fn skip_block_section_palette_versioned(buf: &mut &[u8], is_1_21_4: bool) -> Option<()> {
    let bits = buf.get_u8().ok()?;
    if bits == 0 {
        let _ = buf.get_var_int().ok()?;
        if is_1_21_4 {
            let _long_len = buf.get_var_int().ok()?;
        }
        return Some(());
    }
    let bpe = usize::from(bits);
    if bpe == 0 || bpe > 32 {
        return None;
    }
    if bits <= 8 {
        let len = buf.get_var_int().ok()?.0;
        if !(0..=4096).contains(&len) {
            return None;
        }
        for _ in 0..len {
            let _ = buf.get_var_int().ok()?;
        }
    }
    let entries_per_long = 64 / bpe;
    if entries_per_long == 0 {
        return None;
    }
    let long_count = if is_1_21_4 {
        let declared = buf.get_var_int().ok()?.0;
        if !(0..=4096).contains(&declared) {
            return None;
        }
        declared as usize
    } else {
        4096_usize.div_ceil(entries_per_long)
    };
    let byte_len = long_count.checked_mul(8)?;
    skip_bytes(buf, byte_len)
}

/// Decode a block `PalettedContainer` (4096 entries) for `1.21.4`..=`26.4.1` into a
/// compact lazy [`ChunkSection`] without unpacking 4096 blocks on the network thread.
fn decode_block_section_compact_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
    non_air_count: u16,
    liquid_count: Option<u16>,
) -> Option<ChunkSection> {
    let is_1_21_4 = wire_version <= JavaMinecraftVersion::V_1_21_4;
    let needs_remap = !crate::protocol_compat::is_native_host_version(wire_version);
    let bits = buf.get_u8().ok()?;
    if bits == 0 {
        let raw_single = buf.get_var_int().ok()?.0 as u16;
        if is_1_21_4 {
            let _long_len = buf.get_var_int().ok()?;
        }
        let single = if needs_remap {
            crate::protocol_compat::remap_block_state_to_host(wire_version, raw_single)
        } else {
            raw_single
        };
        return Some(ChunkSection::from_single(single, non_air_count, liquid_count));
    }

    let bpe = usize::from(bits);
    if bpe == 0 || bpe > 32 {
        return None;
    }
    let palette = if bits <= 8 {
        let len = buf.get_var_int().ok()?.0;
        if !(0..=4096).contains(&len) {
            return None;
        }
        let mut p = Vec::with_capacity(len as usize);
        for _ in 0..len {
            let raw_id = buf.get_var_int().ok()?.0 as u16;
            let mapped = if needs_remap {
                crate::protocol_compat::remap_block_state_to_host(wire_version, raw_id)
            } else {
                raw_id
            };
            p.push(mapped);
        }
        Some(p.into_boxed_slice())
    } else {
        None
    };

    let entries_per_long = 64 / bpe;
    if entries_per_long == 0 {
        return None;
    }
    let expected_longs = 4096_usize.div_ceil(entries_per_long);
    let long_count = if is_1_21_4 {
        let declared = buf.get_var_int().ok()?.0;
        if !(0..=4096).contains(&declared) {
            return None;
        }
        declared as usize
    } else {
        expected_longs
    };
    let byte_len = long_count.checked_mul(8)?;
    if buf.len() < byte_len {
        return None;
    }
    let data: Box<[u8]> = buf[..byte_len].into();
    *buf = &buf[byte_len..];

    if let Some(pal) = palette {
        Some(ChunkSection::from_indirect(
            bits,
            pal,
            data,
            non_air_count,
            liquid_count,
        ))
    } else {
        Some(ChunkSection::from_direct(
            bits,
            needs_remap.then_some(wire_version),
            data,
            non_air_count,
            liquid_count,
        ))
    }
}

/// Skip a biome `PalettedContainer`:
/// - `26.4` / `26.4.1` (`biome_is_4096 = true`): 16×16×16 (`4096` entries), indirect when `1..=8`, direct when `> 8`.
/// - `1.21.4`..=`26.3` (`biome_is_4096 = false`): 4×4×4 (`64` entries), indirect when `1..=3`, direct when `> 3`.
fn skip_biome_palette_versioned(
    buf: &mut &[u8],
    biome_is_4096: bool,
    is_1_21_4: bool,
) -> Option<()> {
    let bits = buf.get_u8().ok()?;
    if bits == 0 {
        let _ = buf.get_var_int().ok()?;
        if is_1_21_4 {
            let _long_len = buf.get_var_int().ok()?;
        }
        return Some(());
    }
    let bpe = usize::from(bits);
    if bpe == 0 || bpe > 32 {
        return None;
    }
    let max_indirect = if biome_is_4096 { 8 } else { 3 };
    if bits <= max_indirect {
        let len = buf.get_var_int().ok()?.0;
        if !(0..=4096).contains(&len) {
            return None;
        }
        for _ in 0..len {
            let _ = buf.get_var_int().ok()?;
        }
    }
    let entries_per_long = 64 / bpe;
    if entries_per_long == 0 {
        return None;
    }
    let volume = if biome_is_4096 { 4096_usize } else { 64_usize };
    let long_count = if is_1_21_4 {
        let declared = buf.get_var_int().ok()?.0;
        if declared < 0 || declared > 4096 {
            return None;
        }
        declared as usize
    } else {
        volume.div_ceil(entries_per_long)
    };
    let byte_len = long_count.checked_mul(8)?;
    skip_bytes(buf, byte_len)
}

/// Decode `LEVEL_CHUNK_WITH_LIGHT` for any supported wire version (`1.21.4`..=`26.4.1`).
pub fn decode_chunk_column_versioned(
    buf: &mut &[u8],
    min_y: i32,
    max_y: i32,
    tx_id: i32,
    wire_version: JavaMinecraftVersion,
) -> Option<ChunkColumn> {
    let is_1_21_4 = wire_version <= JavaMinecraftVersion::V_1_21_4;
    let has_liquid_count = wire_version >= JavaMinecraftVersion::V_26_1;
    let biome_is_4096 = wire_version >= JavaMinecraftVersion::V_26_4;

    let chunk_x = buf.get_i32_be().ok()?;
    let chunk_z = buf.get_i32_be().ok()?;

    if is_1_21_4 {
        // 1.21.4: nameless NBT compound of heightmaps.
        skip_unnamed_nbt(buf)?;
    } else {
        // 1.21.5+: VarInt count, then (index: VarInt, len: VarInt, len * i64_be).
        let hm_count = buf.get_var_int().ok()?.0;
        if !(0..=32).contains(&hm_count) {
            return None;
        }
        for _ in 0..hm_count {
            let _index = buf.get_var_int().ok()?;
            let len = buf.get_var_int().ok()?.0;
            if !(0..=4096).contains(&len) {
                return None;
            }
            skip_bytes(buf, (len as usize).checked_mul(8)?)?;
        }
    }

    let data_len = buf.get_var_int().ok()?.0;
    if data_len < 0 || (data_len as usize) > buf.len() {
        return None;
    }
    let mut section_buf = &buf[..data_len as usize];
    *buf = &buf[data_len as usize..];

    let section_count = ((max_y - min_y).max(0) / 16) as usize;
    let mut sections = Vec::with_capacity(section_count);
    for _ in 0..section_count {
        if section_buf.is_empty() {
            sections.push(None);
            continue;
        }
        let non_air_count = section_buf.get_i16_be().ok()?;
        let liquid_count = if has_liquid_count {
            Some(section_buf.get_i16_be().ok()?.max(0) as u16)
        } else {
            None
        };
        if non_air_count <= 0 {
            skip_block_section_palette_versioned(&mut section_buf, is_1_21_4)?;
            skip_biome_palette_versioned(&mut section_buf, biome_is_4096, is_1_21_4)?;
            sections.push(None);
        } else {
            let section = decode_block_section_compact_versioned(
                &mut section_buf,
                wire_version,
                non_air_count as u16,
                liquid_count,
            )?;
            skip_biome_palette_versioned(&mut section_buf, biome_is_4096, is_1_21_4)?;
            sections.push(Some(section));
        }
    }

    Some(ChunkColumn::from_sections(chunk_x, chunk_z, sections, tx_id))
}

/// Decode `LEVEL_CHUNK_WITH_LIGHT` (`26.4.1`) into a `ChunkColumn`.
pub fn decode_chunk_column(
    buf: &mut &[u8],
    min_y: i32,
    max_y: i32,
    tx_id: i32,
) -> Option<ChunkColumn> {
    decode_chunk_column_versioned(buf, min_y, max_y, tx_id, VERSION)
}

/// Decode `SECTION_BLOCKS_UPDATE` (`26.4.1`) into world-space `(x, y, z, state_id)` updates.
/// Decode `SECTION_BLOCKS_UPDATE` for `1.21.4`..=`26.4.1`, remapping pre-26.4 block states to host IDs.
pub fn decode_section_blocks_update_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<Vec<(i32, i32, i32, u16)>> {
    let packed = buf.get_i64_be().ok()?;
    let sx = (packed >> 42) as i32;
    let sz = ((packed << 22) >> 42) as i32;
    let sy = ((packed << 44) >> 44) as i32;

    let count = buf.get_var_int().ok()?.0;
    if !(0..=MAX_MULTI_BLOCK_UPDATES).contains(&count) {
        return None;
    }
    let base_x = sx << 4;
    let base_y = sy << 4;
    let base_z = sz << 4;
    let needs_remap = !crate::protocol_compat::is_native_host_version(wire_version);

    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let entry = buf.get_var_long().ok()?.0 as u64;
        let raw_state = (entry >> 12) as u16;
        let state_id = if needs_remap {
            crate::protocol_compat::remap_block_state_to_host(wire_version, raw_state)
        } else {
            raw_state
        };
        let local = (entry & 0xFFF) as i32;
        let lx = (local >> 8) & 0xF;
        let lz = (local >> 4) & 0xF;
        let ly = local & 0xF;
        out.push((base_x + lx, base_y + ly, base_z + lz, state_id));
    }
    Some(out)
}

/// Decode `SECTION_BLOCKS_UPDATE` (`26.4.1`) into world-space `(x, y, z, state_id)` updates.
pub fn decode_section_blocks_update(buf: &mut &[u8]) -> Option<Vec<(i32, i32, i32, u16)>> {
    decode_section_blocks_update_versioned(buf, VERSION)
}

/// Decode `ADD_ENTITY` for `1.21.4`..=`26.4.1`, remapping pre-26.4 entity type IDs to `26.4.1`.
pub fn decode_spawn_entity_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<DecodedSpawnEntity> {
    let entity_id = buf.get_var_int().ok()?.0;
    let uuid = buf.get_uuid().ok()?;
    let raw_entity_type_id = buf.get_var_int().ok()?.0;
    let entity_type_id =
        crate::protocol_compat::remap_entity_type_to_host(wire_version, raw_entity_type_id);
    let x = buf.get_f64_be().ok()?;
    let y = buf.get_f64_be().ok()?;
    let z = buf.get_f64_be().ok()?;
    let (velocity, pitch, yaw, data) = if wire_version >= JavaMinecraftVersion::V_1_21_9 {
        let velocity = Vec3d::from_pumpkin(LpVector3d::read(buf).ok()?.0);
        let pitch = byte_angle_to_deg(buf.get_u8().ok()?);
        let yaw = byte_angle_to_deg(buf.get_u8().ok()?);
        let _head_yaw = buf.get_u8().ok()?;
        let data = buf.get_var_int().ok()?.0;
        (velocity, pitch, yaw, data)
    } else {
        let pitch = byte_angle_to_deg(buf.get_u8().ok()?);
        let yaw = byte_angle_to_deg(buf.get_u8().ok()?);
        let _head_yaw = buf.get_u8().ok()?;
        let data = buf.get_var_int().ok()?.0;
        let vx = f64::from(buf.get_i16_be().ok()?) / 8000.0;
        let vy = f64::from(buf.get_i16_be().ok()?) / 8000.0;
        let vz = f64::from(buf.get_i16_be().ok()?) / 8000.0;
        (Vec3d::new(vx, vy, vz), pitch, yaw, data)
    };
    let (kind, width, height) = classify_entity_type(entity_type_id);
    Some(DecodedSpawnEntity {
        entity_id,
        uuid,
        entity_type_id,
        kind,
        width,
        height,
        pos: Vec3d::new(x, y, z),
        velocity,
        yaw,
        pitch,
        data,
    })
}

/// Decode `ADD_ENTITY` (`26.4.1`).
pub fn decode_spawn_entity(buf: &mut &[u8]) -> Option<DecodedSpawnEntity> {
    decode_spawn_entity_versioned(buf, VERSION)
}

/// Decode `MOVE_ENTITY_POS` / `MOVE_ENTITY_POS_ROT` across `1.21.4`..=`26.4.1` (including `26.3+` stepped paths).
pub fn decode_entity_pos_delta_versioned(
    buf: &mut &[u8],
    has_rot: bool,
    wire_version: JavaMinecraftVersion,
) -> Option<DecodedEntityMove> {
    let entity_id = buf.get_var_int().ok()?.0;
    if wire_version >= JavaMinecraftVersion::V_26_3 {
        let props = buf.get_var_int().ok()?.0;
        let on_ground = (props & 1) != 0;
        let steps = ((props as u32) >> 1) as i32;
        let (dx, dy, dz) = if steps > 0 {
            if steps > 128 {
                return None;
            }
            if wire_version >= JavaMinecraftVersion::V_26_4 {
                let _start_imm = buf.get_bool().ok()?;
            }
            let (mut ax, mut ay, mut az) = (0_i32, 0_i32, 0_i32);
            for _ in 0..steps {
                let _delay = buf.get_var_int().ok()?;
                ax += i32::from(buf.get_i16_be().ok()?);
                ay += i32::from(buf.get_i16_be().ok()?);
                az += i32::from(buf.get_i16_be().ok()?);
            }
            (
                f64::from(ax) / 4096.0,
                f64::from(ay) / 4096.0,
                f64::from(az) / 4096.0,
            )
        } else {
            (
                f64::from(buf.get_i16_be().ok()?) / 4096.0,
                f64::from(buf.get_i16_be().ok()?) / 4096.0,
                f64::from(buf.get_i16_be().ok()?) / 4096.0,
            )
        };
        let (yaw, pitch) = if has_rot {
            (
                Some(byte_angle_to_deg(buf.get_u8().ok()?)),
                Some(byte_angle_to_deg(buf.get_u8().ok()?)),
            )
        } else {
            (None, None)
        };
        Some(DecodedEntityMove {
            entity_id,
            dx,
            dy,
            dz,
            yaw,
            pitch,
            on_ground,
            steps,
        })
    } else {
        let dx = f64::from(buf.get_i16_be().ok()?) / 4096.0;
        let dy = f64::from(buf.get_i16_be().ok()?) / 4096.0;
        let dz = f64::from(buf.get_i16_be().ok()?) / 4096.0;
        let (yaw, pitch) = if has_rot {
            (
                Some(byte_angle_to_deg(buf.get_u8().ok()?)),
                Some(byte_angle_to_deg(buf.get_u8().ok()?)),
            )
        } else {
            (None, None)
        };
        let on_ground = buf.get_bool().ok()?;
        Some(DecodedEntityMove {
            entity_id,
            dx,
            dy,
            dz,
            yaw,
            pitch,
            on_ground,
            steps: 1,
        })
    }
}

/// Decode `MOVE_ENTITY_POS` (`has_rot = false`) or `MOVE_ENTITY_POS_ROT` (`has_rot = true`) for `26.4.1`.
pub fn decode_entity_pos_delta(buf: &mut &[u8], has_rot: bool) -> Option<DecodedEntityMove> {
    decode_entity_pos_delta_versioned(buf, has_rot, VERSION)
}

/// Decode `MOVE_ENTITY_ROT` across `1.21.4`..=`26.4.1`.
pub fn decode_entity_rot_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, f32, f32, bool)> {
    let entity_id = buf.get_var_int().ok()?.0;
    if wire_version >= JavaMinecraftVersion::V_26_3 {
        let on_ground = buf.get_bool().ok()?;
        let yaw = byte_angle_to_deg(buf.get_u8().ok()?);
        let pitch = byte_angle_to_deg(buf.get_u8().ok()?);
        Some((entity_id, yaw, pitch, on_ground))
    } else {
        let yaw = byte_angle_to_deg(buf.get_u8().ok()?);
        let pitch = byte_angle_to_deg(buf.get_u8().ok()?);
        let on_ground = buf.get_bool().ok()?;
        Some((entity_id, yaw, pitch, on_ground))
    }
}

/// Decode `MOVE_ENTITY_ROT` (`26.3+`/`26.4.1`: `on_ground` precedes `yaw`/`pitch`).
pub fn decode_entity_rot(buf: &mut &[u8]) -> Option<(i32, f32, f32, bool)> {
    decode_entity_rot_versioned(buf, VERSION)
}

/// Decode `TELEPORT_ENTITY` (`26.4.1`).
pub fn decode_teleport_entity(buf: &mut &[u8]) -> Option<DecodedEntityTeleport> {
    let entity_id = buf.get_var_int().ok()?.0;
    let x = buf.get_f64_be().ok()?;
    let y = buf.get_f64_be().ok()?;
    let z = buf.get_f64_be().ok()?;
    let dx = buf.get_f64_be().ok()?;
    let dy = buf.get_f64_be().ok()?;
    let dz = buf.get_f64_be().ok()?;
    let yaw = buf.get_f32_be().ok()?;
    let pitch = buf.get_f32_be().ok()?;
    let mask = buf.get_i32_be().ok()?;
    let on_ground = buf.get_bool().ok()?;
    let mut flags = RelativeFlags(0);
    for bit in 0..9_u32 {
        if (mask & (1 << bit)) != 0 {
            flags = flags.or(RelativeFlags(1 << bit));
        }
    }
    Some(DecodedEntityTeleport {
        entity_id,
        pos: Vec3d::new(x, y, z),
        delta: Vec3d::new(dx, dy, dz),
        yaw,
        pitch,
        flags,
        on_ground,
    })
}

/// Decode `ENTITY_POSITION_SYNC` across `1.21.4`..=`26.4.1`.
pub fn decode_entity_position_sync_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<DecodedEntityPosSync> {
    let entity_id = buf.get_var_int().ok()?.0;
    if wire_version <= JavaMinecraftVersion::V_26_2 {
        let x = buf.get_f64_be().ok()?;
        let y = buf.get_f64_be().ok()?;
        let z = buf.get_f64_be().ok()?;
        let _dx = buf.get_f64_be().ok()?;
        let _dy = buf.get_f64_be().ok()?;
        let _dz = buf.get_f64_be().ok()?;
        let yaw = buf.get_f32_be().ok()?;
        let pitch = buf.get_f32_be().ok()?;
        let on_ground = buf.get_bool().ok()?;
        return Some(DecodedEntityPosSync {
            entity_id,
            path_steps: 0,
            pos: Vec3d::new(x, y, z),
            yaw,
            pitch,
            head_yaw: yaw,
            on_ground,
        });
    }

    let path_type = buf.get_var_int().ok()?.0;
    let (x, y, z, path_steps) = if path_type == 1 {
        let steps = buf.get_var_int().ok()?.0;
        if !(0..=128).contains(&steps) {
            return None;
        }
        let (mut lx, mut ly, mut lz) = (0.0, 0.0, 0.0);
        for _ in 0..steps {
            lx = buf.get_f64_be().ok()?;
            ly = buf.get_f64_be().ok()?;
            lz = buf.get_f64_be().ok()?;
            let _tick_offset = buf.get_var_int().ok()?;
        }
        if wire_version >= JavaMinecraftVersion::V_26_4 {
            let _start_imm = buf.get_bool().ok()?;
        }
        (lx, ly, lz, steps)
    } else {
        (
            buf.get_f64_be().ok()?,
            buf.get_f64_be().ok()?,
            buf.get_f64_be().ok()?,
            0,
        )
    };
    let yaw = buf.get_f32_be().ok()?;
    let pitch = buf.get_f32_be().ok()?;
    let head_yaw = if wire_version >= JavaMinecraftVersion::V_26_4 {
        buf.get_f32_be().ok()?
    } else {
        yaw
    };
    let on_ground = buf.get_bool().ok()?;
    Some(DecodedEntityPosSync {
        entity_id,
        path_steps,
        pos: Vec3d::new(x, y, z),
        yaw,
        pitch,
        head_yaw,
        on_ground,
    })
}

/// Decode `ENTITY_POSITION_SYNC` (`26.4.1`: `path_steps`, no delta `f64`s, includes `head_yaw`).
pub fn decode_entity_position_sync(buf: &mut &[u8]) -> Option<DecodedEntityPosSync> {
    decode_entity_position_sync_versioned(buf, VERSION)
}

/// Decode `REMOVE_ENTITIES`.
pub fn decode_remove_entities(buf: &mut &[u8]) -> Option<Vec<i32>> {
    let count = buf.get_var_int().ok()?.0;
    if !(0..=MAX_ENTITY_BATCH).contains(&count) {
        return None;
    }
    let mut ids = Vec::with_capacity(count as usize);
    for _ in 0..count {
        ids.push(buf.get_var_int().ok()?.0);
    }
    Some(ids)
}

/// Decode `SET_PASSENGERS`.
pub fn decode_set_passengers(buf: &mut &[u8]) -> Option<(i32, Vec<i32>)> {
    let vehicle_id = buf.get_var_int().ok()?.0;
    let count = buf.get_var_int().ok()?.0;
    if !(0..=MAX_ENTITY_BATCH).contains(&count) {
        return None;
    }
    let mut passengers = Vec::with_capacity(count as usize);
    for _ in 0..count {
        passengers.push(buf.get_var_int().ok()?.0);
    }
    Some((vehicle_id, passengers))
}

/// Decode `UPDATE_ATTRIBUTES` across `1.21.4`..=`26.4.1`, remapping pre-26.4 attribute IDs.
pub fn decode_update_attributes_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, Vec<DecodedAttribute>)> {
    let entity_id = buf.get_var_int().ok()?.0;
    let count = buf.get_var_int().ok()?.0;
    if !(0..=MAX_ATTRIBUTES_PER_PACKET).contains(&count) {
        return None;
    }
    let mut attrs = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let raw_attr_id = buf.get_var_int().ok()?.0;
        let attr_id = crate::protocol_compat::remap_attribute_to_host(wire_version, raw_attr_id);
        let base = buf.get_f64_be().ok()?;
        let mod_count = buf.get_var_int().ok()?.0;
        if !(0..=MAX_MODIFIERS_PER_ATTR).contains(&mod_count) {
            return None;
        }
        let mut modifiers = Vec::with_capacity(mod_count as usize);
        for _ in 0..mod_count {
            let id = buf.get_str_borrowed().ok()?.to_owned();
            let amount = buf.get_f64_be().ok()?;
            let op_raw = buf.get_u8().ok()? as i8;
            if let Some(op) = ModifierOp::from_i8(op_raw) {
                modifiers.push(AttributeModifier { id, amount, op });
            }
        }
        attrs.push(DecodedAttribute {
            attr_id,
            base,
            modifiers,
        });
    }
    Some((entity_id, attrs))
}

/// Decode `UPDATE_ATTRIBUTES` (`26.4.1`).
pub fn decode_update_attributes(buf: &mut &[u8]) -> Option<(i32, Vec<DecodedAttribute>)> {
    decode_update_attributes_versioned(buf, VERSION)
}

/// Decode `UPDATE_MOB_EFFECT` across `1.21.4`..=`26.4.1`.
pub fn decode_update_mob_effect_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, i32, i32, i32, i8)> {
    let entity_id = buf.get_var_int().ok()?.0;
    let raw_effect_id = buf.get_var_int().ok()?.0;
    let effect_id = crate::protocol_compat::remap_mob_effect_to_host(wire_version, raw_effect_id);
    let amplifier = buf.get_var_int().ok()?.0;
    let duration = buf.get_var_int().ok()?.0;
    let flags = buf.get_i8().ok()?;
    Some((entity_id, effect_id, amplifier, duration, flags))
}

/// Decode `UPDATE_MOB_EFFECT` (`26.4.1`).
pub fn decode_update_mob_effect(buf: &mut &[u8]) -> Option<(i32, i32, i32, i32, i8)> {
    decode_update_mob_effect_versioned(buf, VERSION)
}

/// Decode `REMOVE_MOB_EFFECT` across `1.21.4`..=`26.4.1`.
pub fn decode_remove_mob_effect_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, i32)> {
    let entity_id = buf.get_var_int().ok()?.0;
    let raw_effect_id = buf.get_var_int().ok()?.0;
    let effect_id = crate::protocol_compat::remap_mob_effect_to_host(wire_version, raw_effect_id);
    Some((entity_id, effect_id))
}

/// Decode `REMOVE_MOB_EFFECT` (`26.4.1`).
pub fn decode_remove_mob_effect(buf: &mut &[u8]) -> Option<(i32, i32)> {
    decode_remove_mob_effect_versioned(buf, VERSION)
}

/// Decode `ADD_ENTITY_MOTION` (`26.4.1` explosion knockback impulse).
pub fn decode_add_entity_motion(buf: &mut &[u8]) -> Option<(i32, Vec3d)> {
    let entity_id = buf.get_var_int().ok()?.0;
    let impulse = Vec3d::from_pumpkin(LpVector3d::read(buf).ok()?.0);
    Some((entity_id, impulse))
}

/// Decode `EXPLODE` across `1.21.4`..=`26.4.1`, extracting optional knockback on `<= 26.3`.
pub fn decode_explode_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<DecodedExplode> {
    let x = buf.get_f64_be().ok()?;
    let y = buf.get_f64_be().ok()?;
    let z = buf.get_f64_be().ok()?;
    let (radius, block_count) = if wire_version >= JavaMinecraftVersion::V_1_21_9 {
        (buf.get_f32_be().ok()?, buf.get_i32_be().ok()?)
    } else {
        (0.0, 0)
    };
    let knockback = if wire_version <= JavaMinecraftVersion::V_26_3 {
        if buf.get_bool().ok()? {
            let kx = buf.get_f64_be().ok()?;
            let ky = buf.get_f64_be().ok()?;
            let kz = buf.get_f64_be().ok()?;
            Some(Vec3d::new(kx, ky, kz))
        } else {
            None
        }
    } else {
        None
    };
    Some(DecodedExplode {
        center: Vec3d::new(x, y, z),
        radius,
        block_count,
        knockback,
    })
}

/// Decode `EXPLODE` header (`26.4.1`).
pub fn decode_explode(buf: &mut &[u8]) -> Option<DecodedExplode> {
    decode_explode_versioned(buf, VERSION)
}

/// Decode `SET_ENTITY_DATA` across `1.21.4`..=`26.4.1`, extracting movement-relevant tracked metadata fields.
/// Stops cleanly on terminator `0xFF` or complex unsupported value types.
pub fn decode_entity_metadata_flags_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, MetadataPatch)> {
    let entity_id = buf.get_var_int().ok()?.0;
    let mut patch = MetadataPatch::default();
    let has_legacy_compound_16 = wire_version <= JavaMinecraftVersion::V_1_21_7;
    // Slime/MagmaCube `ID_SIZE` metadata index shifted from 16 (<= 26.1) to 18 (26.2+).
    let slime_size_index: u8 = if wire_version >= JavaMinecraftVersion::V_26_2 {
        18
    } else {
        16
    };

    while !buf.is_empty() {
        let index = buf.get_u8().ok()?;
        if index == 0xFF {
            break;
        }
        let raw_type_id = buf.get_var_int().ok()?.0;
        if has_legacy_compound_16 && raw_type_id == 16 {
            if skip_unnamed_nbt(buf).is_none() {
                break;
            }
            continue;
        }
        // Normalize `1.21.4`..=`1.21.7` shifted IDs (`17..=22` -> `16..=21`) back to 26.4.1 IDs
        let type_id = if has_legacy_compound_16 && (17..=22).contains(&raw_type_id) {
            raw_type_id - 1
        } else {
            raw_type_id
        };
        match type_id {
            t if t == MetaDataType::BYTE.id => {
                let val = buf.get_u8().ok()?;
                if index == 0 {
                    patch.is_sprinting = Some((val & (1 << 3)) != 0);
                    patch.is_swimming = Some((val & (1 << 4)) != 0);
                    patch.is_gliding = Some((val & (1 << 7)) != 0);
                } else if index == 8 {
                    let active = (val & 0x01) != 0;
                    let offhand = (val & 0x02) != 0;
                    patch.active_use = Some((active, offhand));
                    patch.is_riptide = Some((val & 0x04) != 0);
                }
            }
            t if t == MetaDataType::INT.id => {
                let val = buf.get_var_int().ok()?.0;
                if index == 7 {
                    patch.frozen_ticks = Some(val);
                } else if index == slime_size_index {
                    patch.slime_size = Some(val);
                }
            }
            t if t == MetaDataType::LONG.id => {
                let _ = buf.get_var_long().ok()?;
            }
            t if t == MetaDataType::FLOAT.id => {
                let val = buf.get_f32_be().ok()?;
                if index == 9 {
                    patch.health = Some(val);
                }
            }
            t if t == MetaDataType::STRING.id => {
                let _ = buf.get_str_borrowed().ok()?;
            }
            t if t == MetaDataType::COMPONENT.id => {
                if skip_unnamed_nbt(buf).is_none() {
                    break;
                }
            }
            t if t == MetaDataType::OPTIONAL_COMPONENT.id => {
                if buf.get_bool().ok()? && skip_unnamed_nbt(buf).is_none() {
                    break;
                }
            }
            t if t == MetaDataType::ITEM_STACK.id => {
                if decode_item_stack_versioned(buf, wire_version, false).is_none() {
                    break;
                }
            }
            t if t == MetaDataType::BOOLEAN.id => {
                let val = buf.get_bool().ok()?;
                if index == 5 {
                    patch.has_gravity = Some(!val);
                }
            }
            t if t == MetaDataType::ROTATIONS.id || t == MetaDataType::VECTOR3.id => {
                skip_bytes(buf, 12)?;
            }
            t if t == MetaDataType::BLOCK_POS.id => {
                skip_bytes(buf, 8)?;
            }
            t if t == MetaDataType::OPTIONAL_BLOCK_POS.id => {
                if buf.get_bool().ok()? {
                    if let Ok(bp) = buf.get_block_pos(&wire_version) {
                        if index == 14 {
                            patch.sleeping_pos = Some(Some((
                                f64::from(bp.0.x),
                                f64::from(bp.0.y),
                                f64::from(bp.0.z),
                            )));
                        }
                    } else {
                        return None;
                    }
                } else if index == 14 {
                    patch.sleeping_pos = Some(None);
                }
            }
            t if t == MetaDataType::OPTIONAL_LIVING_ENTITY_REFERENCE.id => {
                if buf.get_bool().ok()? {
                    let _ = buf.get_uuid().ok()?;
                }
            }
            t if t == MetaDataType::OPTIONAL_UNSIGNED_INT.id => {
                let raw = buf.get_var_int().ok()?.0;
                // PumpkinMC `FireworkRocketEntity` writes `ATTACHED_TO_TARGET` at index 9 as `VarInt(entity_id + 1)`.
                if index == 9 && raw > 0 {
                    patch.attached_entity_id = Some(raw - 1);
                }
            }
            t if t == MetaDataType::DIRECTION.id
                || t == MetaDataType::BLOCK_STATE.id
                || t == MetaDataType::OPTIONAL_BLOCK_STATE.id
                || t == MetaDataType::POSE.id
                || t == MetaDataType::CAT_VARIANT.id
                || t == MetaDataType::CAT_SOUND_VARIANT.id
                || t == MetaDataType::COW_VARIANT.id
                || t == MetaDataType::COW_SOUND_VARIANT.id
                || t == MetaDataType::WOLF_VARIANT.id
                || t == MetaDataType::WOLF_SOUND_VARIANT.id
                || t == MetaDataType::FROG_VARIANT.id
                || t == MetaDataType::PIG_VARIANT.id
                || t == MetaDataType::PIG_SOUND_VARIANT.id
                || t == MetaDataType::CHICKEN_VARIANT.id
                || t == MetaDataType::CHICKEN_SOUND_VARIANT.id
                || t == MetaDataType::ZOMBIE_NAUTILUS_VARIANT.id
                || t == MetaDataType::SNIFFER_STATE.id
                || t == MetaDataType::ARMADILLO_STATE.id
                || t == MetaDataType::COPPER_GOLEM_STATE.id
                || t == MetaDataType::WEATHERING_COPPER_STATE.id
                || t == MetaDataType::HUMANOID_ARM.id
                || t == MetaDataType::DYE_COLOR.id =>
            {
                let _ = buf.get_var_int().ok()?;
            }
            t if t == MetaDataType::VILLAGER_DATA.id => {
                let _ = buf.get_var_int().ok()?;
                let _ = buf.get_var_int().ok()?;
                let _ = buf.get_var_int().ok()?;
            }
            t if t == MetaDataType::OPTIONAL_GLOBAL_POS.id => {
                if buf.get_bool().ok()? {
                    let _ = buf.get_str_borrowed().ok()?;
                    skip_bytes(buf, 8)?;
                }
            }
            t if t == MetaDataType::QUATERNION.id => {
                skip_bytes(buf, 16)?;
            }
            _ => {
                break;
            }
        }
    }
    Some((entity_id, patch))
}

/// Decode `SET_ENTITY_DATA` (`26.4.1`) extracting movement-relevant tracked metadata fields.
pub fn decode_entity_metadata_flags(buf: &mut &[u8]) -> Option<(i32, MetadataPatch)> {
    decode_entity_metadata_flags_versioned(buf, VERSION)
}

/// Decode `INITIALIZE_BORDER` across `1.21.4`..=`26.4.1` (converts ms -> ticks for `<= 1.21.9`).
pub fn decode_initialize_border_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<DecodedInitBorder> {
    let center_x = buf.get_f64_be().ok()?;
    let center_z = buf.get_f64_be().ok()?;
    let old_diameter = buf.get_f64_be().ok()?;
    let new_diameter = buf.get_f64_be().ok()?;
    let raw_speed = buf.get_var_long().ok()?.0;
    let speed_ticks = if wire_version <= JavaMinecraftVersion::V_1_21_9 {
        raw_speed / 50
    } else {
        raw_speed
    };
    Some(DecodedInitBorder {
        center_x,
        center_z,
        old_diameter,
        new_diameter,
        speed_ticks,
    })
}

/// Decode `INITIALIZE_BORDER` (`26.4.1`).
pub fn decode_initialize_border(buf: &mut &[u8]) -> Option<DecodedInitBorder> {
    decode_initialize_border_versioned(buf, VERSION)
}

/// Decode `SET_ENTITY_MOTION` across `1.21.4`..=`26.4.1`.
pub fn decode_set_entity_motion_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, Vec3d)> {
    let entity_id = buf.get_var_int().ok()?.0;
    let vel = if wire_version >= JavaMinecraftVersion::V_1_21_9 {
        Vec3d::from_pumpkin(LpVector3d::read(buf).ok()?.0)
    } else {
        let vx = f64::from(buf.get_i16_be().ok()?) / 8000.0;
        let vy = f64::from(buf.get_i16_be().ok()?) / 8000.0;
        let vz = f64::from(buf.get_i16_be().ok()?) / 8000.0;
        Vec3d::new(vx, vy, vz)
    };
    Some((entity_id, vel))
}

/// Decode `LOGIN` across `1.21.4`..=`26.4.1` returning `(entity_id, min_y, height, fast_lava, gamemode)`.
pub fn decode_login_dimension_full_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, i32, i32, bool, GameMode)> {
    let entity_id = buf.get_i32_be().ok()?;
    let _is_hardcore = buf.get_bool().ok()?;
    let dim_count = buf.get_var_int().ok()?.0;
    if !(0..=1024).contains(&dim_count) {
        return None;
    }
    for _ in 0..dim_count {
        let _ = buf.get_str_borrowed().ok()?;
    }
    let _max_players = buf.get_var_int().ok()?;
    let _view_distance = buf.get_var_int().ok()?;
    let _sim_distance = buf.get_var_int().ok()?;
    let _reduced_debug = buf.get_bool().ok()?;
    let _respawn_screen = buf.get_bool().ok()?;
    let _limited_crafting = buf.get_bool().ok()?;
    let dim_id = buf.get_var_int().ok()?.0;
    let dim_name = buf.get_str_borrowed().ok()?;
    if wire_version <= JavaMinecraftVersion::V_26_3 {
        let _hashed_seed = buf.get_i64_be().ok()?;
    }
    let gm_id = if wire_version >= JavaMinecraftVersion::V_26_3 {
        buf.get_var_int().ok()?.0 as u8
    } else {
        buf.get_u8().ok()?
    };
    let (min_y, height, fast_lava) = Dimension::from_name(dim_name).map_or_else(
        || {
            let (my, h) = dimension_bounds_by_id(dim_id);
            (my, h, dim_id == 3)
        },
        |d| (d.min_y, d.height, d.fast_lava),
    );
    Some((entity_id, min_y, height, fast_lava, gamemode_from_id(gm_id)))
}

/// Decode `LOGIN` across `1.21.4`..=`26.4.1` returning `(entity_id, min_y, height, gamemode)`.
pub fn decode_login_dimension_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, i32, i32, GameMode)> {
    let (eid, min_y, height, _, gm) = decode_login_dimension_full_versioned(buf, wire_version)?;
    Some((eid, min_y, height, gm))
}

/// Decode `LOGIN` (`26.4.1`) returning `(entity_id, min_y, height, gamemode)`.
pub fn decode_login_dimension(buf: &mut &[u8]) -> Option<(i32, i32, i32, GameMode)> {
    decode_login_dimension_versioned(buf, VERSION)
}

/// Decode `RESPAWN` across `1.21.4`..=`26.4.1` returning `(min_y, height, fast_lava, gamemode, data_kept)`.
pub fn decode_respawn_full_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, i32, bool, GameMode, u8)> {
    let pkt = CRespawn::read(buf, &wire_version).ok()?;
    let dim = &pkt.player_spawn_info.dimension;
    Some((
        dim.min_y,
        dim.height,
        dim.fast_lava,
        gamemode_from_id(pkt.player_spawn_info.game_mode),
        pkt.data_kept,
    ))
}

/// Decode `RESPAWN` across `1.21.4`..=`26.4.1` using Pumpkin's own `CRespawn::read`.
pub fn decode_respawn_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, i32, GameMode, u8)> {
    let (min_y, height, _, gm, kept) = decode_respawn_full_versioned(buf, wire_version)?;
    Some((min_y, height, gm, kept))
}

/// Decode `RESPAWN` (`26.4.1`) using Pumpkin's own `CRespawn::read`.
pub fn decode_respawn(buf: &mut &[u8]) -> Option<(i32, i32, GameMode, u8)> {
    decode_respawn_versioned(buf, VERSION)
}

/// Decode `SET_CAMERA`.
pub fn decode_set_camera(buf: &mut &[u8]) -> Option<i32> {
    Some(buf.get_var_int().ok()?.0)
}

/// Decode `SET_HELD_SLOT` (`26.4.1` `VarInt`).
pub fn decode_set_held_slot(buf: &mut &[u8]) -> Option<i32> {
    Some(buf.get_var_int().ok()?.0)
}

/// Convert `ItemStackSerializer` into `TrackedItem` reading real `26.4.1` data components.
#[must_use]
pub fn tracked_from_serializer(stack: &ItemStackSerializer<'_>) -> TrackedItem {
    tracked_from_item_stack(&stack.0)
}

/// Extract anticheat-relevant components & enchantments directly from a Pumpkin `ItemStack`.
#[must_use]
pub fn tracked_from_item_stack(inner: &pumpkin_data::item_stack::ItemStack) -> TrackedItem {
    if inner.is_empty() {
        return TrackedItem::EMPTY;
    }
    let max_damage = inner
        .get_data_component::<MaxDamageImpl>()
        .map_or(0, |c| c.max_damage);
    let has_glider = inner.get_data_component::<GliderImpl>().is_some()
        || inner.item.registry_key == "elytra"
        || inner.item.registry_key.ends_with("elytra");
    let equippable_slot = inner
        .get_data_component::<EquippableImpl>()
        .and_then(|eq| match eq.slot {
            EquipmentSlot::Feet(_) => Some(0_u8),
            EquipmentSlot::Legs(_) => Some(1_u8),
            EquipmentSlot::Chest(_) => Some(2_u8),
            EquipmentSlot::Head(_) => Some(3_u8),
            EquipmentSlot::Body(_) => Some(4_u8),
            _ => None,
        })
        .or_else(|| TrackedItem::infer_equippable_slot(inner.item.registry_key));
    let attack_range = inner
        .get_data_component::<AttackRangeImpl>()
        .map(|r| ((r.max_reach * 1000.0) as i32, (r.hitbox_margin * 1000.0) as i32));
    let min_attack_charge = inner
        .get_data_component::<MinimumAttackChargeImpl>()
        .map(|c| (c.charge * 1000.0) as i32);
    let is_consumable = inner.get_data_component::<ConsumableImpl>().is_some();
    let use_effects_speed_multiplier = inner
        .get_data_component::<UseEffectsImpl>()
        .map(|u| u.speed_multiplier);

    let mut riptide_level = 0_i32;
    let mut knockback_level = 0_i32;
    let mut efficiency_level = 0_i32;
    let mut depth_strider_level = 0_i32;
    let mut swift_sneak_level = 0_i32;
    let mut has_aqua_affinity = false;
    let mut has_soul_speed = false;

    if let Some(ench) = inner.get_data_component::<EnchantmentsImpl>() {
        for &(enc, level) in ench.enchantment.iter() {
            match enc.registry_key {
                "riptide" => riptide_level = riptide_level.max(level),
                "knockback" => knockback_level = knockback_level.max(level),
                "efficiency" => efficiency_level = efficiency_level.max(level),
                "depth_strider" => depth_strider_level = depth_strider_level.max(level),
                "swift_sneak" => swift_sneak_level = swift_sneak_level.max(level),
                "aqua_affinity" if level > 0 => has_aqua_affinity = true,
                "soul_speed" if level > 0 => has_soul_speed = true,
                _ => {}
            }
        }
    }

    TrackedItem {
        item_id: inner.item.id,
        count: inner.item_count,
        damage: inner.get_damage(),
        max_damage,
        riptide_level,
        knockback_level,
        efficiency_level,
        depth_strider_level,
        swift_sneak_level,
        has_aqua_affinity,
        has_soul_speed,
        has_glider,
        equippable_slot,
        attack_range,
        min_attack_charge,
        is_consumable,
        is_always_usable: false,
        use_effects_speed_multiplier,
    }
}

/// Skip a `SoundEvent` (`VarInt(0)` + direct string + optional range `f32`, or `VarInt(id + 1)`).
fn skip_sound_event_wire(buf: &mut &[u8]) -> Option<()> {
    let raw = buf.get_var_int().ok()?.0;
    if raw == 0 {
        let _ = buf.get_str_borrowed().ok()?;
        if buf.get_bool().ok()? {
            let _ = buf.get_f32_be().ok()?;
        }
    }
    Some(())
}

/// Skip a registry `HolderSet` / `IdSet` (`0` = tag string, `> 0` = `len - 1` VarInts).
fn skip_idset_wire(buf: &mut &[u8]) -> Option<()> {
    let ty = buf.get_var_int().ok()?.0;
    if ty == 0 {
        let _ = buf.get_str_borrowed().ok()?;
        Some(())
    } else if ty > 0 {
        let len = (ty - 1).min(4096);
        for _ in 0..len {
            let _ = buf.get_var_int().ok()?;
        }
        Some(())
    } else {
        None
    }
}

/// Skip a list of `MobEffectInstance` entries (used inside `Consumable` `ApplyEffects`).
fn skip_status_effects_wire(buf: &mut &[u8]) -> Option<()> {
    let len = buf.get_var_int().ok()?.0;
    if !(0..=128).contains(&len) {
        return None;
    }
    for _ in 0..len {
        let _id = buf.get_var_int().ok()?;
        let _amp = buf.get_var_int().ok()?;
        let _dur = buf.get_var_int().ok()?;
        let _ambient = buf.get_bool().ok()?;
        let _particles = buf.get_bool().ok()?;
        let _icon = buf.get_bool().ok()?;
        let mut has_hidden = buf.get_bool().ok()?;
        let mut depth = 0_usize;
        while has_hidden {
            if depth >= 32 {
                return None;
            }
            depth += 1;
            let _ = buf.get_var_int().ok()?;
            let _ = buf.get_var_int().ok()?;
            let _ = buf.get_bool().ok()?;
            let _ = buf.get_bool().ok()?;
            let _ = buf.get_bool().ok()?;
            has_hidden = buf.get_bool().ok()?;
        }
    }
    Some(())
}

/// Skip a `Consumable` `consume_effects` list for `1.21.4`..=`26.3`.
fn skip_consume_effects_wire(buf: &mut &[u8], wire_version: JavaMinecraftVersion) -> Option<()> {
    let len = buf.get_var_int().ok()?.0;
    if !(0..=64).contains(&len) {
        return None;
    }
    for _ in 0..len {
        let ty = buf.get_var_int().ok()?.0;
        match ty {
            0 => {
                skip_status_effects_wire(buf)?;
                let _prob = buf.get_f32_be().ok()?;
            }
            1 => {
                skip_idset_wire(buf)?;
            }
            2 => {}
            3 => {
                let _diameter = buf.get_f32_be().ok()?;
                if wire_version == JavaMinecraftVersion::V_26_3 {
                    let _directional = buf.get_bool().ok()?;
                }
            }
            4 => {
                skip_sound_event_wire(buf)?;
            }
            _ => return None,
        }
    }
    Some(())
}

/// Apply an enchantment `(enc_id, level)` pair onto a [`TrackedItem`].
fn apply_enchantment_to_tracked(tracked: &mut TrackedItem, enc_id: i32, level: i32) {
    let Ok(id_u8) = u8::try_from(enc_id) else {
        return;
    };
    let Some(enc) = Enchantment::from_id(id_u8) else {
        return;
    };
    match enc.registry_key {
        "riptide" => tracked.riptide_level = tracked.riptide_level.max(level),
        "knockback" => tracked.knockback_level = tracked.knockback_level.max(level),
        "efficiency" => tracked.efficiency_level = tracked.efficiency_level.max(level),
        "depth_strider" => tracked.depth_strider_level = tracked.depth_strider_level.max(level),
        "swift_sneak" => tracked.swift_sneak_level = tracked.swift_sneak_level.max(level),
        "aqua_affinity" if level > 0 => tracked.has_aqua_affinity = true,
        "soul_speed" if level > 0 => tracked.has_soul_speed = true,
        _ => {}
    }
}

/// Decode a single `ItemStack` across `1.21.4`..=`26.4.1` (zero `Box::leak`), remapping pre-`26.4`
/// item IDs and data-component type IDs back up to `26.4.1` host IDs.
///
/// When `allow_partial_components` is `true` (single-slot packets such as `SET_PLAYER_INVENTORY`
/// and `CONTAINER_SET_SLOT`), encountering a rare non-anticheat component stops component parsing
/// while preserving the exact remapped `item_id`, `count`, default item traits, and already-parsed
/// components. When `false` (multi-slot streams such as `CONTAINER_SET_CONTENT` and `SET_ENTITY_DATA`),
/// returns `None` so subsequent entries are never misaligned.
pub fn decode_item_stack_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
    allow_partial_components: bool,
) -> Option<TrackedItem> {
    if crate::protocol_compat::is_native_host_version(wire_version) {
        let stack = ItemStackSerializer::read_with_version(buf, &VERSION).ok()?;
        return Some(tracked_from_serializer(&stack));
    }

    let count = buf.get_var_int().ok()?.0;
    if count <= 0 {
        return Some(TrackedItem::EMPTY);
    }
    let count_u8 = u8::try_from(count).unwrap_or(64);
    let raw_item_id = buf.get_var_int().ok()?.0;
    let host_item_id = crate::protocol_compat::remap_item_to_host(wire_version, raw_item_id);
    let host_item = Item::from_id(host_item_id).unwrap_or(&Item::AIR);
    let mut tracked = tracked_from_item_stack(&ItemStack::new(count_u8, host_item));
    tracked.item_id = host_item_id;
    tracked.count = count_u8;

    let num_to_add = buf.get_var_int().ok()?.0;
    let num_to_remove = buf.get_var_int().ok()?.0;
    if num_to_add < 0 || num_to_remove < 0 || num_to_add + num_to_remove > 256 {
        return None;
    }

    let is_1_21_4 = wire_version <= JavaMinecraftVersion::V_1_21_4;
    for _ in 0..num_to_add {
        let raw_comp_id = buf.get_var_int().ok()?.0;
        // 1.21.4 removed 0-byte tooltip flags (`hide_additional_tooltip` = 15, `hide_tooltip` = 16).
        if is_1_21_4 && matches!(raw_comp_id, 15 | 16) {
            continue;
        }
        let Some(host_comp_id) =
            crate::protocol_compat::remap_data_component_to_host(wire_version, raw_comp_id)
        else {
            return if allow_partial_components {
                Some(tracked)
            } else {
                None
            };
        };
        let Some(comp) = DataComponent::try_from_id(host_comp_id) else {
            return if allow_partial_components {
                Some(tracked)
            } else {
                None
            };
        };

        match comp {
            DataComponent::MaxDamage => {
                tracked.max_damage = buf.get_var_int().ok()?.0;
            }
            DataComponent::Damage => {
                tracked.damage = buf.get_var_int().ok()?.0;
            }
            DataComponent::Glider => {
                tracked.has_glider = true;
            }
            DataComponent::Unbreakable => {
                if is_1_21_4 {
                    let _show = buf.get_bool().ok()?;
                }
            }
            DataComponent::CreativeSlotLock
            | DataComponent::Waxed
            | DataComponent::MapDecorations
            | DataComponent::DebugStickState
            | DataComponent::Recipes
            | DataComponent::Lock
            | DataComponent::ContainerLoot => {}
            DataComponent::Enchantments => {
                let len = buf.get_var_int().ok()?.0;
                if !(0..=256).contains(&len) {
                    return None;
                }
                for _ in 0..len {
                    let enc_id = buf.get_var_int().ok()?.0;
                    let level = buf.get_var_int().ok()?.0;
                    apply_enchantment_to_tracked(&mut tracked, enc_id, level);
                }
                if is_1_21_4 {
                    let _show = buf.get_bool().ok()?;
                }
            }
            DataComponent::StoredEnchantments => {
                let len = buf.get_var_int().ok()?.0;
                if !(0..=256).contains(&len) {
                    return None;
                }
                for _ in 0..len {
                    let _enc_id = buf.get_var_int().ok()?;
                    let _level = buf.get_var_int().ok()?;
                }
                if is_1_21_4 {
                    let _show = buf.get_bool().ok()?;
                }
            }
            DataComponent::AttackRange => {
                let _min_reach = buf.get_f32_be().ok()?;
                let max_reach = buf.get_f32_be().ok()?;
                let _min_creative = buf.get_f32_be().ok()?;
                let _max_creative = buf.get_f32_be().ok()?;
                let hitbox_margin = buf.get_f32_be().ok()?;
                let _mob_factor = buf.get_f32_be().ok()?;
                tracked.attack_range = Some((
                    (max_reach * 1000.0) as i32,
                    (hitbox_margin * 1000.0) as i32,
                ));
            }
            DataComponent::MinimumAttackCharge => {
                let charge = buf.get_f32_be().ok()?;
                tracked.min_attack_charge = Some((charge * 1000.0) as i32);
            }
            DataComponent::UseEffects => {
                let _can_sprint = buf.get_bool().ok()?;
                let _interact_vibrations = buf.get_bool().ok()?;
                tracked.use_effects_speed_multiplier = Some(buf.get_f32_be().ok()?);
            }
            DataComponent::Consumable => {
                tracked.is_consumable = true;
                let _consume_seconds = buf.get_f32_be().ok()?;
                let _anim = buf.get_var_int().ok()?;
                // <= 26.3 writes direct/registry SoundEvent without the 26.4 `has_sound: bool` prefix.
                skip_sound_event_wire(buf)?;
                let _particles = buf.get_bool().ok()?;
                skip_consume_effects_wire(buf, wire_version)?;
            }
            DataComponent::Food => {
                let _nutrition = buf.get_var_int().ok()?;
                let _saturation = buf.get_f32_be().ok()?;
                let _can_always_eat = buf.get_bool().ok()?;
            }
            DataComponent::MaxStackSize
            | DataComponent::RepairCost
            | DataComponent::Rarity
            | DataComponent::Enchantable
            | DataComponent::AdditionalTradeCost
            | DataComponent::Dye
            | DataComponent::MapId
            | DataComponent::MapPostProcessing
            | DataComponent::OminousBottleAmplifier
            | DataComponent::BaseColor
            | DataComponent::BlockTransformer
            | DataComponent::VillagerFood
            | DataComponent::ProvidesPotteryPattern
            | DataComponent::CushionColor
            | DataComponent::DamageType
            | DataComponent::VillagerVariant
            | DataComponent::WolfVariant
            | DataComponent::WolfSoundVariant
            | DataComponent::WolfCollar
            | DataComponent::FoxVariant
            | DataComponent::SalmonSize
            | DataComponent::ParrotVariant
            | DataComponent::TropicalFishPattern
            | DataComponent::TropicalFishBaseColor
            | DataComponent::TropicalFishPatternColor
            | DataComponent::MooshroomVariant
            | DataComponent::RabbitVariant
            | DataComponent::PigVariant
            | DataComponent::PigSoundVariant
            | DataComponent::CowVariant
            | DataComponent::CowSoundVariant
            | DataComponent::ChickenVariant
            | DataComponent::ChickenSoundVariant
            | DataComponent::ZombieNautilusVariant
            | DataComponent::FrogVariant
            | DataComponent::HorseVariant
            | DataComponent::LlamaVariant
            | DataComponent::AxolotlVariant
            | DataComponent::CatVariant
            | DataComponent::CatSoundVariant
            | DataComponent::CatCollar
            | DataComponent::SheepColor
            | DataComponent::ShulkerColor => {
                let _ = buf.get_var_int().ok()?;
            }
            DataComponent::PotionDurationScale => {
                let _ = buf.get_f32_be().ok()?;
            }
            DataComponent::DyedColor => {
                let _ = buf.get_i32_be().ok()?;
                if is_1_21_4 {
                    let _show = buf.get_bool().ok()?;
                }
            }
            DataComponent::EnchantmentGlintOverride => {
                let _ = buf.get_bool().ok()?;
            }
            DataComponent::ItemModel
            | DataComponent::TooltipStyle
            | DataComponent::NoteBlockSound
            | DataComponent::ProvidesBannerPatterns => {
                let _ = buf.get_str_borrowed().ok()?;
            }
            DataComponent::CustomData
            | DataComponent::CustomName
            | DataComponent::ItemName
            | DataComponent::IntangibleProjectile
            | DataComponent::BucketEntityData
            | DataComponent::DispenseBehavior => {
                skip_unnamed_nbt(buf)?;
            }
            DataComponent::Lore => {
                let len = buf.get_var_int().ok()?.0;
                if !(0..=256).contains(&len) {
                    return None;
                }
                for _ in 0..len {
                    skip_unnamed_nbt(buf)?;
                }
            }
            DataComponent::TooltipDisplay => {
                let _hide = buf.get_bool().ok()?;
                let len = buf.get_var_int().ok()?.0;
                if !(0..=256).contains(&len) {
                    return None;
                }
                for _ in 0..len {
                    let _ = buf.get_var_int().ok()?;
                }
            }
            DataComponent::UseCooldown => {
                let _secs = buf.get_f32_be().ok()?;
                if buf.get_bool().ok()? {
                    let _group = buf.get_str_borrowed().ok()?;
                }
            }
            DataComponent::Equippable => {
                // `slot` VarInt: 0=mainhand, 1=offhand, 2=feet, 3=legs, 4=chest, 5=head, 6=body, 7=saddle.
                let slot_idx = buf.get_var_int().ok()?.0;
                tracked.equippable_slot = match slot_idx {
                    2 => Some(0),
                    3 => Some(1),
                    4 => Some(2),
                    5 => Some(3),
                    6 => Some(4),
                    _ => None,
                };
                skip_sound_event_wire(buf)?;
                if buf.get_bool().ok()? {
                    let _asset = buf.get_str_borrowed().ok()?;
                }
                if buf.get_bool().ok()? {
                    let _overlay = buf.get_str_borrowed().ok()?;
                }
                if buf.get_bool().ok()? {
                    skip_idset_wire(buf)?;
                }
                let _dispensable = buf.get_bool().ok()?;
                let _swappable = buf.get_bool().ok()?;
                let _damage_on_hurt = buf.get_bool().ok()?;
                if wire_version >= JavaMinecraftVersion::V_1_21_5 {
                    let _equip_on_interact = buf.get_bool().ok()?;
                }
                if wire_version >= JavaMinecraftVersion::V_1_21_6 {
                    let _can_be_sheared = buf.get_bool().ok()?;
                    skip_sound_event_wire(buf)?;
                }
            }
            DataComponent::FireworkExplosion => {
                let _shape = buf.get_var_int().ok()?;
                let n_colors = buf.get_var_int().ok()?.0;
                if !(0..=256).contains(&n_colors) {
                    return None;
                }
                skip_bytes(buf, (n_colors as usize) * 4)?;
                let n_fades = buf.get_var_int().ok()?.0;
                if !(0..=256).contains(&n_fades) {
                    return None;
                }
                skip_bytes(buf, (n_fades as usize) * 4)?;
                let _trail = buf.get_bool().ok()?;
                let _twinkle = buf.get_bool().ok()?;
            }
            DataComponent::Fireworks => {
                let _flight_duration = buf.get_var_int().ok()?;
                let n_exp = buf.get_var_int().ok()?.0;
                if !(0..=256).contains(&n_exp) {
                    return None;
                }
                for _ in 0..n_exp {
                    let _shape = buf.get_var_int().ok()?;
                    let n_colors = buf.get_var_int().ok()?.0;
                    if !(0..=256).contains(&n_colors) {
                        return None;
                    }
                    skip_bytes(buf, (n_colors as usize) * 4)?;
                    let n_fades = buf.get_var_int().ok()?.0;
                    if !(0..=256).contains(&n_fades) {
                        return None;
                    }
                    skip_bytes(buf, (n_fades as usize) * 4)?;
                    let _trail = buf.get_bool().ok()?;
                    let _twinkle = buf.get_bool().ok()?;
                }
            }
            DataComponent::Weapon => {
                let _dmg_per_atk = buf.get_var_int().ok()?;
                let _disable_sec = buf.get_f32_be().ok()?;
            }
            DataComponent::BreakSound => {
                skip_sound_event_wire(buf)?;
            }
            DataComponent::Repairable => {
                skip_idset_wire(buf)?;
            }
            DataComponent::PotionContents => {
                if buf.get_bool().ok()? {
                    let _potion_id = buf.get_var_int().ok()?;
                }
                if buf.get_bool().ok()? {
                    let _color = buf.get_i32_be().ok()?;
                }
                skip_status_effects_wire(buf)?;
                if buf.get_bool().ok()? {
                    let _custom_name = buf.get_str_borrowed().ok()?;
                }
            }
            DataComponent::Tool => {
                let n_rules = buf.get_var_int().ok()?.0;
                if !(0..=128).contains(&n_rules) {
                    return None;
                }
                for _ in 0..n_rules {
                    skip_idset_wire(buf)?;
                    if buf.get_bool().ok()? {
                        let _speed = buf.get_f32_be().ok()?;
                    }
                    if buf.get_bool().ok()? {
                        let _correct = buf.get_bool().ok()?;
                    }
                }
                let _default_speed = buf.get_f32_be().ok()?;
                let _dmg_per_block = buf.get_var_int().ok()?;
                if wire_version >= JavaMinecraftVersion::V_1_21_5 {
                    let _destroy_creative = buf.get_bool().ok()?;
                }
            }
            DataComponent::BlocksAttacks => {
                let _delay = buf.get_f32_be().ok()?;
                let _disable_scale = buf.get_f32_be().ok()?;
                let n_red = buf.get_var_int().ok()?.0;
                if !(0..=64).contains(&n_red) {
                    return None;
                }
                for _ in 0..n_red {
                    let _angle = buf.get_f32_be().ok()?;
                    if buf.get_bool().ok()? {
                        skip_idset_wire(buf)?;
                    }
                    let _base = buf.get_f32_be().ok()?;
                    let _factor = buf.get_f32_be().ok()?;
                }
                let _thresh = buf.get_f32_be().ok()?;
                let _base = buf.get_f32_be().ok()?;
                let _factor = buf.get_f32_be().ok()?;
                if buf.get_bool().ok()? {
                    let _bypass_tag = buf.get_str_borrowed().ok()?;
                }
                for _ in 0..2 {
                    if buf.get_bool().ok()? {
                        skip_sound_event_wire(buf)?;
                    }
                }
            }
            DataComponent::AttributeModifiers => {
                let len = buf.get_var_int().ok()?.0;
                if !(0..=128).contains(&len) {
                    return None;
                }
                for _ in 0..len {
                    let _attr = buf.get_var_int().ok()?;
                    let _id = buf.get_str_borrowed().ok()?;
                    let _amount = buf.get_f64_be().ok()?;
                    let _op = buf.get_var_int().ok()?;
                    let _slot = buf.get_var_int().ok()?;
                    if wire_version >= JavaMinecraftVersion::V_1_21_6 {
                        let disp = buf.get_var_int().ok()?.0;
                        if disp == 2 {
                            skip_unnamed_nbt(buf)?;
                        }
                    }
                }
                if is_1_21_4 {
                    let _show = buf.get_bool().ok()?;
                }
            }
            _ => {
                return if allow_partial_components {
                    Some(tracked)
                } else {
                    None
                };
            }
        }
    }

    for _ in 0..num_to_remove {
        let raw_comp_id = buf.get_var_int().ok()?.0;
        if let Some(host_comp_id) =
            crate::protocol_compat::remap_data_component_to_host(wire_version, raw_comp_id)
            && let Some(comp) = DataComponent::try_from_id(host_comp_id)
        {
            match comp {
                DataComponent::Glider => tracked.has_glider = false,
                DataComponent::Consumable => tracked.is_consumable = false,
                DataComponent::UseEffects => tracked.use_effects_speed_multiplier = None,
                DataComponent::MaxDamage => tracked.max_damage = 0,
                DataComponent::AttackRange => tracked.attack_range = None,
                DataComponent::MinimumAttackCharge => tracked.min_attack_charge = None,
                _ => {}
            }
        }
    }

    Some(tracked)
}

/// Decode `SET_PLAYER_INVENTORY` across `1.21.4`..=`26.4.1` (zero `Box::leak`).
pub fn decode_set_player_inventory_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, TrackedItem)> {
    let slot = buf.get_var_int().ok()?.0;
    let item = decode_item_stack_versioned(buf, wire_version, true)?;
    Some((slot, item))
}

/// Decode `SET_PLAYER_INVENTORY` (`26.4.1`, zero `Box::leak`).
pub fn decode_set_player_inventory(buf: &mut &[u8]) -> Option<(i32, TrackedItem)> {
    decode_set_player_inventory_versioned(buf, VERSION)
}

/// Decode `CONTAINER_SET_SLOT` across `1.21.4`..=`26.4.1` (zero `Box::leak`).
pub fn decode_set_container_slot_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, i32, i16, TrackedItem)> {
    let window_id = buf.get_container_id(&wire_version).ok()?.0;
    let state_id = buf.get_var_int().ok()?.0;
    let slot = buf.get_i16_be().ok()?;
    let item = decode_item_stack_versioned(buf, wire_version, true)?;
    Some((window_id, state_id, slot, item))
}

/// Decode `CONTAINER_SET_SLOT` (`26.4.1`, zero `Box::leak`).
pub fn decode_set_container_slot(buf: &mut &[u8]) -> Option<(i32, i32, i16, TrackedItem)> {
    decode_set_container_slot_versioned(buf, VERSION)
}

/// Decode `CONTAINER_SET_CONTENT` across `1.21.4`..=`26.4.1` (zero `Box::leak`).
pub fn decode_set_container_content_versioned(
    buf: &mut &[u8],
    wire_version: JavaMinecraftVersion,
) -> Option<(i32, i32, Vec<TrackedItem>)> {
    let window_id = buf.get_container_id(&wire_version).ok()?.0;
    let state_id = buf.get_var_int().ok()?.0;
    let count = buf.get_var_int().ok()?.0;
    if !(0..=MAX_CONTAINER_SLOTS).contains(&count) {
        return None;
    }
    let mut items = Vec::with_capacity(count as usize);
    for _ in 0..count {
        items.push(decode_item_stack_versioned(buf, wire_version, false)?);
    }
    let _carried = decode_item_stack_versioned(buf, wire_version, true);
    Some((window_id, state_id, items))
}

/// Decode `CONTAINER_SET_CONTENT` (`26.4.1`, zero `Box::leak`).
pub fn decode_set_container_content(buf: &mut &[u8]) -> Option<(i32, i32, Vec<TrackedItem>)> {
    decode_set_container_content_versioned(buf, VERSION)
}
