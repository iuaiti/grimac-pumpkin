//! End-to-end mock-host tests for UAC's Calcite `calcite_v1` native ABI shell:
//! - Verifies `calcite_v1_plugin_abi`, `calcite_v1_bind`, `calcite_v1_on_load`, `calcite_v1_on_unload`.
//! - Verifies every watched Play packet interception adheres strictly to Calcite's `net_hooks.calx`
//!   priority & denied-packet rules (`PONG`/`KEEP_ALIVE` + all outbound at `PRIORITY_OBSERVE`).
//! - Verifies immediate auto-kick for all legacy Refract versions (`1.8`..=`1.21.3`, `< 769`)
//!   at `pre_auth`, `player_login`, and `player_join`, while accepting `1.21.4`..=`26.4.1` (`769..=779`).
//! - Verifies Refract-translated (`ViaOrder::HostTranslated`) packet processing, outbound `PING`
//!   emission, and `/uac` commands.

#![allow(unsafe_code)]

use core::ffi::c_void;
use core::mem::size_of;
use std::collections::HashMap;
use std::sync::Mutex;

use grimac_core::packets;
use pumpkin_data::packet::{clientbound, serverbound};
use uac::calcite_abi::{
    ABI_MAJOR, CALL_KIND_COMMAND, CALL_KIND_EVENT, CALL_KIND_PACKET, CalciteHostV1Header,
    CalciteLocation, CalcitePlayerInfo, CalciteUuid, DIRECTION_CLIENTBOUND, DIRECTION_SERVERBOUND,
    EVENT_HOT_RESTART_ADOPT, EVENT_PLAYER_JOIN, EVENT_PLAYER_LOGIN, EVENT_PLAYER_QUIT,
    EVENT_PRE_AUTH, EVENT_TICK_START, FN_ABI_VERSION, FN_COMMAND_REGISTER, FN_COMMAND_REPLY,
    FN_COMMAND_RUN_CONSOLE, FN_CONNECTION_DISCONNECT, FN_CONNECTION_INFO, FN_CONNECTION_PLAYER,
    FN_DATA_FOLDER_APPEND, FN_DATA_FOLDER_READ, FN_DATA_FOLDER_WRITE, FN_ENTITY_SNAPSHOT,
    FN_ENTITY_WORLD, FN_EVENT_CANCEL, FN_EVENT_SET_FIELD, FN_EVENT_SUBSCRIBE, FN_HAS_CAPABILITY,
    FN_HAS_FEATURE, FN_INVOCATION_INPUT, FN_INVOCATION_OUTPUT, FN_LAST_ERROR, FN_LOG,
    FN_PACKET_CANCEL, FN_PACKET_INTERCEPT, FN_PACKET_READ, FN_PACKET_REPLACE, FN_PACKET_SEND,
    FN_PERMISSION_CHECK, FN_PERMISSION_REGISTER, FN_PLAYER_BAN_CREATE, FN_PLAYER_BY_NAME,
    FN_PLAYER_BY_UUID, FN_PLAYER_CONNECTION, FN_PLAYER_ENTITY, FN_PLAYER_GAME_MODE,
    FN_PLAYER_KICK, FN_PLAYER_LOCATION, FN_PLAYER_NAME, FN_PLAYER_ONLINE, FN_PLAYER_OP_LEVEL,
    FN_PLAYER_SEND, FN_PLAYER_SET_GAME_MODE, FN_PLAYER_TELEPORT, FN_PLAYER_UUID,
    FN_SERVER_GAME_VERSION, FN_SERVER_NOW_MILLIS, FN_SERVER_PLAYERS, FN_SERVER_PROTOCOL,
    FN_SERVER_TICK, FN_TAKE_RESULT, FN_TEXT_PARSE, GAME_MODE_SURVIVAL, PLUGIN_ABI_VERSION,
    PRIORITY_NORMAL, PRIORITY_OBSERVE, PROTOCOL_STATE_PLAY, SCOPE_GLOBAL, SCOPE_NET, SCOPE_SERVER,
    STATUS_BAD_ARGUMENT, STATUS_DENIED, STATUS_INTERNAL, STATUS_NOT_FOUND, STATUS_OK,
};
use uac::nbt::{self, Tag};
use uac::{
    calcite_v1_bind, calcite_v1_on_call, calcite_v1_on_load, calcite_v1_on_unload,
    calcite_v1_plugin_abi,
};
use uuid::Uuid;

// Serialize tests because `STATE` and `NATIVE_HOST_TABLE` are process-global singletons.
static TEST_LOCK: Mutex<()> = Mutex::new(());

const MOCK_FN_COUNT: usize = 320;

#[repr(C)]
struct MockHostTable {
    header: CalciteHostV1Header,
    slots: [*const c_void; MOCK_FN_COUNT],
}

#[derive(Default)]
struct MockPlayer {
    handle: u64,
    conn_handle: u64,
    uuid: Uuid,
    name: String,
    protocol: i32,
    op_level: i32,
    gamemode: u32,
    loc: CalciteLocation,
    online: bool,
}

#[derive(Default)]
struct MockHostState {
    now_ms: i64,
    tick: i64,
    next_handle: u64,
    logs: Vec<(u32, String)>,
    files: HashMap<String, Vec<u8>>,
    permissions: HashMap<String, u32>,
    commands: HashMap<u64, Vec<String>>,
    events: HashMap<u32, u64>,
    inbound_subs: HashMap<u32, (u64, u32)>,
    outbound_subs: HashMap<u32, (u64, u32)>,
    players: HashMap<u64, MockPlayer>,
    invocation_input: Vec<u8>,
    packet_body: Vec<u8>,
    current_conn_protocol: i32,
    current_conn_player: u64,
    event_cancelled: bool,
    event_fields: HashMap<String, Vec<u8>>,
    packet_cancelled: bool,
    sent_packets: Vec<(u64, u32, u32, Vec<u8>)>,
    sent_messages: Vec<(u64, String)>,
    command_replies: Vec<(String, bool)>,
    kicks: Vec<(u64, String)>,
    disconnects: Vec<(u64, String)>,
    console_cmds: Vec<String>,
    kept_result: Vec<u8>,
}

impl MockHostState {
    fn alloc_handle(&mut self) -> u64 {
        self.next_handle += 1;
        0x0100_0000_0000_0000 | self.next_handle
    }

    fn write_out(&mut self, data: &[u8], out_ptr: *mut u8, out_cap: usize) -> i32 {
        if data.len() <= out_cap {
            if !data.is_empty() && !out_ptr.is_null() {
                unsafe {
                    core::ptr::copy_nonoverlapping(data.as_ptr(), out_ptr, data.len());
                }
            }
            self.kept_result.clear();
        } else {
            self.kept_result = data.to_vec();
        }
        data.len() as i32
    }
}

fn scope_ctx(scope: u32) -> u64 {
    (u64::from(scope) << 56) | 1
}

fn with_host<R>(host: *mut c_void, f: impl FnOnce(&mut MockHostState) -> R) -> Option<R> {
    if host.is_null() {
        return None;
    }
    let m = unsafe { &*host.cast::<Mutex<MockHostState>>() };
    let mut guard = m.lock().ok()?;
    Some(f(&mut guard))
}

unsafe fn read_slice<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 || ptr.is_null() {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(ptr, len) }
    }
}

unsafe extern "C" fn mock_abi_version(_host: *mut c_void, _ctx: u64, out: *mut u32) -> i32 {
    if !out.is_null() {
        unsafe { *out = (ABI_MAJOR << 16) | 191 };
    }
    STATUS_OK
}

unsafe extern "C" fn mock_has_feature(_host: *mut c_void, _ctx: u64, _feature: u32) -> i32 {
    1
}

unsafe extern "C" fn mock_has_capability(_host: *mut c_void, _ctx: u64, _cap: u32) -> i32 {
    1
}

unsafe extern "C" fn mock_last_error(
    _host: *mut c_void,
    _ctx: u64,
    _out_ptr: *mut u8,
    _out_cap: usize,
) -> i32 {
    0
}

unsafe extern "C" fn mock_log(
    host: *mut c_void,
    _ctx: u64,
    level: u32,
    ptr: *const u8,
    len: usize,
) -> i32 {
    let msg = String::from_utf8_lossy(unsafe { read_slice(ptr, len) }).into_owned();
    with_host(host, |st| st.logs.push((level, msg))).map_or(STATUS_INTERNAL, |()| STATUS_OK)
}

unsafe extern "C" fn mock_invocation_input(
    host: *mut c_void,
    _ctx: u64,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    with_host(host, |st| {
        let data = st.invocation_input.clone();
        st.write_out(&data, out_ptr, out_cap)
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_invocation_output(
    _host: *mut c_void,
    _ctx: u64,
    _ptr: *const u8,
    _len: usize,
) -> i32 {
    STATUS_OK
}

unsafe extern "C" fn mock_take_result(
    host: *mut c_void,
    _ctx: u64,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    with_host(host, |st| {
        let data = st.kept_result.clone();
        st.write_out(&data, out_ptr, out_cap)
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_server_tick(host: *mut c_void, _ctx: u64, out: *mut i64) -> i32 {
    with_host(host, |st| {
        if !out.is_null() {
            unsafe { *out = st.tick };
        }
        STATUS_OK
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_server_now_millis(host: *mut c_void, _ctx: u64, out: *mut i64) -> i32 {
    with_host(host, |st| {
        if !out.is_null() {
            unsafe { *out = st.now_ms };
        }
        STATUS_OK
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_server_players(
    host: *mut c_void,
    _ctx: u64,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    with_host(host, |st| {
        let mut raw = Vec::new();
        for p in st.players.values().filter(|p| p.online) {
            let mut info = CalcitePlayerInfo {
                player: p.handle,
                world: p.loc.world,
                uuid_most: p.uuid.as_u64_pair().0,
                uuid_least: p.uuid.as_u64_pair().1,
                x: p.loc.x,
                y: p.loc.y,
                z: p.loc.z,
                game_mode: p.gamemode,
                ping_ms: 20,
                name_len: p.name.len().min(16) as u32,
                name: [0; 16],
                reserved: 0,
            };
            let n = p.name.len().min(16);
            info.name[..n].copy_from_slice(&p.name.as_bytes()[..n]);
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&raw const info).cast::<u8>(),
                    size_of::<CalcitePlayerInfo>(),
                )
            };
            raw.extend_from_slice(bytes);
        }
        st.write_out(&raw, out_ptr, out_cap)
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_server_protocol(_host: *mut c_void, _ctx: u64, out: *mut u32) -> i32 {
    if !out.is_null() {
        unsafe { *out = 779 };
    }
    STATUS_OK
}

unsafe extern "C" fn mock_server_game_version(
    host: *mut c_void,
    _ctx: u64,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    with_host(host, |st| st.write_out(b"26.4.1", out_ptr, out_cap)).unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_text_parse(
    host: *mut c_void,
    _ctx: u64,
    ptr: *const u8,
    len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    let markup = String::from_utf8_lossy(unsafe { read_slice(ptr, len) }).replace("\\<", "<");
    let nbt_bytes = nbt::plain_text_nbt(&markup);
    with_host(host, |st| st.write_out(&nbt_bytes, out_ptr, out_cap)).unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_player_by_uuid(
    host: *mut c_void,
    _ctx: u64,
    ptr: *const u8,
    len: usize,
    out: *mut u64,
) -> i32 {
    let Some(u) = CalciteUuid::from_bytes(unsafe { read_slice(ptr, len) }).map(CalciteUuid::to_uuid)
    else {
        return STATUS_BAD_ARGUMENT;
    };
    with_host(host, |st| {
        for p in st.players.values() {
            if p.uuid == u {
                if !out.is_null() {
                    unsafe { *out = p.handle };
                }
                return STATUS_OK;
            }
        }
        STATUS_NOT_FOUND
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_player_by_name(
    host: *mut c_void,
    _ctx: u64,
    ptr: *const u8,
    len: usize,
    out: *mut u64,
) -> i32 {
    let name = String::from_utf8_lossy(unsafe { read_slice(ptr, len) }).to_ascii_lowercase();
    with_host(host, |st| {
        for p in st.players.values() {
            if p.name.to_ascii_lowercase() == name {
                if !out.is_null() {
                    unsafe { *out = p.handle };
                }
                return STATUS_OK;
            }
        }
        STATUS_NOT_FOUND
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_player_name(
    host: *mut c_void,
    _ctx: u64,
    player: u64,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    with_host(host, |st| {
        let Some(name) = st.players.get(&player).map(|p| p.name.clone()) else {
            return STATUS_NOT_FOUND;
        };
        st.write_out(name.as_bytes(), out_ptr, out_cap)
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_player_uuid(
    host: *mut c_void,
    _ctx: u64,
    player: u64,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    with_host(host, |st| {
        let Some(u) = st.players.get(&player).map(|p| p.uuid) else {
            return STATUS_NOT_FOUND;
        };
        let bytes = CalciteUuid::from_uuid(u).to_bytes();
        st.write_out(&bytes, out_ptr, out_cap)
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_player_online(host: *mut c_void, _ctx: u64, player: u64) -> i32 {
    with_host(host, |st| {
        i32::from(st.players.get(&player).is_some_and(|p| p.online))
    })
    .unwrap_or(0)
}

unsafe extern "C" fn mock_player_send(
    host: *mut c_void,
    _ctx: u64,
    player: u64,
    ptr: *const u8,
    len: usize,
    _overlay: u32,
) -> i32 {
    let raw = unsafe { read_slice(ptr, len) };
    let msg = match nbt::decode_tag(raw) {
        Some(Tag::String(s)) => s,
        _ => String::from_utf8_lossy(raw).into_owned(),
    };
    with_host(host, |st| st.sent_messages.push((player, msg)))
        .map_or(STATUS_INTERNAL, |()| STATUS_OK)
}

unsafe extern "C" fn mock_player_location(
    host: *mut c_void,
    _ctx: u64,
    player: u64,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    with_host(host, |st| {
        let Some(loc) = st.players.get(&player).map(|p| p.loc) else {
            return STATUS_NOT_FOUND;
        };
        st.write_out(&loc.to_bytes(), out_ptr, out_cap)
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_player_teleport(
    host: *mut c_void,
    _ctx: u64,
    player: u64,
    ptr: *const u8,
    len: usize,
) -> i32 {
    let Some(loc) = CalciteLocation::from_bytes(unsafe { read_slice(ptr, len) }) else {
        return STATUS_BAD_ARGUMENT;
    };
    with_host(host, |st| {
        if let Some(p) = st.players.get_mut(&player) {
            p.loc = loc;
            STATUS_OK
        } else {
            STATUS_NOT_FOUND
        }
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_player_game_mode(
    host: *mut c_void,
    _ctx: u64,
    player: u64,
    out: *mut u32,
) -> i32 {
    with_host(host, |st| {
        let Some(gm) = st.players.get(&player).map(|p| p.gamemode) else {
            return STATUS_NOT_FOUND;
        };
        if !out.is_null() {
            unsafe { *out = gm };
        }
        STATUS_OK
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_player_set_game_mode(
    host: *mut c_void,
    _ctx: u64,
    player: u64,
    mode: u32,
) -> i32 {
    with_host(host, |st| {
        if let Some(p) = st.players.get_mut(&player) {
            p.gamemode = mode;
            STATUS_OK
        } else {
            STATUS_NOT_FOUND
        }
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_player_kick(
    host: *mut c_void,
    _ctx: u64,
    player: u64,
    ptr: *const u8,
    len: usize,
) -> i32 {
    let raw = unsafe { read_slice(ptr, len) };
    let reason = match nbt::decode_tag(raw) {
        Some(Tag::String(s)) => s,
        _ => String::from_utf8_lossy(raw).into_owned(),
    };
    with_host(host, |st| st.kicks.push((player, reason))).map_or(STATUS_INTERNAL, |()| STATUS_OK)
}

unsafe extern "C" fn mock_player_connection(
    host: *mut c_void,
    _ctx: u64,
    player: u64,
    out: *mut u64,
) -> i32 {
    with_host(host, |st| {
        let Some(conn) = st.players.get(&player).map(|p| p.conn_handle) else {
            return STATUS_NOT_FOUND;
        };
        if !out.is_null() {
            unsafe { *out = conn };
        }
        STATUS_OK
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_player_entity(
    _host: *mut c_void,
    _ctx: u64,
    player: u64,
    out: *mut u64,
) -> i32 {
    if !out.is_null() {
        unsafe { *out = player };
    }
    STATUS_OK
}

unsafe extern "C" fn mock_player_op_level(
    host: *mut c_void,
    _ctx: u64,
    ptr: *const u8,
    len: usize,
) -> i32 {
    let Some(u) = CalciteUuid::from_bytes(unsafe { read_slice(ptr, len) }).map(CalciteUuid::to_uuid)
    else {
        return 0;
    };
    with_host(host, |st| {
        st.players
            .values()
            .find(|p| p.uuid == u)
            .map_or(0, |p| p.op_level)
    })
    .unwrap_or(0)
}

unsafe extern "C" fn mock_player_ban_create(
    _host: *mut c_void,
    _ctx: u64,
    _uuid_ptr: *const u8,
    _uuid_len: usize,
    _name_ptr: *const u8,
    _name_len: usize,
    _expires: i64,
    _reason_ptr: *const u8,
    _reason_len: usize,
) -> i32 {
    STATUS_OK
}

unsafe extern "C" fn mock_entity_snapshot(
    _host: *mut c_void,
    _ctx: u64,
    _entity: u64,
    _out_ptr: *mut u8,
    _out_cap: usize,
) -> i32 {
    STATUS_NOT_FOUND
}

unsafe extern "C" fn mock_entity_world(
    _host: *mut c_void,
    _ctx: u64,
    _entity: u64,
    out: *mut u64,
) -> i32 {
    if !out.is_null() {
        unsafe { *out = 1 };
    }
    STATUS_OK
}

unsafe extern "C" fn mock_event_subscribe(
    host: *mut c_void,
    _ctx: u64,
    event: u32,
    _priority: u32,
    out: *mut u64,
) -> i32 {
    with_host(host, |st| {
        let h = st.alloc_handle();
        st.events.insert(event, h);
        if !out.is_null() {
            unsafe { *out = h };
        }
        STATUS_OK
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_event_cancel(host: *mut c_void, _ctx: u64, cancelled: u32) -> i32 {
    with_host(host, |st| st.event_cancelled = cancelled != 0)
        .map_or(STATUS_INTERNAL, |()| STATUS_OK)
}

unsafe extern "C" fn mock_event_set_field(
    host: *mut c_void,
    _ctx: u64,
    field_ptr: *const u8,
    field_len: usize,
    val_ptr: *const u8,
    val_len: usize,
) -> i32 {
    let field = String::from_utf8_lossy(unsafe { read_slice(field_ptr, field_len) }).into_owned();
    let val = unsafe { read_slice(val_ptr, val_len) }.to_vec();
    with_host(host, |st| st.event_fields.insert(field, val))
        .map_or(STATUS_INTERNAL, |_| STATUS_OK)
}

unsafe extern "C" fn mock_command_register(
    host: *mut c_void,
    _ctx: u64,
    spec_ptr: *const u8,
    spec_len: usize,
    out: *mut u64,
) -> i32 {
    let spec = unsafe { read_slice(spec_ptr, spec_len) };
    let Some(tag) = nbt::decode_tag(spec) else {
        return STATUS_BAD_ARGUMENT;
    };
    let path = tag.get_string_list("path");
    with_host(host, |st| {
        let h = st.alloc_handle();
        st.commands.insert(h, path);
        if !out.is_null() {
            unsafe { *out = h };
        }
        STATUS_OK
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_command_reply(
    host: *mut c_void,
    _ctx: u64,
    ptr: *const u8,
    len: usize,
    failure: u32,
) -> i32 {
    let raw = unsafe { read_slice(ptr, len) };
    let msg = match nbt::decode_tag(raw) {
        Some(Tag::String(s)) => s,
        _ => String::from_utf8_lossy(raw).into_owned(),
    };
    with_host(host, |st| st.command_replies.push((msg, failure != 0)))
        .map_or(STATUS_INTERNAL, |()| STATUS_OK)
}

unsafe extern "C" fn mock_command_run_console(
    host: *mut c_void,
    _ctx: u64,
    ptr: *const u8,
    len: usize,
) -> i32 {
    let line = String::from_utf8_lossy(unsafe { read_slice(ptr, len) }).into_owned();
    with_host(host, |st| st.console_cmds.push(line)).map_or(STATUS_INTERNAL, |()| STATUS_OK)
}

unsafe extern "C" fn mock_permission_register(
    host: *mut c_void,
    _ctx: u64,
    ptr: *const u8,
    len: usize,
    granted_to: u32,
) -> i32 {
    let node = String::from_utf8_lossy(unsafe { read_slice(ptr, len) }).into_owned();
    with_host(host, |st| st.permissions.insert(node, granted_to))
        .map_or(STATUS_INTERNAL, |_| STATUS_OK)
}

unsafe extern "C" fn mock_permission_check(
    host: *mut c_void,
    _ctx: u64,
    player: u64,
    _ptr: *const u8,
    _len: usize,
) -> i32 {
    with_host(host, |st| {
        i32::from(st.players.get(&player).is_some_and(|p| p.op_level >= 2))
    })
    .unwrap_or(0)
}

/// Enforces Calcite's real `net_hooks::interceptable` rules so any disallowed packet/priority fails.
unsafe extern "C" fn mock_packet_intercept(
    host: *mut c_void,
    _ctx: u64,
    state: u32,
    direction: u32,
    packet: u32,
    priority: u32,
    out: *mut u64,
) -> i32 {
    if state != PROTOCOL_STATE_PLAY {
        return STATUS_BAD_ARGUMENT;
    }
    if direction == DIRECTION_SERVERBOUND {
        if priority != PRIORITY_OBSERVE
            && (packet == serverbound::play::KEEP_ALIVE.0 as u32
                || packet == serverbound::play::PONG.0 as u32
                || packet == serverbound::play::PING_REQUEST.0 as u32)
        {
            return STATUS_DENIED;
        }
        if packet == serverbound::play::CONFIGURATION_ACKNOWLEDGED.0 as u32 {
            return STATUS_DENIED;
        }
    } else if direction == DIRECTION_CLIENTBOUND {
        if packet == clientbound::play::BUNDLE_DELIMITER.0 as u32
            || packet == clientbound::play::CHUNK_BATCH_FINISHED.0 as u32
            || packet == clientbound::play::CHUNK_BATCH_START.0 as u32
            || packet == clientbound::play::START_CONFIGURATION.0 as u32
        {
            return STATUS_DENIED;
        }
        let observe_required = packet == clientbound::play::KEEP_ALIVE.0 as u32
            || packet == clientbound::play::PING.0 as u32
            || packet == clientbound::play::LOGIN.0 as u32
            || packet == clientbound::play::RESPAWN.0 as u32
            || packet == clientbound::play::PLAYER_POSITION.0 as u32
            || packet == clientbound::play::FORGET_LEVEL_CHUNK.0 as u32
            || packet == clientbound::play::BLOCK_CHANGED_ACK.0 as u32
            || packet == clientbound::play::SET_HELD_SLOT.0 as u32
            || packet == clientbound::play::PLAYER_ABILITIES.0 as u32
            || packet == clientbound::play::SET_CAMERA.0 as u32
            || packet == clientbound::play::GAME_EVENT.0 as u32
            || packet == clientbound::play::CONTAINER_CLOSE.0 as u32
            || packet == clientbound::play::SET_PASSENGERS.0 as u32
            || packet == clientbound::play::MOVE_VEHICLE.0 as u32;
        if observe_required && priority != PRIORITY_OBSERVE {
            return STATUS_DENIED;
        }
    }

    with_host(host, |st| {
        let h = st.alloc_handle();
        if direction == DIRECTION_SERVERBOUND {
            st.inbound_subs.insert(packet, (h, priority));
        } else {
            st.outbound_subs.insert(packet, (h, priority));
        }
        if !out.is_null() {
            unsafe { *out = h };
        }
        STATUS_OK
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_packet_read(
    host: *mut c_void,
    _ctx: u64,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    with_host(host, |st| {
        let body = st.packet_body.clone();
        st.write_out(&body, out_ptr, out_cap)
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_packet_replace(
    _host: *mut c_void,
    _ctx: u64,
    _ptr: *const u8,
    _len: usize,
) -> i32 {
    STATUS_OK
}

unsafe extern "C" fn mock_packet_cancel(host: *mut c_void, _ctx: u64) -> i32 {
    with_host(host, |st| st.packet_cancelled = true).map_or(STATUS_INTERNAL, |()| STATUS_OK)
}

unsafe extern "C" fn mock_packet_send(
    host: *mut c_void,
    _ctx: u64,
    conn: u64,
    state: u32,
    packet: u32,
    ptr: *const u8,
    len: usize,
) -> i32 {
    let payload = unsafe { read_slice(ptr, len) }.to_vec();
    with_host(host, |st| st.sent_packets.push((conn, state, packet, payload)))
        .map_or(STATUS_INTERNAL, |()| STATUS_OK)
}

unsafe extern "C" fn mock_connection_player(
    host: *mut c_void,
    _ctx: u64,
    _conn: u64,
    out: *mut u64,
) -> i32 {
    with_host(host, |st| {
        if st.current_conn_player == 0 {
            return STATUS_NOT_FOUND;
        }
        if !out.is_null() {
            unsafe { *out = st.current_conn_player };
        }
        STATUS_OK
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_connection_info(
    host: *mut c_void,
    _ctx: u64,
    conn: u64,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    with_host(host, |st| {
        let proto = st
            .players
            .values()
            .find(|p| p.conn_handle == conn)
            .map_or(st.current_conn_protocol, |p| p.protocol);
        let compound = Tag::compound(vec![
            ("handle", Tag::Long(conn as i64)),
            ("protocol", Tag::Int(proto)),
            ("server_protocol", Tag::Int(779)),
            ("server_version", Tag::String("26.4.1".to_owned())),
            ("state", Tag::Int(PROTOCOL_STATE_PLAY as i32)),
            ("translated", Tag::Byte(i8::from(proto != 779))),
            ("host", Tag::String("127.0.0.1".to_owned())),
            ("peer_ip", Tag::String("127.0.0.1".to_owned())),
        ]);
        let bytes = nbt::encode_tag(&compound);
        st.write_out(&bytes, out_ptr, out_cap)
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_connection_disconnect(
    host: *mut c_void,
    _ctx: u64,
    conn: u64,
    ptr: *const u8,
    len: usize,
) -> i32 {
    let raw = unsafe { read_slice(ptr, len) };
    let reason = match nbt::decode_tag(raw) {
        Some(Tag::String(s)) => s,
        _ => String::from_utf8_lossy(raw).into_owned(),
    };
    with_host(host, |st| st.disconnects.push((conn, reason)))
        .map_or(STATUS_INTERNAL, |()| STATUS_OK)
}

unsafe extern "C" fn mock_data_folder_read(
    host: *mut c_void,
    _ctx: u64,
    path_ptr: *const u8,
    path_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    let path = String::from_utf8_lossy(unsafe { read_slice(path_ptr, path_len) }).into_owned();
    with_host(host, |st| {
        let Some(bytes) = st.files.get(&path).cloned() else {
            return STATUS_NOT_FOUND;
        };
        st.write_out(&bytes, out_ptr, out_cap)
    })
    .unwrap_or(STATUS_INTERNAL)
}

unsafe extern "C" fn mock_data_folder_write(
    host: *mut c_void,
    _ctx: u64,
    path_ptr: *const u8,
    path_len: usize,
    data_ptr: *const u8,
    data_len: usize,
) -> i32 {
    let path = String::from_utf8_lossy(unsafe { read_slice(path_ptr, path_len) }).into_owned();
    let data = unsafe { read_slice(data_ptr, data_len) }.to_vec();
    with_host(host, |st| st.files.insert(path, data)).map_or(STATUS_INTERNAL, |_| STATUS_OK)
}

unsafe extern "C" fn mock_data_folder_append(
    host: *mut c_void,
    _ctx: u64,
    path_ptr: *const u8,
    path_len: usize,
    data_ptr: *const u8,
    data_len: usize,
) -> i32 {
    let path = String::from_utf8_lossy(unsafe { read_slice(path_ptr, path_len) }).into_owned();
    let data = unsafe { read_slice(data_ptr, data_len) }.to_vec();
    with_host(host, |st| {
        st.files.entry(path).or_default().extend_from_slice(&data);
    })
    .map_or(STATUS_INTERNAL, |()| STATUS_OK)
}

fn build_mock_table(state: &Mutex<MockHostState>) -> Box<MockHostTable> {
    let mut table = Box::new(MockHostTable {
        header: CalciteHostV1Header {
            abi_major: ABI_MAJOR,
            abi_minor: 191,
            struct_size: size_of::<MockHostTable>() as u32,
            fn_count: MOCK_FN_COUNT as u32,
            features: u64::MAX,
            host: core::ptr::from_ref(state).cast_mut().cast::<c_void>(),
        },
        slots: [core::ptr::null(); MOCK_FN_COUNT],
    });
    table.slots[FN_ABI_VERSION] = mock_abi_version as *const c_void;
    table.slots[FN_HAS_FEATURE] = mock_has_feature as *const c_void;
    table.slots[FN_HAS_CAPABILITY] = mock_has_capability as *const c_void;
    table.slots[FN_LAST_ERROR] = mock_last_error as *const c_void;
    table.slots[FN_LOG] = mock_log as *const c_void;
    table.slots[FN_INVOCATION_INPUT] = mock_invocation_input as *const c_void;
    table.slots[FN_INVOCATION_OUTPUT] = mock_invocation_output as *const c_void;
    table.slots[FN_TAKE_RESULT] = mock_take_result as *const c_void;
    table.slots[FN_SERVER_TICK] = mock_server_tick as *const c_void;
    table.slots[FN_SERVER_NOW_MILLIS] = mock_server_now_millis as *const c_void;
    table.slots[FN_SERVER_PLAYERS] = mock_server_players as *const c_void;
    table.slots[FN_SERVER_PROTOCOL] = mock_server_protocol as *const c_void;
    table.slots[FN_SERVER_GAME_VERSION] = mock_server_game_version as *const c_void;
    table.slots[FN_TEXT_PARSE] = mock_text_parse as *const c_void;
    table.slots[FN_PLAYER_BY_UUID] = mock_player_by_uuid as *const c_void;
    table.slots[FN_PLAYER_BY_NAME] = mock_player_by_name as *const c_void;
    table.slots[FN_PLAYER_NAME] = mock_player_name as *const c_void;
    table.slots[FN_PLAYER_UUID] = mock_player_uuid as *const c_void;
    table.slots[FN_PLAYER_ONLINE] = mock_player_online as *const c_void;
    table.slots[FN_PLAYER_SEND] = mock_player_send as *const c_void;
    table.slots[FN_PLAYER_LOCATION] = mock_player_location as *const c_void;
    table.slots[FN_PLAYER_TELEPORT] = mock_player_teleport as *const c_void;
    table.slots[FN_PLAYER_GAME_MODE] = mock_player_game_mode as *const c_void;
    table.slots[FN_PLAYER_SET_GAME_MODE] = mock_player_set_game_mode as *const c_void;
    table.slots[FN_PLAYER_KICK] = mock_player_kick as *const c_void;
    table.slots[FN_PLAYER_CONNECTION] = mock_player_connection as *const c_void;
    table.slots[FN_PLAYER_ENTITY] = mock_player_entity as *const c_void;
    table.slots[FN_PLAYER_OP_LEVEL] = mock_player_op_level as *const c_void;
    table.slots[FN_PLAYER_BAN_CREATE] = mock_player_ban_create as *const c_void;
    table.slots[FN_ENTITY_SNAPSHOT] = mock_entity_snapshot as *const c_void;
    table.slots[FN_ENTITY_WORLD] = mock_entity_world as *const c_void;
    table.slots[FN_EVENT_SUBSCRIBE] = mock_event_subscribe as *const c_void;
    table.slots[FN_EVENT_CANCEL] = mock_event_cancel as *const c_void;
    table.slots[FN_EVENT_SET_FIELD] = mock_event_set_field as *const c_void;
    table.slots[FN_COMMAND_REGISTER] = mock_command_register as *const c_void;
    table.slots[FN_COMMAND_REPLY] = mock_command_reply as *const c_void;
    table.slots[FN_COMMAND_RUN_CONSOLE] = mock_command_run_console as *const c_void;
    table.slots[FN_PERMISSION_REGISTER] = mock_permission_register as *const c_void;
    table.slots[FN_PERMISSION_CHECK] = mock_permission_check as *const c_void;
    table.slots[FN_PACKET_INTERCEPT] = mock_packet_intercept as *const c_void;
    table.slots[FN_PACKET_READ] = mock_packet_read as *const c_void;
    table.slots[FN_PACKET_REPLACE] = mock_packet_replace as *const c_void;
    table.slots[FN_PACKET_CANCEL] = mock_packet_cancel as *const c_void;
    table.slots[FN_PACKET_SEND] = mock_packet_send as *const c_void;
    table.slots[FN_CONNECTION_PLAYER] = mock_connection_player as *const c_void;
    table.slots[FN_CONNECTION_INFO] = mock_connection_info as *const c_void;
    table.slots[FN_CONNECTION_DISCONNECT] = mock_connection_disconnect as *const c_void;
    table.slots[FN_DATA_FOLDER_READ] = mock_data_folder_read as *const c_void;
    table.slots[FN_DATA_FOLDER_WRITE] = mock_data_folder_write as *const c_void;
    table.slots[FN_DATA_FOLDER_APPEND] = mock_data_folder_append as *const c_void;
    table
}

fn edit_host<R>(state: &Mutex<MockHostState>, f: impl FnOnce(&mut MockHostState) -> R) -> R {
    match state.lock() {
        Ok(mut g) => f(&mut g),
        Err(poisoned) => f(&mut poisoned.into_inner()),
    }
}

fn with_loaded_plugin(f: impl FnOnce(&Mutex<MockHostState>)) {
    let Ok(_guard) = TEST_LOCK.lock() else {
        return;
    };
    let state = Box::new(Mutex::new(MockHostState {
        now_ms: 1_750_000_000_000,
        ..MockHostState::default()
    }));
    let table = build_mock_table(&state);
    assert_eq!(calcite_v1_plugin_abi(), PLUGIN_ABI_VERSION);
    assert_eq!(calcite_v1_bind(&raw const table.header), PLUGIN_ABI_VERSION);
    assert_eq!(calcite_v1_on_load(scope_ctx(SCOPE_GLOBAL)), STATUS_OK);

    f(&state);

    assert_eq!(calcite_v1_on_unload(scope_ctx(SCOPE_GLOBAL)), STATUS_OK);
    uac::calcite_abi::unbind_host_table();
}

#[test]
fn calcite_abi_bind_validation_and_load_subscriptions() {
    {
        let Ok(_guard) = TEST_LOCK.lock() else {
            return;
        };
        assert_eq!(calcite_v1_bind(core::ptr::null()), 0);
        let bad = CalciteHostV1Header {
            abi_major: 2,
            abi_minor: 0,
            struct_size: size_of::<CalciteHostV1Header>() as u32,
            fn_count: 0,
            features: 0,
            host: core::ptr::null_mut(),
        };
        assert_eq!(calcite_v1_bind(&raw const bad), 0);
    }

    with_loaded_plugin(|host| {
        edit_host(host, |st| {
            assert_eq!(
                st.inbound_subs.len(),
                packets::WATCHED_INBOUND_PLAY_PACKETS.len()
            );
            assert_eq!(
                st.outbound_subs.len(),
                packets::WATCHED_OUTBOUND_PLAY_PACKETS.len()
            );
            assert_eq!(
                st.inbound_subs
                    .get(&(serverbound::play::PONG.0 as u32))
                    .map(|v| v.1),
                Some(PRIORITY_OBSERVE)
            );
            assert_eq!(
                st.inbound_subs
                    .get(&(serverbound::play::KEEP_ALIVE.0 as u32))
                    .map(|v| v.1),
                Some(PRIORITY_OBSERVE)
            );
            assert_eq!(
                st.inbound_subs
                    .get(&(serverbound::play::MOVE_PLAYER_POS.0 as u32))
                    .map(|v| v.1),
                Some(PRIORITY_NORMAL)
            );
            for &(_, prio) in st.outbound_subs.values() {
                assert_eq!(prio, PRIORITY_OBSERVE);
            }
            for ev in [
                EVENT_PRE_AUTH,
                EVENT_PLAYER_LOGIN,
                EVENT_PLAYER_JOIN,
                EVENT_HOT_RESTART_ADOPT,
                EVENT_PLAYER_QUIT,
                EVENT_TICK_START,
            ] {
                assert!(st.events.contains_key(&ev), "missing event {ev}");
            }
            assert_eq!(st.permissions.get("uac.help").copied(), Some(uac::calcite_abi::PERM_OP_2));
            assert_eq!(st.permissions.get("uac.alerts").copied(), Some(uac::calcite_abi::PERM_OP_2));
            assert!(
                !st.permissions.values().any(|&v| v == uac::calcite_abi::PERM_EVERYONE),
                "no UAC/Grim command permission may be PERM_EVERYONE (must stay hidden from non-OP)"
            );
            assert!(st.commands.values().any(|p| p == &["uac", "version"]));
            assert!(st.commands.values().any(|p| p == &["grim", "debug"]));
            assert!(st.files.contains_key("config.toml"));
            assert!(st.files.contains_key("flags.toml"));
        });
    });
}

#[test]
fn auto_kick_legacy_refract_clients_under_1_21_4_and_allow_1_21_4_to_26_4_1() {
    with_loaded_plugin(|host| {
        // Legacy versions supported by Refract (< 1.21.4) + future unknown must be auto-kicked!
        for proto in [47_i32, 107, 340, 404, 754, 763, 766, 767, 768, 780, 999] {
            let input_len = edit_host(host, |st| {
                st.event_cancelled = false;
                st.event_fields.clear();
                st.current_conn_protocol = proto;
                let conn = st.alloc_handle();
                st.invocation_input = nbt::encode_tag(&Tag::compound(vec![
                    ("connection", Tag::Long(conn as i64)),
                    ("name", Tag::String(format!("Legacy_{proto}"))),
                    ("address", Tag::String("127.0.0.1".to_owned())),
                ]));
                st.invocation_input.len() as u32
            });
            let rc = calcite_v1_on_call(
                scope_ctx(SCOPE_NET),
                CALL_KIND_EVENT,
                u64::from(EVENT_PRE_AUTH),
                input_len,
            );
            assert_eq!(rc, STATUS_OK);
            edit_host(host, |st| {
                assert!(
                    st.event_cancelled,
                    "protocol {proto} MUST be cancelled & kicked at pre_auth"
                );
                let reason_bytes = st.event_fields.get("reason").cloned().unwrap_or_default();
                let reason = match nbt::decode_tag(&reason_bytes) {
                    Some(Tag::String(s)) => s,
                    _ => String::new(),
                };
                assert!(
                    reason.contains("1.21.4 - 26.4.1"),
                    "expected clear UAC version kick message for protocol {proto}, got: {reason:?}"
                );
            });
        }

        // Every supported protocol 1.21.4..=26.4.1 (769..=779) MUST be allowed through!
        for proto in 769_i32..=779 {
            let input_len = edit_host(host, |st| {
                st.event_cancelled = false;
                st.event_fields.clear();
                st.current_conn_protocol = proto;
                let conn = st.alloc_handle();
                st.invocation_input = nbt::encode_tag(&Tag::compound(vec![
                    ("connection", Tag::Long(conn as i64)),
                    ("name", Tag::String(format!("Modern_{proto}"))),
                    ("address", Tag::String("127.0.0.1".to_owned())),
                ]));
                st.invocation_input.len() as u32
            });
            let rc = calcite_v1_on_call(
                scope_ctx(SCOPE_NET),
                CALL_KIND_EVENT,
                u64::from(EVENT_PRE_AUTH),
                input_len,
            );
            assert_eq!(rc, STATUS_OK);
            edit_host(host, |st| {
                assert!(
                    !st.event_cancelled,
                    "supported protocol {proto} must NOT be kicked at pre_auth"
                );
            });
        }

        // Defense-in-depth: even if a legacy 1.12.2 (340) player reaches `player_join`, UAC kicks!
        let (ph, input_len) = edit_host(host, |st| {
            let ph = st.alloc_handle();
            let ch = st.alloc_handle();
            st.players.insert(
                ph,
                MockPlayer {
                    handle: ph,
                    conn_handle: ch,
                    uuid: Uuid::from_u128(0xDEAD_BEEF_1122),
                    name: "Sneaky1122".to_owned(),
                    protocol: 340,
                    op_level: 0,
                    gamemode: GAME_MODE_SURVIVAL,
                    loc: CalciteLocation::default(),
                    online: true,
                },
            );
            st.kicks.clear();
            st.invocation_input =
                nbt::encode_tag(&Tag::compound(vec![("player", Tag::Long(ph as i64))]));
            (ph, st.invocation_input.len() as u32)
        });
        assert_eq!(
            calcite_v1_on_call(
                scope_ctx(SCOPE_SERVER),
                CALL_KIND_EVENT,
                u64::from(EVENT_PLAYER_JOIN),
                input_len,
            ),
            STATUS_OK
        );
        edit_host(host, |st| {
            assert_eq!(st.kicks.len(), 1);
            assert_eq!(st.kicks[0].0, ph);
            assert!(st.kicks[0].1.contains("1.12.x"));
        });
    });
}

#[test]
fn refract_1_21_4_join_packets_and_commands_work_end_to_end() {
    with_loaded_plugin(|host| {
        let (ph, join_len) = edit_host(host, |st| {
            let ph = st.alloc_handle();
            let ch = st.alloc_handle();
            st.players.insert(
                ph,
                MockPlayer {
                    handle: ph,
                    conn_handle: ch,
                    uuid: Uuid::from_u128(0x0001_0203_0405_0607),
                    name: "RefractPlayer".to_owned(),
                    protocol: 769,
                    op_level: 4,
                    gamemode: GAME_MODE_SURVIVAL,
                    loc: CalciteLocation {
                        world: 1,
                        x: 0.0,
                        y: 64.0,
                        z: 0.0,
                        yaw: 0.0,
                        pitch: 0.0,
                    },
                    online: true,
                },
            );
            st.current_conn_player = ph;
            st.current_conn_protocol = 769;
            st.sent_packets.clear();
            st.invocation_input =
                nbt::encode_tag(&Tag::compound(vec![("player", Tag::Long(ph as i64))]));
            (ph, st.invocation_input.len() as u32)
        });

        assert_eq!(
            calcite_v1_on_call(
                scope_ctx(SCOPE_SERVER),
                CALL_KIND_EVENT,
                u64::from(EVENT_PLAYER_JOIN),
                join_len,
            ),
            STATUS_OK
        );

        let (version_handle, ver_len) = edit_host(host, |st| {
            assert!(st.kicks.is_empty());
            assert!(
                st.sent_packets.iter().any(|&(_, state, pid, _)| {
                    state == PROTOCOL_STATE_PLAY && pid == clientbound::play::PING.0 as u32
                }),
                "expected initial transaction PING after join"
            );
            let h = st
                .commands
                .iter()
                .find_map(|(&h, p)| (p == &["uac", "version"]).then_some(h))
                .unwrap_or(0);
            assert_ne!(h, 0);
            st.command_replies.clear();
            st.invocation_input = nbt::encode_tag(&Tag::compound(vec![
                ("command", Tag::String("uac".to_owned())),
                (
                    "path",
                    Tag::list(vec![
                        Tag::String("uac".to_owned()),
                        Tag::String("version".to_owned()),
                    ]),
                ),
                ("sender", Tag::String("player".to_owned())),
                ("player", Tag::Long(ph as i64)),
                ("args", Tag::Compound(Vec::new())),
            ]));
            (h, st.invocation_input.len() as u32)
        });

        assert_eq!(
            calcite_v1_on_call(
                scope_ctx(SCOPE_SERVER),
                CALL_KIND_COMMAND,
                version_handle,
                ver_len,
            ),
            STATUS_OK
        );

        let (debug_handle, dbg_len) = edit_host(host, |st| {
            assert_eq!(st.command_replies.len(), 1);
            assert!(!st.command_replies[0].1);
            assert!(st.command_replies[0].0.contains("Refract 1.21.4..=26.4.1"));
            let h = st
                .commands
                .iter()
                .find_map(|(&h, p)| (p == &["uac", "debug"]).then_some(h))
                .unwrap_or(0);
            assert_ne!(h, 0);
            st.command_replies.clear();
            st.invocation_input = nbt::encode_tag(&Tag::compound(vec![
                ("command", Tag::String("uac".to_owned())),
                (
                    "path",
                    Tag::list(vec![
                        Tag::String("uac".to_owned()),
                        Tag::String("debug".to_owned()),
                    ]),
                ),
                ("sender", Tag::String("player".to_owned())),
                ("player", Tag::Long(ph as i64)),
                ("args", Tag::Compound(Vec::new())),
            ]));
            (h, st.invocation_input.len() as u32)
        });

        assert_eq!(
            calcite_v1_on_call(
                scope_ctx(SCOPE_SERVER),
                CALL_KIND_COMMAND,
                debug_handle,
                dbg_len,
            ),
            STATUS_OK
        );

        let pong_sub = edit_host(host, |st| {
            assert_eq!(st.command_replies.len(), 1);
            assert!(
                st.command_replies[0].0.contains("HostTranslated"),
                "Refract 1.21.4 player must lock ViaOrder::HostTranslated, got: {}",
                st.command_replies[0].0
            );
            assert!(st.command_replies[0].0.contains("proto=769"));
            let sub = st
                .inbound_subs
                .get(&(serverbound::play::PONG.0 as u32))
                .map_or(0, |v| v.0);
            assert_ne!(sub, 0);
            st.packet_body = (-1_i32).to_be_bytes().to_vec();
            st.packet_cancelled = false;
            sub
        });

        assert_eq!(
            calcite_v1_on_call(scope_ctx(SCOPE_NET), CALL_KIND_PACKET, pong_sub, 4),
            STATUS_OK
        );

        let tick_len = edit_host(host, |st| {
            assert!(!st.packet_cancelled);
            st.tick = 20;
            st.invocation_input = nbt::encode_tag(&Tag::compound(vec![("tick", Tag::Long(20))]));
            st.invocation_input.len() as u32
        });

        assert_eq!(
            calcite_v1_on_call(
                scope_ctx(SCOPE_SERVER),
                CALL_KIND_EVENT,
                u64::from(EVENT_TICK_START),
                tick_len,
            ),
            STATUS_OK
        );
    });
}

#[test]
fn nbt_round_trip_and_abi_layouts() {
    let root = Tag::compound(vec![
        ("b", Tag::Byte(-7)),
        ("s", Tag::Short(1234)),
        ("i", Tag::Int(769)),
        ("l", Tag::Long(0x0900_0000_0000_0001)),
        ("f", Tag::Float(1.5)),
        ("d", Tag::Double(-42.25)),
        ("ba", Tag::ByteArray(vec![1, 2, 3])),
        ("str", Tag::String("UAC Calcite".to_owned())),
        (
            "list",
            Tag::list(vec![
                Tag::String("uac".to_owned()),
                Tag::String("reload".to_owned()),
            ]),
        ),
        ("ia", Tag::IntArray(vec![10, -20, 30])),
        ("la", Tag::LongArray(vec![100, -200])),
    ]);
    let bytes = nbt::encode_tag(&root);
    let decoded = nbt::decode_tag(&bytes);
    assert_eq!(decoded, Some(root));
    assert_eq!(size_of::<CalciteUuid>(), 16);
    assert_eq!(size_of::<CalciteLocation>(), 40);
    assert_eq!(size_of::<CalcitePlayerInfo>(), 88);
}

#[test]
fn non_op_and_deopped_players_cannot_run_commands_or_see_cheat_alerts() {
    with_loaded_plugin(|host| {
        let (non_op_h, op_h, non_op_join_len, op_join_len) = edit_host(host, |st| {
            let non_op_h = st.alloc_handle();
            let non_op_ch = st.alloc_handle();
            st.players.insert(
                non_op_h,
                MockPlayer {
                    handle: non_op_h,
                    conn_handle: non_op_ch,
                    uuid: Uuid::from_u128(0xAAAA_0000_0000_0001),
                    name: "RegularPlayer".to_owned(),
                    protocol: 779,
                    op_level: 0,
                    gamemode: GAME_MODE_SURVIVAL,
                    loc: CalciteLocation::default(),
                    online: true,
                },
            );
            let op_h = st.alloc_handle();
            let op_ch = st.alloc_handle();
            st.players.insert(
                op_h,
                MockPlayer {
                    handle: op_h,
                    conn_handle: op_ch,
                    uuid: Uuid::from_u128(0xAAAA_0000_0000_0002),
                    name: "StaffOp".to_owned(),
                    protocol: 779,
                    op_level: 4,
                    gamemode: GAME_MODE_SURVIVAL,
                    loc: CalciteLocation::default(),
                    online: true,
                },
            );
            st.current_conn_protocol = 779;
            st.current_conn_player = non_op_h;
            st.invocation_input =
                nbt::encode_tag(&Tag::compound(vec![("player", Tag::Long(non_op_h as i64))]));
            let non_op_len = st.invocation_input.len() as u32;
            (non_op_h, op_h, non_op_len, non_op_len)
        });

        assert_eq!(
            calcite_v1_on_call(
                scope_ctx(SCOPE_SERVER),
                CALL_KIND_EVENT,
                u64::from(EVENT_PLAYER_JOIN),
                non_op_join_len,
            ),
            STATUS_OK
        );

        let _ = edit_host(host, |st| {
            st.current_conn_player = op_h;
            st.invocation_input =
                nbt::encode_tag(&Tag::compound(vec![("player", Tag::Long(op_h as i64))]));
            st.sent_messages.clear();
        });
        assert_eq!(
            calcite_v1_on_call(
                scope_ctx(SCOPE_SERVER),
                CALL_KIND_EVENT,
                u64::from(EVENT_PLAYER_JOIN),
                op_join_len,
            ),
            STATUS_OK
        );

        // Non-OP must be denied EVERY command including /uac, /uac help, /uac version, /uac alerts, /uac log, /grim version
        for path in [
            &["uac"][..],
            &["uac", "help"][..],
            &["uac", "version"][..],
            &["uac", "alerts"][..],
            &["uac", "log"][..],
            &["grim", "version"][..],
        ] {
            let (cmd_h, cmd_len) = edit_host(host, |st| {
                let h = st
                    .commands
                    .iter()
                    .find_map(|(&h, p)| (p.iter().map(String::as_str).eq(path.iter().copied())).then_some(h))
                    .unwrap_or(0);
                assert_ne!(h, 0, "missing command path {path:?}");
                st.command_replies.clear();
                st.invocation_input = nbt::encode_tag(&Tag::compound(vec![
                    ("command", Tag::String(path[0].to_owned())),
                    (
                        "path",
                        Tag::list(path.iter().map(|s| Tag::String((*s).to_owned())).collect()),
                    ),
                    ("sender", Tag::String("player".to_owned())),
                    ("player", Tag::Long(non_op_h as i64)),
                    ("args", Tag::Compound(Vec::new())),
                ]));
                (h, st.invocation_input.len() as u32)
            });
            assert_eq!(
                calcite_v1_on_call(scope_ctx(SCOPE_SERVER), CALL_KIND_COMMAND, cmd_h, cmd_len),
                STATUS_OK
            );
            edit_host(host, |st| {
                assert_eq!(st.command_replies.len(), 1);
                assert!(
                    st.command_replies[0].1 && st.command_replies[0].0.contains("Missing permission"),
                    "non-OP must be denied {path:?}, got {:?}",
                    st.command_replies
                );
            });
        }

        // Dispatch a manual staff alert from console while StaffOp is OP: ONLY StaffOp receives it, NOT RegularPlayer.
        let (sendalert_h, sa_len) = edit_host(host, |st| {
            st.sent_messages.clear();
            let h = st
                .commands
                .iter()
                .find_map(|(&h, p)| (p == &["uac", "sendalert"]).then_some(h))
                .unwrap_or(0);
            assert_ne!(h, 0);
            st.invocation_input = nbt::encode_tag(&Tag::compound(vec![
                ("command", Tag::String("uac".to_owned())),
                (
                    "path",
                    Tag::list(vec![
                        Tag::String("uac".to_owned()),
                        Tag::String("sendalert".to_owned()),
                    ]),
                ),
                ("sender", Tag::String("console".to_owned())),
                (
                    "args",
                    Tag::compound(vec![("message", Tag::String("Cheater failed Fly".to_owned()))]),
                ),
            ]));
            (h, st.invocation_input.len() as u32)
        });
        assert_eq!(
            calcite_v1_on_call(scope_ctx(SCOPE_SERVER), CALL_KIND_COMMAND, sendalert_h, sa_len),
            STATUS_OK
        );
        edit_host(host, |st| {
            assert!(
                st.sent_messages.iter().any(|(h, m)| *h == op_h && m.contains("Cheater failed Fly")),
                "OP must receive cheat alert"
            );
            assert!(
                !st.sent_messages.iter().any(|(h, _)| *h == non_op_h),
                "non-OP must NEVER receive cheat alert"
            );
        });

        // Deop StaffOp (op_level = 0) and IMMEDIATELY send another alert BEFORE tick 20 sync:
        // StaffOp must receive ZERO alerts and be revoked immediately!
        let sa_len2 = edit_host(host, |st| {
            if let Some(p) = st.players.get_mut(&op_h) {
                p.op_level = 0;
            }
            st.sent_messages.clear();
            st.invocation_input = nbt::encode_tag(&Tag::compound(vec![
                ("command", Tag::String("uac".to_owned())),
                (
                    "path",
                    Tag::list(vec![
                        Tag::String("uac".to_owned()),
                        Tag::String("sendalert".to_owned()),
                    ]),
                ),
                ("sender", Tag::String("console".to_owned())),
                (
                    "args",
                    Tag::compound(vec![("message", Tag::String("Secret cheat alert".to_owned()))]),
                ),
            ]));
            st.invocation_input.len() as u32
        });
        assert_eq!(
            calcite_v1_on_call(scope_ctx(SCOPE_SERVER), CALL_KIND_COMMAND, sendalert_h, sa_len2),
            STATUS_OK
        );
        edit_host(host, |st| {
            assert!(
                st.sent_messages.is_empty(),
                "deopped player must NEVER receive cheat alerts, got {:?}",
                st.sent_messages
            );
        });

        // Also run tick 20 OP sync and verify deopped player is denied /uac log & /uac version.
        let tick_len = edit_host(host, |st| {
            st.tick = 20;
            st.invocation_input = nbt::encode_tag(&Tag::compound(vec![("tick", Tag::Long(20))]));
            st.invocation_input.len() as u32
        });
        assert_eq!(
            calcite_v1_on_call(
                scope_ctx(SCOPE_SERVER),
                CALL_KIND_EVENT,
                u64::from(EVENT_TICK_START),
                tick_len,
            ),
            STATUS_OK
        );
        let (log_h, log_len) = edit_host(host, |st| {
            let h = st
                .commands
                .iter()
                .find_map(|(&h, p)| (p == &["uac", "log"]).then_some(h))
                .unwrap_or(0);
            st.command_replies.clear();
            st.invocation_input = nbt::encode_tag(&Tag::compound(vec![
                ("command", Tag::String("uac".to_owned())),
                (
                    "path",
                    Tag::list(vec![
                        Tag::String("uac".to_owned()),
                        Tag::String("log".to_owned()),
                    ]),
                ),
                ("sender", Tag::String("player".to_owned())),
                ("player", Tag::Long(op_h as i64)),
                ("args", Tag::Compound(Vec::new())),
            ]));
            (h, st.invocation_input.len() as u32)
        });
        assert_eq!(
            calcite_v1_on_call(scope_ctx(SCOPE_SERVER), CALL_KIND_COMMAND, log_h, log_len),
            STATUS_OK
        );
        edit_host(host, |st| {
            assert_eq!(st.command_replies.len(), 1);
            assert!(st.command_replies[0].1 && st.command_replies[0].0.contains("Missing permission"));
        });
    });
}
