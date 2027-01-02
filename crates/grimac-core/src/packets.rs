//! Inbound (`PacketReceivedEvent`) and outbound (`PacketSentEvent`) packet
//! dispatchers mapping PumpkinMC Java 26.4.1 packets onto GrimAC processors & checks.

use pumpkin_data::packet::{clientbound, serverbound};
use pumpkin_data::BlockDirection;
use pumpkin_protocol::java::client::play::CEntityVelocity;
use pumpkin_protocol::java::server::play::{
    SAttack, SBundleItemSelected, SChatCommand, SChatCommandSigned, SChatMessage, SClientCommand,
    SClientInformationPlay, SCloseContainer, SCommandSuggestion, SConfirmTeleport, SCustomPayload,
    SEditBook, SInteract, SKeepAlive, SMoveVehicle, SPaddleBoat, SPlayPong, SPlayerAbilities,
    SPlayerAction, SPlayerCommand, SPlayerInput, SPlayerPosition, SPlayerPositionRotation,
    SPlayerRotation, SRenameItem, SSetHeldItem, SSetPlayerGround, SSpectateEntity, SSwingArm,
    SUseItem, SUseItemOn,
};
use pumpkin_protocol::ser::NetworkReadExt;
use pumpkin_protocol::{ClientPacket, PositionFlag, ServerPacket, VarInt};
use pumpkin_util::GameMode;
use pumpkin_util::version::JavaMinecraftVersion;

use crate::data::{
    BlockBreakContext, BlockPlaceContext, DiggingAction, Hand, KnownInput, PositionUpdate,
    RelativeFlags, RotationUpdate, VehiclePositionUpdate,
};
use crate::entities::TrackedItem;
use crate::flag_config::FlagConfig;
use crate::latency::{LatencyTask, now_millis};
use crate::math::{Vec2f, Vec3d};
use crate::player::GrimPlayer;
use crate::prediction::{ModernInputTransformer, MovementCheckRunner};
use crate::{GrimRuntime, InboundResult, SideEffect};
use uuid::Uuid;

const VERSION: JavaMinecraftVersion = JavaMinecraftVersion::V_26_4_1;

/// Returns `true` only for items that genuinely slow player movement while held down (`USE_ITEM`).
fn is_slowing_usable_item(tracked: &TrackedItem, food: i32) -> bool {
    if tracked.is_empty() {
        return false;
    }
    let item_opt = pumpkin_data::item::Item::from_id(tracked.item_id);
    if let Some(item) = item_opt {
        if matches!(
            item.registry_key,
            "bow"
                | "crossbow"
                | "trident"
                | "shield"
                | "spyglass"
                | "brush"
                | "goat_horn"
                | "potion"
                | "milk_bucket"
                | "honey_bottle"
                | "ominous_bottle"
        ) {
            return true;
        }
        let has_consumable = tracked.is_consumable
            || item
                .components
                .iter()
                .any(|(c, _)| *c == pumpkin_data::data_component::DataComponent::Consumable);
        if has_consumable {
            let is_food = item
                .components
                .iter()
                .any(|(c, _)| *c == pumpkin_data::data_component::DataComponent::Food);
            if !is_food || food < 20 {
                return true;
            }
            return matches!(
                item.registry_key,
                "golden_apple" | "enchanted_golden_apple" | "chorus_fruit"
            );
        }
        return false;
    }
    tracked.is_consumable
}

/// All `26.4.1` (protocol `779`) serverbound play packet IDs that UAC inspects.
pub const WATCHED_INBOUND_PLAY_PACKETS: &[i32] = &[
    serverbound::play::PONG.0,
    serverbound::play::KEEP_ALIVE.0,
    serverbound::play::ACCEPT_TELEPORTATION.0,
    serverbound::play::MOVE_PLAYER_POS.0,
    serverbound::play::MOVE_PLAYER_POS_ROT.0,
    serverbound::play::MOVE_PLAYER_ROT.0,
    serverbound::play::MOVE_PLAYER_STATUS_ONLY.0,
    serverbound::play::CLIENT_TICK_END.0,
    serverbound::play::MOVE_VEHICLE.0,
    serverbound::play::PLAYER_INPUT.0,
    serverbound::play::PLAYER_COMMAND.0,
    serverbound::play::PLAYER_ABILITIES.0,
    serverbound::play::ATTACK.0,
    serverbound::play::INTERACT.0,
    serverbound::play::SWING.0,
    serverbound::play::SET_CARRIED_ITEM.0,
    serverbound::play::PLAYER_ACTION.0,
    serverbound::play::USE_ITEM_ON.0,
    serverbound::play::USE_ITEM.0,
    serverbound::play::PADDLE_BOAT.0,
    serverbound::play::CONTAINER_CLICK.0,
    serverbound::play::CONTAINER_CLOSE.0,
    serverbound::play::SET_CREATIVE_MODE_SLOT.0,
    serverbound::play::BUNDLE_ITEM_SELECTED.0,
    serverbound::play::COMMAND_SUGGESTION.0,
    serverbound::play::CHAT.0,
    serverbound::play::CHAT_COMMAND.0,
    serverbound::play::CHAT_COMMAND_SIGNED.0,
    serverbound::play::CLIENT_COMMAND.0,
    serverbound::play::CLIENT_INFORMATION.0,
    serverbound::play::RENAME_ITEM.0,
    serverbound::play::EDIT_BOOK.0,
    serverbound::play::TELEPORT_TO_ENTITY.0,
    serverbound::play::SPECTATOR_ACTION.0,
    serverbound::play::CUSTOM_PAYLOAD.0,
];

/// All `26.4.1` (protocol `779`) clientbound play packet IDs that UAC inspects.
pub const WATCHED_OUTBOUND_PLAY_PACKETS: &[i32] = &[
    clientbound::play::PING.0,
    clientbound::play::KEEP_ALIVE.0,
    clientbound::play::PLAYER_POSITION.0,
    clientbound::play::MOVE_VEHICLE.0,
    clientbound::play::SET_ENTITY_MOTION.0,
    clientbound::play::BLOCK_UPDATE.0,
    clientbound::play::BLOCK_EVENT.0,
    clientbound::play::FORGET_LEVEL_CHUNK.0,
    clientbound::play::PLAYER_ABILITIES.0,
    clientbound::play::SET_HEALTH.0,
    clientbound::play::SET_BORDER_SIZE.0,
    clientbound::play::SET_BORDER_CENTER.0,
    clientbound::play::SET_BORDER_LERP_SIZE.0,
    clientbound::play::GAME_EVENT.0,
    clientbound::play::OPEN_SCREEN.0,
    clientbound::play::BLOCK_CHANGED_ACK.0,
    clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0,
    clientbound::play::SECTION_BLOCKS_UPDATE.0,
    clientbound::play::ADD_ENTITY.0,
    clientbound::play::MOVE_ENTITY_POS.0,
    clientbound::play::MOVE_ENTITY_POS_ROT.0,
    clientbound::play::MOVE_ENTITY_ROT.0,
    clientbound::play::TELEPORT_ENTITY.0,
    clientbound::play::ENTITY_POSITION_SYNC.0,
    clientbound::play::REMOVE_ENTITIES.0,
    clientbound::play::SET_PASSENGERS.0,
    clientbound::play::UPDATE_ATTRIBUTES.0,
    clientbound::play::UPDATE_MOB_EFFECT.0,
    clientbound::play::REMOVE_MOB_EFFECT.0,
    clientbound::play::ADD_ENTITY_MOTION.0,
    clientbound::play::EXPLODE.0,
    clientbound::play::SET_ENTITY_DATA.0,
    clientbound::play::INITIALIZE_BORDER.0,
    clientbound::play::LOGIN.0,
    clientbound::play::RESPAWN.0,
    clientbound::play::SET_CAMERA.0,
    clientbound::play::SET_PLAYER_INVENTORY.0,
    clientbound::play::CONTAINER_SET_SLOT.0,
    clientbound::play::CONTAINER_SET_CONTENT.0,
    clientbound::play::CONTAINER_CLOSE.0,
    clientbound::play::SET_HELD_SLOT.0,
];

/// Fast-path check for inbound packet IDs that GrimAC actually inspects.
/// Allows the plugin shell to bypass mutex locking on unwatched packets.
#[must_use]
pub const fn is_watched_inbound_packet(packet_id: i32) -> bool {
    packet_id == serverbound::play::PONG.0
        || packet_id == serverbound::play::KEEP_ALIVE.0
        || packet_id == serverbound::play::ACCEPT_TELEPORTATION.0
        || packet_id == serverbound::play::MOVE_PLAYER_POS.0
        || packet_id == serverbound::play::MOVE_PLAYER_POS_ROT.0
        || packet_id == serverbound::play::MOVE_PLAYER_ROT.0
        || packet_id == serverbound::play::MOVE_PLAYER_STATUS_ONLY.0
        || packet_id == serverbound::play::CLIENT_TICK_END.0
        || packet_id == serverbound::play::MOVE_VEHICLE.0
        || packet_id == serverbound::play::PLAYER_INPUT.0
        || packet_id == serverbound::play::PLAYER_COMMAND.0
        || packet_id == serverbound::play::PLAYER_ABILITIES.0
        || packet_id == serverbound::play::ATTACK.0
        || packet_id == serverbound::play::INTERACT.0
        || packet_id == serverbound::play::SWING.0
        || packet_id == serverbound::play::SET_CARRIED_ITEM.0
        || packet_id == serverbound::play::PLAYER_ACTION.0
        || packet_id == serverbound::play::USE_ITEM_ON.0
        || packet_id == serverbound::play::USE_ITEM.0
        || packet_id == serverbound::play::PADDLE_BOAT.0
        || packet_id == serverbound::play::CONTAINER_CLICK.0
        || packet_id == serverbound::play::CONTAINER_CLOSE.0
        || packet_id == serverbound::play::SET_CREATIVE_MODE_SLOT.0
        || packet_id == serverbound::play::BUNDLE_ITEM_SELECTED.0
        || packet_id == serverbound::play::COMMAND_SUGGESTION.0
        || packet_id == serverbound::play::CHAT.0
        || packet_id == serverbound::play::CHAT_COMMAND.0
        || packet_id == serverbound::play::CHAT_COMMAND_SIGNED.0
        || packet_id == serverbound::play::CLIENT_COMMAND.0
        || packet_id == serverbound::play::CLIENT_INFORMATION.0
        || packet_id == serverbound::play::RENAME_ITEM.0
        || packet_id == serverbound::play::EDIT_BOOK.0
        || packet_id == serverbound::play::TELEPORT_TO_ENTITY.0
        || packet_id == serverbound::play::SPECTATOR_ACTION.0
        || packet_id == serverbound::play::CUSTOM_PAYLOAD.0
}

/// Version-aware fast-path check for inbound packet IDs (handles both `26.4.1` and
/// raw pre-`26.4` IDs when `grimac-pumpkin` runs before `pumpkinvia`).
#[must_use]
pub const fn is_watched_inbound_packet_for_version(
    version: JavaMinecraftVersion,
    packet_id: i32,
) -> bool {
    if is_watched_inbound_packet(packet_id) {
        return true;
    }
    if let Some(host_id) = crate::protocol_compat::remap_sb_to_host(version, packet_id) {
        is_watched_inbound_packet(host_id)
    } else {
        false
    }
}

/// Fast-path check for outbound packet IDs that GrimAC actually inspects.
/// Allows the WASM shell to bypass mutex locking on unwatched packets (particles, sounds, light, etc.).
#[must_use]
pub const fn is_watched_outbound_packet(packet_id: i32) -> bool {
    packet_id == clientbound::play::PING.0
        || packet_id == clientbound::play::KEEP_ALIVE.0
        || packet_id == clientbound::play::PLAYER_POSITION.0
        || packet_id == clientbound::play::MOVE_VEHICLE.0
        || packet_id == clientbound::play::SET_ENTITY_MOTION.0
        || packet_id == clientbound::play::BLOCK_UPDATE.0
        || packet_id == clientbound::play::BLOCK_EVENT.0
        || packet_id == clientbound::play::FORGET_LEVEL_CHUNK.0
        || packet_id == clientbound::play::PLAYER_ABILITIES.0
        || packet_id == clientbound::play::SET_HEALTH.0
        || packet_id == clientbound::play::SET_BORDER_SIZE.0
        || packet_id == clientbound::play::SET_BORDER_CENTER.0
        || packet_id == clientbound::play::SET_BORDER_LERP_SIZE.0
        || packet_id == clientbound::play::GAME_EVENT.0
        || packet_id == clientbound::play::OPEN_SCREEN.0
        || packet_id == clientbound::play::BLOCK_CHANGED_ACK.0
        || packet_id == clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0
        || packet_id == clientbound::play::SECTION_BLOCKS_UPDATE.0
        || packet_id == clientbound::play::ADD_ENTITY.0
        || packet_id == clientbound::play::MOVE_ENTITY_POS.0
        || packet_id == clientbound::play::MOVE_ENTITY_POS_ROT.0
        || packet_id == clientbound::play::MOVE_ENTITY_ROT.0
        || packet_id == clientbound::play::TELEPORT_ENTITY.0
        || packet_id == clientbound::play::ENTITY_POSITION_SYNC.0
        || packet_id == clientbound::play::REMOVE_ENTITIES.0
        || packet_id == clientbound::play::SET_PASSENGERS.0
        || packet_id == clientbound::play::UPDATE_ATTRIBUTES.0
        || packet_id == clientbound::play::UPDATE_MOB_EFFECT.0
        || packet_id == clientbound::play::REMOVE_MOB_EFFECT.0
        || packet_id == clientbound::play::ADD_ENTITY_MOTION.0
        || packet_id == clientbound::play::EXPLODE.0
        || packet_id == clientbound::play::SET_ENTITY_DATA.0
        || packet_id == clientbound::play::INITIALIZE_BORDER.0
        || packet_id == clientbound::play::LOGIN.0
        || packet_id == clientbound::play::RESPAWN.0
        || packet_id == clientbound::play::SET_CAMERA.0
        || packet_id == clientbound::play::SET_PLAYER_INVENTORY.0
        || packet_id == clientbound::play::CONTAINER_SET_SLOT.0
        || packet_id == clientbound::play::CONTAINER_SET_CONTENT.0
        || packet_id == clientbound::play::CONTAINER_CLOSE.0
        || packet_id == clientbound::play::SET_HELD_SLOT.0
}

/// Version-aware fast-path check for outbound packet IDs (handles both `26.4.1` and
/// translated pre-`26.4` IDs when `pumpkinvia` runs before `grimac-pumpkin`).
#[must_use]
pub fn is_watched_outbound_packet_for_version(
    version: JavaMinecraftVersion,
    packet_id: i32,
) -> bool {
    if is_watched_outbound_packet(packet_id) {
        return true;
    }
    crate::protocol_compat::remap_cb_to_host(version, packet_id)
        .is_some_and(is_watched_outbound_packet)
}

/// Handle inbound Java play packet purely in memory (native `26.4.1` convenience wrapper).
pub fn handle_inbound(
    state: &mut GrimRuntime,
    uuid: Uuid,
    packet_id: i32,
    payload: &[u8],
) -> InboundResult {
    handle_inbound_for_version(state, uuid, packet_id, payload, VERSION)
}

/// Handle inbound Java play packet purely in memory, supporting both native `26.4.1`
/// and `1.21.4`..=`26.3` clients alongside `pumpkinvia.wasm` in either plugin load order.
pub fn handle_inbound_for_version(
    state: &mut GrimRuntime,
    uuid: Uuid,
    raw_packet_id: i32,
    payload: &[u8],
    client_version: JavaMinecraftVersion,
) -> InboundResult {
    let mut out = InboundResult::default();
    let Some(gp) = state.players.get_mut(&uuid) else {
        return out;
    };
    gp.client_version = client_version;
    gp.physics.client_version = client_version;
    gp.physics.trig.client_version = client_version;
    if gp.disable_grim {
        return out;
    }

    // Resolve effective 26.4.1 packet ID + wire decode version based on detected ViaOrder.
    let (pid, read_ver) = if crate::protocol_compat::is_native_host_version(client_version) {
        gp.via_order = crate::protocol_compat::ViaOrder::Native;
        (raw_packet_id, VERSION)
    } else {
        // Fallback PONG auto-detection if plugin reloaded mid-session (never saw LOGIN).
        // Only lock when client PONG ID differs from 26.4.1 (1.21.4..=1.21.11); for 26.1..=26.3
        // PONG shares ID 45 so outbound LOGIN/PING/PLAYER_ABILITIES lock ViaOrder unambiguously.
        if gp.via_order == crate::protocol_compat::ViaOrder::Unknown
            && payload.len() == 4
            && crate::protocol_compat::remap_sb_from_host(client_version, serverbound::play::PONG.0)
                != Some(serverbound::play::PONG.0)
        {
            let pong_id = i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
            if gp.tx.has_pending_ping(pong_id) {
                if raw_packet_id == serverbound::play::PONG.0 {
                    gp.via_order = crate::protocol_compat::ViaOrder::ViaBeforeGrim;
                } else if crate::protocol_compat::remap_sb_to_host(client_version, raw_packet_id)
                    == Some(serverbound::play::PONG.0)
                {
                    gp.via_order = crate::protocol_compat::ViaOrder::GrimBeforeVia;
                }
            }
        }
        match gp.via_order {
            crate::protocol_compat::ViaOrder::Native
            | crate::protocol_compat::ViaOrder::ViaBeforeGrim
            | crate::protocol_compat::ViaOrder::HostTranslated => (raw_packet_id, VERSION),
            crate::protocol_compat::ViaOrder::GrimBeforeVia => {
                let Some(mapped) =
                    crate::protocol_compat::remap_sb_to_host(client_version, raw_packet_id)
                else {
                    return out;
                };
                (mapped, client_version)
            }
            crate::protocol_compat::ViaOrder::Unknown => {
                // Default safely when a pre-26.4 client hasn't locked ViaOrder yet:
                // prefer client_version remap if raw_packet_id maps cleanly.
                if let Some(mapped) =
                    crate::protocol_compat::remap_sb_to_host(client_version, raw_packet_id)
                {
                    (mapped, client_version)
                } else {
                    (raw_packet_id, VERSION)
                }
            }
        }
    };

    let mut slice = payload;
    let cfg = &state.config;
    let flag_cfg = &state.flag_config;
    let po = &flag_cfg.ping_optimization;
    let base_cd = po.setback_cooldown_ms;
    let mut cancel = false;
    let effects = &mut out.effects;

    match pid {
        id if id == serverbound::play::PONG.0 => {
            if let Ok(pkt) = SPlayPong::read(&mut slice, &read_ver) {
                let valid = if let Some(skipped) = gp.tx.on_receive_transaction(pkt.id) {
                    if skipped > 0 && now_millis().saturating_sub(gp.tx.join_time_ms) > 5000 {
                        let _ = gp.checks.packetorder.transaction_order.flag(
                            &mut gp.pending_flags,
                            format!("skipped={skipped}"),
                            gp.disable_grim,
                            gp.experimental_checks,
                            false,
                            gp.no_setback_perm,
                        );
                    }
                    gp.drain_latency_tasks();
                    gp.checks.timer.on_transaction(gp.tx.player_clock_at_least());
                    if let Some(old_tx) = gp.checks.badpackets.on_r_transaction(
                        gp.tx.player_clock_at_least(),
                        gp.tx.last_sent_id(),
                        gp.camera.is_self(),
                        gp.entities.self_entity.is_dead,
                        &mut gp.pending_flags,
                        gp.disable_grim,
                        gp.experimental_checks,
                    ) {
                        gp.entities.entities_removed_this_tick.clear();
                        gp.world.remove_invalid_piston_like_stuff(old_tx);
                    }
                    if !cfg.disable_pong_cancelling {
                        cancel = true;
                    }
                    true
                } else {
                    false
                };
                gp.packet_state.last_transaction_packet_was_valid = valid;
                gp.checks.elytra.on_non_input_tick(
                    gp.packet_state.known_input.jump,
                    gp.client_version,
                    &mut gp.pending_flags,
                    gp.disable_grim,
                    gp.experimental_checks,
                    gp.no_setback_perm,
                );
                gp.checks.packetorder.on_transaction_received(
                    valid,
                    gp.tx.last_received_id(),
                    &mut gp.pending_flags,
                    gp.disable_grim,
                    gp.experimental_checks,
                );
            }
        }
        id if id == serverbound::play::KEEP_ALIVE.0 => {
            if let Ok(pkt) = SKeepAlive::read(&mut slice, &read_ver) {
                if !gp.in_join_or_respawn_grace(flag_cfg)
                    && gp.checks.badpackets.on_client_keepalive(
                        pkt.keep_alive_id,
                        &mut gp.pending_flags,
                        gp.disable_grim,
                        gp.experimental_checks,
                        gp.no_modify_perm,
                    )
                {
                    cancel = true;
                }
                gp.checks.packetorder.on_client_keepalive(pkt.keep_alive_id);
            }
        }
        id if id == serverbound::play::ACCEPT_TELEPORTATION.0 => {
            if let Ok(pkt) = SConfirmTeleport::read(&mut slice, &read_ver) {
                if read_ver <= JavaMinecraftVersion::V_26_2 {
                    // Pre-26.3 clients (e.g. 1.21.11 when Grim runs before PumpkinVia) send only
                    // `VarInt(teleport_id)` here, followed immediately by `MOVE_PLAYER_POS_ROT`.
                    gp.pending_via_teleport_id = Some(pkt.teleport_id.0);
                } else {
                    let rx_pos = Vec3d::from_pumpkin(pkt.position);
                    let (c, _) = gp.checks.crash.on_move_bounds(
                        rx_pos.x,
                        rx_pos.y,
                        rx_pos.z,
                        pkt.yaw,
                        pkt.pitch,
                        true,
                        true,
                        false,
                        false,
                        &mut gp.pending_flags,
                        gp.disable_grim,
                        gp.experimental_checks,
                        gp.no_setback_perm,
                    );
                    if c {
                        cancel = true;
                    } else {
                        let (accept, actions) = gp.setback.check_teleport_queue(
                            pkt.teleport_id.0,
                            Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z),
                            rx_pos.clamp_world(),
                            pkt.yaw,
                            pkt.pitch,
                            gp.tx.last_received_id(),
                            gp.physics.movement_threshold(),
                            gp.tx.smoothed_ping_ms(),
                            po.post_teleport_grace_ticks,
                        );
                        for a in actions {
                            gp.dispatch_setback_action(a, effects);
                        }
                        if accept.is_teleport {
                            gp.packet_state.last_packet_was_teleport = true;
                            gp.physics.server_opened_inventory_this_tick = false;
                            gp.checks.timer.reset_for_teleport();
                            gp.checks.badpackets.on_teleport_reset();
                            run_flying(gp, effects, cfg, flag_cfg, Some(rx_pos), Some((pkt.yaw, pkt.pitch)), false, true, Some(accept));
                        }
                    }
                }
            }
        }
        id if id == serverbound::play::MOVE_PLAYER_POS.0 => {
            if let Ok(pkt) = SPlayerPosition::read(&mut slice, &read_ver) {
                gp.record_move_timing(po.lag_spike_gap_ms, po.lag_spike_grace_ticks);
                let pos = Vec3d::from_pumpkin(pkt.position);
                let (cr, sb) = gp.checks.crash.on_move_bounds(
                    pos.x, pos.y, pos.z, 0.0, 0.0, true, false, gp.packet_state.last_packet_was_teleport, false,
                    &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_setback_perm,
                );
                if cr {
                    cancel = true;
                    if sb { gp.execute_setback(true, false, base_cd, effects); }
                } else {
                    let _ = gp.checks.badpackets.on_flying_flags(pkt.collision, gp.client_version, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                    let in_grace = gp.in_movement_settle_grace(flag_cfg);
                    let (tc, tsb) = gp.checks.timer.on_tick_packet(
                        true, false, false, false, gp.packet_state.last_packet_was_teleport,
                        gp.client_version,
                        gp.tx.smoothed_ping_ms(), gp.tx.ping_jitter_ms(),
                        po.high_ping_threshold_ms, po.max_ping_timer_compensation_ms,
                        in_grace, &state.server_stall, &mut gp.pending_flags,
                        gp.disable_grim, gp.experimental_checks, gp.no_setback_perm, gp.no_modify_perm,
                    );
                    cancel |= tc;
                    if tsb { gp.execute_setback(false, false, base_cd, effects); }
                    if !cancel {
                        run_flying(gp, effects, cfg, flag_cfg, Some(pos), None, (pkt.collision & 1) != 0, false, None);
                    }
                }
                gp.tick_grace_windows();
            }
        }
        id if id == serverbound::play::MOVE_PLAYER_POS_ROT.0 => {
            if let Ok(pkt) = SPlayerPositionRotation::read(&mut slice, &read_ver) {
                let pos = Vec3d::from_pumpkin(pkt.position);
                if read_ver <= JavaMinecraftVersion::V_26_2
                    && let Some(tp_id) = gp.pending_via_teleport_id.take()
                {
                    let (c, _) = gp.checks.crash.on_move_bounds(
                        pos.x, pos.y, pos.z, pkt.yaw, pkt.pitch, true, true, false, false,
                        &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_setback_perm,
                    );
                    if c {
                        cancel = true;
                    } else {
                        let (accept, actions) = gp.setback.check_teleport_queue(
                            tp_id,
                            Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z),
                            pos.clamp_world(),
                            pkt.yaw,
                            pkt.pitch,
                            gp.tx.last_received_id(),
                            gp.physics.movement_threshold(),
                            gp.tx.smoothed_ping_ms(),
                            po.post_teleport_grace_ticks,
                        );
                        for a in actions {
                            gp.dispatch_setback_action(a, effects);
                        }
                        if accept.is_teleport {
                            gp.packet_state.last_packet_was_teleport = true;
                            gp.physics.server_opened_inventory_this_tick = false;
                            gp.checks.timer.reset_for_teleport();
                            gp.checks.badpackets.on_teleport_reset();
                            run_flying(gp, effects, cfg, flag_cfg, Some(pos), Some((pkt.yaw, pkt.pitch)), false, true, Some(accept));
                        }
                    }
                } else {
                    gp.record_move_timing(po.lag_spike_gap_ms, po.lag_spike_grace_ticks);
                    let (cr, sb) = gp.checks.crash.on_move_bounds(
                        pos.x, pos.y, pos.z, pkt.yaw, pkt.pitch, true, true, gp.packet_state.last_packet_was_teleport, false,
                        &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_setback_perm,
                    );
                    let dp = gp.checks.badpackets.on_pitch(pkt.pitch, gp.packet_state.last_packet_was_teleport, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                    if cr || dp {
                        cancel = true;
                        if sb { gp.execute_setback(true, false, base_cd, effects); }
                    } else {
                        let _ = gp.checks.badpackets.on_flying_flags(pkt.collision, gp.client_version, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                        let in_grace = gp.in_movement_settle_grace(flag_cfg);
                        let (tc, tsb) = gp.checks.timer.on_tick_packet(
                            true, false, false, false, gp.packet_state.last_packet_was_teleport,
                            gp.client_version,
                            gp.tx.smoothed_ping_ms(), gp.tx.ping_jitter_ms(),
                            po.high_ping_threshold_ms, po.max_ping_timer_compensation_ms,
                            in_grace, &state.server_stall, &mut gp.pending_flags,
                            gp.disable_grim, gp.experimental_checks, gp.no_setback_perm, gp.no_modify_perm,
                        );
                        cancel |= tc;
                        if tsb { gp.execute_setback(false, false, base_cd, effects); }
                        if !cancel {
                            run_flying(gp, effects, cfg, flag_cfg, Some(pos), Some((pkt.yaw, pkt.pitch)), (pkt.collision & 1) != 0, false, None);
                        }
                    }
                    gp.tick_grace_windows();
                }
            }
        }
        id if id == serverbound::play::MOVE_PLAYER_ROT.0 => {
            let raw_flags = slice.last().copied().unwrap_or(0);
            if let Ok(pkt) = SPlayerRotation::read(&mut slice, &read_ver) {
                gp.record_move_timing(po.lag_spike_gap_ms, po.lag_spike_grace_ticks);
                let (cr, sb) = gp.checks.crash.on_move_bounds(
                    0.0, 0.0, 0.0, pkt.yaw, pkt.pitch, false, true, gp.packet_state.last_packet_was_teleport, false,
                    &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_setback_perm,
                );
                let dp = gp.checks.badpackets.on_pitch(pkt.pitch, gp.packet_state.last_packet_was_teleport, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                if cr || dp {
                    cancel = true;
                    if sb { gp.execute_setback(true, false, base_cd, effects); }
                } else {
                    let _ = gp.checks.badpackets.on_flying_flags(raw_flags, gp.client_version, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                    let in_grace = gp.in_movement_settle_grace(flag_cfg);
                    let (tc, tsb) = gp.checks.timer.on_tick_packet(
                        true, false, false, false, gp.packet_state.last_packet_was_teleport,
                        gp.client_version,
                        gp.tx.smoothed_ping_ms(), gp.tx.ping_jitter_ms(),
                        po.high_ping_threshold_ms, po.max_ping_timer_compensation_ms,
                        in_grace, &state.server_stall, &mut gp.pending_flags,
                        gp.disable_grim, gp.experimental_checks, gp.no_setback_perm, gp.no_modify_perm,
                    );
                    cancel |= tc;
                    if tsb { gp.execute_setback(false, false, base_cd, effects); }
                    if !cancel {
                        run_flying(gp, effects, cfg, flag_cfg, None, Some((pkt.yaw, pkt.pitch)), pkt.ground, false, None);
                        if gp.entities.self_entity.riding.is_some() {
                            tick_player_world_in_vehicle(gp);
                        }
                    }
                }
                gp.tick_grace_windows();
            }
        }
        id if id == serverbound::play::MOVE_PLAYER_STATUS_ONLY.0 => {
            let raw_flags = slice.last().copied().unwrap_or(0);
            if let Ok(pkt) = SSetPlayerGround::read(&mut slice, &read_ver) {
                gp.record_move_timing(po.lag_spike_gap_ms, po.lag_spike_grace_ticks);
                let _ = gp.checks.badpackets.on_flying_flags(raw_flags, gp.client_version, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                let in_grace = gp.in_movement_settle_grace(flag_cfg);
                let (tc, tsb) = gp.checks.timer.on_tick_packet(
                    true, false, false, false, gp.packet_state.last_packet_was_teleport,
                    gp.client_version,
                    gp.tx.smoothed_ping_ms(), gp.tx.ping_jitter_ms(),
                    po.high_ping_threshold_ms, po.max_ping_timer_compensation_ms,
                    in_grace, &state.server_stall, &mut gp.pending_flags,
                    gp.disable_grim, gp.experimental_checks, gp.no_setback_perm, gp.no_modify_perm,
                );
                cancel |= tc;
                if tsb { gp.execute_setback(false, false, base_cd, effects); }
                if !cancel {
                    run_flying(gp, effects, cfg, flag_cfg, None, None, pkt.on_ground, false, None);
                }
                gp.tick_grace_windows();
            }
        }
        id if id == serverbound::play::CLIENT_TICK_END.0 => {
            gp.record_client_tick_end(po.lag_spike_gap_ms, po.lag_spike_grace_ticks);
            let standalone_tick_end = !gp.packet_state.did_send_movement_before_tick_end;
            if standalone_tick_end {
                gp.tick_grace_windows();
                gp.attack_cooldown_ticks = gp.attack_cooldown_ticks.saturating_add(1);
                run_tick_reach(gp);
                gp.entities.tick_interpolations(false, gp.tx.last_received_id());
                gp.packet_state.did_last_last_movement_include_position =
                    gp.packet_state.did_last_movement_include_position;
                gp.packet_state.did_last_movement_include_position = false;
                gp.checks.elytra.on_tick_reset(gp.camera.is_self(), false);
                gp.checks.elytra.on_non_input_tick(
                    gp.packet_state.known_input.jump,
                    gp.client_version,
                    &mut gp.pending_flags,
                    gp.disable_grim,
                    gp.experimental_checks,
                    gp.no_setback_perm,
                );
                gp.checks.multiactions.on_tick_reset();
                gp.checks.breaking.on_tick_reset(&mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
                gp.checks.scaffolding.on_tick_reset();
                gp.checks.combat.on_tick_reset();
                gp.checks.badpackets.on_tick_check_j(
                    gp.physics.yaw,
                    gp.physics.pitch,
                    gp.physics.last_yaw,
                    gp.physics.last_pitch,
                    false,
                    gp.camera.is_self(),
                    gp.physics.can_skip_ticks(),
                    gp.client_version,
                    &mut gp.pending_flags,
                    gp.disable_grim,
                    gp.experimental_checks,
                );
                gp.checks.badpackets.on_tick_reset(gp.camera.is_self());
                gp.checks.vehicle.last_tick_vehicle_id = gp.entities.self_entity.riding;
                gp.physics.uncertainty.last_point_three.reset();
                if gp.physics.is_sprinting != gp.physics.last_sprinting {
                    gp.entities.has_sprinting_attribute_enabled = gp.physics.is_sprinting;
                    gp.physics.last_sprinting = gp.physics.is_sprinting;
                }
                if gp.entities.self_entity.riding.is_none() {
                    gp.entities.tick_dashables();
                    crate::prediction::PlayerBaseTick::update_player_pose(
                        &mut gp.physics,
                        &gp.world,
                        &gp.entities,
                        &gp.inventory,
                    );
                    gp.physics.was_sneaking = gp.physics.is_sneaking;
                }
            }
            gp.physics.server_opened_inventory_this_tick = false;
            gp.packet_state.tick_ends_since_base_tick = (gp.packet_state.tick_ends_since_base_tick + 1).min(2);
            gp.checks.badpackets.on_client_tick_end_z();
            gp.checks.packetorder.on_tick_packet(false, true, false, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
            let in_grace = gp.in_movement_settle_grace(flag_cfg);
            let (tc, tsb) = gp.checks.timer.on_tick_packet(
                false, true, standalone_tick_end, false, false,
                gp.client_version,
                gp.tx.smoothed_ping_ms(), gp.tx.ping_jitter_ms(),
                po.high_ping_threshold_ms, po.max_ping_timer_compensation_ms,
                in_grace, &state.server_stall, &mut gp.pending_flags,
                gp.disable_grim, gp.experimental_checks, gp.no_setback_perm, gp.no_modify_perm,
            );
            cancel |= tc;
            if tsb { gp.execute_setback(false, false, base_cd, effects); }
            gp.world.border.tick();
            gp.packet_state.did_send_movement_before_tick_end = false;
            gp.packet_state.last_use_item.on_tick(gp.inventory.held_item().item_id);
        }
        id if id == serverbound::play::MOVE_VEHICLE.0 => {
            if let Ok(pkt) = SMoveVehicle::read(&mut slice, &read_ver) {
                gp.record_move_timing(po.lag_spike_gap_ms, po.lag_spike_grace_ticks);
                let (cr, sb) = gp.checks.crash.on_move_bounds(pkt.x, pkt.y, pkt.z, pkt.yaw, pkt.pitch, true, true, false, true, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_setback_perm);
                if cr {
                    cancel = true;
                    if sb { gp.execute_setback(true, false, base_cd, effects); }
                } else {
                    let is_tp = gp.setback.check_vehicle_teleport_queue(&mut gp.vehicle_data.vehicle_teleports, pkt.x, pkt.y, pkt.z, gp.tx.last_received_id());
                    gp.packet_state.last_packet_was_teleport = is_tp;
                    gp.checks.badpackets.on_vehicle_move();
                    let in_grace = gp.in_movement_settle_grace(flag_cfg);
                    let (tc, tsb) = gp.checks.timer.on_tick_packet(
                        false, false, false, true, is_tp,
                        gp.client_version,
                        gp.tx.smoothed_ping_ms(), gp.tx.ping_jitter_ms(),
                        po.high_ping_threshold_ms, po.max_ping_timer_compensation_ms,
                        in_grace, &state.server_stall, &mut gp.pending_flags,
                        gp.disable_grim, gp.experimental_checks, gp.no_setback_perm, gp.no_modify_perm,
                    );
                    cancel |= tc;
                    if tsb { gp.execute_setback(false, false, base_cd, effects); }
                    if let Some(vid) = gp.entities.self_entity.riding && !cancel {
                        gp.checks.velocity.pop_pending_for_movement(vid, gp.tx.last_received_id());
                        let from = Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z);
                        let to = Vec3d::new(pkt.x, pkt.y, pkt.z).clamp_world();
                        let vu = VehiclePositionUpdate { from, to, yaw: pkt.yaw, pitch: pkt.pitch, on_ground: pkt.on_ground, is_teleport: is_tp };
                        gp.physics.last_x = from.x;
                        gp.physics.last_y = from.y;
                        gp.physics.last_z = from.z;
                        gp.physics.x = to.x;
                        gp.physics.y = to.y;
                        gp.physics.z = to.z;
                        gp.physics.yaw = vu.yaw;
                        gp.physics.pitch = vu.pitch;
                        let mut pu = PositionUpdate { from, to, on_ground: vu.on_ground, setback: None, teleport_data: None, is_teleport: vu.is_teleport };
                        run_prediction(gp, effects, cfg, flag_cfg, &mut pu);
                        gp.packet_state.received_steer_vehicle = false;
                        gp.packet_state.did_send_movement_before_tick_end = true;
                        gp.checks.vehicle.last_tick_vehicle_id = gp.entities.self_entity.riding;
                    }
                }
                gp.tick_grace_windows();
            }
        }
        id if id == serverbound::play::PLAYER_INPUT.0 => {
            if let Ok(pkt) = SPlayerInput::read(&mut slice, &read_ver) {
                gp.checks.badpackets.on_player_input(&mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
                let ki = KnownInput::from_bits(pkt.input);
                let raw_fwd = f32::from(ki.forward) - f32::from(ki.backward);
                let raw_side = f32::from(ki.left) - f32::from(ki.right);
                // Verbatim `PacketPlayerSteer.java:74-81`:
                // 1.21.5+ normalizes `(forward, sideways)` and applies `modifyInputSpeedForSquareMovement`;
                // 1.21.6+ drives `is_sneaking` from `PLAYER_INPUT.shift` (1.21.4/1.21.5 use `PLAYER_COMMAND`).
                let (fwd, side) = if gp.client_version >= JavaMinecraftVersion::V_1_21_5 {
                    let in_vehicle = gp.entities.self_entity.riding.is_some();
                    let use_mult = ModernInputTransformer::item_use_speed_multiplier(
                        gp.client_version,
                        &gp.inventory,
                        gp.packet_state.item_in_use_hand,
                    );
                    let v = ModernInputTransformer::modify_input(
                        Vec2f::new(raw_fwd, raw_side).normalized(),
                        gp.physics.is_slow_movement,
                        gp.physics.sneaking_speed_multiplier,
                        gp.packet_state.is_slowed_by_using_item(),
                        in_vehicle,
                        use_mult,
                    );
                    (v.x, v.y)
                } else {
                    (raw_fwd * 0.98_f32, raw_side * 0.98_f32)
                };
                gp.vehicle_data.next_vehicle_forward = fwd;
                gp.vehicle_data.next_vehicle_horizontal = side;
                if gp.client_version >= JavaMinecraftVersion::V_1_21_6 {
                    gp.physics.is_sneaking = ki.shift;
                }
                gp.packet_state.known_input = ki;
                if ki.jump {
                    gp.packet_state.had_jump_input = true;
                }
                gp.checks.elytra.on_update_input(ki.jump, gp.client_version, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_setback_perm);
            }
        }
        id if id == serverbound::play::PLAYER_COMMAND.0 => {
            if let Ok(pkt) = SPlayerCommand::read(&mut slice, &read_ver) {
                let action_name = match pkt.action {
                    pumpkin_protocol::java::server::play::Action::StartSneaking => {
                        if gp.client_version < JavaMinecraftVersion::V_1_21_6 {
                            gp.physics.is_sneaking = true;
                        }
                        "start_sneaking"
                    }
                    pumpkin_protocol::java::server::play::Action::StopSneaking => {
                        if gp.client_version < JavaMinecraftVersion::V_1_21_6 {
                            gp.physics.is_sneaking = false;
                        }
                        "stop_sneaking"
                    }
                    pumpkin_protocol::java::server::play::Action::LeaveBed => "leave_bed",
                    pumpkin_protocol::java::server::play::Action::StartSprinting => {
                        gp.physics.is_sprinting = true;
                        gp.checks.sprint.on_start_sprinting();
                        gp.checks.packetorder.processor.sprinting = gp.entities.self_entity.riding.is_none();
                        "start_sprinting"
                    }
                    pumpkin_protocol::java::server::play::Action::StopSprinting => {
                        gp.physics.is_sprinting = false;
                        gp.checks.packetorder.processor.sprinting = gp.entities.self_entity.riding.is_none();
                        "stop_sprinting"
                    }
                    pumpkin_protocol::java::server::play::Action::StartHorseJump => {
                        if gp.checks.vehicle.on_horse_jump(&gp.entities, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm) {
                            cancel = true;
                        } else if let Some(vid) = gp.entities.self_entity.riding
                            && gp.vehicle_data.pending_jumps.len() < 20
                        {
                            gp.vehicle_data.pending_jumps.push_back((pkt.jump_boost.0, vid));
                        }
                        "start_horse_jump"
                    }
                    pumpkin_protocol::java::server::play::Action::StopHorseJump => "stop_horse_jump",
                    pumpkin_protocol::java::server::play::Action::OpenVehicleInventory => {
                        gp.checks.packetorder.processor.opening_inventory = true;
                        "open_vehicle_inventory"
                    }
                    pumpkin_protocol::java::server::play::Action::StartFlyingElytra => {
                        let can_glide = gp.physics.can_glide(&gp.inventory);
                        let ec = gp.checks.elytra.on_start_gliding(
                            &gp.physics,
                            &gp.entities,
                            gp.packet_state.known_input.jump,
                            can_glide,
                            &mut gp.pending_flags,
                            gp.disable_grim,
                            gp.experimental_checks,
                            gp.no_setback_perm,
                            gp.no_modify_perm,
                        );
                        // Verbatim `PacketEntityAction.java:53-78`:
                        // `on_ground || last_on_ground` or `!can_glide` triggers force-resync;
                        // check-only cancellations cancel + resync gliding state (setback deferred to `take_pending_setback`).
                        if gp.physics.on_ground || gp.physics.last_on_ground {
                            cancel = true;
                            gp.resync_gliding_state(effects);
                            gp.execute_setback(false, true, base_cd, effects);
                        } else if ec {
                            cancel = true;
                            gp.resync_gliding_state(effects);
                        } else if gp.client_version >= JavaMinecraftVersion::V_1_15 {
                            if can_glide {
                                gp.physics.is_gliding = true;
                                gp.physics.point_three.is_gliding = true;
                            } else {
                                cancel = true;
                                gp.resync_gliding_state(effects);
                                gp.execute_setback(false, true, base_cd, effects);
                            }
                        }
                        "start_flying_elytra"
                    }
                };
                cancel |= gp.checks.badpackets.on_entity_action(
                    pkt.entity_id.0,
                    gp.entity_id,
                    action_name,
                    pkt.jump_boost.0,
                    gp.physics.is_in_bed,
                    gp.entities.self_entity.riding.is_some(),
                    gp.camera.is_self(),
                    &mut gp.pending_flags,
                    gp.disable_grim,
                    gp.experimental_checks,
                    gp.no_setback_perm,
                    gp.no_modify_perm,
                );
            }
        }
        id if id == serverbound::play::PLAYER_ABILITIES.0 => {
            if let Ok(pkt) = SPlayerAbilities::read(&mut slice, &read_ver) {
                let claiming_fly = (pkt.flags & 0x02) != 0;
                if gp.checks.badpackets.on_abilities(claiming_fly, gp.physics.can_fly, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm) {
                    cancel = true;
                } else {
                    gp.physics.is_flying = claiming_fly && gp.physics.can_fly;
                }
            }
        }
        id if id == serverbound::play::ATTACK.0 => {
            if let Ok(pkt) = SAttack::read(&mut slice, &read_ver) {
                handle_attack(gp, cfg, flag_cfg, pkt.entity_id.0, &mut cancel);
            }
        }
        id if id == serverbound::play::INTERACT.0 => {
            if let Ok(pkt) = SInteract::read(&mut slice, &read_ver) {
                let cursor = pkt.target_position.map(Vec3d::from_pumpkin);
                let is_attack = pkt.r#type.0 == 1;
                if read_ver < JavaMinecraftVersion::V_26_1 && pkt.r#type.0 == 0 {
                    // Pre-26.1 clients send both Interact (0) and InteractAt (2); ignore duplicate 0,
                    // except `PacketPlayerAttack.java:54-58`: interacting with a horse in <=1.13
                    // forces client-side rotation sync to the horse.
                    if gp.client_version <= JavaMinecraftVersion::V_1_13
                        && gp
                            .entities
                            .get_entity(pkt.entity_id.0)
                            .is_some_and(|e| e.kind == crate::entities::EntityKind::Horse)
                    {
                        gp.packet_state.horse_interact_caused_forced_rotation = true;
                    }
                } else if is_attack {
                    handle_attack(gp, cfg, flag_cfg, pkt.entity_id.0, &mut cancel);
                } else {
                    let is_offhand = pkt.hand.is_some_and(|h| h.0 == 1);
                    cancel |= gp.checks.combat.on_entity_interact(
                        pkt.entity_id.0,
                        cursor,
                        Some(pkt.sneaking),
                        gp.entity_id,
                        gp.camera.is_self(),
                        gp.client_version,
                        &gp.entities,
                        &mut gp.pending_flags,
                        gp.disable_grim,
                        gp.experimental_checks,
                        gp.no_modify_perm,
                    );
                    if !gp.disable_grim {
                        let eyes = gp.physics.eye_heights(&gp.entities);
                        let blocked = gp.setback.block_offsets || gp.setback.is_pending_setback();
                        let smoothed_ping = gp.tx.smoothed_ping_ms();
                        let high_ping_margin = if smoothed_ping > po.high_ping_threshold_ms {
                            let ratio = ((smoothed_ping - po.high_ping_threshold_ms) as f64 / 200.0).clamp(0.0, 1.0);
                            po.high_ping_reach_lenience * ratio
                        } else {
                            0.0
                        };
                        let hand_item = if is_offhand {
                            gp.inventory.off_hand()
                        } else {
                            gp.inventory.held_item()
                        };
                        cancel |= gp.checks.combat.queue_attack(
                            pkt.entity_id.0,
                            Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z),
                            &eyes,
                            hand_item.attack_range,
                            matches!(gp.gamemode, GameMode::Creative | GameMode::Spectator),
                            gp.entities.self_entity.riding.is_some(),
                            gp.client_version,
                            gp.physics.movement_threshold(),
                            !gp.packet_state.did_last_movement_include_position || gp.physics.can_skip_ticks(),
                            !gp.packet_state.did_last_last_movement_include_position || gp.physics.can_skip_ticks(),
                            &gp.entities,
                            gp.disable_grim,
                            gp.no_modify_perm,
                            blocked,
                            high_ping_margin,
                        );
                    }
                    let rowing = crate::checks::multiactions::MultiActionsChecks::is_rowing_boat(
                        &gp.entities,
                        gp.vehicle_data.was_vehicle_switch,
                        gp.vehicle_data.next_vehicle_forward,
                        gp.vehicle_data.next_vehicle_horizontal,
                    );
                    cancel |= gp.checks.multiactions.on_use_or_interact_while_rowing(
                        "interact",
                        rowing,
                        gp.client_version,
                        &mut gp.pending_flags,
                        gp.disable_grim,
                        gp.experimental_checks,
                        gp.no_modify_perm,
                    );
                    cancel |= gp.checks.packetorder.on_interact_hand(
                        pkt.entity_id.0,
                        is_offhand,
                        cursor.is_some(),
                        pkt.sneaking,
                        gp.client_version,
                        &mut gp.pending_flags,
                        gp.disable_grim,
                        gp.experimental_checks,
                        gp.no_modify_perm,
                    );
                }
            }
        }
        id if id == serverbound::play::SWING.0 => {
            if let Ok(pkt) = SSwingArm::read(&mut slice, &read_ver) {
                gp.attack_cooldown_ticks = 0;
                gp.checks.packetorder.on_swing(pkt.hand.0 == 0);
                gp.checks.breaking.on_animation();
                let held_name = pumpkin_data::item::Item::from_id(gp.inventory.held_item().item_id)
                    .map_or("", |i| i.registry_key);
                gp.checks.breaking.on_update_fast_break_damage(
                    &gp.entities,
                    gp.gamemode == GameMode::Creative,
                    held_name,
                    gp.physics.eye_in_water_current,
                    gp.physics.on_ground,
                    gp.client_version,
                );
                cancel |= gp.checks.multiactions.on_swing(&gp.packet_state, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
            }
        }
        id if id == serverbound::play::SET_CARRIED_ITEM.0 => {
            if let Ok(pkt) = SSetHeldItem::read(&mut slice, &read_ver) {
                let slot = i32::from(pkt.slot);
                cancel |= gp.checks.badpackets.on_held_slot(slot, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                gp.checks.packetorder.on_slot_change(&mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_setback_perm);
                if (0..=8).contains(&slot) {
                    if slot != gp.packet_state.last_slot_selected {
                        gp.attack_cooldown_ticks = 0;
                    }
                    gp.packet_state.last_slot_selected = slot;
                    gp.inventory.start_of_tick_stack = gp.inventory.held_item().clone();
                    gp.inventory.selected_slot = slot as usize;
                    if cfg.reset_item_usage_on_slot_change {
                        gp.packet_state.set_slowed_by_using_item(false);
                    }
                }
            }
        }
        id if id == serverbound::play::PLAYER_ACTION.0 => {
            if let Ok(pkt) = SPlayerAction::read(&mut slice, &read_ver)
                && let Some(action) = DiggingAction::from_i32(pkt.status.0)
            {
                let seq = pkt.sequence.0;
                cancel |= gp.checks.crash.on_sequence(seq, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
                cancel |= gp.checks.badpackets.on_non_dig_action(action, pkt.position.0.x, pkt.position.0.y, pkt.position.0.z, pkt.face, seq, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                cancel |= gp.checks.packetorder.on_digging_action(action, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_setback_perm, gp.no_modify_perm);
                if action == DiggingAction::SpearJab {
                    if let Some(min_charge) = gp.inventory.held_item().min_attack_charge {
                        cancel |= gp.checks.combat.on_fast_stab(1.0, min_charge as f32 / 1000.0, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                    }
                } else if action == DiggingAction::ReleaseItemInUse || action == DiggingAction::CancelUseItem {
                    gp.packet_state.set_slowed_by_using_item(false);
                    gp.packet_state.slowed_by_using_item_transaction = gp.tx.last_received_id();
                } else if matches!(action, DiggingAction::StartedDigging | DiggingAction::CancelledDigging | DiggingAction::FinishedDigging) {
                    cancel |= gp.checks.badpackets.check_sequence(seq, gp.client_version, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                    let raw_state_id = gp.world.get_block_state_id(pkt.position.0.x, pkt.position.0.y, pkt.position.0.z);
                    let state_id = gp
                        .world
                        .resolve_predicted_air_to_server_block(pkt.position.0.x, pkt.position.0.y, pkt.position.0.z)
                        .unwrap_or(raw_state_id);
                    let mut ctx = BlockBreakContext {
                        position: pkt.position,
                        face_id: pkt.face,
                        face: BlockDirection::from_index(pkt.face),
                        action,
                        sequence: seq,
                        state_id,
                        cancelled: cancel,
                        mining_start_damage: None,
                    };
                    let eyes = gp.physics.eye_heights(&gp.entities);
                    let in_vehicle = gp.entities.self_entity.riding.is_some();
                    let wearing_boots = gp.physics.wearing_leather_boots(&gp.inventory, in_vehicle);
                    let held_name = pumpkin_data::item::Item::from_id(gp.inventory.held_item().item_id)
                        .map_or("", |i| i.registry_key);
                    gp.checks.breaking.on_block_break(
                        &mut ctx,
                        &gp.world,
                        Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z),
                        gp.physics.last_y,
                        gp.physics.yaw,
                        gp.physics.pitch,
                        gp.physics.last_yaw,
                        gp.physics.last_pitch,
                        &eyes,
                        &gp.entities,
                        held_name,
                        gp.physics.eye_in_water_current,
                        gp.physics.on_ground,
                        gp.physics.is_sneaking,
                        wearing_boots,
                        gp.physics.fall_distance,
                        gp.client_version,
                        gp.gamemode == GameMode::Creative,
                        in_vehicle,
                        gp.camera.is_self(),
                        gp.tx.transaction_ping_ms(),
                        &gp.physics.trig,
                        &mut gp.pending_flags,
                        gp.disable_grim,
                        gp.experimental_checks,
                        gp.no_modify_perm,
                    );
                    cancel |= gp.checks.multiactions.on_block_break(action, &gp.packet_state, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                    cancel |= ctx.cancelled;
                    if !cancel {
                        // Predict block break into `CompensatedWorld` on `FinishedDigging` or instant-break
                        // `StartedDigging` (`CheckManagerListener.java:935-968`) so walking into a freshly
                        // mined block never false-flags `Phase` / `Simulation`!
                        let instant_break = action == DiggingAction::StartedDigging
                            && (gp.gamemode == GameMode::Creative
                                || ctx.state_id.to_block().hardness == 0.0_f32
                                || ctx.mining_start_damage.is_some_and(|d| d >= 1.0));
                        if action == DiggingAction::FinishedDigging || instant_break {
                            let ppos = Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z);
                            gp.world.start_predicting();
                            let _ = gp.world.update_block(
                                pkt.position.0.x,
                                pkt.position.0.y,
                                pkt.position.0.z,
                                pumpkin_data::BlockStateId::AIR,
                                ppos,
                            );
                            gp.world.stop_predicting(seq);
                            gp.block_history.add(crate::data::BlockModification {
                                old_state: state_id,
                                new_state: pumpkin_data::BlockStateId::AIR,
                                location: pkt.position,
                                tick: gp.current_tick,
                                cause: crate::data::BlockModCause::StartDigging,
                            });
                        }
                        gp.queued_breaks.push_back(ctx);
                    }
                }
            }
        }
        id if id == serverbound::play::USE_ITEM_ON.0 => {
            if let Ok(pkt) = SUseItemOn::read(&mut slice, &read_ver) {
                let seq = pkt.sequence.0;
                cancel |= gp.checks.crash.on_sequence(seq, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
                cancel |= gp.checks.badpackets.check_sequence(seq, gp.client_version, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                cancel |= gp.checks.packetorder.on_use_or_place(true, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                let hand = if pkt.hand.0 == 1 { Hand::OffHand } else { Hand::MainHand };
                let held_item_id = if hand == Hand::OffHand {
                    gp.inventory.off_hand().item_id
                } else {
                    gp.inventory.held_item().item_id
                };
                let ppos = Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z);
                let toggled_openable = !cancel
                    && (!gp.physics.is_sneaking || held_item_id == 0)
                    && gp.world.tick_openable(
                        pkt.position.0.x,
                        pkt.position.0.y,
                        pkt.position.0.z,
                        seq,
                        ppos,
                    );
                if !toggled_openable {
                    let ctx = BlockPlaceContext {
                        position: pkt.position,
                        face_id: pkt.face.0,
                        face: u8::try_from(pkt.face.0).ok().and_then(BlockDirection::from_index),
                        hand,
                        cursor: Vec3d::new(f64::from(pkt.cursor_pos.x), f64::from(pkt.cursor_pos.y), f64::from(pkt.cursor_pos.z)),
                        inside_block: pkt.inside_block,
                        sequence: seq,
                        against_state_id: gp.world.get_block_state_id(pkt.position.0.x, pkt.position.0.y, pkt.position.0.z),
                        item_id: held_item_id,
                        is_block: true,
                        cancelled: cancel,
                        replace_clicked: false,
                    };
                    cancel |= gp.queue_place_context(ctx);
                }
            }
        }
        id if id == serverbound::play::USE_ITEM.0 => {
            if let Ok(pkt) = SUseItem::read(&mut slice, &read_ver) {
                cancel |= gp.checks.crash.on_sequence(pkt.sequence.0, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
                cancel |= gp.checks.badpackets.check_sequence(pkt.sequence.0, gp.client_version, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                gp.checks.badpackets.on_use_item_rot(
                    pkt.yaw,
                    pkt.pitch,
                    gp.physics.yaw,
                    gp.physics.pitch,
                    gp.camera.is_self(),
                    gp.physics.can_skip_ticks(),
                    gp.client_version,
                    &mut gp.pending_flags,
                    gp.disable_grim,
                    gp.experimental_checks,
                );
                let rowing = crate::checks::multiactions::MultiActionsChecks::is_rowing_boat(
                    &gp.entities,
                    gp.vehicle_data.was_vehicle_switch,
                    gp.vehicle_data.next_vehicle_forward,
                    gp.vehicle_data.next_vehicle_horizontal,
                );
                cancel |= gp.checks.multiactions.on_use_or_interact_while_rowing(
                    "use",
                    rowing,
                    gp.client_version,
                    &mut gp.pending_flags,
                    gp.disable_grim,
                    gp.experimental_checks,
                    gp.no_modify_perm,
                );
                cancel |= gp.checks.packetorder.on_use_or_place(false, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                let hand = if pkt.hand.0 == 1 { Hand::OffHand } else { Hand::MainHand };
                gp.packet_state.item_in_use_hand = hand;
                let item = if hand == Hand::OffHand {
                    gp.inventory.off_hand()
                } else {
                    gp.inventory.held_item()
                };
                if is_slowing_usable_item(item, gp.physics.food) {
                    gp.packet_state.set_slowed_by_using_item(true);
                    gp.packet_state.slowed_by_using_item_transaction = gp.tx.last_received_id();
                } else {
                    if !cancel {
                        gp.inventory.predict_use_item_equip(hand == Hand::OffHand);
                    }
                    if cfg.reset_item_usage_on_item_use {
                        gp.packet_state.set_slowed_by_using_item(false);
                    }
                }
            }
        }
        id if id == serverbound::play::PADDLE_BOAT.0 => {
            if let Ok(pkt) = SPaddleBoat::read(&mut slice, &read_ver) {
                cancel |= gp.checks.vehicle.on_paddle_boat(
                    pkt.left_paddle,
                    pkt.right_paddle,
                    gp.packet_state.known_input,
                    gp.vehicle_data.next_vehicle_forward,
                    gp.vehicle_data.next_vehicle_horizontal,
                    gp.client_version,
                    &gp.entities,
                    &mut gp.pending_flags,
                    gp.disable_grim,
                    gp.experimental_checks,
                    gp.no_modify_perm,
                );
            }
        }
        id if id == serverbound::play::CONTAINER_CLICK.0 => {
            // Read header fields directly so both 1.21.4 (full Slot) and 1.21.5..=26.4.1 (HashedSlot) decode cleanly.
            if let (Ok(sync_id), Ok(_revision), Ok(slot), Ok(button), Ok(mode)) = (
                slice.get_container_id(&read_ver),
                slice.get_var_int(),
                slice.get_i16_be(),
                slice.get_i8(),
                slice.get_var_int(),
            ) {
                cancel |= gp.checks.crash.on_click_window(sync_id.0, mode.0, button, i32::from(slot), &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
                cancel |= gp.checks.badpackets.on_window_click(mode.0, button, sync_id.0, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                cancel |= gp.checks.multiactions.on_inventory_click(&gp.physics, &gp.packet_state, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                if !cancel {
                    gp.inventory.predict_container_click(sync_id.0, slot, button, mode.0);
                }
            }
        }
        id if id == serverbound::play::CONTAINER_CLOSE.0 => {
            if let Ok(_pkt) = SCloseContainer::read(&mut slice, &read_ver) {
                gp.checks.multiactions.on_inventory_close(&gp.physics, &gp.packet_state, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
                gp.inventory.open_window_id = 0;
                gp.inventory.cursor = TrackedItem::EMPTY;
            }
        }
        id if id == serverbound::play::SET_CREATIVE_MODE_SLOT.0 => {
            if let Ok(slot) = slice.get_i16_be() {
                cancel |= gp.checks.crash.on_creative_slot(gp.gamemode == GameMode::Creative, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
                if !cancel
                    && gp.gamemode == GameMode::Creative
                    && let Some(item) =
                        crate::outbound::decode_item_stack_versioned(&mut slice, read_ver, true)
                {
                    gp.inventory.predict_creative_slot(slot, item);
                }
            }
        }
        id if id == serverbound::play::BUNDLE_ITEM_SELECTED.0 => {
            if let Ok(pkt) = SBundleItemSelected::read(&mut slice, &read_ver) {
                cancel |= gp.checks.crash.on_bundle_select(pkt.selected_item_index.0, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
            }
        }
        id if id == serverbound::play::COMMAND_SUGGESTION.0 => {
            if let Ok(pkt) = SCommandSuggestion::read(&mut slice, &read_ver) {
                let gm_blocks = gp.gamemode == GameMode::Creative && gp.entities.self_entity.op_level >= 2;
                cancel |= gp.checks.crash.on_tab_complete(pkt.command, gm_blocks, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                cancel |= gp.checks.misc.on_tab_complete(pkt.command, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
            }
        }
        id if id == serverbound::play::CHAT.0 => {
            if let Ok(pkt) = SChatMessage::read(&mut slice, &read_ver) {
                cancel |= gp.checks.misc.on_chat_or_command(false, false, pkt.message, &gp.physics, &gp.packet_state, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
            }
        }
        id if id == serverbound::play::CHAT_COMMAND.0 => {
            if let Ok(pkt) = SChatCommand::read(&mut slice, &read_ver) {
                cancel |= gp.checks.misc.on_chat_or_command(true, false, pkt.command, &gp.physics, &gp.packet_state, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
            }
        }
        id if id == serverbound::play::CHAT_COMMAND_SIGNED.0 => {
            if let Ok(pkt) = SChatCommandSigned::read(&mut slice, &read_ver) {
                cancel |= gp.checks.misc.on_chat_or_command(true, true, pkt.command, &gp.physics, &gp.packet_state, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
            }
        }
        id if id == serverbound::play::CLIENT_COMMAND.0 => {
            if let Ok(pkt) = SClientCommand::read(&mut slice, &read_ver)
                && pkt.action_id.0 == 0
            {
                gp.checks.badpackets.on_perform_respawn(gp.entities.self_entity.is_dead, gp.packet_state.shows_death_screen, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
            }
        }
        id if id == serverbound::play::CLIENT_INFORMATION.0 => {
            if let Ok(pkt) = SClientInformationPlay::read(&mut slice, &read_ver) {
                let _ = gp.checks.crash.on_view_distance(pkt.view_distance, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
                gp.checks.misc.chat_hidden = pkt.chat_mode.0 == 2;
            }
        }
        id if id == serverbound::play::RENAME_ITEM.0 => {
            if let Ok(pkt) = SRenameItem::read(&mut slice, &read_ver) {
                cancel |= gp.checks.misc.on_rename_item(pkt.item_name, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
            }
        }
        id if id == serverbound::play::EDIT_BOOK.0 => {
            if let Ok(pkt) = SEditBook::read(&mut slice, &read_ver) {
                let pages: Vec<String> = pkt.pages.into_iter().map(str::to_owned).collect();
                cancel |= gp.checks.misc.on_edit_book(&pages, pkt.title, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
            }
        }
        id if id == serverbound::play::TELEPORT_TO_ENTITY.0 => {
            cancel |= gp.checks.badpackets.on_spectate(false, gp.gamemode == GameMode::Spectator, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
        }
        id if id == serverbound::play::SPECTATOR_ACTION.0 => {
            if let Ok(pkt) = SSpectateEntity::read(&mut slice, &read_ver) {
                cancel |= gp.checks.badpackets.on_spectate(true, gp.gamemode == GameMode::Spectator, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks, gp.no_modify_perm);
                let target_id = if read_ver <= JavaMinecraftVersion::V_26_1 {
                    Some(pkt.target.0)
                } else {
                    pkt.target_entity_id()
                };
                if gp.gamemode == GameMode::Spectator && let Some(tid) = target_id {
                    handle_attack(gp, cfg, flag_cfg, tid, &mut cancel);
                }
            }
        }
        id if id == serverbound::play::CUSTOM_PAYLOAD.0 => {
            if let Ok(pkt) = SCustomPayload::read(&mut slice, &read_ver)
                && pkt.channel == "minecraft:brand"
            {
                let broadcast = gp
                    .checks
                    .misc
                    .on_brand_payload(pkt.data, &cfg.client_brand.ignored_clients);
                gp.brand.clone_from(&gp.checks.misc.brand);
                if let Some(brand) = broadcast {
                    let msg = cfg
                        .messages
                        .client_brand_format
                        .replace("%prefix%", &cfg.messages.prefix)
                        .replace("%player%", &gp.name)
                        .replace("%brand%", &brand);
                    let (targets, log_console) = state.alerts.collect_brand();
                    effects.push(SideEffect::BroadcastBrand {
                        targets,
                        log_console,
                        message: msg,
                    });
                }
            }
        }
        _ => {}
    }

    let is_pong = pid == serverbound::play::PONG.0;
    if cancel {
        out.cancelled = true;
        if !is_pong {
            gp.on_packet_cancel(&cfg.messages.disconnect_closed, effects);
        }
    }
    gp.flush_flags(
        &state.alerts,
        &state.datastore,
        &state.discord,
        cfg.alerts.proxy_send,
        &cfg.messages.prefix,
        &cfg.messages.experimental_symbol,
        flag_cfg,
        effects,
    );
    if let Some(force_resync) = gp.pending_sim_setback.take()
        && !gp.enforcement_punished
    {
        gp.execute_setback(!force_resync, force_resync, base_cd, effects);
    }
    out
}

fn handle_attack(
    gp: &mut GrimPlayer,
    cfg: &crate::config::GrimConfig,
    flag_cfg: &FlagConfig,
    entity_id: i32,
    cancel: &mut bool,
) {
    if cfg.reset_item_usage_on_attack {
        gp.packet_state.set_slowed_by_using_item(false);
    }
    let rowing = crate::checks::multiactions::MultiActionsChecks::is_rowing_boat(
        &gp.entities,
        gp.vehicle_data.was_vehicle_switch,
        gp.vehicle_data.next_vehicle_forward,
        gp.vehicle_data.next_vehicle_horizontal,
    );
    *cancel |= gp.checks.combat.on_entity_interact(
        entity_id,
        None,
        None,
        gp.entity_id,
        gp.camera.is_self(),
        gp.client_version,
        &gp.entities,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_modify_perm,
    );
    *cancel |= gp.checks.packetorder.on_attack(
        gp.gamemode == GameMode::Spectator,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_modify_perm,
    );
    *cancel |= gp.checks.multiactions.on_attack(
        &gp.packet_state,
        rowing,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_modify_perm,
    );
    let eyes = gp.physics.eye_heights(&gp.entities);
    let blocked = gp.setback.block_offsets
        || gp.setback.is_pending_setback();
    let po = &flag_cfg.ping_optimization;
    let smoothed_ping = gp.tx.smoothed_ping_ms();
    let high_ping_margin = if smoothed_ping > po.high_ping_threshold_ms {
        let ratio = ((smoothed_ping - po.high_ping_threshold_ms) as f64 / 200.0).clamp(0.0, 1.0);
        po.high_ping_reach_lenience * ratio
    } else {
        0.0
    };
    *cancel |= gp.checks.combat.queue_attack(
        entity_id,
        Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z),
        &eyes,
        gp.inventory.held_item().attack_range,
        matches!(gp.gamemode, GameMode::Creative | GameMode::Spectator),
        gp.entities.self_entity.riding.is_some(),
        gp.client_version,
        gp.physics.movement_threshold(),
        !gp.packet_state.did_last_movement_include_position || gp.physics.can_skip_ticks(),
        !gp.packet_state.did_last_last_movement_include_position || gp.physics.can_skip_ticks(),
        &gp.entities,
        gp.disable_grim,
        gp.no_modify_perm,
        blocked,
        high_ping_margin,
    );
    if !*cancel
        && gp.entities.self_entity.attributes.attack_damage.get() > 0.0
        && let Some((is_living, kind, can_hit)) = gp
            .entities
            .entity_map
            .get(&entity_id)
            .map(|e| (e.is_living, e.kind, e.can_hit()))
    {
        // Mirror `PacketPlayerAttack.java`:
        // - Non-sprinting hits (including vanilla jump-crits) NEVER slow the client.
        // - On `Player` and hittable non-living entities (boats/minecarts/end crystals),
        //   force `min_attack_slow = 1` when `last_sprinting && cooldown > 0.9`
        //   (catching KeepSprint cheats), or allow optional `max_attack_slow` otherwise.
        // - On ordinary living mobs (`Zombie`, `Cow`, `Slime`, etc.), vanilla `LivingEntity#hurtClient`
        //   returns `false` on the client so it does not force slowdown; allow optional
        //   `max_attack_slow` only while `last_sprinting` so neither unslowed nor slowed clients flag.
        let should_force_slow_target =
            (!is_living && can_hit) || kind == crate::entities::EntityKind::Player;
        if gp.physics.last_sprinting {
            if should_force_slow_target {
                let sufficient_cooldown = gp.attack_cooldown_min_progress(0.5_f32) > 0.9_f32;
                if sufficient_cooldown {
                    gp.physics.min_attack_slow = 1;
                    gp.physics.max_attack_slow = 1;
                } else if gp.physics.max_attack_slow == 0
                    || gp.entities.self_entity.attributes.attack_speed.get() >= 16.0
                {
                    gp.physics.max_attack_slow += 1;
                }
            } else if can_hit {
                gp.physics.max_attack_slow = gp.physics.max_attack_slow.max(1);
            }
        }
    }
    if gp.gamemode != GameMode::Spectator {
        gp.attack_cooldown_ticks = 0;
    }
}

fn run_tick_reach(gp: &mut GrimPlayer) {
    let eyes = gp.physics.eye_heights(&gp.entities);
    gp.checks.combat.tick_reach(
        gp.physics.yaw,
        gp.physics.pitch,
        gp.physics.last_yaw,
        gp.physics.last_pitch,
        &eyes,
        gp.client_version,
        gp.physics.movement_threshold(),
        &gp.entities,
        &gp.physics.trig,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
    );
}

#[allow(clippy::too_many_arguments)]
fn run_flying(
    gp: &mut GrimPlayer,
    effects: &mut Vec<SideEffect>,
    cfg: &crate::config::GrimConfig,
    flag_cfg: &FlagConfig,
    new_pos: Option<Vec3d>,
    new_rot: Option<(f32, f32)>,
    on_ground: bool,
    is_teleport: bool,
    accept: Option<crate::data::TeleportAcceptData>,
) {
    let has_pos = new_pos.is_some();
    if !is_teleport {
        gp.attack_cooldown_ticks = gp.attack_cooldown_ticks.saturating_add(1);
    }
    gp.physics.server_opened_inventory_this_tick = false;
    gp.checks.badpackets.on_flying(
        has_pos,
        is_teleport,
        gp.entities.self_entity.riding.is_some(),
        gp.client_version,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
    );
    if !is_teleport {
        let p = new_pos.unwrap_or_else(|| Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z));
        gp.checks.badpackets.on_flying_v(
            has_pos,
            gp.physics.can_skip_ticks(),
            gp.physics.uncertainty.last_teleport_ticks.has_occurred_since(1),
            gp.physics.x,
            gp.physics.y,
            gp.physics.z,
            p.x,
            p.y,
            p.z,
            gp.physics.movement_threshold(),
            gp.client_version,
            &mut gp.pending_flags,
            gp.disable_grim,
            gp.experimental_checks,
        );
    }
    gp.checks.packetorder.on_tick_packet(true, false, is_teleport, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
    gp.checks.elytra.on_tick_reset(gp.camera.is_self(), is_teleport);
    gp.checks.elytra.on_non_input_tick(
        gp.packet_state.known_input.jump,
        gp.client_version,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_setback_perm,
    );
    gp.checks.multiactions.on_tick_reset();
    gp.checks.breaking.on_tick_reset(&mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
    gp.checks.scaffolding.on_tick_reset();
    gp.checks.combat.on_tick_reset();
    gp.checks.badpackets.on_tick_reset(gp.camera.is_self());
    gp.checks.vehicle.last_tick_vehicle_id = gp.entities.self_entity.riding;

    if !gp.physics.is_flying {
    }

    let in_vehicle = gp.entities.self_entity.riding.is_some();
    let wearing_boots = gp.physics.wearing_leather_boots(&gp.inventory, in_vehicle);
    // Only pop foot KB/explosions here; vehicle KB/explosions pop in `MOVE_VEHICLE` (`CheckManagerListener.java:535-547`).
    if !in_vehicle {
        gp.checks.velocity.pop_pending_for_movement(gp.entity_id, gp.tx.last_received_id());
    }

    if !has_pos && !gp.physics.is_flying && gp.gamemode != GameMode::Spectator {
        let _ = gp.checks.prediction.on_no_fall_packet(
            on_ground,
            false,
            gp.setback.block_offsets,
            gp.setback.inside_unloaded_chunk(&gp.world, gp.physics.x, gp.physics.z, gp.tx.last_received_id(), gp.disable_grim),
            &gp.physics,
            &gp.world,
            &gp.entities,
            in_vehicle,
            wearing_boots,
            gp.client_version,
            &mut gp.pending_flags,
            gp.disable_grim,
            gp.experimental_checks,
            gp.no_setback_perm,
            gp.no_modify_perm,
        );
    }

    if let Some((yaw, pitch)) = new_rot {
        let old_yaw = gp.physics.yaw;
        let old_pitch = gp.physics.pitch;
        gp.physics.last_yaw = old_yaw;
        gp.physics.last_pitch = old_pitch;
        gp.physics.yaw = yaw;
        gp.physics.pitch = pitch;
        let ru = RotationUpdate {
            old_yaw,
            old_pitch,
            new_yaw: yaw,
            new_pitch: pitch,
        };
        gp.checks.aim.on_rotation(
            ru,
            gp.physics.yaw,
            is_teleport,
            false,
            gp.entities.self_entity.riding.is_some(),
            gp.vehicle_data.was_vehicle_switch,
            gp.packet_state.horse_interact_caused_forced_rotation,
            &mut gp.pending_flags,
            gp.disable_grim,
            gp.experimental_checks,
        );
        gp.checks.scaffolding.on_rotation(ru, gp.checks.aim.delta_dots_yaw);
    }

    gp.checks.badpackets.on_tick_check_j(
        gp.physics.yaw,
        gp.physics.pitch,
        gp.physics.last_yaw,
        gp.physics.last_pitch,
        new_rot.is_some(),
        gp.camera.is_self(),
        gp.physics.can_skip_ticks(),
        gp.client_version,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
    );
    let held_name = pumpkin_data::item::Item::from_id(gp.inventory.held_item().item_id)
        .map_or("", |i| i.registry_key);
    gp.checks.breaking.on_update_fast_break_damage(
        &gp.entities,
        gp.gamemode == GameMode::Creative,
        held_name,
        gp.physics.eye_in_water_current,
        gp.physics.on_ground,
        gp.client_version,
    );
    run_tick_reach(gp);
    let eyes = gp.physics.eye_heights(&gp.entities);

    if let Some(pos) = new_pos {
        let clamped = pos.clamp_world();
        let from = Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z);
        gp.physics.last_x = from.x;
        gp.physics.last_y = from.y;
        gp.physics.last_z = from.z;
        gp.physics.x = clamped.x;
        gp.physics.y = clamped.y;
        gp.physics.z = clamped.z;
        gp.packet_state.last_claimed_position = clamped;
        gp.cooldown.tick(gp.tx.last_received_id());

        let (sb, td) = accept
            .map(|a| (a.setback, a.teleport_data))
            .unwrap_or((None, None));
        let mut pu = PositionUpdate {
            from,
            to: clamped,
            on_ground,
            setback: sb,
            teleport_data: td,
            is_teleport,
        };
        if gp.entities.self_entity.riding.is_none() {
            run_prediction(gp, effects, cfg, flag_cfg, &mut pu);
        } else if is_teleport {
            gp.physics.bounding_box = gp.physics.collision_box_for_player(
                &gp.entities,
                gp.physics.x,
                gp.physics.y,
                gp.physics.z,
            );
            gp.checks.prediction.phase_old_bb = gp.physics.bounding_box;
        }
    } else {
        // Verbatim `CheckManagerListener.java:805-855`:
        // On `!has_pos` (`MOVE_PLAYER_ROT` / `MOVE_PLAYER_STATUS_ONLY`), NEVER corrupt `client_velocity`
        // (doing `*= 0.546` or air gravity breaks floating in water/lava, mid-air, ice, slime, and wind charges!).
        gp.physics.uncertainty.last_point_three.reset();
        if !is_teleport
            && !gp.physics.is_flying
            && gp.gamemode != GameMode::Spectator
            && on_ground != gp.packet_state.packet_player_on_ground
            && gp.entities.self_entity.riding.is_none()
        {
            let can_hit_ground = crate::collisions::Collisions::slow_could_point_three_hit_ground_ex(
                &gp.world,
                gp.physics.x,
                gp.physics.y,
                gp.physics.z,
                gp.physics.movement_threshold(),
                gp.physics.is_sneaking,
                wearing_boots,
                gp.client_version,
            );
            let near_hard = gp
                .world
                .is_near_hard_entity_blocks(gp.physics.bounding_box.expand_uniform(4.0))
                || gp.entities.entity_map.values().any(|e| {
                    matches!(
                        e.kind,
                        crate::entities::EntityKind::Boat
                            | crate::entities::EntityKind::Shulker
                            | crate::entities::EntityKind::HappyGhast
                    ) && e
                        .possible_collision_boxes()
                        .is_collided(gp.physics.bounding_box.expand_uniform(4.0))
                });
            if (!can_hit_ground && !near_hard)
                || (gp.physics.client_velocity.y > 0.06
                    && !gp.physics.uncertainty.was_affected_by_stuck_speed())
            {
                gp.pending_sim_setback = Some(true);
            } else {
                gp.physics.last_on_ground = on_ground;
                gp.physics.on_ground = on_ground;
                gp.physics.client_claims_last_on_ground = on_ground;
                gp.physics.on_ground_uncertain = true;
            }
        }
        if gp.physics.is_sprinting != gp.physics.last_sprinting {
            gp.entities.has_sprinting_attribute_enabled = gp.physics.is_sprinting;
            gp.physics.last_sprinting = gp.physics.is_sprinting;
        }
        if gp.entities.self_entity.riding.is_none() {
            crate::prediction::PlayerBaseTick::update_player_pose(
                &mut gp.physics,
                &gp.world,
                &gp.entities,
                &gp.inventory,
            );
            gp.physics.was_sneaking = gp.physics.is_sneaking;
        }
    }
    gp.packet_state.had_jump_input = false;

    // Drain post-flying block break and place rotation checks
    let reach = gp.entities.self_entity.attributes.block_interaction_range.get();
    let ppos = Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z);
    let cam_self = gp.camera.is_self();
    let in_veh = gp.entities.self_entity.riding.is_some();
    while let Some(bb) = gp.queued_breaks.pop_front() {
        gp.checks.breaking.on_post_flying_break(
            &bb,
            ppos,
            gp.physics.yaw,
            gp.physics.pitch,
            gp.physics.last_yaw,
            gp.physics.last_pitch,
            &eyes,
            reach,
            cam_self,
            in_veh,
            &gp.physics.trig,
            &mut gp.pending_flags,
            gp.disable_grim,
            gp.experimental_checks,
        );
    }
    while let Some(bp) = gp.queued_places.pop_front() {
        gp.checks.scaffolding.on_post_flying_place(
            &bp,
            ppos,
            gp.physics.yaw,
            gp.physics.pitch,
            gp.physics.last_yaw,
            gp.physics.last_pitch,
            &eyes,
            reach,
            gp.physics.movement_threshold(),
            cam_self,
            in_veh,
            gp.client_version,
            &gp.physics.trig,
            &mut gp.pending_flags,
            gp.disable_grim,
            gp.experimental_checks,
        );
    }

    gp.packet_state.packet_player_on_ground = on_ground;
    gp.packet_state.did_last_last_movement_include_position = gp.packet_state.did_last_movement_include_position;
    gp.packet_state.did_last_movement_include_position = has_pos;
    gp.packet_state.did_send_movement_before_tick_end = !is_teleport;
    gp.packet_state.last_packet_was_teleport = false;
    gp.packet_state.horse_interact_caused_forced_rotation = false;
    gp.checks.vehicle.last_tick_vehicle_id = gp.entities.self_entity.riding;
}

fn run_prediction(
    gp: &mut GrimPlayer,
    _effects: &mut Vec<SideEffect>,
    cfg: &crate::config::GrimConfig,
    flag_cfg: &FlagConfig,
    pu: &mut PositionUpdate,
) {
    let po = &flag_cfg.ping_optimization;
    let cx = (gp.physics.x.floor() as i32) >> 4;
    let cz = (gp.physics.z.floor() as i32) >> 4;
    let lcx = (gp.physics.last_x.floor() as i32) >> 4;
    let lcz = (gp.physics.last_z.floor() as i32) >> 4;

    // Never simulate against fake air when the player's chunk has not yet been received/loaded,
    // but still enforce a blatant non-flying kinematic failsafe so unloaded chunks cannot bypass all checks.
    if po.exempt_unloaded_chunks
        && !pu.is_teleport
        && (!gp.world.is_chunk_loaded(cx, cz) || !gp.world.is_chunk_loaded(lcx, lcz))
    {
        let dx = gp.physics.x - gp.physics.last_x;
        let dy = gp.physics.y - gp.physics.last_y;
        let dz = gp.physics.z - gp.physics.last_z;
        let horiz = dx.hypot(dz);
        let impossible_unloaded = !gp.physics.is_flying
            && !gp.physics.is_gliding
            && gp.gamemode != GameMode::Spectator
            && !gp.in_movement_settle_grace(flag_cfg)
            && (horiz > 10.0 || dy > 4.0);
        if impossible_unloaded {
            let _ = gp.checks.prediction.simulation.flag(
                &mut gp.pending_flags,
                format!("unloaded_oob h={horiz:.2} dy={dy:.2}"),
                gp.disable_grim,
                gp.experimental_checks,
                true,
                gp.no_setback_perm,
            );
        }
        gp.physics.client_velocity = Vec3d::new(dx, dy, dz);
        gp.physics.last_on_ground = pu.on_ground;
        gp.physics.on_ground = pu.on_ground;
        gp.physics.bounding_box = gp.physics.collision_box_for_player(
            &gp.entities,
            gp.physics.x,
            gp.physics.y,
            gp.physics.z,
        );
        gp.checks.prediction.phase_old_bb = gp.physics.bounding_box;
        gp.setback.on_prediction_complete(
            false,
            !impossible_unloaded,
            Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z),
            gp.physics.client_velocity,
        );
        return;
    }

    let has_req_tick1 = gp.setback.required_setback.as_ref().is_some_and(|r| r.ticks_complete == 1);
    let req_vel = gp.setback.required_setback.as_ref().and_then(|r| r.velocity);
    let likely_kb = gp.checks.velocity.likely_kb.clone();
    let first_kb = gp.checks.velocity.first_bread_kb.clone();
    let likely_exp = gp.checks.velocity.likely_exp.clone();
    let first_exp = gp.checks.velocity.first_bread_exp.clone();
    let is_spec = gp.gamemode == GameMode::Spectator;

    let mut kb_updates = Vec::new();
    let mut exp_updates = Vec::new();
    let mut noslow_offsets = Vec::new();

    let kb_offset_to_flag = gp.checks.velocity.kb_offset_to_flag;
    let exp_offset_to_flag = gp.checks.velocity.exp_offset_to_flag;

    let mut outcome = MovementCheckRunner::check(
        &mut gp.physics,
        &mut gp.world,
        &mut gp.entities,
        &mut gp.packet_state,
        &mut gp.vehicle_data,
        &mut gp.fireworks,
        &gp.inventory,
        cfg,
        pu,
        gp.disable_grim,
        is_spec,
        gp.tx.last_received_id(),
        likely_kb.as_ref(),
        first_kb.as_ref(),
        likely_exp.as_ref(),
        first_exp.as_ref(),
        kb_offset_to_flag,
        exp_offset_to_flag,
        has_req_tick1,
        req_vel,
        &mut |o, fb| kb_updates.push((o, fb)),
        &mut |o, fb| exp_updates.push((o, fb)),
        &mut |o| noslow_offsets.push(o),
    );

    for (o, fb) in kb_updates {
        gp.checks.velocity.on_kb_analysis(o, fb);
    }
    for (o, fb) in exp_updates {
        gp.checks.velocity.on_exp_analysis(o, fb);
    }
    for o in noslow_offsets {
        gp.checks.prediction.on_no_slow_analysis(o);
    }

    let in_hard_settle = gp.in_join_or_respawn_grace(flag_cfg)
        || gp
            .setback
            .has_inflight_server_teleport(gp.tx.smoothed_ping_ms())
        || gp.setback.in_post_teleport_grace();
    let in_spike = gp.lag_spike_grace_ticks > 0;
    // Small offsets during a genuine network lag-spike burst are damped, while blatant
    // fly/speed hacks (`>= 0.75` blocks/tick) are never ignored.
    let in_settle = in_hard_settle || (in_spike && outcome.complete.offset < 0.75);
    if gp.setback.block_offsets || in_settle {
        outcome.complete.offset = 0.0;
    }

    let in_vehicle = gp.entities.self_entity.riding.is_some();
    let wearing_boots = gp.physics.wearing_leather_boots(&gp.inventory, in_vehicle);
    let self_dead = gp.entities.self_entity.is_dead;
    let block_offsets = gp.setback.block_offsets || in_settle;
    let last_tp = gp.packet_state.last_packet_was_teleport;
    let flags_before = gp.pending_flags.len();

    let sim_sb = gp.checks.prediction.on_offset(
        &mut outcome.complete,
        &mut gp.physics,
        gp.tx.smoothed_ping_ms(),
        po.high_ping_threshold_ms,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_setback_perm,
    );
    gp.checks.prediction.on_ground_spoof(
        &outcome.complete,
        &gp.physics,
        is_spec,
        in_vehicle,
        self_dead,
        block_offsets,
        last_tp,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_setback_perm,
        gp.no_modify_perm,
    );
    gp.checks.prediction.on_phase(
        &outcome.complete,
        &gp.physics,
        &gp.world,
        block_offsets,
        in_vehicle,
        wearing_boots,
        gp.client_version,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_setback_perm,
    );
    gp.checks.prediction.on_no_slow(
        &outcome.complete,
        gp.packet_state.is_slowed_by_using_item(),
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_setback_perm,
    );
    let vel_sb = gp.checks.velocity.on_prediction_complete(
        &outcome.complete,
        &gp.physics.predicted_velocity,
        self_dead,
        in_vehicle,
        gp.client_version,
        gp.physics.kb_point_three,
        gp.physics.exp_point_three,
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_setback_perm,
    );
    gp.checks.sprint.on_prediction_complete(
        &outcome.complete,
        &gp.physics,
        &gp.entities,
        gp.packet_state.is_slowed_by_using_item(),
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_setback_perm,
    );
    gp.checks.timer.on_prediction_complete(
        outcome.complete.checked && !in_settle,
        gp.physics.uncertainty.last_point_three.has_occurred_since(2),
        &mut gp.pending_flags,
        gp.disable_grim,
        gp.experimental_checks,
        gp.no_setback_perm,
    );
    // Verbatim `CompensatedFireworks.onPredictionComplete`: populate next-tick firework boost velocities!
    gp.fireworks.on_prediction_complete(
        gp.physics.is_gliding,
        gp.physics.yaw,
        gp.physics.pitch,
        &mut gp.physics.client_velocity,
        &mut gp.physics.trig,
    );
    let elytra_sb = gp.checks.elytra.take_pending_setback();
    if outcome.run_vehicle_c {
        let required_item_id = match gp.entities.riding_entity().map(|r| r.kind) {
            Some(crate::entities::EntityKind::Pig) => Some(pumpkin_data::item::Item::CARROT_ON_A_STICK.id),
            Some(crate::entities::EntityKind::Strider) => Some(pumpkin_data::item::Item::WARPED_FUNGUS_ON_A_STICK.id),
            _ => None,
        };
        let has_ctrl = required_item_id.is_none_or(|req| {
            gp.inventory.held_item().item_id == req || gp.inventory.off_hand().item_id == req
        });
        gp.checks.vehicle.on_vehicle_c(has_ctrl, &mut gp.pending_flags, gp.disable_grim, gp.experimental_checks);
    }

    // Step 27: Rotate end-of-tick state & tick `LastInstance` timers AFTER all post-prediction checks!
    MovementCheckRunner::finish_tick_rotation(
        &mut gp.physics,
        &gp.world,
        &mut gp.entities,
        &mut gp.packet_state,
        &mut gp.vehicle_data,
        &gp.inventory,
        &outcome,
    );

    let clean_tick = (outcome.complete.checked || gp.physics.is_flying || is_spec)
        && !gp.setback.block_offsets
        && !in_hard_settle
        && outcome.complete.offset < 0.02
        && gp.pending_flags.len() == flags_before;
    gp.setback.on_prediction_complete(
        outcome.complete.data.setback.is_some(),
        clean_tick,
        Vec3d::new(gp.physics.x, gp.physics.y, gp.physics.z),
        gp.physics.client_velocity,
    );
    if !in_settle {
        if outcome.trigger_force_resync {
            gp.pending_sim_setback = Some(true);
        } else if outcome.trigger_non_sim_setback || sim_sb || vel_sb || elytra_sb {
            gp.pending_sim_setback = Some(gp.pending_sim_setback.unwrap_or(false));
        }
    }
}

/// Verbatim `PacketPlayerSteer.tickPlayerWorld` for non-controlling passengers & minecarts.
fn tick_player_world_in_vehicle(gp: &mut GrimPlayer) {
    if gp.packet_state.received_steer_vehicle
        && let Some(vid) = gp.entities.self_entity.riding
    {
        let client_controlled = gp.entities.entity_map.get(&vid).is_some_and(|r| {
            let is_ctrl_kind = matches!(
                r.kind,
                crate::entities::EntityKind::Boat
                    | crate::entities::EntityKind::HappyGhast
                    | crate::entities::EntityKind::Horse
                    | crate::entities::EntityKind::Camel
                    | crate::entities::EntityKind::Nautilus
            );
            is_ctrl_kind && r.passengers.first().copied() == Some(gp.entity_id)
        });
        if client_controlled {
            return;
        }
        let _ = gp.world.tick_pistons_and_shulkers(gp.physics.bounding_box);
        gp.entities.tick_interpolations(false, gp.tx.last_received_id());
        gp.entities.tick_dashables();
        gp.vehicle_data.last_dummy = true;

        gp.checks.velocity.pop_pending_for_movement(vid, gp.tx.last_received_id());
        if let Some(ref fb) = gp.checks.velocity.first_bread_kb {
            gp.physics.client_velocity = fb.vector;
        }
        if let Some(ref kb) = gp.checks.velocity.likely_kb {
            gp.physics.client_velocity = kb.vector;
        }
        gp.checks.velocity.force_exempt();

        gp.physics.last_x = gp.physics.x;
        gp.physics.last_y = gp.physics.y;
        gp.physics.last_z = gp.physics.z;
        if let Some(r) = gp.entities.entity_map.get(&vid) {
            let vpos = r.possible_collision_boxes();
            gp.physics.x = (vpos.min_x + vpos.max_x) * 0.5;
            gp.physics.y = (vpos.min_y + vpos.max_y) * 0.5;
            gp.physics.z = (vpos.min_z + vpos.max_z) * 0.5;
        }
        if gp.physics.is_sprinting != gp.physics.last_sprinting {
            gp.entities.has_sprinting_attribute_enabled = gp.physics.is_sprinting;
        }
        gp.physics.last_sprinting = gp.physics.is_sprinting;
        if gp.client_version >= JavaMinecraftVersion::V_1_21_5 {
            gp.entities.has_sprinting_attribute_enabled = false;
        }
    }
    gp.packet_state.received_steer_vehicle = true;
}

/// Handle outbound Java play packet purely in memory, returning extra packets to inject right after.
/// Coalesces non-critical ping injections and tags extra-packet pings to eliminate wire spam & ordering races.
pub fn handle_outbound(
    state: &mut GrimRuntime,
    uuid: Uuid,
    packet_id: i32,
    raw_payload: &[u8],
) -> Vec<(i32, Vec<u8>)> {
    handle_outbound_with_opts(state, uuid, packet_id, raw_payload, true)
}

pub fn handle_outbound_with_opts(
    state: &mut GrimRuntime,
    uuid: Uuid,
    packet_id: i32,
    raw_payload: &[u8],
    client_supports_ping: bool,
) -> Vec<(i32, Vec<u8>)> {
    handle_outbound_for_version(
        state,
        uuid,
        packet_id,
        raw_payload,
        VERSION,
        client_supports_ping,
    )
}

/// Handle outbound Java play packet purely in memory across `1.21.4`..=`26.4.1`,
/// auto-detecting whether `pumpkinvia.wasm` ran before or after `grimac-pumpkin`.
pub fn handle_outbound_for_version(
    state: &mut GrimRuntime,
    uuid: Uuid,
    raw_packet_id: i32,
    raw_payload: &[u8],
    client_version: JavaMinecraftVersion,
    client_supports_ping: bool,
) -> Vec<(i32, Vec<u8>)> {
    let mut extra_packets = Vec::new();
    let Some(gp) = state.players.get_mut(&uuid) else {
        return extra_packets;
    };
    gp.client_version = client_version;
    gp.physics.client_version = client_version;
    gp.physics.trig.client_version = client_version;
    let is_first = gp.outbound_packets_seen == 0;
    gp.outbound_packets_seen = gp.outbound_packets_seen.saturating_add(1);

    if crate::protocol_compat::is_native_host_version(client_version) {
        gp.via_order = crate::protocol_compat::ViaOrder::Native;
    } else if gp.via_order == crate::protocol_compat::ViaOrder::Unknown {
        let detected = crate::protocol_compat::detect_outbound_via_order(
            client_version,
            raw_packet_id,
            raw_payload.len(),
            is_first,
        );
        if detected != crate::protocol_compat::ViaOrder::Unknown {
            gp.via_order = detected;
        }
    }

    let (pid, wire_ver) = match gp.via_order {
        crate::protocol_compat::ViaOrder::ViaBeforeGrim => {
            let Some(host_id) =
                crate::protocol_compat::remap_cb_to_host(client_version, raw_packet_id)
            else {
                return extra_packets;
            };
            (host_id, client_version)
        }
        crate::protocol_compat::ViaOrder::Native
        | crate::protocol_compat::ViaOrder::GrimBeforeVia
        | crate::protocol_compat::ViaOrder::HostTranslated
        | crate::protocol_compat::ViaOrder::Unknown => (raw_packet_id, VERSION),
    };

    let min_ping_ms = state.flag_config.ping_optimization.min_ping_interval_ms;
    let push_critical_ping = |gp: &GrimPlayer, out: &mut Vec<(i32, Vec<u8>)>| {
        if client_supports_ping && let Some((ping_id, ping_payload)) = gp.build_extra_ping_packet() {
            out.push((ping_id, ping_payload));
        }
    };
    let push_coalesced_ping = |gp: &GrimPlayer, out: &mut Vec<(i32, Vec<u8>)>| {
        if client_supports_ping
            && !gp.tx.can_coalesce_ping(min_ping_ms)
            && let Some((ping_id, ping_payload)) = gp.build_extra_ping_packet()
        {
            out.push((ping_id, ping_payload));
        }
    };
    let push_entity_move_ping = |gp: &GrimPlayer, out: &mut Vec<(i32, Vec<u8>)>| {
        if client_supports_ping && gp.tx.last_sent_id() == gp.tx.last_received_id() {
            push_critical_ping(gp, out);
        } else {
            push_coalesced_ping(gp, out);
        }
    };
    let mut payload = raw_payload;

    match pid {
        id if id == clientbound::play::PING.0 => {
            if let Ok(tx_id) = payload.get_i32_be() {
                let valid = gp.tx.on_send_transaction(tx_id);
                gp.packet_state.last_server_trans_was_valid = valid;
            }
        }
        id if id == clientbound::play::KEEP_ALIVE.0 => {
            if let Ok(ka_id) = payload.get_i64_be() {
                gp.checks.badpackets.on_server_keepalive(ka_id);
                gp.checks.packetorder.on_server_keepalive(ka_id, gp.tx.last_sent_id());
                push_critical_ping(gp, &mut extra_packets);
            }
        }
        id if id == clientbound::play::PLAYER_POSITION.0 => {
            if let Ok(tp_id) = payload.get_var_int()
                && let (Ok(x), Ok(y), Ok(z), Ok(dx), Ok(dy), Ok(dz), Ok(yaw), Ok(pitch), Ok(mask)) = (
                    payload.get_f64_be(),
                    payload.get_f64_be(),
                    payload.get_f64_be(),
                    payload.get_f64_be(),
                    payload.get_f64_be(),
                    payload.get_f64_be(),
                    payload.get_f32_be(),
                    payload.get_f32_be(),
                    payload.get_i32_be(),
                )
            {
                let mut rf = RelativeFlags(0);
                for (bit, flag) in [
                    (PositionFlag::X, RelativeFlags::X),
                    (PositionFlag::Y, RelativeFlags::Y),
                    (PositionFlag::Z, RelativeFlags::Z),
                    (PositionFlag::YRot, RelativeFlags::YAW),
                    (PositionFlag::XRot, RelativeFlags::PITCH),
                    (PositionFlag::DeltaX, RelativeFlags::DELTA_X),
                    (PositionFlag::DeltaY, RelativeFlags::DELTA_Y),
                    (PositionFlag::DeltaZ, RelativeFlags::DELTA_Z),
                ] {
                    if (mask & (1 << (bit as u32))) != 0 {
                        rf = rf.or(flag);
                    }
                }
                let tx_id = gp.tx.last_sent_id();
                gp.setback.add_sent_teleport(
                    Vec3d::new(x, y, z),
                    yaw,
                    pitch,
                    Some(Vec3d::new(dx, dy, dz)),
                    tx_id,
                    rf,
                    true,
                    tp_id.0,
                );
                push_critical_ping(gp, &mut extra_packets);
            }
        }
        id if id == clientbound::play::MOVE_VEHICLE.0 => {
            if let (Ok(x), Ok(y), Ok(z), Ok(_yaw), Ok(_pitch)) = (
                payload.get_f64_be(),
                payload.get_f64_be(),
                payload.get_f64_be(),
                payload.get_f32_be(),
                payload.get_f32_be(),
            ) {
                push_critical_ping(gp, &mut extra_packets);
                let tx_id = gp.tx.last_sent_id();
                gp.vehicle_data
                    .vehicle_teleports
                    .push_back((tx_id, Vec3d::new(x, y, z)));
            }
        }
        id if id == clientbound::play::SET_ENTITY_MOTION.0 => {
            if let Some((ent_id, vel)) =
                crate::outbound::decode_set_entity_motion_versioned(&mut payload, wire_ver)
            {
                let target_id = gp.entities.server_player_vehicle.unwrap_or(gp.entity_id);
                if ent_id == target_id {
                    let tx = gp.tx.last_sent_id();
                    gp.checks.velocity.add_knockback_versioned(
                        ent_id,
                        tx,
                        gp.setback.is_sending_setback,
                        vel,
                        client_version,
                    );
                    push_critical_ping(gp, &mut extra_packets);
                }
            }
        }
        id if id == clientbound::play::BLOCK_UPDATE.0 => {
            if let (Ok(pos), Ok(state_var)) = (payload.get_block_pos(&wire_ver), payload.get_var_int()) {
                // Send/coalesce ping BEFORE reading `tx` so server block changes (e.g. falling
                // sand/gravel on Soul Sand or spawn protection rejects) never apply 1 RTT early!
                push_entity_move_ping(gp, &mut extra_packets);
                let tx = gp.tx.last_sent_id();
                let state_id = crate::protocol_compat::remap_block_state_to_host(
                    wire_ver,
                    state_var.0 as u16,
                );
                gp.schedule_or_apply(
                    tx,
                    LatencyTask::WorldBlock {
                        x: pos.0.x,
                        y: pos.0.y,
                        z: pos.0.z,
                        state_id,
                    },
                );
            }
        }
        id if id == clientbound::play::BLOCK_EVENT.0 => {
            if let Some(ev) = crate::outbound::decode_block_event_versioned(&mut payload, wire_ver) {
                push_entity_move_ping(gp, &mut extra_packets);
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::BlockEvent { ev, tx_sent: tx });
            }
        }
        id if id == clientbound::play::FORGET_LEVEL_CHUNK.0 => {
            if let (Ok(cz), Ok(cx)) = (payload.get_i32_be(), payload.get_i32_be()) {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::UnloadChunk { cx, cz });
            }
        }
        id if id == clientbound::play::PLAYER_ABILITIES.0 => {
            if let Ok(flags) = payload.get_i8() {
                let fly_speed = payload.get_f32_be().ok();
                let can_fly = (flags & 0x04) != 0;
                let is_flying = (flags & 0x02) != 0;
                // When granting flight (`false -> true`), schedule at the pre-packet tx so an immediate
                // client fly toggle cannot race `BadPacketsI`; otherwise ping first so revocation/toggles
                // apply strictly after the client receives `PLAYER_ABILITIES`.
                let tx = if can_fly && !gp.physics.can_fly {
                    let prev_tx = gp.tx.last_sent_id();
                    push_critical_ping(gp, &mut extra_packets);
                    prev_tx
                } else {
                    push_critical_ping(gp, &mut extra_packets);
                    gp.tx.last_sent_id()
                };
                gp.schedule_or_apply(
                    tx,
                    LatencyTask::SetAbilities {
                        can_fly,
                        is_flying,
                        fly_speed,
                    },
                );
            }
        }
        id if id == clientbound::play::SET_HEALTH.0 => {
            if let (Ok(health), Ok(food)) = (payload.get_f32_be(), payload.get_var_int()) {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(if food.0 == 20 { tx } else { tx + 1 }, LatencyTask::SetFood(food.0));
                gp.schedule_or_apply(if health <= 0.0 { tx } else { tx + 1 }, LatencyTask::SetDead(health <= 0.0));
                if health <= 0.0 {
                    push_critical_ping(gp, &mut extra_packets);
                } else {
                    push_coalesced_ping(gp, &mut extra_packets);
                }
            }
        }
        id if id == clientbound::play::SET_BORDER_SIZE.0 => {
            if let Ok(diam) = payload.get_f64_be() {
                gp.world.border.set_size(diam);
            }
        }
        id if id == clientbound::play::SET_BORDER_CENTER.0 => {
            if let (Ok(x), Ok(z)) = (payload.get_f64_be(), payload.get_f64_be()) {
                gp.world.border.center_x = x;
                gp.world.border.center_z = z;
            }
        }
        id if id == clientbound::play::SET_BORDER_LERP_SIZE.0 => {
            if let (Ok(old_d), Ok(new_d), Ok(speed)) = (payload.get_f64_be(), payload.get_f64_be(), payload.get_var_long()) {
                let speed_ticks = if wire_ver <= JavaMinecraftVersion::V_1_21_9 {
                    speed.0 / 50
                } else {
                    speed.0
                };
                gp.world
                    .border
                    .set_lerp_for_version(old_d, new_d, speed_ticks, gp.client_version);
            }
        }
        id if id == clientbound::play::GAME_EVENT.0 => {
            if let (Ok(ev), Ok(val)) = (payload.get_u8(), payload.get_f32_be()) {
                let tx = gp.tx.last_sent_id();
                match ev {
                    1 => gp.schedule_or_apply(tx, LatencyTask::SetRaining(true)),
                    2 => gp.schedule_or_apply(tx, LatencyTask::SetRaining(false)),
                    3 => {
                        let gm = match val as i32 {
                            1 => GameMode::Creative,
                            2 => GameMode::Adventure,
                            3 => GameMode::Spectator,
                            _ => GameMode::Survival,
                        };
                        gp.schedule_or_apply(tx, LatencyTask::SetGameMode(gm));
                    }
                    7 => gp.schedule_or_apply(tx, LatencyTask::SetRaining(val > 0.2)),
                    11 => gp.schedule_or_apply(tx, LatencyTask::SetShowsDeathScreen(val == 0.0)),
                    _ => {}
                }
            }
        }
        id if id == clientbound::play::OPEN_SCREEN.0 => {
            if let (Ok(win_id), Ok(wtype)) = (payload.get_var_int(), payload.get_var_int()) {
                gp.checks.badpackets.p_container_id = win_id.0;
                gp.checks.badpackets.p_container_type = wtype.0;
                let is_lectern = wtype.0 == pumpkin_data::screen::WindowType::Lectern as i32;
                gp.checks.crash.d_is_lectern = is_lectern;
                if is_lectern {
                    gp.checks.crash.d_lectern_id = win_id.0;
                }
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::SetServerOpenedInventory(true));
                gp.schedule_or_apply(tx, LatencyTask::SetSlowedByUsingItem(false));
            }
        }
        id if id == clientbound::play::BLOCK_CHANGED_ACK.0 => {
            if gp.world.has_pending_predictions()
                && let Ok(seq) = payload.get_var_int()
            {
                // Verbatim `CompensatedWorld.handlePredictionConfirmation`: ping BEFORE scheduling!
                push_critical_ping(gp, &mut extra_packets);
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::ConfirmPrediction(seq.0));
            }
        }
        id if id == clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0 => {
            let tx = gp.tx.last_sent_id();
            if let Some(col) = crate::outbound::decode_chunk_column_versioned(
                &mut payload,
                gp.world.min_height,
                gp.world.max_height,
                tx,
                wire_ver,
            ) {
                gp.schedule_or_apply(tx, LatencyTask::LoadChunk(col));
            }
        }
        id if id == clientbound::play::SECTION_BLOCKS_UPDATE.0 => {
            if let Some(updates) = crate::outbound::decode_section_blocks_update_versioned(&mut payload, wire_ver) {
                push_entity_move_ping(gp, &mut extra_packets);
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::MultiBlockUpdate(updates));
            }
        }
        id if id == clientbound::play::ADD_ENTITY.0 => {
            if let Some(spawn) = crate::outbound::decode_spawn_entity_versioned(&mut payload, wire_ver) {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::SpawnEntity(spawn));
            }
        }
        id if id == clientbound::play::MOVE_ENTITY_POS.0 => {
            if let Some(mv) = crate::outbound::decode_entity_pos_delta_versioned(&mut payload, false, wire_ver) {
                let apply_tx = gp.tx.last_sent_id();
                push_entity_move_ping(gp, &mut extra_packets);
                let confirm_tx = if client_supports_ping { apply_tx + 1 } else { apply_tx };
                gp.schedule_or_apply(apply_tx, LatencyTask::MoveEntityDelta { mv, confirm_tx });
            }
        }
        id if id == clientbound::play::MOVE_ENTITY_POS_ROT.0 => {
            if let Some(mv) = crate::outbound::decode_entity_pos_delta_versioned(&mut payload, true, wire_ver) {
                let apply_tx = gp.tx.last_sent_id();
                push_entity_move_ping(gp, &mut extra_packets);
                let confirm_tx = if client_supports_ping { apply_tx + 1 } else { apply_tx };
                gp.schedule_or_apply(apply_tx, LatencyTask::MoveEntityDelta { mv, confirm_tx });
            }
        }
        id if id == clientbound::play::MOVE_ENTITY_ROT.0 => {
            if let Some((entity_id, yaw, pitch, _on_ground)) =
                crate::outbound::decode_entity_rot_versioned(&mut payload, wire_ver)
            {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(
                    tx,
                    LatencyTask::RotateEntity {
                        entity_id,
                        yaw,
                        pitch,
                    },
                );
            }
        }
        id if id == clientbound::play::TELEPORT_ENTITY.0 => {
            if let Some(tp) = crate::outbound::decode_teleport_entity(&mut payload) {
                let apply_tx = gp.tx.last_sent_id();
                push_entity_move_ping(gp, &mut extra_packets);
                let confirm_tx = if client_supports_ping { apply_tx + 1 } else { apply_tx };
                gp.schedule_or_apply(apply_tx, LatencyTask::TeleportEntity { tp, confirm_tx });
            }
        }
        id if id == clientbound::play::ENTITY_POSITION_SYNC.0 => {
            if let Some(sync) = crate::outbound::decode_entity_position_sync_versioned(&mut payload, wire_ver) {
                let apply_tx = gp.tx.last_sent_id();
                push_entity_move_ping(gp, &mut extra_packets);
                let confirm_tx = if client_supports_ping { apply_tx + 1 } else { apply_tx };
                gp.schedule_or_apply(apply_tx, LatencyTask::SyncEntityPos { sync, confirm_tx });
            }
        }
        id if id == clientbound::play::REMOVE_ENTITIES.0 => {
            if let Some(ids) = crate::outbound::decode_remove_entities(&mut payload) {
                let tx = gp.tx.last_sent_id();
                let has_fw = ids.iter().any(|id| gp.fireworks.has_firework(*id));
                gp.schedule_or_apply(tx, LatencyTask::RemoveEntities(ids.clone()));
                if has_fw {
                    // Verbatim `PacketEntityReplication.java:445-467`: remove fireworks at `tx + 1` with sync ping!
                    push_critical_ping(gp, &mut extra_packets);
                    gp.schedule_or_apply(tx + 1, LatencyTask::RemoveFireworks(ids));
                } else {
                    gp.schedule_or_apply(tx, LatencyTask::RemoveFireworks(ids));
                }
            }
        }
        id if id == clientbound::play::SET_PASSENGERS.0 => {
            if let Some((vehicle_id, passengers)) =
                crate::outbound::decode_set_passengers(&mut payload)
            {
                // Verbatim `PacketEntityReplication.handleMountVehicle` + `GrimPlayer.handleMountVehicle`:
                let was_in_vehicle = gp.entities.server_player_vehicle == Some(vehicle_id);
                let in_this_vehicle = passengers.contains(&gp.entity_id);
                if in_this_vehicle && !was_in_vehicle {
                    gp.entities.server_player_vehicle = Some(vehicle_id);
                    let should_zero_vel = gp.entities.entity_map.get(&vehicle_id).is_some_and(|v| {
                        matches!(
                            v.kind,
                            crate::entities::EntityKind::Boat
                                | crate::entities::EntityKind::Horse
                                | crate::entities::EntityKind::Pig
                                | crate::entities::EntityKind::Strider
                                | crate::entities::EntityKind::Camel
                                | crate::entities::EntityKind::HappyGhast
                                | crate::entities::EntityKind::Nautilus
                        )
                    });
                    if should_zero_vel {
                        let pkt = CEntityVelocity::new(
                            VarInt(vehicle_id),
                            pumpkin_util::math::vector3::Vector3::new(0.0, 0.0, 0.0),
                        );
                        let mut vel_buf = Vec::with_capacity(12);
                        if pkt.write_packet_data(&mut vel_buf, &client_version).is_ok() {
                            extra_packets.push((clientbound::play::SET_ENTITY_MOTION.0, vel_buf));
                        }
                    }
                } else if !in_this_vehicle && was_in_vehicle {
                    gp.entities.server_player_vehicle = None;
                }
                if was_in_vehicle || in_this_vehicle {
                    // Ping BEFORE reading `tx` so mount/dismount never applies before the client receives it!
                    push_critical_ping(gp, &mut extra_packets);
                }
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(
                    tx,
                    LatencyTask::SetPassengers {
                        vehicle_id,
                        passengers,
                    },
                );
            }
        }
        id if id == clientbound::play::UPDATE_ATTRIBUTES.0 => {
            if let Some((entity_id, attrs)) =
                crate::outbound::decode_update_attributes_versioned(&mut payload, wire_ver)
            {
                if entity_id == gp.entity_id
                    || gp.entities.server_player_vehicle == Some(entity_id)
                {
                    push_critical_ping(gp, &mut extra_packets);
                }
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::UpdateAttributes { entity_id, attrs });
            }
        }
        id if id == clientbound::play::UPDATE_MOB_EFFECT.0 => {
            if let Some((entity_id, effect_id, amplifier, _duration, _flags)) =
                crate::outbound::decode_update_mob_effect_versioned(&mut payload, wire_ver)
            {
                if entity_id == gp.entity_id {
                    push_critical_ping(gp, &mut extra_packets);
                }
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(
                    tx,
                    LatencyTask::UpdateMobEffect {
                        entity_id,
                        effect_id,
                        amplifier,
                    },
                );
            }
        }
        id if id == clientbound::play::REMOVE_MOB_EFFECT.0 => {
            if let Some((entity_id, effect_id)) =
                crate::outbound::decode_remove_mob_effect_versioned(&mut payload, wire_ver)
            {
                if entity_id == gp.entity_id {
                    push_critical_ping(gp, &mut extra_packets);
                }
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::RemoveMobEffect { entity_id, effect_id });
            }
        }
        id if id == clientbound::play::ADD_ENTITY_MOTION.0 => {
            if let Some((entity_id, impulse)) =
                crate::outbound::decode_add_entity_motion(&mut payload)
                && !impulse.is_zero()
            {
                let target_id = if client_version < JavaMinecraftVersion::V_26_4 {
                    gp.entity_id
                } else {
                    gp.entities.server_player_vehicle.unwrap_or(gp.entity_id)
                };
                if entity_id == target_id {
                    let tx = gp.tx.last_sent_id();
                    gp.checks
                        .velocity
                        .add_explosion(tx, gp.setback.is_sending_setback, impulse);
                    push_critical_ping(gp, &mut extra_packets);
                }
            }
        }
        id if id == clientbound::play::EXPLODE.0 => {
            if let Some(exp) = crate::outbound::decode_explode_versioned(&mut payload, wire_ver)
                && let Some(impulse) = exp.knockback
                && !impulse.is_zero()
            {
                let tx = gp.tx.last_sent_id();
                gp.checks
                    .velocity
                    .add_explosion(tx, gp.setback.is_sending_setback, impulse);
                push_critical_ping(gp, &mut extra_packets);
            } else {
                push_coalesced_ping(gp, &mut extra_packets);
            }
        }
        id if id == clientbound::play::SET_ENTITY_DATA.0 => {
            if let Some((entity_id, patch)) =
                crate::outbound::decode_entity_metadata_flags_versioned(&mut payload, wire_ver)
                && patch.has_any()
            {
                if entity_id == gp.entity_id {
                    push_critical_ping(gp, &mut extra_packets);
                    let tx = gp.tx.last_sent_id();
                    gp.schedule_or_apply(
                        tx,
                        LatencyTask::SetMetadataFlags {
                            is_gliding: patch.is_gliding,
                            is_swimming: patch.is_swimming,
                            is_sprinting: patch.is_sprinting,
                            has_gravity: patch.has_gravity,
                            frozen_ticks: patch.frozen_ticks,
                            is_riptide: patch.is_riptide,
                            active_use: patch.active_use,
                            sleeping_pos: patch.sleeping_pos,
                            marked_tx: tx,
                        },
                    );
                    if let Some(hp) = patch.health {
                        gp.schedule_or_apply(
                            if hp <= 0.0 { tx } else { tx + 1 },
                            LatencyTask::SetDead(hp <= 0.0),
                        );
                    }
                } else if patch.health.is_some()
                    || patch.slime_size.is_some()
                    || patch.attached_entity_id.is_some()
                {
                    let is_self_fw = patch.attached_entity_id == Some(gp.entity_id);
                    // Read `tx` BEFORE pushing the post-packet sync ping so firework attachment
                    // opens immediately on the `SET_ENTITY_DATA` packet (sandwich: [tx_before .. tx_after_remove]).
                    let tx = gp.tx.last_sent_id();
                    if is_self_fw {
                        push_critical_ping(gp, &mut extra_packets);
                    }
                    gp.schedule_or_apply(
                        tx,
                        LatencyTask::UpdateEntityMetadata {
                            entity_id,
                            health: patch.health,
                            slime_size: patch.slime_size,
                            attached_entity_id: patch.attached_entity_id,
                        },
                    );
                }
            }
        }
        id if id == clientbound::play::INITIALIZE_BORDER.0 => {
            if let Some(border) = crate::outbound::decode_initialize_border_versioned(&mut payload, wire_ver) {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::InitBorder(border));
            }
        }
        id if id == clientbound::play::LOGIN.0 => {
            if let Some((entity_id, min_y, height, fast_lava, gamemode)) =
                crate::outbound::decode_login_dimension_full_versioned(&mut payload, wire_ver)
            {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(
                    tx,
                    LatencyTask::SetDimension {
                        entity_id: Some(entity_id),
                        min_y,
                        height,
                        fast_lava,
                        gamemode,
                        data_kept: 0,
                        is_respawn: false,
                    },
                );
            }
            push_critical_ping(gp, &mut extra_packets);
        }
        id if id == clientbound::play::RESPAWN.0 => {
            if let Some((min_y, height, fast_lava, gamemode, data_kept)) =
                crate::outbound::decode_respawn_full_versioned(&mut payload, wire_ver)
            {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(
                    tx,
                    LatencyTask::SetDimension {
                        entity_id: None,
                        min_y,
                        height,
                        fast_lava,
                        gamemode,
                        data_kept,
                        is_respawn: true,
                    },
                );
                push_critical_ping(gp, &mut extra_packets);
            }
        }
        id if id == clientbound::play::SET_CAMERA.0 => {
            if let Some(cam_id) = crate::outbound::decode_set_camera(&mut payload) {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::SetCamera(cam_id));
                push_coalesced_ping(gp, &mut extra_packets);
            }
        }
        id if id == clientbound::play::SET_PLAYER_INVENTORY.0 => {
            if let Some((slot, item)) = crate::outbound::decode_set_player_inventory_versioned(&mut payload, wire_ver) {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(
                    tx,
                    LatencyTask::SetInventorySlot {
                        window_id: 0,
                        state_id: gp.inventory.state_id,
                        slot,
                        direct: true,
                        item,
                    },
                );
            }
        }
        id if id == clientbound::play::CONTAINER_SET_SLOT.0 => {
            if let Some((window_id, state_id, slot, item)) =
                crate::outbound::decode_set_container_slot_versioned(&mut payload, wire_ver)
            {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(
                    tx,
                    LatencyTask::SetInventorySlot {
                        window_id,
                        state_id,
                        slot: i32::from(slot),
                        direct: false,
                        item,
                    },
                );
            }
        }
        id if id == clientbound::play::CONTAINER_SET_CONTENT.0 => {
            if let Some((window_id, state_id, items)) =
                crate::outbound::decode_set_container_content_versioned(&mut payload, wire_ver)
            {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(
                    tx,
                    LatencyTask::SetInventoryContent {
                        window_id,
                        state_id,
                        items,
                    },
                );
            }
        }
        id if id == clientbound::play::CONTAINER_CLOSE.0 => {
            let tx = gp.tx.last_sent_id();
            gp.schedule_or_apply(tx, LatencyTask::CloseContainer);
        }
        id if id == clientbound::play::SET_HELD_SLOT.0 => {
            if let Some(slot) = crate::outbound::decode_set_held_slot(&mut payload) {
                let tx = gp.tx.last_sent_id();
                gp.schedule_or_apply(tx, LatencyTask::SetHeldSlot(slot));
            }
        }
        _ => {}
    }
    extra_packets
}
