//! Velocity checks: `KnockbackHandler` (`AntiKB`), `ExplosionHandler` (`AntiExplosion`),
//! and `VectorPrecisionConverter` reusing `pumpkin_protocol::codec::lp_vector_3d::LpVector3d`.

use std::collections::VecDeque;

use pumpkin_protocol::codec::lp_vector_3d::LpVector3d;
use pumpkin_util::version::JavaMinecraftVersion;

use crate::config::GrimConfig;
use crate::data::{PredictionComplete, VectorData, VelocityData};
use crate::math::Vec3d;
use crate::punishment::PunishmentManager;

use super::{CheckMeta, CheckState, FlagEvent};

/// Quantizes velocity through 26.4.1 `LpVector3d` wire format (`VectorPrecisionConverter`).
#[must_use]
pub fn round_trip_lp_vector(v: Vec3d) -> Vec3d {
    let mut buf = Vec::with_capacity(8);
    if LpVector3d(v.to_pumpkin()).write(&mut buf).is_ok() {
        let mut slice = buf.as_slice();
        if let Ok(decoded) = LpVector3d::read(&mut slice) {
            return Vec3d::from_pumpkin(decoded.0);
        }
    }
    v
}

/// Quantizes velocity through `<= 1.21.7` legacy `i16 / 8000` wire format (`VectorPrecisionConverter.lpToLegacy`).
#[must_use]
pub fn round_trip_legacy_vector(v: Vec3d) -> Vec3d {
    // Verbatim Java `Math.round(double)`: `floor(x + 0.5)` clamped to `[Short.MIN_VALUE, Short.MAX_VALUE]`.
    let q = |c: f64| -> f64 {
        let rounded = (c * 8000.0 + 0.5).floor();
        let clamped = rounded.clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
        f64::from(clamped) / 8000.0
    };
    Vec3d::new(q(v.x), q(v.y), q(v.z))
}

#[derive(Debug)]
pub struct VelocityChecks {
    // AntiKB (KnockbackHandler)
    pub knockback: CheckState,
    pub kb_first_bread_map: VecDeque<VelocityData>,
    pub kb_last_known_taken: VecDeque<VelocityData>,
    pub kb_first_bread_only: Option<VelocityData>,
    pub kb_point_three: bool,
    pub kb_offset_to_flag: f64,
    pub kb_max_adv: f64,
    pub kb_immediate: f64,
    pub kb_multiplier: f64,
    pub kb_ceiling: f64,
    pub kb_threshold: f64,
    pub likely_kb: Option<VelocityData>,
    pub first_bread_kb: Option<VelocityData>,

    // AntiExplosion (ExplosionHandler)
    pub explosion: CheckState,
    pub exp_first_bread_map: VecDeque<VelocityData>,
    pub exp_last_known_taken: Option<VelocityData>,
    pub exp_first_bread_added: Option<VelocityData>,
    pub exp_point_three: bool,
    pub exp_offset_to_flag: f64,
    pub likely_exp: Option<VelocityData>,
    pub first_bread_exp: Option<VelocityData>,
}

impl VelocityChecks {
    #[must_use]
    pub fn new(cfg: &GrimConfig) -> Self {
        Self {
            knockback: CheckState::new(
                CheckMeta {
                    name: "AntiKB",
                    config_name: "Knockback",
                    alt_name: "AntiKnockback",
                    stable_key: "grim.velocity.anti_knockback",
                    description: "Did not take the expected entity knockback",
                    default_decay: 0.025,
                    default_setback_vl: 10.0,
                    experimental: false,
                },
                -1,
            ),
            kb_first_bread_map: VecDeque::new(),
            kb_last_known_taken: VecDeque::new(),
            kb_first_bread_only: None,
            kb_point_three: false,
            kb_offset_to_flag: cfg.knockback.threshold,
            kb_max_adv: cfg.knockback.max_advantage,
            kb_immediate: cfg.knockback.immediate_setback_threshold,
            kb_multiplier: cfg.knockback.setback_decay_multiplier,
            kb_ceiling: cfg.knockback.max_ceiling,
            kb_threshold: 0.0,
            likely_kb: None,
            first_bread_kb: None,
            explosion: CheckState::new(
                CheckMeta {
                    name: "AntiExplosion",
                    config_name: "Explosion",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.velocity.anti_explosion",
                    description: "Did not take the expected explosion knockback",
                    default_decay: 0.05,
                    default_setback_vl: 10.0,
                    experimental: false,
                },
                -1,
            ),
            exp_first_bread_map: VecDeque::new(),
            exp_last_known_taken: None,
            exp_first_bread_added: None,
            exp_point_three: false,
            exp_offset_to_flag: cfg.explosion.threshold,
            likely_exp: None,
            first_bread_exp: None,
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, punishments: &PunishmentManager) {
        self.knockback.reload(cfg, punishments);
        self.kb_offset_to_flag = cfg.knockback.threshold;
        self.kb_max_adv = cfg.knockback.max_advantage;
        self.kb_immediate = cfg.knockback.immediate_setback_threshold;
        self.kb_multiplier = cfg.knockback.setback_decay_multiplier;
        self.kb_ceiling = cfg.knockback.max_ceiling;
        self.explosion.reload(cfg, punishments);
        self.exp_offset_to_flag = cfg.explosion.threshold;
        self.explosion.setback_vl = cfg.explosion.setback_vl;
    }

    pub fn add_knockback_versioned(
        &mut self,
        entity_id: i32,
        tx: i32,
        is_setback: bool,
        vel: Vec3d,
        client_version: JavaMinecraftVersion,
    ) {
        let quantized = if client_version <= JavaMinecraftVersion::V_1_21_7 {
            round_trip_legacy_vector(vel)
        } else {
            round_trip_lp_vector(vel)
        };
        self.kb_first_bread_map
            .push_back(VelocityData::new(entity_id, tx, is_setback, quantized));
    }

    pub fn add_knockback(&mut self, entity_id: i32, tx: i32, is_setback: bool, vel: Vec3d) {
        self.add_knockback_versioned(entity_id, tx, is_setback, vel, JavaMinecraftVersion::V_26_4_1);
    }

    pub fn add_explosion(&mut self, tx: i32, is_setback: bool, vel: Vec3d) {
        self.exp_first_bread_map
            .push_back(VelocityData::new(-1, tx, is_setback, vel));
    }

    pub fn tick_transaction(&mut self, tx_id: i32) {
        // Knockback sandwich progression
        self.kb_first_bread_only = None;
        while let Some(front) = self.kb_first_bread_map.front() {
            if front.transaction == tx_id {
                self.kb_first_bread_only = Some(front.clone());
                break;
            }
            if front.transaction < tx_id {
                if let Some(mut data) = self.kb_first_bread_map.pop_front() {
                    if let Some(ref fb) = self.kb_first_bread_only {
                        data.offset = fb.offset;
                    }
                    self.kb_last_known_taken.push_back(data);
                    self.kb_first_bread_only = None;
                }
            } else {
                break;
            }
        }
        // Explosion sandwich progression
        while let Some(front) = self.exp_first_bread_map.front() {
            if front.transaction == tx_id {
                let sum = self
                    .exp_last_known_taken
                    .as_ref()
                    .map_or(front.vector, |prev| prev.vector + front.vector);
                self.exp_first_bread_added = Some(VelocityData::new(-1, front.transaction, front.is_setback, sum));
                break;
            }
            if front.transaction < tx_id {
                if let Some(data) = self.exp_first_bread_map.pop_front() {
                    if let Some(ref mut last) = self.exp_last_known_taken {
                        last.vector += data.vector;
                    } else {
                        self.exp_last_known_taken = Some(data);
                    }
                    self.exp_first_bread_added = None;
                }
            } else {
                break;
            }
        }
    }

    pub fn pop_pending_for_movement(&mut self, controlling_id: i32, tx_id: i32) {
        self.tick_transaction(tx_id);
        let mut kb = None;
        for d in self.kb_last_known_taken.drain(..) {
            if d.entity_id == controlling_id {
                kb = Some(d);
            }
        }
        if kb.is_some() {
            self.likely_kb = kb;
        }
        self.first_bread_kb = self
            .kb_first_bread_only
            .as_ref()
            .filter(|fb| fb.entity_id == controlling_id)
            .cloned();
        if let Some(exp) = self.exp_last_known_taken.take() {
            // Sum multiple explosions arriving before a position packet instead of overwriting!
            if let Some(ref mut prev) = self.likely_exp {
                prev.vector += exp.vector;
            } else {
                self.likely_exp = Some(exp);
            }
        }
        self.first_bread_exp = self.exp_first_bread_added.clone();
    }

    /// Verbatim `KnockbackHandler.java:166-173`: any matching KB reduces BOTH `first_bread_kb` and `likely_kb`.
    pub fn on_kb_analysis(&mut self, offset: f64, _is_first_bread: bool) {
        if let Some(ref mut fb) = self.first_bread_kb {
            fb.offset = fb.offset.min(offset);
        }
        if let Some(ref mut kb) = self.likely_kb {
            kb.offset = kb.offset.min(offset);
        }
    }

    /// Verbatim `ExplosionHandler.java:164-171`: any matching explosion reduces BOTH `first_bread_exp` and `likely_exp`.
    pub fn on_exp_analysis(&mut self, offset: f64, _is_first_bread: bool) {
        if let Some(ref mut fb) = self.first_bread_exp {
            fb.offset = fb.offset.min(offset);
        }
        if let Some(ref mut exp) = self.likely_exp {
            exp.offset = exp.offset.min(offset);
        }
    }

    pub fn force_exempt(&mut self) {
        if let Some(ref mut kb) = self.likely_kb {
            kb.offset = 0.0;
        }
        if let Some(ref mut fb) = self.first_bread_kb {
            fb.offset = 0.0;
        }
        if let Some(ref mut exp) = self.likely_exp {
            exp.offset = 0.0;
        }
        if let Some(ref mut fb) = self.first_bread_exp {
            fb.offset = 0.0;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_prediction_complete(
        &mut self,
        complete: &PredictionComplete,
        predicted: &VectorData,
        self_dead: bool,
        in_vehicle: bool,
        client_version: JavaMinecraftVersion,
        kb_point_three: bool,
        exp_point_three: bool,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
        global_no_setback: bool,
    ) -> bool {
        let mut need_setback = false;
        self.kb_point_three |= kb_point_three;
        self.exp_point_three |= exp_point_three;
        // On `< 26.4`, players inside vehicles do not take explosion knockback (`MovementCheckRunner.java:301`).
        if in_vehicle && client_version < JavaMinecraftVersion::V_26_4 {
            if let Some(ref mut exp) = self.likely_exp {
                exp.offset = 0.0;
            }
            if let Some(ref mut fb) = self.first_bread_exp {
                fb.offset = 0.0;
            }
        }
        // --- KnockbackHandler ---
        if !complete.checked || complete.data.is_teleport {
            self.force_exempt();
        } else {
            let was_zero = self.kb_point_three;
            self.kb_point_three = false;
            if self.likely_kb.is_some() || self.first_bread_kb.is_some() {
                if predicted.is_first_bread_kb {
                    self.kb_first_bread_only = None;
                    let _ = self.kb_first_bread_map.pop_front();
                }
                if was_zero || predicted.is_knockback {
                    if let Some(ref mut fb) = self.first_bread_kb {
                        fb.offset = fb.offset.min(complete.offset);
                    }
                    if let Some(ref mut kb) = self.likely_kb {
                        kb.offset = kb.offset.min(complete.offset);
                    }
                }
                if let Some(kb) = self.likely_kb.clone() {
                    if kb.offset > self.kb_offset_to_flag {
                        self.kb_threshold = (self.kb_threshold + kb.offset).min(self.kb_ceiling);
                        if kb.is_setback {
                            if !global_no_setback && !self.knockback.no_setback_perm {
                                need_setback = true;
                            }
                        } else {
                            let ignored = kb.offset == i32::MAX as f64;
                            let verbose = if ignored {
                                "ignored knockback".to_owned()
                            } else {
                                format!("o: {:.5}", kb.offset)
                            };
                            if self.knockback.flag(flags, verbose, disable_grim, exp_enabled, false, global_no_setback) {
                                if (kb.offset >= self.kb_immediate || self.kb_threshold >= self.kb_max_adv)
                                    && self.knockback.should_setback(global_no_setback)
                                {
                                    need_setback = true;
                                }
                            } else {
                                self.knockback.reward();
                            }
                        }
                    } else if self.kb_threshold > 0.05 {
                        self.kb_threshold *= self.kb_multiplier;
                    }
                }
            }
        }

        // --- ExplosionHandler ---
        let exp_was_zero = self.exp_point_three;
        self.exp_point_three = false;
        if self.likely_exp.is_none() && self.first_bread_exp.is_none() {
            self.exp_first_bread_added = None;
        } else {
            let min_exp_tx = self
                .likely_exp
                .as_ref()
                .map_or(i32::MAX, |e| e.transaction)
                .min(
                    self.first_bread_exp
                        .as_ref()
                        .map_or(i32::MAX, |e| e.transaction),
                );
            let max_kb_tx = self
                .likely_kb
                .as_ref()
                .map_or(i32::MIN, |k| k.transaction)
                .max(
                    self.first_bread_kb
                        .as_ref()
                        .map_or(i32::MIN, |k| k.transaction),
                );
            if predicted.is_first_bread_explosion {
                self.exp_first_bread_added = None;
                let _ = self.exp_first_bread_map.pop_front();
            }
            if exp_was_zero || predicted.is_explosion || min_exp_tx < max_kb_tx {
                if let Some(ref mut fb) = self.first_bread_exp {
                    fb.offset = fb.offset.min(complete.offset);
                }
                if let Some(ref mut exp) = self.likely_exp {
                    exp.offset = exp.offset.min(complete.offset);
                }
            }
            if let Some(exp) = self.likely_exp.clone()
                && !self_dead
            {
                if exp.offset > self.exp_offset_to_flag {
                    let ignored = exp.offset == i32::MAX as f64;
                    let verbose = if ignored {
                        "ignored explosion".to_owned()
                    } else {
                        format!("o: {:.5}", complete.offset)
                    };
                    if self.explosion.flag(flags, verbose, disable_grim, exp_enabled, true, global_no_setback)
                        && self.explosion.should_setback(global_no_setback)
                    {
                        need_setback = true;
                    }
                } else {
                    self.explosion.reward();
                }
            }
        }

        self.likely_kb = None;
        self.first_bread_kb = None;
        self.likely_exp = None;
        self.first_bread_exp = None;
        need_setback
    }
}
