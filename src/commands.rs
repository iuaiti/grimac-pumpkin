//! WIT v0.2.1 `/grim` command suite ported from `ac.grim.grimac.command.commands.*`.

use std::path::{Path, PathBuf};

use grimac_core::datastore::ViolationRecord;
use grimac_core::latency::now_nanos;
use grimac_core::punishment::AlertManager;
use pumpkin_plugin_api::command::{
    Arg, ArgumentType, Command, CommandError, CommandNode, CommandSender, ConsumedArgs, StringType,
};
use pumpkin_plugin_api::command_wit::Number;
use pumpkin_plugin_api::common::GameMode as WitGameMode;
use pumpkin_plugin_api::permission::{Permission, PermissionDefault, PermissionLevel};
use pumpkin_plugin_api::{Context, Server, TextComponent};

const PERM_NS: &str = "grimac-pumpkin";

/// Register every `grimac-pumpkin:grim.*` permission node in PumpkinMC's `PermissionRegistry`.
/// Without explicit registration, PumpkinMC denies even OP level 4 players from seeing or running `/grim`.
pub fn register_permissions(context: &Context) {
    let defs: &[(&str, &str, PermissionDefault)] = &[
        (
            "grim.help",
            "Allows viewing GrimAC help and version",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.alerts",
            "Allows toggling GrimAC anticheat alerts",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.verbose",
            "Allows toggling GrimAC verbose alerts",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.brand",
            "Allows viewing client brand notifications",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.list",
            "Allows listing tracked players",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.reload",
            "Allows reloading GrimAC config.toml and flags.toml",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.debug",
            "Allows inspecting player anticheat debug state",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.spectate",
            "Allows spectating suspected cheaters",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.profile",
            "Allows viewing player anticheat profiles",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.perf",
            "Allows viewing GrimAC performance statistics",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.log",
            "Allows viewing recent violation logs",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.history",
            "Allows viewing and exporting player violation history",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.dump",
            "Allows dumping GrimAC runtime configuration",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.flags",
            "Allows inspecting flags.toml rules in-game",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.sendalert",
            "Allows broadcasting manual GrimAC alerts",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.testwebhook",
            "Allows testing the Discord webhook configuration",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            "grim.exempt",
            "Exempts a player from GrimAC checks when granted",
            PermissionDefault::Deny,
        ),
        (
            "grim.nosetback",
            "Prevents GrimAC from setting back a player when granted",
            PermissionDefault::Deny,
        ),
        (
            "grim.nomodifypacket",
            "Prevents GrimAC from cancelling packets when granted",
            PermissionDefault::Deny,
        ),
    ];

    for (node, description, default) in defs {
        let full = format!("{PERM_NS}:{node}");
        let perm = Permission {
            node: full.clone(),
            description: (*description).to_owned(),
            default: *default,
            children: Vec::new(),
        };
        if let Err(err) = context.register_permission(&perm) {
            tracing::warn!("Could not register permission {full}: {err}");
        }
    }
}

use crate::{from_wit_gamemode, to_uuid, to_wit_gamemode, with_state};

#[derive(Clone, Copy)]
enum SubKind {
    Alerts,
    Verbose,
    Brands,
    List,
    Version,
    Reload,
    Help,
    Debug,
    Spectate,
    StopSpectating,
    Profile,
    Perf,
    Log,
    HistoryPlayer,
    HistoryCopy,
    HistoryMigrate,
    Dump,
    Flags,
    SendAlert,
    TestWebhook,
}

struct GrimSub(SubKind);

fn get_string(args: &ConsumedArgs, key: &str) -> Option<String> {
    match args.get_value(key) {
        Arg::Simple(s) | Arg::Msg(s) if !s.is_empty() => Some(s),
        _ => None,
    }
}

fn get_page(args: &ConsumedArgs, key: &str) -> usize {
    match args.get_value(key) {
        Arg::Num(Ok(Number::Int32(n))) => usize::try_from(n.max(1)).unwrap_or(1),
        Arg::Num(Ok(Number::Int64(n))) => usize::try_from(n.max(1)).unwrap_or(1),
        _ => 1,
    }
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

fn resolve_data_file(config_path: &Path, raw_name: &str) -> Option<PathBuf> {
    let file_name = Path::new(raw_name).file_name()?;
    let base = config_path.parent().unwrap_or_else(|| Path::new("."));
    Some(base.join(file_name))
}

fn send_reply(sender: &CommandSender, msg: &str) {
    sender.send_message(TextComponent::text(msg));
}

async fn check_perm(sender: &CommandSender, server: &Server, prefix: &str, node: &str) -> bool {
    let full = if node.contains(':') {
        node.to_owned()
    } else {
        format!("{PERM_NS}:{node}")
    };
    if sender.is_console() {
        return true;
    }
    if let Some(player) = sender.as_player()
        && crate::is_staff_op_player(server, &player)
        && sender.has_permission(full.clone()).await
    {
        true
    } else {
        send_reply(sender, &format!("{prefix} Missing permission: {full}"));
        false
    }
}

impl pumpkin_plugin_api::commands::CommandHandler for GrimSub {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(prefix) = with_state(|rt| rt.config.messages.prefix.clone()) else {
            send_reply(&sender, "[Grim] Plugin state unavailable.");
            return Ok(0);
        };

        match self.0 {
            SubKind::Alerts => {
                if !check_perm(&sender, &server, &prefix, "grim.alerts").await {
                    return Ok(0);
                }
                if let Some(p) = sender.as_player() {
                    let id = to_uuid(p.get_id());
                    if let Some(msg) = with_state(|rt| {
                        let on = rt.alerts.toggle_alerts(id);
                        let tpl = if on {
                            &rt.config.messages.alerts_enabled
                        } else {
                            &rt.config.messages.alerts_disabled
                        };
                        tpl.replace("%prefix%", &rt.config.messages.prefix)
                    }) {
                        send_reply(&sender, &msg);
                    }
                }
            }
            SubKind::Verbose => {
                if !check_perm(&sender, &server, &prefix, "grim.verbose").await {
                    return Ok(0);
                }
                if let Some(p) = sender.as_player() {
                    let id = to_uuid(p.get_id());
                    if let Some(msg) = with_state(|rt| {
                        let on = rt.alerts.toggle_verbose(id);
                        let tpl = if on {
                            &rt.config.messages.verbose_enabled
                        } else {
                            &rt.config.messages.verbose_disabled
                        };
                        tpl.replace("%prefix%", &rt.config.messages.prefix)
                    }) {
                        send_reply(&sender, &msg);
                    }
                }
            }
            SubKind::Brands => {
                if !check_perm(&sender, &server, &prefix, "grim.brand").await {
                    return Ok(0);
                }
                if let Some(p) = sender.as_player() {
                    let id = to_uuid(p.get_id());
                    if let Some(msg) = with_state(|rt| {
                        let on = rt.alerts.toggle_brands(id);
                        let tpl = if on {
                            &rt.config.messages.brands_enabled
                        } else {
                            &rt.config.messages.brands_disabled
                        };
                        tpl.replace("%prefix%", &rt.config.messages.prefix)
                    }) {
                        send_reply(&sender, &msg);
                    }
                }
            }
            SubKind::List => {
                if !check_perm(&sender, &server, &prefix, "grim.list").await {
                    return Ok(0);
                }
                if let Some(msg) = with_state(|rt| {
                    let names: Vec<String> = rt
                        .players
                        .values()
                        .map(|gp| format!("{} ({}ms)", gp.name, gp.tx.transaction_ping_ms()))
                        .collect();
                    format!(
                        "{prefix} Tracked players ({}): {}",
                        names.len(),
                        names.join(", ")
                    )
                }) {
                    send_reply(&sender, &msg);
                }
            }
            SubKind::Version => {
                if !check_perm(&sender, &server, &prefix, "grim.help").await {
                    return Ok(0);
                }
                send_reply(
                    &sender,
                    &format!(
                        "{prefix} GrimAC-Pumpkin WASM v{} (WIT 0.2.1, MC 1.21.4..=26.3 PumpkinVia + native 26.4/26.4.1)",
                        env!("CARGO_PKG_VERSION")
                    ),
                );
            }
            SubKind::Reload => {
                if !check_perm(&sender, &server, &prefix, "grim.reload").await {
                    return Ok(0);
                }
                let res = with_state(grimac_core::GrimRuntime::reload);
                match res {
                    Some(Ok(msg)) => send_reply(&sender, &msg),
                    Some(Err(err)) => send_reply(&sender, &format!("{prefix} Reload failed: {err}")),
                    None => send_reply(&sender, &format!("{prefix} State unavailable.")),
                }
            }
            SubKind::Debug => {
                if !check_perm(&sender, &server, &prefix, "grim.debug").await {
                    return Ok(0);
                }
                let target_name = get_string(&args, "player");
                let self_id = sender.as_player().map(|p| to_uuid(p.get_id()));
                let msg = with_state(|rt| {
                    let gp = target_name
                        .as_deref()
                        .and_then(|n| rt.find_player_by_name(n))
                        .or_else(|| self_id.and_then(|id| rt.players.get(&id)));
                    if let Some(gp) = gp {
                        let bx = gp.physics.x.floor() as i32;
                        let by = (gp.physics.y - 0.01).floor() as i32;
                        let bz = gp.physics.z.floor() as i32;
                        let chunk_here = gp.world.is_chunk_loaded(bx >> 4, bz >> 4);
                        let below_name = gp.world.get_block(bx, by, bz).name;
                        format!(
                            "{prefix} Debug {}: pos=({:.3},{:.3},{:.3}) vel=({:.3},{:.3},{:.3}) ground={} ping={}ms(smooth={}ms,jitter={}ms) tx={}/{} chunks={}(here={},below={}) ver={:?} via={:?} brand={} tick={} global_vl={} checks={}",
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
                send_reply(&sender, &msg);
            }
            SubKind::Spectate => {
                if !check_perm(&sender, &server, &prefix, "grim.spectate").await {
                    return Ok(0);
                }
                let Some(viewer) = sender.as_player() else {
                    send_reply(&sender, &format!("{prefix} Only players can spectate."));
                    return Ok(0);
                };
                let Some(name) = get_string(&args, "player") else {
                    send_reply(&sender, &format!("{prefix} Usage: /grim spectate <player>"));
                    return Ok(0);
                };
                let Some(target) = server.get_player_by_name(&name) else {
                    send_reply(
                        &sender,
                        &format!("{prefix} Player '{name}' is not online."),
                    );
                    return Ok(0);
                };
                let viewer_id = to_uuid(viewer.get_id());
                let (vx, vy, vz) = viewer.get_position();
                let prev_gm = from_wit_gamemode(viewer.get_gamemode());
                let _ = with_state(|rt| {
                    if !rt.spectate.is_spectating(viewer_id) {
                        rt.spectate.enable(viewer_id, prev_gm, vx, vy, vz);
                    }
                });
                let _ = viewer.set_gamemode(WitGameMode::Spectator).await;
                let tpos = target.get_position();
                let tyaw = target.get_yaw();
                let tpitch = target.get_pitch();
                let tworld = target.get_world();
                viewer.teleport(tpos, Some(tyaw), Some(tpitch), tworld).await;
                send_reply(
                    &sender,
                    &format!("{prefix} Now spectating {}.", target.get_name()),
                );
            }
            SubKind::StopSpectating => {
                if !check_perm(&sender, &server, &prefix, "grim.spectate").await {
                    return Ok(0);
                }
                let Some(viewer) = sender.as_player() else {
                    send_reply(&sender, &format!("{prefix} Only players can stop spectating."));
                    return Ok(0);
                };
                let viewer_id = to_uuid(viewer.get_id());
                let saved = with_state(|rt| rt.spectate.disable(viewer_id)).flatten();
                if let Some((prev_gm, x, y, z)) = saved {
                    let _ = viewer.set_gamemode(to_wit_gamemode(prev_gm)).await;
                    let yaw = viewer.get_yaw();
                    let pitch = viewer.get_pitch();
                    let world = viewer.get_world();
                    viewer
                        .teleport((x, y, z), Some(yaw), Some(pitch), world)
                        .await;
                    send_reply(
                        &sender,
                        &format!("{prefix} Stopped spectating; restored position and gamemode."),
                    );
                } else {
                    send_reply(
                        &sender,
                        &format!("{prefix} You are not currently spectating."),
                    );
                }
            }
            SubKind::Profile => {
                if !check_perm(&sender, &server, &prefix, "grim.profile").await {
                    return Ok(0);
                }
                let Some(name) = get_string(&args, "player") else {
                    send_reply(&sender, &format!("{prefix} Usage: /grim profile <player>"));
                    return Ok(0);
                };
                let msg = with_state(|rt| {
                    let (_, total_vl) = rt.datastore.history(&name, 1, 1);
                    if let Some(gp) = rt.find_player_by_name(&name) {
                        format!(
                            "{prefix} Profile {} ({}): brand={} ping={}ms(jitter={}ms) gm={:?} pos=({:.2},{:.2},{:.2}) entity_id={} rolling_vl={} logged_vl={} kicked_before={}",
                            gp.name,
                            gp.uuid,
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
                            rt.datastore.was_kicked(gp.uuid)
                        )
                    } else {
                        format!("{prefix} Player '{name}' offline. Logged violations: {total_vl}")
                    }
                })
                .unwrap_or_else(|| format!("{prefix} State unavailable."));
                send_reply(&sender, &msg);
            }
            SubKind::Perf => {
                if !check_perm(&sender, &server, &prefix, "grim.perf").await {
                    return Ok(0);
                }
                if let Some(msg) = with_state(|rt| {
                    let stalled = rt.server_stall.has_stalled_since(now_nanos() - 5_000_000_000);
                    format!(
                        "{prefix} Perf: version={} players={} logged_violations={} stall_5s={} stall_running={}",
                        env!("CARGO_PKG_VERSION"),
                        rt.players.len(),
                        rt.datastore.total_count(),
                        stalled,
                        rt.server_stall.is_running(),
                    )
                }) {
                    send_reply(&sender, &msg);
                }
            }
            SubKind::Log => {
                if !check_perm(&sender, &server, &prefix, "grim.log").await {
                    return Ok(0);
                }
                let page = get_page(&args, "page");
                if let Some(msg) = with_state(|rt| {
                    let (items, total) = rt.datastore.recent_logs(page, 10);
                    format_records(&prefix, "Recent logs", &items, page, total, 10)
                }) {
                    send_reply(&sender, &msg);
                }
            }
            SubKind::HistoryPlayer => {
                if !check_perm(&sender, &server, &prefix, "grim.history").await {
                    return Ok(0);
                }
                let Some(name) = get_string(&args, "player") else {
                    send_reply(
                        &sender,
                        &format!("{prefix} Usage: /grim history <player> [page]"),
                    );
                    return Ok(0);
                };
                let page = get_page(&args, "page");
                if let Some(msg) = with_state(|rt| {
                    let (items, total) = rt.datastore.history(&name, page, 10);
                    format_records(
                        &prefix,
                        &format!("History for {name}"),
                        &items,
                        page,
                        total,
                        10,
                    )
                }) {
                    send_reply(&sender, &msg);
                }
            }
            SubKind::HistoryCopy => {
                if !check_perm(&sender, &server, &prefix, "grim.history").await {
                    return Ok(0);
                }
                let Some(file) = get_string(&args, "file") else {
                    send_reply(
                        &sender,
                        &format!("{prefix} Usage: /grim history copy <filename>"),
                    );
                    return Ok(0);
                };
                if let Some(msg) = with_state(|rt| {
                    let Some(dest) = resolve_data_file(&rt.config_path, &file) else {
                        return format!("{prefix} Invalid filename.");
                    };
                    match rt.datastore.copy_to(&dest) {
                        Ok(n) => format!("{prefix} Exported {n} records to {}", dest.display()),
                        Err(err) => format!("{prefix} Export failed: {err}"),
                    }
                }) {
                    send_reply(&sender, &msg);
                }
            }
            SubKind::HistoryMigrate => {
                if !check_perm(&sender, &server, &prefix, "grim.history").await {
                    return Ok(0);
                }
                let Some(file) = get_string(&args, "file") else {
                    send_reply(
                        &sender,
                        &format!("{prefix} Usage: /grim history migrate <filename>"),
                    );
                    return Ok(0);
                };
                if let Some(msg) = with_state(|rt| {
                    let Some(src) = resolve_data_file(&rt.config_path, &file) else {
                        return format!("{prefix} Invalid filename.");
                    };
                    match rt.datastore.migrate_from(&src) {
                        Ok(n) => format!("{prefix} Imported {n} records from {}", src.display()),
                        Err(err) => format!("{prefix} Migrate failed: {err}"),
                    }
                }) {
                    send_reply(&sender, &msg);
                }
            }
            SubKind::Dump => {
                if !check_perm(&sender, &server, &prefix, "grim.dump").await {
                    return Ok(0);
                }
                if let Some(msg) = with_state(|rt| {
                    let fc = &rt.flag_config;
                    let snapshot = serde_json::json!({
                        "plugin": "grimac-pumpkin",
                        "runtime": "wasm32-wasip3",
                        "wit": "0.2.1",
                        "version": env!("CARGO_PKG_VERSION"),
                        "target_mc": "26.4.1",
                        "supported_mc": "1.21.4..=26.4.1",
                        "players": rt.players.len(),
                        "datastore_records": rt.datastore.total_count(),
                        "kicked_offenders": rt.datastore.kicked_count(),
                        "datastore_path": rt.datastore.path().display().to_string(),
                        "flags_path": rt.flags_path.display().to_string(),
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
                        "experimental_checks": rt.config.experimental_checks,
                        "proxy_send": rt.config.alerts.proxy_send,
                        "discord_enabled": rt.config.discord.enabled,
                    });
                    format!("{prefix} Dump: {snapshot}")
                }) {
                    send_reply(&sender, &msg);
                }
            }
            SubKind::Flags => {
                if !check_perm(&sender, &server, &prefix, "grim.flags").await {
                    return Ok(0);
                }
                let filter = get_string(&args, "flag");
                if let Some(msg) = with_state(|rt| {
                    let fc = &rt.flag_config;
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
                            "{prefix} flags.toml ({}): global warn/kick/ban={}/{}/{} expire={}s | high_ping>{}ms no_autoban>={}ms | ban_cmd='{}'",
                            rt.flags_path.display(),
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
                                r.enabled, r.warn_vl, r.setback, r.setback_vl, r.kick_vl, r.ban_vl, r.ping_sensitive
                            ));
                        }
                        lines.join("\n")
                    }
                }) {
                    send_reply(&sender, &msg);
                }
            }
            SubKind::SendAlert => {
                if !check_perm(&sender, &server, &prefix, "grim.sendalert").await {
                    return Ok(0);
                }
                let Some(raw) = get_string(&args, "message") else {
                    send_reply(&sender, &format!("{prefix} Usage: /grim sendalert <message>"));
                    return Ok(0);
                };
                let formatted = format!("{prefix} {raw}");
                let collected = with_state(|rt| (rt.alerts.collect_alert(), rt.config.alerts.proxy_send));
                if let Some(((targets, log_console), proxy_send)) = collected {
                    crate::deliver_staff_broadcast(
                        &server,
                        targets,
                        log_console,
                        &formatted,
                        "grimac-pumpkin:grim.alerts",
                    )
                    .await;
                    if proxy_send
                        && let Some((pid, payload)) =
                            AlertManager::encode_proxy_alert_packet(&formatted)
                        && let Some(first) = server.get_all_players().into_iter().next()
                        && let Some(java) = first.as_java()
                        && let Some(mapped_pid) =
                            crate::remap_cb_packet_id(java.get_version(), pid)
                    {
                        java.send_raw_packet(mapped_pid, &payload);
                    }
                    send_reply(&sender, &format!("{prefix} Alert dispatched."));
                }
            }
            SubKind::TestWebhook => {
                if !check_perm(&sender, &server, &prefix, "grim.testwebhook").await {
                    return Ok(0);
                }
                match with_state(|rt| rt.discord.send_test()) {
                    Some(Ok(msg)) => send_reply(&sender, &format!("{prefix} {msg}")),
                    Some(Err(err)) => send_reply(&sender, &format!("{prefix} Test webhook error: {err}")),
                    None => send_reply(&sender, &format!("{prefix} State unavailable.")),
                }
            }
            SubKind::Help => {
                if !check_perm(&sender, &server, &prefix, "grim.help").await {
                    return Ok(0);
                }
                send_reply(
                    &sender,
                    &format!(
                        "{prefix} /grim <alerts|verbose|brands|list|debug [player]|flags [name]|spectate <player>|stopspectating|profile <player>|perf|log [page]|history <player> [page]|history copy <file>|history migrate <file>|dump|sendalert <msg>|testwebhook|reload|version|help>"
                    ),
                );
            }
        }
        Ok(1)
    }
}

pub async fn register_all(context: &Context) {
    let sub = |name: &str, kind: SubKind| CommandNode::literal(name).execute(GrimSub(kind));

    let root = Command::new(
        &["grim".to_owned(), "grimac".to_owned()],
        "GrimAC anticheat administration",
    )
    .then(sub("alerts", SubKind::Alerts))
    .then(sub("verbose", SubKind::Verbose))
    .then(sub("brands", SubKind::Brands))
    .then(sub("list", SubKind::List))
    .then(sub("version", SubKind::Version))
    .then(sub("reload", SubKind::Reload))
    .then(sub("help", SubKind::Help))
    .then(sub("perf", SubKind::Perf))
    .then(sub("dump", SubKind::Dump))
    .then(
        CommandNode::literal("flags")
            .then(
                CommandNode::argument("flag", &ArgumentType::String(StringType::SingleWord))
                    .execute(GrimSub(SubKind::Flags)),
            )
            .execute(GrimSub(SubKind::Flags)),
    )
    .then(sub("stopspectating", SubKind::StopSpectating))
    .then(sub("testwebhook", SubKind::TestWebhook))
    .then(
        CommandNode::literal("debug")
            .then(
                CommandNode::argument("player", &ArgumentType::String(StringType::SingleWord))
                    .execute(GrimSub(SubKind::Debug)),
            )
            .execute(GrimSub(SubKind::Debug)),
    )
    .then(
        CommandNode::literal("spectate").then(
            CommandNode::argument("player", &ArgumentType::String(StringType::SingleWord))
                .execute(GrimSub(SubKind::Spectate)),
        ),
    )
    .then(
        CommandNode::literal("profile").then(
            CommandNode::argument("player", &ArgumentType::String(StringType::SingleWord))
                .execute(GrimSub(SubKind::Profile)),
        ),
    )
    .then(
        CommandNode::literal("log")
            .then(
                CommandNode::argument("page", &ArgumentType::Integer((Some(1), None)))
                    .execute(GrimSub(SubKind::Log)),
            )
            .execute(GrimSub(SubKind::Log)),
    )
    .then(
        CommandNode::literal("history")
            .then(
                CommandNode::literal("copy").then(
                    CommandNode::argument("file", &ArgumentType::String(StringType::SingleWord))
                        .execute(GrimSub(SubKind::HistoryCopy)),
                ),
            )
            .then(
                CommandNode::literal("migrate").then(
                    CommandNode::argument("file", &ArgumentType::String(StringType::SingleWord))
                        .execute(GrimSub(SubKind::HistoryMigrate)),
                ),
            )
            .then(
                CommandNode::argument("player", &ArgumentType::String(StringType::SingleWord))
                    .then(
                        CommandNode::argument("page", &ArgumentType::Integer((Some(1), None)))
                            .execute(GrimSub(SubKind::HistoryPlayer)),
                    )
                    .execute(GrimSub(SubKind::HistoryPlayer)),
            ),
    )
    .then(
        CommandNode::literal("sendalert").then(
            CommandNode::argument("message", &ArgumentType::String(StringType::Greedy))
                .execute(GrimSub(SubKind::SendAlert)),
        ),
    )
    .execute(GrimSub(SubKind::Help));

    context
        .register_command(root, format!("{PERM_NS}:grim.help"))
        .await;
}
