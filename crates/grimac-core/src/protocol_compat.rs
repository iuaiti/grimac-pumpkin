//! Protocol version compatibility tables (`1.21.4`..`26.4.1`) enabling GrimAC
//! to work identically alongside `pumpkinvia.wasm` regardless of plugin load order.
//!
//! PumpkinMC's `PluginManager` dispatches blocking handlers in registration (load) order:
//! - When `grimac-pumpkin` loads **before** `pumpkinvia` (`ViaOrder::GrimBeforeVia`):
//!   - Outbound `PacketSentEvent` arrives in native `26.4.1` wire format.
//!   - Inbound `PacketReceivedEvent` arrives in the client's raw protocol version
//!     (e.g. `1.21.11` `PONG=44`, `MOVE_PLAYER_POS=29`, `ACCEPT_TELEPORTATION` without coords).
//! - When `pumpkinvia` loads **before** `grimac-pumpkin` (`ViaOrder::ViaBeforeGrim`):
//!   - Inbound `PacketReceivedEvent` arrives already translated to `26.4.1`.
//!   - Outbound `PacketSentEvent` arrives already translated to the client's protocol version
//!     (e.g. `1.21.11` `LEVEL_CHUNK_WITH_LIGHT=44`, `PLAYER_POSITION=70`, `LOGIN=48`).

use pumpkin_data::packet::clientbound;
use pumpkin_util::version::JavaMinecraftVersion;

/// Observed ordering between `grimac-pumpkin` and a multiversion plugin (`pumpkinvia.wasm`).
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
}

/// Clientbound play packet ID remaps from `26.4.1` host ID -> client wire ID (`-1` = unmapped).
/// Indexed by `version_index(version)` for `1.21.4` (0) through `26.3` (8).
/// Derived from ViaVersion/PumpkinVia `CB_PLAY_REMAP` (`HOST_CB_PLAY_COUNT = 145`).
pub const CB_PLAY_REMAP: [[i16; 145]; 9] = [
    // 0: 1.21.4 (769)
    [0, 1, -1, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, -1, -1, -1, -1, 27, 28, 29, 30, 31, 32, 33, -1, 34, 35, -1, -1, 36, 37, 38, 39, 40, 41, 42, 43, 44, -1, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, -1, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, -1, 115, 116, 117, 118, 119, -1, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, -1, -1, -1],
    // 1: 1.21.5 (770)
    [0, 1, -1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, -1, -1, -1, -1, 26, 27, 28, 29, 30, 31, 32, -1, 33, 34, -1, -1, 35, 36, 37, 38, 39, 40, 41, 42, 43, -1, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, -1, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, -1, 114, 115, 116, 117, 118, -1, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, -1, -1, -1],
    // 2: 1.21.6 (771)
    [0, 1, -1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, -1, -1, -1, -1, 26, 27, 28, 29, 30, 31, 32, -1, 33, 34, -1, -1, 35, 36, 37, 38, 39, 40, 41, 42, 43, -1, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, -1, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, -1, 114, 115, 116, 117, 118, -1, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132],
    // 3: 1.21.7 (772)
    [0, 1, -1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, -1, -1, -1, -1, 26, 27, 28, 29, 30, 31, 32, -1, 33, 34, -1, -1, 35, 36, 37, 38, 39, 40, 41, 42, 43, -1, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, -1, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, -1, 114, 115, 116, 117, 118, -1, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132],
    // 4: 1.21.9 (773)
    [0, 1, -1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, -1, 37, 38, -1, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, -1, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, -1, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, -1, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136, 137, 138],
    // 5: 1.21.11 (774)
    [0, 1, -1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, -1, 37, 38, -1, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, -1, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, -1, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, -1, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136, 137, 138],
    // 6: 26.1 (775)
    [0, 1, -1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, -1, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, -1, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120, -1, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136, 137, 138, 139, 140],
    // 7: 26.2 (776)
    [0, 1, -1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, -1, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, -1, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120, -1, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136, 137, 138, 139, 140],
    // 8: 26.3 (777)
    [0, 1, -1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136, 137, 138, 139, 140, 141, 142, 143],
];

/// Serverbound play packet ID remaps from client wire ID -> `26.4.1` host ID.
/// Indexed by `version_index(version)` for `1.21.4` (0) through `26.3` (8).
pub const SB_PLAY_REMAP: [&[i16]; 9] = [
    // 0: 1.21.4
    &[0, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 59, 60, 62, 46, 64, 66, 67],
    // 1: 1.21.5
    &[0, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 59, 60, 61, 62, 46, 64, 65, 66, 67],
    // 2: 1.21.6
    &[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 59, 60, 61, 62, 46, 64, 65, 66, 67, 68],
    // 3: 1.21.7
    &[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 59, 60, 61, 62, 46, 64, 65, 66, 67, 68],
    // 4: 1.21.9
    &[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 59, 60, 61, 62, 46, 64, 65, 66, 67, 68],
    // 5: 1.21.11
    &[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 59, 60, 61, 62, 46, 64, 65, 66, 67, 68],
    // 6: 26.1
    &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 46, 64, 65, 66, 67, 68],
    // 7: 26.2
    &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 46, 64, 65, 66, 67, 68],
    // 8: 26.3
    &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68],
];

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

/// Detect whether `pumpkinvia` runs before or after `grimac-pumpkin` on `PacketSentEvent`
/// from unambiguous join-time outbound packets (`LOGIN`, `PLAYER_POSITION`, `PLAYER_ABILITIES`,
/// `PING`, `KEEP_ALIVE`, `LEVEL_CHUNK_WITH_LIGHT`).
#[must_use]
pub fn detect_outbound_via_order(
    version: JavaMinecraftVersion,
    raw_packet_id: i32,
    is_first_outbound: bool,
) -> ViaOrder {
    if is_native_host_version(version) {
        return ViaOrder::Native;
    }
    if via_table_index(version).is_none() {
        return ViaOrder::Unknown;
    }

    // First Play outbound packet is always `LOGIN` (host 51).
    let login_host = clientbound::play::LOGIN.0;
    if is_first_outbound {
        if let Some(login_client) = remap_cb_from_host(version, login_host)
            && login_client != login_host
        {
            if raw_packet_id == login_host {
                return ViaOrder::GrimBeforeVia;
            }
            if raw_packet_id == login_client {
                return ViaOrder::ViaBeforeGrim;
            }
        }
    }

    // Check high-signal packets whose client ID differs from 26.4.1 and cannot collide
    // with normal join-time packets on the opposite side.
    let probes = [
        clientbound::play::LOGIN.0,
        clientbound::play::PLAYER_POSITION.0,
        clientbound::play::PLAYER_ABILITIES.0,
        clientbound::play::PING.0,
        clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0,
    ];
    for host_id in probes {
        let Some(client_id) = remap_cb_from_host(version, host_id) else {
            continue;
        };
        if client_id == host_id {
            continue;
        }
        // Only lock in if `raw_packet_id` matches one side AND doesn't collide with another
        // common join packet on the opposite side.
        if raw_packet_id == host_id
            && !matches!(
                remap_cb_to_host(version, raw_packet_id),
                Some(
                    47 | 48 | 49 | 50 | 51 | 55 | 56 | 66 | 71 | 72 | 74 | 76 | 78 | 97 | 100
                        | 105 | 107 | 108 | 116 | 125 | 135 | 137 | 138
                )
            )
        {
            return ViaOrder::GrimBeforeVia;
        }
        if raw_packet_id == client_id
            && !matches!(
                raw_packet_id,
                47 | 48 | 49 | 50 | 51 | 55 | 56 | 66 | 71 | 72 | 74 | 76 | 78 | 97 | 100
                    | 105 | 107 | 108 | 116 | 125 | 135 | 137 | 138
            )
        {
            return ViaOrder::ViaBeforeGrim;
        }
    }
    ViaOrder::Unknown
}
