//! Hardware-inspired Insertion Effect (EFX) editor driven strictly by
//! `data/sc88pro/efx.json`.
//!
//! Features:
//! - Strict family / algorithm sync with `state.efx.(type_msb, type_lsb)` plus `◀`/`▶` stepping
//! - BOSS compact-pedal inspired enamel panel fills that dim when a pedal stage is bypassed
//! - Interactive draggable pedalboard canvas: every effect panel can be dragged by its
//!   `⠿` header bar into any position (with 8px grid snapping, z-order bring-to-front,
//!   live signal-chain patch cables, and a one-click `Reset Layout` button)
//! - Exact measured-size auto-layout guaranteeing zero overlapping controls or panels

use std::collections::HashMap;
use std::sync::OnceLock;

use egui::{
    Color32, CornerRadius, CursorIcon, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use midi_host_core::{subdivision_ms, NoteSubdivision};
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

/// Persistent per-algorithm draggable panel positions & measured sizes.
#[derive(Clone, Debug, Default)]
pub(crate) struct EfxPanelBoard {
    pub(crate) layouts: HashMap<(u8, u8), AlgoBoardState>,
}

/// Layout state for one EFX algorithm's pedalboard canvas.
#[derive(Clone, Debug, Default)]
pub(crate) struct AlgoBoardState {
    pub(crate) positions: Vec<Pos2>,
    pub(crate) measured_sizes: Vec<Vec2>,
    pub(crate) z_order: Vec<usize>,
    pub(crate) user_arranged: bool,
    pub(crate) last_auto_width: f32,
}

impl AlgoBoardState {
    fn ensure_panels(&mut self, count: usize, initial_sizes: &[Vec2], max_w: f32, gap_x: f32) {
        if self.positions.len() != count || self.measured_sizes.len() != count {
            self.measured_sizes = initial_sizes.to_vec();
            self.z_order = (0..count).collect();
            self.user_arranged = false;
            self.recompute_auto_layout(max_w, gap_x, 10.0);
        } else if !self.user_arranged && (self.last_auto_width - max_w).abs() > 2.0 {
            self.recompute_auto_layout(max_w, gap_x, 10.0);
        }
    }

    fn recompute_auto_layout(&mut self, max_w: f32, gap_x: f32, gap_y: f32) {
        let count = self.measured_sizes.len();
        self.positions.resize(count, Pos2::ZERO);
        let mut x = 0.0f32;
        let mut y = 0.0f32;
        let mut row_h = 0.0f32;

        for i in 0..count {
            let sz = self.measured_sizes[i];
            if x > 0.0 && x + sz.x > max_w {
                x = 0.0;
                y += row_h + gap_y;
                row_h = 0.0;
            }
            self.positions[i] = Pos2::new(x, y);
            x += sz.x + gap_x;
            row_h = row_h.max(sz.y);
        }
        self.last_auto_width = max_w;
    }

    fn bring_to_front(&mut self, idx: usize) {
        if let Some(pos) = self.z_order.iter().position(|&k| k == idx) {
            self.z_order.remove(pos);
            self.z_order.push(idx);
        }
    }
}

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
        let compact_viewport = ui.available_height() < 260.0 || ui.available_width() < 600.0;

        let render_efx_family_bar =
            |ui: &mut egui::Ui, efx_search: &mut String, ctx: &mut HostUiContext<'_, Sc88Pro>| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("EFX:").strong());

                    let cur_pos: usize = active_algo.map_or(0, |a| usize::from(a.index));
                    let total_slots = cat.efx.algorithms.len() + 1;
                    if ui
                        .button("<")
                        .on_hover_text("Previous EFX algorithm")
                        .clicked()
                    {
                        let next_pos = if cur_pos == 0 {
                            total_slots - 1
                        } else {
                            cur_pos - 1
                        };
                        efx_search.clear();
                        select_efx_by_slot(next_pos, ctx);
                    }
                    if ui
                        .button(">")
                        .on_hover_text("Next EFX algorithm")
                        .clicked()
                    {
                        let next_pos = (cur_pos + 1) % total_slots;
                        efx_search.clear();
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
                        efx_search.clear();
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
                            efx_search.clear();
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
                        egui::TextEdit::singleline(efx_search)
                            .hint_text("Search EFX...")
                            .desired_width(130.0),
                    );
                    if searching && ui.button("X").clicked() {
                        efx_search.clear();
                    }
                });
                ui.separator();
            };

        if !compact_viewport {
            // 1. Pinned compact Effect Family selector + Prev/Next stepper + Search bar
            render_efx_family_bar(ui, &mut self.efx_search, ctx);
        }

        let viewport_w = (ui.available_width() - 14.0).max(260.0);

        egui::ScrollArea::both()
            .id_salt("efx_hardware_scroll")
            .min_scrolled_height(48.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                if compact_viewport {
                    render_efx_family_bar(ui, &mut self.efx_search, ctx);
                }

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
                                            RichText::new(lbl)
                                                .strong()
                                                .size(11.5)
                                                .color(Color32::WHITE),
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
                    let board_state = self
                        .efx_board
                        .layouts
                        .entry((algo.type_msb, algo.type_lsb))
                        .or_default();
                    ui.push_id(("efx_hw_faceplate", algo.type_msb, algo.type_lsb), |ui| {
                        render_efx_hardware_faceplate(
                            ui,
                            device,
                            &state,
                            algo,
                            rack_inner_w,
                            board_state,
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
                                "Click any Effect Family above or use < / > to engage an \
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
// Draggable Pedalboard Canvas Engine
// ---------------------------------------------------------------------------

enum PanelBody<'a> {
    ParamGroup {
        params: Vec<&'a EfxParameter>,
        strip_prefix: &'static str,
    },
    UnifiedStompbox {
        main: Vec<&'a EfxParameter>,
        out: Vec<&'a EfxParameter>,
    },
    RotaryModule {
        params: Vec<&'a EfxParameter>,
    },
    EqShelfBand {
        freq: Option<&'a EfxParameter>,
        gain: Option<&'a EfxParameter>,
    },
    EqMidBand {
        q: Option<&'a EfxParameter>,
        freq: Option<&'a EfxParameter>,
        gain: Option<&'a EfxParameter>,
    },
    SingleKnob {
        param: Option<&'a EfxParameter>,
        label: &'static str,
    },
    SpectrumBands {
        algo: &'a EfxAlgorithm,
    },
    SpectrumOut {
        width: Option<&'a EfxParameter>,
        pan: Option<&'a EfxParameter>,
        level: Option<&'a EfxParameter>,
    },
    MultiTapMatrix {
        times: Vec<&'a EfxParameter>,
        levels: Vec<&'a EfxParameter>,
    },
}

struct BoardPanel<'a> {
    title: String,
    theme: BossTheme,
    header_switch: Option<&'a EfxParameter>,
    static_led: Option<bool>,
    max_width: f32,
    est_size: Vec2,
    body: PanelBody<'a>,
}

/// Renders a hardware rack header with a `Reset Layout` button and an interactive
/// draggable pedalboard canvas where every panel can be dragged into position.
#[allow(clippy::too_many_arguments)]
fn render_draggable_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_title: &str,
    rack_accent: Color32,
    rack_w: f32,
    draw_chain_cables: bool,
    board: &mut AlgoBoardState,
    panels: Vec<BoardPanel<'_>>,
    top_banner: impl FnOnce(&mut egui::Ui),
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let gap_x = if draw_chain_cables { 24.0 } else { 10.0 };
    let gap_y = 10.0;
    let initial_sizes: Vec<Vec2> = panels.iter().map(|p| p.est_size).collect();
    board.ensure_panels(panels.len(), &initial_sizes, rack_w, gap_x);

    Frame::new()
        .fill(Color32::from_rgb(20, 23, 28))
        .stroke(Stroke::new(1.1, rack_accent.gamma_multiply(0.65)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            // Rack header bar + drag hint + Reset Layout button
            ui.horizontal_wrapped(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(5.0, 14.0), Sense::hover());
                ui.painter()
                    .rect_filled(dot_rect, CornerRadius::same(2), rack_accent);
                ui.label(
                    RichText::new(rack_title)
                        .strong()
                        .size(11.5)
                        .color(rack_accent),
                );
                if panels.len() > 1 {
                    ui.separator();
                    ui.label(
                        RichText::new("Drag :: headers to arrange")
                            .size(10.5)
                            .weak(),
                    );
                    let reset_btn = if board.user_arranged {
                        egui::Button::new(
                            RichText::new("Reset Layout")
                                .size(10.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(45, 78, 122))
                    } else {
                        egui::Button::new(RichText::new("Auto-Arrange").size(10.5))
                    };
                    if ui
                        .add(reset_btn)
                        .on_hover_text("Snap all effect panels back into clean rows")
                        .clicked()
                    {
                        board.user_arranged = false;
                        board.recompute_auto_layout(rack_w, gap_x, gap_y);
                    }
                }
            });

            ui.add_space(4.0);
            top_banner(ui);

            // Compute canvas bounding rect enclosing all panels
            let mut max_x = if panels.len() > 1 {
                (rack_w - 18.0).max(200.0)
            } else {
                rack_w.min(200.0)
            };
            let mut max_y = 110.0f32;
            for i in 0..panels.len() {
                let pos = board.positions[i];
                let sz = board.measured_sizes[i];
                max_x = max_x.max(pos.x + sz.x + 6.0);
                max_y = max_y.max(pos.y + sz.y + 6.0);
            }
            let canvas_size = Vec2::new(max_x, max_y);
            let (canvas_rect, _) = ui.allocate_exact_size(canvas_size, Sense::hover());

            // Subtle pedalboard dot grid when user is arranging multiple panels
            if panels.len() > 1 {
                let painter = ui.painter_at(canvas_rect);
                let grid_col = Color32::from_rgba_unmultiplied(120, 132, 152, 24);
                let step = 24.0;
                let mut gx = canvas_rect.left() + step;
                while gx < canvas_rect.right() {
                    let mut gy = canvas_rect.top() + step;
                    while gy < canvas_rect.bottom() {
                        painter.circle_filled(Pos2::new(gx, gy), 1.0, grid_col);
                        gy += step;
                    }
                    gx += step;
                }

                // Draw signal-chain patch cables between consecutive stages on Series/Multi boards
                if draw_chain_cables && panels.len() >= 2 {
                    let cable_stroke = Stroke::new(2.0, Color32::from_rgb(125, 138, 160));
                    for i in 0..(panels.len() - 1) {
                        let a_pos = canvas_rect.min + board.positions[i].to_vec2();
                        let a_sz = board.measured_sizes[i];
                        let b_pos = canvas_rect.min + board.positions[i + 1].to_vec2();
                        let b_sz = board.measured_sizes[i + 1];

                        let start = Pos2::new(a_pos.x + a_sz.x, a_pos.y + a_sz.y * 0.5);
                        let end = Pos2::new(b_pos.x, b_pos.y + b_sz.y * 0.5);

                        if (start.y - end.y).abs() < 40.0 && end.x >= start.x - 4.0 {
                            // Same row, left-to-right: crisp straight arrow
                            painter.line_segment([start, end], cable_stroke);
                            draw_arrowhead(&painter, end, Vec2::new(1.0, 0.0), cable_stroke.color);
                        } else {
                            // Wrapped or dragged out of order: route cleanly around panel boxes
                            let mid_y = if (start.y - end.y).abs() < 40.0 {
                                // Both on same row with stage i+1 to the left: route below both
                                (a_pos.y + a_sz.y).max(b_pos.y + b_sz.y) + 8.0
                            } else {
                                0.5 * (start.y + end.y)
                            };
                            let p1 = Pos2::new(start.x + 10.0, start.y);
                            let p2 = Pos2::new(start.x + 10.0, mid_y);
                            let p3 = Pos2::new((end.x - 10.0).max(canvas_rect.left() + 2.0), mid_y);
                            let p4 = Pos2::new(p3.x, end.y);
                            painter.add(egui::Shape::line(
                                vec![start, p1, p2, p3, p4, end],
                                cable_stroke,
                            ));
                            draw_arrowhead(&painter, end, Vec2::new(1.0, 0.0), cable_stroke.color);
                        }
                    }
                }
            }

            // Render panels in z-order (frontmost drawn last so it receives clicks first).
            // IMPORTANT: Use `UiBuilder::id(...)` (explicit persistent Id) rather than
            // `id_salt(...)`, because `id_salt` mixes `parent.next_auto_id_salt` (the loop
            // iteration index) into `unique_id`, which would change a panel's widget IDs
            // and cancel active drags the moment `bring_to_front` reorders `z_order`.
            let order = board.z_order.clone();
            let mut dragged_idx: Option<(usize, bool, Vec2, bool)> = None;
            let mut clicked_front_idx: Option<usize> = None;
            let mut size_changed = false;

            for idx in order {
                let panel = &panels[idx];
                let top_left = canvas_rect.min + board.positions[idx].to_vec2();
                let child_rect = Rect::from_min_size(
                    top_left,
                    Vec2::new(panel.max_width.max(96.0), 1400.0),
                );
                let panel_id =
                    ui.make_persistent_id(("efx_board_panel", algo.type_msb, algo.type_lsb, idx));

                let mut child_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(child_rect)
                        .scope_id(panel_id),
                );

                let (frame_rect, drag_started, drag_delta, drag_stopped, pressed_inside) =
                    render_board_panel(
                        &mut child_ui,
                        device,
                        state,
                        algo.index,
                        panel,
                        board.measured_sizes[idx].x,
                        panels.len() > 1,
                        ctx,
                    );

                let actual_size = frame_rect.size();
                if (actual_size.x - board.measured_sizes[idx].x).abs() > 1.5
                    || (actual_size.y - board.measured_sizes[idx].y).abs() > 1.5
                {
                    board.measured_sizes[idx] = actual_size;
                    size_changed = true;
                }

                if pressed_inside {
                    clicked_front_idx = Some(idx);
                }
                if drag_started || drag_delta != Vec2::ZERO || drag_stopped {
                    dragged_idx = Some((idx, drag_started, drag_delta, drag_stopped));
                }
            }

            // Apply drag movement & 8px grid snap on release (or bring clicked panel to front)
            if let Some((idx, started, delta, stopped)) = dragged_idx {
                if started {
                    board.bring_to_front(idx);
                }
                if delta != Vec2::ZERO {
                    board.user_arranged = true;
                    board.bring_to_front(idx);
                    board.positions[idx].x = (board.positions[idx].x + delta.x).max(0.0);
                    board.positions[idx].y = (board.positions[idx].y + delta.y).max(0.0);
                }
                if stopped && board.user_arranged {
                    board.positions[idx].x = (board.positions[idx].x / 8.0).round() * 8.0;
                    board.positions[idx].y = (board.positions[idx].y / 8.0).round() * 8.0;
                }
                ui.ctx().request_repaint();
            } else if let Some(idx) = clicked_front_idx {
                if panels.len() > 1 && board.z_order.last() != Some(&idx) {
                    board.bring_to_front(idx);
                    ui.ctx().request_repaint();
                }
            } else if size_changed && !board.user_arranged {
                // First frame measured exact sizes -> immediately snap into zero-overlap layout
                board.recompute_auto_layout(rack_w, gap_x, gap_y);
                ui.ctx().request_repaint();
            }
        });
}

fn draw_arrowhead(painter: &egui::Painter, tip: Pos2, dir: Vec2, color: Color32) {
    let d = dir.normalized();
    let perp = Vec2::new(-d.y, d.x);
    let p1 = tip - d * 6.0 + perp * 3.5;
    let p2 = tip - d * 6.0 - perp * 3.5;
    painter.add(egui::Shape::convex_polygon(
        vec![tip, p1, p2],
        color,
        Stroke::NONE,
    ));
}

#[allow(clippy::too_many_arguments)]
fn render_board_panel(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    panel: &BoardPanel<'_>,
    known_panel_width: f32,
    draggable: bool,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) -> (Rect, bool, Vec2, bool, bool) {
    let sw_on = panel
        .header_switch
        .map(|p| state.efx.params[usize::from(p.param_index - 1)] != 0);
    let led_state = sw_on.or(panel.static_led);
    let is_bypassed = led_state == Some(false);

    let drag_id = ui.make_persistent_id("panel_header_drag");
    let is_currently_dragged = draggable && ui.ctx().is_being_dragged(drag_id);

    let border_col = if is_currently_dragged {
        Color32::WHITE
    } else if is_bypassed {
        Color32::from_gray(64)
    } else {
        panel.theme.accent.gamma_multiply(0.92)
    };
    let border_width = if is_currently_dragged { 1.8 } else { 1.3 };
    let bg_col = if is_bypassed {
        Color32::from_rgb(24, 25, 29)
    } else {
        panel.theme.panel_bg
    };

    let mut drag_started = false;
    let mut drag_delta = Vec2::ZERO;
    let mut drag_stopped = false;

    let frame_resp = Frame::new()
        .fill(bg_col)
        .stroke(Stroke::new(border_width, border_col))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            let max_inner_w = (panel.max_width - 18.0).max(86.0);
            ui.set_max_width(max_inner_w);
            ui.vertical(|ui| {
                // Header strip: grip handle + LED + title (entire strip draggable) + optional bypass toggle
                let header_left = ui.cursor().left();
                let mut drag_right_limit = header_left + (known_panel_width - 18.0).clamp(60.0, max_inner_w);
                let header_row = ui.horizontal(|ui| {
                    if draggable {
                        let (grip_rect, _) =
                            ui.allocate_exact_size(Vec2::new(14.0, 16.0), Sense::hover());
                        ui.painter().text(
                            grip_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "::",
                            egui::FontId::proportional(12.0),
                            if is_currently_dragged {
                                Color32::WHITE
                            } else {
                                Color32::from_gray(195)
                            },
                        );
                    }

                    if let Some(on) = led_state {
                        let (led_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                        let led_col = if on {
                            Color32::from_rgb(255, 70, 50)
                        } else {
                            Color32::from_gray(62)
                        };
                        ui.painter().circle_filled(led_rect.center(), 4.0, led_col);
                    }

                    let title_text = RichText::new(&panel.title).strong().size(11.0).color(
                        if is_bypassed {
                            Color32::from_gray(135)
                        } else {
                            Color32::WHITE
                        },
                    );
                    let title_resp = ui.add(egui::Label::new(title_text).selectable(false));

                    if let Some(sw) = panel.header_switch {
                        // Stop the drag bar cleanly before the ON/BYP toggle button
                        drag_right_limit = title_resp.rect.right().max(header_left + 40.0);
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
                    } else {
                        drag_right_limit = drag_right_limit.max(title_resp.rect.right());
                    }
                });

                if draggable {
                    let row_rect = header_row.response.rect;
                    let drag_rect = Rect::from_min_max(
                        Pos2::new(row_rect.left() - 2.0, row_rect.top() - 2.0),
                        Pos2::new(
                            drag_right_limit.max(row_rect.left() + 40.0),
                            row_rect.bottom() + 2.0,
                        ),
                    );
                    let drag_resp = ui.interact(drag_rect, drag_id, Sense::drag());
                    let is_dragged = drag_resp.dragged();
                    if drag_resp.hovered() || is_dragged {
                        ui.painter().rect_filled(
                            drag_rect,
                            CornerRadius::same(3),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                        );
                    }
                    let drag_resp = drag_resp.on_hover_cursor(if is_dragged {
                        CursorIcon::Grabbing
                    } else {
                        CursorIcon::Grab
                    });
                    if drag_resp.drag_started() {
                        drag_started = true;
                    }
                    if drag_resp.dragged() {
                        drag_delta += drag_resp.drag_delta();
                    }
                    if drag_resp.drag_stopped() {
                        drag_stopped = true;
                    }
                }

                ui.separator();

                match &panel.body {
                    PanelBody::ParamGroup {
                        params,
                        strip_prefix,
                    } => {
                        render_param_group_stripped(
                            ui,
                            device,
                            state,
                            algo_idx,
                            strip_prefix,
                            params,
                            panel.theme.accent,
                            ctx,
                        );
                    }
                    PanelBody::UnifiedStompbox { main, out } => {
                        render_unified_stompbox_body(
                            ui,
                            device,
                            state,
                            algo_idx,
                            main,
                            out,
                            panel.theme.accent,
                            ctx,
                        );
                    }
                    PanelBody::RotaryModule { params } => {
                        render_rotary_module_body(
                            ui,
                            device,
                            state,
                            algo_idx,
                            params,
                            panel.theme.accent,
                            ctx,
                        );
                    }
                    PanelBody::EqShelfBand { freq, gain } => {
                        if let Some(p) = freq {
                            render_eq_freq_toggle(ui, device, state, p, ctx);
                            ui.add_space(4.0);
                        }
                        if let Some(p) = gain {
                            render_efx_knob_param(
                                ui,
                                device,
                                state,
                                p,
                                "Gain",
                                panel.theme.accent,
                                40.0,
                                ctx,
                            );
                        }
                    }
                    PanelBody::EqMidBand { q, freq, gain } => {
                        if let Some(p) = q {
                            render_eq_q_combo(ui, device, state, algo_idx, p, ctx);
                            ui.add_space(4.0);
                        }
                        ui.horizontal(|ui| {
                            if let Some(p) = freq {
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    "Freq",
                                    panel.theme.accent,
                                    40.0,
                                    ctx,
                                );
                            }
                            if let Some(p) = gain {
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    "Gain",
                                    panel.theme.accent,
                                    40.0,
                                    ctx,
                                );
                            }
                        });
                    }
                    PanelBody::SingleKnob { param, label } => {
                        if let Some(p) = param {
                            render_efx_knob_param(
                                ui,
                                device,
                                state,
                                p,
                                label,
                                panel.theme.accent,
                                40.0,
                                ctx,
                            );
                        }
                    }
                    PanelBody::SpectrumBands { algo } => {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            for (i, &freq_lbl) in SPECTRUM_BAND_LABELS.iter().enumerate() {
                                let name = format!("Band {}", i + 1);
                                if let Some(p) = algo.parameters.iter().find(|p| p.name == name) {
                                    render_efx_vslider(
                                        ui,
                                        device,
                                        state,
                                        p,
                                        freq_lbl,
                                        panel.theme.accent,
                                        106.0,
                                        ctx,
                                    );
                                }
                            }
                        });
                    }
                    PanelBody::SpectrumOut { width, pan, level } => {
                        if let Some(p) = width {
                            render_efx_control_compact(
                                ui,
                                device,
                                state,
                                algo_idx,
                                p,
                                panel.theme.accent,
                                ctx,
                            );
                            ui.add_space(4.0);
                        }
                        ui.horizontal(|ui| {
                            if let Some(p) = pan {
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    "Pan",
                                    panel.theme.accent,
                                    40.0,
                                    ctx,
                                );
                            }
                            if let Some(p) = level {
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    "Level",
                                    panel.theme.accent,
                                    40.0,
                                    ctx,
                                );
                            }
                        });
                    }
                    PanelBody::MultiTapMatrix { times, levels } => {
                        ui.horizontal(|ui| {
                            for p in times {
                                let lbl = p.name.replace("Dly ", "");
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    &lbl,
                                    panel.theme.accent,
                                    38.0,
                                    ctx,
                                );
                            }
                        });
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            for p in levels {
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
                    }
                }
            });
        });

    let rect = frame_resp.response.rect;
    let press_pos = if egui::Popup::is_any_open(ui.ctx()) {
        None
    } else {
        ui.input(|i| i.pointer.primary_pressed().then(|| i.pointer.interact_pos()).flatten())
    };
    let pressed_inside = press_pos.is_some_and(|pos| {
        rect.contains(pos) && ui.ctx().memory(|m| m.layer_id_at(pos)) == Some(ui.layer_id())
    });
    (rect, drag_started, drag_delta, drag_stopped, pressed_inside)
}

/// Compact toggle button for Stereo-EQ Low/Hi Shelf frequency (`"200 Hz"` / `"400 Hz"`).
fn render_eq_freq_toggle(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    param: &EfxParameter,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let slot = param.param_index;
    let param_id = Sc88ProParamId::EfxParam(slot);
    let cur_val = state.efx.params[usize::from(slot - 1)];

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
        .unwrap_or_else(|| vec![(0, "Low"), (1, "High")]);
    if entries.len() < 2 {
        entries = vec![(0, "Low"), (1, "High")];
    }
    let (off_byte, off_lbl) = entries[0];
    let (on_byte, on_lbl) = entries[1];
    let mut is_on = cur_val == on_byte;
    let def_on = param.default == on_byte;
    let unit = param.unit.as_deref().unwrap_or("");
    let lbl = if unit.is_empty() {
        if is_on { on_lbl } else { off_lbl }.to_string()
    } else {
        format!("{} {unit}", if is_on { on_lbl } else { off_lbl })
    };
    if ctx.learnable_toggle_button(ui, device, param_id, &mut is_on, &lbl, def_on) {
        ctx.push_cmd(Sc88ProCmd::SetEfxParam {
            param_index: slot,
            value: if is_on { on_byte } else { off_byte },
        });
    }
}

/// Compact Q selector combo for Stereo-EQ Mid 1 / Mid 2 bands.
fn render_eq_q_combo(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    param: &EfxParameter,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let slot = param.param_index;
    let param_id = Sc88ProParamId::EfxParam(slot);
    let mut v = state.efx.params[usize::from(slot - 1)];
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
        options.push((v, "1.0"));
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Q:").size(11.0).color(Color32::from_gray(235)));
        if ctx.learnable_combo(
            ui,
            device,
            ("efx_eq_q", algo_idx, param.param_index),
            param_id,
            &mut v,
            &options,
            param.default,
            58.0,
        ) {
            ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                param_index: slot,
                value: v,
            });
        }
    });
}

// ---------------------------------------------------------------------------
// Hardware Topology Dispatch & Panel Builders (All 64 Algorithms)
// ---------------------------------------------------------------------------

fn render_efx_hardware_faceplate(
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

/// 01: Stereo-EQ (`01 00`) — Compact EQ curve matched to 5 draggable EQ band strips.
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
    let low_f = state.efx.params[0];
    let low_g = state.efx.params[1];
    let hi_f = state.efx.params[2];
    let hi_g = state.efx.params[3];
    let m1_f = state.efx.params[4];
    let m1_q = state.efx.params[5];
    let m1_g = state.efx.params[6];
    let m2_f = state.efx.params[7];
    let m2_q = state.efx.params[8];
    let m2_g = state.efx.params[9];

    let panels = vec![
        BoardPanel {
            title: "LOW SHELF".to_string(),
            theme: BossTheme {
                panel_bg: Color32::from_rgb(24, 42, 58),
                accent: Color32::from_rgb(95, 195, 250),
            },
            header_switch: None,
            static_led: None,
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
            static_led: None,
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
            static_led: None,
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
            static_led: None,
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
            static_led: None,
            max_width: 120.0,
            est_size: Vec2::new(108.0, 154.0),
            body: PanelBody::SingleKnob {
                param: find("Level"),
                label: "Level",
            },
        },
    ];

    // Match EQ plot width cleanly to the compact EQ band strip (~720px max, never full 1200px)
    let curve_w = rack_w.min(720.0);
    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        "01: STEREO-EQ — 4-BAND PARAMETRIC EQUALIZER",
        boss_theme_eq().accent,
        rack_w,
        false,
        board,
        panels,
        |ui| {
            draw_parametric_eq_curve(
                ui, curve_w, low_f, low_g, m1_f, m1_q, m1_g, m2_f, m2_q, m2_g, hi_f, hi_g,
            );
            ui.add_space(6.0);
        },
        ctx,
    );
}

/// 02: Spectrum (`01 01`) — BOSS GE-7 8-Band Graphic Equalizer + Shape/Out.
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
            static_led: Some(true),
            max_width: 470.0,
            est_size: Vec2::new(450.0, 195.0),
            body: PanelBody::SpectrumBands { algo },
        },
        BoardPanel {
            title: "SHAPE & OUTPUT".to_string(),
            theme: boss_theme_out(),
            header_switch: None,
            static_led: None,
            max_width: 220.0,
            est_size: Vec2::new(206.0, 165.0),
            body: PanelBody::SpectrumOut {
                width: find("Width"),
                pan: find("Pan"),
                level: find("Level"),
            },
        },
    ];

    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        "02: SPECTRUM — 8-BAND GRAPHIC EQUALIZER",
        theme.accent,
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

/// 08: Auto Wah (`01 21`) — BOSS AW-2 Olive-Lime Dynamic Wah.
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

    let panels = vec![
        make_param_panel("FILTER & ENVELOPE", aw, None, Some(true), filter_env, "", rack_w),
        make_param_panel("AUTO LFO", boss_theme_trem(), None, None, lfo, "", rack_w),
        make_param_panel("TONE & OUTPUT", boss_theme_out(), None, None, out, "", rack_w),
    ];

    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        "08: AUTO WAH — DYNAMIC FILTER",
        aw.accent,
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

/// 09: Rotary (`01 22`) — BOSS RT-20 Dual-Rotor Speaker Cabinet.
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
        .filter(|p| matches!(p.name.as_str(), "Speed" | "Separate") || is_post_eq_or_output(&p.name))
        .collect();

    let woofer_theme = BossTheme {
        panel_bg: Color32::from_rgb(26, 44, 66),
        accent: Color32::from_rgb(100, 185, 248),
    };
    let panels = vec![
        make_param_panel("WOOFER (LOW ROTOR)", woofer_theme, None, None, low_params, "", rack_w),
        make_param_panel("HORN (HIGH ROTOR)", rt, None, None, hi_params, "", rack_w),
        make_param_panel("MOTOR, EQ & OUT", boss_theme_out(), None, None, motor_out, "", rack_w),
    ];

    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        "09: ROTARY — DUAL-ROTOR SPEAKER CABINET",
        rt.accent,
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

/// 16: Hexa Chorus (`01 40`).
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
        .filter(|p| is_post_eq_or_output(&p.name))
        .collect();

    let dev_theme = BossTheme {
        panel_bg: Color32::from_rgb(22, 46, 76),
        accent: Color32::from_rgb(125, 195, 255),
    };
    let panels = vec![
        make_param_panel("CHORUS CORE", cho, None, Some(true), core, "", rack_w),
        make_param_panel("6-VOICE SPREAD", dev_theme, None, None, dev, "", rack_w),
        make_param_panel("TONE & OUTPUT", boss_theme_out(), None, None, out, "", rack_w),
    ];

    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        "16: HEXA CHORUS — 6-VOICE CHORUS",
        cho.accent,
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

/// 17: Tremolo Chorus (`01 41`).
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
        .filter(|p| is_post_eq_or_output(&p.name))
        .collect();

    let panels = vec![
        make_param_panel("CHORUS", cho, None, Some(true), cho_p, "", rack_w),
        make_param_panel("TREMOLO", trem, None, Some(true), trem_p, "", rack_w),
        make_param_panel("TONE & OUTPUT", boss_theme_out(), None, None, out_p, "", rack_w),
    ];

    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        "17: TREMOLO CHORUS",
        cho.accent,
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

/// 22: Mod Delay (`01 51`).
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

    let panels = vec![
        make_param_panel("DELAY & FEEDBACK", dly, None, Some(true), dly_p, "", rack_w),
        make_param_panel("MODULATION", boss_theme_chorus(), None, None, mod_p, "", rack_w),
        make_param_panel("TONE & OUTPUT", boss_theme_out(), None, None, out_p, "", rack_w),
    ];

    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        "22: MOD DELAY — MODULATED STEREO DELAY",
        dly.accent,
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

/// 23/24/28: 3 Tap / 4 Tap / 3D Delay — Aligned Tap Time + Tap Level Matrix.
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

    let taps_w = ((tap_times.len().max(1) as f32) * 86.0 + 26.0).min(rack_w);
    let panels = vec![
        BoardPanel {
            title: "DELAY TAPS (TIME / LEVEL)".to_string(),
            theme: dly,
            header_switch: None,
            static_led: Some(true),
            max_width: taps_w,
            est_size: Vec2::new(taps_w, 224.0),
            body: PanelBody::MultiTapMatrix {
                times: tap_times,
                levels: tap_levels,
            },
        },
        make_param_panel("FEEDBACK, EQ & OUT", boss_theme_out(), None, None, rest, "", rack_w),
    ];

    let title = format!(
        "{:02}: {} — MULTI-TAP DELAY MATRIX",
        algo.index,
        algo.name.to_uppercase()
    );
    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        &title,
        dly.accent,
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

/// 29: 2 Pitch Shifter (`01 60`).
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
        make_param_panel("PITCH VOICE A", ps, None, Some(true), v1, "", rack_w),
        make_param_panel("PITCH VOICE B", v2_theme, None, Some(true), v2, "", rack_w),
        make_param_panel("MODE, MIX & OUT", boss_theme_out(), None, None, rest, "", rack_w),
    ];

    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        "29: 2 PITCH SHIFTER — DUAL HARMONIZER",
        ps.accent,
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

/// 34: Lo-Fi 2 (`01 73`).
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

    let panels: Vec<BoardPanel<'_>> = buckets
        .into_iter()
        .map(|(title, theme, ps)| make_param_panel(title, theme, None, None, ps, "", rack_w))
        .collect();

    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        "34: LO-FI 2 — RADIO / VINYL / NOISE PROCESSOR",
        lofi.accent,
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

/// Series 2 & Multi-FX (`02/04/05 xx`) — Draggable BOSS Pedalboard with Live Patch Cables.
fn render_series_pedalboard(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let mut modules = group_params_by_module_prefix(&algo.parameters);

    let single_master_level: Option<&EfxParameter> = modules
        .last()
        .filter(|(k, ps)| *k == "OUT" && ps.len() == 1 && ps[0].name == "Level")
        .map(|(_, ps)| ps[0]);
    if single_master_level.is_some() {
        modules.pop();
    }

    let chain_pills: Vec<(&'static str, BossTheme)> = modules
        .iter()
        .map(|(k, _)| module_boss_theme(k))
        .collect();

    let mut panels: Vec<BoardPanel<'_>> = modules
        .into_iter()
        .map(|(key, params)| {
            let (mod_title, theme) = module_boss_theme(key);
            let sw_param = params
                .iter()
                .copied()
                .find(|p| p.name.ends_with(" Sw") && !p.name.contains("Amp Sw"));
            let body_params: Vec<&EfxParameter> = params
                .iter()
                .copied()
                .filter(|p| sw_param.map_or(true, |sw| sw.param_index != p.param_index))
                .collect();

            if key == "RT" {
                let w = 368.0f32.min(rack_w);
                BoardPanel {
                    title: mod_title.to_string(),
                    theme,
                    header_switch: sw_param,
                    static_led: sw_param.is_none().then_some(true),
                    max_width: w,
                    est_size: Vec2::new(w, 250.0),
                    body: PanelBody::RotaryModule {
                        params: body_params,
                    },
                }
            } else {
                make_param_panel(
                    mod_title,
                    theme,
                    sw_param,
                    sw_param.is_none().then_some(true),
                    body_params,
                    key,
                    rack_w,
                )
            }
        })
        .collect();

    if let Some(lvl_p) = single_master_level {
        panels.push(BoardPanel {
            title: "OUT".to_string(),
            theme: boss_theme_out(),
            header_switch: None,
            static_led: None,
            max_width: 112.0,
            est_size: Vec2::new(106.0, 140.0),
            body: PanelBody::SingleKnob {
                param: Some(lvl_p),
                label: "Level",
            },
        });
    }

    let title = format!(
        "{:02}: {} — SERIES PEDALBOARD ({} STAGES)",
        algo.index,
        algo.name.to_uppercase(),
        chain_pills.len()
    );

    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        &title,
        Color32::from_rgb(240, 180, 75),
        rack_w,
        true,
        board,
        panels,
        |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("IN ->").monospace().weak());
                for (i, (mod_title, theme)) in chain_pills.iter().enumerate() {
                    Frame::new()
                        .fill(theme.panel_bg)
                        .stroke(Stroke::new(1.0, theme.accent))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(*mod_title)
                                    .strong()
                                    .size(10.5)
                                    .color(Color32::WHITE),
                            );
                        });
                    if i + 1 < chain_pills.len() {
                        ui.label(RichText::new("->").strong().color(Color32::from_gray(175)));
                    }
                }
                ui.label(RichText::new("-> OUT").monospace().weak());
            });
            ui.add_space(6.0);
        },
        ctx,
    );
}

/// Parallel 2 (`11 xx`) — Dual BOSS-Colored Parallel Signal Paths (`Path A` / `Path B` -> `OUT`).
fn render_parallel_dual_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let modules = group_params_by_module_prefix(&algo.parameters);
    let mut path_modules: Vec<(&'static str, Vec<&EfxParameter>)> = Vec::new();
    let mut master_out: Vec<&EfxParameter> = Vec::new();
    for (key, params) in modules {
        if key == "OUT" {
            master_out.extend(params);
        } else {
            path_modules.push((key, params));
        }
    }

    let mut panels: Vec<BoardPanel<'_>> = path_modules
        .into_iter()
        .enumerate()
        .map(|(lane_idx, (key, params))| {
            let (mod_title, theme) = module_boss_theme(key);
            let lane_lbl = format!(
                "PATH {} — {mod_title}",
                if lane_idx == 0 { "A" } else { "B" }
            );
            if key == "RT" {
                let w = 380.0f32.min(rack_w);
                BoardPanel {
                    title: lane_lbl,
                    theme,
                    header_switch: None,
                    static_led: Some(true),
                    max_width: w,
                    est_size: Vec2::new(w, 260.0),
                    body: PanelBody::RotaryModule { params },
                }
            } else {
                make_param_panel(&lane_lbl, theme, None, Some(true), params, key, rack_w)
            }
        })
        .collect();

    if master_out.len() == 1 && master_out[0].name == "Level" {
        panels.push(BoardPanel {
            title: "MASTER OUT".to_string(),
            theme: boss_theme_out(),
            header_switch: None,
            static_led: None,
            max_width: 118.0,
            est_size: Vec2::new(112.0, 140.0),
            body: PanelBody::SingleKnob {
                param: Some(master_out[0]),
                label: "Level",
            },
        });
    } else if !master_out.is_empty() {
        panels.push(make_param_panel(
            "MASTER OUT",
            boss_theme_out(),
            None,
            None,
            master_out,
            "",
            rack_w,
        ));
    }

    let title = format!(
        "{:02}: {} — DUAL PARALLEL SIGNAL PATHS",
        algo.index,
        algo.name.to_uppercase()
    );
    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        &title,
        Color32::from_rgb(95, 185, 250),
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

/// Single Stompbox / Rack Unit — Unified BOSS pedal for compact effects (`<= 8` params),
/// or clean 2-panel (Core + Tone/Out) layout for deeper units (`9+` params).
fn render_single_stompbox_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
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

    let panels = if algo.parameters.len() <= 8 {
        let all_params: Vec<&EfxParameter> = main_params
            .iter()
            .copied()
            .chain(out_params.iter().copied())
            .collect();
        let est_w = estimate_unified_pedal_width(&all_params).min(rack_w);
        vec![BoardPanel {
            title: algo.name.to_uppercase(),
            theme,
            header_switch: None,
            static_led: Some(true),
            max_width: est_w,
            est_size: Vec2::new(est_w, 165.0),
            body: PanelBody::UnifiedStompbox {
                main: main_params,
                out: out_params,
            },
        }]
    } else {
        let mut list = Vec::new();
        if !main_params.is_empty() {
            list.push(make_param_panel(
                &algo.name.to_uppercase(),
                theme,
                None,
                Some(true),
                main_params,
                "",
                rack_w,
            ));
        }
        if !out_params.is_empty() {
            list.push(make_param_panel(
                "TONE & OUTPUT",
                boss_theme_out(),
                None,
                None,
                out_params,
                "",
                rack_w,
            ));
        }
        list
    };

    render_draggable_rack(
        ui,
        device,
        state,
        algo,
        &title,
        theme.accent,
        rack_w,
        false,
        board,
        panels,
        |_| {},
        ctx,
    );
}

fn make_param_panel<'a>(
    title: &str,
    theme: BossTheme,
    header_switch: Option<&'a EfxParameter>,
    static_led: Option<bool>,
    params: Vec<&'a EfxParameter>,
    strip_prefix: &'static str,
    rack_w: f32,
) -> BoardPanel<'a> {
    let est_w = estimate_param_group_width(&params).min(rack_w);
    let has_discrete = params
        .iter()
        .any(|p| !matches!(p.control_kind, EfxControlKind::Range));
    let knob_count = params
        .iter()
        .filter(|p| matches!(p.control_kind, EfxControlKind::Range))
        .count();
    let knob_rows = if knob_count == 0 {
        0
    } else {
        knob_count.div_ceil(4)
    };
    let est_h = 46.0 + if has_discrete { 34.0 } else { 0.0 } + (knob_rows as f32) * 98.0;

    BoardPanel {
        title: title.to_string(),
        theme,
        header_switch,
        static_led,
        max_width: est_w,
        est_size: Vec2::new(est_w, est_h.max(120.0)),
        body: PanelBody::ParamGroup {
            params,
            strip_prefix,
        },
    }
}

fn estimate_unified_pedal_width(params: &[&EfxParameter]) -> f32 {
    let mut discrete_w = 0.0f32;
    let mut knob_count = 0usize;
    for p in params {
        match p.control_kind {
            EfxControlKind::Range => knob_count += 1,
            EfxControlKind::Enum => discrete_w += 172.0,
            EfxControlKind::Toggle => discrete_w += 132.0,
        }
    }
    let knobs_w = (knob_count.min(8) as f32) * 86.0 + 22.0;
    knobs_w.max(discrete_w.min(640.0)).max(170.0) + 24.0
}

fn estimate_param_group_width(params: &[&EfxParameter]) -> f32 {
    let mut discrete_w = 0.0f32;
    let mut knob_count = 0usize;
    for p in params {
        match p.control_kind {
            EfxControlKind::Range => knob_count += 1,
            EfxControlKind::Enum => discrete_w += 172.0,
            EfxControlKind::Toggle => discrete_w += 132.0,
        }
    }
    let knobs_w = (knob_count.min(4) as f32) * 86.0;
    let content_w = knobs_w.max(discrete_w.min(360.0)).max(130.0);
    content_w + 26.0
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

/// Structured body for `RT` (Rotary) modules inside Multi-FX & Parallel racks.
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

    let is_delay_ms = is_efx_delay_time_ms(param);
    ui.vertical(|ui| {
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

        if is_delay_ms {
            let bpm = ctx.host_bpm;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().button_padding = Vec2::new(2.5, 1.0);
                for sub in NoteSubdivision::ALL {
                    let target_ms = subdivision_ms(bpm, sub);
                    if let Some(snapped) = nearest_efx_delay_byte(param, target_ms) {
                        let actual_disp = format_efx_value(param, snapped);
                        let is_cur = val == snapped;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(sub.short_label()).monospace().size(8.5),
                                )
                                .small()
                                .selected(is_cur),
                            )
                            .on_hover_text(format!(
                                "{} @ {:.1} BPM = {:.1} ms -> {}",
                                sub.short_label(),
                                bpm,
                                target_ms,
                                actual_disp
                            ))
                            .clicked()
                        {
                            ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                                param_index: slot,
                                value: snapped,
                            });
                            ctx.set_status(format!(
                                "EFX {label} -> {} ({actual_disp} @ {bpm:.1} BPM)",
                                sub.short_label()
                            ));
                        }
                    }
                }
            });
        }
    });
}

/// Returns `true` when `param` is a millisecond-based EFX delay time parameter.
pub fn is_efx_delay_time_ms(param: &EfxParameter) -> bool {
    if param.unit.as_deref() != Some("ms") {
        return false;
    }
    let name_lower = param.name.to_lowercase();
    name_lower.contains("dly") || name_lower.contains("delay")
}

/// Pre-parsed `(raw_byte, ms)` lookup tables for `data/sc88pro/efx.json` data tables
/// so BPM-to-ms delay subdivision buttons perform zero per-frame heap allocations.
fn parsed_efx_ms_tables() -> &'static HashMap<u8, Vec<(u8, f64)>> {
    static TABLES: OnceLock<HashMap<u8, Vec<(u8, f64)>>> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut map = HashMap::new();
        for (tid_str, tbl) in &catalog().efx.data_tables {
            if let Ok(tid) = tid_str.parse::<u8>() {
                let mut pairs: Vec<(u8, f64)> = tbl
                    .values
                    .iter()
                    .filter_map(|(k, v)| Some((k.parse::<u8>().ok()?, v.parse::<f64>().ok()?)))
                    .collect();
                pairs.sort_unstable_by_key(|&(b, _)| b);
                if !pairs.is_empty() {
                    map.insert(tid, pairs);
                }
            }
        }
        map
    })
}

/// Maps `target_ms` (clamped to `param`'s valid hardware ms range) to the nearest
/// valid Roland byte value in `param.min..=param.max` with zero heap allocations.
pub fn nearest_efx_delay_byte(param: &EfxParameter, target_ms: f64) -> Option<u8> {
    if let Some(tid) = param.data_table_id {
        let entries = parsed_efx_ms_tables().get(&tid)?;
        let mut min_ms = f64::INFINITY;
        let mut max_ms = f64::NEG_INFINITY;
        for &(b, ms) in entries {
            if b >= param.min && b <= param.max {
                min_ms = min_ms.min(ms);
                max_ms = max_ms.max(ms);
            }
        }
        if !min_ms.is_finite() || !max_ms.is_finite() {
            return None;
        }
        let clamped = target_ms.clamp(min_ms, max_ms);
        let mut best_byte = None;
        let mut best_err = f64::INFINITY;
        for &(b, ms) in entries {
            if b >= param.min && b <= param.max {
                let err = (ms - clamped).abs();
                if err < best_err {
                    best_err = err;
                    best_byte = Some(b);
                }
            }
        }
        return best_byte;
    }

    if param.display_formula.as_deref() == Some("(value + 1) * 5") {
        let min_ms = f64::from(param.min) * 5.0 + 5.0;
        let max_ms = f64::from(param.max) * 5.0 + 5.0;
        let clamped = target_ms.clamp(min_ms, max_ms);
        let raw = ((clamped - 5.0) / 5.0)
            .round()
            .clamp(f64::from(param.min), f64::from(param.max)) as u8;
        return Some(raw);
    }

    None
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
            let midpoint = (u16::from(off_byte) + u16::from(on_byte)) / 2;
            let mut is_on = u16::from(cur_val) > midpoint;
            let def_on = u16::from(param.default) > midpoint;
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
    static CTRL_SRC_LABELS: OnceLock<Vec<(u8, String)>> = OnceLock::new();
    let labels = CTRL_SRC_LABELS.get_or_init(|| {
        (0u8..=97u8)
            .map(|c| (c, format_efx_control_source(c)))
            .collect()
    });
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
    target_w: f32,
    low_f: u8,
    low_g: u8,
    m1_f: u8,
    m1_q: u8,
    m1_g: u8,
    m2_f: u8,
    m2_q: u8,
    m2_g: u8,
    hi_f: u8,
    hi_g: u8,
) {
    let plot_w = ui.available_width().min(target_w).max(160.0);
    let desired = Vec2::new(plot_w, 66.0);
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
    let q_sigma = |q_idx: u8| match q_idx {
        0 => 0.16, // Q 0.5 (wide)
        1 => 0.12, // Q 1.0
        2 => 0.085, // Q 2.0
        3 => 0.055, // Q 4.0
        _ => 0.035, // Q 8.0 (narrow)
    };
    let g_lo = db(low_g);
    let g_m1 = db(m1_g);
    let g_m2 = db(m2_g);
    let g_hi = db(hi_g);
    let x_lo = if low_f == 0 { 0.15 } else { 0.24 };
    let x_hi = if hi_f == 0 { 0.74 } else { 0.85 };
    let x_m1 = 0.16 + (f32::from(m1_f) / 127.0) * 0.66;
    let x_m2 = 0.16 + (f32::from(m2_f) / 127.0) * 0.66;
    let s1 = q_sigma(m1_q);
    let s2 = q_sigma(m2_q);

    let steps = 80;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let x = (i as f32) / (steps as f32);
        let lo_shelf = g_lo * (1.0 / (1.0 + ((x - x_lo) * 14.0).exp()));
        let hi_shelf = g_hi * (1.0 / (1.0 + ((x_hi - x) * 14.0).exp()));
        let bell1 = g_m1 * (-((x - x_m1) / s1).powi(2)).exp();
        let bell2 = g_m2 * (-((x - x_m2) / s2).powi(2)).exp();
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
const fn boss_theme_chorus() -> BossTheme {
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
const fn boss_theme_wah() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(42, 56, 20),
        accent: Color32::from_rgb(176, 226, 86),
    }
}
const fn boss_theme_trem() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(18, 54, 56),
        accent: Color32::from_rgb(78, 218, 210),
    }
}
const fn boss_theme_delay() -> BossTheme {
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
const fn boss_theme_pitch() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(30, 34, 76),
        accent: Color32::from_rgb(140, 168, 255),
    }
}
const fn boss_theme_eq() -> BossTheme {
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
const fn boss_theme_rotary() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(58, 30, 40),
        accent: Color32::from_rgb(235, 146, 126),
    }
}
const fn boss_theme_lofi() -> BossTheme {
    BossTheme {
        panel_bg: Color32::from_rgb(56, 40, 24),
        accent: Color32::from_rgb(236, 178, 102),
    }
}
const fn boss_theme_out() -> BossTheme {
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
    fn algo_board_auto_layout_produces_strictly_non_overlapping_rects() {
        let sizes = vec![
            Vec2::new(134.0, 154.0),
            Vec2::new(194.0, 154.0),
            Vec2::new(194.0, 154.0),
            Vec2::new(134.0, 154.0),
            Vec2::new(108.0, 154.0),
        ];

        for max_w in [900.0, 620.0, 400.0, 220.0] {
            let mut board = AlgoBoardState::default();
            board.ensure_panels(sizes.len(), &sizes, max_w, 10.0);
            for i in 0..sizes.len() {
                let ri = Rect::from_min_size(board.positions[i], board.measured_sizes[i]);
                for j in (i + 1)..sizes.len() {
                    let rj = Rect::from_min_size(board.positions[j], board.measured_sizes[j]);
                    assert!(
                        !ri.intersects(rj),
                        "panels {i} ({ri:?}) and {j} ({rj:?}) overlapped at max_w={max_w}"
                    );
                }
            }
        }
    }

    #[test]
    fn dragging_efx_panel_header_moves_panel_and_snaps() {
        use midi_host_core::{HostPersistedState, MidiLearnEngine};
        use midi_host_ui::SynthUi;

        let device = Sc88Pro::new();
        let mut persisted = HostPersistedState::for_device(&device, Sc88ProState::default());
        // Stereo-EQ (5 panels)
        persisted.device_state.efx.type_msb = 0x01;
        persisted.device_state.efx.type_lsb = 0x00;

        let mut dev_ui = Sc88ProUi {
            active_tab: crate::ui::Sc88ProTab::Efx,
            ..Default::default()
        };
        let mut learn = MidiLearnEngine::default();
        let mut status = String::new();
        let egui_ctx = egui::Context::default();
        let vp = Vec2::new(1100.0, 760.0);

        fn step(
            egui_ctx: &egui::Context,
            vp: Vec2,
            device: &Sc88Pro,
            dev_ui: &mut Sc88ProUi,
            persisted: &mut HostPersistedState<Sc88Pro>,
            learn: &mut MidiLearnEngine<Sc88ProParamId>,
            status: &mut String,
            events: Vec<egui::Event>,
            time: f64,
        ) -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(time),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(persisted, learn, 3, status);
                    dev_ui.ui(ui, device, &mut hctx);
                });
            });
            out.textures_delta.clear();
            out
        }

        // Warm up 3 frames so auto-layout settles
        for i in 0..3 {
            let _ = step(
                &egui_ctx,
                vp,
                &device,
                &mut dev_ui,
                &mut persisted,
                &mut learn,
                &mut status,
                vec![],
                i as f64 * 0.016,
            );
        }

        let key = (0x01, 0x00);
        let initial_pos = dev_ui.efx_board.layouts[&key].positions[0];

        let mut found_grab = None;
        for y in (150..500).step_by(6) {
            for x in (10..200).step_by(6) {
                let p = Pos2::new(x as f32, y as f32);
                let out = step(
                    &egui_ctx,
                    vp,
                    &device,
                    &mut dev_ui,
                    &mut persisted,
                    &mut learn,
                    &mut status,
                    vec![egui::Event::PointerMoved(p)],
                    0.1,
                );
                if out.platform_output.cursor_icon == CursorIcon::Grab {
                    found_grab = Some(p);
                    break;
                }
            }
            if found_grab.is_some() {
                break;
            }
        }
        let start = found_grab.expect("should find Grab cursor on panel 0 header");

        let _ = step(
            &egui_ctx,
            vp,
            &device,
            &mut dev_ui,
            &mut persisted,
            &mut learn,
            &mut status,
            vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            0.20,
        );
        for step_i in 1..=4 {
            let p = start + Vec2::new(15.0 * step_i as f32, 20.0 * step_i as f32);
            let _ = step(
                &egui_ctx,
                vp,
                &device,
                &mut dev_ui,
                &mut persisted,
                &mut learn,
                &mut status,
                vec![egui::Event::PointerMoved(p)],
                0.20 + step_i as f64 * 0.016,
            );
        }
        let end = start + Vec2::new(60.0, 80.0);
        let _ = step(
            &egui_ctx,
            vp,
            &device,
            &mut dev_ui,
            &mut persisted,
            &mut learn,
            &mut status,
            vec![egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            0.30,
        );

        let board = &dev_ui.efx_board.layouts[&key];
        let final_pos = board.positions[0];
        assert!(board.user_arranged, "dragging should mark board user_arranged");
        assert_eq!(
            board.z_order.last(),
            Some(&0),
            "dragged panel should remain brought to front"
        );
        assert!(
            (final_pos.x - (initial_pos.x + 60.0)).abs() <= 8.5
                && (final_pos.y - (initial_pos.y + 80.0)).abs() <= 8.5,
            "panel 0 failed to move from {initial_pos:?} by (60,80); ended at {final_pos:?}"
        );
    }
}
