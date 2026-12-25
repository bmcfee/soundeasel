//! BOSS enamel themes and EFX parameter display formatters.

use egui::Color32;

use crate::data::{catalog, EfxAlgorithm, EfxParameter};

use super::BossTheme;

const fn boss_theme_od() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(66, 54, 16),
        accent: Color32::from_rgb(252, 206, 54),
    }
}
const fn boss_theme_ds() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(74, 34, 16),
        accent: Color32::from_rgb(255, 128, 48),
    }
}
const fn boss_theme_comp() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(22, 42, 74),
        accent: Color32::from_rgb(105, 178, 255),
    }
}
pub(super) const fn boss_theme_chorus() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(20, 52, 76),
        accent: Color32::from_rgb(92, 204, 255),
    }
}
const fn boss_theme_flanger() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(60, 24, 66),
        accent: Color32::from_rgb(228, 114, 246),
    }
}
const fn boss_theme_phaser() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(18, 56, 40),
        accent: Color32::from_rgb(82, 224, 152),
    }
}
pub(super) const fn boss_theme_wah() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(42, 56, 20),
        accent: Color32::from_rgb(176, 226, 86),
    }
}
pub(super) const fn boss_theme_trem() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(18, 54, 56),
        accent: Color32::from_rgb(78, 218, 210),
    }
}
pub(super) const fn boss_theme_delay() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(40, 48, 60),
        accent: Color32::from_rgb(192, 216, 244),
    }
}
const fn boss_theme_reverb() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(32, 38, 60),
        accent: Color32::from_rgb(148, 182, 242),
    }
}
pub(super) const fn boss_theme_pitch() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(30, 34, 76),
        accent: Color32::from_rgb(140, 168, 255),
    }
}
pub(super) const fn boss_theme_eq() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(38, 43, 48),
        accent: Color32::from_rgb(132, 222, 178),
    }
}
const fn boss_theme_enhancer() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(24, 50, 52),
        accent: Color32::from_rgb(118, 224, 212),
    }
}
const fn boss_theme_crimson() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(68, 24, 42),
        accent: Color32::from_rgb(246, 108, 152),
    }
}
pub(super) const fn boss_theme_rotary() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(58, 30, 40),
        accent: Color32::from_rgb(235, 146, 126),
    }
}
pub(super) const fn boss_theme_lofi() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(56, 40, 24),
        accent: Color32::from_rgb(236, 178, 102),
    }
}
pub(super) const fn boss_theme_out() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(32, 34, 38),
        accent: Color32::from_rgb(238, 196, 86),
    }
}

pub(super) fn module_boss_theme(key: &str) -> (&'static str, BossTheme) {
    match key {
        "Cmp" => ("COMPRESSOR", boss_theme_comp()),
        "Wah" => ("WAH", boss_theme_wah()),
        "AW" => ("AUTO WAH", boss_theme_wah()),
        "OD" => ("OVERDRIVE", boss_theme_od()),
        "OD1" => ("DRIVE 1", boss_theme_od()),
        "OD2" => ("DRIVE 2", boss_theme_ds()),
        "DS" => ("DISTORTION", boss_theme_ds()),
        "EH" => ("ENHANCER", boss_theme_enhancer()),
        "RM" => ("RING MOD", boss_theme_crimson()),
        "EQ" => ("EQUALIZER", boss_theme_eq()),
        "PS" => ("PITCH SHIFT", boss_theme_pitch()),
        "PH" => ("PHASER", boss_theme_phaser()),
        "CF" => ("CHORUS / FLG", boss_theme_chorus()),
        "Cho" => ("CHORUS", boss_theme_chorus()),
        "FL" => ("FLANGER", boss_theme_flanger()),
        "RT" => ("ROTARY", boss_theme_rotary()),
        "TP" => ("TREM / PAN", boss_theme_trem()),
        "Dly" => ("DELAY", boss_theme_delay()),
        _ => ("TONE & OUT", boss_theme_out()),
    }
}

pub(super) fn single_effect_boss_theme(algo: &EfxAlgorithm) -> BossTheme {
    match (algo.type_msb, algo.type_lsb) {
        (0x01, 0x00 | 0x01) => boss_theme_eq(),
        (0x01, 0x02) => boss_theme_enhancer(),
        (0x01, 0x03) => boss_theme_crimson(),
        (0x01, 0x10) => boss_theme_od(),
        (0x01, 0x11) => boss_theme_ds(),
        (0x01, 0x20) => boss_theme_phaser(),
        (0x01, 0x21) => boss_theme_wah(),
        (0x01, 0x22) => boss_theme_rotary(),
        (0x01, 0x23 | 0x24) => boss_theme_flanger(),
        (0x01, 0x25 | 0x26) => boss_theme_trem(),
        (0x01, 0x30 | 0x31) => boss_theme_comp(),
        (0x01, 0x40..=0x44) => boss_theme_chorus(),
        (0x01, 0x50..=0x54 | 0x57) => boss_theme_delay(),
        (0x01, 0x55 | 0x56) => boss_theme_reverb(),
        (0x01, 0x60 | 0x61) => boss_theme_pitch(),
        (0x01, 0x70..=0x73) => boss_theme_lofi(),
        (0x02, 0x00..=0x0B) => boss_theme_od(),
        (0x02, 0x0C) | (0x04 | 0x05, _) => boss_theme_ds(),
        (0x11, _) => boss_theme_chorus(),
        _ => boss_theme_lofi(),
    }
}

pub(super) fn family_accent(family: &str) -> Color32 {
    match family {
        "Filter" => boss_theme_eq().accent,
        "Drive" => boss_theme_od().accent,
        "Mod" => boss_theme_phaser().accent,
        "Comp" => boss_theme_comp().accent,
        "Chorus" => boss_theme_chorus().accent,
        "Dly/Rev" => boss_theme_delay().accent,
        "Pitch" => boss_theme_pitch().accent,
        "Lo-Fi/3D" => boss_theme_lofi().accent,
        "Series" => Color32::from_rgb(240, 185, 80),
        "Multi" => boss_theme_ds().accent,
        "Parallel" => Color32::from_rgb(105, 195, 250),
        _ => Color32::from_gray(190),
    }
}

pub(super) fn short_efx_group(algo: &EfxAlgorithm) -> &'static str {
    match (algo.type_msb, algo.type_lsb) {
        (0x01, 0x00..=0x03) => "Filter",
        (0x01, 0x10..=0x11) => "Drive",
        (0x01, 0x20..=0x26) => "Mod",
        (0x01, 0x30..=0x31) => "Comp",
        (0x01, 0x40..=0x44) => "Chorus",
        (0x01, 0x50..=0x57) => "Dly/Rev",
        (0x01, 0x60..=0x61) => "Pitch",
        (0x01, 0x70..=0x73) => "Lo-Fi/3D",
        (0x02, 0x00..=0x0B) => "Series",
        (0x02, 0x0C) | (0x04 | 0x05, _) => "Multi",
        (0x11, _) => "Parallel",
        _ => "Lo-Fi/3D",
    }
}

pub(super) fn is_post_eq_or_output(name: &str) -> bool {
    matches!(
        name,
        "Low Gain" | "Hi Gain" | "Balance" | "Pan" | "EFX Pan" | "Level"
    )
}

pub(super) fn is_efx_param_bipolar(param: &EfxParameter) -> bool {
    matches!(
        param.display_formula.as_deref(),
        Some("value - 64" | "(value - 64) * 2" | "pan_l63_r63" | "balance_d_e" | "balance_a_b")
    )
}

pub(super) fn format_efx_control_source(code: u8) -> String {
    match code {
        0 => "Off (00H)".to_string(),
        1..=95 => format!("CC#{code:02} ({code:02X}H)"),
        96 => "CAf / Aftertouch (60H)".to_string(),
        97 => "Pitch Bend (61H)".to_string(),
        other => format!("Raw {other} ({other:02X}H)"),
    }
}

/// Formats an EFX parameter raw MIDI byte into its human-readable manual display string.
pub fn format_efx_value(param: &EfxParameter, raw: u8) -> String {
    if let Some(labels) = &param.enum_labels {
        if let Some(lbl) = labels.get(&raw.to_string()) {
            return match &param.unit {
                Some(u) => format!("{lbl} {u}"),
                None => lbl.clone(),
            };
        }
    }

    if let Some(tid) = param.data_table_id {
        if let Some(tbl) = catalog().efx.data_tables.get(&tid.to_string()) {
            if let Some(val_str) = tbl.values.get(&raw.to_string()) {
                if val_str == "Bypass" {
                    return "Bypass".to_string();
                }
                return match &tbl.unit {
                    Some(u) => format!("{val_str} {u}"),
                    None => val_str.clone(),
                };
            }
        }
    }

    let unit_suffix = param
        .unit
        .as_deref()
        .map(|u| format!(" {u}"))
        .unwrap_or_default();

    match param.display_formula.as_deref() {
        Some("value - 64") => format!("{:+}{unit_suffix}", i32::from(raw) - 64),
        Some("(value - 64) * 2") => format!("{:+}{unit_suffix}", (i32::from(raw) - 64) * 2),
        Some("value * 2") => format!("{}{unit_suffix}", i32::from(raw) * 2),
        Some("(value + 1) * 5") => format!("{}{unit_suffix}", (i32::from(raw) + 1) * 5),
        Some("value + 1") => format!("{}{unit_suffix}", i32::from(raw) + 1),
        Some("pan_l63_r63") => format_pan_efx(raw),
        Some("balance_d_e") => format_balance(raw, 'D', 'E'),
        Some("balance_a_b") => format_balance(raw, 'A', 'B'),
        _ => format!("{raw}{unit_suffix}"),
    }
}

fn format_pan_efx(raw: u8) -> String {
    match raw {
        0..=63 => format!("L{}", (64 - raw).min(63)),
        64 => "0 (C)".to_string(),
        _ => format!("R{}", (raw - 64).min(63)),
    }
}

fn format_balance(raw: u8, left: char, right: char) -> String {
    if raw == 64 {
        format!("{left}={right}")
    } else if raw < 64 {
        let pct = ((f32::from(raw) * 100.0) / 63.5).round() as u32;
        format!("{left}>{pct}{right}")
    } else {
        let pct = ((f32::from(127u8.saturating_sub(raw)) * 100.0) / 63.5).round() as u32;
        format!("{left}{pct}<{right}")
    }
}
