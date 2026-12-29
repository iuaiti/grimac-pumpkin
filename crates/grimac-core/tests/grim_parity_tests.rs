//! Byte-for-byte parity tests against the pinned original GrimAC source tree.
//!
//! CI checks out Grim at commit 509db8228f475b185881a7978fe093df2f1d7d9d into the
//! workspace sibling directory Grim (override with GRIM_SRC). These tests parse the
//! real Java sources and YAML resources and compare them with the Rust port.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use grimac_core::checks::CheckSuite;
use grimac_core::config::{GrimConfig, PunishmentGroupConfig};
use grimac_core::punishment::{PunishmentAction, PunishmentManager};

type TestResult<T = ()> = Result<T, String>;

// ---------------------------------------------------------------------------
// Minimal YAML parser for the Grim resources (maps, lists, scalars, comments).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Yaml {
    Map(Vec<(String, Yaml)>),
    List(Vec<Yaml>),
    Scalar(String),
    Null,
}

impl Yaml {
    fn get(&self, key: &str) -> Option<&Yaml> {
        match self {
            Yaml::Map(entries) => entries
                .iter()
                .rev()
                .find(|(k, _)| k.as_str() == key)
                .map(|(_, v)| v),
            _ => None,
        }
    }
}

fn get_path<'a>(node: &'a Yaml, path: &str) -> TestResult<&'a Yaml> {
    let mut cur = node;
    for part in path.split('.') {
        cur = cur
            .get(part)
            .ok_or_else(|| format!("missing YAML path: {path}"))?;
    }
    Ok(cur)
}

fn yaml_str<'a>(node: &'a Yaml, path: &str) -> TestResult<&'a str> {
    match node {
        Yaml::Scalar(s) => Ok(s.as_str()),
        _ => Err(format!("expected scalar at {path}, got {node:?}")),
    }
}

fn yaml_bool(node: &Yaml, path: &str) -> TestResult<bool> {
    match yaml_str(node, path)? {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!("expected bool at {path}, got {other}")),
    }
}

fn yaml_i64(node: &Yaml, path: &str) -> TestResult<i64> {
    let s = yaml_str(node, path)?;
    s.parse::<i64>()
        .map_err(|e| format!("expected integer at {path}, got {s}: {e}"))
}

fn yaml_f64(node: &Yaml, path: &str) -> TestResult<f64> {
    let s = yaml_str(node, path)?;
    s.parse::<f64>()
        .map_err(|e| format!("expected number at {path}, got {s}: {e}"))
}

fn yaml_list<'a>(node: &'a Yaml, path: &str) -> TestResult<&'a [Yaml]> {
    match node {
        Yaml::List(items) => Ok(items.as_slice()),
        _ => Err(format!("expected list at {path}, got {node:?}")),
    }
}

fn yaml_string_list(node: &Yaml, path: &str) -> TestResult<Vec<String>> {
    let items = yaml_list(node, path)?;
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        out.push(yaml_str(item, &format!("{path}[{i}]"))?.to_owned());
    }
    Ok(out)
}

fn strip_yaml_comment(raw: &str) -> String {
    let mut out = String::new();
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for ch in raw.chars() {
        if in_double {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            out.push(ch);
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '#' => break,
                '"' => {
                    in_double = true;
                    out.push(ch);
                }
                '\'' => {
                    in_single = true;
                    out.push(ch);
                }
                _ => out.push(ch),
            }
        }
    }
    out.trim_end().to_owned()
}

#[derive(Debug)]
struct YamlLine {
    indent: usize,
    text: String,
}

fn split_yaml_key(text: &str) -> Option<(String, String)> {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (i, ch) in text.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                ':' => {
                    let key = text[..i].trim().to_owned();
                    let rest = text[i + 1..].to_owned();
                    return Some((key, rest));
                }
                _ => {}
            }
        }
    }
    None
}

fn parse_yaml_scalar(raw: &str) -> TestResult<Yaml> {
    let t = raw.trim();
    if let Some(inner) = t.strip_prefix('"') {
        let mut out = String::new();
        let mut it = inner.chars().peekable();
        let mut escaped = false;
        let mut closed = false;
        while let Some(ch) = it.next() {
            if escaped {
                match ch {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'u' => {
                        let mut hex = String::new();
                        for _ in 0..4 {
                            match it.next() {
                                Some(c) => hex.push(c),
                                None => return Err("truncated unicode escape in YAML".to_owned()),
                            }
                        }
                        let code = u32::from_str_radix(&hex, 16)
                            .map_err(|e| format!("bad unicode escape {hex}: {e}"))?;
                        let c = char::from_u32(code)
                            .ok_or_else(|| format!("invalid unicode scalar {code}"))?;
                        out.push(c);
                    }
                    other => out.push(other),
                }
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                closed = true;
                break;
            } else {
                out.push(ch);
            }
        }
        if !closed {
            return Err(format!("unterminated YAML string: {raw}"));
        }
        return Ok(Yaml::Scalar(out));
    }
    if let Some(inner) = t.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = inner.chars();
        let mut closed = false;
        while let Some(ch) = chars.next() {
            if ch == '\'' {
                if chars.clone().next() == Some('\'') {
                    let _ = chars.next();
                    out.push('\'');
                } else {
                    closed = true;
                    break;
                }
            } else {
                out.push(ch);
            }
        }
        if !closed {
            return Err(format!("unterminated YAML single-quoted string: {raw}"));
        }
        return Ok(Yaml::Scalar(out));
    }
    Ok(Yaml::Scalar(t.to_owned()))
}

fn parse_yaml_block(
    lines: &[YamlLine],
    idx: usize,
    indent: usize,
) -> TestResult<(Yaml, usize)> {
    let first = lines
        .get(idx)
        .ok_or_else(|| "unexpected end of YAML".to_owned())?;
    if first.text == "-" || first.text.starts_with("- ") {
        let mut items = Vec::new();
        let mut i = idx;
        while i < lines.len() && lines[i].indent == indent {
            let Some(content) = lines[i].text.strip_prefix("- ") else {
                break;
            };
            items.push(parse_yaml_scalar(content)?);
            i += 1;
        }
        return Ok((Yaml::List(items), i));
    }
    let mut entries = Vec::new();
    let mut i = idx;
    while i < lines.len() && lines[i].indent == indent && !lines[i].text.starts_with("- ") {
        let (key, rest) = split_yaml_key(&lines[i].text)
            .ok_or_else(|| format!("expected key: value, got {:?}", lines[i].text))?;
        let rest_trim = rest.trim();
        if rest_trim.is_empty() {
            if let Some(next_line) = lines.get(i + 1) {
                if next_line.indent > indent {
                    let (child, next_i) = parse_yaml_block(lines, i + 1, next_line.indent)?;
                    entries.push((key, child));
                    i = next_i;
                    continue;
                }
            }
            entries.push((key, Yaml::Null));
            i += 1;
        } else {
            entries.push((key, parse_yaml_scalar(rest_trim)?));
            i += 1;
        }
    }
    Ok((Yaml::Map(entries), i))
}

fn parse_yaml(text: &str) -> TestResult<Yaml> {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let cleaned = strip_yaml_comment(raw);
        if cleaned.trim().is_empty() {
            continue;
        }
        let indent = cleaned.len() - cleaned.trim_start_matches(' ').len();
        let trimmed = cleaned.trim_start_matches(' ');
        if trimmed.starts_with('\t') {
            return Err("tab indentation in YAML".to_owned());
        }
        lines.push(YamlLine {
            indent,
            text: trimmed.to_owned(),
        });
    }
    if lines.is_empty() {
        return Ok(Yaml::Null);
    }
    let indent = lines[0].indent;
    let (node, next) = parse_yaml_block(&lines, 0, indent)?;
    if next != lines.len() {
        return Err(format!(
            "unparsed YAML trailing content at line index {next}: {:?}",
            lines[next]
        ));
    }
    Ok(node)
}

// ---------------------------------------------------------------------------
// Grim source discovery and helpers.
// ---------------------------------------------------------------------------

fn grim_root() -> PathBuf {
    if let Ok(env) = std::env::var("GRIM_SRC") {
        if !env.is_empty() {
            return PathBuf::from(env);
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Grim")
}

fn read_file(path: &Path) -> TestResult<String> {
    fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))
}

fn check_bool(root: &Yaml, path: &str, actual: bool) -> TestResult {
    let expected = yaml_bool(get_path(root, path)?, path)?;
    assert_eq!(expected, actual, "config parity mismatch at {path}");
    Ok(())
}

fn check_i64(root: &Yaml, path: &str, actual: i64) -> TestResult {
    let expected = yaml_i64(get_path(root, path)?, path)?;
    assert_eq!(expected, actual, "config parity mismatch at {path}");
    Ok(())
}

fn check_f64(root: &Yaml, path: &str, actual: f64) -> TestResult {
    let expected = yaml_f64(get_path(root, path)?, path)?;
    assert!(
        (expected - actual).abs() < 1e-12,
        "config parity mismatch at {path}: Grim {expected} vs Rust {actual}"
    );
    Ok(())
}

fn check_string(root: &Yaml, path: &str, actual: &str) -> TestResult {
    let expected = yaml_str(get_path(root, path)?, path)?;
    assert_eq!(expected, actual, "config parity mismatch at {path}");
    Ok(())
}

fn check_string_list(root: &Yaml, path: &str, actual: &[String]) -> TestResult {
    let expected = yaml_string_list(get_path(root, path)?, path)?;
    assert_eq!(expected, actual, "config parity mismatch at {path}");
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. Config, messages, discord and punishments YAML parity.
// ---------------------------------------------------------------------------

#[test]
fn config_defaults_match_grim_en_yml() -> TestResult {
    let cfg = GrimConfig::default();
    let root = parse_yaml(&read_file(
        &grim_root().join("common/src/main/resources/config/en.yml"),
    )?)?;

    check_bool(&root, "alerts.print-to-console", cfg.alerts.print_to_console)?;
    check_bool(&root, "alerts.proxy.send", cfg.alerts.proxy_send)?;
    check_bool(&root, "alerts.proxy.receive", cfg.alerts.proxy_receive)?;
    check_bool(&root, "verbose.print-to-console", cfg.verbose.print_to_console)?;

    check_string_list(
        &root,
        "client-brand.ignored-clients",
        &cfg.client_brand.ignored_clients,
    )?;
    check_bool(
        &root,
        "client-brand.disconnect-blacklisted-forge-versions",
        cfg.client_brand.disconnect_blacklisted_forge_versions,
    )?;
    check_bool(&root, "spectators.hide-regardless", cfg.spectators.hide_regardless)?;
    check_string_list(
        &root,
        "spectators.allowed-worlds",
        &cfg.spectators.allowed_worlds,
    )?;

    check_i64(
        &root,
        "max-transaction-time",
        cfg.max_transaction_time as i64,
    )?;
    check_bool(
        &root,
        "disable-pong-cancelling",
        cfg.disable_pong_cancelling,
    )?;
    check_bool(
        &root,
        "disable-default-resync-handler",
        cfg.disable_default_resync_handler,
    )?;
    check_bool(
        &root,
        "cancel-duplicate-packet",
        cfg.cancel_duplicate_packet,
    )?;
    check_bool(
        &root,
        "ignore-duplicate-packet-rotation",
        cfg.ignore_duplicate_packet_rotation,
    )?;

    check_f64(
        &root,
        "Simulation.setback-decay-multiplier",
        cfg.simulation.setback_decay_multiplier,
    )?;
    check_f64(&root, "Simulation.threshold", cfg.simulation.threshold)?;
    check_f64(
        &root,
        "Simulation.immediate-setback-threshold",
        cfg.simulation.immediate_setback_threshold,
    )?;
    check_f64(&root, "Simulation.max-advantage", cfg.simulation.max_advantage)?;
    check_f64(&root, "Simulation.max-ceiling", cfg.simulation.max_ceiling)?;
    check_f64(
        &root,
        "Simulation.setback-violation-threshold",
        cfg.simulation.setback_violation_threshold,
    )?;

    check_f64(&root, "Phase.setbackvl", cfg.phase.setback_vl)?;
    check_f64(&root, "Phase.decay", cfg.phase.decay)?;
    check_i64(
        &root,
        "AirLiquidPlace.cancelvl",
        i64::from(cfg.place_cancel_vl.air_liquid_place),
    )?;
    check_i64(
        &root,
        "FabricatedPlace.cancelvl",
        i64::from(cfg.place_cancel_vl.fabricated_place),
    )?;
    check_i64(
        &root,
        "FarPlace.cancelvl",
        i64::from(cfg.place_cancel_vl.far_place),
    )?;
    check_i64(
        &root,
        "PositionPlace.cancelvl",
        i64::from(cfg.place_cancel_vl.position_place),
    )?;
    check_i64(
        &root,
        "RotationPlace.cancelvl",
        i64::from(cfg.place_cancel_vl.rotation_place),
    )?;

    check_f64(&root, "NoSlow.threshold", cfg.no_slow.threshold)?;
    check_f64(&root, "NoSlow.setbackvl", cfg.no_slow.setback_vl)?;
    check_f64(&root, "NoSlow.decay", cfg.no_slow.decay)?;

    check_f64(
        &root,
        "Knockback.setback-decay-multiplier",
        cfg.knockback.setback_decay_multiplier,
    )?;
    check_f64(&root, "Knockback.threshold", cfg.knockback.threshold)?;
    check_f64(
        &root,
        "Knockback.immediate-setback-threshold",
        cfg.knockback.immediate_setback_threshold,
    )?;
    check_f64(&root, "Knockback.max-advantage", cfg.knockback.max_advantage)?;
    check_f64(&root, "Knockback.max-ceiling", cfg.knockback.max_ceiling)?;

    check_f64(&root, "Explosion.threshold", cfg.explosion.threshold)?;
    check_f64(&root, "Explosion.setbackvl", cfg.explosion.setback_vl)?;

    check_f64(&root, "TimerA.setbackvl", cfg.timer_a.setback_vl)?;
    check_f64(&root, "TimerA.drift", cfg.timer_a.drift_ms)?;
    check_i64(
        &root,
        "TimerLimit.ping-abuse-limit-threshold",
        cfg.timer_limit.ping_abuse_limit_threshold_ms,
    )?;
    check_f64(&root, "NegativeTimer.drift", cfg.negative_timer.drift_ms)?;
    check_f64(&root, "VehicleTimer.setbackvl", cfg.vehicle_timer.setback_vl)?;

    check_f64(
        &root,
        "FastBreak.break-threshold",
        cfg.fast_break.break_threshold_ms,
    )?;
    check_f64(
        &root,
        "FastBreak.delay-threshold",
        cfg.fast_break.delay_threshold_ms,
    )?;
    check_bool(
        &root,
        "PacketOrderI.exempt-placing-while-digging",
        cfg.packet_order_i.exempt_placing_while_digging,
    )?;

    check_f64(&root, "Reach.threshold", cfg.reach.threshold)?;
    check_bool(
        &root,
        "Reach.block-impossible-hits",
        cfg.reach.block_impossible_hits,
    )?;
    check_bool(&root, "Reach.enable-post-packet", cfg.reach.enable_post_packet)?;

    check_bool(
        &root,
        "exploit.allow-sprint-jumping-when-using-elytra",
        cfg.exploit.allow_sprint_jumping_when_using_elytra,
    )?;
    check_bool(
        &root,
        "exploit.allow-building-on-ghostblocks",
        cfg.exploit.allow_building_on_ghostblocks,
    )?;
    check_i64(
        &root,
        "exploit.distance-to-check-if-ghostblocks",
        i64::from(cfg.exploit.distance_to_check_for_ghostblocks),
    )?;

    check_bool(&root, "experimental-checks", cfg.experimental_checks)?;
    check_bool(
        &root,
        "reset-item-usage-on-item-update",
        cfg.reset_item_usage_on_item_update,
    )?;
    check_bool(
        &root,
        "reset-item-usage-on-attack",
        cfg.reset_item_usage_on_attack,
    )?;
    check_bool(
        &root,
        "reset-item-usage-on-slot-change",
        cfg.reset_item_usage_on_slot_change,
    )?;
    check_bool(
        &root,
        "reset-item-usage-on-item-use",
        cfg.reset_item_usage_on_item_use,
    )?;
    check_i64(
        &root,
        "packet-spam-threshold",
        cfg.packet_spam_threshold as i64,
    )?;
    check_bool(&root, "debug-packet-cancel", cfg.debug_packet_cancel)?;
    check_i64(
        &root,
        "max-ping-out-of-flying",
        cfg.max_ping_out_of_flying,
    )?;
    check_i64(
        &root,
        "max-ping-firework-boost",
        cfg.max_ping_firework_boost,
    )?;
    check_i64(
        &root,
        "update-permission-ticks",
        i64::from(cfg.update_permission_ticks),
    )?;
    Ok(())
}

#[test]
fn messages_defaults_match_grim_en_yml() -> TestResult {
    let cfg = GrimConfig::default();
    let root = parse_yaml(&read_file(
        &grim_root().join("common/src/main/resources/messages/en.yml"),
    )?)?;

    check_string(&root, "prefix", &cfg.messages.prefix)?;
    check_string(&root, "alerts-format", &cfg.messages.alerts_format)?;
    check_string(
        &root,
        "alerts-format-proxy",
        &cfg.messages.alerts_format_proxy,
    )?;
    check_string(&root, "alerts-enabled", &cfg.messages.alerts_enabled)?;
    check_string(&root, "alerts-disabled", &cfg.messages.alerts_disabled)?;
    check_string(&root, "verbose-enabled", &cfg.messages.verbose_enabled)?;
    check_string(&root, "verbose-disabled", &cfg.messages.verbose_disabled)?;
    check_string(&root, "brands-enabled", &cfg.messages.brands_enabled)?;
    check_string(&root, "brands-disabled", &cfg.messages.brands_disabled)?;
    check_string(
        &root,
        "client-brand-format",
        &cfg.messages.client_brand_format,
    )?;
    check_string(
        &root,
        "experimental-symbol",
        &cfg.messages.experimental_symbol,
    )?;
    check_string(
        &root,
        "disconnect.timeout",
        &cfg.messages.disconnect_timeout,
    )?;
    check_string(
        &root,
        "disconnect.closed",
        &cfg.messages.disconnect_closed,
    )?;
    check_string(
        &root,
        "disconnect.error",
        &cfg.messages.disconnect_error,
    )?;
    check_string(&root, "reloaded", &cfg.messages.reloaded)?;
    Ok(())
}

#[test]
fn discord_defaults_match_grim_en_yml() -> TestResult {
    let cfg = GrimConfig::default();
    let root = parse_yaml(&read_file(
        &grim_root().join("common/src/main/resources/discord/en.yml"),
    )?)?;

    check_bool(&root, "enabled", cfg.discord.enabled)?;
    check_string(&root, "webhook", &cfg.discord.webhook)?;
    check_bool(
        &root,
        "disable-webhook-validation",
        cfg.discord.disable_webhook_validation,
    )?;
    check_string(&root, "embed-title", &cfg.discord.embed_title)?;
    check_string(&root, "embed-color", &cfg.discord.embed_color)?;
    check_bool(
        &root,
        "include-timestamp",
        cfg.discord.include_timestamp,
    )?;
    check_string(
        &root,
        "backtick-replacement-char",
        &cfg.discord.backtick_replacement_char,
    )?;
    check_string_list(
        &root,
        "violation-content",
        &cfg.discord.violation_content,
    )?;
    Ok(())
}

#[test]
fn punishments_defaults_match_grim_en_yml() -> TestResult {
    let cfg = GrimConfig::default();
    let root = parse_yaml(&read_file(
        &grim_root().join("common/src/main/resources/punishments/en.yml"),
    )?)?;
    let groups_node = get_path(&root, "Punishments")?;
    let Yaml::Map(groups) = groups_node else {
        return Err("Punishments is not a map".to_owned());
    };
    assert_eq!(
        groups.len(),
        cfg.punishments.len(),
        "punishment group count differs from Grim"
    );
    for ((name, node), group) in groups.iter().zip(cfg.punishments.iter()) {
        assert_eq!(name, &group.name, "punishment group order/name mismatch");
        let after = yaml_i64(
            get_path(node, "remove-violations-after")?,
            "remove-violations-after",
        )?;
        assert_eq!(
            after,
            i64::try_from(group.remove_violations_after_secs)
                .map_err(|e| format!("bad remove-violations-after: {e}"))?,
            "remove-violations-after mismatch in {name}"
        );
        let checks = yaml_string_list(get_path(node, "checks")?, "checks")?;
        assert_eq!(checks, group.checks, "checks mismatch in {name}");
        let commands = yaml_string_list(get_path(node, "commands")?, "commands")?;
        assert_eq!(commands, group.commands, "commands mismatch in {name}");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 2. Java @CheckData metadata parity against Rust CheckSuite.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct JavaCheckMeta {
    name: String,
    config_name: String,
    alt_name: String,
    description: String,
    stable_key: String,
    default_decay: f64,
    default_setback_vl: f64,
    experimental: bool,
}

fn unescape_java_string(inner: &str) -> TestResult<String> {
    let mut out = String::new();
    let mut it = inner.chars().peekable();
    while let Some(ch) = it.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let Some(esc) = it.next() else {
            return Err("trailing backslash in Java string".to_owned());
        };
        match esc {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '"' => out.push('"'),
            '\'' => out.push('\''),
            '\\' => out.push('\\'),
            'u' => {
                let mut hex = String::new();
                for _ in 0..4 {
                    match it.next() {
                        Some(c) => hex.push(c),
                        None => return Err("truncated unicode escape".to_owned()),
                    }
                }
                let code = u32::from_str_radix(&hex, 16)
                    .map_err(|e| format!("bad unicode escape {hex}: {e}"))?;
                let c = char::from_u32(code)
                    .ok_or_else(|| format!("invalid unicode scalar {code}"))?;
                out.push(c);
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

fn parse_java_string(raw: &str) -> TestResult<String> {
    let t = raw.trim();
    let Some(inner) = t.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return Err(format!("expected Java string literal, got {raw}"));
    };
    unescape_java_string(inner)
}

fn split_java_args(args: &str) -> TestResult<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_string = false;
    let mut escaped = false;
    let mut depth = 0usize;
    for ch in args.chars() {
        if in_string {
            cur.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                cur.push(ch);
            }
            '(' | '{' => {
                depth += 1;
                cur.push(ch);
            }
            ')' | '}' => {
                if depth == 0 {
                    return Err(format!("unbalanced annotation args: {args}"));
                }
                depth -= 1;
                cur.push(ch);
            }
            ',' if depth == 0 => {
                out.push(cur.trim().to_owned());
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    if in_string || depth != 0 {
        return Err(format!("unterminated annotation args: {args}"));
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_owned());
    }
    Ok(out)
}

fn parse_check_data(text: &str, class: &str) -> TestResult<Option<JavaCheckMeta>> {
    let marker = "@CheckData(";
    let Some(start) = text.find(marker) else {
        return Ok(None);
    };
    let bytes = text.as_bytes();
    let mut i = start + marker.len();
    let mut depth = 1usize;
    let mut in_string = false;
    let mut escaped = false;
    while i < bytes.len() && depth > 0 {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
        } else {
            match b {
                b'"' => in_string = true,
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
        }
        i += 1;
    }
    if depth != 0 {
        return Err(format!("unterminated @CheckData in {class}"));
    }
    let args = &text[start + marker.len()..i - 1];

    let mut meta = JavaCheckMeta {
        name: String::new(),
        config_name: "DEFAULT".to_owned(),
        alt_name: "UNKNOWN".to_owned(),
        description: "No description provided".to_owned(),
        stable_key: String::new(),
        default_decay: 0.05,
        default_setback_vl: 25.0,
        experimental: false,
    };

    for arg in split_java_args(args)? {
        if arg.is_empty() {
            continue;
        }
        let Some((key, value)) = arg.split_once('=') else {
            return Err(format!("malformed @CheckData argument in {class}: {arg}"));
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "name" => meta.name = parse_java_string(value)?,
            "configName" => meta.config_name = parse_java_string(value)?,
            "alternativeName" => meta.alt_name = parse_java_string(value)?,
            "description" => meta.description = parse_java_string(value)?,
            "stableKey" => meta.stable_key = parse_java_string(value)?,
            "decay" => {
                meta.default_decay = value
                    .parse::<f64>()
                    .map_err(|e| format!("bad decay in {class}: {e}"))?;
            }
            "setback" => {
                meta.default_setback_vl = value
                    .parse::<f64>()
                    .map_err(|e| format!("bad setback in {class}: {e}"))?;
            }
            "experimental" => {
                meta.experimental = match value {
                    "true" => true,
                    "false" => false,
                    _ => return Err(format!("bad experimental in {class}: {value}")),
                };
            }
            _ => return Err(format!("unknown @CheckData key {key} in {class}")),
        }
    }
    if meta.name.is_empty() {
        return Err(format!("missing @CheckData name in {class}"));
    }
    if meta.stable_key.is_empty() {
        return Err(format!("missing @CheckData stableKey in {class}"));
    }
    if meta.config_name == "DEFAULT" {
        meta.config_name = meta.name.clone();
    }
    Ok(Some(meta))
}

fn collect_java_files(dir: &Path, out: &mut Vec<PathBuf>) -> TestResult {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            collect_java_files(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("java") {
            out.push(path);
        }
    }
    Ok(())
}

#[test]
fn check_metadata_matches_grim_java_source() -> TestResult {
    let checks_dir = grim_root().join("common/src/main/java/ac/grim/grimac/checks/impl");
    let mut files = Vec::new();
    collect_java_files(&checks_dir, &mut files)?;

    let mut java_meta: BTreeMap<String, JavaCheckMeta> = BTreeMap::new();
    for path in files {
        let Some(class) = path.file_stem().and_then(|s| s.to_str()) else {
            return Err(format!("bad java filename {}", path.display()));
        };
        let text = read_file(&path)?;
        if let Some(meta) = parse_check_data(&text, class)? {
            let _ = java_meta.insert(class.to_owned(), meta);
        }
    }

    let manager = read_file(
        &grim_root().join("common/src/main/java/ac/grim/grimac/manager/CheckManager.java"),
    )?;
    let mut registered: BTreeSet<String> = BTreeSet::new();
    let mut rest = manager.as_str();
    while let Some(pos) = rest.find(".put(") {
        let after = &rest[pos + ".put(".len()..];
        if let Some(class_pos) = after.find(".class") {
            let token = after[..class_pos].trim();
            if !token.is_empty()
                && token
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                && java_meta.contains_key(token)
            {
                let _ = registered.insert(token.to_owned());
            }
        }
        rest = &rest[pos + ".put(".len()..];
    }

    let cfg = GrimConfig::default();
    let punishments = PunishmentManager::from_config(&cfg);
    let suite = CheckSuite::new(&cfg, &punishments);
    let states = suite.all_states();
    assert_eq!(
        states.len(),
        129,
        "registered check count must equal Grim CheckManager"
    );
    assert_eq!(
        registered.len(),
        129,
        "Grim CheckManager annotated registration count changed"
    );

    let mut rust_meta: BTreeMap<&'static str, _> = BTreeMap::new();
    for state in &states {
        let prev = rust_meta.insert(state.meta.name, state.meta);
        assert!(
            prev.is_none(),
            "duplicate Rust check metadata name {}",
            state.meta.name
        );
    }

    let mut java_names: BTreeSet<String> = BTreeSet::new();
    for class in &registered {
        let jm = java_meta
            .get(class)
            .ok_or_else(|| format!("missing Java metadata for {class}"))?;
        let _ = java_names.insert(jm.name.clone());
        let rm = rust_meta
            .get(jm.name.as_str())
            .ok_or_else(|| format!("Rust is missing registered Grim check {}", jm.name))?;
        assert_eq!(rm.config_name, jm.config_name, "configName mismatch for {}", jm.name);
        assert_eq!(rm.alt_name, jm.alt_name, "alternativeName mismatch for {}", jm.name);
        assert_eq!(rm.stable_key, jm.stable_key, "stableKey mismatch for {}", jm.name);
        assert_eq!(rm.description, jm.description, "description mismatch for {}", jm.name);
        assert_eq!(
            rm.default_decay, jm.default_decay,
            "decay mismatch for {}",
            jm.name
        );
        assert_eq!(
            rm.default_setback_vl, jm.default_setback_vl,
            "setback mismatch for {}",
            jm.name
        );
        assert_eq!(
            rm.experimental, jm.experimental,
            "experimental mismatch for {}",
            jm.name
        );
    }
    let rust_names: BTreeSet<String> = rust_meta.keys().map(|s| (*s).to_owned()).collect();
    assert_eq!(
        rust_names, java_names,
        "Rust CheckSuite metadata names differ from Grim CheckManager registrations"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 3. PunishmentManager behavior parity with PunishmentManager.java.
// ---------------------------------------------------------------------------

fn test_manager() -> PunishmentManager {
    let mut cfg = GrimConfig::default();
    cfg.messages.prefix = "&bP".to_owned();
    cfg.messages.alerts_format =
        "%prefix%|%player%|%check_name%%experimental%|%vl%|%description%|%stable_key%|%verbose%"
            .to_owned();
    cfg.messages.alerts_format_proxy = "PROXY|%player%|%check_name%|%vl%|%verbose%".to_owned();
    cfg.messages.experimental_symbol = "*".to_owned();
    cfg.punishments = vec![PunishmentGroupConfig {
        name: "Test".to_owned(),
        checks: vec!["Foo".to_owned(), "Bar".to_owned()],
        commands: vec![
            "2:0 [alert]".to_owned(),
            "3:2 [proxy]".to_owned(),
            "1:1 [webhook]".to_owned(),
            "1:1 say %player% %check_name% %description% %stable_key% %vl% %verbose%".to_owned(),
            "1:1 [log]".to_owned(),
        ],
        remove_violations_after_secs: 300,
    }];
    PunishmentManager::from_config(&cfg)
}

#[test]
fn punishment_group_matching_matches_java() {
    let cfg = GrimConfig::default();
    let pm = PunishmentManager::from_config(&cfg);
    for name in ["Simulation", "GroundSpoof", "Timer", "TimerLimit", "NoFall"] {
        assert!(pm.is_check_enabled(name, "UNKNOWN"), "expected {name} in Simulation group");
    }
    assert!(pm.is_check_enabled("Reach", "UNKNOWN"));
    assert!(pm.is_check_enabled("Unknown", "Reach"), "alt name must match");
    assert!(pm.is_check_enabled("Baritone", "UNKNOWN"), "Grim yml lists Baritone in Misc");
    assert!(!pm.is_check_enabled("Phase", "UNKNOWN"), "Phase is not in punishments yml");
    assert!(!pm.is_check_enabled("NotACheck", "UNKNOWN"));
}

#[test]
fn punishment_actions_match_java_semantics() -> TestResult {
    let mut pm = test_manager();
    let foo = || ("Foo", "UNKNOWN", "Foo", "desc", "key");
    let bar = || ("Bar", "UNKNOWN", "Bar", "desc", "key");

    let (n1, a1, d1, s1, k1) = foo();
    let actions = pm.handle_violation_at(0, "Steve", n1, a1, d1, s1, k1, true, "<hi>");
    assert_eq!(actions.len(), 2, "first Foo flag: {actions:?}");
    assert!(matches!(
        &actions[0],
        PunishmentAction::Webhook { display_name, vl: 1, verbose }
            if display_name == "Foo" && verbose == "<hi>"
    ));
    assert!(matches!(
        &actions[1],
        PunishmentAction::Command { command }
            if command == "say Steve Foo desc key 1 \\<hi>"
    ));

    let (n2, a2, d2, s2, k2) = bar();
    let actions = pm.handle_violation_at(1, "Steve", n2, a2, d2, s2, k2, false, "<hi>");
    assert_eq!(actions.len(), 3, "first Bar flag: {actions:?}");
    assert!(matches!(
        &actions[0],
        PunishmentAction::Alert { formatted }
            if formatted == "&bP|Steve|Bar|1|desc|key|\\<hi>"
    ));
    assert!(matches!(
        &actions[1],
        PunishmentAction::Webhook { display_name, vl: 1, verbose }
            if display_name == "Bar" && verbose == "<hi>"
    ));
    assert!(matches!(
        &actions[2],
        PunishmentAction::Command { command }
            if command == "say Steve Bar desc key 1 \\<hi>"
    ));

    let (n3, a3, d3, s3, k3) = foo();
    let actions = pm.handle_violation_at(2, "Steve", n3, a3, d3, s3, k3, false, "<hi>");
    assert_eq!(actions.len(), 3, "third group violation: {actions:?}");
    assert!(matches!(
        &actions[0],
        PunishmentAction::Proxy { formatted }
            if formatted == "PROXY|Steve|Foo|2|\\<hi>"
    ));
    assert!(matches!(
        &actions[1],
        PunishmentAction::Webhook { display_name, vl: 2, .. } if display_name == "Foo"
    ));
    assert!(matches!(
        &actions[2],
        PunishmentAction::Command { command }
            if command == "say Steve Foo desc key 2 \\<hi>"
    ));

    let actions = pm.handle_violation_at(3, "Steve", n3, a3, d3, s3, k3, false, "<hi>");
    assert_eq!(actions.len(), 2, "fourth group violation: {actions:?}");
    assert!(matches!(
        &actions[0],
        PunishmentAction::Webhook { vl: 3, .. }
    ));
    assert!(matches!(
        &actions[1],
        PunishmentAction::Command { command }
            if command == "say Steve Foo desc key 3 \\<hi>"
    ));
    Ok(())
}

#[test]
fn violation_history_expiry_matches_java() -> TestResult {
    let mut cfg = GrimConfig::default();
    cfg.punishments = vec![PunishmentGroupConfig {
        name: "Expiry".to_owned(),
        checks: vec!["Foo".to_owned()],
        commands: vec!["2:0 [alert]".to_owned()],
        remove_violations_after_secs: 300,
    }];
    let max_age_ns: i64 = 300 * 1_000_000_000;
    let mut pm = PunishmentManager::from_config(&cfg);

    // Exactly max age is NOT expired (Java uses >).
    assert!(pm
        .handle_violation_at(0, "Steve", "Foo", "UNKNOWN", "Foo", "desc", "key", false, "")
        .is_empty());
    let at_boundary = pm.handle_violation_at(
        max_age_ns,
        "Steve",
        "Foo",
        "UNKNOWN",
        "Foo",
        "desc",
        "key",
        false,
        "",
    );
    assert_eq!(at_boundary.len(), 1, "entry at exact max age must still count");
    assert!(matches!(&at_boundary[0], PunishmentAction::Alert { .. }));

    // One nanosecond past max age IS expired.
    let mut pm = PunishmentManager::from_config(&cfg);
    assert!(pm
        .handle_violation_at(0, "Steve", "Foo", "UNKNOWN", "Foo", "desc", "key", false, "")
        .is_empty());
    assert!(pm
        .handle_violation_at(
            max_age_ns + 1,
            "Steve",
            "Foo",
            "UNKNOWN",
            "Foo",
            "desc",
            "key",
            false,
            ""
        )
        .is_empty());
    let after_expiry = pm.handle_violation_at(
        max_age_ns + 2,
        "Steve",
        "Foo",
        "UNKNOWN",
        "Foo",
        "desc",
        "key",
        false,
        "",
    );
    assert_eq!(after_expiry.len(), 1, "two fresh entries must fire the alert");
    Ok(())
}
