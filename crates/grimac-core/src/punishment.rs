//! Punishment groups, rolling violation history, alert manager, spectate manager,
//! and server-stall detector matching `manager/{PunishmentManager,AlertManagerImpl,SpectateManager,ServerStall}.java`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use uuid::Uuid;

use crate::config::{GrimConfig, PunishmentGroupConfig};
use crate::latency::now_nanos;

/// Rolling FIFO violation history per punishment group.
#[derive(Debug)]
struct ViolationHistory {
    max_age_nanos: i64,
    entries: VecDeque<(i64, String)>,
    counts: HashMap<String, usize>,
}

impl ViolationHistory {
    fn new(max_age_secs: u64) -> Self {
        Self {
            max_age_nanos: (max_age_secs as i64).saturating_mul(1_000_000_000),
            entries: VecDeque::new(),
            counts: HashMap::new(),
        }
    }

    fn record(&mut self, check_name: &str, now_ns: i64) {
        self.entries.push_back((now_ns, check_name.to_owned()));
        let count = self.counts.entry(check_name.to_owned()).or_insert(0);
        *count += 1;
        self.expire(now_ns);
    }

    fn expire(&mut self, now_ns: i64) {
        while let Some((ts, _)) = self.entries.front() {
            if now_ns.saturating_sub(*ts) > self.max_age_nanos {
                if let Some((_, name)) = self.entries.pop_front()
                    && let Some(c) = self.counts.get_mut(&name)
                {
                    if *c <= 1 {
                        self.counts.remove(&name);
                    } else {
                        *c -= 1;
                    }
                }
            } else {
                break;
            }
        }
    }

    fn count(&self, check_name: &str) -> usize {
        self.counts.get(check_name).copied().unwrap_or(0)
    }

    fn size(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Debug)]
struct ParsedCommand {
    threshold: usize,
    interval: usize,
    command: String,
    execute_count: usize,
    next_boundary: usize,
}

impl ParsedCommand {
    fn parse(raw: &str) -> Option<Self> {
        let (spec, cmd) = raw.split_once(' ')?;
        let (th, iv) = spec.split_once(':')?;
        let threshold = th.parse::<usize>().ok()?;
        let interval = iv.parse::<usize>().ok()?;
        Some(Self {
            threshold,
            interval,
            command: cmd.to_owned(),
            execute_count: 0,
            next_boundary: threshold,
        })
    }

    /// `PunishmentManager.advanceBoundary`: `nextBoundary += ((violationCount - nextBoundary) / interval + 1) * interval`.
    fn advance_boundary(&mut self, violation_count: usize) {
        if self.interval > 0 && violation_count >= self.next_boundary {
            self.next_boundary += ((violation_count - self.next_boundary) / self.interval + 1) * self.interval;
        }
    }
}

/// Active punishment group bound to a player.
#[derive(Debug)]
pub struct PunishmentGroup {
    pub name: String,
    match_tokens: Vec<(bool, String)>, // (negated, lowercase substring)
    commands: Vec<ParsedCommand>,
    history: ViolationHistory,
}

impl PunishmentGroup {
    #[must_use]
    pub fn from_config(cfg: &PunishmentGroupConfig) -> Self {
        let match_tokens = cfg
            .checks
            .iter()
            .map(|tok| {
                if let Some(stripped) = tok.strip_prefix('!') {
                    (true, stripped.to_ascii_lowercase())
                } else {
                    (false, tok.to_ascii_lowercase())
                }
            })
            .collect();
        let commands = cfg
            .commands
            .iter()
            .filter_map(|c| ParsedCommand::parse(c))
            .collect();
        Self {
            name: cfg.name.clone(),
            match_tokens,
            commands,
            history: ViolationHistory::new(cfg.remove_violations_after_secs),
        }
    }

    #[must_use]
    pub fn matches(&self, check_name: &str, alt_name: &str) -> bool {
        let cn = check_name.to_ascii_lowercase();
        let an = alt_name.to_ascii_lowercase();
        let mut matched = false;
        for (negated, token) in &self.match_tokens {
            let hit = cn.contains(token) || an.contains(token);
            if *negated && hit {
                return false;
            }
            if !*negated && hit {
                matched = true;
            }
        }
        matched
    }
}

/// Action returned by `PunishmentManager::handle_violation`.
#[derive(Debug, Clone)]
pub enum PunishmentAction {
    Alert { formatted: String },
    Webhook {
        display_name: String,
        vl: usize,
        verbose: String,
    },
    Proxy { formatted: String },
    Command { command: String },
}

/// `MessageUtil.miniMessageSafe`: escape MiniMessage tags in user-controlled verbose text.
fn mini_message_safe(input: &str) -> String {
    input.replace('<', "\\<")
}

/// Free form of PunishmentManager.replaceAlertPlaceholders so mutable group
/// iteration does not conflict with reading manager-level format strings.
#[allow(clippy::too_many_arguments)]
fn replace_alert_placeholders(
    alerts_format: &str,
    alerts_format_proxy: &str,
    prefix: &str,
    experimental_symbol: &str,
    original: &str,
    player_name: &str,
    display_name: &str,
    description: &str,
    stable_key: &str,
    experimental: bool,
    vl: usize,
    verbose: &str,
) -> String {
    let exp_sym = if experimental { experimental_symbol } else { "" };
    let replaced = original
        .replace("[alert]", alerts_format)
        .replace("[proxy]", alerts_format_proxy)
        .replace("%check_name%", display_name)
        .replace("%experimental%", exp_sym)
        .replace("%vl%", &vl.to_string())
        .replace("%description%", description)
        .replace("%stable_key%", stable_key)
        .replace("%prefix%", prefix)
        .replace("%player%", player_name);
    replaced.replace("%verbose%", &mini_message_safe(verbose))
}

/// Per-player punishment manager matching `PunishmentManager.java`.
#[derive(Debug)]
pub struct PunishmentManager {
    groups: Vec<PunishmentGroup>,
    alerts_format: String,
    alerts_format_proxy: String,
    prefix: String,
    experimental_symbol: String,
}

impl PunishmentManager {
    #[must_use]
    pub fn from_config(cfg: &GrimConfig) -> Self {
        let groups = cfg
            .punishments
            .iter()
            .map(PunishmentGroup::from_config)
            .collect();
        Self {
            groups,
            alerts_format: cfg.messages.alerts_format.clone(),
            alerts_format_proxy: cfg.messages.alerts_format_proxy.clone(),
            prefix: cfg.messages.prefix.clone(),
            experimental_symbol: cfg.messages.experimental_symbol.clone(),
        }
    }

    #[must_use]
    pub fn is_check_enabled(&self, check_name: &str, alt_name: &str) -> bool {
        self.groups.iter().any(|g| g.matches(check_name, alt_name))
    }

    /// `PunishmentManager.replaceAlertPlaceholders` + `MessageUtil.replacePlaceholders`.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_violation(
        &mut self,
        player_name: &str,
        check_name: &str,
        alt_name: &str,
        display_name: &str,
        description: &str,
        stable_key: &str,
        experimental: bool,
        verbose: &str,
    ) -> Vec<PunishmentAction> {
        self.handle_violation_at(
            now_nanos(),
            player_name,
            check_name,
            alt_name,
            display_name,
            description,
            stable_key,
            experimental,
            verbose,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_violation_at(
        &mut self,
        now_ns: i64,
        player_name: &str,
        check_name: &str,
        alt_name: &str,
        display_name: &str,
        description: &str,
        stable_key: &str,
        experimental: bool,
        verbose: &str,
    ) -> Vec<PunishmentAction> {
        let mut out = Vec::new();
        let alerts_format = self.alerts_format.clone();
        let alerts_format_proxy = self.alerts_format_proxy.clone();
        let prefix = self.prefix.clone();
        let experimental_symbol = self.experimental_symbol.clone();
        for group in &mut self.groups {
            if !group.matches(check_name, alt_name) {
                continue;
            }
            group.history.record(check_name, now_ns);
            let vl = group.history.count(check_name);
            let violation_count = group.history.size();
            for cmd in &mut group.commands {
                if violation_count < cmd.threshold {
                    // Interval commands re-arm after the active rolling count cools below their threshold.
                    cmd.next_boundary = cmd.threshold;
                    continue;
                }
                let should_run = if cmd.interval == 0 {
                    cmd.execute_count == 0
                } else {
                    violation_count >= cmd.next_boundary
                };
                if should_run {
                    let formatted = replace_alert_placeholders(
                        &alerts_format,
                        &alerts_format_proxy,
                        &prefix,
                        &experimental_symbol,
                        &cmd.command,
                        player_name,
                        display_name,
                        description,
                        stable_key,
                        experimental,
                        vl,
                        verbose,
                    );
                    if cmd.interval == 0 {
                        cmd.execute_count += 1;
                    } else {
                        cmd.advance_boundary(violation_count);
                    }
                    match cmd.command.as_str() {
                        "[alert]" => out.push(PunishmentAction::Alert {
                            formatted: replace_alert_placeholders(
                                &alerts_format,
                                &alerts_format_proxy,
                                &prefix,
                                &experimental_symbol,
                                "[alert]",
                                player_name,
                                display_name,
                                description,
                                stable_key,
                                experimental,
                                vl,
                                verbose,
                            ),
                        }),
                        "[log]" => {}
                        "[webhook]" => out.push(PunishmentAction::Webhook {
                            display_name: display_name.to_owned(),
                            vl,
                            verbose: verbose.to_owned(),
                        }),
                        "[proxy]" => out.push(PunishmentAction::Proxy {
                            formatted: replace_alert_placeholders(
                                &alerts_format,
                                &alerts_format_proxy,
                                &prefix,
                                &experimental_symbol,
                                "[proxy]",
                                player_name,
                                display_name,
                                description,
                                stable_key,
                                experimental,
                                vl,
                                verbose,
                            ),
                        }),
                        _ => out.push(PunishmentAction::Command { command: formatted }),
                    }
                }
                if cmd.interval > 0 {
                    cmd.execute_count += 1;
                }
            }
        }
        out
    }
}

/// Alert subscriber manager matching `AlertManagerImpl.java`.
#[derive(Debug)]
pub struct AlertManager {
    inner: Mutex<AlertState>,
}

#[derive(Debug)]
struct AlertState {
    alerts_players: HashSet<Uuid>,
    verbose_players: HashSet<Uuid>,
    brand_players: HashSet<Uuid>,
    alerts_console: bool,
    verbose_console: bool,
    brand_console: bool,
}

impl AlertManager {
    #[must_use]
    pub fn new(print_alerts_console: bool, print_verbose_console: bool) -> Self {
        Self {
            inner: Mutex::new(AlertState {
                alerts_players: HashSet::new(),
                verbose_players: HashSet::new(),
                brand_players: HashSet::new(),
                alerts_console: print_alerts_console,
                verbose_console: print_verbose_console,
                brand_console: print_alerts_console,
            }),
        }
    }

    pub fn set_alerts(&self, uuid: Uuid, enabled: bool) -> bool {
        let Ok(mut s) = self.inner.lock() else {
            return false;
        };
        if enabled {
            s.alerts_players.insert(uuid)
        } else {
            s.verbose_players.remove(&uuid);
            s.alerts_players.remove(&uuid)
        }
    }

    pub fn toggle_alerts(&self, uuid: Uuid) -> bool {
        let Ok(mut s) = self.inner.lock() else {
            return false;
        };
        if s.alerts_players.remove(&uuid) {
            // Disabling NORMAL auto-disables VERBOSE (GrimAC cascade rule).
            s.verbose_players.remove(&uuid);
            false
        } else {
            s.alerts_players.insert(uuid);
            true
        }
    }

    pub fn toggle_verbose(&self, uuid: Uuid) -> bool {
        let Ok(mut s) = self.inner.lock() else {
            return false;
        };
        if s.verbose_players.remove(&uuid) {
            false
        } else {
            // Enabling VERBOSE auto-enables NORMAL (GrimAC cascade rule).
            s.alerts_players.insert(uuid);
            s.verbose_players.insert(uuid);
            true
        }
    }

    pub fn toggle_brands(&self, uuid: Uuid) -> bool {
        let Ok(mut s) = self.inner.lock() else {
            return false;
        };
        if s.brand_players.remove(&uuid) {
            false
        } else {
            s.brand_players.insert(uuid);
            true
        }
    }

    pub fn handle_quit(&self, uuid: Uuid) {
        self.revoke_all(uuid);
    }

    /// Immediately remove a player from all staff alert/verbose/brand channels
    /// (called on leave, deop, or when a target no longer has staff permission).
    pub fn revoke_all(&self, uuid: Uuid) {
        if let Ok(mut s) = self.inner.lock() {
            s.alerts_players.remove(&uuid);
            s.verbose_players.remove(&uuid);
            s.brand_players.remove(&uuid);
        }
    }

    #[must_use]
    pub fn collect_alert(&self) -> (Vec<Uuid>, bool) {
        self.inner
            .lock()
            .map_or((Vec::new(), true), |s| {
                (s.alerts_players.iter().copied().collect(), s.alerts_console)
            })
    }

    #[must_use]
    pub fn collect_verbose(&self) -> (Vec<Uuid>, bool) {
        self.inner
            .lock()
            .map_or((Vec::new(), false), |s| {
                (s.verbose_players.iter().copied().collect(), s.verbose_console)
            })
    }

    #[must_use]
    pub fn collect_brand(&self) -> (Vec<Uuid>, bool) {
        self.inner
            .lock()
            .map_or((Vec::new(), true), |s| {
                (s.brand_players.iter().copied().collect(), s.brand_console)
            })
    }

    /// Encode a BungeeCord/Velocity `"Forward"` `"ALL"` `"GrimAC"` proxy alert plugin message.
    #[must_use]
    pub fn encode_proxy_alert_payload(message: &str) -> Vec<u8> {
        let mut inner = Vec::with_capacity(message.len() + 2);
        let mlen = (message.len().min(u16::MAX as usize)) as u16;
        inner.extend_from_slice(&mlen.to_be_bytes());
        inner.extend_from_slice(&message.as_bytes()[..usize::from(mlen)]);

        let write_utf = |buf: &mut Vec<u8>, s: &str| {
            let l = (s.len().min(u16::MAX as usize)) as u16;
            buf.extend_from_slice(&l.to_be_bytes());
            buf.extend_from_slice(&s.as_bytes()[..usize::from(l)]);
        };
        let mut out = Vec::with_capacity(inner.len() + 32);
        write_utf(&mut out, "Forward");
        write_utf(&mut out, "ALL");
        write_utf(&mut out, "GrimAC");
        let ilen = (inner.len().min(u16::MAX as usize)) as u16;
        out.extend_from_slice(&ilen.to_be_bytes());
        out.extend_from_slice(&inner[..usize::from(ilen)]);
        out
    }

    /// Encode a Java `CCustomPayload` packet body for channel `"bungeecord:main"`.
    #[must_use]
    pub fn encode_proxy_alert_packet(message: &str) -> Option<(i32, Vec<u8>)> {
        use pumpkin_protocol::ClientPacket;
        use pumpkin_protocol::java::client::play::CCustomPayload;
        use pumpkin_util::version::JavaMinecraftVersion;
        let data = Self::encode_proxy_alert_payload(message);
        let pkt = CCustomPayload::new("bungeecord:main", &data);
        let mut payload = Vec::with_capacity(data.len() + 24);
        pkt.write_packet_data(&mut payload, &JavaMinecraftVersion::V_26_4_1)
            .ok()?;
        Some((
            pumpkin_data::packet::clientbound::play::CUSTOM_PAYLOAD.0,
            payload,
        ))
    }
}

/// Spectate manager matching `SpectateManager.java`.
#[derive(Debug, Default)]
pub struct SpectateManager {
    spectating: Mutex<HashMap<Uuid, (pumpkin_util::GameMode, f64, f64, f64)>>,
    hidden: Mutex<HashSet<Uuid>>,
}

impl SpectateManager {
    pub fn on_login(&self, uuid: Uuid, hide_regardless: bool) {
        if hide_regardless && let Ok(mut h) = self.hidden.lock() {
            h.insert(uuid);
        }
    }

    pub fn on_quit(&self, uuid: Uuid) {
        if let Ok(mut s) = self.spectating.lock() {
            s.remove(&uuid);
        }
        if let Ok(mut h) = self.hidden.lock() {
            h.remove(&uuid);
        }
    }

    #[must_use]
    pub fn should_hide(&self, receiver: Uuid, target: Uuid) -> bool {
        if receiver == target {
            return false;
        }
        let spec_hidden = self
            .spectating
            .lock()
            .is_ok_and(|s| s.contains_key(&target) && !s.contains_key(&receiver));
        let always_hidden = self
            .hidden
            .lock()
            .is_ok_and(|h| h.contains(&target) && !h.contains(&receiver));
        spec_hidden || always_hidden
    }

    #[must_use]
    pub fn is_spectating(&self, uuid: Uuid) -> bool {
        self.spectating
            .lock()
            .is_ok_and(|s| s.contains_key(&uuid))
    }

    pub fn enable(&self, uuid: Uuid, prev_gamemode: pumpkin_util::GameMode, x: f64, y: f64, z: f64) {
        if let Ok(mut s) = self.spectating.lock() {
            s.insert(uuid, (prev_gamemode, x, y, z));
        }
    }

    pub fn disable(&self, uuid: Uuid) -> Option<(pumpkin_util::GameMode, f64, f64, f64)> {
        self.spectating.lock().ok()?.remove(&uuid)
    }
}

/// Server-stall detector matching `ServerStall.java` (250ms stall threshold).
#[derive(Debug)]
pub struct ServerStall {
    last_beat_nanos: AtomicI64,
    last_stall_ended_nanos: AtomicI64,
    running: AtomicBool,
}

impl Default for ServerStall {
    fn default() -> Self {
        let now = now_nanos();
        Self {
            last_beat_nanos: AtomicI64::new(now),
            last_stall_ended_nanos: AtomicI64::new(now - 60_000_000_000),
            running: AtomicBool::new(true),
        }
    }
}

impl ServerStall {
    pub const THRESHOLD_NANOS: i64 = 250_000_000;

    pub fn beat(&self) {
        let now = now_nanos();
        let prev = self.last_beat_nanos.swap(now, Ordering::Relaxed);
        if now.saturating_sub(prev) >= Self::THRESHOLD_NANOS {
            self.last_stall_ended_nanos.store(now, Ordering::Relaxed);
        }
    }

    #[must_use]
    pub fn has_stalled_since(&self, time_nanos: i64) -> bool {
        let now = now_nanos();
        let last = self.last_beat_nanos.load(Ordering::Relaxed);
        let ended = self.last_stall_ended_nanos.load(Ordering::Relaxed);
        now.saturating_sub(last) >= Self::THRESHOLD_NANOS || ended - time_nanos > 0
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    #[must_use]
    pub const fn beat_interval() -> Duration {
        Duration::from_millis(50)
    }
}
