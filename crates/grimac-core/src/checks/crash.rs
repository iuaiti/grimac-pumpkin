//! ALL 9 crash checks (A–I) ported verbatim from `checks/impl/crash/*`.
//! Note GrimAC invariant: CrashA/B/C/D/E/F/G/I cancel/modify unconditionally (only CrashH gates on `should_modify_packets`).

use crate::config::GrimConfig;
use crate::punishment::PunishmentManager;

use super::{CheckMeta, CheckState, FlagEvent};

pub const HARD_CODED_BORDER: f64 = 2.999_999_9E7;

#[derive(Debug)]
pub struct CrashChecks {
    pub a: CheckState, // large position
    pub b: CheckState, // creative click while not creative
    pub c: CheckState, // NaN/Inf position or rotation
    pub d: CheckState, // lectern window click
    pub d_lectern_id: i32,
    pub d_is_lectern: bool,
    pub e: CheckState, // low view distance
    pub f: CheckState, // negative button/slot click
    pub g: CheckState, // negative sequence id
    pub h: CheckState, // tab complete abuse
    pub i: CheckState, // invalid bundle selected index
}

fn cr_meta(name: &'static str, stable: &'static str, desc: &'static str) -> CheckState {
    CheckState::new(
        CheckMeta {
            name,
            config_name: name,
            alt_name: "UNKNOWN",
            stable_key: stable,
            description: desc,
            default_decay: 0.05,
            default_setback_vl: 25.0,
            experimental: false,
        },
        -1,
    )
}

impl CrashChecks {
    #[must_use]
    pub fn new() -> Self {
        Self {
            a: cr_meta("CrashA", "grim.crash.large_position", "Sent a position outside the valid world bounds"),
            b: cr_meta("CrashB", "grim.crash.creative_while_not_creative", "Sent creative mode inventory click packets while not in creative mode"),
            c: cr_meta("CrashC", "grim.crash.nan_position", "Sent non-finite position or rotation"),
            d: cr_meta("CrashD", "grim.crash.lectern", "Clicking slots in lectern window"),
            d_lectern_id: -1,
            d_is_lectern: false,
            e: cr_meta("CrashE", "grim.crash.low_view_distance", "Sent a client view distance below the minimum allowed value"),
            f: cr_meta("CrashF", "grim.crash.button_crash", "Sent an inventory click with an invalid button or slot value"),
            g: cr_meta("CrashG", "grim.crash.negative_sequence", "Sent negative sequence id"),
            h: cr_meta("CrashH", "grim.crash.invalid_tab_complete", "Sent a tab complete request with invalid or excessive length"),
            i: cr_meta("CrashI", "grim.crash.invalid_bundle_slot", "Sent a bundle item selection with an invalid negative slot index"),
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, p: &PunishmentManager) {
        for c in [
            &mut self.a, &mut self.b, &mut self.c, &mut self.d, &mut self.e,
            &mut self.f, &mut self.g, &mut self.h, &mut self.i,
        ] {
            c.reload(cfg, p);
        }
    }

    /// `CrashA` & `CrashC` on flying/vehicle move packets. Returns `(cancel, setback)`.
    #[allow(clippy::too_many_arguments)]
    pub fn on_move_bounds(
        &mut self,
        x: f64,
        y: f64,
        z: f64,
        yaw: f32,
        pitch: f32,
        has_pos: bool,
        has_rot: bool,
        last_was_tp: bool,
        is_vehicle_move: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_setback: bool,
    ) -> (bool, bool) {
        if (has_pos && (!x.is_finite() || !y.is_finite() || !z.is_finite()))
            || (has_rot && (!yaw.is_finite() || !pitch.is_finite()))
        {
            let _ = self.c.flag(
                flags,
                format!("xyzYP={x},{y},{z},{yaw},{pitch}"),
                disable,
                exp,
                true,
                no_setback,
            );
            return (true, !no_setback);
        }
        if !is_vehicle_move
            && !last_was_tp
            && has_pos
            && (x.abs() > HARD_CODED_BORDER || z.abs() > HARD_CODED_BORDER || y.abs() > f64::from(i32::MAX))
        {
            let _ = self.a.flag(flags, "", disable, exp, true, no_setback);
            return (true, !no_setback);
        }
        (false, false)
    }

    pub fn on_creative_slot(&mut self, is_creative: bool, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool) -> bool {
        if !is_creative {
            let _ = self.b.flag(flags, "", disable, exp, false, true);
            return true;
        }
        false
    }

    pub fn on_click_window(
        &mut self,
        window_id: i32,
        mode: i32,
        button: i8,
        slot: i32,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) -> bool {
        if self.d_is_lectern && window_id > 0 && window_id == self.d_lectern_id {
            let _ = self.d.flag(flags, format!("clickType={mode}, button={button}"), disable, exp, false, true);
            return true;
        }
        // QUICK_MOVE = 1, SWAP = 2
        if ((mode == 1 || mode == 2) && window_id >= 0 && button < 0)
            || (window_id >= 0 && mode == 2 && slot < 0)
        {
            let _ = self.f.flag(flags, format!("clickType={mode}, button={button}, slot={slot}"), disable, exp, false, true);
            return true;
        }
        false
    }

    pub fn on_view_distance(&mut self, view_distance: i8, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool) -> bool {
        if view_distance < 2 {
            let _ = self.e.flag(flags, format!("distance={view_distance}"), disable, exp, false, true);
            return true;
        }
        false
    }

    pub fn on_sequence(&mut self, seq: i32, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool) -> bool {
        if seq < 0 {
            let _ = self.g.flag(flags, "", disable, exp, false, true);
            return true;
        }
        false
    }

    pub fn on_tab_complete(
        &mut self,
        text: &str,
        can_use_gm_blocks: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        // Verbatim `CrashH.java`: Java `String.length()` counts UTF-16 code units!
        let max_len = if can_use_gm_blocks { 32_500 } else { 256 };
        let len = text.encode_utf16().count();
        if len > max_len {
            let cancel = self.h.should_modify_packets(disable, no_mod);
            let _ = self.h.flag(flags, format!("length={len}"), disable, exp, false, true);
            return cancel;
        }
        if len > 64 {
            let space_utf16 = text.find(' ').map(|byte_idx| text[..byte_idx].encode_utf16().count());
            if space_utf16.is_none() || space_utf16.is_some_and(|idx| idx >= 64) {
                let cancel = self.h.should_modify_packets(disable, no_mod);
                let _ = self.h.flag(flags, format!("invalid length={len}"), disable, exp, false, true);
                return cancel;
            }
        }
        false
    }

    pub fn on_bundle_select(&mut self, selected_idx: i32, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool) -> bool {
        if selected_idx < -1 {
            let _ = self.i.flag(flags, format!("selectedItemIndex={selected_idx}"), disable, exp, false, true);
            return true;
        }
        false
    }
}

impl Default for CrashChecks {
    fn default() -> Self {
        Self::new()
    }
}
