//! Latency-compensated world replica (`CompensatedWorld`), world border extents
//! (`PacketWorldBorder`), fluid flow (`FluidTypeFlowing`), and piston/shulker tracking.

use std::collections::HashMap;

use pumpkin_data::block_state::BlockState;
use pumpkin_data::fluid::Fluid;
use pumpkin_data::{Block, BlockDirection, BlockStateId};
use pumpkin_util::math::position::BlockPos;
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

/// 16x16x16 chunk section storing `BlockStateId`s.
#[derive(Debug, Clone)]
pub struct ChunkSection {
    /// Flattened `(y << 8) | (z << 4) | x` indexing.
    blocks: Box<[u16; 4096]>,
    non_air_count: u16,
    fluid_count: u16,
}

impl Default for ChunkSection {
    fn default() -> Self {
        Self {
            blocks: Box::new([0_u16; 4096]),
            non_air_count: 0,
            fluid_count: 0,
        }
    }
}

impl ChunkSection {
    #[must_use]
    pub fn from_raw_blocks(blocks: Box<[u16; 4096]>) -> Self {
        let mut non_air_count = 0_u16;
        let mut fluid_count = 0_u16;
        for &raw in blocks.iter() {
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
        Self {
            blocks,
            non_air_count,
            fluid_count,
        }
    }

    #[inline]
    #[must_use]
    pub const fn index(lx: i32, ly: i32, lz: i32) -> usize {
        (((ly & 0xF) as usize) << 8) | (((lz & 0xF) as usize) << 4) | ((lx & 0xF) as usize)
    }

    #[inline]
    #[must_use]
    pub fn get(&self, lx: i32, ly: i32, lz: i32) -> BlockStateId {
        BlockStateId::new_or_air(self.blocks[Self::index(lx, ly, lz)])
    }

    pub fn set(&mut self, lx: i32, ly: i32, lz: i32, id: BlockStateId) -> BlockStateId {
        let idx = Self::index(lx, ly, lz);
        let old = BlockStateId::new_or_air(self.blocks[idx]);
        if old == id {
            return old;
        }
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
        self.blocks[idx] = id.as_u16();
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

    pub fn set_lerp_ticks(&mut self, old_diameter: f64, new_diameter: f64, speed_ticks: i64) {
        if speed_ticks <= 0 || old_diameter == new_diameter {
            self.set_size(new_diameter);
        } else {
            self.extent = BorderExtent::TickBasedMoving {
                from: old_diameter,
                to: new_diameter,
                duration_ticks: speed_ticks,
                progress_ticks: speed_ticks,
                size: old_diameter,
                previous_size: old_diameter,
            };
        }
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

    /// Modern `FluidTypeFlowing.getFlow(player, x, y, z)` using `pumpkin_data::Fluid`.
    #[must_use]
    pub fn get_fluid_flow(&self, x: i32, y: i32, z: i32) -> Vec3d {
        let id = self.get_block_state_id(x, y, z);
        let (fluid, state) = Fluid::fluid_state_of(id);
        if fluid.id == Fluid::EMPTY.id {
            return Vec3d::ZERO;
        }
        let self_level = if fluid.id == Fluid::WATER.id {
            self.get_water_fluid_level_at(x, y, z)
        } else if fluid.id == Fluid::LAVA.id {
            self.get_lava_fluid_level_at(x, y, z)
        } else {
            0.0
        };
        if self_level <= 0.0 {
            return Vec3d::ZERO;
        }

        let affects_flow = |ox: i32, oy: i32, oz: i32| -> bool {
            let oid = self.get_block_state_id(ox, oy, oz);
            let of = Fluid::of_block_state(oid);
            of.id == Fluid::EMPTY.id || of.id == fluid.id
        };
        let level_of = |ox: i32, oy: i32, oz: i32| -> f32 {
            if fluid.id == Fluid::WATER.id {
                self.get_water_fluid_level_at(ox, oy, oz)
            } else {
                self.get_lava_fluid_level_at(ox, oy, oz)
            }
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
            let adj = level_of(nx, y, nz);
            let mut flow = 0.0_f32;
            if adj == 0.0 {
                let nstate = self.get_block_state(nx, y, nz);
                if !nstate.is_solid_block() && affects_flow(nx, y - 1, nz) {
                    let adj_below = level_of(nx, y - 1, nz);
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
        if state.falling {
            let solid_side = [
                BlockDirection::North,
                BlockDirection::East,
                BlockDirection::South,
                BlockDirection::West,
            ]
            .into_iter()
            .any(|dir| {
                let off = dir.to_offset();
                let opp = dir.opposite();
                let s0 = self.get_block_state(x + off.x, y, z + off.z);
                let s1 = self.get_block_state(x + off.x, y + 1, z + off.z);
                s0.is_side_solid(opp) || s1.is_side_solid(opp)
            });
            if solid_side {
                vec = vec.normalize_vanilla().add_xyz(0.0, -6.0, 0.0);
            }
        }
        vec.normalize_vanilla()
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
                player_box = player_box.expand_min(-dx, -dy, -dz).expand_max(dx, dy, dz);
                if piston.has_slime_block {
                    bounces.push(piston.direction);
                }
            }
        }

        for shulker in &self.open_shulker_boxes {
            if let Some(pos) = shulker.block_pos {
                let b = Aabb::unit_at(pos.0.x, pos.0.y, pos.0.z);
                if b.is_collided(player_box) {
                    mod_y = mod_y.max(0.51);
                    player_box = player_box.expand_max(0.0, 0.51, 0.0);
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
