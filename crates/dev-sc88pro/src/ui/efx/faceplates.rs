//! Hardware topology dispatch & algorithm-specific faceplates for all 64 EFX types.

use egui::{Color32, Vec2};
use midi_host_ui::HostUiContext;

use crate::data::{EfxAlgorithm, EfxParameter};
use crate::driver::Sc88Pro;
use crate::sc88pro_viz::is_efx_post_eq_or_output;
use crate::state::Sc88ProState;

use super::board::{render_hardware_rack, BoardPanel, EmbeddedStagePlot, PanelBody, RackChainMode};
use super::format::{
    boss_theme_chorus, boss_theme_delay, boss_theme_eq, boss_theme_lofi, boss_theme_out,
    boss_theme_pitch, boss_theme_rotary, boss_theme_trem, boss_theme_wah,
};
use super::racks::{
    make_param_panel, render_parallel_dual_rack, render_series_pedalboard,
    render_single_stompbox_rack,
};
use super::{AlgoBoardState, BossTheme};

pub(super) fn render_efx_hardware_faceplate(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    match (algo.type_msb, algo.type_lsb) {
        (0x01, 0x00) => render_stereo_eq_rack(ui, device, state, algo, rack_w, board, ctx),
        (0x01, 0x01) => render_spectrum_graphic_eq(ui, device, state, algo, rack_w, board, ctx),
        (0x01, 0x21) => render_autowah_pedal(ui, device, state, algo, rack_w, board, ctx),
        (0x01, 0x22) => render_rotary_cabinet(ui, device, state, algo, rack_w, board, ctx),
        (0x01, 0x40) => render_hexa_chorus_pedal(ui, device, state, algo, rack_w, board, ctx),
        (0x01, 0x41) => render_tremolo_chorus_pedal(ui, device, state, algo, rack_w, board, ctx),
        (0x01, 0x51) => render_mod_delay_pedal(ui, device, state, algo, rack_w, board, ctx),
        (0x01, 0x52 | 0x53 | 0x57) => {
            render_multitap_delay_rack(ui, device, state, algo, rack_w, board, ctx)
        }
        (0x01, 0x60) => render_dual_pitch_shifter(ui, device, state, algo, rack_w, board, ctx),
        (0x01, 0x73) => render_lofi2_rack(ui, device, state, algo, rack_w, board, ctx),
        (0x02 | 0x04 | 0x05, _) => {
            render_series_pedalboard(ui, device, state, algo, rack_w, board, ctx)
        }
        (0x11, _) => render_parallel_dual_rack(ui, device, state, algo, rack_w, board, ctx),
        _ => render_single_stompbox_rack(ui, device, state, algo, rack_w, board, ctx),
    }
}

fn render_stereo_eq_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let find = |name: &str| algo.parameters.iter().find(|p| p.name == name);

    let panels = vec![
        BoardPanel {
            title: "LOW SHELF".to_string(),
            theme: BossTheme {
                panel_bg: Color32::from_rgb(24, 42, 58),
                accent: Color32::from_rgb(95, 195, 250),
            },
            header_switch: None,
            embedded_plot: EmbeddedStagePlot::None,
            max_width: 150.0,
            est_size: Vec2::new(134.0, 154.0),
            body: PanelBody::EqShelfBand {
                freq: find("Low Freq"),
                gain: find("Low Gain"),
            },
        },
        BoardPanel {
            title: "MID 1".to_string(),
            theme: BossTheme {
                panel_bg: Color32::from_rgb(24, 48, 38),
                accent: Color32::from_rgb(100, 222, 155),
            },
            header_switch: None,
            embedded_plot: EmbeddedStagePlot::None,
            max_width: 210.0,
            est_size: Vec2::new(194.0, 154.0),
            body: PanelBody::EqMidBand {
                q: find("M1 Q"),
                freq: find("M1 Freq"),
                gain: find("M1 Gain"),
            },
        },
        BoardPanel {
            title: "MID 2".to_string(),
            theme: BossTheme {
                panel_bg: Color32::from_rgb(52, 46, 22),
                accent: Color32::from_rgb(242, 204, 82),
            },
            header_switch: None,
            embedded_plot: EmbeddedStagePlot::None,
            max_width: 210.0,
            est_size: Vec2::new(194.0, 154.0),
            body: PanelBody::EqMidBand {
                q: find("M2 Q"),
                freq: find("M2 Freq"),
                gain: find("M2 Gain"),
            },
        },
        BoardPanel {
            title: "HIGH SHELF".to_string(),
            theme: BossTheme {
                panel_bg: Color32::from_rgb(56, 32, 26),
                accent: Color32::from_rgb(248, 132, 98),
            },
            header_switch: None,
            embedded_plot: EmbeddedStagePlot::None,
            max_width: 150.0,
            est_size: Vec2::new(134.0, 154.0),
            body: PanelBody::EqShelfBand {
                freq: find("Hi Freq"),
                gain: find("Hi Gain"),
            },
        },
        BoardPanel {
            title: "OUTPUT".to_string(),
            theme: boss_theme_out(),
            header_switch: None,
            embedded_plot: EmbeddedStagePlot::None,
            max_width: 120.0,
            est_size: Vec2::new(108.0, 154.0),
            body: PanelBody::SingleKnob {
                param: find("Level"),
                label: "Level",
            },
        },
    ];

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        "01: STEREO-EQ — 4-BAND PARAMETRIC EQUALIZER",
        boss_theme_eq().accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}

fn render_spectrum_graphic_eq(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let theme = boss_theme_eq();
    let find = |name: &str| algo.parameters.iter().find(|p| p.name == name);

    let panels = vec![
        BoardPanel {
            title: "8-BAND GRAPHIC EQ".to_string(),
            theme,
            header_switch: None,
            embedded_plot: EmbeddedStagePlot::None,
            max_width: 470.0,
            est_size: Vec2::new(450.0, 195.0),
            body: PanelBody::SpectrumBands { algo },
        },
        BoardPanel {
            title: "SHAPE & OUTPUT".to_string(),
            theme: boss_theme_out(),
            header_switch: None,
            embedded_plot: EmbeddedStagePlot::None,
            max_width: 220.0,
            est_size: Vec2::new(206.0, 165.0),
            body: PanelBody::SpectrumOut {
                width: find("Width"),
                pan: find("Pan"),
                level: find("Level"),
            },
        },
    ];

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        "02: SPECTRUM — 8-BAND GRAPHIC EQUALIZER",
        theme.accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}

fn render_autowah_pedal(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let aw = boss_theme_wah();
    let filter_env: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| {
            matches!(
                p.name.as_str(),
                "Fil Type" | "Polarity" | "Sens" | "Manual" | "Peak"
            )
        })
        .collect();
    let lfo: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| matches!(p.name.as_str(), "Rate" | "Depth"))
        .collect();
    let out: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| is_efx_post_eq_or_output(&p.name))
        .collect();

    let panels = vec![
        make_param_panel(
            "FILTER & ENVELOPE",
            aw,
            None,
            EmbeddedStagePlot::Bode,
            filter_env,
            "",
            rack_w,
        ),
        make_param_panel(
            "AUTO LFO",
            boss_theme_trem(),
            None,
            EmbeddedStagePlot::None,
            lfo,
            "",
            rack_w,
        ),
        make_param_panel(
            "TONE & OUTPUT",
            boss_theme_out(),
            None,
            EmbeddedStagePlot::None,
            out,
            "",
            rack_w,
        ),
    ];

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        "08: AUTO WAH — DYNAMIC FILTER",
        aw.accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}

fn render_rotary_cabinet(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let rt = boss_theme_rotary();
    let low_params: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| p.name.starts_with("Low ") && p.name != "Low Gain")
        .collect();
    let hi_params: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| p.name.starts_with("Hi ") && p.name != "Hi Gain")
        .collect();
    let motor_out: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| {
            matches!(p.name.as_str(), "Speed" | "Separate") || is_efx_post_eq_or_output(&p.name)
        })
        .collect();

    let woofer_theme = BossTheme {
        panel_bg: Color32::from_rgb(26, 44, 66),
        accent: Color32::from_rgb(100, 185, 248),
    };
    let panels = vec![
        make_param_panel(
            "WOOFER (LOW ROTOR)",
            woofer_theme,
            None,
            EmbeddedStagePlot::None,
            low_params,
            "",
            rack_w,
        ),
        make_param_panel(
            "HORN (HIGH ROTOR)",
            rt,
            None,
            EmbeddedStagePlot::None,
            hi_params,
            "",
            rack_w,
        ),
        make_param_panel(
            "MOTOR, EQ & OUT",
            boss_theme_out(),
            None,
            EmbeddedStagePlot::None,
            motor_out,
            "",
            rack_w,
        ),
    ];

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        "09: ROTARY — DUAL-ROTOR SPEAKER CABINET",
        rt.accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}

fn render_hexa_chorus_pedal(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let cho = boss_theme_chorus();
    let core: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| matches!(p.name.as_str(), "Pre Dly" | "Rate" | "Depth"))
        .collect();
    let dev: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| p.name.ends_with(" Dev"))
        .collect();
    let out: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| is_efx_post_eq_or_output(&p.name))
        .collect();

    let dev_theme = BossTheme {
        panel_bg: Color32::from_rgb(22, 46, 76),
        accent: Color32::from_rgb(125, 195, 255),
    };
    let panels = vec![
        make_param_panel(
            "CHORUS CORE",
            cho,
            None,
            EmbeddedStagePlot::None,
            core,
            "",
            rack_w,
        ),
        make_param_panel(
            "6-VOICE SPREAD",
            dev_theme,
            None,
            EmbeddedStagePlot::None,
            dev,
            "",
            rack_w,
        ),
        make_param_panel(
            "TONE & OUTPUT",
            boss_theme_out(),
            None,
            EmbeddedStagePlot::None,
            out,
            "",
            rack_w,
        ),
    ];

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        "16: HEXA CHORUS — 6-VOICE CHORUS",
        cho.accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}

fn render_tremolo_chorus_pedal(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let cho = boss_theme_chorus();
    let trem = boss_theme_trem();
    let cho_p: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| matches!(p.name.as_str(), "Pre Dly" | "Cho Rate" | "Cho Depth"))
        .collect();
    let trem_p: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| p.name.starts_with("Trem "))
        .collect();
    let out_p: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| is_efx_post_eq_or_output(&p.name))
        .collect();

    let panels = vec![
        make_param_panel(
            "CHORUS",
            cho,
            None,
            EmbeddedStagePlot::None,
            cho_p,
            "",
            rack_w,
        ),
        make_param_panel(
            "TREMOLO",
            trem,
            None,
            EmbeddedStagePlot::None,
            trem_p,
            "",
            rack_w,
        ),
        make_param_panel(
            "TONE & OUTPUT",
            boss_theme_out(),
            None,
            EmbeddedStagePlot::None,
            out_p,
            "",
            rack_w,
        ),
    ];

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        "17: TREMOLO CHORUS",
        cho.accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}

fn render_mod_delay_pedal(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let dly = boss_theme_delay();
    let dly_p: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| !p.name.starts_with("Mod ") && !is_efx_post_eq_or_output(&p.name))
        .collect();
    let mod_p: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| p.name.starts_with("Mod "))
        .collect();
    let out_p: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| is_efx_post_eq_or_output(&p.name))
        .collect();

    let panels = vec![
        make_param_panel(
            "DELAY & FEEDBACK",
            dly,
            None,
            EmbeddedStagePlot::Delay,
            dly_p,
            "",
            rack_w,
        ),
        make_param_panel(
            "MODULATION",
            boss_theme_chorus(),
            None,
            EmbeddedStagePlot::None,
            mod_p,
            "",
            rack_w,
        ),
        make_param_panel(
            "TONE & OUTPUT",
            boss_theme_out(),
            None,
            EmbeddedStagePlot::None,
            out_p,
            "",
            rack_w,
        ),
    ];

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        "22: MOD DELAY — MODULATED STEREO DELAY",
        dly.accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}

fn render_multitap_delay_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let dly = boss_theme_delay();
    let tap_times: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| p.name.starts_with("Dly Tm "))
        .collect();
    let tap_levels: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| p.name.starts_with("Dly Lev "))
        .collect();
    let rest: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| !p.name.starts_with("Dly Tm ") && !p.name.starts_with("Dly Lev "))
        .collect();

    let taps_w = ((tap_times.len().max(1) as f32) * 86.0 + 26.0)
        .max(260.0)
        .min(rack_w);
    let panels = vec![
        BoardPanel {
            title: "DELAY TAPS (TIME / LEVEL)".to_string(),
            theme: dly,
            header_switch: None,
            embedded_plot: EmbeddedStagePlot::Delay,
            max_width: taps_w,
            est_size: Vec2::new(taps_w, 290.0),
            body: PanelBody::MultiTapMatrix {
                times: tap_times,
                levels: tap_levels,
            },
        },
        make_param_panel(
            "FEEDBACK, EQ & OUT",
            boss_theme_out(),
            None,
            EmbeddedStagePlot::None,
            rest,
            "",
            rack_w,
        ),
    ];

    let title = format!(
        "{:02}: {} — MULTI-TAP DELAY MATRIX",
        algo.index,
        algo.name.to_uppercase()
    );
    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        &title,
        dly.accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}

fn render_dual_pitch_shifter(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let ps = boss_theme_pitch();
    let v1: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| p.name.ends_with(" 1"))
        .collect();
    let v2: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| p.name.ends_with(" 2"))
        .collect();
    let rest: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| !p.name.ends_with(" 1") && !p.name.ends_with(" 2"))
        .collect();

    let v2_theme = BossTheme {
        panel_bg: Color32::from_rgb(44, 30, 74),
        accent: Color32::from_rgb(185, 145, 255),
    };
    let panels = vec![
        make_param_panel(
            "PITCH VOICE A",
            ps,
            None,
            EmbeddedStagePlot::None,
            v1,
            "",
            rack_w,
        ),
        make_param_panel(
            "PITCH VOICE B",
            v2_theme,
            None,
            EmbeddedStagePlot::None,
            v2,
            "",
            rack_w,
        ),
        make_param_panel(
            "MODE, MIX & OUT",
            boss_theme_out(),
            None,
            EmbeddedStagePlot::None,
            rest,
            "",
            rack_w,
        ),
    ];

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        "29: 2 PITCH SHIFTER — DUAL HARMONIZER",
        ps.accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}

fn render_lofi2_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let lofi = boss_theme_lofi();
    let mut buckets: Vec<(&str, BossTheme, EmbeddedStagePlot, Vec<&EfxParameter>)> = vec![
        (
            "DEGRADER & FILTER",
            lofi,
            EmbeddedStagePlot::Bode,
            Vec::new(),
        ),
        (
            "RADIO DETUNE",
            BossTheme {
                panel_bg: Color32::from_rgb(66, 28, 34),
                accent: Color32::from_rgb(245, 120, 110),
            },
            EmbeddedStagePlot::None,
            Vec::new(),
        ),
        (
            "WHITE / PINK NOISE",
            BossTheme {
                panel_bg: Color32::from_rgb(38, 44, 52),
                accent: Color32::from_rgb(175, 195, 215),
            },
            EmbeddedStagePlot::None,
            Vec::new(),
        ),
        (
            "VINYL DISC NOISE",
            BossTheme {
                panel_bg: Color32::from_rgb(52, 28, 64),
                accent: Color32::from_rgb(205, 145, 240),
            },
            EmbeddedStagePlot::None,
            Vec::new(),
        ),
        (
            "AC HUM",
            BossTheme {
                panel_bg: Color32::from_rgb(26, 52, 42),
                accent: Color32::from_rgb(125, 215, 165),
            },
            EmbeddedStagePlot::None,
            Vec::new(),
        ),
        (
            "MIX, EQ & OUT",
            boss_theme_out(),
            EmbeddedStagePlot::None,
            Vec::new(),
        ),
    ];

    for p in &algo.parameters {
        let idx = if p.name.starts_with("R.") {
            1
        } else if p.name.starts_with("W/P") {
            2
        } else if p.name.starts_with("Disc") {
            3
        } else if p.name.starts_with("Hum") {
            4
        } else if is_efx_post_eq_or_output(&p.name) || p.name == "M/S" || p.name == "Pan(Mono)" {
            5
        } else {
            0
        };
        buckets[idx].3.push(p);
    }
    buckets.retain(|(_, _, _, ps)| !ps.is_empty());

    let panels: Vec<BoardPanel<'_>> = buckets
        .into_iter()
        .map(|(title, theme, plot, ps)| make_param_panel(title, theme, None, plot, ps, "", rack_w))
        .collect();

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        "34: LO-FI 2 — RADIO / VINYL / NOISE PROCESSOR",
        lofi.accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}
