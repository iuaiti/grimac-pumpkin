//! Dual-target Rust bindings for Calcite's flat `calcite_v1` plugin ABI
//! (`ellipog/calcite` `plugins/api/v1/calcite_v1.toml`).
//!
//! Compiles from the exact same Rust source to BOTH:
//! - **Universal sandboxed WebAssembly (`wasm32-unknown-unknown`)**: imports directly from
//!   WASM module `"calcite_v1"` (zero WASI/env imports, loads without `trusted-plugins`).
//! - **Native shared library (`linux-x64.so`, `linux-arm64.so`, `windows-x64.dll`,
//!   `macos-arm64.dylib`)**: binds the host function table passed to `calcite_v1_bind`
//!   for zero-overhead native execution.

#![allow(unsafe_code, dead_code)]

use core::mem::size_of;
#[cfg(not(target_arch = "wasm32"))]
use core::ffi::c_void;
#[cfg(not(target_arch = "wasm32"))]
use core::mem::transmute_copy;
#[cfg(not(target_arch = "wasm32"))]
use core::sync::atomic::{AtomicPtr, Ordering};

use pumpkin_util::GameMode;
use uuid::Uuid;

use crate::nbt::{self, ConnectionInfo};

// ============================================================================
// ABI Version & Constants (`plugins/api/v1/calcite_v1.toml`)
// ============================================================================

pub const ABI_MAJOR: u32 = 1;
/// Minimum ABI minor required by UAC (`whole_world`, `data_folder`, `player_op_level`,
/// `entity_world` arrived in `1.20` — supported by Calcite 1.0+ and latest main).
pub const ABI_MINOR: u32 = 20;
pub const PLUGIN_ABI_VERSION: u32 = (ABI_MAJOR << 16) | ABI_MINOR;

// Status codes
pub const STATUS_OK: i32 = 0;
pub const STATUS_BAD_ARGUMENT: i32 = -1;
pub const STATUS_BAD_HANDLE: i32 = -2;
pub const STATUS_STALE_HANDLE: i32 = -3;
pub const STATUS_UNSUPPORTED: i32 = -4;
pub const STATUS_WRONG_SCOPE: i32 = -5;
pub const STATUS_WRONG_PHASE: i32 = -6;
pub const STATUS_MISSING_CAPABILITY: i32 = -7;
pub const STATUS_STALE_CONTEXT: i32 = -8;
pub const STATUS_NOT_FOUND: i32 = -9;
pub const STATUS_DENIED: i32 = -10;
pub const STATUS_OUT_OF_REGION: i32 = -11;
pub const STATUS_CONFLICT: i32 = -12;
pub const STATUS_BAD_UTF8: i32 = -13;
pub const STATUS_BAD_LAYOUT: i32 = -14;
pub const STATUS_BUDGET_EXCEEDED: i32 = -15;
pub const STATUS_PROTOCOL_MISMATCH: i32 = -16;
pub const STATUS_IO_ERROR: i32 = -17;
pub const STATUS_PENDING: i32 = -18;
pub const STATUS_INTERNAL: i32 = -19;
pub const STATUS_SERVICE_FAILED: i32 = -20;

// Context scopes (bits 56..=59 of ctx token)
pub const SCOPE_REGION: u32 = 1;
pub const SCOPE_GLOBAL: u32 = 2;
pub const SCOPE_WORLDGEN: u32 = 3;
pub const SCOPE_NET: u32 = 4;
pub const SCOPE_STORAGE: u32 = 5;
pub const SCOPE_SERVER: u32 = 6;
pub const SCOPE_LIVE: u32 = 7;

/// Sentinel handle naming the active connection during a `SCOPE_NET` callback.
pub const CURRENT_CONNECTION: u64 = 0x0900_0000_0000_0000;

// LogLevel
pub const LOG_TRACE: u32 = 0;
pub const LOG_DEBUG: u32 = 1;
pub const LOG_INFO: u32 = 2;
pub const LOG_WARN: u32 = 3;
pub const LOG_ERROR: u32 = 4;

// GameMode
pub const GAME_MODE_SURVIVAL: u32 = 0;
pub const GAME_MODE_CREATIVE: u32 = 1;
pub const GAME_MODE_ADVENTURE: u32 = 2;
pub const GAME_MODE_SPECTATOR: u32 = 3;

// Priority
pub const PRIORITY_EARLY: u32 = 0;
pub const PRIORITY_NORMAL: u32 = 1;
pub const PRIORITY_LATE: u32 = 2;
pub const PRIORITY_OBSERVE: u32 = 3;

// ProtocolState
pub const PROTOCOL_STATE_HANDSHAKE: u32 = 0;
pub const PROTOCOL_STATE_STATUS: u32 = 1;
pub const PROTOCOL_STATE_LOGIN: u32 = 2;
pub const PROTOCOL_STATE_CONFIGURATION: u32 = 3;
pub const PROTOCOL_STATE_PLAY: u32 = 4;

// Direction
pub const DIRECTION_SERVERBOUND: u32 = 0;
pub const DIRECTION_CLIENTBOUND: u32 = 1;

// CallKind
pub const CALL_KIND_EVENT: u32 = 0;
pub const CALL_KIND_COMMAND: u32 = 1;
pub const CALL_KIND_TASK: u32 = 2;
pub const CALL_KIND_MESSAGE: u32 = 3;
pub const CALL_KIND_PACKET: u32 = 7;

// PermissionDefault
pub const PERM_EVERYONE: u32 = 0;
pub const PERM_OP_1: u32 = 1;
pub const PERM_OP_2: u32 = 2;
pub const PERM_OP_3: u32 = 3;
pub const PERM_OP_4: u32 = 4;
pub const PERM_NOBODY: u32 = 5;
pub const PERM_NOT_OP: u32 = 6;

// Event IDs
pub const EVENT_PRE_AUTH: u32 = 1;
pub const EVENT_CONFIGURATION_START: u32 = 2;
pub const EVENT_PLAYER_JOIN: u32 = 3;
pub const EVENT_PLAYER_QUIT: u32 = 4;
pub const EVENT_TICK_START: u32 = 39;
pub const EVENT_PLAYER_LOGIN: u32 = 47;
pub const EVENT_HOT_RESTART_ADOPT: u32 = 49;

// Capability bits
pub const CAP_EVENTS: u32 = 0;
pub const CAP_COMMANDS: u32 = 1;
pub const CAP_WORLD_WRITE: u32 = 2;
pub const CAP_PLAYER_ADMIN: u32 = 3;
pub const CAP_CONSOLE: u32 = 12;
pub const CAP_RAW_PACKETS: u32 = 15;
pub const CAP_MODERATION: u32 = 20;
pub const CAP_WHOLE_WORLD: u32 = 28;
pub const CAP_DATA_FOLDER: u32 = 29;

// Feature bits
pub const FEATURE_CORE: u32 = 0;
pub const FEATURE_RAW_PACKETS: u32 = 7;
pub const FEATURE_DATA_FOLDER: u32 = 13;

// Function IDs matching exact dense indices in `CalciteHostV1` (0..639)
pub const FN_ABI_VERSION: usize = 0;
pub const FN_HAS_FEATURE: usize = 1;
pub const FN_HAS_CAPABILITY: usize = 2;
pub const FN_LAST_ERROR: usize = 3;
pub const FN_LOG: usize = 4;
pub const FN_INVOCATION_INPUT: usize = 6;
pub const FN_INVOCATION_OUTPUT: usize = 7;
pub const FN_SERVER_TICK: usize = 10;
pub const FN_SERVER_NOW_MILLIS: usize = 11;
pub const FN_SERVER_PLAYERS: usize = 12;
pub const FN_SERVER_PROTOCOL: usize = 14;
pub const FN_SERVER_GAME_VERSION: usize = 15;
pub const FN_TEXT_PARSE: usize = 23;
pub const FN_PLAYER_BY_UUID: usize = 25;
pub const FN_PLAYER_BY_NAME: usize = 26;
pub const FN_PLAYER_NAME: usize = 27;
pub const FN_PLAYER_UUID: usize = 28;
pub const FN_PLAYER_ONLINE: usize = 29;
pub const FN_PLAYER_SEND: usize = 30;
pub const FN_PLAYER_LOCATION: usize = 31;
pub const FN_PLAYER_TELEPORT: usize = 32;
pub const FN_PLAYER_GAME_MODE: usize = 33;
pub const FN_PLAYER_SET_GAME_MODE: usize = 34;
pub const FN_PLAYER_KICK: usize = 35;
pub const FN_PLAYER_CONNECTION: usize = 38;
pub const FN_ENTITY_SNAPSHOT: usize = 40;
pub const FN_EVENT_SUBSCRIBE: usize = 74;
pub const FN_EVENT_CANCEL: usize = 75;
pub const FN_EVENT_SET_FIELD: usize = 77;
pub const FN_COMMAND_REGISTER: usize = 80;
pub const FN_COMMAND_REPLY: usize = 81;
pub const FN_COMMAND_RUN_CONSOLE: usize = 82;
pub const FN_PERMISSION_REGISTER: usize = 83;
pub const FN_PERMISSION_CHECK: usize = 84;
pub const FN_PACKET_INTERCEPT: usize = 122;
pub const FN_PACKET_READ: usize = 123;
pub const FN_PACKET_REPLACE: usize = 124;
pub const FN_PACKET_CANCEL: usize = 125;
pub const FN_PACKET_SEND: usize = 126;
pub const FN_TAKE_RESULT: usize = 135;
pub const FN_PLAYER_ENTITY: usize = 144;
pub const FN_CONNECTION_PLAYER: usize = 174;
pub const FN_PLAYER_BAN_CREATE: usize = 202;
pub const FN_CONNECTION_INFO: usize = 212;
pub const FN_CONNECTION_DISCONNECT: usize = 213;
pub const FN_ENTITY_WORLD: usize = 280;
pub const FN_DATA_FOLDER_READ: usize = 283;
pub const FN_DATA_FOLDER_WRITE: usize = 284;
pub const FN_DATA_FOLDER_APPEND: usize = 285;
pub const FN_PLAYER_OP_LEVEL: usize = 296;

// ============================================================================
// C-ABI Layouts matching `plugins/sdk/include/calcite_v1.h`
// ============================================================================

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CalciteUuid {
    pub most: u64,
    pub least: u64,
}
const _: () = assert!(size_of::<CalciteUuid>() == 16);

impl CalciteUuid {
    #[must_use]
    pub fn from_uuid(u: Uuid) -> Self {
        let (most, least) = u.as_u64_pair();
        Self { most, least }
    }

    #[must_use]
    pub fn to_uuid(self) -> Uuid {
        Uuid::from_u64_pair(self.most, self.least)
    }

    #[must_use]
    pub fn to_bytes(self) -> [u8; 16] {
        let mut out = [0_u8; 16];
        out[0..8].copy_from_slice(&self.most.to_ne_bytes());
        out[8..16].copy_from_slice(&self.least.to_ne_bytes());
        out
    }

    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 16 {
            return None;
        }
        let most = u64::from_ne_bytes(bytes[0..8].try_into().ok()?);
        let least = u64::from_ne_bytes(bytes[8..16].try_into().ok()?);
        Some(Self { most, least })
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CalciteLocation {
    pub world: u64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
}
const _: () = assert!(size_of::<CalciteLocation>() == 40);

impl CalciteLocation {
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < size_of::<Self>() {
            return None;
        }
        // Read field-by-field in native endianness (C struct layout) without unaligned casts.
        Some(Self {
            world: u64::from_ne_bytes(bytes[0..8].try_into().ok()?),
            x: f64::from_ne_bytes(bytes[8..16].try_into().ok()?),
            y: f64::from_ne_bytes(bytes[16..24].try_into().ok()?),
            z: f64::from_ne_bytes(bytes[24..32].try_into().ok()?),
            yaw: f32::from_ne_bytes(bytes[32..36].try_into().ok()?),
            pitch: f32::from_ne_bytes(bytes[36..40].try_into().ok()?),
        })
    }

    #[must_use]
    pub fn to_bytes(self) -> [u8; 40] {
        let mut out = [0_u8; 40];
        out[0..8].copy_from_slice(&self.world.to_ne_bytes());
        out[8..16].copy_from_slice(&self.x.to_ne_bytes());
        out[16..24].copy_from_slice(&self.y.to_ne_bytes());
        out[24..32].copy_from_slice(&self.z.to_ne_bytes());
        out[32..36].copy_from_slice(&self.yaw.to_ne_bytes());
        out[36..40].copy_from_slice(&self.pitch.to_ne_bytes());
        out
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CalcitePlayerInfo {
    pub player: u64,
    pub world: u64,
    pub uuid_most: u64,
    pub uuid_least: u64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub game_mode: u32,
    pub ping_ms: u32,
    pub name_len: u32,
    pub name: [u8; 16],
    pub reserved: u32,
}
const _: () = assert!(size_of::<CalcitePlayerInfo>() == 88);

impl CalcitePlayerInfo {
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < size_of::<Self>() {
            return None;
        }
        let mut name = [0_u8; 16];
        name.copy_from_slice(&bytes[68..84]);
        Some(Self {
            player: u64::from_ne_bytes(bytes[0..8].try_into().ok()?),
            world: u64::from_ne_bytes(bytes[8..16].try_into().ok()?),
            uuid_most: u64::from_ne_bytes(bytes[16..24].try_into().ok()?),
            uuid_least: u64::from_ne_bytes(bytes[24..32].try_into().ok()?),
            x: f64::from_ne_bytes(bytes[32..40].try_into().ok()?),
            y: f64::from_ne_bytes(bytes[40..48].try_into().ok()?),
            z: f64::from_ne_bytes(bytes[48..56].try_into().ok()?),
            game_mode: u32::from_ne_bytes(bytes[56..60].try_into().ok()?),
            ping_ms: u32::from_ne_bytes(bytes[60..64].try_into().ok()?),
            name_len: u32::from_ne_bytes(bytes[64..68].try_into().ok()?),
            name,
            reserved: u32::from_ne_bytes(bytes[84..88].try_into().ok()?),
        })
    }

    #[must_use]
    pub fn uuid(&self) -> Uuid {
        Uuid::from_u64_pair(self.uuid_most, self.uuid_least)
    }

    #[must_use]
    pub fn name_str(&self) -> String {
        let len = (self.name_len as usize).min(self.name.len());
        String::from_utf8_lossy(&self.name[..len]).into_owned()
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CalciteEntitySnapshot {
    pub entity: u64,
    pub kind: u64,
    pub uuid_most: u64,
    pub uuid_least: u64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vy: f64,
    pub vz: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub health: f32,
    pub flags: u32,
}
const _: () = assert!(size_of::<CalciteEntitySnapshot>() == 96);

impl CalciteEntitySnapshot {
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < size_of::<Self>() {
            return None;
        }
        Some(Self {
            entity: u64::from_ne_bytes(bytes[0..8].try_into().ok()?),
            kind: u64::from_ne_bytes(bytes[8..16].try_into().ok()?),
            uuid_most: u64::from_ne_bytes(bytes[16..24].try_into().ok()?),
            uuid_least: u64::from_ne_bytes(bytes[24..32].try_into().ok()?),
            x: f64::from_ne_bytes(bytes[32..40].try_into().ok()?),
            y: f64::from_ne_bytes(bytes[40..48].try_into().ok()?),
            z: f64::from_ne_bytes(bytes[48..56].try_into().ok()?),
            vx: f64::from_ne_bytes(bytes[56..64].try_into().ok()?),
            vy: f64::from_ne_bytes(bytes[64..72].try_into().ok()?),
            vz: f64::from_ne_bytes(bytes[72..80].try_into().ok()?),
            yaw: f32::from_ne_bytes(bytes[80..84].try_into().ok()?),
            pitch: f32::from_ne_bytes(bytes[84..88].try_into().ok()?),
            health: f32::from_ne_bytes(bytes[88..92].try_into().ok()?),
            flags: u32::from_ne_bytes(bytes[92..96].try_into().ok()?),
        })
    }
}

#[must_use]
pub const fn from_calcite_gamemode(gm: u32) -> GameMode {
    match gm {
        GAME_MODE_CREATIVE => GameMode::Creative,
        GAME_MODE_ADVENTURE => GameMode::Adventure,
        GAME_MODE_SPECTATOR => GameMode::Spectator,
        _ => GameMode::Survival,
    }
}

#[must_use]
pub const fn to_calcite_gamemode(gm: GameMode) -> u32 {
    match gm {
        GameMode::Survival => GAME_MODE_SURVIVAL,
        GameMode::Creative => GAME_MODE_CREATIVE,
        GameMode::Adventure => GAME_MODE_ADVENTURE,
        GameMode::Spectator => GAME_MODE_SPECTATOR,
    }
}

/// Extract the scope field (`bits 56..=59`) from a `calcite_v1` context token.
#[must_use]
pub const fn ctx_scope(ctx: u64) -> u32 {
    ((ctx >> 56) & 0xF) as u32
}

// ============================================================================
// Native Host Table Binding (`calcite_v1_bind`)
// ============================================================================

/// Fixed header of `CalciteHostV1` from `calcite_v1.h`, immediately followed in memory
/// by `fn_count` C function pointers indexed densely by ABI function ID (`0..fn_count`).
#[cfg(not(target_arch = "wasm32"))]
#[repr(C)]
pub struct CalciteHostV1Header {
    pub abi_major: u32,
    pub abi_minor: u32,
    pub struct_size: u32,
    pub fn_count: u32,
    pub features: u64,
    pub host: *mut c_void,
}

#[cfg(not(target_arch = "wasm32"))]
static NATIVE_HOST_TABLE: AtomicPtr<CalciteHostV1Header> = AtomicPtr::new(core::ptr::null_mut());

/// Validate and store the `CalciteHostV1` table supplied to `calcite_v1_bind`.
/// Returns `PLUGIN_ABI_VERSION` on success, or `0` to reject an incompatible host table.
#[cfg(not(target_arch = "wasm32"))]
pub fn bind_host_table(host: *const CalciteHostV1Header) -> u32 {
    if host.is_null() {
        return 0;
    }
    // SAFETY: Calcite guarantees `host` points to a valid `CalciteHostV1` table that lives
    // for the entire lifetime of the loaded plugin.
    let hdr = unsafe { &*host };
    let header_size = size_of::<CalciteHostV1Header>();
    if hdr.abi_major != ABI_MAJOR || (hdr.struct_size as usize) < header_size {
        return 0;
    }
    let available_slots = (hdr.struct_size as usize - header_size) / size_of::<*const c_void>();
    if available_slots < (hdr.fn_count as usize).min(FN_PLAYER_OP_LEVEL + 1) {
        return 0;
    }
    NATIVE_HOST_TABLE.store(host.cast_mut(), Ordering::Release);
    PLUGIN_ABI_VERSION
}

/// Reset the bound native host table (used in unit tests).
#[cfg(not(target_arch = "wasm32"))]
pub fn unbind_host_table() {
    NATIVE_HOST_TABLE.store(core::ptr::null_mut(), Ordering::Release);
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
unsafe fn load_native_slot<F: Copy>(fn_id: usize) -> Option<(*mut c_void, F)> {
    const { assert!(size_of::<F>() == size_of::<*const c_void>()) };
    let ptr = NATIVE_HOST_TABLE.load(Ordering::Acquire);
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `bind_host_table` validated `struct_size` and `fn_count` before publishing `ptr`.
    let hdr = unsafe { &*ptr };
    let header_size = size_of::<CalciteHostV1Header>();
    let slot_end = header_size.checked_add((fn_id + 1).checked_mul(size_of::<*const c_void>())?)?;
    if fn_id >= hdr.fn_count as usize || (hdr.struct_size as usize) < slot_end {
        return None;
    }
    // SAFETY: `slot_end <= hdr.struct_size`, and the function pointer table starts right after
    // `CalciteHostV1Header` with pointer alignment.
    let table_base = unsafe { ptr.cast::<u8>().add(header_size).cast::<*const c_void>() };
    let fn_ptr = unsafe { *table_base.add(fn_id) };
    if fn_ptr.is_null() {
        return None;
    }
    // SAFETY: `fn_ptr` is non-null and matches the exact C signature of ABI function `fn_id`.
    let func: F = unsafe { transmute_copy(&fn_ptr) };
    Some((hdr.host, func))
}

// ============================================================================
// WASM Imports (`module "calcite_v1"`, matching `src/plugin/wasm_v1.calx`)
// ============================================================================

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "calcite_v1")]
unsafe extern "C" {
    #[link_name = "abi_version"]
    fn wasm_abi_version(ctx: u64, out: *mut u32) -> i32;
    #[link_name = "has_feature"]
    fn wasm_has_feature(ctx: u64, feature: u32) -> i32;
    #[link_name = "has_capability"]
    fn wasm_has_capability(ctx: u64, capability: u32) -> i32;
    #[link_name = "last_error"]
    fn wasm_last_error(ctx: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "log"]
    fn wasm_log(ctx: u64, level: u32, msg_ptr: *const u8, msg_len: usize) -> i32;
    #[link_name = "invocation_input"]
    fn wasm_invocation_input(ctx: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "invocation_output"]
    fn wasm_invocation_output(ctx: u64, data_ptr: *const u8, data_len: usize) -> i32;
    #[link_name = "take_result"]
    fn wasm_take_result(ctx: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "server_tick"]
    fn wasm_server_tick(ctx: u64, out: *mut i64) -> i32;
    #[link_name = "server_now_millis"]
    fn wasm_server_now_millis(ctx: u64, out: *mut i64) -> i32;
    #[link_name = "server_players"]
    fn wasm_server_players(ctx: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "server_protocol"]
    fn wasm_server_protocol(ctx: u64, out: *mut u32) -> i32;
    #[link_name = "server_game_version"]
    fn wasm_server_game_version(ctx: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "text_parse"]
    fn wasm_text_parse(
        ctx: u64,
        markup_ptr: *const u8,
        markup_len: usize,
        out_ptr: *mut u8,
        out_cap: usize,
    ) -> i32;
    #[link_name = "player_by_uuid"]
    fn wasm_player_by_uuid(ctx: u64, uuid_ptr: *const u8, uuid_len: usize, out: *mut u64) -> i32;
    #[link_name = "player_by_name"]
    fn wasm_player_by_name(ctx: u64, name_ptr: *const u8, name_len: usize, out: *mut u64) -> i32;
    #[link_name = "player_name"]
    fn wasm_player_name(ctx: u64, player: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "player_uuid"]
    fn wasm_player_uuid(ctx: u64, player: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "player_online"]
    fn wasm_player_online(ctx: u64, player: u64) -> i32;
    #[link_name = "player_send"]
    fn wasm_player_send(
        ctx: u64,
        player: u64,
        text_ptr: *const u8,
        text_len: usize,
        overlay: u32,
    ) -> i32;
    #[link_name = "player_location"]
    fn wasm_player_location(ctx: u64, player: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "player_teleport"]
    fn wasm_player_teleport(ctx: u64, player: u64, to_ptr: *const u8, to_len: usize) -> i32;
    #[link_name = "player_game_mode"]
    fn wasm_player_game_mode(ctx: u64, player: u64, out: *mut u32) -> i32;
    #[link_name = "player_set_game_mode"]
    fn wasm_player_set_game_mode(ctx: u64, player: u64, mode: u32) -> i32;
    #[link_name = "player_kick"]
    fn wasm_player_kick(ctx: u64, player: u64, reason_ptr: *const u8, reason_len: usize) -> i32;
    #[link_name = "player_connection"]
    fn wasm_player_connection(ctx: u64, player: u64, out: *mut u64) -> i32;
    #[link_name = "player_entity"]
    fn wasm_player_entity(ctx: u64, player: u64, out: *mut u64) -> i32;
    #[link_name = "player_op_level"]
    fn wasm_player_op_level(ctx: u64, uuid_ptr: *const u8, uuid_len: usize) -> i32;
    #[link_name = "player_ban_create"]
    fn wasm_player_ban_create(
        ctx: u64,
        uuid_ptr: *const u8,
        uuid_len: usize,
        name_ptr: *const u8,
        name_len: usize,
        expires: i64,
        reason_ptr: *const u8,
        reason_len: usize,
    ) -> i32;
    #[link_name = "entity_snapshot"]
    fn wasm_entity_snapshot(ctx: u64, entity: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "entity_world"]
    fn wasm_entity_world(ctx: u64, entity: u64, out: *mut u64) -> i32;
    #[link_name = "event_subscribe"]
    fn wasm_event_subscribe(ctx: u64, event: u32, priority: u32, out: *mut u64) -> i32;
    #[link_name = "event_cancel"]
    fn wasm_event_cancel(ctx: u64, cancelled: u32) -> i32;
    #[link_name = "event_set_field"]
    fn wasm_event_set_field(
        ctx: u64,
        field_ptr: *const u8,
        field_len: usize,
        val_ptr: *const u8,
        val_len: usize,
    ) -> i32;
    #[link_name = "command_register"]
    fn wasm_command_register(
        ctx: u64,
        spec_ptr: *const u8,
        spec_len: usize,
        out: *mut u64,
    ) -> i32;
    #[link_name = "command_reply"]
    fn wasm_command_reply(
        ctx: u64,
        text_ptr: *const u8,
        text_len: usize,
        failure: u32,
    ) -> i32;
    #[link_name = "command_run_console"]
    fn wasm_command_run_console(ctx: u64, line_ptr: *const u8, line_len: usize) -> i32;
    #[link_name = "permission_register"]
    fn wasm_permission_register(
        ctx: u64,
        node_ptr: *const u8,
        node_len: usize,
        granted_to: u32,
    ) -> i32;
    #[link_name = "permission_check"]
    fn wasm_permission_check(
        ctx: u64,
        player: u64,
        node_ptr: *const u8,
        node_len: usize,
    ) -> i32;
    #[link_name = "packet_intercept"]
    fn wasm_packet_intercept(
        ctx: u64,
        state: u32,
        direction: u32,
        packet: u32,
        priority: u32,
        out: *mut u64,
    ) -> i32;
    #[link_name = "packet_read"]
    fn wasm_packet_read(ctx: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "packet_replace"]
    fn wasm_packet_replace(ctx: u64, data_ptr: *const u8, data_len: usize) -> i32;
    #[link_name = "packet_cancel"]
    fn wasm_packet_cancel(ctx: u64) -> i32;
    #[link_name = "packet_send"]
    fn wasm_packet_send(
        ctx: u64,
        connection: u64,
        state: u32,
        packet: u32,
        data_ptr: *const u8,
        data_len: usize,
    ) -> i32;
    #[link_name = "connection_player"]
    fn wasm_connection_player(ctx: u64, connection: u64, out: *mut u64) -> i32;
    #[link_name = "connection_info"]
    fn wasm_connection_info(ctx: u64, connection: u64, out_ptr: *mut u8, out_cap: usize) -> i32;
    #[link_name = "connection_disconnect"]
    fn wasm_connection_disconnect(
        ctx: u64,
        connection: u64,
        reason_ptr: *const u8,
        reason_len: usize,
    ) -> i32;
    #[link_name = "data_folder_read"]
    fn wasm_data_folder_read(
        ctx: u64,
        path_ptr: *const u8,
        path_len: usize,
        out_ptr: *mut u8,
        out_cap: usize,
    ) -> i32;
    #[link_name = "data_folder_write"]
    fn wasm_data_folder_write(
        ctx: u64,
        path_ptr: *const u8,
        path_len: usize,
        data_ptr: *const u8,
        data_len: usize,
    ) -> i32;
    #[link_name = "data_folder_append"]
    fn wasm_data_folder_append(
        ctx: u64,
        path_ptr: *const u8,
        path_len: usize,
        data_ptr: *const u8,
        data_len: usize,
    ) -> i32;
}

/// Macro generating uniform dual-target wrappers (WASM import vs native table slot).
macro_rules! abi_call {
    ($fn_id:expr, $wasm_fn:ident, ($($arg_name:ident : $arg_ty:ty),*)) => {{
        #[cfg(target_arch = "wasm32")]
        {
            // SAFETY: WASM import signature verified 1:1 against `src/plugin/wasm_v1.calx`.
            unsafe { $wasm_fn($($arg_name),*) }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            type NativeFn = unsafe extern "C" fn(*mut c_void, $($arg_ty),*) -> i32;
            // SAFETY: Native table slot index and C signature verified 1:1 against `calcite_v1.h`.
            match unsafe { load_native_slot::<NativeFn>($fn_id) } {
                Some((host, func)) => unsafe { func(host, $($arg_name),*) },
                None => STATUS_UNSUPPORTED,
            }
        }
    }};
}

// ============================================================================
// Safe High-Level `HostCtx` Wrapper
// ============================================================================

/// Scoped Calcite invocation context token (`u64`).
#[derive(Debug, Clone, Copy)]
pub struct HostCtx(pub u64);

impl HostCtx {
    #[must_use]
    pub const fn scope(self) -> u32 {
        ctx_scope(self.0)
    }

    /// Read a variable-length result into a `Vec<u8>`, automatically retrying with
    /// `calcite_v1_take_result` if the initial buffer was too small.
    fn read_growing(self, initial_cap: usize, mut f: impl FnMut(*mut u8, usize) -> i32) -> Result<Vec<u8>, i32> {
        let mut buf = vec![0_u8; initial_cap.max(64)];
        let rc = f(buf.as_mut_ptr(), buf.len());
        if rc < 0 {
            return Err(rc);
        }
        let needed = rc as usize;
        if needed <= buf.len() {
            buf.truncate(needed);
            return Ok(buf);
        }
        buf.resize(needed, 0);
        let ctx = self.0;
        let out_ptr = buf.as_mut_ptr();
        let out_cap = buf.len();
        let rc2 = abi_call!(
            FN_TAKE_RESULT,
            wasm_take_result,
            (ctx: u64, out_ptr: *mut u8, out_cap: usize)
        );
        if rc2 < 0 {
            return Err(rc2);
        }
        buf.truncate((rc2 as usize).min(buf.len()));
        Ok(buf)
    }

    pub fn abi_version(self) -> Result<u32, i32> {
        let ctx = self.0;
        let mut val = 0_u32;
        let out: *mut u32 = &raw mut val;
        let rc = abi_call!(FN_ABI_VERSION, wasm_abi_version, (ctx: u64, out: *mut u32));
        if rc < 0 { Err(rc) } else { Ok(val) }
    }

    #[must_use]
    pub fn has_feature(self, feature: u32) -> bool {
        let ctx = self.0;
        abi_call!(FN_HAS_FEATURE, wasm_has_feature, (ctx: u64, feature: u32)) == 1
    }

    #[must_use]
    pub fn has_capability(self, capability: u32) -> bool {
        let ctx = self.0;
        abi_call!(
            FN_HAS_CAPABILITY,
            wasm_has_capability,
            (ctx: u64, capability: u32)
        ) == 1
    }

    #[must_use]
    pub fn last_error(self) -> String {
        let ctx = self.0;
        self.read_growing(256, |out_ptr, out_cap| {
            abi_call!(
                FN_LAST_ERROR,
                wasm_last_error,
                (ctx: u64, out_ptr: *mut u8, out_cap: usize)
            )
        })
        .ok()
        .map_or_else(String::new, |b| String::from_utf8_lossy(&b).into_owned())
    }

    pub fn log(self, level: u32, message: &str) {
        let ctx = self.0;
        let msg_ptr = message.as_ptr();
        let msg_len = message.len();
        let _ = abi_call!(
            FN_LOG,
            wasm_log,
            (ctx: u64, level: u32, msg_ptr: *const u8, msg_len: usize)
        );
    }

    pub fn log_info(self, message: &str) {
        self.log(LOG_INFO, message);
    }

    pub fn log_warn(self, message: &str) {
        self.log(LOG_WARN, message);
    }

    pub fn log_error(self, message: &str) {
        self.log(LOG_ERROR, message);
    }

    pub fn invocation_input(self, hint_len: usize) -> Result<Vec<u8>, i32> {
        let ctx = self.0;
        self.read_growing(hint_len.max(64), |out_ptr, out_cap| {
            abi_call!(
                FN_INVOCATION_INPUT,
                wasm_invocation_input,
                (ctx: u64, out_ptr: *mut u8, out_cap: usize)
            )
        })
    }

    pub fn invocation_output(self, data: &[u8]) -> Result<(), i32> {
        let ctx = self.0;
        let data_ptr = data.as_ptr();
        let data_len = data.len();
        let rc = abi_call!(
            FN_INVOCATION_OUTPUT,
            wasm_invocation_output,
            (ctx: u64, data_ptr: *const u8, data_len: usize)
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn server_tick(self) -> Result<i64, i32> {
        let ctx = self.0;
        let mut val = 0_i64;
        let out: *mut i64 = &raw mut val;
        let rc = abi_call!(FN_SERVER_TICK, wasm_server_tick, (ctx: u64, out: *mut i64));
        if rc < 0 { Err(rc) } else { Ok(val) }
    }

    pub fn server_now_millis(self) -> Result<i64, i32> {
        let ctx = self.0;
        let mut val = 0_i64;
        let out: *mut i64 = &raw mut val;
        let rc = abi_call!(
            FN_SERVER_NOW_MILLIS,
            wasm_server_now_millis,
            (ctx: u64, out: *mut i64)
        );
        if rc < 0 { Err(rc) } else { Ok(val) }
    }

    pub fn server_players(self) -> Result<Vec<CalcitePlayerInfo>, i32> {
        let ctx = self.0;
        let raw = self.read_growing(88 * 16, |out_ptr, out_cap| {
            abi_call!(
                FN_SERVER_PLAYERS,
                wasm_server_players,
                (ctx: u64, out_ptr: *mut u8, out_cap: usize)
            )
        })?;
        let stride = size_of::<CalcitePlayerInfo>();
        let mut out = Vec::with_capacity(raw.len() / stride);
        for chunk in raw.chunks_exact(stride) {
            if let Some(info) = CalcitePlayerInfo::from_bytes(chunk) {
                out.push(info);
            }
        }
        Ok(out)
    }

    pub fn server_protocol(self) -> Result<u32, i32> {
        let ctx = self.0;
        let mut val = 0_u32;
        let out: *mut u32 = &raw mut val;
        let rc = abi_call!(
            FN_SERVER_PROTOCOL,
            wasm_server_protocol,
            (ctx: u64, out: *mut u32)
        );
        if rc < 0 { Err(rc) } else { Ok(val) }
    }

    pub fn server_game_version(self) -> Result<String, i32> {
        let ctx = self.0;
        let raw = self.read_growing(32, |out_ptr, out_cap| {
            abi_call!(
                FN_SERVER_GAME_VERSION,
                wasm_server_game_version,
                (ctx: u64, out_ptr: *mut u8, out_cap: usize)
            )
        })?;
        Ok(String::from_utf8_lossy(&raw).into_owned())
    }

    /// Encode plain text as a Calcite NBT text component (prefers `text_parse` with escaped `<`,
    /// falling back to a direct unnamed NBT `Tag::String`).
    #[must_use]
    pub fn plain_text_component(self, text: &str) -> Vec<u8> {
        let escaped = nbt::escape_markup(text);
        let ctx = self.0;
        let markup_ptr = escaped.as_ptr();
        let markup_len = escaped.len();
        self.read_growing(escaped.len().saturating_add(64), |out_ptr, out_cap| {
            abi_call!(
                FN_TEXT_PARSE,
                wasm_text_parse,
                (
                    ctx: u64,
                    markup_ptr: *const u8,
                    markup_len: usize,
                    out_ptr: *mut u8,
                    out_cap: usize
                )
            )
        })
        .unwrap_or_else(|_| nbt::plain_text_nbt(text))
    }

    pub fn player_by_uuid(self, uuid: Uuid) -> Result<u64, i32> {
        let ctx = self.0;
        let raw = CalciteUuid::from_uuid(uuid).to_bytes();
        let uuid_ptr = raw.as_ptr();
        let uuid_len = raw.len();
        let mut handle = 0_u64;
        let out: *mut u64 = &raw mut handle;
        let rc = abi_call!(
            FN_PLAYER_BY_UUID,
            wasm_player_by_uuid,
            (ctx: u64, uuid_ptr: *const u8, uuid_len: usize, out: *mut u64)
        );
        if rc < 0 { Err(rc) } else { Ok(handle) }
    }

    pub fn player_by_name(self, name: &str) -> Result<u64, i32> {
        let ctx = self.0;
        let name_ptr = name.as_ptr();
        let name_len = name.len();
        let mut handle = 0_u64;
        let out: *mut u64 = &raw mut handle;
        let rc = abi_call!(
            FN_PLAYER_BY_NAME,
            wasm_player_by_name,
            (ctx: u64, name_ptr: *const u8, name_len: usize, out: *mut u64)
        );
        if rc < 0 { Err(rc) } else { Ok(handle) }
    }

    pub fn player_name(self, player: u64) -> Result<String, i32> {
        let ctx = self.0;
        let raw = self.read_growing(32, |out_ptr, out_cap| {
            abi_call!(
                FN_PLAYER_NAME,
                wasm_player_name,
                (ctx: u64, player: u64, out_ptr: *mut u8, out_cap: usize)
            )
        })?;
        Ok(String::from_utf8_lossy(&raw).into_owned())
    }

    pub fn player_uuid(self, player: u64) -> Result<Uuid, i32> {
        let ctx = self.0;
        let mut raw = [0_u8; 16];
        let out_ptr = raw.as_mut_ptr();
        let out_cap = raw.len();
        let rc = abi_call!(
            FN_PLAYER_UUID,
            wasm_player_uuid,
            (ctx: u64, player: u64, out_ptr: *mut u8, out_cap: usize)
        );
        if rc < 0 {
            return Err(rc);
        }
        CalciteUuid::from_bytes(&raw)
            .map(CalciteUuid::to_uuid)
            .ok_or(STATUS_BAD_LAYOUT)
    }

    #[must_use]
    pub fn player_online(self, player: u64) -> bool {
        let ctx = self.0;
        abi_call!(FN_PLAYER_ONLINE, wasm_player_online, (ctx: u64, player: u64)) == 1
    }

    pub fn player_send_text(self, player: u64, text: &str, overlay: bool) -> Result<(), i32> {
        let comp = self.plain_text_component(text);
        let ctx = self.0;
        let text_ptr = comp.as_ptr();
        let text_len = comp.len();
        let ov = u32::from(overlay);
        let rc = abi_call!(
            FN_PLAYER_SEND,
            wasm_player_send,
            (
                ctx: u64,
                player: u64,
                text_ptr: *const u8,
                text_len: usize,
                ov: u32
            )
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn player_location(self, player: u64) -> Result<CalciteLocation, i32> {
        let ctx = self.0;
        let mut raw = [0_u8; 40];
        let out_ptr = raw.as_mut_ptr();
        let out_cap = raw.len();
        let rc = abi_call!(
            FN_PLAYER_LOCATION,
            wasm_player_location,
            (ctx: u64, player: u64, out_ptr: *mut u8, out_cap: usize)
        );
        if rc < 0 {
            return Err(rc);
        }
        CalciteLocation::from_bytes(&raw).ok_or(STATUS_BAD_LAYOUT)
    }

    pub fn player_teleport(self, player: u64, to: CalciteLocation) -> Result<(), i32> {
        let ctx = self.0;
        let raw = to.to_bytes();
        let to_ptr = raw.as_ptr();
        let to_len = raw.len();
        let rc = abi_call!(
            FN_PLAYER_TELEPORT,
            wasm_player_teleport,
            (ctx: u64, player: u64, to_ptr: *const u8, to_len: usize)
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn player_game_mode(self, player: u64) -> Result<GameMode, i32> {
        let ctx = self.0;
        let mut mode = 0_u32;
        let out: *mut u32 = &raw mut mode;
        let rc = abi_call!(
            FN_PLAYER_GAME_MODE,
            wasm_player_game_mode,
            (ctx: u64, player: u64, out: *mut u32)
        );
        if rc < 0 {
            Err(rc)
        } else {
            Ok(from_calcite_gamemode(mode))
        }
    }

    pub fn player_set_game_mode(self, player: u64, gm: GameMode) -> Result<(), i32> {
        let ctx = self.0;
        let mode = to_calcite_gamemode(gm);
        let rc = abi_call!(
            FN_PLAYER_SET_GAME_MODE,
            wasm_player_set_game_mode,
            (ctx: u64, player: u64, mode: u32)
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn player_kick_text(self, player: u64, reason: &str) -> Result<(), i32> {
        let comp = self.plain_text_component(reason);
        let ctx = self.0;
        let reason_ptr = comp.as_ptr();
        let reason_len = comp.len();
        let rc = abi_call!(
            FN_PLAYER_KICK,
            wasm_player_kick,
            (ctx: u64, player: u64, reason_ptr: *const u8, reason_len: usize)
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn player_connection(self, player: u64) -> Result<u64, i32> {
        let ctx = self.0;
        let mut handle = 0_u64;
        let out: *mut u64 = &raw mut handle;
        let rc = abi_call!(
            FN_PLAYER_CONNECTION,
            wasm_player_connection,
            (ctx: u64, player: u64, out: *mut u64)
        );
        if rc < 0 { Err(rc) } else { Ok(handle) }
    }

    pub fn player_entity(self, player: u64) -> Result<u64, i32> {
        let ctx = self.0;
        let mut handle = 0_u64;
        let out: *mut u64 = &raw mut handle;
        let rc = abi_call!(
            FN_PLAYER_ENTITY,
            wasm_player_entity,
            (ctx: u64, player: u64, out: *mut u64)
        );
        if rc < 0 { Err(rc) } else { Ok(handle) }
    }

    #[must_use]
    pub fn player_op_level(self, uuid: Uuid) -> i32 {
        let ctx = self.0;
        let raw = CalciteUuid::from_uuid(uuid).to_bytes();
        let uuid_ptr = raw.as_ptr();
        let uuid_len = raw.len();
        let rc = abi_call!(
            FN_PLAYER_OP_LEVEL,
            wasm_player_op_level,
            (ctx: u64, uuid_ptr: *const u8, uuid_len: usize)
        );
        rc.max(0)
    }

    pub fn player_ban_create(
        self,
        uuid: Uuid,
        name: &str,
        expires: i64,
        reason: &str,
    ) -> Result<(), i32> {
        let ctx = self.0;
        let raw_uuid = CalciteUuid::from_uuid(uuid).to_bytes();
        let uuid_ptr = raw_uuid.as_ptr();
        let uuid_len = raw_uuid.len();
        let name_ptr = name.as_ptr();
        let name_len = name.len();
        let reason_ptr = reason.as_ptr();
        let reason_len = reason.len();
        let rc = abi_call!(
            FN_PLAYER_BAN_CREATE,
            wasm_player_ban_create,
            (
                ctx: u64,
                uuid_ptr: *const u8,
                uuid_len: usize,
                name_ptr: *const u8,
                name_len: usize,
                expires: i64,
                reason_ptr: *const u8,
                reason_len: usize
            )
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn entity_snapshot(self, entity: u64) -> Result<CalciteEntitySnapshot, i32> {
        let ctx = self.0;
        let mut raw = [0_u8; 96];
        let out_ptr = raw.as_mut_ptr();
        let out_cap = raw.len();
        let rc = abi_call!(
            FN_ENTITY_SNAPSHOT,
            wasm_entity_snapshot,
            (ctx: u64, entity: u64, out_ptr: *mut u8, out_cap: usize)
        );
        if rc < 0 {
            return Err(rc);
        }
        CalciteEntitySnapshot::from_bytes(&raw).ok_or(STATUS_BAD_LAYOUT)
    }

    pub fn entity_world(self, entity: u64) -> Result<u64, i32> {
        let ctx = self.0;
        let mut handle = 0_u64;
        let out: *mut u64 = &raw mut handle;
        let rc = abi_call!(
            FN_ENTITY_WORLD,
            wasm_entity_world,
            (ctx: u64, entity: u64, out: *mut u64)
        );
        if rc < 0 { Err(rc) } else { Ok(handle) }
    }

    pub fn event_subscribe(self, event: u32, priority: u32) -> Result<u64, i32> {
        let ctx = self.0;
        let mut handle = 0_u64;
        let out: *mut u64 = &raw mut handle;
        let rc = abi_call!(
            FN_EVENT_SUBSCRIBE,
            wasm_event_subscribe,
            (ctx: u64, event: u32, priority: u32, out: *mut u64)
        );
        if rc < 0 { Err(rc) } else { Ok(handle) }
    }

    pub fn event_cancel(self, cancelled: bool) -> Result<(), i32> {
        let ctx = self.0;
        let c = u32::from(cancelled);
        let rc = abi_call!(FN_EVENT_CANCEL, wasm_event_cancel, (ctx: u64, c: u32));
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn event_set_field(self, field: &str, value_nbt: &[u8]) -> Result<(), i32> {
        let ctx = self.0;
        let field_ptr = field.as_ptr();
        let field_len = field.len();
        let val_ptr = value_nbt.as_ptr();
        let val_len = value_nbt.len();
        let rc = abi_call!(
            FN_EVENT_SET_FIELD,
            wasm_event_set_field,
            (
                ctx: u64,
                field_ptr: *const u8,
                field_len: usize,
                val_ptr: *const u8,
                val_len: usize
            )
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn command_register(self, spec_nbt: &[u8]) -> Result<u64, i32> {
        let ctx = self.0;
        let spec_ptr = spec_nbt.as_ptr();
        let spec_len = spec_nbt.len();
        let mut handle = 0_u64;
        let out: *mut u64 = &raw mut handle;
        let rc = abi_call!(
            FN_COMMAND_REGISTER,
            wasm_command_register,
            (ctx: u64, spec_ptr: *const u8, spec_len: usize, out: *mut u64)
        );
        if rc < 0 { Err(rc) } else { Ok(handle) }
    }

    pub fn command_reply_text(self, text: &str, failure: bool) -> Result<(), i32> {
        let comp = self.plain_text_component(text);
        let ctx = self.0;
        let text_ptr = comp.as_ptr();
        let text_len = comp.len();
        let fail = u32::from(failure);
        let rc = abi_call!(
            FN_COMMAND_REPLY,
            wasm_command_reply,
            (ctx: u64, text_ptr: *const u8, text_len: usize, fail: u32)
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn command_run_console(self, line: &str) -> Result<(), i32> {
        let ctx = self.0;
        let line_ptr = line.as_ptr();
        let line_len = line.len();
        let rc = abi_call!(
            FN_COMMAND_RUN_CONSOLE,
            wasm_command_run_console,
            (ctx: u64, line_ptr: *const u8, line_len: usize)
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn permission_register(self, node: &str, granted_to: u32) -> Result<(), i32> {
        let ctx = self.0;
        let node_ptr = node.as_ptr();
        let node_len = node.len();
        let rc = abi_call!(
            FN_PERMISSION_REGISTER,
            wasm_permission_register,
            (ctx: u64, node_ptr: *const u8, node_len: usize, granted_to: u32)
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    #[must_use]
    pub fn permission_check(self, player: u64, node: &str) -> bool {
        let ctx = self.0;
        let node_ptr = node.as_ptr();
        let node_len = node.len();
        abi_call!(
            FN_PERMISSION_CHECK,
            wasm_permission_check,
            (ctx: u64, player: u64, node_ptr: *const u8, node_len: usize)
        ) == 1
    }

    pub fn packet_intercept(
        self,
        state: u32,
        direction: u32,
        packet: u32,
        priority: u32,
    ) -> Result<u64, i32> {
        let ctx = self.0;
        let mut handle = 0_u64;
        let out: *mut u64 = &raw mut handle;
        let rc = abi_call!(
            FN_PACKET_INTERCEPT,
            wasm_packet_intercept,
            (
                ctx: u64,
                state: u32,
                direction: u32,
                packet: u32,
                priority: u32,
                out: *mut u64
            )
        );
        if rc < 0 { Err(rc) } else { Ok(handle) }
    }

    pub fn packet_read(self, hint_len: usize) -> Result<Vec<u8>, i32> {
        let mut buf = Vec::new();
        self.packet_read_into(&mut buf, hint_len)?;
        Ok(buf)
    }

    /// Read the current intercepted packet payload into a reusable buffer without
    /// zero-initializing its capacity on every call.
    pub fn packet_read_into(self, buf: &mut Vec<u8>, hint_len: usize) -> Result<(), i32> {
        buf.clear();
        let target_cap = hint_len.max(256);
        if buf.capacity() < target_cap {
            buf.reserve(target_cap);
        }
        let cap = buf.capacity();
        let ctx = self.0;
        let out_ptr = buf.as_mut_ptr();
        let out_cap = cap;
        let rc = abi_call!(
            FN_PACKET_READ,
            wasm_packet_read,
            (ctx: u64, out_ptr: *mut u8, out_cap: usize)
        );
        if rc < 0 {
            return Err(rc);
        }
        let needed = rc as usize;
        if needed <= cap {
            // SAFETY: Calcite wrote `needed` initialized bytes into `out_ptr[..needed]`.
            unsafe {
                buf.set_len(needed);
            }
            return Ok(());
        }
        buf.reserve(needed);
        let out_ptr = buf.as_mut_ptr();
        let out_cap = buf.capacity();
        let rc2 = abi_call!(
            FN_TAKE_RESULT,
            wasm_take_result,
            (ctx: u64, out_ptr: *mut u8, out_cap: usize)
        );
        if rc2 < 0 {
            return Err(rc2);
        }
        let written = (rc2 as usize).min(out_cap);
        // SAFETY: Calcite wrote `written` initialized bytes into `out_ptr[..written]`.
        unsafe {
            buf.set_len(written);
        }
        Ok(())
    }

    pub fn packet_replace(self, data: &[u8]) -> Result<(), i32> {
        let ctx = self.0;
        let data_ptr = data.as_ptr();
        let data_len = data.len();
        let rc = abi_call!(
            FN_PACKET_REPLACE,
            wasm_packet_replace,
            (ctx: u64, data_ptr: *const u8, data_len: usize)
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn packet_cancel(self) -> Result<(), i32> {
        let ctx = self.0;
        let rc = abi_call!(FN_PACKET_CANCEL, wasm_packet_cancel, (ctx: u64));
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn packet_send(self, connection: u64, state: u32, packet: u32, data: &[u8]) -> Result<(), i32> {
        let ctx = self.0;
        let data_ptr = data.as_ptr();
        let data_len = data.len();
        let rc = abi_call!(
            FN_PACKET_SEND,
            wasm_packet_send,
            (
                ctx: u64,
                connection: u64,
                state: u32,
                packet: u32,
                data_ptr: *const u8,
                data_len: usize
            )
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn connection_player(self, connection: u64) -> Result<u64, i32> {
        let ctx = self.0;
        let mut handle = 0_u64;
        let out: *mut u64 = &raw mut handle;
        let rc = abi_call!(
            FN_CONNECTION_PLAYER,
            wasm_connection_player,
            (ctx: u64, connection: u64, out: *mut u64)
        );
        if rc < 0 { Err(rc) } else { Ok(handle) }
    }

    pub fn connection_info(self, connection: u64) -> Result<ConnectionInfo, i32> {
        let ctx = self.0;
        let raw = self.read_growing(512, |out_ptr, out_cap| {
            abi_call!(
                FN_CONNECTION_INFO,
                wasm_connection_info,
                (ctx: u64, connection: u64, out_ptr: *mut u8, out_cap: usize)
            )
        })?;
        nbt::parse_connection_info(&raw).ok_or(STATUS_BAD_LAYOUT)
    }

    pub fn connection_disconnect_text(self, connection: u64, reason: &str) -> Result<(), i32> {
        let comp = self.plain_text_component(reason);
        let ctx = self.0;
        let reason_ptr = comp.as_ptr();
        let reason_len = comp.len();
        let rc = abi_call!(
            FN_CONNECTION_DISCONNECT,
            wasm_connection_disconnect,
            (
                ctx: u64,
                connection: u64,
                reason_ptr: *const u8,
                reason_len: usize
            )
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn data_folder_read(self, path: &str) -> Result<Vec<u8>, i32> {
        let ctx = self.0;
        let path_ptr = path.as_ptr();
        let path_len = path.len();
        self.read_growing(4096, |out_ptr, out_cap| {
            abi_call!(
                FN_DATA_FOLDER_READ,
                wasm_data_folder_read,
                (
                    ctx: u64,
                    path_ptr: *const u8,
                    path_len: usize,
                    out_ptr: *mut u8,
                    out_cap: usize
                )
            )
        })
    }

    pub fn data_folder_write(self, path: &str, data: &[u8]) -> Result<(), i32> {
        let ctx = self.0;
        let path_ptr = path.as_ptr();
        let path_len = path.len();
        let data_ptr = data.as_ptr();
        let data_len = data.len();
        let rc = abi_call!(
            FN_DATA_FOLDER_WRITE,
            wasm_data_folder_write,
            (
                ctx: u64,
                path_ptr: *const u8,
                path_len: usize,
                data_ptr: *const u8,
                data_len: usize
            )
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub fn data_folder_append(self, path: &str, data: &[u8]) -> Result<(), i32> {
        let ctx = self.0;
        let path_ptr = path.as_ptr();
        let path_len = path.len();
        let data_ptr = data.as_ptr();
        let data_len = data.len();
        let rc = abi_call!(
            FN_DATA_FOLDER_APPEND,
            wasm_data_folder_append,
            (
                ctx: u64,
                path_ptr: *const u8,
                path_len: usize,
                data_ptr: *const u8,
                data_len: usize
            )
        );
        if rc < 0 { Err(rc) } else { Ok(()) }
    }
}

// ============================================================================
// Zero-Import `getrandom` v0.4 Custom Backend (`wasm32-unknown-unknown`)
// ============================================================================

/// Zero-import PRNG backend for `getrandom` 0.4 (`getrandom_backend = "custom"`) on
/// `wasm32-unknown-unknown`.
///
/// `pumpkin-util` and `pumpkin-protocol` inherit `uuid/v4` from upstream `Pumpkin`, which
/// requires a `getrandom` backend on `wasm32-unknown-unknown`. Calcite's sandboxed WASM
/// host strictly permits imports ONLY from `"calcite_v1"` (no WASI, no JS/wasm-bindgen),
/// so we satisfy `getrandom`'s `__getrandom_v03_custom` hook purely in-module using a
/// SplitMix64 generator seeded from the host-synchronized clock and a monotonic counter.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[allow(clippy::missing_safety_doc, clippy::unnecessary_wraps)]
#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v03_custom(
    dest: *mut u8,
    len: usize,
) -> Result<(), getrandom::Error> {
    use core::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);

    if len == 0 {
        return Ok(());
    }

    let mut state = COUNTER
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (grimac_core::latency::now_nanos() as u64)
        ^ u64::from(dest.addr() as u32);

    let mut offset = 0_usize;
    while offset < len {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;

        let bytes = z.to_le_bytes();
        let take = (len - offset).min(bytes.len());
        // SAFETY: `getrandom` guarantees `dest` is valid for writes of `len` bytes
        // (`offset + take <= len`), and `bytes` is a non-overlapping stack array.
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), dest.add(offset), take);
        }
        offset += take;
    }

    Ok(())
}
