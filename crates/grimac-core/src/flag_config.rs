//! Dedicated `flags.toml` configuration for per-flag warnings, setbacks,
//! kick/ban thresholds, custom ban/kick/warn console commands, and
//! high/low-ping false-ban protection.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Top-level `flags.toml` configuration loaded alongside `config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FlagConfig {
    pub commands: FlagCommandsConfig,
    pub ping_optimization: PingOptimizationConfig,
    pub global: GlobalFlagLimits,
    pub flags: BTreeMap<String, FlagRule>,
}

/// Customizable warn, kick, and ban commands & messages.
///
/// Supported placeholders:
/// `%prefix%`, `%player%`, `%uuid%`, `%check%`, `%check_name%`,
/// `%vl%`, `%max_vl%`, `%ping%`, `%verbose%`, `%experimental%`, `%reason%`.
///
/// Special command keywords:
/// - `"[kick]"` uses PumpkinMC's built-in WIT kick with `kick_message`.
/// - `"[ban]"` uses PumpkinMC's built-in WIT `ban_manager` with `ban_message`.
/// - Any other non-empty string executes directly as a console command
///   (e.g. `"ban %player% [Grim] Cheating (%check% x%vl%)"` or `"tempban %player% 7d %check%"`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FlagCommandsConfig {
    pub alert_format: String,
    pub warn_message: String,
    pub warn_command: String,
    pub kick_command: String,
    pub kick_message: String,
    pub ban_command: String,
    pub ban_message: String,
    pub repeat_offender_ban: bool,
    pub repeat_ban_vl: usize,
}

/// High-ping & low-ping stability and packet optimization settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PingOptimizationConfig {
    /// Grace period after join while chunks, teleports, and first pong settle.
    pub join_grace_ms: u64,
    /// Grace period after respawn or dimension change.
    pub respawn_grace_ms: u64,
    /// Ticks after confirming a teleport/setback where movement & timer settle cleanly.
    pub post_teleport_grace_ticks: i32,
    /// Smoothed ping (ms) above which high-ping compensation activates.
    pub high_ping_threshold_ms: i64,
    /// Maximum extra timer burst drift (ms) added for high-ping / jittery players.
    pub max_ping_timer_compensation_ms: i64,
    /// Gap (ms) between movement packets that indicates a client/network freeze burst.
    pub lag_spike_gap_ms: u64,
    /// Ticks to damp timer/simulation flags while catch-up packets drain after a lag spike.
    pub lag_spike_grace_ticks: i32,
    /// Maximum extra hitbox margin (blocks) added for high-ping PvP reach/hitbox checks.
    pub high_ping_reach_lenience: f64,
    /// If smoothed ping exceeds this value (ms), ping-sensitive checks downgrade auto-ban
    /// to alert/warn/kick instead of false-banning. Set to `0` to disable protection.
    pub max_ping_for_auto_ban_ms: i64,
    /// Multiplier applied to warn/kick/ban VL on ping-sensitive checks when ping is high.
    pub high_ping_vl_multiplier: f64,
    /// Minimum spacing (ms) between coalesced non-critical outbound ping packets.
    pub min_ping_interval_ms: u64,
    /// Idle heartbeat ping interval (ms) in `poll_data`.
    pub ping_heartbeat_ms: u64,
    /// Base cooldown (ms) between setbacks; automatically stretched to `max(this, ping*2 + 300)`.
    pub setback_cooldown_ms: u64,
    /// Skip Simulation/GroundSpoof/NoFall/Phase while the player's chunk is not yet loaded.
    pub exempt_unloaded_chunks: bool,
}

/// Global rolling-window VL limits (catches players combining multiple cheats).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalFlagLimits {
    /// Rolling window in seconds after which old violations expire automatically.
    pub vl_expire_seconds: u64,
    /// Global weighted VL to warn the player (`0` = disabled).
    pub global_warn_vl: usize,
    /// Global weighted VL to kick the player (`0` = disabled).
    pub global_kick_vl: usize,
    /// Global weighted VL to ban the player (`0` = disabled).
    pub global_ban_vl: usize,
    /// Auto-enable alerts once when an OP joins or is opped.
    pub op_auto_alerts: bool,
    /// When `true`, OPs are still checked and flagged normally.
    pub check_ops: bool,
}

/// Rule for one check or check category in `[flags.<Name>]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FlagRule {
    pub enabled: bool,
    pub alert: bool,
    pub alert_vl: usize,
    pub alert_interval: usize,
    pub warn_vl: usize,
    pub warn_interval: usize,
    pub setback: bool,
    pub setback_vl: usize,
    pub kick_vl: usize,
    pub ban_vl: usize,
    pub kick_command: String,
    pub ban_command: String,
    pub ping_sensitive: bool,
    pub vl_weight: usize,
}

impl Default for FlagCommandsConfig {
    fn default() -> Self {
        Self {
            alert_format: "%prefix% %player% failed %check%%experimental% (x%vl%/%max_vl%) [%ping%ms] %verbose%"
                .to_owned(),
            warn_message: "[Grim] Warning! Suspicious activity detected (%check% - %vl%/%max_vl%). Please disable any cheats!"
                .to_owned(),
            warn_command: String::new(),
            kick_command: "[kick]".to_owned(),
            kick_message: "[Grim] You have been kicked for excessive violations (%check% x%vl%). Repeat offenses will result in a ban!"
                .to_owned(),
            ban_command: "[ban]".to_owned(),
            ban_message: "[Grim] You have been banned for cheating (%check% x%vl%).".to_owned(),
            repeat_offender_ban: true,
            repeat_ban_vl: 15,
        }
    }
}

impl Default for PingOptimizationConfig {
    fn default() -> Self {
        Self {
            join_grace_ms: 3_500,
            respawn_grace_ms: 3_000,
            post_teleport_grace_ticks: 5,
            high_ping_threshold_ms: 150,
            max_ping_timer_compensation_ms: 800,
            lag_spike_gap_ms: 350,
            lag_spike_grace_ticks: 8,
            high_ping_reach_lenience: 0.15,
            max_ping_for_auto_ban_ms: 350,
            high_ping_vl_multiplier: 1.5,
            min_ping_interval_ms: 50,
            ping_heartbeat_ms: 250,
            setback_cooldown_ms: 500,
            exempt_unloaded_chunks: true,
        }
    }
}

impl Default for GlobalFlagLimits {
    fn default() -> Self {
        Self {
            vl_expire_seconds: 300,
            global_warn_vl: 12,
            global_kick_vl: 35,
            global_ban_vl: 65,
            op_auto_alerts: true,
            check_ops: true,
        }
    }
}

impl Default for FlagRule {
    fn default() -> Self {
        Self {
            enabled: true,
            alert: true,
            alert_vl: 3,
            alert_interval: 3,
            warn_vl: 8,
            warn_interval: 5,
            setback: false,
            setback_vl: 0,
            kick_vl: 25,
            ban_vl: 45,
            kick_command: String::new(),
            ban_command: String::new(),
            ping_sensitive: true,
            vl_weight: 1,
        }
    }
}

impl FlagRule {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn preset(
        enabled: bool,
        alert_vl: usize,
        alert_interval: usize,
        warn_vl: usize,
        setback: bool,
        setback_vl: usize,
        kick_vl: usize,
        ban_vl: usize,
        ping_sensitive: bool,
        vl_weight: usize,
    ) -> Self {
        Self {
            enabled,
            alert: alert_vl > 0,
            alert_vl,
            alert_interval,
            warn_vl,
            warn_interval: 5,
            setback,
            setback_vl,
            kick_vl,
            ban_vl,
            kick_command: String::new(),
            ban_command: String::new(),
            ping_sensitive,
            vl_weight,
        }
    }

    /// Maximum VL displayed in `%max_vl%` (prefers `ban_vl`, then `kick_vl`, then fallback).
    #[must_use]
    pub const fn display_max_vl(&self, global_ban_vl: usize) -> usize {
        if self.ban_vl > 0 {
            self.ban_vl
        } else if self.kick_vl > 0 {
            self.kick_vl
        } else if global_ban_vl > 0 {
            global_ban_vl
        } else {
            self.warn_vl
        }
    }
}

impl Default for FlagConfig {
    fn default() -> Self {
        let mut flags = BTreeMap::new();
        // Movement / Physics checks (allowed to setback once sustained VL is reached)
        flags.insert(
            "Simulation".to_owned(),
            FlagRule::preset(true, 2, 2, 6, true, 3, 20, 35, true, 1),
        );
        flags.insert(
            "GroundSpoof".to_owned(),
            FlagRule::preset(true, 3, 3, 8, true, 4, 20, 40, true, 1),
        );
        flags.insert(
            "NoFall".to_owned(),
            FlagRule::preset(true, 2, 2, 6, true, 3, 18, 35, true, 1),
        );
        flags.insert(
            "Phase".to_owned(),
            FlagRule::preset(true, 2, 2, 5, true, 2, 15, 30, true, 1),
        );
        flags.insert(
            "NoSlow".to_owned(),
            FlagRule::preset(true, 3, 3, 8, true, 5, 20, 35, true, 1),
        );
        flags.insert(
            "Timer".to_owned(),
            FlagRule::preset(true, 4, 4, 10, true, 6, 25, 45, true, 1),
        );
        // TickTimer: monitor-only by default (no setback/ban false positives on high ping or Via)
        flags.insert(
            "TickTimer".to_owned(),
            FlagRule::preset(true, 6, 6, 0, false, 0, 0, 0, true, 0),
        );
        flags.insert(
            "AntiKB".to_owned(),
            FlagRule::preset(true, 3, 3, 8, true, 5, 20, 40, true, 1),
        );
        flags.insert(
            "AntiExplosion".to_owned(),
            FlagRule::preset(true, 3, 3, 8, true, 5, 20, 40, true, 1),
        );
        flags.insert(
            "Elytra".to_owned(),
            FlagRule::preset(true, 3, 3, 8, true, 4, 20, 35, true, 1),
        );
        flags.insert(
            "Sprint".to_owned(),
            FlagRule::preset(true, 4, 4, 10, true, 6, 25, 45, true, 1),
        );
        flags.insert(
            "Vehicle".to_owned(),
            FlagRule::preset(true, 4, 4, 10, true, 6, 25, 45, true, 1),
        );

        // Combat checks (no movement setback!)
        flags.insert(
            "Reach".to_owned(),
            FlagRule::preset(true, 2, 2, 5, false, 0, 12, 22, true, 1),
        );
        flags.insert(
            "Hitboxes".to_owned(),
            FlagRule::preset(true, 3, 3, 8, false, 0, 18, 30, true, 1),
        );
        flags.insert(
            "Combat".to_owned(),
            FlagRule::preset(true, 4, 4, 10, false, 0, 20, 35, true, 1),
        );
        flags.insert(
            "Aim".to_owned(),
            FlagRule::preset(true, 5, 5, 12, false, 0, 30, 50, false, 1),
        );

        // Packet / Blatant exploits
        flags.insert(
            "Crash".to_owned(),
            FlagRule::preset(true, 1, 1, 1, false, 0, 3, 5, false, 3),
        );
        flags.insert(
            "BadPacketsI".to_owned(),
            FlagRule::preset(true, 1, 1, 2, true, 1, 5, 10, false, 2),
        );
        flags.insert(
            "BadPacketsD".to_owned(),
            FlagRule::preset(true, 1, 1, 2, false, 0, 5, 10, false, 2),
        );
        flags.insert(
            "BadPacketsN".to_owned(),
            FlagRule::preset(false, 0, 0, 0, false, 0, 0, 0, true, 0),
        );
        flags.insert(
            "BadPackets".to_owned(),
            FlagRule::preset(true, 5, 5, 12, false, 0, 25, 45, true, 1),
        );
        // Packet timing checks: alert/log only, never rubberband or false-ban laggy players
        flags.insert(
            "PacketOrder".to_owned(),
            FlagRule::preset(true, 6, 6, 0, false, 0, 0, 0, true, 0),
        );
        flags.insert(
            "Post".to_owned(),
            FlagRule::preset(true, 6, 6, 0, false, 0, 0, 0, true, 0),
        );
        flags.insert(
            "TransactionOrder".to_owned(),
            FlagRule::preset(true, 6, 6, 0, false, 0, 0, 0, true, 0),
        );

        // World / Misc checks
        flags.insert(
            "Place".to_owned(),
            FlagRule::preset(true, 4, 4, 10, false, 0, 25, 45, true, 1),
        );
        flags.insert(
            "Break".to_owned(),
            FlagRule::preset(true, 4, 4, 10, false, 0, 25, 45, true, 1),
        );
        flags.insert(
            "MultiActions".to_owned(),
            FlagRule::preset(true, 5, 5, 12, false, 0, 25, 45, true, 1),
        );
        flags.insert(
            "Chat".to_owned(),
            FlagRule::preset(true, 3, 3, 6, false, 0, 12, 25, false, 1),
        );
        flags.insert(
            "Exploit".to_owned(),
            FlagRule::preset(true, 2, 2, 4, false, 0, 8, 15, false, 2),
        );
        // GrimAC dummy check: disabled by default
        flags.insert(
            "FlightA".to_owned(),
            FlagRule::preset(false, 0, 0, 0, false, 0, 0, 0, true, 0),
        );
        flags.insert("Default".to_owned(), FlagRule::default());

        Self {
            commands: FlagCommandsConfig::default(),
            ping_optimization: PingOptimizationConfig::default(),
            global: GlobalFlagLimits::default(),
            flags,
        }
    }
}

impl FlagConfig {
    /// Parse and normalize `flags.toml` from a TOML string (used by host-managed storage such as Calcite `data_folder`).
    pub fn from_toml_str(text: &str) -> Result<Self, String> {
        let mut cfg: Self =
            toml::from_str(text).map_err(|e| format!("failed to parse flags.toml: {e}"))?;
        cfg.normalize();
        Ok(cfg)
    }

    /// Load `flags.toml` from `path`, creating a richly documented default file if missing.
    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            let mut cfg = Self::default();
            cfg.normalize();
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(path, Self::default_template_toml());
            return Ok(cfg);
        }
        let text =
            fs::read_to_string(path).map_err(|e| format!("failed to read flags.toml: {e}"))?;
        Self::from_toml_str(&text)
    }

    /// Clamp config values to safe bounds.
    pub fn normalize(&mut self) {
        self.ping_optimization.post_teleport_grace_ticks =
            self.ping_optimization.post_teleport_grace_ticks.clamp(0, 40);
        self.ping_optimization.high_ping_threshold_ms =
            self.ping_optimization.high_ping_threshold_ms.clamp(50, 2_000);
        self.ping_optimization.max_ping_timer_compensation_ms = self
            .ping_optimization
            .max_ping_timer_compensation_ms
            .clamp(0, 5_000);
        self.ping_optimization.lag_spike_grace_ticks =
            self.ping_optimization.lag_spike_grace_ticks.clamp(0, 60);
        self.ping_optimization.high_ping_reach_lenience = self
            .ping_optimization
            .high_ping_reach_lenience
            .clamp(0.0, 0.5);
        self.ping_optimization.high_ping_vl_multiplier = self
            .ping_optimization
            .high_ping_vl_multiplier
            .clamp(1.0, 4.0);
        self.ping_optimization.min_ping_interval_ms =
            self.ping_optimization.min_ping_interval_ms.clamp(0, 500);
        self.ping_optimization.ping_heartbeat_ms =
            self.ping_optimization.ping_heartbeat_ms.clamp(50, 5_000);
        self.ping_optimization.setback_cooldown_ms =
            self.ping_optimization.setback_cooldown_ms.clamp(100, 10_000);
        self.global.vl_expire_seconds = self.global.vl_expire_seconds.clamp(10, 86_400);
    }

    /// Resolve the effective `(category_key, FlagRule)` for a check.
    ///
    /// Priority:
    /// 1. Exact `check_name` (case-insensitive, e.g. `BadPacketsI`, `TickTimer`, `Simulation`)
    /// 2. Exact `config_name` (e.g. `Knockback`, `TimerA`)
    /// 3. Exact `alt_name` (if not `"UNKNOWN"`)
    /// 4. Category name (e.g. `BadPackets`, `Timer`, `Place`, `Break`, `Elytra`, `Sprint`, ...)
    /// 5. `"Default"` rule
    #[must_use]
    pub fn resolve_rule(
        &self,
        check_name: &str,
        config_name: &str,
        alt_name: &str,
    ) -> (String, FlagRule) {
        if let Some((k, r)) = self.find_ci(check_name) {
            return (k, r);
        }
        if !config_name.is_empty()
            && !config_name.eq_ignore_ascii_case(check_name)
            && let Some((k, r)) = self.find_ci(config_name)
        {
            return (k, r);
        }
        if !alt_name.is_empty()
            && !alt_name.eq_ignore_ascii_case("UNKNOWN")
            && let Some((k, r)) = self.find_ci(alt_name)
        {
            return (k, r);
        }
        let cat = Self::category_of(check_name);
        if let Some((k, r)) = self.find_ci(cat) {
            return (k, r);
        }
        if let Some((k, r)) = self.find_ci("Default") {
            return (k, r);
        }
        (cat.to_owned(), FlagRule::default())
    }

    fn find_ci(&self, key: &str) -> Option<(String, FlagRule)> {
        if let Some(rule) = self.flags.get(key) {
            return Some((key.to_owned(), rule.clone()));
        }
        self.flags
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(k, r)| (k.clone(), r.clone()))
    }

    /// Map a concrete check name onto its default category key in `[flags.*]`.
    #[must_use]
    pub fn category_of(check_name: &str) -> &'static str {
        match check_name {
            "Simulation" => "Simulation",
            "GroundSpoof" => "GroundSpoof",
            "NoFall" => "NoFall",
            "Phase" => "Phase",
            "NoSlow" => "NoSlow",
            "TickTimer" => "TickTimer",
            "Timer" | "TimerA" | "TimerLimit" | "NegativeTimer" | "VehicleTimer" => "Timer",
            "AntiKB" | "Knockback" | "AntiKnockback" => "AntiKB",
            "AntiExplosion" | "Explosion" => "AntiExplosion",
            "Reach" => "Reach",
            "Hitboxes" => "Hitboxes",
            "Post" => "Post",
            "TransactionOrder" => "TransactionOrder",
            "FlightA" => "FlightA",
            "Baritone" => "Aim",
            "FastStab" | "SelfInteract" => "Combat",
            n if n.starts_with("BadPackets") => "BadPackets",
            n if n.starts_with("PacketOrder") => "PacketOrder",
            n if n.starts_with("Crash") => "Crash",
            n if n.ends_with("Place") => "Place",
            n if n.ends_with("Break") || n.starts_with("PositionBreak") => "Break",
            n if n.starts_with("Elytra") || n.ends_with("Elytra") => "Elytra",
            n if n.ends_with("Sprint") => "Sprint",
            n if n.starts_with("MultiActions") => "MultiActions",
            n if n.starts_with("Vehicle") => "Vehicle",
            n if n.starts_with("Aim") => "Aim",
            n if n.contains("Interact") => "Combat",
            n if n.starts_with("Chat") => "Chat",
            n if n.starts_with("Exploit") => "Exploit",
            _ => "Default",
        }
    }

    /// Effective threshold adjusted for high ping when `rule.ping_sensitive` is true.
    #[must_use]
    pub fn effective_threshold(&self, base_vl: usize, rule: &FlagRule, smoothed_ping_ms: i64) -> usize {
        if base_vl == 0 {
            return 0;
        }
        if rule.ping_sensitive && smoothed_ping_ms > self.ping_optimization.high_ping_threshold_ms {
            let scaled = (base_vl as f64 * self.ping_optimization.high_ping_vl_multiplier).ceil();
            (scaled as usize).max(base_vl)
        } else {
            base_vl
        }
    }

    /// Returns `true` if auto-ban should be suppressed due to very high ping on a ping-sensitive check.
    #[must_use]
    pub const fn should_block_auto_ban_for_ping(&self, rule: &FlagRule, smoothed_ping_ms: i64) -> bool {
        rule.ping_sensitive
            && self.ping_optimization.max_ping_for_auto_ban_ms > 0
            && smoothed_ping_ms >= self.ping_optimization.max_ping_for_auto_ban_ms
    }

    /// Format any message or command template with GrimAC placeholders.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn format_template(
        template: &str,
        prefix: &str,
        player: &str,
        uuid: &str,
        check: &str,
        vl: usize,
        max_vl: usize,
        ping_ms: i64,
        verbose: &str,
        experimental: &str,
        reason: &str,
    ) -> String {
        template
            .replace("%prefix%", prefix)
            .replace("%player%", player)
            .replace("%uuid%", uuid)
            .replace("%check_name%", check)
            .replace("%check%", check)
            .replace("%vl%", &vl.to_string())
            .replace("%max_vl%", &max_vl.to_string())
            .replace("%ping%", &ping_ms.to_string())
            .replace("%verbose%", verbose)
            .replace("%experimental%", experimental)
            .replace("%reason%", reason)
    }

    /// Commented default `flags.toml` written automatically on first startup.
    #[must_use]
    pub const fn default_template_toml() -> &'static str {
        r#"# ==============================================================================
# GrimAC-Pumpkin - Flag, Warning, Setback & Kick/Ban Configuration
# Runtime path: plugins/data/grimac-pumpkin/flags.toml
# After editing, reload in-game or from console with: /grim reload
# ==============================================================================
#
# Supported placeholders in messages and commands:
#   %prefix%       -> Alert prefix ([Grim])
#   %player%       -> Player username
#   %uuid%         -> Player UUID
#   %check%        -> Check/flag name (e.g. Simulation, Reach, Timer, CrashA)
#   %vl%           -> Current violation level (within the vl_expire_seconds window)
#   %max_vl%       -> Maximum VL threshold for this flag (ban_vl or kick_vl)
#   %ping%         -> Player's smoothed transaction ping (ms)
#   %verbose%      -> Technical details (offset, reach distance, etc.)
#   %experimental% -> "*" marker if the check is experimental
#
# Notes on kick_command / ban_command:
#   - Set "[kick]" -> uses PumpkinMC's built-in kick (with kick_message)
#   - Set "[ban]"  -> uses PumpkinMC's built-in ban manager (with ban_message)
#   - Or specify any console command (WITHOUT a leading /):
#       Example: ban_command = "ban %player% [Grim] Cheating (%check% x%vl%)"
#       Example: ban_command = "tempban %player% 7d Cheating %check% (VL %vl%)"
#       Example: kick_command = "kick %player% [Grim] Suspected cheating (%check%)"

[commands]
alert_format = "%prefix% %player% failed %check%%experimental% (x%vl%/%max_vl%) [%ping%ms] %verbose%"
# Warning message sent directly to the player's chat at warn_vl (set "" to disable)
warn_message = "[Grim] Warning! Suspicious activity detected (%check% - %vl%/%max_vl%). Please disable any cheats!"
# Optional extra console command executed on warning (leave "" to only send warn_message)
warn_command = ""
# Kick command executed at kick_vl ("[kick]" or a custom console command)
kick_command = "[kick]"
kick_message = "[Grim] You have been kicked for excessive violations (%check% x%vl%). Repeat offenses will result in a ban!"
# Ban command executed at ban_vl ("[ban]" or a custom console command)
ban_command = "[ban]"
ban_message = "[Grim] You have been banned for cheating (%check% x%vl%)."
# Immediately ban repeat offenders (tracked in offenders.json) who rejoin and reach repeat_ban_vl
repeat_offender_ban = true
repeat_ban_vl = 15

# ==============================================================================
# High-Ping & Low-Ping Optimization (minimizes false bans & false rubberbanding)
# ==============================================================================
[ping_optimization]
# Exempt ping-sensitive flags for 3.5s after joining while chunks & ping settle
join_grace_ms = 3500
# Exempt ping-sensitive flags for 3s after respawn or dimension change
respawn_grace_ms = 3000
# Exempt movement/timer for 5 ticks after each teleport/setback to prevent snap loops
post_teleport_grace_ticks = 5
# Smoothed ping (ms) above which high-ping compensation activates
high_ping_threshold_ms = 150
# Maximum extra Timer drift allowance (ms) for high-ping or jittery connections
max_ping_timer_compensation_ms = 800
# Silence threshold (ms) across BOTH movement and CLIENT_TICK_END treated as a real lag spike
lag_spike_gap_ms = 350
# Cooldown ticks after a lag spike so queued catch-up packets do not false-flag Timer/Simulation
lag_spike_grace_ticks = 8
# Maximum extra PvP hitbox margin (blocks) at high ping to avoid false Reach/Hitboxes flags
high_ping_reach_lenience = 0.15
# Anti-false-ban safeguard: when ping >= 350ms, ping-sensitive flags (ping_sensitive=true)
# will only alert/warn/kick and will NOT auto-ban. Unambiguous cheats (Crash/BadPacketsI/D) still ban!
# Set to 0 to disable this safeguard.
max_ping_for_auto_ban_ms = 350
# Multiplier applied to warn/kick/ban VL thresholds on ping-sensitive flags during high ping
high_ping_vl_multiplier = 1.5
# Coalesce non-critical outbound pings (at least 50ms apart) to reduce wire overhead
min_ping_interval_ms = 50
# Idle latency heartbeat ping interval (250ms = 4 packets/sec instead of spamming)
ping_heartbeat_ms = 250
# Minimum cooldown (ms) between movement setbacks (auto-scales to max(this, ping*2 + 300ms))
setback_cooldown_ms = 500
# Do not flag Simulation/GroundSpoof/NoFall/Phase while the chunk beneath the player is unloaded
exempt_unloaded_chunks = true

# ==============================================================================
# Global Limits (triggered when a player combines multiple cheats simultaneously)
# Set any threshold to 0 to disable it.
# ==============================================================================
[global]
# Rolling window in seconds before old violations automatically expire (prevents long-session false bans)
vl_expire_seconds = 300
global_warn_vl = 12
global_kick_vl = 35
global_ban_vl = 65
# Automatically enable alerts for operators upon joining or being opped
op_auto_alerts = true
# true = operators are still checked and flagged normally; false = exempt operators
check_ops = true

# ==============================================================================
# Per-Flag Rules
# You can add any specific check name (e.g. [flags.TimerA], [flags.Reach],
# [flags.BadPacketsE], [flags.WallSprint]) to override its category defaults.
#
# Field reference:
#   enabled        : true/false - enable or completely disable this flag
#   alert          : true/false - send alerts to OPs and console
#   alert_vl       : VL threshold to start sending alerts
#   alert_interval : repeat alerts every N VL (0 = alert once)
#   warn_vl        : VL threshold to warn the player (0 = disabled)
#   warn_interval  : repeat warnings every N VL (0 = warn once)
#   setback        : true/false - rubberband/setback the player on violation
#   setback_vl     : VL threshold before setback activates (avoids rubberbanding on VL 1)
#   kick_vl        : VL threshold to kick the player (0 = no kick)
#   ban_vl         : maximum VL threshold to ban the player (0 = no ban)
#   kick_command   : per-flag kick command override ("" = inherit [commands])
#   ban_command    : per-flag ban command override ("" = inherit [commands])
#   ping_sensitive : true = protected against high-ping false bans
#   vl_weight      : weight added to global_*_vl totals (0 = monitor-only, never contributes)
# ==============================================================================

# --- Movement / Physics (setback enabled on clear violations) ---
[flags.Simulation]
enabled = true
alert = true
alert_vl = 2
alert_interval = 2
warn_vl = 6
warn_interval = 5
setback = true
setback_vl = 3
kick_vl = 20
ban_vl = 35
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.GroundSpoof]
enabled = true
alert = true
alert_vl = 3
alert_interval = 3
warn_vl = 8
warn_interval = 5
setback = true
setback_vl = 4
kick_vl = 20
ban_vl = 40
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.NoFall]
enabled = true
alert = true
alert_vl = 2
alert_interval = 2
warn_vl = 6
warn_interval = 5
setback = true
setback_vl = 3
kick_vl = 18
ban_vl = 35
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.Phase]
enabled = true
alert = true
alert_vl = 2
alert_interval = 2
warn_vl = 5
warn_interval = 5
setback = true
setback_vl = 2
kick_vl = 15
ban_vl = 30
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.NoSlow]
enabled = true
alert = true
alert_vl = 3
alert_interval = 3
warn_vl = 8
warn_interval = 5
setback = true
setback_vl = 5
kick_vl = 20
ban_vl = 35
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.Timer]
enabled = true
alert = true
alert_vl = 4
alert_interval = 4
warn_vl = 10
warn_interval = 5
setback = true
setback_vl = 6
kick_vl = 25
ban_vl = 45
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

# TickTimer: alert/log only; never setbacks or false-bans from PumpkinVia/lag jitter
[flags.TickTimer]
enabled = true
alert = true
alert_vl = 6
alert_interval = 6
warn_vl = 0
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 0
ban_vl = 0
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 0

[flags.AntiKB]
enabled = true
alert = true
alert_vl = 3
alert_interval = 3
warn_vl = 8
warn_interval = 5
setback = true
setback_vl = 5
kick_vl = 20
ban_vl = 40
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.AntiExplosion]
enabled = true
alert = true
alert_vl = 3
alert_interval = 3
warn_vl = 8
warn_interval = 5
setback = true
setback_vl = 5
kick_vl = 20
ban_vl = 40
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.Elytra]
enabled = true
alert = true
alert_vl = 3
alert_interval = 3
warn_vl = 8
warn_interval = 5
setback = true
setback_vl = 4
kick_vl = 20
ban_vl = 35
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.Sprint]
enabled = true
alert = true
alert_vl = 4
alert_interval = 4
warn_vl = 10
warn_interval = 5
setback = true
setback_vl = 6
kick_vl = 25
ban_vl = 45
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.Vehicle]
enabled = true
alert = true
alert_vl = 4
alert_interval = 4
warn_vl = 10
warn_interval = 5
setback = true
setback_vl = 6
kick_vl = 25
ban_vl = 45
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

# --- Combat (no movement setbacks to avoid disrupting PvP) ---
[flags.Reach]
enabled = true
alert = true
alert_vl = 2
alert_interval = 2
warn_vl = 5
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 12
ban_vl = 22
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.Hitboxes]
enabled = true
alert = true
alert_vl = 3
alert_interval = 3
warn_vl = 8
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 18
ban_vl = 30
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.Combat]
enabled = true
alert = true
alert_vl = 4
alert_interval = 4
warn_vl = 10
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 20
ban_vl = 35
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.Aim]
enabled = true
alert = true
alert_vl = 5
alert_interval = 5
warn_vl = 12
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 30
ban_vl = 50
kick_command = ""
ban_command = ""
ping_sensitive = false
vl_weight = 1

# --- Severe Packet Exploits / Crash (ping-independent -> rapid enforcement) ---
[flags.Crash]
enabled = true
alert = true
alert_vl = 1
alert_interval = 1
warn_vl = 1
warn_interval = 1
setback = false
setback_vl = 0
kick_vl = 3
ban_vl = 5
kick_command = ""
ban_command = ""
ping_sensitive = false
vl_weight = 3

# BadPacketsI = claiming flight without fly permission (unambiguous cheat)
[flags.BadPacketsI]
enabled = true
alert = true
alert_vl = 1
alert_interval = 1
warn_vl = 2
warn_interval = 2
setback = true
setback_vl = 1
kick_vl = 5
ban_vl = 10
kick_command = ""
ban_command = ""
ping_sensitive = false
vl_weight = 2

# BadPacketsD = impossible pitch outside -90..90 degrees (unambiguous cheat)
[flags.BadPacketsD]
enabled = true
alert = true
alert_vl = 1
alert_interval = 1
warn_vl = 2
warn_interval = 2
setback = false
setback_vl = 0
kick_vl = 5
ban_vl = 10
kick_command = ""
ban_command = ""
ping_sensitive = false
vl_weight = 2

# BadPacketsN = disabled to prevent teleport-echo feedback loops
[flags.BadPacketsN]
enabled = false
alert = false
alert_vl = 0
alert_interval = 0
warn_vl = 0
warn_interval = 0
setback = false
setback_vl = 0
kick_vl = 0
ban_vl = 0
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 0

[flags.BadPackets]
enabled = true
alert = true
alert_vl = 5
alert_interval = 5
warn_vl = 12
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 25
ban_vl = 45
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

# Packet ordering checks (sensitive to lag): alert/log only, no setback or ban
[flags.PacketOrder]
enabled = true
alert = true
alert_vl = 6
alert_interval = 6
warn_vl = 0
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 0
ban_vl = 0
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 0

[flags.Post]
enabled = true
alert = true
alert_vl = 6
alert_interval = 6
warn_vl = 0
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 0
ban_vl = 0
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 0

[flags.TransactionOrder]
enabled = true
alert = true
alert_vl = 6
alert_interval = 6
warn_vl = 0
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 0
ban_vl = 0
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 0

# --- World / Misc ---
[flags.Place]
enabled = true
alert = true
alert_vl = 4
alert_interval = 4
warn_vl = 10
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 25
ban_vl = 45
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.Break]
enabled = true
alert = true
alert_vl = 4
alert_interval = 4
warn_vl = 10
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 25
ban_vl = 45
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.MultiActions]
enabled = true
alert = true
alert_vl = 5
alert_interval = 5
warn_vl = 12
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 25
ban_vl = 45
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1

[flags.Chat]
enabled = true
alert = true
alert_vl = 3
alert_interval = 3
warn_vl = 6
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 12
ban_vl = 25
kick_command = ""
ban_command = ""
ping_sensitive = false
vl_weight = 1

[flags.Exploit]
enabled = true
alert = true
alert_vl = 2
alert_interval = 2
warn_vl = 4
warn_interval = 4
setback = false
setback_vl = 0
kick_vl = 8
ban_vl = 15
kick_command = ""
ban_command = ""
ping_sensitive = false
vl_weight = 2

# FlightA is GrimAC's built-in dummy check -> disabled by default
[flags.FlightA]
enabled = false
alert = false
alert_vl = 0
alert_interval = 0
warn_vl = 0
warn_interval = 0
setback = false
setback_vl = 0
kick_vl = 0
ban_vl = 0
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 0

[flags.Default]
enabled = true
alert = true
alert_vl = 3
alert_interval = 3
warn_vl = 8
warn_interval = 5
setback = false
setback_vl = 0
kick_vl = 25
ban_vl = 45
kick_command = ""
ban_command = ""
ping_sensitive = true
vl_weight = 1
"#
    }
}
