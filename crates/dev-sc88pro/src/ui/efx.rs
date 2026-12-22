//! Hardware-inspired Insertion Effect (EFX) editor driven strictly by
//! `data/sc88pro/efx.json`.
//!
//! Features:
//! - Strict family / algorithm sync with `state.efx.(type_msb, type_lsb)` plus `◀`/`▶` stepping
//! - BOSS compact-pedal inspired enamel panel fills (SD-1 Yellow, DS-1 Orange, CS-3 Blue,
//!   CE-2 Sky Blue, BF-2 Purple, PH-2 Emerald, AW-2 Lime, TR-2 Teal, DD-3 Silver, PS-2 Cobalt,
//!   GE-7 Charcoal, RT-20 Mahogany) that dim when a pedal stage is bypassed
//! - Compact, hardware-accurate topologies for all 64 algorithms inside a viewport-safe
//!   responsive card layout and both-axis `ScrollArea`

use std::ops::Range;

use egui::{Color32, CornerRadius, Frame, Margin, Pos2, RichText, Sense, Stroke, Vec2};
use midi_host_ui::HostUiContext;

use crate::data::{catalog, EfxAlgorithm, EfxControlKind, EfxParameter};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::state::Sc88ProState;
use crate::ui::{fuzzy_score, hardware_module_frame, Sc88ProUi};

const SPECTRUM_BAND_LABELS: [&str; 8] = [
    "250", "500", "1k", "1.25k", "2k", "3.15k", "4k", "8k",
];

const EFX_FAMILIES: &[&str] = &[
    "Filter", "Drive", "Mod", "Comp", "Chorus", "Dly/Rev", "Pitch", "Lo-Fi/3D", "Series", "Multi",
    "Parallel",
];

/// BOSS stompbox enamel color scheme for an effect or pedalboard stage.
#[derive(Clone, Copy, Debug)]
struct BossTheme {
    /// Tinted enamel panel fill (tuned for high contrast with dark knurled knobs & white silkscreen).
    panel_bg: Color32,
    /// Bright pedal accent for header bar, border, and knob value arc.
    accent: Color32,
}

impl Sc88ProUi {
    pub(crate) fn render_efx_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let cat = catalog();
        let active_algo = cat.find_efx_by_type(state.efx.type_msb, state.efx.type_lsb);
        let active_family = active_algo.map(short_efx_group);
        let searching = !self.efx_search.trim().is_empty();

        // 1. Pinned compact Effect Family selector + Prev/Next stepper + Search bar
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("EFX:").strong());

            // Prev / Next stepper across 00 (Thru) .. 64
            let cur_pos: usize = active_algo.map_or(0, |a| usize::from(a.index));
            let total_slots = cat.efx.algorithms.len() + 1; // 65 (0=Thru, 1..=64)
            if ui
                .button("◀")
                .on_hover_text("Previous EFX algorithm")
                .clicked()
            {
                let next_pos = if cur_pos == 0 {
                    total_slots - 1
                } else {
                    cur_pos - 1
                };
                self.efx_search.clear();
                select_efx_by_slot(next_pos, ctx);
            }
            if ui
                .button("▶")
                .on_hover_text("Next EFX algorithm")
                .clicked()
            {
                let next_pos = (cur_pos + 1) % total_slots;
                self.efx_search.clear();
                select_efx_by_slot(next_pos, ctx);
            }

            let is_thru = active_algo.is_none();
            if ui
                .add(
                    egui::Button::new(RichText::new("00 Thru").strong().size(11.5))
                        .selected(is_thru && !searching),
                )
                .clicked()
            {
                self.efx_search.clear();
                if !is_thru {
                    select_efx_by_slot(0, ctx);
                }
            }

            for &family in EFX_FAMILIES {
                let is_sel = !searching && active_family == Some(family);
                let accent = family_accent(family);
                let lbl = if is_sel {
                    RichText::new(family).strong().size(11.5).color(Color32::WHITE)
                } else {
                    RichText::new(family).size(11.5).color(accent)
                };
                if ui.add(egui::Button::new(lbl).selected(is_sel)).clicked() {
                    self.efx_search.clear();
                    if active_family != Some(family) {
                        if let Some(first) = cat
                            .efx
                            .algorithms
                            .iter()
                            .find(|a| short_efx_group(a) == family)
                        {
                            ctx.push_cmd(Sc88ProCmd::SetEfxType {
                                type_msb: first.type_msb,
                                type_lsb: first.type_lsb,
                            });
                            ctx.unlatch_context_bank();
                            ctx.set_status(format!(
                                "EFX set to {:02}: {} ({:02X} {:02X})",
                                first.index, first.name, first.type_msb, first.type_lsb
                            ));
                        }
                    }
                }
            }

            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.efx_search)
                    .hint_text("Search EFX...")
                    .desired_width(130.0),
            );
            if searching && ui.button("✕").clicked() {
                self.efx_search.clear();
            }
        });

        ui.separator();

        let viewport_w = (ui.available_width() - 14.0).max(260.0);

        egui::ScrollArea::both()
            .id_salt("efx_hardware_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                // 2. Inline Algorithm selector bar
                let visible_algos: Vec<&EfxAlgorithm> = if searching {
                    cat.efx
                        .algorithms
                        .iter()
                        .filter(|a| {
                            let hay = format!(
                                "{:02} {} {} {}",
                                a.index,
                                a.name,
                                short_efx_group(a),
                                a.category
                            );
                            fuzzy_score(&self.efx_search, &hay).is_some()
                        })
                        .collect()
                } else if let Some(fam) = active_family {
                    cat.efx
                        .algorithms
                        .iter()
                        .filter(|a| short_efx_group(a) == fam)
                        .collect()
                } else {
                    Vec::new()
                };

                if !visible_algos.is_empty() {
                    Frame::new()
                        .fill(Color32::from_rgb(22, 25, 31))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(48, 54, 66)))
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.set_max_width((viewport_w - 18.0).max(200.0));
                            ui.horizontal_wrapped(|ui| {
                                for algo in visible_algos {
                                    let is_cur = state.efx.type_msb == algo.type_msb
                                        && state.efx.type_lsb == algo.type_lsb;
                                    let theme = single_effect_boss_theme(algo);
                                    let lbl = format!("{:02} {}", algo.index, algo.name);
                                    let btn = if is_cur {
                                        egui::Button::new(
                                            RichText::new(lbl).strong().size(11.5).color(Color32::WHITE),
                                        )
                                        .fill(theme.panel_bg)
                                        .stroke(Stroke::new(1.2, theme.accent))
                                    } else {
                                        egui::Button::new(RichText::new(lbl).size(11.5))
                                    };
                                    let resp = ui.add(btn).on_hover_text(format!(
                                        "{:02}: {} ({:02X} {:02X}) — {}",
                                        algo.index,
                                        algo.name,
                                        algo.type_msb,
                                        algo.type_lsb,
                                        algo.category
                                    ));
                                    if resp.clicked() && !is_cur {
                                        ctx.push_cmd(Sc88ProCmd::SetEfxType {
                                            type_msb: algo.type_msb,
                                            type_lsb: algo.type_lsb,
                                        });
                                        ctx.unlatch_context_bank();
                                        ctx.set_status(format!(
                                            "EFX set to {:02}: {} ({:02X} {:02X})",
                                            algo.index, algo.name, algo.type_msb, algo.type_lsb
                                        ));
                                    }
                                }
                            });
                        });
                    ui.add_space(4.0);
                }

                // 3. 16-Part EFX Assign strip
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Part EFX Assign:").strong());
                    for p_idx in 0u8..16u8 {
                        let mut enabled = state.parts[usize::from(p_idx)].efx_enabled;
                        if ctx.learnable_toggle_button(
                            ui,
                            device,
                            Sc88ProParamId::PartEfxEnabled(p_idx),
                            &mut enabled,
                            &format!("P{:02}", p_idx + 1),
                            false,
                        ) {
                            ctx.push_cmd(Sc88ProCmd::SetPartEfxEnabled {
                                part: p_idx,
                                enabled,
                            });
                        }
                    }
                });

                ui.add_space(6.0);

                // 4. Hardware-topology EFX faceplate scoped by (type_msb, type_lsb) ID
                let rack_inner_w = (viewport_w - 22.0).max(240.0);
                if let Some(algo) = active_algo {
                    ui.push_id(("efx_hw_faceplate", algo.type_msb, algo.type_lsb), |ui| {
                        render_efx_hardware_faceplate(
                            ui,
                            device,
                            &state,
                            algo,
                            rack_inner_w,
                            ctx,
                        );
                    });
                } else {
                    hardware_module_frame(
                        ui,
                        "00: THRU — INSERTION EFFECT BYPASSED",
                        Color32::from_gray(140),
                        |ui| {
                            ui.label(
                                "Click any Effect Family above or use ◀ / ▶ to engage an \
                                 Insertion Effect.",
                            );
                        },
                    );
                }

                ui.add_space(8.0);

                // 5. Bottom Strip: Responsive 2-column (wide) or 1-column (narrow)
                render_efx_bottom_strip(ui, device, &state, viewport_w, ctx);
            });
    }
}

fn select_efx_by_slot(slot: usize, ctx: &mut HostUiContext<'_, Sc88Pro>) {
    let cat = catalog();
    if slot == 0 {
        ctx.push_cmd(Sc88ProCmd::SetEfxType {
            type_msb: 0x00,
            type_lsb: 0x00,
        });
        ctx.unlatch_context_bank();
        ctx.set_status("EFX set to 00: Thru (Bypass)");
    } else if let Some(algo) = cat.efx.algorithms.get(slot - 1) {
        ctx.push_cmd(Sc88ProCmd::SetEfxType {
            type_msb: algo.type_msb,
            type_lsb: algo.type_lsb,
        });
        ctx.unlatch_context_bank();
        ctx.set_status(format!(
            "EFX set to {:02}: {} ({:02X} {:02X})",
            algo.index, algo.name, algo.type_msb, algo.type_lsb
        ));
    }
}

fn render_efx_bottom_strip(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    viewport_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let gap = 8.0;
    let render_sends = |ui: &mut egui::Ui, max_w: f32, ctx: &mut HostUiContext<'_, Sc88Pro>| {
        ui.set_max_width(max_w);
        hardware_module_frame(
            ui,
            "EFX SYSTEM SENDS (40 03 17..19 / 1F)",
            Color32::from_rgb(70, 185, 185),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (lbl, cur, def, id) in [
                        (
                            "To Reverb",
                            state.efx.send_to_reverb,
                            40,
                            Sc88ProParamId::EfxSendToReverb,
                        ),
                        (
                            "To Chorus",
                            state.efx.send_to_chorus,
                            0,
                            Sc88ProParamId::EfxSendToChorus,
                        ),
                        (
                            "To Delay",
                            state.efx.send_to_delay,
                            0,
                            Sc88ProParamId::EfxSendToDelay,
                        ),
                    ] {
                        let mut v = cur;
                        let disp = format!("{v}");
                        if ctx.learnable_knob(
                            ui,
                            device,
                            id,
                            lbl,
                            &mut v,
                            0..=127,
                            def,
                            false,
                            Color32::from_rgb(80, 210, 210),
                            40.0,
                            &disp,
                            None,
                        ) {
                            ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: v });
                        }
                    }
                });

                ui.add_space(3.0);
                let mut eq_sw = state.efx.send_eq_switch;
                if ctx.learnable_checkbox(
                    ui,
                    device,
                    Sc88ProParamId::EfxSendEqSwitch,
                    &mut eq_sw,
                    "Route EFX through Master 2-Band EQ (40 03 1F)",
                    true,
                ) {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: Sc88ProParamId::EfxSendEqSwitch,
                        value: u8::from(eq_sw),
                    });
                }
            },
        );
    };

    let render_ctrls = |ui: &mut egui::Ui, max_w: f32, ctx: &mut HostUiContext<'_, Sc88Pro>| {
        ui.set_max_width(max_w);
        hardware_module_frame(
            ui,
            "EFX REALTIME CONTROLLERS (40 03 1B..1E)",
            Color32::from_rgb(95, 175, 250),
            |ui| {
                let inner_w = (max_w - 24.0).max(180.0);
                if inner_w >= 340.0 {
                    let slot_w = ((inner_w - 10.0) / 2.0).floor();
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(slot_w);
                            render_efx_control_slot(
                                ui,
                                device,
                                "Control 1 [C1]",
                                state.efx.control_source_1,
                                state.efx.control_depth_1,
                                Sc88ProParamId::EfxControlSource1,
                                Sc88ProParamId::EfxControlDepth1,
                                (slot_w - 12.0).clamp(115.0, 155.0),
                                ctx,
                            );
                        });
                        ui.vertical(|ui| {
                            ui.set_width(slot_w);
                            render_efx_control_slot(
                                ui,
                                device,
                                "Control 2 [C2]",
                                state.efx.control_source_2,
                                state.efx.control_depth_2,
                                Sc88ProParamId::EfxControlSource2,
                                Sc88ProParamId::EfxControlDepth2,
                                (slot_w - 12.0).clamp(115.0, 155.0),
                                ctx,
                            );
                        });
                    });
                } else {
                    let combo_w = (inner_w - 12.0).clamp(115.0, 180.0);
                    render_efx_control_slot(
                        ui,
                        device,
                        "Control 1 [C1]",
                        state.efx.control_source_1,
                        state.efx.control_depth_1,
                        Sc88ProParamId::EfxControlSource1,
                        Sc88ProParamId::EfxControlDepth1,
                        combo_w,
                        ctx,
                    );
                    ui.separator();
                    render_efx_control_slot(
                        ui,
                        device,
                        "Control 2 [C2]",
                        state.efx.control_source_2,
                        state.efx.control_depth_2,
                        Sc88ProParamId::EfxControlSource2,
                        Sc88ProParamId::EfxControlDepth2,
                        combo_w,
                        ctx,
                    );
                }
            },
        );
    };

    if viewport_w >= 780.0 {
        let col_w = ((viewport_w - gap) / 2.0).floor();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.vertical(|ui| {
                ui.set_width(col_w);
                render_sends(ui, col_w, ctx);
            });
            ui.vertical(|ui| {
                ui.set_width(col_w);
                render_ctrls(ui, col_w, ctx);
            });
        });
    } else {
        render_sends(ui, viewport_w, ctx);
        ui.add_space(6.0);
        render_ctrls(ui, viewport_w, ctx);
    }
}

// ---------------------------------------------------------------------------
// Hardware Topology Dispatch & Compact BOSS-Inspired Renderers
// ---------------------------------------------------------------------------

fn render_efx_hardware_faceplate(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    match (algo.type_msb, algo.type_lsb) {
        (0x01, 0x00) => render_stereo_eq_rack(ui, device, state, algo, rack_w, ctx),
        (0x01, 0x01) => render_spectrum_graphic_eq(ui, device, state, algo, rack_w, ctx),
        (0x01, 0x21) => render_autowah_pedal(ui, device, state, algo, rack_w, ctx),
        (0x01, 0x22) => render_rotary_cabinet(ui, device, state, algo, rack_w, ctx),
        (0x01, 0x40) => render_hexa_chorus_pedal(ui, device, state, algo, rack_w, ctx),
        (0x01, 0x41) => render_tremolo_chorus_pedal(ui, device, state, algo, rack_w, ctx),
        (0x01, 0x51) => render_mod_delay_pedal(ui, device, state, algo, rack_w, ctx),
        (0x01, 0x52 | 0x53 | 0x57) => render_multitap_delay_rack(ui, device, state, algo, rack_w, ctx),
        (0x01, 0x60) => render_dual_pitch_shifter(ui, device, state, algo, rack_w, ctx),
        (0x01, 0x73) => render_lofi2_rack(ui, device, state, algo, rack_w, ctx),
        (0x02 | 0x04 | 0x05, _) => render_series_pedalboard(ui, device, state, algo, rack_w, ctx),
        (0x11, _) => render_parallel_dual_rack(ui, device, state, algo, rack_w, ctx),
        _ => render_single_stompbox_rack(ui, device, state, algo, rack_w, ctx),
    }
}

/// 01: Stereo-EQ (`01 00`) — BOSS PQ-4 / Studio 4-Band Parametric EQ with uniform band strips.
fn render_stereo_eq_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let eq_theme = boss_theme_eq();
    hardware_module_frame(
        ui,
        "01: STEREO-EQ — 4-BAND PARAMETRIC EQUALIZER",
        eq_theme.accent,
        |ui| {
            let low_g = state.efx.params[1];
            let m1_f = state.efx.params[4];
            let m1_g = state.efx.params[6];
            let m2_f = state.efx.params[7];
            let m2_g = state.efx.params[9];
            let hi_g = state.efx.params[3];
            draw_parametric_eq_curve(ui, rack_w, low_g, m1_f, m1_g, m2_f, m2_g, hi_g);
            ui.add_space(6.0);

            let find = |name: &str| algo.parameters.iter().find(|p| p.name == name);

            // Compact, uniform-height band strips: Freq/Q on top, Gain knobs on one clean baseline
            let card_widths = [118.0, 186.0, 186.0, 118.0, 106.0];
            let rows = pack_card_rows(&card_widths, rack_w, 6.0);

            let low_theme = BossTheme {
                panel_bg: Color32::from_rgb(24, 42, 58),
                accent: Color32::from_rgb(95, 195, 250),
            };
            let m1_theme = BossTheme {
                panel_bg: Color32::from_rgb(24, 48, 38),
                accent: Color32::from_rgb(100, 222, 155),
            };
            let m2_theme = BossTheme {
                panel_bg: Color32::from_rgb(52, 46, 22),
                accent: Color32::from_rgb(242, 204, 82),
            };
            let hi_theme = BossTheme {
                panel_bg: Color32::from_rgb(56, 32, 26),
                accent: Color32::from_rgb(248, 132, 98),
            };
            let out_theme = boss_theme_out();

            for (row_i, range) in rows.into_iter().enumerate() {
                if row_i > 0 {
                    ui.add_space(6.0);
                }
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for card_idx in range {
                        match card_idx {
                            0 => eq_band_strip(ui, "LOW SHELF", low_theme, |ui| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(100.0, 24.0),
                                    egui::Layout::top_down(egui::Align::Center),
                                    |ui| {
                                        if let Some(p) = find("Low Freq") {
                                            render_efx_control_compact_named(
                                                ui, device, state, algo.index, p, "Freq",
                                                low_theme.accent, ctx,
                                            );
                                        }
                                    },
                                );
                                if let Some(p) = find("Low Gain") {
                                    render_efx_knob_param(
                                        ui, device, state, p, "Gain", low_theme.accent, 40.0, ctx,
                                    );
                                }
                            }),
                            1 => eq_band_strip(ui, "MID 1", m1_theme, |ui| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(168.0, 24.0),
                                    egui::Layout::top_down(egui::Align::Center),
                                    |ui| {
                                        if let Some(p) = find("M1 Q") {
                                            render_efx_control_compact_named(
                                                ui, device, state, algo.index, p, "Q",
                                                m1_theme.accent, ctx,
                                            );
                                        }
                                    },
                                );
                                ui.horizontal(|ui| {
                                    if let Some(p) = find("M1 Freq") {
                                        render_efx_knob_param(
                                            ui, device, state, p, "Freq", m1_theme.accent, 40.0,
                                            ctx,
                                        );
                                    }
                                    if let Some(p) = find("M1 Gain") {
                                        render_efx_knob_param(
                                            ui, device, state, p, "Gain", m1_theme.accent, 40.0,
                                            ctx,
                                        );
                                    }
                                });
                            }),
                            2 => eq_band_strip(ui, "MID 2", m2_theme, |ui| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(168.0, 24.0),
                                    egui::Layout::top_down(egui::Align::Center),
                                    |ui| {
                                        if let Some(p) = find("M2 Q") {
                                            render_efx_control_compact_named(
                                                ui, device, state, algo.index, p, "Q",
                                                m2_theme.accent, ctx,
                                            );
                                        }
                                    },
                                );
                                ui.horizontal(|ui| {
                                    if let Some(p) = find("M2 Freq") {
                                        render_efx_knob_param(
                                            ui, device, state, p, "Freq", m2_theme.accent, 40.0,
                                            ctx,
                                        );
                                    }
                                    if let Some(p) = find("M2 Gain") {
                                        render_efx_knob_param(
                                            ui, device, state, p, "Gain", m2_theme.accent, 40.0,
                                            ctx,
                                        );
                                    }
                                });
                            }),
                            3 => eq_band_strip(ui, "HIGH SHELF", hi_theme, |ui| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(100.0, 24.0),
                                    egui::Layout::top_down(egui::Align::Center),
                                    |ui| {
                                        if let Some(p) = find("Hi Freq") {
                                            render_efx_control_compact_named(
                                                ui, device, state, algo.index, p, "Freq",
                                                hi_theme.accent, ctx,
                                            );
                                        }
                                    },
                                );
                                if let Some(p) = find("Hi Gain") {
                                    render_efx_knob_param(
                                        ui, device, state, p, "Gain", hi_theme.accent, 40.0, ctx,
                                    );
                                }
                            }),
                            _ => eq_band_strip(ui, "OUTPUT", out_theme, |ui| {
                                ui.add_space(24.0);
                                if let Some(p) = find("Level") {
                                    render_efx_knob_param(
                                        ui, device, state, p, "Level", out_theme.accent, 40.0, ctx,
                                    );
                                }
                            }),
                        }
                    }
                });
            }
        },
    );
}

/// 02: Spectrum (`01 01`) — Unified BOSS GE-7 Charcoal-Slate 8-Band Graphic Equalizer.
fn render_spectrum_graphic_eq(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let theme = boss_theme_eq();
    let find = |name: &str| algo.parameters.iter().find(|p| p.name == name);

    hardware_module_frame(
        ui,
        "02: SPECTRUM — 8-BAND GRAPHIC EQUALIZER",
        theme.accent,
        |ui| {
            let render_fader_bank = |ui: &mut egui::Ui, ctx: &mut HostUiContext<'_, Sc88Pro>| {
                Frame::new()
                    .fill(Color32::from_rgb(26, 29, 34))
                    .stroke(Stroke::new(1.1, theme.accent.gamma_multiply(0.75)))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            for (i, &freq_lbl) in SPECTRUM_BAND_LABELS.iter().enumerate() {
                                let name = format!("Band {}", i + 1);
                                if let Some(p) = algo.parameters.iter().find(|p| p.name == name) {
                                    render_efx_vslider(
                                        ui, device, state, p, freq_lbl, theme.accent, 108.0, ctx,
                                    );
                                }
                            }
                        });
                    });
            };

            let render_out_panel = |ui: &mut egui::Ui, ctx: &mut HostUiContext<'_, Sc88Pro>| {
                let out_theme = boss_theme_out();
                pedal_box(ui, "SHAPE & OUTPUT", out_theme, None, 220.0, |ui| {
                    if let Some(p) = find("Width") {
                        render_efx_control_compact(
                            ui, device, state, algo.index, p, out_theme.accent, ctx,
                        );
                        ui.add_space(6.0);
                    }
                    ui.horizontal(|ui| {
                        if let Some(p) = find("Pan") {
                            render_efx_knob_param(
                                ui, device, state, p, "Pan", out_theme.accent, 40.0, ctx,
                            );
                        }
                        if let Some(p) = find("Level") {
                            render_efx_knob_param(
                                ui, device, state, p, "Level", out_theme.accent, 40.0, ctx,
                            );
                        }
                    });
                });
            };

            if rack_w >= 690.0 {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    render_fader_bank(ui, ctx);
                    render_out_panel(ui, ctx);
                });
            } else {
                render_fader_bank(ui, ctx);
                ui.add_space(6.0);
                render_out_panel(ui, ctx);
            }
        },
    );
}

/// 08: Auto Wah (`01 21`) — BOSS AW-2 Olive-Lime Dynamic Wah (Filter/Env + LFO + Tone/Out).
fn render_autowah_pedal(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let aw_theme = boss_theme_wah();
    let filter_env: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| matches!(p.name.as_str(), "Fil Type" | "Polarity" | "Sens" | "Manual" | "Peak"))
        .collect();
    let lfo: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| matches!(p.name.as_str(), "Rate" | "Depth"))
        .collect();
    let out: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| is_post_eq_or_output(&p.name))
        .collect();

    let cards = vec![
        ("FILTER & ENVELOPE", aw_theme, filter_env),
        ("AUTO LFO", boss_theme_trem(), lfo),
        ("TONE & OUTPUT", boss_theme_out(), out),
    ];

    hardware_module_frame(ui, "08: AUTO WAH — DYNAMIC FILTER", aw_theme.accent, |ui| {
        render_responsive_pedal_cards(ui, device, state, algo.index, &cards, rack_w, ctx);
    });
}

/// 09: Rotary (`01 22`) — BOSS RT-20 Mahogany Dual-Rotor Speaker Cabinet.
fn render_rotary_cabinet(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let rt_theme = boss_theme_rotary();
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
        .filter(|p| matches!(p.name.as_str(), "Speed" | "Separate") || is_post_eq_or_output(&p.name))
        .collect();

    let woofer_theme = BossTheme {
        panel_bg: Color32::from_rgb(26, 44, 66),
        accent: Color32::from_rgb(100, 185, 248),
    };
    let cards = vec![
        ("WOOFER (LOW ROTOR)", woofer_theme, low_params),
        ("HORN (HIGH ROTOR)", rt_theme, hi_params),
        ("MOTOR, EQ & OUT", boss_theme_out(), motor_out),
    ];

    hardware_module_frame(
        ui,
        "09: ROTARY — DUAL-ROTOR SPEAKER CABINET",
        rt_theme.accent,
        |ui| {
            render_responsive_pedal_cards(ui, device, state, algo.index, &cards, rack_w, ctx);
        },
    );
}

/// 16: Hexa Chorus (`01 40`) — BOSS CE-2 Sky-Blue 6-Voice Chorus (Core + Deviation + Tone/Out).
fn render_hexa_chorus_pedal(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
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
        .filter(|p| is_post_eq_or_output(&p.name))
        .collect();

    let dev_theme = BossTheme {
        panel_bg: Color32::from_rgb(22, 46, 76),
        accent: Color32::from_rgb(125, 195, 255),
    };
    let cards = vec![
        ("CHORUS CORE", cho, core),
        ("6-VOICE SPREAD", dev_theme, dev),
        ("TONE & OUTPUT", boss_theme_out(), out),
    ];

    hardware_module_frame(ui, "16: HEXA CHORUS — 6-VOICE CHORUS", cho.accent, |ui| {
        render_responsive_pedal_cards(ui, device, state, algo.index, &cards, rack_w, ctx);
    });
}

/// 17: Tremolo Chorus (`01 41`) — Dual CE-2 Chorus + TR-2 Tremolo Stage + Tone/Out.
fn render_tremolo_chorus_pedal(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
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
        .filter(|p| is_post_eq_or_output(&p.name))
        .collect();

    let cards = vec![
        ("CHORUS", cho, cho_p),
        ("TREMOLO", trem, trem_p),
        ("TONE & OUTPUT", boss_theme_out(), out_p),
    ];

    hardware_module_frame(ui, "17: TREMOLO CHORUS", cho.accent, |ui| {
        render_responsive_pedal_cards(ui, device, state, algo.index, &cards, rack_w, ctx);
    });
}

/// 22: Mod Delay (`01 51`) — BOSS DD-3 Delay + CE-2 Modulation + Tone/Out.
fn render_mod_delay_pedal(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let dly = boss_theme_delay();
    let dly_p: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| !p.name.starts_with("Mod ") && !is_post_eq_or_output(&p.name))
        .collect();
    let mod_p: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| p.name.starts_with("Mod "))
        .collect();
    let out_p: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| is_post_eq_or_output(&p.name))
        .collect();

    let cards = vec![
        ("DELAY & FEEDBACK", dly, dly_p),
        ("MODULATION", boss_theme_chorus(), mod_p),
        ("TONE & OUTPUT", boss_theme_out(), out_p),
    ];

    hardware_module_frame(ui, "22: MOD DELAY — MODULATED STEREO DELAY", dly.accent, |ui| {
        render_responsive_pedal_cards(ui, device, state, algo.index, &cards, rack_w, ctx);
    });
}

/// 23/24/28: 3 Tap Delay / 4 Tap Delay / 3D Delay — Aligned Tap Time + Tap Level Matrix.
fn render_multitap_delay_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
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

    let title = format!(
        "{:02}: {} — MULTI-TAP DELAY MATRIX",
        algo.index,
        algo.name.to_uppercase()
    );

    hardware_module_frame(ui, &title, dly.accent, |ui| {
        let taps_w = ((tap_times.len().max(1) as f32) * 86.0 + 26.0).min(rack_w);
        let rest_w = estimate_param_group_width(&rest).min(rack_w);
        let side_by_side = taps_w + rest_w + 8.0 <= rack_w;

        let render_taps = |ui: &mut egui::Ui, max_w: f32, ctx: &mut HostUiContext<'_, Sc88Pro>| {
            pedal_box(ui, "DELAY TAPS (TIME / LEVEL)", dly, None, max_w, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for p in &tap_times {
                        let lbl = p.name.replace("Dly ", "");
                        render_efx_knob_param(ui, device, state, p, &lbl, dly.accent, 38.0, ctx);
                    }
                });
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    for p in &tap_levels {
                        let lbl = p.name.replace("Dly ", "");
                        render_efx_knob_param(
                            ui,
                            device,
                            state,
                            p,
                            &lbl,
                            Color32::from_rgb(130, 210, 250),
                            38.0,
                            ctx,
                        );
                    }
                });
            });
        };

        let render_rest = |ui: &mut egui::Ui, max_w: f32, ctx: &mut HostUiContext<'_, Sc88Pro>| {
            let out_theme = boss_theme_out();
            pedal_box(ui, "FEEDBACK, EQ & OUT", out_theme, None, max_w, |ui| {
                render_param_group(ui, device, state, algo.index, &rest, out_theme.accent, ctx);
            });
        };

        if side_by_side {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                render_taps(ui, taps_w, ctx);
                render_rest(ui, (rack_w - taps_w - 8.0).max(200.0), ctx);
            });
        } else {
            render_taps(ui, rack_w, ctx);
            ui.add_space(6.0);
            render_rest(ui, rack_w, ctx);
        }
    });
}

/// 29: 2 Pitch Shifter (`01 60`) — BOSS PS-2 Cobalt Dual-Voice Harmonizer.
fn render_dual_pitch_shifter(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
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
    let cards = vec![
        ("PITCH VOICE A", ps, v1),
        ("PITCH VOICE B", v2_theme, v2),
        ("MODE, MIX & OUT", boss_theme_out(), rest),
    ];

    hardware_module_frame(
        ui,
        "29: 2 PITCH SHIFTER — DUAL HARMONIZER",
        ps.accent,
        |ui| {
            render_responsive_pedal_cards(ui, device, state, algo.index, &cards, rack_w, ctx);
        },
    );
}

/// 34: Lo-Fi 2 (`01 73`) — Multi-Generator Lo-Fi / Radio / Vinyl / Hum Rack.
fn render_lofi2_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let lofi = boss_theme_lofi();
    let mut buckets: Vec<(&str, BossTheme, Vec<&EfxParameter>)> = vec![
        ("DEGRADER & FILTER", lofi, Vec::new()),
        (
            "RADIO DETUNE",
            BossTheme {
                panel_bg: Color32::from_rgb(66, 28, 34),
                accent: Color32::from_rgb(245, 120, 110),
            },
            Vec::new(),
        ),
        (
            "WHITE / PINK NOISE",
            BossTheme {
                panel_bg: Color32::from_rgb(38, 44, 52),
                accent: Color32::from_rgb(175, 195, 215),
            },
            Vec::new(),
        ),
        (
            "VINYL DISC NOISE",
            BossTheme {
                panel_bg: Color32::from_rgb(52, 28, 64),
                accent: Color32::from_rgb(205, 145, 240),
            },
            Vec::new(),
        ),
        (
            "AC HUM",
            BossTheme {
                panel_bg: Color32::from_rgb(26, 52, 42),
                accent: Color32::from_rgb(125, 215, 165),
            },
            Vec::new(),
        ),
        ("MIX, EQ & OUT", boss_theme_out(), Vec::new()),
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
        } else if is_post_eq_or_output(&p.name) || p.name == "M/S" || p.name == "Pan(Mono)" {
            5
        } else {
            0
        };
        buckets[idx].2.push(p);
    }
    buckets.retain(|(_, _, ps)| !ps.is_empty());

    hardware_module_frame(
        ui,
        "34: LO-FI 2 — RADIO / VINYL / NOISE PROCESSOR",
        lofi.accent,
        |ui| {
            render_responsive_pedal_cards(ui, device, state, algo.index, &buckets, rack_w, ctx);
        },
    );
}

/// Series 2 & Multi-FX (`02/04/05 xx`) — BOSS Pedalboard Signal Chain (`→`).
fn render_series_pedalboard(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let mut modules = group_params_by_module_prefix(&algo.parameters);

    // If OUT only holds a single Master Level param (all 9 Multi-FX 47..55), pull it out
    // into a compact Master Cap so it never becomes a bulky lonely 5th pedal card.
    let single_master_level: Option<&EfxParameter> = modules
        .last()
        .filter(|(k, ps)| *k == "OUT" && ps.len() == 1 && ps[0].name == "Level")
        .map(|(_, ps)| ps[0]);
    if single_master_level.is_some() {
        modules.pop();
    }

    let title = format!(
        "{:02}: {} — SERIES PEDALBOARD ({} STAGES)",
        algo.index,
        algo.name.to_uppercase(),
        modules.len()
    );

    hardware_module_frame(ui, &title, Color32::from_rgb(240, 180, 75), |ui| {
        // Color-coded BOSS signal chain overview strip
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("IN →").monospace().weak());
            for (i, (key, _)) in modules.iter().enumerate() {
                let (mod_title, theme) = module_boss_theme(key);
                Frame::new()
                    .fill(theme.panel_bg)
                    .stroke(Stroke::new(1.0, theme.accent))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(mod_title)
                                .strong()
                                .size(10.5)
                                .color(Color32::WHITE),
                        );
                    });
                if i + 1 < modules.len() {
                    ui.label(RichText::new("→").strong().color(Color32::from_gray(175)));
                }
            }
            ui.label(RichText::new("→ OUT").monospace().weak());
        });

        ui.add_space(6.0);

        let prepared: Vec<(&str, Option<&EfxParameter>, Vec<&EfxParameter>, f32)> = modules
            .iter()
            .map(|(key, params)| {
                let sw_param = params
                    .iter()
                    .copied()
                    .find(|p| p.name.ends_with(" Sw") && !p.name.contains("Amp Sw"));
                let body_params: Vec<&EfxParameter> = params
                    .iter()
                    .copied()
                    .filter(|p| sw_param.map_or(true, |sw| sw.param_index != p.param_index))
                    .collect();
                let est_w = if *key == "RT" {
                    // Rotary inside Multi-FX renders Low Rotor (4) over High Rotor (4)
                    366.0f32.min(rack_w)
                } else {
                    estimate_param_group_width(&body_params).min(rack_w)
                };
                (*key, sw_param, body_params, est_w)
            })
            .collect();

        // Append compact Master Level cap width if present
        let mut widths: Vec<f32> = prepared.iter().map(|(_, _, _, w)| *w).collect();
        if single_master_level.is_some() {
            widths.push(108.0);
        }
        let rows = pack_card_rows(&widths, rack_w, 26.0);

        for (row_i, range) in rows.into_iter().enumerate() {
            if row_i > 0 {
                ui.add_space(6.0);
            }
            let row_start = range.start;
            let row_end = range.end;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if row_i > 0 {
                    ui.label(
                        RichText::new("↳")
                            .size(16.0)
                            .strong()
                            .color(Color32::from_gray(150)),
                    );
                }
                for idx in row_start..row_end {
                    if idx < prepared.len() {
                        let (key, sw_param, ref body_params, est_w) = prepared[idx];
                        let (mod_title, theme) = module_boss_theme(key);
                        let card_max_w = est_w.min(rack_w);

                        pedal_box_with_header_switch(
                            ui,
                            device,
                            state,
                            mod_title,
                            theme,
                            sw_param,
                            card_max_w,
                            ctx,
                            |ui, ctx| {
                                if key == "RT" {
                                    render_rotary_module_body(
                                        ui,
                                        device,
                                        state,
                                        algo.index,
                                        body_params,
                                        theme.accent,
                                        ctx,
                                    );
                                } else {
                                    render_param_group_stripped(
                                        ui,
                                        device,
                                        state,
                                        algo.index,
                                        key,
                                        body_params,
                                        theme.accent,
                                        ctx,
                                    );
                                }
                            },
                        );
                    } else if let Some(lvl_p) = single_master_level {
                        let out_theme = boss_theme_out();
                        pedal_box(ui, "OUT", out_theme, None, 108.0, |ui| {
                            render_efx_knob_param(
                                ui,
                                device,
                                state,
                                lvl_p,
                                "Level",
                                out_theme.accent,
                                40.0,
                                ctx,
                            );
                        });
                    }

                    if idx + 1 < widths.len() && idx + 1 < row_end {
                        ui.label(
                            RichText::new("→")
                                .size(17.0)
                                .strong()
                                .color(Color32::from_gray(155)),
                        );
                    }
                }
            });
        }
    });
}

/// Parallel 2 (`11 xx`) — Dual BOSS-Colored Parallel Signal Paths (`Path A` / `Path B` -> `OUT`).
fn render_parallel_dual_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let modules = group_params_by_module_prefix(&algo.parameters);
    let title = format!(
        "{:02}: {} — DUAL PARALLEL SIGNAL PATHS",
        algo.index,
        algo.name.to_uppercase()
    );

    hardware_module_frame(ui, &title, Color32::from_rgb(95, 185, 250), |ui| {
        let mut path_modules: Vec<(&str, Vec<&EfxParameter>)> = Vec::new();
        let mut master_out: Vec<&EfxParameter> = Vec::new();
        for (key, params) in modules {
            if key == "OUT" {
                master_out.extend(params);
            } else {
                path_modules.push((key, params));
            }
        }

        let render_lanes = |ui: &mut egui::Ui,
                            lane_max_w: f32,
                            ctx: &mut HostUiContext<'_, Sc88Pro>| {
            for (lane_idx, (key, params)) in path_modules.iter().enumerate() {
                let (mod_title, theme) = module_boss_theme(key);
                let lane_lbl = format!(
                    "PATH {} — {mod_title}",
                    if lane_idx == 0 { "A" } else { "B" }
                );
                pedal_box(ui, &lane_lbl, theme, Some(true), lane_max_w, |ui| {
                    if *key == "RT" {
                        render_rotary_module_body(
                            ui,
                            device,
                            state,
                            algo.index,
                            params,
                            theme.accent,
                            ctx,
                        );
                    } else {
                        render_param_group_stripped(
                            ui,
                            device,
                            state,
                            algo.index,
                            key,
                            params,
                            theme.accent,
                            ctx,
                        );
                    }
                });
                if lane_idx + 1 < path_modules.len() {
                    ui.add_space(6.0);
                }
            }
        };

        let render_master = |ui: &mut egui::Ui,
                             master_max_w: f32,
                             ctx: &mut HostUiContext<'_, Sc88Pro>| {
            if !master_out.is_empty() {
                let out_theme = boss_theme_out();
                pedal_box(ui, "MASTER OUT", out_theme, None, master_max_w, |ui| {
                    render_param_group(
                        ui,
                        device,
                        state,
                        algo.index,
                        &master_out,
                        out_theme.accent,
                        ctx,
                    );
                });
            }
        };

        // Master on Parallel is always 1 knob (`Level`), so give it a slim 112px right cap!
        let master_w = if master_out.len() == 1 {
            114.0
        } else {
            estimate_param_group_width(&master_out).clamp(130.0, rack_w * 0.34)
        };

        if rack_w >= 620.0 && !master_out.is_empty() {
            let lanes_w = (rack_w - master_w - 10.0).max(300.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.vertical(|ui| {
                    ui.set_max_width(lanes_w);
                    render_lanes(ui, lanes_w, ctx);
                });
                render_master(ui, master_w, ctx);
            });
        } else {
            render_lanes(ui, rack_w, ctx);
            if !master_out.is_empty() {
                ui.add_space(6.0);
                render_master(ui, rack_w, ctx);
            }
        }
    });
}

/// Single Stompbox / Rack Unit — Unified BOSS pedal for compact effects (`<= 8` params),
/// or clean 2-card (Core + Tone/Out) layout for deeper units (`9+` params).
fn render_single_stompbox_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let theme = single_effect_boss_theme(algo);
    let title = format!(
        "{:02}: {} — {}",
        algo.index,
        algo.name.to_uppercase(),
        short_efx_group(algo).to_uppercase()
    );

    let main_params: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| !is_post_eq_or_output(&p.name))
        .collect();
    let out_params: Vec<&EfxParameter> = algo
        .parameters
        .iter()
        .filter(|p| is_post_eq_or_output(&p.name))
        .collect();

    hardware_module_frame(ui, &title, theme.accent, |ui| {
        if algo.parameters.len() <= 8 {
            // Compact BOSS compact-pedal layout: ONE cohesive enamel stompbox with all controls
            let all_params: Vec<&EfxParameter> = main_params
                .iter()
                .copied()
                .chain(out_params.iter().copied())
                .collect();
            let pedal_w = estimate_unified_pedal_width(&all_params).min(rack_w);
            pedal_box(
                ui,
                &algo.name.to_uppercase(),
                theme,
                Some(true),
                pedal_w,
                |ui| {
                    render_unified_stompbox_body(
                        ui,
                        device,
                        state,
                        algo.index,
                        &main_params,
                        &out_params,
                        theme.accent,
                        ctx,
                    );
                },
            );
        } else {
            // Deeper single rack effect (9..12 params): Core pedal + Post EQ/Output block
            let main_title = algo.name.to_uppercase();
            let mut cards: Vec<(&str, BossTheme, Vec<&EfxParameter>)> = Vec::new();
            if !main_params.is_empty() {
                cards.push((main_title.as_str(), theme, main_params));
            }
            if !out_params.is_empty() {
                cards.push(("TONE & OUTPUT", boss_theme_out(), out_params));
            }
            render_responsive_pedal_cards(ui, device, state, algo.index, &cards, rack_w, ctx);
        }
    });
}

// ---------------------------------------------------------------------------
// Responsive Card Packing & BOSS Pedal Helpers
// ---------------------------------------------------------------------------

/// Packs card widths greedily into rows whose combined width stays within `max_row_w`
/// (always placing at least one card per row).
fn pack_card_rows(widths: &[f32], max_row_w: f32, gap: f32) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut start = 0usize;
    while start < widths.len() {
        let mut end = start + 1;
        let mut row_w = widths[start];
        while end < widths.len() {
            let next_w = row_w + gap + widths[end];
            if next_w <= max_row_w {
                row_w = next_w;
                end += 1;
            } else {
                break;
            }
        }
        rows.push(start..end);
        start = end;
    }
    rows
}

fn estimate_unified_pedal_width(params: &[&EfxParameter]) -> f32 {
    let mut discrete_w = 0.0f32;
    let mut knob_count = 0usize;
    for p in params {
        match p.control_kind {
            EfxControlKind::Range => knob_count += 1,
            EfxControlKind::Enum => discrete_w += 160.0,
            EfxControlKind::Toggle => discrete_w += 116.0,
        }
    }
    let knobs_w = (knob_count.min(8) as f32) * 86.0 + 18.0;
    knobs_w.max(discrete_w.min(620.0)).max(160.0) + 24.0
}

fn estimate_param_group_width(params: &[&EfxParameter]) -> f32 {
    let mut discrete_w = 0.0f32;
    let mut knob_count = 0usize;
    for p in params {
        match p.control_kind {
            EfxControlKind::Range => knob_count += 1,
            EfxControlKind::Enum => discrete_w += 160.0,
            EfxControlKind::Toggle => discrete_w += 116.0,
        }
    }
    let knobs_w = (knob_count.min(5) as f32) * 86.0;
    let content_w = knobs_w.max(discrete_w.min(440.0)).max(120.0);
    content_w + 24.0
}

fn render_responsive_pedal_cards(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    cards: &[(&str, BossTheme, Vec<&EfxParameter>)],
    rack_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let widths: Vec<f32> = cards
        .iter()
        .map(|(_, _, ps)| estimate_param_group_width(ps).min(rack_w))
        .collect();
    let rows = pack_card_rows(&widths, rack_w, 8.0);

    for (row_i, range) in rows.into_iter().enumerate() {
        if row_i > 0 {
            ui.add_space(6.0);
        }
        let n_in_row = range.len();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for idx in range {
                let (title, theme, ref params) = cards[idx];
                let card_max_w = if n_in_row == 1 {
                    rack_w
                } else {
                    widths[idx].min(rack_w)
                };
                pedal_box(ui, title, theme, None, card_max_w, |ui| {
                    render_param_group(ui, device, state, algo_idx, params, theme.accent, ctx);
                });
            }
        });
    }
}

/// Compact uniform band card for Stereo-EQ with BOSS-tinted background.
fn eq_band_strip(
    ui: &mut egui::Ui,
    title: &str,
    theme: BossTheme,
    body: impl FnOnce(&mut egui::Ui),
) {
    Frame::new()
        .fill(theme.panel_bg)
        .stroke(Stroke::new(1.2, theme.accent.gamma_multiply(0.85)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(7, 6))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(title).strong().size(10.5).color(Color32::WHITE));
                ui.add_space(3.0);
                body(ui);
            });
        });
}

fn pedal_box(
    ui: &mut egui::Ui,
    title: &str,
    theme: BossTheme,
    active_led: Option<bool>,
    max_width: f32,
    body: impl FnOnce(&mut egui::Ui),
) {
    let is_bypassed = active_led == Some(false);
    let border_col = if is_bypassed {
        Color32::from_gray(64)
    } else {
        theme.accent.gamma_multiply(0.9)
    };
    let bg_col = if is_bypassed {
        Color32::from_rgb(24, 25, 29)
    } else {
        theme.panel_bg
    };

    Frame::new()
        .fill(bg_col)
        .stroke(Stroke::new(1.3, border_col))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_max_width((max_width - 18.0).max(90.0));
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    if let Some(on) = active_led {
                        let (led_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                        let led_col = if on {
                            Color32::from_rgb(255, 70, 50)
                        } else {
                            Color32::from_gray(62)
                        };
                        ui.painter().circle_filled(led_rect.center(), 4.0, led_col);
                    }
                    ui.label(
                        RichText::new(title)
                            .strong()
                            .size(11.0)
                            .color(if is_bypassed {
                                Color32::from_gray(135)
                            } else {
                                Color32::WHITE
                            }),
                    );
                });
                ui.separator();
                body(ui);
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn pedal_box_with_header_switch(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    title: &str,
    theme: BossTheme,
    sw_param: Option<&EfxParameter>,
    max_width: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
    body: impl FnOnce(&mut egui::Ui, &mut HostUiContext<'_, Sc88Pro>),
) {
    let is_on = sw_param.map(|p| state.efx.params[usize::from(p.param_index - 1)] != 0);
    let is_bypassed = is_on == Some(false);
    let border_col = if is_bypassed {
        Color32::from_gray(64)
    } else {
        theme.accent.gamma_multiply(0.9)
    };
    let bg_col = if is_bypassed {
        Color32::from_rgb(24, 25, 29)
    } else {
        theme.panel_bg
    };

    Frame::new()
        .fill(bg_col)
        .stroke(Stroke::new(1.3, border_col))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_max_width((max_width - 18.0).max(90.0));
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    if let Some(on) = is_on {
                        let (led_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                        let led_col = if on {
                            Color32::from_rgb(255, 70, 50)
                        } else {
                            Color32::from_gray(62)
                        };
                        ui.painter().circle_filled(led_rect.center(), 4.0, led_col);
                    }
                    ui.label(
                        RichText::new(title)
                            .strong()
                            .size(11.0)
                            .color(if is_bypassed {
                                Color32::from_gray(135)
                            } else {
                                Color32::WHITE
                            }),
                    );
                    if let Some(sw) = sw_param {
                        let mut active = state.efx.params[usize::from(sw.param_index - 1)] != 0;
                        let lbl = if active { "ON" } else { "BYP" };
                        if ctx.learnable_toggle_button(
                            ui,
                            device,
                            Sc88ProParamId::EfxParam(sw.param_index),
                            &mut active,
                            lbl,
                            sw.default != 0,
                        ) {
                            ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                                param_index: sw.param_index,
                                value: u8::from(active),
                            });
                        }
                    }
                });
                ui.separator();
                body(ui, ctx);
            });
        });
}

/// Renders a unified compact stompbox body (switches on top; core knobs + divider + tone/out knobs).
#[allow(clippy::too_many_arguments)]
fn render_unified_stompbox_body(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    main_params: &[&EfxParameter],
    out_params: &[&EfxParameter],
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let discrete: Vec<&EfxParameter> = main_params
        .iter()
        .chain(out_params.iter())
        .copied()
        .filter(|p| !matches!(p.control_kind, EfxControlKind::Range))
        .collect();
    let main_knobs: Vec<&EfxParameter> = main_params
        .iter()
        .copied()
        .filter(|p| matches!(p.control_kind, EfxControlKind::Range))
        .collect();
    let out_knobs: Vec<&EfxParameter> = out_params
        .iter()
        .copied()
        .filter(|p| matches!(p.control_kind, EfxControlKind::Range))
        .collect();

    if !discrete.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for p in discrete {
                render_efx_control_compact(ui, device, state, algo_idx, p, accent, ctx);
            }
        });
        ui.add_space(4.0);
    }

    ui.horizontal_wrapped(|ui| {
        for p in &main_knobs {
            render_efx_knob_param(ui, device, state, p, &p.name, accent, 40.0, ctx);
        }
        if !main_knobs.is_empty() && !out_knobs.is_empty() {
            ui.separator();
        }
        let out_accent = boss_theme_out().accent;
        for p in &out_knobs {
            let short = match p.name.as_str() {
                "Low Gain" => "Low",
                "Hi Gain" => "High",
                other => other,
            };
            render_efx_knob_param(ui, device, state, p, short, out_accent, 40.0, ctx);
        }
    });
}

/// Structured body for `RT` (Rotary) modules inside Multi-FX & Parallel racks:
/// Speed/Sept/Pan/Level on top, Low Rotor (4) on Row 1, High Rotor (4) on Row 2.
fn render_rotary_module_body(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    params: &[&EfxParameter],
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let mut low_knobs = Vec::new();
    let mut hi_knobs = Vec::new();
    let mut other_discrete = Vec::new();
    let mut other_knobs = Vec::new();

    for &p in params {
        let short = strip_module_prefix(&p.name, "RT");
        if !matches!(p.control_kind, EfxControlKind::Range) {
            other_discrete.push((p, short));
        } else if short.starts_with("L ") || short.starts_with("Lo ") {
            low_knobs.push((p, short));
        } else if short.starts_with("H ") || short.starts_with("Hi ") {
            hi_knobs.push((p, short));
        } else {
            other_knobs.push((p, short));
        }
    }

    if !other_discrete.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (p, lbl) in &other_discrete {
                render_efx_control_compact_named(ui, device, state, algo_idx, p, lbl, accent, ctx);
            }
        });
        ui.add_space(3.0);
    }

    if !low_knobs.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (p, lbl) in &low_knobs {
                render_efx_knob_param(
                    ui,
                    device,
                    state,
                    p,
                    lbl,
                    Color32::from_rgb(100, 185, 248),
                    38.0,
                    ctx,
                );
            }
        });
    }
    if !hi_knobs.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (p, lbl) in &hi_knobs {
                render_efx_knob_param(ui, device, state, p, lbl, accent, 38.0, ctx);
            }
        });
    }
    if !other_knobs.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (p, lbl) in &other_knobs {
                render_efx_knob_param(
                    ui,
                    device,
                    state,
                    p,
                    lbl,
                    boss_theme_out().accent,
                    38.0,
                    ctx,
                );
            }
        });
    }
}

fn render_param_group(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    params: &[&EfxParameter],
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    render_param_group_stripped(ui, device, state, algo_idx, "", params, accent, ctx);
}

#[allow(clippy::too_many_arguments)]
fn render_param_group_stripped(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    prefix_to_strip: &str,
    params: &[&EfxParameter],
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let discrete: Vec<&EfxParameter> = params
        .iter()
        .copied()
        .filter(|p| !matches!(p.control_kind, EfxControlKind::Range))
        .collect();
    let continuous: Vec<&EfxParameter> = params
        .iter()
        .copied()
        .filter(|p| matches!(p.control_kind, EfxControlKind::Range))
        .collect();

    if !discrete.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for p in discrete {
                let short_lbl = strip_module_prefix(&p.name, prefix_to_strip);
                render_efx_control_compact_named(
                    ui, device, state, algo_idx, p, &short_lbl, accent, ctx,
                );
            }
        });
        if !continuous.is_empty() {
            ui.add_space(4.0);
        }
    }

    if !continuous.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for p in continuous {
                let short_lbl = strip_module_prefix(&p.name, prefix_to_strip);
                render_efx_knob_param(ui, device, state, p, &short_lbl, accent, 38.0, ctx);
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn render_efx_knob_param(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    param: &EfxParameter,
    label: &str,
    accent: Color32,
    diameter: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let slot = param.param_index;
    let param_id = Sc88ProParamId::EfxParam(slot);
    let mut val = state.efx.params[usize::from(slot - 1)].clamp(param.min, param.max);
    let disp = format_efx_value(param, val);
    let bipolar = is_efx_param_bipolar(param);
    let ctrl_tag = param
        .efx_control
        .map(|c| if c == 1 { "[C1]" } else { "[C2]" });

    if ctx.learnable_knob(
        ui,
        device,
        param_id,
        label,
        &mut val,
        param.min..=param.max,
        param.default,
        bipolar,
        accent,
        diameter,
        &disp,
        ctrl_tag,
    ) {
        ctx.push_cmd(Sc88ProCmd::SetEfxParam {
            param_index: slot,
            value: val,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn render_efx_vslider(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    param: &EfxParameter,
    label: &str,
    accent: Color32,
    height: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let slot = param.param_index;
    let param_id = Sc88ProParamId::EfxParam(slot);
    let mut val = state.efx.params[usize::from(slot - 1)].clamp(param.min, param.max);
    let disp = format_efx_value(param, val);
    let bipolar = is_efx_param_bipolar(param);

    if ctx.learnable_vslider(
        ui,
        device,
        param_id,
        label,
        &mut val,
        param.min..=param.max,
        param.default,
        bipolar,
        accent,
        height,
        &disp,
    ) {
        ctx.push_cmd(Sc88ProCmd::SetEfxParam {
            param_index: slot,
            value: val,
        });
    }
}

fn render_efx_control_compact(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    param: &EfxParameter,
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    render_efx_control_compact_named(ui, device, state, algo_idx, param, &param.name, accent, ctx);
}

#[allow(clippy::too_many_arguments)]
fn render_efx_control_compact_named(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    param: &EfxParameter,
    display_name: &str,
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let slot = param.param_index;
    let param_id = Sc88ProParamId::EfxParam(slot);
    let cur_val = state.efx.params[usize::from(slot - 1)];

    match param.control_kind {
        EfxControlKind::Range => {
            render_efx_knob_param(ui, device, state, param, display_name, accent, 38.0, ctx);
        }
        EfxControlKind::Enum => {
            let mut v = cur_val;
            let mut options: Vec<(u8, &str)> = param
                .enum_labels
                .as_ref()
                .map(|labels| {
                    let mut list: Vec<(u8, &str)> = labels
                        .iter()
                        .filter_map(|(k, lbl)| k.parse::<u8>().ok().map(|b| (b, lbl.as_str())))
                        .collect();
                    list.sort_by_key(|(b, _)| *b);
                    list
                })
                .unwrap_or_default();
            if options.is_empty() {
                options.push((cur_val, "Value"));
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{display_name}:"))
                        .size(11.0)
                        .color(Color32::from_gray(235)),
                );
                if ctx.learnable_combo(
                    ui,
                    device,
                    ("efx_hw_enum", algo_idx, param.param_index),
                    param_id,
                    &mut v,
                    &options,
                    param.default,
                    88.0,
                ) {
                    ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                        param_index: slot,
                        value: v,
                    });
                }
            });
        }
        EfxControlKind::Toggle => {
            let mut entries: Vec<(u8, &str)> = param
                .enum_labels
                .as_ref()
                .map(|labels| {
                    let mut v: Vec<(u8, &str)> = labels
                        .iter()
                        .filter_map(|(k, lbl)| k.parse::<u8>().ok().map(|b| (b, lbl.as_str())))
                        .collect();
                    v.sort_by_key(|(b, _)| *b);
                    v
                })
                .unwrap_or_else(|| vec![(0, "Off"), (1, "On")]);
            if entries.len() < 2 {
                entries = vec![(0, "Off"), (1, "On")];
            }
            let (off_byte, off_lbl) = entries[0];
            let (on_byte, on_lbl) = entries[1];
            let mut is_on = cur_val == on_byte;
            let def_on = param.default == on_byte;
            let lbl = format!("{display_name}: {}", if is_on { on_lbl } else { off_lbl });
            if ctx.learnable_toggle_button(ui, device, param_id, &mut is_on, &lbl, def_on) {
                ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                    param_index: slot,
                    value: if is_on { on_byte } else { off_byte },
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_efx_control_slot(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    title: &str,
    src_val: u8,
    depth_val: u8,
    src_id: Sc88ProParamId,
    depth_id: Sc88ProParamId,
    combo_width: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    ui.label(RichText::new(title).strong().size(11.5));
    let labels: Vec<(u8, String)> = (0u8..=97u8)
        .map(|c| (c, format_efx_control_source(c)))
        .collect();
    let options: Vec<(u8, &str)> = labels.iter().map(|(c, s)| (*c, s.as_str())).collect();
    let mut src = src_val;
    if ctx.learnable_combo(
        ui,
        device,
        ("efx_ctrl_src", title),
        src_id,
        &mut src,
        &options,
        0,
        combo_width,
    ) {
        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
            id: src_id,
            value: src,
        });
    }

    let mut depth = depth_val;
    let pct = ((f32::from(depth) - 64.0) * (100.0 / 63.0))
        .round()
        .clamp(-100.0, 100.0) as i32;
    let disp = format!("{pct:+}%");
    if ctx.learnable_knob(
        ui,
        device,
        depth_id,
        "Depth",
        &mut depth,
        0..=127,
        64,
        true,
        Color32::from_rgb(95, 175, 250),
        38.0,
        &disp,
        None,
    ) {
        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
            id: depth_id,
            value: depth,
        });
    }
}

// ---------------------------------------------------------------------------
// EQ Plot, Module Grouping & BOSS Color Palette Helpers
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn draw_parametric_eq_curve(
    ui: &mut egui::Ui,
    max_w: f32,
    low_g: u8,
    m1_f: u8,
    m1_g: u8,
    m2_f: u8,
    m2_g: u8,
    hi_g: u8,
) {
    let plot_w = ui.available_width().min(max_w).max(160.0);
    let desired = Vec2::new(plot_w, 68.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_gray(18));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_gray(58)),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink(8.0);
    let mid_y = inner.center().y;
    painter.line_segment(
        [Pos2::new(inner.left(), mid_y), Pos2::new(inner.right(), mid_y)],
        Stroke::new(1.0, Color32::from_gray(68)),
    );

    let db = |v: u8| ((f32::from(v) - 64.0) / 12.0).clamp(-1.0, 1.0);
    let g_lo = db(low_g);
    let g_m1 = db(m1_g);
    let g_m2 = db(m2_g);
    let g_hi = db(hi_g);
    let x_m1 = 0.18 + (f32::from(m1_f) / 127.0) * 0.62;
    let x_m2 = 0.18 + (f32::from(m2_f) / 127.0) * 0.62;

    let steps = 80;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let x = (i as f32) / (steps as f32);
        let lo_shelf = g_lo * (1.0 / (1.0 + ((x - 0.18) * 14.0).exp()));
        let hi_shelf = g_hi * (1.0 / (1.0 + ((0.82 - x) * 14.0).exp()));
        let bell1 = g_m1 * (-((x - x_m1) / 0.11).powi(2)).exp();
        let bell2 = g_m2 * (-((x - x_m2) / 0.11).powi(2)).exp();
        let y_norm = (lo_shelf + hi_shelf + bell1 + bell2).clamp(-1.0, 1.0);
        let px = inner.left() + x * inner.width();
        let py = mid_y - y_norm * (inner.height() * 0.45);
        pts.push(Pos2::new(px, py));
    }

    painter.add(egui::Shape::line(
        pts,
        Stroke::new(2.0, Color32::from_rgb(125, 224, 175)),
    ));
}

fn group_params_by_module_prefix<'a>(
    params: &'a [EfxParameter],
) -> Vec<(&'static str, Vec<&'a EfxParameter>)> {
    let mut groups: Vec<(&'static str, Vec<&'a EfxParameter>)> = Vec::new();
    for p in params {
        let key = detect_module_prefix(&p.name);
        if let Some(existing) = groups.iter_mut().find(|(k, _)| *k == key) {
            existing.1.push(p);
        } else {
            groups.push((key, vec![p]));
        }
    }
    groups
}

fn detect_module_prefix(name: &str) -> &'static str {
    if name.starts_with("OD1 ") {
        "OD1"
    } else if name.starts_with("OD2 ") {
        "OD2"
    } else if name.starts_with("Cmp ") {
        "Cmp"
    } else if name.starts_with("Wah ") {
        "Wah"
    } else if name.starts_with("AW ") {
        "AW"
    } else if name.starts_with("OD ") {
        "OD"
    } else if name.starts_with("DS ") {
        "DS"
    } else if name.starts_with("EH ") {
        "EH"
    } else if name.starts_with("RM ") {
        "RM"
    } else if name.starts_with("EQ ") {
        "EQ"
    } else if name.starts_with("PS ") {
        "PS"
    } else if name.starts_with("PH ") {
        "PH"
    } else if name.starts_with("CF ") {
        "CF"
    } else if name.starts_with("Cho ") {
        "Cho"
    } else if name.starts_with("FL ") {
        "FL"
    } else if name.starts_with("RT ") {
        "RT"
    } else if name.starts_with("TP ") {
        "TP"
    } else if name.starts_with("Dly ") {
        "Dly"
    } else {
        "OUT"
    }
}

fn strip_module_prefix(name: &str, prefix: &str) -> String {
    if !prefix.is_empty() && prefix != "OUT" {
        let with_space = format!("{prefix} ");
        if let Some(rest) = name.strip_prefix(&with_space) {
            return rest.to_string();
        }
    }
    name.to_string()
}

// Iconic BOSS compact pedal color palette
const fn boss_theme_od() -> BossTheme {
    // BOSS SD-1 / OD-1 Super OverDrive (Golden Yellow)
    BossTheme {
        panel_bg: Color32::from_rgb(66, 54, 16),
        accent: Color32::from_rgb(252, 206, 54),
    }
}
const fn boss_theme_ds() -> BossTheme {
    // BOSS DS-1 Distortion (Burnt Orange)
    BossTheme {
        panel_bg: Color32::from_rgb(74, 34, 16),
        accent: Color32::from_rgb(255, 128, 48),
    }
}
const fn boss_theme_comp() -> BossTheme {
    // BOSS CS-3 Compression Sustainer (Royal Steel Blue)
    BossTheme {
        panel_bg: Color32::from_rgb(22, 42, 74),
        accent: Color32::from_rgb(105, 178, 255),
    }
}
const fn boss_theme_chorus() -> BossTheme {
    // BOSS CE-2 / CE-5 Chorus Ensemble (Sky Blue)
    BossTheme {
        panel_bg: Color32::from_rgb(20, 52, 76),
        accent: Color32::from_rgb(92, 204, 255),
    }
}
const fn boss_theme_flanger() -> BossTheme {
    // BOSS BF-2 Flanger (Magenta-Purple)
    BossTheme {
        panel_bg: Color32::from_rgb(60, 24, 66),
        accent: Color32::from_rgb(228, 114, 246),
    }
}
const fn boss_theme_phaser() -> BossTheme {
    // BOSS PH-2 Super Phaser (Emerald Green)
    BossTheme {
        panel_bg: Color32::from_rgb(18, 56, 40),
        accent: Color32::from_rgb(82, 224, 152),
    }
}
const fn boss_theme_wah() -> BossTheme {
    // BOSS AW-2 Auto Wah (Olive-Lime)
    BossTheme {
        panel_bg: Color32::from_rgb(42, 56, 20),
        accent: Color32::from_rgb(176, 226, 86),
    }
}
const fn boss_theme_trem() -> BossTheme {
    // BOSS TR-2 / PN-2 Tremolo Pan (Deep Teal)
    BossTheme {
        panel_bg: Color32::from_rgb(18, 54, 56),
        accent: Color32::from_rgb(78, 218, 210),
    }
}
const fn boss_theme_delay() -> BossTheme {
    // BOSS DD-3 / DD-5 Digital Delay (Cool Ice-Silver Slate)
    BossTheme {
        panel_bg: Color32::from_rgb(40, 48, 60),
        accent: Color32::from_rgb(192, 216, 244),
    }
}
const fn boss_theme_reverb() -> BossTheme {
    // BOSS RV-3 Digital Reverb (Gunmetal Indigo-Slate)
    BossTheme {
        panel_bg: Color32::from_rgb(32, 38, 60),
        accent: Color32::from_rgb(148, 182, 242),
    }
}
const fn boss_theme_pitch() -> BossTheme {
    // BOSS PS-2 Digital Pitch Shifter (Cobalt Indigo)
    BossTheme {
        panel_bg: Color32::from_rgb(30, 34, 76),
        accent: Color32::from_rgb(140, 168, 255),
    }
}
const fn boss_theme_eq() -> BossTheme {
    // BOSS GE-7 / PQ-4 Equalizer (Charcoal Studio Slate)
    BossTheme {
        panel_bg: Color32::from_rgb(38, 43, 48),
        accent: Color32::from_rgb(132, 222, 178),
    }
}
const fn boss_theme_enhancer() -> BossTheme {
    // BOSS EH-2 Enhancer (Seafoam Slate)
    BossTheme {
        panel_bg: Color32::from_rgb(24, 50, 52),
        accent: Color32::from_rgb(118, 224, 212),
    }
}
const fn boss_theme_crimson() -> BossTheme {
    // BOSS PW-2 / Ring Mod / Humanizer (Deep Crimson-Berry)
    BossTheme {
        panel_bg: Color32::from_rgb(68, 24, 42),
        accent: Color32::from_rgb(246, 108, 152),
    }
}
const fn boss_theme_rotary() -> BossTheme {
    // BOSS RT-20 Rotary Ensemble (Leslie Mahogany)
    BossTheme {
        panel_bg: Color32::from_rgb(58, 30, 40),
        accent: Color32::from_rgb(235, 146, 126),
    }
}
const fn boss_theme_lofi() -> BossTheme {
    // Roland RSS / Lo-Fi (Vintage Amber-Bronze)
    BossTheme {
        panel_bg: Color32::from_rgb(56, 40, 24),
        accent: Color32::from_rgb(236, 178, 102),
    }
}
const fn boss_theme_out() -> BossTheme {
    // Studio Output / Master (Graphite + Gold trim)
    BossTheme {
        panel_bg: Color32::from_rgb(32, 34, 38),
        accent: Color32::from_rgb(238, 196, 86),
    }
}

fn module_boss_theme(key: &str) -> (&'static str, BossTheme) {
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

fn single_effect_boss_theme(algo: &EfxAlgorithm) -> BossTheme {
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

fn family_accent(family: &str) -> Color32 {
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

fn short_efx_group(algo: &EfxAlgorithm) -> &'static str {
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

fn is_post_eq_or_output(name: &str) -> bool {
    matches!(
        name,
        "Low Gain" | "Hi Gain" | "Balance" | "Pan" | "EFX Pan" | "Level"
    )
}

fn is_efx_param_bipolar(param: &EfxParameter) -> bool {
    matches!(
        param.display_formula.as_deref(),
        Some("value - 64" | "(value - 64) * 2" | "pan_l63_r63" | "balance_d_e" | "balance_a_b")
    )
}

fn format_efx_control_source(code: u8) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn efx_value_formatter_uses_tables_and_formulas() {
        let cat = catalog();
        let phaser = cat.find_efx_by_type(0x01, 0x20).unwrap();
        let manual = &phaser.parameters[0];
        assert_eq!(format_efx_value(manual, manual.default), "620 Hz");

        let eq = cat.find_efx_by_type(0x01, 0x00).unwrap();
        let low_gain = &eq.parameters[1];
        assert_eq!(format_efx_value(low_gain, low_gain.default), "+5 dB");
    }

    #[test]
    fn every_efx_algorithm_belongs_to_ui_family_and_preserves_all_params() {
        let cat = catalog();
        for algo in &cat.efx.algorithms {
            let fam = short_efx_group(algo);
            assert!(
                EFX_FAMILIES.contains(&fam),
                "EFX {} ({}) mapped to unlisted family {fam:?}",
                algo.index,
                algo.name
            );
            let grouped = group_params_by_module_prefix(&algo.parameters);
            let grouped_count: usize = grouped.iter().map(|(_, ps)| ps.len()).sum();
            assert_eq!(
                grouped_count,
                algo.parameters.len(),
                "EFX {} ({}) lost parameters during module grouping",
                algo.index,
                algo.name
            );
        }
    }

    #[test]
    fn pack_card_rows_respects_viewport_width_and_preserves_order() {
        let widths = [118.0, 186.0, 186.0, 118.0, 106.0];
        let wide = pack_card_rows(&widths, 760.0, 6.0);
        assert_eq!(wide, vec![0..5]);

        let med = pack_card_rows(&widths, 520.0, 6.0);
        assert_eq!(med, vec![0..3, 3..5]);
        for row in &med {
            if row.len() > 1 {
                let total: f32 =
                    row.clone().map(|i| widths[i]).sum::<f32>() + 6.0 * (row.len() - 1) as f32;
                assert!(total <= 520.0, "row {row:?} exceeded width: {total}");
            }
        }

        let narrow = pack_card_rows(&widths, 100.0, 6.0);
        assert_eq!(narrow, vec![0..1, 1..2, 2..3, 3..4, 4..5]);
    }
}
