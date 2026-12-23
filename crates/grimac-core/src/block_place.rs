//! Complete 73-variant `BlockPlaceResult` table ported from
//! `ac.grim.grimac.utils.blockplace.BlockPlaceResult`, backed by `pumpkin_data`.

use pumpkin_data::block_properties::{
    Axis, BedPart, Facing, Half, SlabType, SpeleothemThickness, VerticalDirection,
};
use pumpkin_data::fluid::Fluid;
use pumpkin_data::item::Item;
use pumpkin_data::{Block, BlockDirection, BlockStateId, Property, PropertyKey};
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::version::JavaMinecraftVersion;

use crate::data::BlockPlaceContext;
use crate::math::{Aabb, Vec3d};
use crate::world::CompensatedWorld;

/// All 73 placement rules matching GrimAC `BlockPlaceResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockPlaceRule {
    Anvil,
    Bed,
    Snow,
    Slab,
    Stairs,
    EndRod,
    Ladder,
    ShelfMushroom,
    FarmBlock,
    AmethystCluster,
    Bamboo,
    Bell,
    Candle,
    SeaPickle,
    Chain,
    Cocoa,
    DirtPath,
    Hopper,
    Lantern,
    PointedDripstone,
    Cactus,
    Cake,
    CandleCake,
    PistonBase,
    Azalea,
    Crop,
    Sugarcane,
    Carpet,
    MossCarpet,
    ChorusFlower,
    ChorusPlant,
    DeadBush,
    Diode,
    Fungus,
    Sprouts,
    NetherWart,
    Waterlily,
    WitherRose,
    TorchOrHead,
    MultiFaceBlock,
    FaceAttachedHorizontalDirectional,
    Grindstone,
    Banner,
    BigDripleaf,
    SmallDripleaf,
    Seagrass,
    HangingRoot,
    SporeBlossom,
    Fire,
    TripwireHook,
    CoralPlant,
    CoralFan,
    PressurePlate,
    Rail,
    Kelp,
    CaveVine,
    WeepingVine,
    TwistedVine,
    Vine,
    Lectern,
    FenceGate,
    Trapdoor,
    Door,
    Scaffolding,
    DoublePlant,
    Mushroom,
    MangrovePropagule,
    Frogspawn,
    BushBlockType,
    PowderSnowBucket,
    GameMaster,
    ConcretePowder,
    NoData,
}

impl BlockPlaceRule {
    pub const ALL_COUNT: usize = 73;

    /// Classify an item registry key (without `minecraft:` prefix) into its GrimAC placement rule.
    #[must_use]
    pub fn classify_item(name: &str) -> Self {
        match name {
            "anvil" | "chipped_anvil" | "damaged_anvil" => Self::Anvil,
            n if n.ends_with("_bed") => Self::Bed,
            "snow" => Self::Snow,
            n if n.ends_with("_slab") => Self::Slab,
            n if n.ends_with("_stairs") => Self::Stairs,
            "end_rod" | "lightning_rod" => Self::EndRod,
            "ladder" => Self::Ladder,
            "shelf_mushroom" => Self::ShelfMushroom,
            "farmland" => Self::FarmBlock,
            "amethyst_cluster" | "small_amethyst_bud" | "medium_amethyst_bud"
            | "large_amethyst_bud" | "ice_crystal" => Self::AmethystCluster,
            "bamboo" => Self::Bamboo,
            "bell" => Self::Bell,
            n if n == "candle" || (n.ends_with("_candle") && !n.contains("cake")) => Self::Candle,
            "sea_pickle" => Self::SeaPickle,
            "chain" | "iron_chain" => Self::Chain,
            "cocoa_beans" => Self::Cocoa,
            "dirt_path" => Self::DirtPath,
            "hopper" => Self::Hopper,
            "lantern" | "soul_lantern" => Self::Lantern,
            "pointed_dripstone" | "sulfur_spike" | "icicle" => Self::PointedDripstone,
            "cactus" => Self::Cactus,
            "cake" => Self::Cake,
            n if n.contains("candle_cake") => Self::CandleCake,
            "piston" | "sticky_piston" => Self::PistonBase,
            "azalea" | "flowering_azalea" => Self::Azalea,
            "carrot" | "beetroot_seeds" | "beetroot" | "potato" | "pumpkin_seeds"
            | "melon_seeds" | "wheat_seeds" | "torchflower_seeds" => Self::Crop,
            "sugar_cane" => Self::Sugarcane,
            "moss_carpet" | "pale_moss_carpet" => Self::MossCarpet,
            n if n.ends_with("_carpet") => Self::Carpet,
            "chorus_flower" => Self::ChorusFlower,
            "chorus_plant" => Self::ChorusPlant,
            "dead_bush" => Self::DeadBush,
            "repeater" | "comparator" | "redstone" => Self::Diode,
            "crimson_fungus" | "warped_fungus" => Self::Fungus,
            "nether_sprouts" | "warped_roots" | "crimson_roots" => Self::Sprouts,
            "nether_wart" => Self::NetherWart,
            "lily_pad" => Self::Waterlily,
            "wither_rose" => Self::WitherRose,
            "glow_lichen" | "sculk_vein" => Self::MultiFaceBlock,
            "grindstone" => Self::Grindstone,
            n if n.ends_with("_banner") => Self::Banner,
            "big_dripleaf" => Self::BigDripleaf,
            "small_dripleaf" => Self::SmallDripleaf,
            "seagrass" => Self::Seagrass,
            "hanging_roots" => Self::HangingRoot,
            "spore_blossom" => Self::SporeBlossom,
            "flint_and_steel" | "fire_charge" => Self::Fire,
            "tripwire_hook" => Self::TripwireHook,
            n if n.ends_with("_pressure_plate") => Self::PressurePlate,
            n if n.ends_with("rail") => Self::Rail,
            "kelp" => Self::Kelp,
            "glow_berries" => Self::CaveVine,
            "weeping_vines" => Self::WeepingVine,
            "twisting_vines" => Self::TwistedVine,
            "vine" => Self::Vine,
            "lectern" => Self::Lectern,
            n if n.ends_with("_fence_gate") => Self::FenceGate,
            n if n.ends_with("_trapdoor") => Self::Trapdoor,
            n if n.ends_with("_door") => Self::Door,
            "scaffolding" => Self::Scaffolding,
            "tall_grass" | "large_fern" | "sunflower" | "lilac" | "rose_bush" | "peony" => {
                Self::DoublePlant
            }
            "brown_mushroom" | "red_mushroom" => Self::Mushroom,
            "mangrove_propagule" => Self::MangrovePropagule,
            "frogspawn" => Self::Frogspawn,
            "powder_snow_bucket" => Self::PowderSnowBucket,
            "command_block" | "chain_command_block" | "repeating_command_block" | "jigsaw"
            | "structure_block" => Self::GameMaster,
            n if n.ends_with("_concrete_powder") => Self::ConcretePowder,
            n if n.contains("button") || n.contains("lever") => {
                Self::FaceAttachedHorizontalDirectional
            }
            n if n.contains("coral") && !n.contains("block") && n.contains("fan") => Self::CoralFan,
            n if n.contains("coral") && !n.contains("block") => Self::CoralPlant,
            n if n.contains("torch")
                || ((n.contains("head") || n.contains("skull")) && !n.contains("piston"))
                || n.contains("sign") =>
            {
                Self::TorchOrHead
            }
            n if n.ends_with("_sapling")
                || matches!(
                    n,
                    "sweet_berries"
                        | "dandelion"
                        | "poppy"
                        | "blue_orchid"
                        | "allium"
                        | "azure_bluet"
                        | "red_tulip"
                        | "orange_tulip"
                        | "white_tulip"
                        | "pink_tulip"
                        | "oxeye_daisy"
                        | "cornflower"
                        | "lily_of_the_valley"
                        | "pink_petals"
                        | "short_grass"
                ) =>
            {
                Self::BushBlockType
            }
            _ => Self::NoData,
        }
    }
}

/// Result of predicting a client block placement into `CompensatedWorld`.
#[derive(Debug, Clone, Copy)]
pub struct PlacementOutcome {
    pub primary_pos: BlockPos,
    pub primary_state: BlockStateId,
    pub secondary: Option<(BlockPos, BlockStateId)>,
    pub replace_clicked: bool,
}

fn horizontal_facing(yaw: f32) -> BlockDirection {
    let rem = yaw.rem_euclid(360.0);
    if (45.0..135.0).contains(&rem) {
        BlockDirection::West
    } else if (135.0..225.0).contains(&rem) {
        BlockDirection::North
    } else if (225.0..315.0).contains(&rem) {
        BlockDirection::East
    } else {
        BlockDirection::South
    }
}

fn to_prop_facing(dir: BlockDirection) -> Facing {
    match dir {
        BlockDirection::Down => Facing::Down,
        BlockDirection::Up => Facing::Up,
        BlockDirection::North => Facing::North,
        BlockDirection::South => Facing::South,
        BlockDirection::West => Facing::West,
        BlockDirection::East => Facing::East,
    }
}

fn is_dirt_like(name: &str) -> bool {
    matches!(
        name,
        "dirt"
            | "grass_block"
            | "podzol"
            | "coarse_dirt"
            | "mycelium"
            | "rooted_dirt"
            | "moss_block"
            | "pale_moss_block"
            | "mud"
            | "muddy_mangrove_roots"
    )
}

fn is_water(world: &CompensatedWorld, x: i32, y: i32, z: i32) -> bool {
    let id = world.get_block_state_id(x, y, z);
    Fluid::of_block_state(id).id == Fluid::WATER.id
}

fn is_full_face(
    world: &CompensatedWorld,
    x: i32,
    y: i32,
    z: i32,
    face: BlockDirection,
    client_version: JavaMinecraftVersion,
) -> bool {
    let sid = world.get_block_state_id(x, y, z);
    let block = sid.to_block();
    let name = block.name;
    if name.ends_with("_leaves") {
        return false;
    }
    if name == "snow" {
        return face == BlockDirection::Down
            || matches!(block.get_property(sid, PropertyKey::Layers), Some(Property::Layers(8)));
    }
    if name == "composter" {
        return face != BlockDirection::Up;
    }
    if name == "soul_sand" {
        return true;
    }
    if name == "honey_block" && client_version >= JavaMinecraftVersion::V_26_4 {
        return true;
    }
    sid.to_state().is_side_solid(face)
}

fn is_center_face(world: &CompensatedWorld, x: i32, y: i32, z: i32, face: BlockDirection) -> bool {
    world.get_block_state(x, y, z).is_center_solid(face)
}

fn dripstone_seen_as(name: &'static str, client_version: JavaMinecraftVersion) -> &'static str {
    if name == "icicle" && client_version < JavaMinecraftVersion::V_26_4 {
        "pointed_dripstone"
    } else {
        name
    }
}

fn dripstone_is_same_type(
    a: &'static str,
    b: &'static str,
    client_version: JavaMinecraftVersion,
) -> bool {
    if client_version < JavaMinecraftVersion::V_26_2 {
        return true;
    }
    dripstone_seen_as(a, client_version) == dripstone_seen_as(b, client_version)
}

fn dripstone_has_dir(sid: BlockStateId, dir: VerticalDirection) -> bool {
    let b = sid.to_block();
    b.get_property(sid, PropertyKey::Thickness).is_some()
        && b.get_property(sid, PropertyKey::VerticalDirection) == Some(Property::VerticalDirection(dir))
}

fn to_vertical_dir(dir: BlockDirection) -> VerticalDirection {
    match dir {
        BlockDirection::Up => VerticalDirection::Up,
        _ => VerticalDirection::Down,
    }
}

/// Predict a block placement against `CompensatedWorld` (defaults to `pitch = 0.0` and `26.4.1`).
#[must_use]
pub fn predict_placement(
    world: &CompensatedWorld,
    ctx: &BlockPlaceContext,
    yaw: f32,
    is_sneaking: bool,
    can_use_gm_blocks: bool,
) -> Option<PlacementOutcome> {
    predict_placement_versioned(
        world,
        ctx,
        yaw,
        0.0,
        is_sneaking,
        can_use_gm_blocks,
        JavaMinecraftVersion::V_26_4_1,
    )
}

/// Version- and pitch-aware `BlockPlaceResult` predictor matching GrimAC Java.
#[must_use]
pub fn predict_placement_versioned(
    world: &CompensatedWorld,
    ctx: &BlockPlaceContext,
    yaw: f32,
    pitch: f32,
    is_sneaking: bool,
    can_use_gm_blocks: bool,
    client_version: JavaMinecraftVersion,
) -> Option<PlacementOutcome> {
    let item = Item::from_id(ctx.item_id)?;
    let rule = BlockPlaceRule::classify_item(item.registry_key);
    let face = ctx.face?;
    let off = face.to_offset();
    let clicked = ctx.position;
    let existing_clicked = world.get_block_state(clicked.0.x, clicked.0.y, clicked.0.z);
    let replace_clicked = existing_clicked.replaceable();
    let mut target = if replace_clicked {
        clicked
    } else {
        BlockPos::new(clicked.0.x + off.x, clicked.0.y + off.y, clicked.0.z + off.z)
    };

    let block_opt = match rule {
        BlockPlaceRule::Fire => Block::from_name("fire"),
        BlockPlaceRule::Crop => match item.registry_key {
            "carrot" => Block::from_name("carrots"),
            "potato" => Block::from_name("potatoes"),
            "beetroot_seeds" => Block::from_name("beetroots"),
            "wheat_seeds" => Block::from_name("wheat"),
            "pumpkin_seeds" => Block::from_name("pumpkin_stem"),
            "melon_seeds" => Block::from_name("melon_stem"),
            "torchflower_seeds" => Block::from_name("torchflower_crop"),
            _ => None,
        },
        BlockPlaceRule::Cocoa => Block::from_name("cocoa"),
        BlockPlaceRule::Diode if item.registry_key == "redstone" => Block::from_name("redstone_wire"),
        BlockPlaceRule::CaveVine => Block::from_name("cave_vines"),
        BlockPlaceRule::PowderSnowBucket => Block::from_name("powder_snow"),
        BlockPlaceRule::BushBlockType if item.registry_key == "sweet_berries" => {
            Block::from_name("sweet_berry_bush")
        }
        _ => Block::from_name(item.registry_key),
    };
    let block = block_opt?;
    let mut state_id = block.default_state.id;
    let mut secondary: Option<(BlockPos, BlockStateId)> = None;
    let pfacing = horizontal_facing(yaw);
    let tx = target.0.x;
    let ty = target.0.y;
    let tz = target.0.z;
    let below_name = world.get_block(tx, ty - 1, tz).name;
    let above_st = world.get_block_state(tx, ty + 1, tz);

    match rule {
        BlockPlaceRule::NoData | BlockPlaceRule::AmethystCluster | BlockPlaceRule::Banner
        | BlockPlaceRule::MultiFaceBlock | BlockPlaceRule::CoralFan | BlockPlaceRule::CoralPlant
        | BlockPlaceRule::FaceAttachedHorizontalDirectional => {}
        BlockPlaceRule::Anvil | BlockPlaceRule::Lectern => {
            let dir = if rule == BlockPlaceRule::Lectern {
                pfacing.opposite()
            } else {
                pfacing
            };
            if let Some(next) = block.with_property(
                state_id,
                Property::Facing(to_prop_facing(dir)),
            ) {
                state_id = next;
            }
        }
        BlockPlaceRule::Bed => {
            let foff = pfacing.to_offset();
            let head_pos = BlockPos::new(tx + foff.x, ty, tz + foff.z);
            if !world.get_block_state(head_pos.0.x, head_pos.0.y, head_pos.0.z).replaceable() {
                return None;
            }
            if let Some(next) = block.with_property(state_id, Property::Facing(to_prop_facing(pfacing))) {
                state_id = next;
            }
            if let Some(foot) = block.with_property(state_id, Property::Part(BedPart::Foot)) {
                state_id = foot;
            }
            if let Some(head) = block.with_property(state_id, Property::Part(BedPart::Head)) {
                secondary = Some((head_pos, head));
            }
        }
        BlockPlaceRule::Snow => {
            if below_name == "ice" || below_name == "barrier" {
                return None;
            }
            if !matches!(below_name, "honey_block" | "soul_sand")
                && !is_full_face(world, tx, ty - 1, tz, BlockDirection::Up, client_version)
            {
                return None;
            }
            if existing_clicked.id.to_block().name == "snow" {
                let layers = match existing_clicked.id.to_block().get_property(existing_clicked.id, PropertyKey::Layers) {
                    Some(Property::Layers(l)) => (l + 1).min(8),
                    _ => 1,
                };
                if let Some(next) = block.with_property(state_id, Property::Layers(layers)) {
                    state_id = next;
                    target = clicked;
                }
            }
        }
        BlockPlaceRule::Slab => {
            let existing_at_clicked = existing_clicked.id.to_block().id == block.id;
            let existing_at_target = world.get_block(tx, ty, tz).id == block.id;
            if existing_at_clicked {
                let clicked_type = existing_clicked.id.to_block().get_property(existing_clicked.id, PropertyKey::Type);
                let merge = matches!(
                    (clicked_type, face),
                    (Some(Property::SlabType(SlabType::Bottom)), BlockDirection::Up)
                        | (Some(Property::SlabType(SlabType::Top)), BlockDirection::Down)
                ) || (!matches!(face, BlockDirection::Up | BlockDirection::Down)
                    && matches!(
                        (clicked_type, ctx.cursor.y > 0.5),
                        (Some(Property::SlabType(SlabType::Bottom)), false)
                            | (Some(Property::SlabType(SlabType::Top)), true)
                    ));
                if merge
                    && let Some(dbl) = block.with_property(state_id, Property::SlabType(SlabType::Double))
                {
                    state_id = dbl;
                    target = clicked;
                }
            }
            if target != clicked {
                if existing_at_target
                    && let Some(dbl) = block.with_property(state_id, Property::SlabType(SlabType::Double))
                {
                    state_id = dbl;
                } else {
                    let slab_type = if face == BlockDirection::Down
                        || (face != BlockDirection::Up && ctx.cursor.y > 0.5)
                    {
                        SlabType::Top
                    } else {
                        SlabType::Bottom
                    };
                    if let Some(next) = block.with_property(state_id, Property::SlabType(slab_type)) {
                        state_id = next;
                    }
                }
            }
        }
        BlockPlaceRule::Stairs => {
            let half = if face != BlockDirection::Down
                && (face == BlockDirection::Up || ctx.cursor.y < 0.5)
            {
                Half::Bottom
            } else {
                Half::Top
            };
            if let Some(next) = block.with_property(
                state_id,
                Property::Facing(to_prop_facing(pfacing)),
            ) {
                state_id = next;
            }
            if let Some(next) = block.with_property(state_id, Property::Half(half)) {
                state_id = next;
            }
        }
        BlockPlaceRule::EndRod | BlockPlaceRule::PistonBase => {
            if let Some(next) = block.with_property(state_id, Property::Facing(to_prop_facing(face))) {
                state_id = next;
            }
        }
        BlockPlaceRule::Hopper => {
            let dir = if matches!(face, BlockDirection::Up | BlockDirection::Down) {
                BlockDirection::Down
            } else {
                face.opposite()
            };
            if let Some(next) = block.with_property(state_id, Property::Facing(to_prop_facing(dir))) {
                state_id = next;
            }
        }
        BlockPlaceRule::Chain => {
            let axis = match face {
                BlockDirection::East | BlockDirection::West => Axis::X,
                BlockDirection::North | BlockDirection::South => Axis::Z,
                BlockDirection::Up | BlockDirection::Down => Axis::Y,
            };
            if let Some(next) = block.with_property(state_id, Property::Axis(axis)) {
                state_id = next;
            }
        }
        BlockPlaceRule::FenceGate => {
            if let Some(next) = block.with_property(
                state_id,
                Property::Facing(to_prop_facing(pfacing)),
            ) {
                state_id = next;
            }
        }
        BlockPlaceRule::Trapdoor => {
            let half = if face == BlockDirection::Up {
                Half::Bottom
            } else if face == BlockDirection::Down {
                Half::Top
            } else if ctx.cursor.y > 0.5 {
                Half::Top
            } else {
                Half::Bottom
            };
            if let Some(next) = block.with_property(state_id, Property::Half(half)) {
                state_id = next;
            }
        }
        BlockPlaceRule::Door => {
            if !is_full_face(world, tx, ty - 1, tz, BlockDirection::Up, client_version) || !above_st.replaceable() {
                return None;
            }
            if let Some(next) = block.with_property(
                state_id,
                Property::Facing(to_prop_facing(pfacing)),
            ) {
                state_id = next;
            }
            secondary = Some((BlockPos::new(tx, ty + 1, tz), state_id));
        }
        BlockPlaceRule::DoublePlant => {
            if !(is_dirt_like(below_name) || below_name == "farmland") || !above_st.replaceable() {
                return None;
            }
            secondary = Some((BlockPos::new(tx, ty + 1, tz), state_id));
        }
        BlockPlaceRule::Scaffolding => {
            if existing_clicked.id.to_block().name == "scaffolding" {
                let dir = if is_sneaking {
                    face
                } else if face == BlockDirection::Up {
                    pfacing
                } else {
                    BlockDirection::Up
                };
                let doff = dir.to_offset();
                let mut sx = clicked.0.x + doff.x;
                let mut sy = clicked.0.y + doff.y;
                let mut sz = clicked.0.z + doff.z;
                let mut steps = 0_i32;
                let mut found = None;
                while steps < 7 {
                    let st = world.get_block_state(sx, sy, sz);
                    if st.id.to_block().name != "scaffolding" {
                        if st.replaceable() {
                            found = Some(BlockPos::new(sx, sy, sz));
                        }
                        break;
                    }
                    sx += doff.x;
                    sy += doff.y;
                    sz += doff.z;
                    if !matches!(dir, BlockDirection::Up | BlockDirection::Down) {
                        steps += 1;
                    }
                }
                target = found?;
            }
            let sturdy_below = is_full_face(world, target.0.x, target.0.y - 1, target.0.z, BlockDirection::Up, client_version);
            let below_sid = world.get_block_state_id(target.0.x, target.0.y - 1, target.0.z);
            let scaff_below = below_sid.to_block().name == "scaffolding";
            let mut dist = if sturdy_below {
                0_u8
            } else if scaff_below {
                match below_sid.to_block().get_property(below_sid, PropertyKey::Distance) {
                    Some(Property::Distance(d)) => d,
                    _ => 7,
                }
            } else {
                7_u8
            };
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let nsid = world.get_block_state_id(target.0.x + dx, target.0.y, target.0.z + dz);
                if nsid.to_block().name == "scaffolding"
                    && let Some(Property::Distance(d)) = nsid.to_block().get_property(nsid, PropertyKey::Distance)
                {
                    dist = dist.min(d.saturating_add(1).min(7));
                }
            }
            let is_bottom = dist > 0 && !sturdy_below && !scaff_below;
            if let Some(next) = block.with_property(state_id, Property::Distance(dist)) {
                state_id = next;
            }
            if let Some(next) = block.with_property(state_id, Property::Bottom(is_bottom)) {
                state_id = next;
            }
        }
        BlockPlaceRule::GameMaster if !can_use_gm_blocks => return None,
        BlockPlaceRule::FarmBlock => {
            if above_st.is_solid() && !above_st.id.to_block().name.ends_with("_fence_gate") {
                return None;
            }
        }
        BlockPlaceRule::DirtPath => {
            if above_st.is_solid() && !above_st.id.to_block().name.ends_with("_fence_gate") {
                state_id = Block::DIRT.default_state.id;
            }
        }
        BlockPlaceRule::Cactus => {
            if !matches!(below_name, "cactus" | "sand" | "red_sand") {
                return None;
            }
        }
        BlockPlaceRule::Cake | BlockPlaceRule::CandleCake => {
            if !world.get_block_state(tx, ty - 1, tz).is_solid() {
                return None;
            }
        }
        BlockPlaceRule::Bamboo => {
            if world.get_fluid_level_at(tx, ty, tz) > 0.0 {
                return None;
            }
        }
        BlockPlaceRule::Sugarcane => {
            if below_name != "sugar_cane"
                && !is_dirt_like(below_name)
                && !matches!(below_name, "sand" | "red_sand")
            {
                return None;
            }
        }
        BlockPlaceRule::Carpet | BlockPlaceRule::MossCarpet => {
            if world.get_block_state(tx, ty - 1, tz).is_air() {
                return None;
            }
        }
        BlockPlaceRule::Crop => {
            if below_name != "farmland" {
                return None;
            }
        }
        BlockPlaceRule::Azalea | BlockPlaceRule::BushBlockType | BlockPlaceRule::MangrovePropagule => {
            if !(is_dirt_like(below_name) || below_name == "farmland" || below_name == "clay") {
                return None;
            }
        }
        BlockPlaceRule::Fungus | BlockPlaceRule::Sprouts | BlockPlaceRule::WitherRose => {
            if !(is_dirt_like(below_name)
                || matches!(below_name, "crimson_nylium" | "warped_nylium" | "soul_soil" | "soul_sand" | "farmland" | "netherrack"))
            {
                return None;
            }
        }
        BlockPlaceRule::NetherWart => {
            if below_name != "soul_sand" {
                return None;
            }
        }
        BlockPlaceRule::Waterlily => {
            if world.get_fluid_level_at(tx, ty, tz) > 0.0 || !is_water(world, tx, ty - 1, tz) {
                return None;
            }
        }
        BlockPlaceRule::Seagrass | BlockPlaceRule::Frogspawn => {
            if !is_water(world, tx, ty, tz) {
                return None;
            }
        }
        BlockPlaceRule::Kelp => {
            if !is_water(world, tx, ty, tz) || below_name == "magma_block" {
                return None;
            }
        }
        BlockPlaceRule::HangingRoot | BlockPlaceRule::SporeBlossom => {
            if !is_full_face(world, tx, ty + 1, tz, BlockDirection::Down, client_version) {
                return None;
            }
        }
        BlockPlaceRule::PressurePlate | BlockPlaceRule::Diode | BlockPlaceRule::Rail => {
            if !is_center_face(world, tx, ty - 1, tz, BlockDirection::Up)
                && !is_full_face(world, tx, ty - 1, tz, BlockDirection::Up, client_version)
            {
                return None;
            }
        }
        BlockPlaceRule::PointedDripstone => {
            // Verbatim `BlockPlaceResult.POINTED_DRIPSTONE` + `Dripstone.java`:
            let nearest_vert = if pitch < 0.0_f32 {
                BlockDirection::Up
            } else {
                BlockDirection::Down
            };
            let mut primary_dir = nearest_vert.opposite();
            let check_support = |dir: BlockDirection| -> bool {
                let sup_dir = dir.opposite();
                let sup_off = sup_dir.to_offset();
                let sx = tx + sup_off.x;
                let sy = ty + sup_off.y;
                let sz = tz + sup_off.z;
                let sup_sid = world.get_block_state_id(sx, sy, sz);
                let same_type = dripstone_is_same_type(block.name, sup_sid.to_block().name, client_version)
                    && dripstone_has_dir(sup_sid, to_vertical_dir(dir));
                is_full_face(world, sx, sy, sz, dir, client_version) || same_type
            };
            let mut valid = check_support(primary_dir);
            if !valid {
                primary_dir = primary_dir.opposite();
                valid = check_support(primary_dir);
            }
            if !valid {
                return None;
            }
            let vdir = to_vertical_dir(primary_dir);
            let opp_vdir = match vdir {
                VerticalDirection::Up => VerticalDirection::Down,
                VerticalDirection::Down => VerticalDirection::Up,
            };
            if let Some(next) = block.with_property(state_id, Property::VerticalDirection(vdir)) {
                state_id = next;
            }
            let tip_dy = if vdir == VerticalDirection::Up { 1 } else { -1 };
            let tip_sid = world.get_block_state_id(tx, ty + tip_dy, tz);
            let thickness = if dripstone_has_dir(tip_sid, opp_vdir)
                && dripstone_is_same_type(block.name, tip_sid.to_block().name, client_version)
            {
                let tip_is_merge = matches!(
                    tip_sid.to_block().get_property(tip_sid, PropertyKey::Thickness),
                    Some(Property::Thickness(SpeleothemThickness::TipMerge))
                );
                if is_sneaking && !tip_is_merge {
                    SpeleothemThickness::Tip
                } else {
                    SpeleothemThickness::TipMerge
                }
            } else if !dripstone_has_dir(tip_sid, vdir) {
                SpeleothemThickness::Tip
            } else {
                let tip_thick = tip_sid.to_block().get_property(tip_sid, PropertyKey::Thickness);
                if !matches!(
                    tip_thick,
                    Some(Property::Thickness(
                        SpeleothemThickness::Tip | SpeleothemThickness::TipMerge
                    ))
                ) {
                    let opp_sid = world.get_block_state_id(tx, ty - tip_dy, tz);
                    if !dripstone_has_dir(opp_sid, vdir) {
                        SpeleothemThickness::Base
                    } else {
                        SpeleothemThickness::Middle
                    }
                } else {
                    SpeleothemThickness::Frustum
                }
            };
            if let Some(next) = block.with_property(state_id, Property::Thickness(thickness)) {
                state_id = next;
            }
            let sup_sid = world.get_block_state_id(tx, ty - tip_dy, tz);
            if let Some(next) = block.with_property(
                state_id,
                Property::Attached(sup_sid.to_block().id != block.id),
            ) {
                state_id = next;
            }
            if let Some(next) = block.with_property(
                state_id,
                Property::Waterlogged(is_water(world, tx, ty, tz)),
            ) {
                state_id = next;
            }
        }
        BlockPlaceRule::ConcretePowder => {
            let touches_water = is_water(world, tx, ty, tz)
                || is_water(world, tx + 1, ty, tz)
                || is_water(world, tx - 1, ty, tz)
                || is_water(world, tx, ty, tz + 1)
                || is_water(world, tx, ty, tz - 1)
                || is_water(world, tx, ty + 1, tz);
            if touches_water
                && let Some(hard_name) = item.registry_key.strip_suffix("_powder")
                && let Some(hard_block) = Block::from_name(hard_name)
            {
                state_id = hard_block.default_state.id;
            }
        }
        BlockPlaceRule::Ladder | BlockPlaceRule::ShelfMushroom | BlockPlaceRule::Bell
        | BlockPlaceRule::Candle | BlockPlaceRule::SeaPickle | BlockPlaceRule::Cocoa
        | BlockPlaceRule::Lantern | BlockPlaceRule::ChorusFlower
        | BlockPlaceRule::ChorusPlant | BlockPlaceRule::DeadBush | BlockPlaceRule::TorchOrHead
        | BlockPlaceRule::BigDripleaf | BlockPlaceRule::SmallDripleaf | BlockPlaceRule::Fire
        | BlockPlaceRule::TripwireHook | BlockPlaceRule::CaveVine | BlockPlaceRule::WeepingVine
        | BlockPlaceRule::TwistedVine | BlockPlaceRule::Vine | BlockPlaceRule::Mushroom
        | BlockPlaceRule::PowderSnowBucket | BlockPlaceRule::GameMaster | BlockPlaceRule::Grindstone => {}
    }

    Some(PlacementOutcome {
        primary_pos: target,
        primary_state: state_id,
        secondary,
        replace_clicked,
    })
}

/// Convenience helper checking whether `item_id` maps to a placement rule and applying it to `world`.
pub fn apply_predicted_placement(
    world: &mut CompensatedWorld,
    ctx: &BlockPlaceContext,
    yaw: f32,
    is_sneaking: bool,
    can_use_gm_blocks: bool,
    player_pos: Vec3d,
) -> Option<PlacementOutcome> {
    apply_predicted_placement_checked(
        world,
        ctx,
        yaw,
        0.0,
        is_sneaking,
        can_use_gm_blocks,
        player_pos,
        None,
        JavaMinecraftVersion::V_26_4_1,
    )
}

/// Entity-collision-checked placement predictor matching vanilla `BlockItem.canPlace`:
/// rejects predicting solid blocks whose collision shapes intersect the player's own bounding box
/// (e.g. clicking Soul Sand while standing at `y = 63.875` with Sand/Gravel/Concrete Powder).
#[allow(clippy::too_many_arguments)]
pub fn apply_predicted_placement_checked(
    world: &mut CompensatedWorld,
    ctx: &BlockPlaceContext,
    yaw: f32,
    pitch: f32,
    is_sneaking: bool,
    can_use_gm_blocks: bool,
    player_pos: Vec3d,
    player_bb: Option<Aabb>,
    client_version: JavaMinecraftVersion,
) -> Option<PlacementOutcome> {
    let outcome = predict_placement_versioned(
        world,
        ctx,
        yaw,
        pitch,
        is_sneaking,
        can_use_gm_blocks,
        client_version,
    )?;
    if let Some(pbb) = player_bb {
        let shrunk = pbb.expand_uniform(-1.0E-7);
        let intersects_at = |pos: BlockPos, sid: BlockStateId| -> bool {
            let st = sid.to_state();
            if st.is_air() || st.is_liquid() {
                return false;
            }
            st.get_block_collision_shapes_at(&pos).any(|s| {
                Aabb::from_pumpkin(s)
                    .offset(f64::from(pos.0.x), f64::from(pos.0.y), f64::from(pos.0.z))
                    .is_intersected(shrunk)
            })
        };
        if intersects_at(outcome.primary_pos, outcome.primary_state)
            || outcome
                .secondary
                .is_some_and(|(sec_pos, sec_state)| intersects_at(sec_pos, sec_state))
        {
            return None;
        }
    }
    world.start_predicting();
    let _ = world.update_block(
        outcome.primary_pos.0.x,
        outcome.primary_pos.0.y,
        outcome.primary_pos.0.z,
        outcome.primary_state,
        player_pos,
    );
    if let Some((sec_pos, sec_state)) = outcome.secondary {
        let _ = world.update_block(
            sec_pos.0.x,
            sec_pos.0.y,
            sec_pos.0.z,
            sec_state,
            player_pos,
        );
    }
    world.stop_predicting(ctx.sequence);
    Some(outcome)
}
