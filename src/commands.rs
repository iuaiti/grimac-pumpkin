//! Calcite `calcite_v1` `/uac` and `/grim` command suite ported from GrimAC.
//!
//! All commands register under `"global"` scope (running in `SCOPE_SERVER` via `whole_world`)
//! so both in-game staff and the server console / RCON can invoke them seamlessly.

use std::collections::HashMap;

use grimac_core::config::GrimConfig;
use grimac_core::datastore::ViolationRecord;
use grimac_core::flag_config::FlagConfig;
use grimac_core::latency::now_nanos;
use grimac_core::protocol_compat;
use grimac_core::punishment::AlertManager;
use pumpkin_util::GameMode;

use crate::calcite_abi::{
    CalciteLocation, HostCtx, PERM_NOBODY, PERM_OP_2, PROTOCOL_STATE_PLAY,
};
use crate::nbt::{self, CommandSource, Tag};
use crate::{CONFIG_FILE, FLAGS_FILE, with_state};

const PERM_PREFIX: &str = "uac";

/// Subcommand dispatch selector registered with `calcite_v1_command_register`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubKind {
    Help,
    Version,
    Alerts,
    Verbose,
    Brands,
    List,
    Reload,
    Debug,
    Flags,
    Spectate,
    StopSpectating,
    Profile,
    Perf,
    Log,
    HistoryPlayer,
    HistoryCopy,
    HistoryMigrate,
    Dump,
    SendAlert,
    TestWebhook,
}

/// Register every `uac.*` permission node in Calcite during `on_load`.
pub fn register_permissions(ctx: HostCtx) {
    let defs: &[(&str, u32)] = &[
        ("uac.help", PERM_OP_2),
        ("uac.alerts", PERM_OP_2),
        ("uac.verbose", PERM_OP_2),
        ("uac.brand", PERM_OP_2),
        ("uac.list", PERM_OP_2),
        ("uac.reload", PERM_OP_2),
        ("uac.debug", PERM_OP_2),
        ("uac.spectate", PERM_OP_2),
        ("uac.profile", PERM_OP_2),
        ("uac.perf", PERM_OP_2),
        ("uac.log", PERM_OP_2),
        ("uac.history", PERM_OP_2),
        ("uac.dump", PERM_OP_2),
        ("uac.flags", PERM_OP_2),
        ("uac.sendalert", PERM_OP_2),
        ("uac.testwebhook", PERM_OP_2),
        ("uac.exempt", PERM_NOBODY),
        ("uac.nosetback", PERM_NOBODY),
        ("uac.nomodifypacket", PERM_NOBODY),
    ];

    for &(node, default) in defs {
        if let Err(code) = ctx.permission_register(node, default) {
            ctx.log_warn(&format!(
                "[UAC] Could not register permission {node} (status={code})"
            ));
        }
    }
}

/// Register `/uac` and `/grim` Brigadier command paths during `on_load`.
#[must_use]
pub fn register_all(ctx: HostCtx) -> HashMap<u64, SubKind> {
    let mut map = HashMap::new();

    for root in ["uac", "grim"] {
        let mut reg = |path: &[&str],
                       args: Vec<Tag>,
                       optional_from: i32,
                       perm: &str,
                       help: &str,
                       kind: SubKind| {
            let spec = nbt::build_command_spec(path, args, optional_from, perm, "global", help);
            match ctx.command_register(&spec) {
                Ok(handle) => {
                    map.insert(handle, kind);
                }
                Err(code) => {
                    ctx.log_warn(&format!(
                        "[UAC] Could not register command /{} (status={code}: {})",
                        path.join(" "),
                        ctx.last_error()
                    ));
                }
            }
        };

        reg(
            &[root],
            Vec::new(),
            0,
            "uac.help",
            "Show UAC anticheat commands.",
            SubKind::Help,
        );
        reg(
            &[root, "help"],
            Vec::new(),
            0,
            "uac.help",
            "Show UAC anticheat command usage.",
            SubKind::Help,
        );
        reg(
            &[root, "version"],
            Vec::new(),
            0,
            "uac.help",
            "Show UAC version and supported Minecraft protocols.",
            SubKind::Version,
        );
        reg(
            &[root, "alerts"],
            Vec::new(),
            0,
            "uac.alerts",
            "Toggle anticheat violation alerts.",
            SubKind::Alerts,
        );
        reg(
            &[root, "verbose"],
            Vec::new(),
            0,
            "uac.verbose",
            "Toggle verbose anticheat alerts.",
            SubKind::Verbose,
        );
        reg(
            &[root, "brands"],
            Vec::new(),
            0,
            "uac.brand",
            "Toggle client brand notifications.",
            SubKind::Brands,
        );
        reg(
            &[root, "list"],
            Vec::new(),
            0,
            "uac.list",
            "List players currently tracked by UAC.",
            SubKind::List,
        );
        reg(
            &[root, "reload"],
            Vec::new(),
            0,
            "uac.reload",
            "Reload config.toml and flags.toml from plugins/uac/.",
            SubKind::Reload,
        );
        reg(
            &[root, "debug"],
            vec![nbt::build_arg_spec("player", "word", Vec::new(), false)],
            0,
            "uac.debug",
            "Show live prediction & protocol debug info for a player.",
            SubKind::Debug,
        );
        reg(
            &[root, "flags"],
            vec![nbt::build_arg_spec("flag", "word", Vec::new(), false)],
            0,
            "uac.flags",
            "Inspect flags.toml thresholds and rules.",
            SubKind::Flags,
        );
        reg(
            &[root, "spectate"],
            vec![nbt::build_arg_spec("player", "word", Vec::new(), false)],
            1,
            "uac.spectate",
            "Spectate a suspected player.",
            SubKind::Spectate,
        );
        reg(
            &[root, "stopspectating"],
            Vec::new(),
            0,
            "uac.spectate",
            "Stop spectating and restore previous gamemode & position.",
            SubKind::StopSpectating,
        );
        reg(
            &[root, "profile"],
            vec![nbt::build_arg_spec("player", "word", Vec::new(), false)],
            1,
            "uac.profile",
            "Show a player's UAC anticheat profile.",
            SubKind::Profile,
        );
        reg(
            &[root, "perf"],
            Vec::new(),
            0,
            "uac.perf",
            "Show UAC runtime & datastore statistics.",
            SubKind::Perf,
        );
        reg(
            &[root, "log"],
            vec![nbt::build_arg_spec(
                "page",
                "integer",
                vec![("min", Tag::Int(1))],
                false,
            )],
            0,
            "uac.log",
            "Show recent anticheat violation records.",
            SubKind::Log,
        );
        reg(
            &[root, "history"],
            vec![
                nbt::build_arg_spec("player", "word", Vec::new(), false),
                nbt::build_arg_spec("page", "integer", vec![("min", Tag::Int(1))], false),
            ],
            1,
            "uac.history",
            "Show violation history for a player.",
            SubKind::HistoryPlayer,
        );
        reg(
            &[root, "history", "copy"],
            vec![nbt::build_arg_spec("file", "word", Vec::new(), false)],
            1,
            "uac.history",
            "Export violation history to a JSONL file in plugins/uac/.",
            SubKind::HistoryCopy,
        );
        reg(
            &[root, "history", "migrate"],
            vec![nbt::build_arg_spec("file", "word", Vec::new(), false)],
            1,
            "uac.history",
            "Import violation history from a JSONL file in plugins/uac/.",
            SubKind::HistoryMigrate,
        );
        reg(
            &[root, "dump"],
            Vec::new(),
            0,
            "uac.dump",
            "Dump current UAC runtime configuration as JSON.",
            SubKind::Dump,
        );
        reg(
            &[root, "sendalert"],
            vec![nbt::build_arg_spec(
                "message",
                "greedy_string",
                Vec::new(),
                false,
            )],
            1,
            "uac.sendalert",
            "Broadcast a manual UAC staff alert.",
            SubKind::SendAlert,
        );
        reg(
            &[root, "testwebhook"],
            Vec::new(),
            0,
            "uac.testwebhook",
            "Validate and preview the configured Discord webhook payload.",
            SubKind::TestWebhook,
        );
    }

    map
}

fn reply(ctx: HostCtx, msg: &str) {
    let _ = ctx.command_reply_text(msg, false);
}

fn reply_err(ctx: HostCtx, msg: &str) {
    let _ = ctx.command_reply_text(msg, true);
}

fn check_perm(ctx: HostCtx, sender: CommandSource, prefix: &str, short_node: &str) -> bool {
    let node = if short_node.contains('.') {
        short_node.to_owned()
    } else {
        format!("{PERM_PREFIX}.{short_node}")
    };
    match sender {
        CommandSource::Console | CommandSource::Rcon => true,
        CommandSource::Player(handle) => {
            let allowed = ctx
                .player_uuid(handle)
                .ok()
                .is_some_and(|uuid| crate::is_staff_op(ctx, uuid, handle, &node));
            if allowed {
                true
            } else {
                reply_err(ctx, &format!("{prefix} Missing permission: {node}"));
                false
            }
        }
    }
}

fn sanitize_data_filename(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.starts_with('.')
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn format_records(
    prefix: &str,
    header: &str,
    items: &[ViolationRecord],
    page: usize,
    total: usize,
    per_page: usize,
) -> String {
    let total_pages = total.div_ceil(per_page).max(1);
    let mut lines = vec![format!(
        "{prefix} {header} (page {page}/{total_pages}, {total} total):"
    )];
    if items.is_empty() {
        lines.push("  (no records)".to_owned());
    } else {
        for r in items {
            lines.push(format!(
                "  [{}] {} failed {} (vl={} ping={}ms) {}",
                r.timestamp_ms, r.player_name, r.check_name, r.vl, r.ping_ms, r.verbose
            ));
        }
    }
    lines.join("\n")
}

/// Dispatch a `CALL_KIND_COMMAND` invocation.
pub fn handle_command(ctx: HostCtx, kind: SubKind, raw_input: &[u8]) {
    let Some(input) = nbt::parse_command_input(raw_input) else {
        reply_err(ctx, "[UAC] Malformed command input.");
        return;
    };
    let Some(prefix) = with_state(|s| s.rt.config.messages.prefix.clone()) else {
        reply_err(ctx, "[UAC] Plugin state unavailable.");
        return;
    };

    let sender = input.sender;
    let sender_uuid = match sender {
        CommandSource::Player(h) => ctx.player_uuid(h).ok(),
        CommandSource::Console | CommandSource::Rcon => None,
    };

    match kind {
        SubKind::Help => {
            if !check_perm(ctx, sender, &prefix, "help") {
                return;
            }
            reply(
                ctx,
                &format!(
                    "{prefix} /uac (or /grim) <alerts|verbose|brands|list|debug [player]|flags [name]|spectate <player>|stopspectating|profile <player>|perf|log [page]|history <player> [page]|history copy <file>|history migrate <file>|dump|sendalert <msg>|testwebhook|reload|version|help>"
                ),
            );
        }
        SubKind::Version => {
            if !check_perm(ctx, sender, &prefix, "help") {
                return;
            }
            let runtime_kind = if cfg!(target_arch = "wasm32") {
                "wasm32"
            } else {
                "native-rust"
            };
            reply(
                ctx,
                &format!(
                    "{prefix} UAC v{} (GrimAC fork for Calcite, {runtime_kind}, Refract 1.21.4..=26.4.1 ONLY; <1.21.4 auto-kicked)",
                    env!("CARGO_PKG_VERSION")
                ),
            );
        }
        SubKind::Alerts => {
            if !check_perm(ctx, sender, &prefix, "alerts") {
                return;
            }
            let Some(id) = sender_uuid else {
                reply(ctx, &format!("{prefix} Console alerts are controlled in config.toml."));
                return;
            };
            if let Some(msg) = with_state(|s| {
                let on = s.rt.alerts.toggle_alerts(id);
                let tpl = if on {
                    &s.rt.config.messages.alerts_enabled
                } else {
                    &s.rt.config.messages.alerts_disabled
                };
                tpl.replace("%prefix%", &s.rt.config.messages.prefix)
            }) {
                reply(ctx, &msg);
            }
        }
        SubKind::Verbose => {
            if !check_perm(ctx, sender, &prefix, "verbose") {
                return;
            }
            let Some(id) = sender_uuid else {
                reply(ctx, &format!("{prefix} Console verbose is controlled in config.toml."));
                return;
            };
            if let Some(msg) = with_state(|s| {
                let on = s.rt.alerts.toggle_verbose(id);
                let tpl = if on {
                    &s.rt.config.messages.verbose_enabled
                } else {
                    &s.rt.config.messages.verbose_disabled
                };
                tpl.replace("%prefix%", &s.rt.config.messages.prefix)
            }) {
                reply(ctx, &msg);
            }
        }
        SubKind::Brands => {
            if !check_perm(ctx, sender, &prefix, "brand") {
                return;
            }
            let Some(id) = sender_uuid else {
                reply(ctx, &format!("{prefix} Only players can toggle brand alerts."));
                return;
            };
            if let Some(msg) = with_state(|s| {
                let on = s.rt.alerts.toggle_brands(id);
                let tpl = if on {
                    &s.rt.config.messages.brands_enabled
                } else {
                    &s.rt.config.messages.brands_disabled
                };
                tpl.replace("%prefix%", &s.rt.config.messages.prefix)
            }) {
                reply(ctx, &msg);
            }
        }
        SubKind::List => {
            if !check_perm(ctx, sender, &prefix, "list") {
                return;
            }
            if let Some(msg) = with_state(|s| {
                let names: Vec<String> = s
                    .rt
                    .players
                    .values()
                    .map(|gp| {
                        let proto = s.player_protocols.get(&gp.uuid).copied().unwrap_or(779);
                        format!(
                            "{} ({}, {}ms)",
                            gp.name,
                            protocol_compat::describe_protocol(proto),
                            gp.tx.transaction_ping_ms()
                        )
                    })
                    .collect();
                format!(
                    "{prefix} Tracked players ({}): {}",
                    names.len(),
                    names.join(", ")
                )
            }) {
                reply(ctx, &msg);
            }
        }
        SubKind::Reload => {
            if !check_perm(ctx, sender, &prefix, "reload") {
                return;
            }
            let new_cfg = match ctx.data_folder_read(CONFIG_FILE) {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    match GrimConfig::from_toml_str(&text) {
                        Ok(c) => c,
                        Err(e) => {
                            reply_err(ctx, &format!("{prefix} Reload config.toml failed: {e}"));
                            return;
                        }
                    }
                }
                Err(_) => {
                    let mut c = GrimConfig::default();
                    c.normalize();
                    if let Ok(text) = c.to_toml_string() {
                        let _ = ctx.data_folder_write(CONFIG_FILE, text.as_bytes());
                    }
                    c
                }
            };
            let new_flags = match ctx.data_folder_read(FLAGS_FILE) {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    match FlagConfig::from_toml_str(&text) {
                        Ok(fc) => fc,
                        Err(e) => {
                            reply_err(ctx, &format!("{prefix} Reload flags.toml failed: {e}"));
                            return;
                        }
                    }
                }
                Err(_) => {
                    let mut fc = FlagConfig::default();
                    fc.normalize();
                    let _ = ctx
                        .data_folder_write(FLAGS_FILE, FlagConfig::default_template_toml().as_bytes());
                    fc
                }
            };
            if let Some(msg) = with_state(|s| s.rt.reload_from_configs(new_cfg, new_flags)) {
                reply(ctx, &msg);
            }
        }
        SubKind::Debug => {
            if !check_perm(ctx, sender, &prefix, "debug") {
                return;
            }
            let target_name = input.args.get_str("player").map(str::to_owned);
            let msg = with_state(|s| {
                let gp = target_name
                    .as_deref()
                    .and_then(|n| s.rt.find_player_by_name(n))
                    .or_else(|| sender_uuid.and_then(|id| s.rt.players.get(&id)));
                if let Some(gp) = gp {
                    let bx = gp.physics.x.floor() as i32;
                    let by = (gp.physics.y - 0.01).floor() as i32;
                    let bz = gp.physics.z.floor() as i32;
                    let chunk_here = gp.world.is_chunk_loaded(bx >> 4, bz >> 4);
                    let below_name = gp.world.get_block(bx, by, bz).name;
                    let proto = s.player_protocols.get(&gp.uuid).copied().unwrap_or(779);
                    format!(
                        "{prefix} Debug {}: pos=({:.3},{:.3},{:.3}) vel=({:.3},{:.3},{:.3}) ground={} ping={}ms(smooth={}ms,jitter={}ms) tx={}/{} chunks={}(here={},below={}) proto={}({:?}) via={:?} brand={} tick={} global_vl={} checks={}",
                        gp.name,
                        gp.physics.x,
                        gp.physics.y,
                        gp.physics.z,
                        gp.physics.client_velocity.x,
                        gp.physics.client_velocity.y,
                        gp.physics.client_velocity.z,
                        gp.physics.on_ground,
                        gp.tx.transaction_ping_ms(),
                        gp.tx.smoothed_ping_ms(),
                        gp.tx.ping_jitter_ms(),
                        gp.tx.last_received_id(),
                        gp.tx.last_sent_id(),
                        gp.world.chunks.len(),
                        chunk_here,
                        below_name,
                        proto,
                        gp.client_version,
                        gp.via_order,
                        gp.brand,
                        gp.current_tick,
                        gp.flag_tracker.global_vl(),
                        gp.checks.total_check_count(),
                    )
                } else {
                    format!("{prefix} Player not found or not tracked.")
                }
            })
            .unwrap_or_else(|| format!("{prefix} State unavailable."));
            reply(ctx, &msg);
        }
        SubKind::Spectate => {
            if !check_perm(ctx, sender, &prefix, "spectate") {
                return;
            }
            let CommandSource::Player(viewer) = sender else {
                reply_err(ctx, &format!("{prefix} Only players can spectate."));
                return;
            };
            let Some(name) = input.args.get_str("player") else {
                reply_err(ctx, &format!("{prefix} Usage: /uac spectate <player>"));
                return;
            };
            let Ok(target) = ctx.player_by_name(name) else {
                reply_err(ctx, &format!("{prefix} Player '{name}' is not online."));
                return;
            };
            if !ctx.player_online(target) {
                reply_err(ctx, &format!("{prefix} Player '{name}' is not online."));
                return;
            }
            let Ok(viewer_id) = ctx.player_uuid(viewer) else {
                return;
            };
            let Ok(viewer_loc) = ctx.player_location(viewer) else {
                reply_err(ctx, &format!("{prefix} Could not read your location."));
                return;
            };
            let prev_gm = ctx.player_game_mode(viewer).unwrap_or(GameMode::Survival);
            let Ok(target_loc) = ctx.player_location(target) else {
                reply_err(ctx, &format!("{prefix} Could not locate target '{name}'."));
                return;
            };
            let _ = with_state(|s| {
                if !s.rt.spectate.is_spectating(viewer_id) {
                    s.rt.spectate.enable(
                        viewer_id,
                        prev_gm,
                        viewer_loc.x,
                        viewer_loc.y,
                        viewer_loc.z,
                    );
                    s.spectate_worlds.insert(viewer_id, viewer_loc);
                }
            });
            let _ = ctx.player_set_game_mode(viewer, GameMode::Spectator);
            let _ = ctx.player_teleport(viewer, target_loc);
            let target_name = ctx.player_name(target).unwrap_or_else(|_| name.to_owned());
            reply(ctx, &format!("{prefix} Now spectating {target_name}."));
        }
        SubKind::StopSpectating => {
            if !check_perm(ctx, sender, &prefix, "spectate") {
                return;
            }
            let CommandSource::Player(viewer) = sender else {
                reply_err(ctx, &format!("{prefix} Only players can stop spectating."));
                return;
            };
            let Ok(viewer_id) = ctx.player_uuid(viewer) else {
                return;
            };
            let saved = with_state(|s| {
                let entry = s.rt.spectate.disable(viewer_id);
                let loc = s.spectate_worlds.remove(&viewer_id);
                (entry, loc)
            });
            if let Some((Some((prev_gm, x, y, z)), saved_loc)) = saved {
                let _ = ctx.player_set_game_mode(viewer, prev_gm);
                let dest = saved_loc.unwrap_or_else(|| {
                    let cur = ctx.player_location(viewer).unwrap_or_default();
                    CalciteLocation {
                        world: cur.world,
                        x,
                        y,
                        z,
                        yaw: cur.yaw,
                        pitch: cur.pitch,
                    }
                });
                let _ = ctx.player_teleport(viewer, dest);
                reply(
                    ctx,
                    &format!("{prefix} Stopped spectating; restored position and gamemode."),
                );
            } else {
                reply(ctx, &format!("{prefix} You are not currently spectating."));
            }
        }
        SubKind::Profile => {
            if !check_perm(ctx, sender, &prefix, "profile") {
                return;
            }
            let Some(name) = input.args.get_str("player") else {
                reply_err(ctx, &format!("{prefix} Usage: /uac profile <player>"));
                return;
            };
            let msg = with_state(|s| {
                let (_, total_vl) = s.rt.datastore.history(name, 1, 1);
                if let Some(gp) = s.rt.find_player_by_name(name) {
                    let proto = s.player_protocols.get(&gp.uuid).copied().unwrap_or(779);
                    format!(
                        "{prefix} Profile {} ({}): proto={}({}) brand={} ping={}ms(jitter={}ms) gm={:?} pos=({:.2},{:.2},{:.2}) entity_id={} rolling_vl={} logged_vl={} kicked_before={}",
                        gp.name,
                        gp.uuid,
                        proto,
                        protocol_compat::describe_protocol(proto),
                        gp.brand,
                        gp.tx.smoothed_ping_ms(),
                        gp.tx.ping_jitter_ms(),
                        gp.gamemode,
                        gp.physics.x,
                        gp.physics.y,
                        gp.physics.z,
                        gp.entity_id,
                        gp.flag_tracker.global_vl(),
                        total_vl,
                        s.rt.datastore.was_kicked(gp.uuid)
                    )
                } else {
                    format!("{prefix} Player '{name}' offline. Logged violations: {total_vl}")
                }
            })
            .unwrap_or_else(|| format!("{prefix} State unavailable."));
            reply(ctx, &msg);
        }
        SubKind::Perf => {
            if !check_perm(ctx, sender, &prefix, "perf") {
                return;
            }
            if let Some(msg) = with_state(|s| {
                let stalled = s
                    .rt
                    .server_stall
                    .has_stalled_since(now_nanos() - 5_000_000_000);
                format!(
                    "{prefix} Perf: version={} players={} logged_violations={} stall_5s={} stall_running={}",
                    env!("CARGO_PKG_VERSION"),
                    s.rt.players.len(),
                    s.rt.datastore.total_count(),
                    stalled,
                    s.rt.server_stall.is_running(),
                )
            }) {
                reply(ctx, &msg);
            }
        }
        SubKind::Log => {
            if !check_perm(ctx, sender, &prefix, "log") {
                return;
            }
            let page = usize::try_from(input.args.get_i32("page").unwrap_or(1).max(1)).unwrap_or(1);
            if let Some(msg) = with_state(|s| {
                let (items, total) = s.rt.datastore.recent_logs(page, 10);
                format_records(&prefix, "Recent logs", &items, page, total, 10)
            }) {
                reply(ctx, &msg);
            }
        }
        SubKind::HistoryPlayer => {
            if !check_perm(ctx, sender, &prefix, "history") {
                return;
            }
            let Some(name) = input.args.get_str("player") else {
                reply_err(ctx, &format!("{prefix} Usage: /uac history <player> [page]"));
                return;
            };
            let page = usize::try_from(input.args.get_i32("page").unwrap_or(1).max(1)).unwrap_or(1);
            if let Some(msg) = with_state(|s| {
                let (items, total) = s.rt.datastore.history(name, page, 10);
                format_records(
                    &prefix,
                    &format!("History for {name}"),
                    &items,
                    page,
                    total,
                    10,
                )
            }) {
                reply(ctx, &msg);
            }
        }
        SubKind::HistoryCopy => {
            if !check_perm(ctx, sender, &prefix, "history") {
                return;
            }
            let Some(file) = input.args.get_str("file").and_then(sanitize_data_filename) else {
                reply_err(ctx, &format!("{prefix} Invalid filename."));
                return;
            };
            let exported = with_state(|s| s.rt.datastore.export_jsonl());
            match exported {
                Some(Ok((count, content))) => match ctx.data_folder_write(&file, content.as_bytes())
                {
                    Ok(()) => reply(
                        ctx,
                        &format!("{prefix} Exported {count} records to plugins/uac/{file}"),
                    ),
                    Err(code) => reply_err(
                        ctx,
                        &format!("{prefix} Export failed (status={code}): {}", ctx.last_error()),
                    ),
                },
                Some(Err(err)) => reply_err(ctx, &format!("{prefix} Export failed: {err}")),
                None => reply_err(ctx, &format!("{prefix} State unavailable.")),
            }
        }
        SubKind::HistoryMigrate => {
            if !check_perm(ctx, sender, &prefix, "history") {
                return;
            }
            let Some(file) = input.args.get_str("file").and_then(sanitize_data_filename) else {
                reply_err(ctx, &format!("{prefix} Invalid filename."));
                return;
            };
            match ctx.data_folder_read(&file) {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    let imported = with_state(|s| s.rt.datastore.import_jsonl(&text)).unwrap_or(0);
                    crate::flush_datastore(ctx);
                    reply(
                        ctx,
                        &format!("{prefix} Imported {imported} records from plugins/uac/{file}"),
                    );
                }
                Err(code) => reply_err(
                    ctx,
                    &format!("{prefix} Could not read plugins/uac/{file} (status={code})"),
                ),
            }
        }
        SubKind::Dump => {
            if !check_perm(ctx, sender, &prefix, "dump") {
                return;
            }
            if let Some(msg) = with_state(|s| {
                let fc = &s.rt.flag_config;
                let runtime_kind = if cfg!(target_arch = "wasm32") {
                    "wasm32-unknown-unknown"
                } else {
                    "native-rust"
                };
                let snapshot = serde_json::json!({
                    "plugin": "uac",
                    "server": "calcite",
                    "multiversion": "refract",
                    "runtime": runtime_kind,
                    "abi": "calcite_v1",
                    "version": env!("CARGO_PKG_VERSION"),
                    "target_mc": "26.4.1",
                    "supported_mc": "1.21.4..=26.4.1",
                    "unsupported_legacy_action": "auto_kick",
                    "players": s.rt.players.len(),
                    "datastore_records": s.rt.datastore.total_count(),
                    "kicked_offenders": s.rt.datastore.kicked_count(),
                    "flag_rules": fc.flags.len(),
                    "ban_command": fc.commands.ban_command,
                    "kick_command": fc.commands.kick_command,
                    "global_warn_vl": fc.global.global_warn_vl,
                    "global_kick_vl": fc.global.global_kick_vl,
                    "global_ban_vl": fc.global.global_ban_vl,
                    "vl_expire_seconds": fc.global.vl_expire_seconds,
                    "high_ping_threshold_ms": fc.ping_optimization.high_ping_threshold_ms,
                    "max_ping_for_auto_ban_ms": fc.ping_optimization.max_ping_for_auto_ban_ms,
                    "op_auto_alerts": fc.global.op_auto_alerts,
                    "check_ops": fc.global.check_ops,
                    "experimental_checks": s.rt.config.experimental_checks,
                    "proxy_send": s.rt.config.alerts.proxy_send,
                    "discord_enabled": s.rt.config.discord.enabled,
                });
                format!("{prefix} Dump: {snapshot}")
            }) {
                reply(ctx, &msg);
            }
        }
        SubKind::Flags => {
            if !check_perm(ctx, sender, &prefix, "flags") {
                return;
            }
            let filter = input.args.get_str("flag").map(str::to_owned);
            if let Some(msg) = with_state(|s| {
                let fc = &s.rt.flag_config;
                if let Some(name) = filter {
                    let (cat, rule) = fc.resolve_rule(&name, &name, "UNKNOWN");
                    format!(
                        "{prefix} Flag {name} (rule={cat}): enabled={} alert_vl={} warn_vl={} setback={}({}) kick_vl={} ban_vl={} ping_sensitive={} weight={} ban_cmd={}",
                        rule.enabled,
                        rule.alert_vl,
                        rule.warn_vl,
                        rule.setback,
                        rule.setback_vl,
                        rule.kick_vl,
                        rule.ban_vl,
                        rule.ping_sensitive,
                        rule.vl_weight,
                        if rule.ban_command.is_empty() {
                            &fc.commands.ban_command
                        } else {
                            &rule.ban_command
                        },
                    )
                } else {
                    let mut lines = vec![format!(
                        "{prefix} flags.toml: global warn/kick/ban={}/{}/{} expire={}s | high_ping>{}ms no_autoban>={}ms | ban_cmd='{}'",
                        fc.global.global_warn_vl,
                        fc.global.global_kick_vl,
                        fc.global.global_ban_vl,
                        fc.global.vl_expire_seconds,
                        fc.ping_optimization.high_ping_threshold_ms,
                        fc.ping_optimization.max_ping_for_auto_ban_ms,
                        fc.commands.ban_command,
                    )];
                    for (k, r) in &fc.flags {
                        if k == "Default" {
                            continue;
                        }
                        lines.push(format!(
                            "  {k}: on={} warn={} sb={}({}) kick={} ban={} ping_safe={}",
                            r.enabled,
                            r.warn_vl,
                            r.setback,
                            r.setback_vl,
                            r.kick_vl,
                            r.ban_vl,
                            r.ping_sensitive
                        ));
                    }
                    lines.join("\n")
                }
            }) {
                reply(ctx, &msg);
            }
        }
        SubKind::SendAlert => {
            if !check_perm(ctx, sender, &prefix, "sendalert") {
                return;
            }
            let Some(raw) = input.args.get_str("message") else {
                reply_err(ctx, &format!("{prefix} Usage: /uac sendalert <message>"));
                return;
            };
            let formatted = format!("{prefix} {raw}");
            let collected = with_state(|s| {
                (
                    s.rt.alerts.collect_alert(),
                    s.rt.config.alerts.proxy_send,
                )
            });
            if let Some(((targets, log_console), proxy_send)) = collected {
                crate::deliver_staff_broadcast(ctx, targets, log_console, &formatted, "uac.alerts");
                if proxy_send
                    && let Some((pid, payload)) = AlertManager::encode_proxy_alert_packet(&formatted)
                    && let Ok(players) = ctx.server_players()
                    && let Some(first) = players.first()
                    && let Ok(conn) = ctx.player_connection(first.player)
                {
                    let _ = ctx.packet_send(conn, PROTOCOL_STATE_PLAY, pid as u32, &payload);
                }
                reply(ctx, &format!("{prefix} Alert dispatched."));
            }
        }
        SubKind::TestWebhook => {
            if !check_perm(ctx, sender, &prefix, "testwebhook") {
                return;
            }
            match with_state(|s| s.rt.discord.send_test()) {
                Some(Ok(msg)) => reply(ctx, &format!("{prefix} {msg}")),
                Some(Err(err)) => reply_err(ctx, &format!("{prefix} Test webhook error: {err}")),
                None => reply_err(ctx, &format!("{prefix} State unavailable.")),
            }
        }
    }
}
