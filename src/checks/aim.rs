//! Aim processor (`RunningMode` GCD sensitivity estimation) and checks:
//! `AimDuplicateLook`, `AimModulo360`, and `Baritone`.

use crate::data::RotationUpdate;
use crate::math::{GrimMath, MINIMUM_DIVISOR, RunningMode};
use crate::punishment::PunishmentManager;

use super::{CheckMeta, CheckState, FlagEvent};

#[derive(Debug)]
pub struct AimChecks {
    // AimProcessor state
    yaw_mode: RunningMode,
    pitch_mode: RunningMode,
    last_delta_yaw_gcd: f32,
    last_delta_pitch_gcd: f32,
    pub sensitivity_yaw: f64,
    pub sensitivity_pitch: f64,
    pub divisor_yaw: f64,
    pub divisor_pitch: f64,
    pub mode_yaw: f64,
    pub mode_pitch: f64,
    pub delta_dots_yaw: f64,
    pub delta_dots_pitch: f64,

    // Checks
    pub duplicate_look: CheckState,
    dup_exempt: bool,
    pub modulo_360: CheckState,
    mod_last_delta_yaw: f32,
    pub baritone: CheckState,
    baritone_verbose: i32,
}

impl AimChecks {
    const SIGNIFICANT_SAMPLES: usize = 15;
    const TOTAL_SAMPLES: usize = 80;

    #[must_use]
    pub fn new() -> Self {
        Self {
            yaw_mode: RunningMode::new(Self::TOTAL_SAMPLES),
            pitch_mode: RunningMode::new(Self::TOTAL_SAMPLES),
            last_delta_yaw_gcd: 0.0,
            last_delta_pitch_gcd: 0.0,
            sensitivity_yaw: 0.0,
            sensitivity_pitch: 0.0,
            divisor_yaw: 0.0,
            divisor_pitch: 0.0,
            mode_yaw: 0.0,
            mode_pitch: 0.0,
            delta_dots_yaw: 0.0,
            delta_dots_pitch: 0.0,
            duplicate_look: CheckState::new(
                CheckMeta {
                    name: "AimDuplicateLook",
                    config_name: "AimDuplicateLook",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.aim.duplicate_look",
                    description: "Sent a duplicate rotation update without changing look direction",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: false,
                },
                -1,
            ),
            dup_exempt: false,
            modulo_360: CheckState::new(
                CheckMeta {
                    name: "AimModulo360",
                    config_name: "AimModulo360",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.aim.modulo_360",
                    description: "Sent a large yaw snap",
                    default_decay: 0.005,
                    default_setback_vl: 25.0,
                    experimental: false,
                },
                -1,
            ),
            mod_last_delta_yaw: 0.0,
            baritone: CheckState::new(
                CheckMeta {
                    name: "Baritone",
                    config_name: "Baritone",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.baritone.baritone",
                    description: "Detected Baritone like behavior",
                    default_decay: 0.05,
                    default_setback_vl: 25.0,
                    experimental: false,
                },
                -1,
            ),
            baritone_verbose: 0,
        }
    }

    pub fn reload(&mut self, cfg: &crate::config::GrimConfig, punishments: &PunishmentManager) {
        self.duplicate_look.reload(cfg, punishments);
        self.modulo_360.reload(cfg, punishments);
        self.baritone.reload(cfg, punishments);
    }

    #[must_use]
    pub fn convert_to_sensitivity(value: f64) -> f64 {
        ((value / 0.15_f32 as f64 / 8.0).cbrt() - 0.2_f32 as f64) / 0.6_f32 as f64
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_rotation(
        &mut self,
        update: RotationUpdate,
        player_yaw: f32,
        last_was_teleport: bool,
        last_was_dup: bool,
        in_vehicle: bool,
        was_vehicle_switch: bool,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
    ) {
        // AimProcessor
        let dy = update.delta_yaw_abs();
        let dp = update.delta_pitch_abs();
        self.divisor_yaw = GrimMath::gcd(f64::from(dy), f64::from(self.last_delta_yaw_gcd));
        if dy > 0.0 && dy < 5.0 && self.divisor_yaw > MINIMUM_DIVISOR {
            self.yaw_mode.add(self.divisor_yaw);
            self.last_delta_yaw_gcd = dy;
        }
        self.divisor_pitch = GrimMath::gcd(f64::from(dp), f64::from(self.last_delta_pitch_gcd));
        if dp > 0.0 && dp < 5.0 && self.divisor_pitch > MINIMUM_DIVISOR {
            self.pitch_mode.add(self.divisor_pitch);
            self.last_delta_pitch_gcd = dp;
        }
        if self.yaw_mode.len() > Self::SIGNIFICANT_SAMPLES {
            let (m, cnt) = self.yaw_mode.mode();
            if cnt > Self::SIGNIFICANT_SAMPLES {
                self.mode_yaw = m;
                self.sensitivity_yaw = Self::convert_to_sensitivity(m);
            }
        }
        if self.pitch_mode.len() > Self::SIGNIFICANT_SAMPLES {
            let (m, cnt) = self.pitch_mode.mode();
            if cnt > Self::SIGNIFICANT_SAMPLES {
                self.mode_pitch = m;
                self.sensitivity_pitch = Self::convert_to_sensitivity(m);
            }
        }
        self.delta_dots_yaw = f64::from(dy) / self.mode_yaw;
        self.delta_dots_pitch = f64::from(dp) / self.mode_pitch;

        // AimDuplicateLook
        if last_was_teleport || last_was_dup || in_vehicle {
            self.dup_exempt = true;
        } else if self.dup_exempt {
            self.dup_exempt = false;
        } else if update.old_yaw == update.new_yaw && update.old_pitch == update.new_pitch {
            let _ = self.duplicate_look.flag(flags, "", disable_grim, exp_enabled, false, true);
        }

        // AimModulo360
        let delta_yaw = update.delta_yaw();
        if last_was_teleport || was_vehicle_switch {
            self.mod_last_delta_yaw = delta_yaw;
        } else {
            if player_yaw < 360.0
                && player_yaw > -360.0
                && delta_yaw.abs() > 320.0
                && self.mod_last_delta_yaw.abs() < 30.0
            {
                let _ = self.modulo_360.flag(flags, "", disable_grim, exp_enabled, false, true);
            } else {
                self.modulo_360.reward();
            }
            self.mod_last_delta_yaw = delta_yaw;
        }

        // Baritone (note GrimAC quirk: checks divisorPitch, logs convertToSensitivity(divisorYaw))
        if delta_yaw == 0.0 && dp > 0.0 && dp < 1.0 && update.new_pitch.abs() != 90.0 {
            if self.divisor_pitch < MINIMUM_DIVISOR {
                self.baritone_verbose += 1;
                if self.baritone_verbose > 8 {
                    let _ = self.baritone.flag(
                        flags,
                        format!("divisor={}", Self::convert_to_sensitivity(self.divisor_yaw)),
                        disable_grim,
                        exp_enabled,
                        false,
                        true,
                    );
                }
            } else {
                self.baritone_verbose = 0;
            }
        }
    }
}

impl Default for AimChecks {
    fn default() -> Self {
        Self::new()
    }
}
