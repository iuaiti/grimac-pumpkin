//! Latency-compensated world replica (`CompensatedWorld`), world border extents
//! (`PacketWorldBorder`), fluid flow (`FluidTypeFlowing`), and piston/shulker tracking.

use std::collections::HashMap;

use pumpkin_data::block_properties::{DoorHinge, DoubleBlockHalf, Facing};
use pumpkin_data::block_state::BlockState;
use pumpkin_data::fluid::Fluid;
use pumpkin_data::{Block, BlockDirection, BlockId, BlockStateId, Property, PropertyKey};
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::version::JavaMinecraftVersion;
use rustc_hash::FxHashMap;

use crate::data::{PistonData, ShulkerData};
use crate::latency::now_millis;
use crate::math::{Aabb, GrimMath, Vec3d};

/// Pack chunk `(cx, cz)` into a 64-bit map key matching `CompensatedWorld.chunkPositionToLong`.
#[inline]
#[must_use]
pub const fn chunk_pos_key(cx: i32, cz: i32) -> u64 {
    ((cx as u32 as u64) << 32) | (cz as u32 as u64)
}

/// Compact storage backing a 16x16x16 chunk section.
///
/// Incoming `LEVEL_CHUNK_WITH_LIGHT` sections stay in their wire-packed paletted form
/// (`Single` / `Indirect` / `Direct`) with O(1) reads and zero 4096-block unpacking loops,
/// and only expand lazily to `Dense` if a block inside that section is mutated via `set()`.
#[derive(Debug, Clone)]
enum SectionStorage {
    /// All 4096 entries share one block state ID (`bits == 0`).
    Single(u16),
    /// Wire-packed indirect paletted container (`bits` in `1..=8`): raw big-endian `u64` words.
    Indirect {
        bits: u8,
        palette: Box<[u16]>,
        data: Box<[u8]>,
    },
    /// Wire-packed direct container (`bits` in `9..=32`): raw big-endian `u64` words.
    Direct {
        bits: u8,
        wire_version: Option<JavaMinecraftVersion>,
        data: Box<[u8]>,
    },
    /// Expanded mutable 4096-block array (materialized lazily on first mutation).
    Dense(Box<[u16; 4096]>),
}

/// Read one packed entry `idx` (`0..4096`) out of raw big-endian `u64` words.
#[inline]
fn read_packed_entry(data: &[u8], bits: u8, idx: usize) -> Option<u64> {
    let (word_idx, bit_off, mask) = match bits {
        4 => (idx >> 4, (idx & 15) << 2, 0xF_u64),
        8 => (idx >> 3, (idx & 7) << 3, 0xFF_u64),
        16 => (idx >> 2, (idx & 3) << 4, 0xFFFF_u64),
        b => {
            let bpe = usize::from(b);
            if bpe == 0 || bpe > 32 {
                return None;
            }
            let entries_per_long = 64 / bpe;
            let wi = idx / entries_per_long;
            let slot = idx - wi * entries_per_long;
            (wi, slot * bpe, (1_u64 << bpe) - 1)
        }
    };
    let byte_off = word_idx.checked_mul(8)?;
    let arr: [u8; 8] = data.get(byte_off..byte_off + 8)?.try_into().ok()?;
    let word = u64::from_be_bytes(arr);
    Some((word >> bit_off) & mask)
}

/// 16x16x16 chunk section storing `BlockStateId`s.
#[derive(Debug, Clone)]
pub struct ChunkSection {
    /// Flattened `(y << 8) | (z << 4) | x` indexing.
    storage: SectionStorage,
    non_air_count: u16,
    fluid_count: u16,
}

impl Default for ChunkSection {
    fn default() -> Self {
        Self {
            storage: SectionStorage::Single(0),
            non_air_count: 0,
            fluid_count: 0,
        }
    }
}

impl ChunkSection {
    #[must_use]
    pub fn from_raw_blocks(blocks: Box<[u16; 4096]>) -> Self {
        let (non_air_count, fluid_count) = Self::count_dense(&blocks);
        Self {
            storage: SectionStorage::Dense(blocks),
            non_air_count,
            fluid_count,
        }
    }

    /// Construct a zero-allocation single-value section (`bits == 0`).
    #[must_use]
    pub fn from_single(state_id: u16, non_air_count: u16, liquid_count: Option<u16>) -> Self {
        let fluid_count = liquid_count.unwrap_or_else(|| {
            if state_id != 0 && BlockStateId::new_or_air(state_id).to_state().is_liquid() {
                4096
            } else {
                0
            }
        });
        Self {
            storage: SectionStorage::Single(state_id),
            non_air_count,
            fluid_count,
        }
    }

    /// Construct a compact wire-packed indirect paletted section (`bits` in `1..=8`)
    /// without unpacking 4096 blocks.
    #[must_use]
    pub fn from_indirect(
        bits: u8,
        palette: Box<[u16]>,
        data: Box<[u8]>,
        non_air_count: u16,
        liquid_count: Option<u16>,
    ) -> Self {
        let fluid_count = liquid_count.unwrap_or_else(|| {
            u16::from(
                palette
                    .iter()
                    .any(|&id| id != 0 && BlockStateId::new_or_air(id).to_state().is_liquid()),
            )
        });
        Self {
            storage: SectionStorage::Indirect {
                bits,
                palette,
                data,
            },
            non_air_count,
            fluid_count,
        }
    }

    /// Construct a compact wire-packed direct section (`bits` in `9..=32`)
    /// without unpacking 4096 blocks.
    #[must_use]
    pub fn from_direct(
        bits: u8,
        wire_version: Option<JavaMinecraftVersion>,
        data: Box<[u8]>,
        non_air_count: u16,
        liquid_count: Option<u16>,
    ) -> Self {
        Self {
            storage: SectionStorage::Direct {
                bits,
                wire_version,
                data,
            },
            non_air_count,
            fluid_count: liquid_count.unwrap_or(1),
        }
    }

    fn count_dense(blocks: &[u16; 4096]) -> (u16, u16) {
        let mut non_air_count = 0_u16;
        let mut fluid_count = 0_u16;
        for &raw in blocks {
            if raw == 0 {
                continue;
            }
            let st = BlockStateId::new_or_air(raw).to_state();
            if !st.is_air() {
                non_air_count = non_air_count.saturating_add(1);
            }
            if st.is_liquid() {
                fluid_count = fluid_count.saturating_add(1);
            }
        }
        (non_air_count, fluid_count)
    }

    #[inline]
    #[must_use]
    pub const fn index(lx: i32, ly: i32, lz: i32) -> usize {
        (((ly & 0xF) as usize) << 8) | (((lz & 0xF) as usize) << 4) | ((lx & 0xF) as usize)
    }

    #[inline]
    #[must_use]
    fn get_index(&self, idx: usize) -> BlockStateId {
        match &self.storage {
            SectionStorage::Single(id) => BlockStateId::new_or_air(*id),
            SectionStorage::Indirect {
                bits,
                palette,
                data,
            } => {
                let Some(raw) = read_packed_entry(data, *bits, idx) else {
                    return BlockStateId::AIR;
                };
                BlockStateId::new_or_air(palette.get(raw as usize).copied().unwrap_or(0))
            }
            SectionStorage::Direct {
                bits,
                wire_version,
                data,
            } => {
                let Some(raw) = read_packed_entry(data, *bits, idx) else {
                    return BlockStateId::AIR;
                };
                let state_id = match *wire_version {
                    Some(ver) => crate::protocol_compat::remap_block_state_to_host(ver, raw as u16),
                    None => raw as u16,
                };
                BlockStateId::new_or_air(state_id)
            }
            SectionStorage::Dense(blocks) => BlockStateId::new_or_air(blocks[idx]),
        }
    }

    #[inline]
    #[must_use]
    pub fn get(&self, lx: i32, ly: i32, lz: i32) -> BlockStateId {
        self.get_index(Self::index(lx, ly, lz))
    }

    fn expand_to_dense(&mut self) {
        if matches!(self.storage, SectionStorage::Dense(_)) {
            return;
        }
        let mut blocks = Box::new([0_u16; 4096]);
        match &self.storage {
            SectionStorage::Single(id) => {
                if *id != 0 {
                    blocks.fill(*id);
                    let st = BlockStateId::new_or_air(*id).to_state();
                    self.non_air_count = if st.is_air() { 0 } else { 4096 };
                    self.fluid_count = if st.is_liquid() { 4096 } else { 0 };
                } else {
                    self.non_air_count = 0;
                    self.fluid_count = 0;
                }
            }
            SectionStorage::Indirect {
                bits,
                palette,
                data,
            } => {
                let bpe = usize::from(*bits);
                let entries_per_long = if bpe > 0 { 64 / bpe } else { 0 };
                if entries_per_long > 0 {
                    let mask = (1_u64 << bpe) - 1;
                    let mut idx = 0_usize;
                    for chunk in data.chunks_exact(8) {
                        let Ok(arr) = <[u8; 8]>::try_from(chunk) else {
                            break;
                        };
                        let word = u64::from_be_bytes(arr);
                        for slot in 0..entries_per_long {
                            if idx >= 4096 {
                                break;
                            }
                            let raw = ((word >> (slot * bpe)) & mask) as usize;
                            blocks[idx] = palette.get(raw).copied().unwrap_or(0);
                            idx += 1;
                        }
                    }
                }
                let (na, fl) = Self::count_dense(&blocks);
                self.non_air_count = na;
                self.fluid_count = fl;
            }
            SectionStorage::Direct {
                bits,
                wire_version,
                data,
            } => {
                let bpe = usize::from(*bits);
                let entries_per_long = if bpe > 0 { 64 / bpe } else { 0 };
                if entries_per_long > 0 {
                    let mask = if bpe >= 64 {
                        u64::MAX
                    } else {
                        (1_u64 << bpe) - 1
                    };
                    let mut idx = 0_usize;
                    for chunk in data.chunks_exact(8) {
                        let Ok(arr) = <[u8; 8]>::try_from(chunk) else {
                            break;
                        };
                        let word = u64::from_be_bytes(arr);
                        for slot in 0..entries_per_long {
                            if idx >= 4096 {
                                break;
                            }
                            let raw = ((word >> (slot * bpe)) & mask) as u16;
                            blocks[idx] = match *wire_version {
                                Some(ver) => {
                                    crate::protocol_compat::remap_block_state_to_host(ver, raw)
                                }
                                None => raw,
                            };
                            idx += 1;
                        }
                    }
                }
                let (na, fl) = Self::count_dense(&blocks);
                self.non_air_count = na;
                self.fluid_count = fl;
            }
            SectionStorage::Dense(_) => return,
        }
        self.storage = SectionStorage::Dense(blocks);
    }

    pub fn set(&mut self, lx: i32, ly: i32, lz: i32, id: BlockStateId) -> BlockStateId {
        let idx = Self::index(lx, ly, lz);
        let old = self.get_index(idx);
        if old == id {
            return old;
        }
        self.expand_to_dense();
        let SectionStorage::Dense(ref mut blocks) = self.storage else {
            return old;
        };
        let old_state = old.to_state();
        let new_state = id.to_state();
        if !old_state.is_air() {
            self.non_air_count = self.non_air_count.saturating_sub(1);
        }
        if !new_state.is_air() {
            self.non_air_count = self.non_air_count.saturating_add(1);
        }
        if old_state.is_liquid() {
            self.fluid_count = self.fluid_count.saturating_sub(1);
        }
        if new_state.is_liquid() {
            self.fluid_count = self.fluid_count.saturating_add(1);
        }
        blocks[idx] = id.as_u16();
        old
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.non_air_count == 0
    }

    #[must_use]
    pub const fn has_fluid(&self) -> bool {
        self.fluid_count != 0
    }
}

/// Chunk column storing vertical sections and the transaction ID that loaded it.
#[derive(Debug, Clone)]
pub struct ChunkColumn {
    pub x: i32,
    pub z: i32,
    pub sections: Vec<Option<ChunkSection>>,
    pub transaction: i32,
}

impl ChunkColumn {
    #[must_use]
    pub fn new(x: i32, z: i32, section_count: usize, transaction: i32) -> Self {
        Self {
            x,
            z,
            sections: vec![None; section_count],
            transaction,
        }
    }

    #[must_use]
    pub const fn from_sections(
        x: i32,
        z: i32,
        sections: Vec<Option<ChunkSection>>,
        transaction: i32,
    ) -> Self {
        Self {
            x,
            z,
            sections,
            transaction,
        }
    }
}

/// Block prediction record matching `BlockPrediction`.
#[derive(Debug, Clone)]
pub struct BlockPrediction {
    pub group_id: u64,
    pub original_state: BlockStateId,
    pub player_x: f64,
    pub player_y: f64,
    pub player_z: f64,
}

/// World border extent model matching `utils/worldborder/*` (incl. 1.21.11+ tick-based quirk).
#[derive(Debug, Clone)]
pub enum BorderExtent {
    Static {
        size: f64,
    },
    RealTimeMoving {
        from: f64,
        to: f64,
        start_ms: u64,
        end_ms: u64,
    },
    TickBasedMoving {
        from: f64,
        to: f64,
        duration_ticks: i64,
        progress_ticks: i64,
        size: f64,
        /// GrimAC quirk: 26.x bounds read `previous_size`, not `size`.
        previous_size: f64,
    },
}

impl BorderExtent {
    #[must_use]
    pub fn current_size(&self) -> f64 {
        match *self {
            Self::Static { size } => size,
            Self::RealTimeMoving {
                from,
                to,
                start_ms,
                end_ms,
            } => {
                let now = now_millis();
                if now >= end_ms || end_ms <= start_ms {
                    to
                } else {
                    let progress = (now.saturating_sub(start_ms)) as f64 / (end_ms - start_ms) as f64;
                    if progress < 1.0 {
                        GrimMath::lerp(progress, from, to)
                    } else {
                        to
                    }
                }
            }
            Self::TickBasedMoving { previous_size, .. } => previous_size,
        }
    }

    pub fn tick(&mut self) {
        match *self {
            Self::Static { .. } => {}
            Self::RealTimeMoving { to, end_ms, .. } => {
                if now_millis() >= end_ms {
                    *self = Self::Static { size: to };
                }
            }
            Self::TickBasedMoving {
                from,
                to,
                duration_ticks,
                ref mut progress_ticks,
                ref mut size,
                ref mut previous_size,
            } => {
                if *progress_ticks > 0 {
                    *progress_ticks -= 1;
                    *previous_size = *size;
                    *size = if duration_ticks <= 0 {
                        to
                    } else {
                        let p = (duration_ticks - *progress_ticks) as f64 / duration_ticks as f64;
                        if p < 1.0 {
                            GrimMath::lerp(p, from, to)
                        } else {
                            to
                        }
                    };
                }
                if *progress_ticks <= 0 {
                    *self = Self::Static { size: to };
                }
            }
        }
    }
}

/// Latency-compensated world border (`PacketWorldBorder`).
#[derive(Debug, Clone)]
pub struct CompensatedWorldBorder {
    pub center_x: f64,
    pub center_z: f64,
    pub absolute_max_size: f64,
    pub extent: BorderExtent,
}

impl Default for CompensatedWorldBorder {
    fn default() -> Self {
        Self {
            center_x: 0.0,
            center_z: 0.0,
            absolute_max_size: 29_999_984.0,
            extent: BorderExtent::Static { size: 5.999_997E7 },
        }
    }
}

impl CompensatedWorldBorder {
    #[must_use]
    pub fn min_x(&self) -> f64 {
        (self.center_x - self.extent.current_size() / 2.0)
            .clamp(-self.absolute_max_size, self.absolute_max_size)
    }

    #[must_use]
    pub fn max_x(&self) -> f64 {
        (self.center_x + self.extent.current_size() / 2.0)
            .clamp(-self.absolute_max_size, self.absolute_max_size)
    }

    #[must_use]
    pub fn min_z(&self) -> f64 {
        (self.center_z - self.extent.current_size() / 2.0)
            .clamp(-self.absolute_max_size, self.absolute_max_size)
    }

    #[must_use]
    pub fn max_z(&self) -> f64 {
        (self.center_z + self.extent.current_size() / 2.0)
            .clamp(-self.absolute_max_size, self.absolute_max_size)
    }

    pub fn set_size(&mut self, diameter: f64) {
        self.extent = BorderExtent::Static { size: diameter };
    }

    pub fn set_lerp_for_version(
        &mut self,
        old_diameter: f64,
        new_diameter: f64,
        speed_ticks: i64,
        client_version: JavaMinecraftVersion,
    ) {
        if speed_ticks <= 0 || old_diameter == new_diameter {
            self.set_size(new_diameter);
        } else if client_version >= JavaMinecraftVersion::V_1_21_11 {
            self.extent = BorderExtent::TickBasedMoving {
                from: old_diameter,
                to: new_diameter,
                duration_ticks: speed_ticks,
                progress_ticks: speed_ticks,
                size: old_diameter,
                previous_size: old_diameter,
            };
        } else {
            let now = now_millis();
            let duration_ms = (speed_ticks as u64).saturating_mul(50);
            self.extent = BorderExtent::RealTimeMoving {
                from: old_diameter,
                to: new_diameter,
                start_ms: now,
                end_ms: now.saturating_add(duration_ms),
            };
        }
    }

    pub fn set_lerp_ticks(&mut self, old_diameter: f64, new_diameter: f64, speed_ticks: i64) {
        self.set_lerp_for_version(
            old_diameter,
            new_diameter,
            speed_ticks,
            JavaMinecraftVersion::V_26_4_1,
        );
    }

    pub fn tick(&mut self) {
        self.extent.tick();
    }
}

/// Per-player latency-compensated world state (`CompensatedWorld`).
#[derive(Debug)]
pub struct CompensatedWorld {
    pub chunks: FxHashMap<u64, ChunkColumn>,
    pub min_height: i32,
    pub max_height: i32,
    pub fast_lava: bool,
    pub is_raining: bool,
    pub active_pistons: Vec<PistonData>,
    pub open_shulker_boxes: Vec<ShulkerData>,
    pub border: CompensatedWorldBorder,
    // 1.19+ / 26.4.1 block prediction tracking
    pub is_currently_predicting: bool,
    next_group_id: u64,
    currently_changed_blocks: Vec<BlockPos>,
    original_server_blocks: FxHashMap<i64, BlockPrediction>,
    pending_predictions: HashMap<i32, (u64, Vec<BlockPos>)>,
}

impl Default for CompensatedWorld {
    fn default() -> Self {
        Self {
            chunks: FxHashMap::default(),
            min_height: -64,
            max_height: 320,
            fast_lava: false,
            is_raining: false,
            active_pistons: Vec::new(),
            open_shulker_boxes: Vec::new(),
            border: CompensatedWorldBorder::default(),
            is_currently_predicting: false,
            next_group_id: 1,
            currently_changed_blocks: Vec::new(),
            original_server_blocks: FxHashMap::default(),
            pending_predictions: HashMap::new(),
        }
    }
}

impl CompensatedWorld {
    pub fn set_dimension(&mut self, min_y: i32, height: i32) {
        self.min_height = min_y;
        self.max_height = min_y + height;
        self.fast_lava = false;
    }

    pub fn set_dimension_with_lava(&mut self, min_y: i32, height: i32, fast_lava: bool) {
        self.min_height = min_y;
        self.max_height = min_y + height;
        self.fast_lava = fast_lava;
    }

    pub fn clear_for_world_change(&mut self) {
        self.chunks.clear();
        self.active_pistons.clear();
        self.open_shulker_boxes.clear();
        self.is_raining = false;
        self.clear_predictions();
    }

    pub fn clear_predictions(&mut self) {
        self.is_currently_predicting = false;
        self.currently_changed_blocks.clear();
        self.original_server_blocks.clear();
        self.pending_predictions.clear();
    }

    pub fn add_column(&mut self, column: ChunkColumn) {
        self.chunks.insert(chunk_pos_key(column.x, column.z), column);
    }

    pub fn remove_chunk(&mut self, cx: i32, cz: i32) {
        self.chunks.remove(&chunk_pos_key(cx, cz));
    }

    #[must_use]
    pub fn get_column(&self, cx: i32, cz: i32) -> Option<&ChunkColumn> {
        self.chunks.get(&chunk_pos_key(cx, cz))
    }

    #[must_use]
    pub fn is_chunk_loaded(&self, cx: i32, cz: i32) -> bool {
        self.chunks.contains_key(&chunk_pos_key(cx, cz))
    }

    #[must_use]
    pub fn are_chunks_unloaded_at(
        &self,
        min_x: i32,
        min_y: i32,
        min_z: i32,
        max_x: i32,
        max_y: i32,
        max_z: i32,
    ) -> bool {
        if max_y < self.min_height || min_y >= self.max_height {
            return true;
        }
        for cx in (min_x >> 4)..=(max_x >> 4) {
            for cz in (min_z >> 4)..=(max_z >> 4) {
                if !self.is_chunk_loaded(cx, cz) {
                    return true;
                }
            }
        }
        false
    }

    /// Read block state ID from compensated chunk cache; returns `BlockStateId::AIR` if unloaded/OOB.
    #[must_use]
    pub fn get_block_state_id(&self, x: i32, y: i32, z: i32) -> BlockStateId {
        let offset_y = y - self.min_height;
        if offset_y < 0 {
            return BlockStateId::AIR;
        }
        let sec_idx = (offset_y >> 4) as usize;
        let Some(col) = self.chunks.get(&chunk_pos_key(x >> 4, z >> 4)) else {
            return BlockStateId::AIR;
        };
        let Some(Some(sec)) = col.sections.get(sec_idx) else {
            return BlockStateId::AIR;
        };
        sec.get(x, offset_y, z)
    }

    #[must_use]
    pub fn get_block_state(&self, x: i32, y: i32, z: i32) -> &'static BlockState {
        self.get_block_state_id(x, y, z).to_state()
    }

    #[must_use]
    pub fn get_block(&self, x: i32, y: i32, z: i32) -> &'static Block {
        self.get_block_state_id(x, y, z).to_block()
    }

    #[must_use]
    pub fn get_block_state_pos(&self, pos: BlockPos) -> &'static BlockState {
        self.get_block_state(pos.0.x, pos.0.y, pos.0.z)
    }

    #[must_use]
    pub fn get_block_pos(&self, pos: BlockPos) -> &'static Block {
        self.get_block(pos.0.x, pos.0.y, pos.0.z)
    }

    /// Update a block state in the compensated replica with client-prediction preservation.
    pub fn update_block(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        state_id: BlockStateId,
        player_pos: Vec3d,
    ) -> Option<(BlockStateId, BlockStateId)> {
        let key = GrimMath::as_long(x, y, z);
        if self.is_currently_predicting {
            let group_id = self.next_group_id;
            let current = self.get_block_state_id(x, y, z);
            self.original_server_blocks
                .entry(key)
                .and_modify(|p| p.group_id = group_id)
                .or_insert(BlockPrediction {
                    group_id,
                    original_state: current,
                    player_x: player_pos.x,
                    player_y: player_pos.y,
                    player_z: player_pos.z,
                });
            self.currently_changed_blocks.push(BlockPos::new(x, y, z));
        } else if let Some(pred) = self.original_server_blocks.get_mut(&key) {
            // Defer server update until prediction sequence is acknowledged.
            pred.original_state = state_id;
            return None;
        }

        let offset_y = y - self.min_height;
        if offset_y < 0 {
            return None;
        }
        let sec_idx = (offset_y >> 4) as usize;
        let col = self.chunks.get_mut(&chunk_pos_key(x >> 4, z >> 4))?;
        let slot = col.sections.get_mut(sec_idx)?;
        let sec = slot.get_or_insert_with(ChunkSection::default);
        let old = sec.set(x, offset_y, z, state_id);
        if old == state_id {
            None
        } else {
            Some((old, state_id))
        }
    }

    pub fn start_predicting(&mut self) {
        self.is_currently_predicting = true;
    }

    pub fn stop_predicting(&mut self, sequence_id: i32) {
        self.is_currently_predicting = false;
        if self.currently_changed_blocks.is_empty() {
            return;
        }
        let group_id = self.next_group_id;
        self.next_group_id = self.next_group_id.wrapping_add(1).max(1);
        let blocks = std::mem::take(&mut self.currently_changed_blocks);
        self.pending_predictions.insert(sequence_id, (group_id, blocks));
    }

    /// Returns `true` when any client block prediction is still awaiting `BLOCK_CHANGED_ACK`.
    #[must_use]
    pub fn has_pending_predictions(&self) -> bool {
        !self.pending_predictions.is_empty() || !self.original_server_blocks.is_empty()
    }

    /// If `(x, y, z)` currently holds a client-predicted `AIR` block from an unacknowledged break
    /// whose real server block in `original_server_blocks` is non-air (e.g. spawn protection rejected
    /// the break with `BLOCK_UPDATE` before `BLOCK_CHANGED_ACK`'s ping returned), return the real
    /// server block state so `AirLiquidBreak` does not false-flag while real air breaks still flag.
    #[must_use]
    pub fn resolve_predicted_air_to_server_block(&self, x: i32, y: i32, z: i32) -> Option<BlockStateId> {
        if !self.get_block_state_id(x, y, z).to_state().is_air() {
            return None;
        }
        let pred = self.original_server_blocks.get(&GrimMath::as_long(x, y, z))?;
        if pred.original_state.to_state().is_air() {
            return None;
        }
        Some(pred.original_state)
    }

    /// Returns reverted positions so caller can snap player back if stuck inside reverted block.
    pub fn confirm_prediction(&mut self, ack_sequence: i32) -> Vec<(BlockPos, BlockStateId, Vec3d)> {
        let keys: Vec<i32> = self
            .pending_predictions
            .keys()
            .copied()
            .filter(|&k| k <= ack_sequence)
            .collect();
        let mut reverted = Vec::new();
        for seq in keys {
            if let Some((group_id, blocks)) = self.pending_predictions.remove(&seq) {
                for pos in blocks {
                    let key = GrimMath::as_long(pos.0.x, pos.0.y, pos.0.z);
                    let owns = self
                        .original_server_blocks
                        .get(&key)
                        .is_some_and(|p| p.group_id == group_id);
                    if owns && let Some(pred) = self.original_server_blocks.remove(&key) {
                        let current = self.get_block_state_id(pos.0.x, pos.0.y, pos.0.z);
                        if current != pred.original_state {
                            let _ = self.set_block_raw(pos.0.x, pos.0.y, pos.0.z, pred.original_state);
                            reverted.push((
                                pos,
                                pred.original_state,
                                Vec3d::new(pred.player_x, pred.player_y, pred.player_z),
                            ));
                        }
                    }
                }
            }
        }
        reverted
    }

    fn set_block_raw(&mut self, x: i32, y: i32, z: i32, state_id: BlockStateId) -> Option<BlockStateId> {
        let offset_y = y - self.min_height;
        if offset_y < 0 {
            return None;
        }
        let sec_idx = (offset_y >> 4) as usize;
        let col = self.chunks.get_mut(&chunk_pos_key(x >> 4, z >> 4))?;
        let slot = col.sections.get_mut(sec_idx)?;
        let sec = slot.get_or_insert_with(ChunkSection::default);
        Some(sec.set(x, offset_y, z, state_id))
    }

    /// `CompensatedWorld.getWaterFluidLevelAt`.
    #[must_use]
    pub fn get_water_fluid_level_at(&self, x: i32, y: i32, z: i32) -> f32 {
        let id = self.get_block_state_id(x, y, z);
        let (fluid, state) = Fluid::fluid_state_of(id);
        if fluid.id != Fluid::WATER.id {
            return 0.0;
        }
        let above_id = self.get_block_state_id(x, y + 1, z);
        if Fluid::of_block_state(above_id).id == Fluid::WATER.id {
            return 1.0;
        }
        if state.falling || state.is_source {
            8.0 / 9.0
        } else {
            state.height
        }
    }

    /// `CompensatedWorld.getLavaFluidLevelAt`.
    #[must_use]
    pub fn get_lava_fluid_level_at(&self, x: i32, y: i32, z: i32) -> f32 {
        let id = self.get_block_state_id(x, y, z);
        let (fluid, state) = Fluid::fluid_state_of(id);
        if fluid.id != Fluid::LAVA.id {
            return 0.0;
        }
        let above_id = self.get_block_state_id(x, y + 1, z);
        if Fluid::of_block_state(above_id).id == Fluid::LAVA.id {
            return 1.0;
        }
        if state.falling || state.is_source {
            8.0 / 9.0
        } else {
            state.height
        }
    }

    #[must_use]
    pub fn get_fluid_level_at(&self, x: i32, y: i32, z: i32) -> f32 {
        self.get_water_fluid_level_at(x, y, z)
            .max(self.get_lava_fluid_level_at(x, y, z))
    }

    #[must_use]
    pub fn is_water_source_block(&self, x: i32, y: i32, z: i32) -> bool {
        let id = self.get_block_state_id(x, y, z);
        let (fluid, state) = Fluid::fluid_state_of(id);
        fluid.id == Fluid::WATER.id && state.is_source
    }

    /// `FluidTypeFlowing.ownHeight`: ignores fluid above unlike `get_*_fluid_level_at`.
    /// Returns `(fluid_id, height)` where `height` is `8/9` for sources/falling/waterlogged/kelp.
    #[must_use]
    pub fn own_fluid_level_at(&self, x: i32, y: i32, z: i32) -> (u16, f32) {
        let id = self.get_block_state_id(x, y, z);
        let (fluid, state) = Fluid::fluid_state_of(id);
        if fluid.id == Fluid::EMPTY.id {
            return (Fluid::EMPTY.id, 0.0);
        }
        let h = if state.falling || state.is_source {
            8.0 / 9.0
        } else {
            state.height
        };
        (fluid.id, h)
    }

    /// Mirrors `Materials.isSolidBlockingBlacklist` (`true` = does NOT block fluid flow).
    #[must_use]
    pub fn is_solid_blocking_blacklist_versioned(
        block: &'static Block,
        state: &'static BlockState,
        client_version: JavaMinecraftVersion,
    ) -> bool {
        if state.is_air() || state.is_liquid() {
            return true;
        }
        let name = block.name;
        if name.ends_with("_banner") {
            return client_version >= JavaMinecraftVersion::V_1_13
                && client_version < JavaMinecraftVersion::V_1_16;
        }
        // Signs and pressure plates block fluid flow in vanilla (`Materials.java:315-335`).
        if name.ends_with("_sign") || name.ends_with("_pressure_plate") {
            return false;
        }
        if name.ends_with("_carpet")
            || name.ends_with("_button")
            || name.ends_with("rail")
            || name.ends_with("_sapling")
            || name.ends_with("torch")
            || name.ends_with("_candle")
            || name.ends_with("coral_fan")
        {
            return true;
        }
        !state.is_solid()
    }

    /// Mirrors `Materials.isSolidBlockingBlacklist` for 1.16+ (`true` = does NOT block fluid flow).
    #[must_use]
    pub fn is_solid_blocking_blacklist(block: &'static Block, state: &'static BlockState) -> bool {
        Self::is_solid_blocking_blacklist_versioned(block, state, JavaMinecraftVersion::V_26_4_1)
    }

    /// Check whether `(x + dir.x, y, z + dir.z)` presents a solid face to falling fluid (`FluidTypeFlowing.isSolidFace`).
    #[must_use]
    fn is_fluid_solid_face(
        &self,
        orig_x: i32,
        y: i32,
        orig_z: i32,
        orig_fluid_id: u16,
        dir: BlockDirection,
        client_version: JavaMinecraftVersion,
    ) -> bool {
        let off = dir.to_offset();
        let x = orig_x + off.x;
        let z = orig_z + off.z;
        let sid = self.get_block_state_id(x, y, z);
        if Fluid::of_block_state(sid).id == orig_fluid_id {
            return false;
        }
        let block = sid.to_block();
        let name = block.name;
        if matches!(name, "ice" | "frosted_ice" | "brittle_ice") || name.ends_with("_leaves") {
            return false;
        }
        if name == "snow" {
            return matches!(
                block.get_property(sid, PropertyKey::Layers),
                Some(Property::Layers(8))
            );
        }
        if matches!(name, "composter" | "soul_sand" | "mud") {
            return true;
        }
        if name == "honey_block" && client_version >= JavaMinecraftVersion::V_26_4 {
            return true;
        }
        let dir_facing = match dir {
            BlockDirection::North => Facing::North,
            BlockDirection::South => Facing::South,
            BlockDirection::East => Facing::East,
            BlockDirection::West => Facing::West,
            BlockDirection::Up => Facing::Up,
            BlockDirection::Down => Facing::Down,
        };
        let opp_facing = match dir.opposite() {
            BlockDirection::North => Facing::North,
            BlockDirection::South => Facing::South,
            BlockDirection::East => Facing::East,
            BlockDirection::West => Facing::West,
            BlockDirection::Up => Facing::Up,
            BlockDirection::Down => Facing::Down,
        };
        if name == "piston" || name == "sticky_piston" {
            if block.get_property(sid, PropertyKey::Facing) == Some(Property::Facing(opp_facing)) {
                return true;
            }
            return sid.to_state().is_full_cube();
        }
        if name == "piston_head" {
            return block.get_property(sid, PropertyKey::Facing) == Some(Property::Facing(dir_facing));
        }
        if name == "ladder" {
            return block.get_property(sid, PropertyKey::Facing) == Some(Property::Facing(opp_facing));
        }
        if name.ends_with("_trapdoor") {
            return matches!(block.get_property(sid, PropertyKey::Open), Some(Property::Open(true)))
                && block.get_property(sid, PropertyKey::Facing) == Some(Property::Facing(opp_facing));
        }
        if name.ends_with("_door") {
            let facing = match block.get_property(sid, PropertyKey::Facing) {
                Some(Property::Facing(f)) => f,
                _ => Facing::East,
            };
            let is_closed = !matches!(block.get_property(sid, PropertyKey::Open), Some(Property::Open(true)));
            let is_right = matches!(
                block.get_property(sid, PropertyKey::Hinge),
                Some(Property::Hinge(DoorHinge::Right))
            );
            let door_dir = match facing {
                Facing::South => {
                    if is_closed {
                        BlockDirection::South
                    } else if is_right {
                        BlockDirection::East
                    } else {
                        BlockDirection::West
                    }
                }
                Facing::West => {
                    if is_closed {
                        BlockDirection::West
                    } else if is_right {
                        BlockDirection::South
                    } else {
                        BlockDirection::North
                    }
                }
                Facing::North => {
                    if is_closed {
                        BlockDirection::North
                    } else if is_right {
                        BlockDirection::West
                    } else {
                        BlockDirection::East
                    }
                }
                _ => {
                    if is_closed {
                        BlockDirection::East
                    } else if is_right {
                        BlockDirection::North
                    } else {
                        BlockDirection::South
                    }
                }
            };
            return door_dir.opposite() == dir;
        }
        if name.ends_with("_stairs") {
            // Exact `FluidTypeFlowing.java:207-208` + `DynamicStair.isSideFull`: passes `dir`, NOT `dir.opposite()`.
            return sid.to_state().is_side_solid(dir);
        }
        sid.to_state().is_full_cube()
    }

    /// Modern `FluidTypeFlowing.getFlow(player, x, y, z)` using `ownHeight` (never creates phantom currents in 2-deep still water!).
    #[must_use]
    pub fn get_fluid_flow_versioned(
        &self,
        x: i32,
        y: i32,
        z: i32,
        client_version: JavaMinecraftVersion,
    ) -> Vec3d {
        let id = self.get_block_state_id(x, y, z);
        let (fluid, state) = Fluid::fluid_state_of(id);
        if fluid.id == Fluid::EMPTY.id {
            return Vec3d::ZERO;
        }
        let (_, self_level) = self.own_fluid_level_at(x, y, z);
        if self_level <= 0.0 {
            return Vec3d::ZERO;
        }

        let affects_flow = |ox: i32, oy: i32, oz: i32| -> bool {
            let oid = self.get_block_state_id(ox, oy, oz);
            let of = Fluid::of_block_state(oid);
            of.id == Fluid::EMPTY.id || of.id == fluid.id
        };
        let own_same = |ox: i32, oy: i32, oz: i32| -> f32 {
            let (fid, h) = self.own_fluid_level_at(ox, oy, oz);
            if fid == fluid.id { h } else { 0.0 }
        };

        let mut vx = 0.0_f64;
        let mut vz = 0.0_f64;
        for dir in [
            BlockDirection::North,
            BlockDirection::East,
            BlockDirection::South,
            BlockDirection::West,
        ] {
            let off = dir.to_offset();
            let nx = x + off.x;
            let nz = z + off.z;
            if !affects_flow(nx, y, nz) {
                continue;
            }
            let adj = own_same(nx, y, nz);
            let mut flow = 0.0_f32;
            if adj == 0.0 {
                let nst = self.get_block_state(nx, y, nz);
                if Self::is_solid_blocking_blacklist_versioned(nst.id.to_block(), nst, client_version)
                    && affects_flow(nx, y - 1, nz)
                {
                    let adj_below = own_same(nx, y - 1, nz);
                    if adj_below > 0.0 {
                        flow = self_level - (adj_below - 0.888_888_9_f32);
                    }
                }
            } else if adj > 0.0 {
                flow = self_level - adj;
            }
            if flow != 0.0 {
                vx += f64::from(off.x) * f64::from(flow);
                vz += f64::from(off.z) * f64::from(flow);
            }
        }

        let mut vec = Vec3d::new(vx, 0.0, vz);
        let block_name = id.to_block().name;
        if (block_name == "water" || block_name == "lava") && state.falling {
            let above_fluid_id = Fluid::of_block_state(self.get_block_state_id(x, y + 1, z)).id;
            let solid_side = [
                BlockDirection::North,
                BlockDirection::East,
                BlockDirection::South,
                BlockDirection::West,
            ]
            .into_iter()
            .any(|dir| {
                self.is_fluid_solid_face(x, y, z, fluid.id, dir, client_version)
                    || self.is_fluid_solid_face(x, y + 1, z, above_fluid_id, dir, client_version)
            });
            if solid_side {
                vec = vec.normalize_vanilla_versioned(client_version).add_xyz(0.0, -6.0, 0.0);
            }
        }
        vec.normalize_vanilla_versioned(client_version)
    }

    /// `26.4.1` wrapper for `get_fluid_flow_versioned`.
    #[must_use]
    pub fn get_fluid_flow(&self, x: i32, y: i32, z: i32) -> Vec3d {
        self.get_fluid_flow_versioned(x, y, z, JavaMinecraftVersion::V_26_4_1)
    }

    /// Predict client-side toggling of doors, trapdoors, and fence gates (`CompensatedWorld.tickOpenable`).
    pub fn tick_openable(&mut self, x: i32, y: i32, z: i32, sequence: i32, player_pos: Vec3d) -> bool {
        let sid = self.get_block_state_id(x, y, z);
        let block = sid.to_block();
        let name = block.name;
        if matches!(name, "iron_door" | "iron_trapdoor") {
            return false;
        }
        let is_door = name.ends_with("_door");
        let is_trapdoor = name.ends_with("_trapdoor");
        let is_gate = name.ends_with("_fence_gate");
        if !is_door && !is_trapdoor && !is_gate {
            return false;
        }
        let Some(Property::Open(currently_open)) = block.get_property(sid, PropertyKey::Open) else {
            return false;
        };
        let Some(toggled) = block.with_property(sid, Property::Open(!currently_open)) else {
            return false;
        };
        self.start_predicting();
        let _ = self.update_block(x, y, z, toggled, player_pos);
        if is_door {
            let other_y = match block.get_property(sid, PropertyKey::Half) {
                Some(Property::DoubleBlockHalf(DoubleBlockHalf::Upper)) => y - 1,
                _ => y + 1,
            };
            let osid = self.get_block_state_id(x, other_y, z);
            let oblock = osid.to_block();
            if oblock.id == block.id
                && let Some(otoggled) = oblock.with_property(osid, Property::Open(!currently_open))
            {
                let _ = self.update_block(x, other_y, z, otoggled, player_pos);
            }
        }
        self.stop_predicting(sequence);
        true
    }

    /// Mirrors `CompensatedWorld.isStuckInRevertedBlock` for `BLOCK_CHANGED_ACK` (`ConfirmPrediction`).
    #[must_use]
    pub fn is_stuck_in_reverted_block(
        &self,
        pos: BlockPos,
        reverted_state: BlockStateId,
        player_bb: Aabb,
    ) -> bool {
        let st = reverted_state.to_state();
        if st.is_air() || st.is_liquid() {
            return false;
        }
        st.get_block_collision_shapes_at(&pos).any(|s| {
            Aabb::from_pumpkin(s)
                .offset(f64::from(pos.0.x), f64::from(pos.0.y), f64::from(pos.0.z))
                .is_intersected(player_bb)
        })
    }

    /// Record a `BLOCK_EVENT` piston extend/retract or shulker lid open/close into compensation lists.
    pub fn record_block_event(
        &mut self,
        pos: BlockPos,
        action_id: u8,
        action_param: u8,
        block_id: u16,
        tx_sent: i32,
    ) {
        let Some(block) = BlockId::new(block_id).map(BlockId::to_block) else {
            return;
        };
        if block.name == "piston" || block.name == "sticky_piston" {
            let dir = match action_param & 7 {
                0 => BlockDirection::Down,
                1 => BlockDirection::Up,
                2 => BlockDirection::North,
                3 => BlockDirection::South,
                4 => BlockDirection::West,
                _ => BlockDirection::East,
            };
            let push_dir = if action_id == 0 { dir } else { dir.opposite() };
            let off = push_dir.to_offset();
            let head_pos = BlockPos::new(pos.0.x + off.x, pos.0.y + off.y, pos.0.z + off.z);
            let boxes = vec![
                Aabb::unit_at(pos.0.x, pos.0.y, pos.0.z),
                Aabb::unit_at(head_pos.0.x, head_pos.0.y, head_pos.0.z),
            ];
            let has_slime = self.get_block(head_pos.0.x, head_pos.0.y, head_pos.0.z).name == "slime_block"
                || self
                    .get_block(
                        head_pos.0.x + off.x,
                        head_pos.0.y + off.y,
                        head_pos.0.z + off.z,
                    )
                    .name
                    == "slime_block";
            self.active_pistons.push(PistonData {
                direction: push_dir,
                boxes,
                is_push: action_id == 0,
                has_slime_block: has_slime,
                has_honey_block: false,
                ticks_alive: 0,
                last_transaction_sent: tx_sent,
            });
        } else if block.name.ends_with("shulker_box") && action_id == 1 {
            if action_param > 0 {
                self.open_shulker_boxes.push(ShulkerData {
                    block_pos: Some(pos),
                    entity_id: None,
                    last_transaction_sent: tx_sent,
                    is_closing: false,
                    ticks_opening_closing: 0,
                });
            } else {
                for s in &mut self.open_shulker_boxes {
                    if s.block_pos == Some(pos) {
                        s.is_closing = true;
                        s.last_transaction_sent = tx_sent;
                    }
                }
            }
        }
    }

    #[must_use]
    pub fn contains_liquid(&self, box_: Aabb) -> bool {
        let min_x = GrimMath::floor(box_.min_x);
        let min_y = GrimMath::floor(box_.min_y);
        let min_z = GrimMath::floor(box_.min_z);
        let max_x = GrimMath::floor(box_.max_x);
        let max_y = GrimMath::floor(box_.max_y);
        let max_z = GrimMath::floor(box_.max_z);
        for x in min_x..=max_x {
            for y in min_y..=max_y {
                for z in min_z..=max_z {
                    if self.get_block_state(x, y, z).is_liquid() {
                        return true;
                    }
                }
            }
        }
        false
    }

    #[must_use]
    pub fn has_material(&self, box_: Aabb, mut pred: impl FnMut(&'static Block, &'static BlockState) -> bool) -> bool {
        let min_x = GrimMath::floor(box_.min_x);
        let min_y = GrimMath::floor(box_.min_y);
        let min_z = GrimMath::floor(box_.min_z);
        let max_x = GrimMath::floor(box_.max_x);
        let max_y = GrimMath::floor(box_.max_y);
        let max_z = GrimMath::floor(box_.max_z);
        for x in min_x..=max_x {
            for z in min_z..=max_z {
                if !self.is_chunk_loaded(x >> 4, z >> 4) {
                    continue;
                }
                for y in min_y..=max_y {
                    let st = self.get_block_state(x, y, z);
                    if pred(st.id.to_block(), st) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Mirrors `CompensatedWorld.tickPlayerInPistonPushingArea` (returns `(mod_x, mod_y, mod_z, bounce_dirs)`).
    pub fn tick_pistons_and_shulkers(&mut self, mut player_box: Aabb) -> (f64, f64, f64, Vec<BlockDirection>) {
        player_box = player_box.expand_uniform(1.0);
        let mut mod_x = 0.0_f64;
        let mut mod_y = 0.0_f64;
        let mut mod_z = 0.0_f64;
        let mut bounces = Vec::new();

        for piston in &self.active_pistons {
            if piston.boxes.iter().any(|b| b.is_collided(player_box)) {
                let off = piston.direction.to_offset();
                let dx = (f64::from(off.x) * 0.51).abs();
                let dy = (f64::from(off.y) * 0.51).abs();
                let dz = (f64::from(off.z) * 0.51).abs();
                mod_x = mod_x.max(dx);
                mod_y = mod_y.max(dy);
                mod_z = mod_z.max(dz);
                player_box = player_box
                    .expand_min(-mod_x, -mod_y, -mod_z)
                    .expand_max(mod_x, mod_y, mod_z);
                if piston.has_slime_block {
                    bounces.push(piston.direction);
                }
            }
        }

        for shulker in &self.open_shulker_boxes {
            if let Some(pos) = shulker.block_pos {
                let sid = self.get_block_state_id(pos.0.x, pos.0.y, pos.0.z);
                let blk = sid.to_block();
                let facing = match blk.get_property(sid, PropertyKey::Facing) {
                    Some(Property::Facing(f)) => f,
                    _ => Facing::Up,
                };
                let mut b = Aabb::unit_at(pos.0.x, pos.0.y, pos.0.z);
                let (sx, sy, sz) = match facing {
                    Facing::Down => {
                        b.min_y -= 1.0;
                        (0.0, 0.51, 0.0)
                    }
                    Facing::Up => {
                        b.max_y += 1.0;
                        (0.0, 0.51, 0.0)
                    }
                    Facing::North => {
                        b.min_z -= 1.0;
                        (0.0, 0.0, 0.51)
                    }
                    Facing::South => {
                        b.max_z += 1.0;
                        (0.0, 0.0, 0.51)
                    }
                    Facing::West => {
                        b.min_x -= 1.0;
                        (0.51, 0.0, 0.0)
                    }
                    Facing::East => {
                        b.max_x += 1.0;
                        (0.51, 0.0, 0.0)
                    }
                };
                if b.is_collided(player_box) {
                    mod_x = mod_x.max(sx);
                    mod_y = mod_y.max(sy);
                    mod_z = mod_z.max(sz);
                    player_box = player_box
                        .expand_min(-mod_x, -mod_y, -mod_z)
                        .expand_max(mod_x, mod_y, mod_z);
                }
            }
        }

        self.remove_invalid_piston_like_stuff(0);
        (mod_x, mod_y, mod_z, bounces)
    }

    pub fn remove_invalid_piston_like_stuff(&mut self, tx_id: i32) {
        if tx_id != 0 {
            self.active_pistons.retain(|p| p.last_transaction_sent >= tx_id);
            self.open_shulker_boxes
                .retain(|s| !s.is_closing || s.last_transaction_sent >= tx_id);
        } else {
            self.active_pistons
                .retain_mut(|p| !p.tick_if_guaranteed_finished());
            self.open_shulker_boxes
                .retain_mut(|s| !s.tick_if_guaranteed_finished());
        }
    }

    #[must_use]
    pub fn is_near_hard_entity_blocks(&self, box_: Aabb) -> bool {
        self.active_pistons
            .iter()
            .any(|p| p.boxes.iter().any(|b| b.is_collided(box_)))
            || self.open_shulker_boxes.iter().any(|s| {
                s.block_pos
                    .is_some_and(|p| Aabb::unit_at(p.0.x, p.0.y, p.0.z).is_collided(box_))
            })
    }
}
