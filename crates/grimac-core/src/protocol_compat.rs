//! Protocol version compatibility tables (`1.21.4`..=`26.3` via PumpkinVia, plus native `26.4` / `26.4.1`)
//! enabling GrimAC to work identically alongside `pumpkinvia.wasm` regardless of plugin load order.
//!
//! PumpkinMC's `PluginManager` dispatches blocking handlers in registration (load) order:
//! - When `grimac-pumpkin` loads **before** `pumpkinvia` (`ViaOrder::GrimBeforeVia`):
//!   - Outbound `PacketSentEvent` arrives in native `26.4.1` wire format & registry IDs.
//!   - Inbound `PacketReceivedEvent` arrives in the client's raw protocol version (`1.21.4`..=`26.3`).
//! - When `pumpkinvia` loads **before** `grimac-pumpkin` (`ViaOrder::ViaBeforeGrim`):
//!   - Inbound `PacketReceivedEvent` arrives already translated to `26.4.1`.
//!   - Outbound `PacketSentEvent` arrives already translated to the client's protocol version
//!     (`1.21.4`..=`26.3`), so GrimAC remaps packet IDs AND block-state / entity-type / attribute /
//!     mob-effect registry IDs back up to `26.4.1` using compact `o2n` hop tables.

use pumpkin_data::packet::clientbound;
use pumpkin_util::version::JavaMinecraftVersion;

pub use crate::protocol_tables::{
    ATTRIBUTE_O2N_HOPS, BLOCK_STATE_O2N_HOPS, CB_PLAY_REMAP, DATA_COMPONENT_O2N_HOPS,
    ENTITY_TYPE_O2N_HOPS, ITEM_O2N_HOPS, MOB_EFFECT_O2N_HOPS, SB_PLAY_REMAP,
};

/// Every client version translated by `pumpkinvia.wasm` (`1.21.4` through `26.3`).
pub const ALL_VIA_VERSIONS: [JavaMinecraftVersion; 9] = [
    JavaMinecraftVersion::V_1_21_4,
    JavaMinecraftVersion::V_1_21_5,
    JavaMinecraftVersion::V_1_21_6,
    JavaMinecraftVersion::V_1_21_7,
    JavaMinecraftVersion::V_1_21_9,
    JavaMinecraftVersion::V_1_21_11,
    JavaMinecraftVersion::V_26_1,
    JavaMinecraftVersion::V_26_2,
    JavaMinecraftVersion::V_26_3,
];

/// Every Java Minecraft version supported by `grimac-pumpkin` (`1.21.4` through `26.4.1`).
pub const ALL_SUPPORTED_VERSIONS: [JavaMinecraftVersion; 11] = [
    JavaMinecraftVersion::V_1_21_4,
    JavaMinecraftVersion::V_1_21_5,
    JavaMinecraftVersion::V_1_21_6,
    JavaMinecraftVersion::V_1_21_7,
    JavaMinecraftVersion::V_1_21_9,
    JavaMinecraftVersion::V_1_21_11,
    JavaMinecraftVersion::V_26_1,
    JavaMinecraftVersion::V_26_2,
    JavaMinecraftVersion::V_26_3,
    JavaMinecraftVersion::V_26_4,
    JavaMinecraftVersion::V_26_4_1,
];

/// Minimum Minecraft Java protocol version supported by UAC (`1.21.4`).
pub const MIN_SUPPORTED_PROTOCOL: i32 = 769;

/// Maximum Minecraft Java protocol version supported by UAC (`26.4.1`).
pub const MAX_SUPPORTED_PROTOCOL: i32 = 779;

/// Observed ordering between UAC and a multiversion translator (`pumpkinvia` or `Refract`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViaOrder {
    /// Not yet determined for a pre-26.4 client.
    #[default]
    Unknown,
    /// Native `26.4` / `26.4.1` client (no translation needed).
    Native,
    /// `grimac-pumpkin` runs before `pumpkinvia` on both inbound and outbound events.
    GrimBeforeVia,
    /// `pumpkinvia` runs before `grimac-pumpkin` on both inbound and outbound events.
    ViaBeforeGrim,
    /// Host/translator (e.g. Calcite + Refract) translates wire packets to/from protocol `779`
    /// (`26.4.1`) on BOTH inbound and outbound before/after UAC hooks, while simulation physics
    /// still run at the client's real protocol version (`1.21.4`..=`26.3`).
    HostTranslated,
}

/// Map a Minecraft Java wire protocol number (`769..=779`) to its supported `JavaMinecraftVersion`.
///
/// Returns `None` for any unsupported legacy client (`< 769`, such as `1.8`..=`1.21.3` allowed
/// through by Refract) or unknown future protocol (`> 779`).
#[must_use]
pub const fn protocol_version_to_java_version(protocol: i32) -> Option<JavaMinecraftVersion> {
    match protocol {
        769 => Some(JavaMinecraftVersion::V_1_21_4),
        770 => Some(JavaMinecraftVersion::V_1_21_5),
        771 => Some(JavaMinecraftVersion::V_1_21_6),
        772 => Some(JavaMinecraftVersion::V_1_21_7),
        773 => Some(JavaMinecraftVersion::V_1_21_9),
        774 => Some(JavaMinecraftVersion::V_1_21_11),
        775 => Some(JavaMinecraftVersion::V_26_1),
        776 => Some(JavaMinecraftVersion::V_26_2),
        777 => Some(JavaMinecraftVersion::V_26_3),
        778 => Some(JavaMinecraftVersion::V_26_4),
        779 => Some(JavaMinecraftVersion::V_26_4_1),
        _ => None,
    }
}

/// Returns `true` if `protocol` is within UAC's supported range (`1.21.4`..=`26.4.1`, `769..=779`).
#[must_use]
pub const fn is_supported_protocol(protocol: i32) -> bool {
    protocol >= MIN_SUPPORTED_PROTOCOL && protocol <= MAX_SUPPORTED_PROTOCOL
}

/// Human-readable Minecraft release label for a wire protocol number (used in kick & debug messages).
#[must_use]
pub const fn describe_protocol(protocol: i32) -> &'static str {
    match protocol {
        47 => "1.8.x",
        107..=110 => "1.9.x",
        210 => "1.10.x",
        315..=316 => "1.11.x",
        335..=340 => "1.12.x",
        393..=404 => "1.13.x",
        477..=498 => "1.14.x",
        573..=578 => "1.15.x",
        735..=754 => "1.16.x",
        755..=756 => "1.17.x",
        757..=758 => "1.18.x",
        759..=762 => "1.19.x",
        763..=766 => "1.20.x",
        767 => "1.21/1.21.1",
        768 => "1.21.2/1.21.3",
        769 => "1.21.4",
        770 => "1.21.5",
        771 => "1.21.6",
        772 => "1.21.7/1.21.8",
        773 => "1.21.9/1.21.10",
        774 => "1.21.11",
        775 => "26.1",
        776 => "26.2",
        777 => "26.3",
        778 => "26.4",
        779 => "26.4.1",
        _ => "unknown",
    }
}

/// Map a translated PumpkinVia version (`1.21.4`..=`26.3`) to its table row (`0..=8`).
/// Returns `None` for native `26.4` / `26.4.1` or unsupported older versions.
#[must_use]
pub const fn via_table_index(version: JavaMinecraftVersion) -> Option<usize> {
    match version {
        JavaMinecraftVersion::V_1_21_4 => Some(0),
        JavaMinecraftVersion::V_1_21_5 => Some(1),
        JavaMinecraftVersion::V_1_21_6 => Some(2),
        JavaMinecraftVersion::V_1_21_7 => Some(3),
        JavaMinecraftVersion::V_1_21_9 => Some(4),
        JavaMinecraftVersion::V_1_21_11 => Some(5),
        JavaMinecraftVersion::V_26_1 => Some(6),
        JavaMinecraftVersion::V_26_2 => Some(7),
        JavaMinecraftVersion::V_26_3 => Some(8),
        _ => None,
    }
}

/// Returns `true` if the client version is natively compatible with `26.4.1` play packets.
#[must_use]
pub const fn is_native_host_version(version: JavaMinecraftVersion) -> bool {
    matches!(
        version,
        JavaMinecraftVersion::V_26_4 | JavaMinecraftVersion::V_26_4_1
    )
}

/// Returns `true` for any supported client version (`1.21.4`..=`26.4.1`).
#[must_use]
pub const fn is_supported_version(version: JavaMinecraftVersion) -> bool {
    is_native_host_version(version) || via_table_index(version).is_some()
}

/// Remap a `26.4.1` host clientbound play packet ID -> client wire packet ID.
#[must_use]
pub const fn remap_cb_from_host(version: JavaMinecraftVersion, host_id: i32) -> Option<i32> {
    if is_native_host_version(version) {
        return Some(host_id);
    }
    let Some(idx) = via_table_index(version) else {
        return None;
    };
    if host_id < 0 || host_id as usize >= 145 {
        return None;
    }
    let mapped = CB_PLAY_REMAP[idx][host_id as usize];
    if mapped < 0 {
        None
    } else {
        Some(mapped as i32)
    }
}

/// Reverse-map a clientbound play packet ID from client wire ID -> `26.4.1` host ID.
#[must_use]
pub fn remap_cb_to_host(version: JavaMinecraftVersion, client_id: i32) -> Option<i32> {
    if is_native_host_version(version) {
        return Some(client_id);
    }
    let idx = via_table_index(version)?;
    let target = i16::try_from(client_id).ok()?;
    if target < 0 {
        return None;
    }
    CB_PLAY_REMAP[idx]
        .iter()
        .position(|&m| m == target)
        .map(|pos| pos as i32)
}

/// Map an inbound serverbound play packet ID from client wire ID -> `26.4.1` host ID.
#[must_use]
pub const fn remap_sb_to_host(version: JavaMinecraftVersion, client_id: i32) -> Option<i32> {
    if is_native_host_version(version) {
        return Some(client_id);
    }
    let Some(idx) = via_table_index(version) else {
        return None;
    };
    let table = SB_PLAY_REMAP[idx];
    if client_id < 0 || client_id as usize >= table.len() {
        return None;
    }
    let mapped = table[client_id as usize];
    if mapped < 0 {
        None
    } else {
        Some(mapped as i32)
    }
}

/// Reverse-map a `26.4.1` serverbound play packet ID -> client wire packet ID (useful for filters/tests).
#[must_use]
pub fn remap_sb_from_host(version: JavaMinecraftVersion, host_id: i32) -> Option<i32> {
    if is_native_host_version(version) {
        return Some(host_id);
    }
    let idx = via_table_index(version)?;
    let target = i16::try_from(host_id).ok()?;
    if target < 0 {
        return None;
    }
    SB_PLAY_REMAP[idx]
        .iter()
        .position(|&m| m == target)
        .map(|pos| pos as i32)
}

/// Binary-search a run-length `(old_start, len, delta)` table for `id`.
#[inline]
fn apply_o2n_runs(runs: &[(u16, u16, i16)], id: i32) -> Option<i32> {
    if runs.is_empty() {
        return Some(id);
    }
    let key = u16::try_from(id).ok()?;
    let mut lo = 0_usize;
    let mut hi = runs.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let (start, len, delta) = runs[mid];
        if key < start {
            hi = mid;
        } else if u32::from(key) >= u32::from(start) + u32::from(len) {
            lo = mid + 1;
        } else {
            return Some(i32::from(key) + i32::from(delta));
        }
    }
    None
}

/// Chain forward (`old -> new`) registry hops from `version` (`1.21.4`..=`26.3`) up to `26.4.1`,
/// returning `None` if any hop marks the ID as removed/unmapped.
#[inline]
fn chain_o2n_hops_opt(
    hops: &[&[(u16, u16, i16)]; 9],
    version: JavaMinecraftVersion,
    id: i32,
) -> Option<i32> {
    if id < 0 {
        return None;
    }
    if is_native_host_version(version) {
        return Some(id);
    }
    let start_hop = via_table_index(version)?;
    let mut cur = id;
    for hop in &hops[start_hop..9] {
        let next = apply_o2n_runs(hop, cur)?;
        if next < 0 {
            return None;
        }
        cur = next;
    }
    Some(cur)
}

/// Chain forward (`old -> new`) registry hops from `version` (`1.21.4`..=`26.3`) up to `26.4.1`.
#[inline]
fn chain_o2n_hops(hops: &[&[(u16, u16, i16)]; 9], version: JavaMinecraftVersion, id: i32) -> i32 {
    chain_o2n_hops_opt(hops, version, id).unwrap_or(id)
}

/// Remap a client-version block state ID (`1.21.4`..=`26.3`) back to its exact `26.4.1` `BlockStateId`.
#[inline]
#[must_use]
pub fn remap_block_state_to_host(version: JavaMinecraftVersion, state_id: u16) -> u16 {
    if is_native_host_version(version) || state_id == 0 {
        return state_id;
    }
    let mapped = chain_o2n_hops(&BLOCK_STATE_O2N_HOPS, version, i32::from(state_id));
    u16::try_from(mapped).unwrap_or(0)
}

/// Remap a client-version item ID (`1.21.4`..=`26.3`) back to its exact `26.4.1` `Item` ID.
#[inline]
#[must_use]
pub fn remap_item_to_host(version: JavaMinecraftVersion, item_id: i32) -> u16 {
    if item_id <= 0 {
        return 0;
    }
    let mapped = chain_o2n_hops(&ITEM_O2N_HOPS, version, item_id);
    u16::try_from(mapped).unwrap_or(0)
}

/// Remap a client-version data component type ID (`1.21.4`..=`26.3`) back to its `26.4.1` ID,
/// returning `None` for removed legacy components (e.g. `1.21.4` `hide_tooltip` / `hide_additional_tooltip`).
#[inline]
#[must_use]
pub fn remap_data_component_to_host(version: JavaMinecraftVersion, comp_id: i32) -> Option<u8> {
    let mapped = chain_o2n_hops_opt(&DATA_COMPONENT_O2N_HOPS, version, comp_id)?;
    u8::try_from(mapped).ok()
}

/// Remap a client-version entity type ID (`1.21.4`..=`26.3`) back to its exact `26.4.1` `EntityType` ID.
#[inline]
#[must_use]
pub fn remap_entity_type_to_host(version: JavaMinecraftVersion, entity_type_id: i32) -> i32 {
    chain_o2n_hops(&ENTITY_TYPE_O2N_HOPS, version, entity_type_id)
}

/// Remap a client-version attribute ID (`1.21.4`..=`26.3`) back to its exact `26.4.1` attribute ID.
#[inline]
#[must_use]
pub fn remap_attribute_to_host(version: JavaMinecraftVersion, attr_id: i32) -> i32 {
    chain_o2n_hops(&ATTRIBUTE_O2N_HOPS, version, attr_id)
}

/// Remap a client-version mob effect ID (`1.21.4`..=`26.3`) back to its exact `26.4.1` mob effect ID.
#[inline]
#[must_use]
pub fn remap_mob_effect_to_host(version: JavaMinecraftVersion, effect_id: i32) -> i32 {
    chain_o2n_hops(&MOB_EFFECT_O2N_HOPS, version, effect_id)
}

/// Detect whether `pumpkinvia` runs before or after `grimac-pumpkin` on `PacketSentEvent`
/// across all 9 PumpkinVia versions (`1.21.4`..=`26.3`).
#[must_use]
pub fn detect_outbound_via_order(
    version: JavaMinecraftVersion,
    raw_packet_id: i32,
    payload_len: usize,
    is_first_outbound: bool,
) -> ViaOrder {
    if is_native_host_version(version) {
        return ViaOrder::Native;
    }
    if via_table_index(version).is_none() {
        return ViaOrder::Unknown;
    }

    // 1. First Play outbound packet is always `LOGIN` (host 51). Every PumpkinVia version
    //    `1.21.4`..=`26.3` maps `LOGIN` to a distinct client ID (`44, 43, 48, 49, 50`), never 51.
    let login_host = clientbound::play::LOGIN.0;
    if is_first_outbound
        && let Some(login_client) = remap_cb_from_host(version, login_host)
        && login_client != login_host
    {
        if raw_packet_id == login_host {
            return ViaOrder::GrimBeforeVia;
        }
        if raw_packet_id == login_client {
            return ViaOrder::ViaBeforeGrim;
        }
    }

    // 2. Fixed-size structural probes (`PING` is always 4 bytes; `PLAYER_ABILITIES` is always 9 bytes)
    //    work cleanly on all 9 versions including `26.3` even if `LOGIN` was missed.
    if payload_len == 4
        && let Some(ping_client) = remap_cb_from_host(version, clientbound::play::PING.0)
        && ping_client != clientbound::play::PING.0
    {
        if raw_packet_id == clientbound::play::PING.0 {
            return ViaOrder::GrimBeforeVia;
        }
        if raw_packet_id == ping_client {
            return ViaOrder::ViaBeforeGrim;
        }
    }
    if payload_len == 9
        && let Some(ab_client) = remap_cb_from_host(version, clientbound::play::PLAYER_ABILITIES.0)
        && ab_client != clientbound::play::PLAYER_ABILITIES.0
    {
        if raw_packet_id == clientbound::play::PLAYER_ABILITIES.0 {
            return ViaOrder::GrimBeforeVia;
        }
        if raw_packet_id == ab_client {
            return ViaOrder::ViaBeforeGrim;
        }
    }

    // 3. Fallback non-colliding ID probes (`LOGIN`, `PLAYER_POSITION`, `LEVEL_CHUNK_WITH_LIGHT`).
    let probes = [
        clientbound::play::LOGIN.0,
        clientbound::play::PLAYER_POSITION.0,
        clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0,
    ];
    for host_id in probes {
        let Some(client_id) = remap_cb_from_host(version, host_id) else {
            continue;
        };
        if client_id == host_id {
            continue;
        }
        if raw_packet_id == host_id
            && !matches!(
                remap_cb_to_host(version, raw_packet_id),
                Some(
                    47 | 48 | 49 | 50 | 51 | 55 | 56 | 66 | 71 | 72 | 74 | 75 | 76 | 78 | 97
                        | 100 | 105 | 107 | 108 | 116 | 125 | 135 | 137 | 138
                )
            )
        {
            return ViaOrder::GrimBeforeVia;
        }
        if raw_packet_id == client_id
            && !matches!(
                raw_packet_id,
                47 | 48 | 49 | 50 | 51 | 55 | 56 | 66 | 71 | 72 | 74 | 75 | 76 | 78 | 97 | 100
                    | 105 | 107 | 108 | 116 | 125 | 135 | 137 | 138
            )
        {
            return ViaOrder::ViaBeforeGrim;
        }
    }
    ViaOrder::Unknown
}
