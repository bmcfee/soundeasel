//! Dedicated `egui` 4-operator FM editor for the Yamaha Reface DX.

use egui::{Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use midi_host_core::{subdivision_ms, NoteSubdivision};
use midi_host_ui::{HostUiContext, SynthUi};

use crate::data::{dx_algorithms, dx_catalog, DxAlgorithm};
use crate::dx::{RefaceDx, RefaceDxCmd, RefaceDxParamId};

/// Yamaha Reface DX `egui` editor with:
/// - Header strip (10-char Voice Name, Device ID, MIDI Ch, Set Receive Ch, Onboard Memory 1-32)
/// - Tab 0: Interactive 12-algorithm vector diagrams, 4-Op compact strip, Voice Common (Pitch EG, LFO, Mode, FX1 & FX2)
/// - Tab 1: Full Operator Editor (Op 1..4 tabs, Copy Op -> Op, Freq/Detune/Feedback, Output/Vel/KSC/AMS, 4-stage Rate/Level EG + vector plot)
pub struct RefaceDxUi {
    active_tab: u8,
    receive_ch_choice: u8,
    copy_dst_op: u8,
    name_draft: String,
    last_synced_name: String,
    #[cfg(test)]
    last_layout_rects: DxLayoutRects,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug)]
struct DxLayoutRects {
    algo_card: Rect,
    algo_btn_8: Rect,
    op_strip: Rect,
    mode_lfo: Rect,
    pitch_eg: Rect,
    effects: Rect,
    op_freq_card: Rect,
    op_out_card: Rect,
    op_eg_card: Rect,
}

#[cfg(test)]
impl Default for DxLayoutRects {
    fn default() -> Self {
        Self {
            algo_card: Rect::NOTHING,
            algo_btn_8: Rect::NOTHING,
            op_strip: Rect::NOTHING,
            mode_lfo: Rect::NOTHING,
            pitch_eg: Rect::NOTHING,
            effects: Rect::NOTHING,
            op_freq_card: Rect::NOTHING,
            op_out_card: Rect::NOTHING,
            op_eg_card: Rect::NOTHING,
        }
    }
}

impl Default for RefaceDxUi {
    fn default() -> Self {
        Self {
            active_tab: 0,
            receive_ch_choice: 0,
            copy_dst_op: 1,
            name_draft: "Init Voice".to_string(),
            last_synced_name: "Init Voice".to_string(),
            #[cfg(test)]
            last_layout_rects: DxLayoutRects::default(),
        }
    }
}

impl RefaceDxUi {
    fn render_header(&mut self, ui: &mut egui::Ui, ctx: &mut HostUiContext<'_, RefaceDx>) {
        let cur_name = ctx.device_state().voice_name();
        if cur_name != self.last_synced_name {
            self.name_draft = cur_name.clone();
            self.last_synced_name = cur_name;
        }
        let mut device_id = ctx.device_state().device_id;
        let mut midi_ch = ctx.device_state().midi_channel + 1;
        let preset_slot = ctx.device_state().preset_slot;

        section_frame(Color32::from_rgb(24, 27, 36), Color32::from_rgb(68, 84, 112)).show(
            ui,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Voice:").strong().color(Color32::from_gray(230)));
                    let name_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.name_draft)
                            .desired_width(115.0)
                            .char_limit(10)
                            .font(egui::TextStyle::Monospace),
                    );
                    if name_resp.changed() {
                        self.name_draft = self
                            .name_draft
                            .chars()
                            .filter(|c| c.is_ascii() && (*c as u8) >= 0x20 && (*c as u8) <= 0x7E)
                            .take(10)
                            .collect();
                        self.last_synced_name = self.name_draft.trim_end().to_string();
                        ctx.push_cmd(RefaceDxCmd::SetVoiceName(self.name_draft.clone()));
                    }

                    ui.separator();
                    ui.label("Memory:");
                    let slot_lbl = match preset_slot {
                        Some(p) => format!("Bank {}-{} (#{})", (p / 8) + 1, (p % 8) + 1, p + 1),
                        None => "Edit Buffer".to_string(),
                    };
                    egui::ComboBox::from_id_salt("dx_onboard_memory")
                        .selected_text(slot_lbl)
                        .width(126.0)
                        .show_ui(ui, |ui| {
                            for slot in 0u8..32u8 {
                                let bank = (slot / 8) + 1;
                                let num = (slot % 8) + 1;
                                let lbl = format!("Bank {bank}-{num} (PC {})", slot + 1);
                                if ui.selectable_label(preset_slot == Some(slot), lbl).clicked() {
                                    ctx.push_cmd(RefaceDxCmd::LoadPresetSlot(slot));
                                    ctx.set_status(format!(
                                        "Sent Program Change {slot} (Bank {bank}-{num})"
                                    ));
                                }
                            }
                        });

                    ui.separator();
                    ui.label("Dev ID:");
                    if ui
                        .add(egui::DragValue::new(&mut device_id).range(0..=15))
                        .on_hover_text("Yamaha SysEx Device ID (0..15)")
                        .changed()
                    {
                        ctx.push_cmd(RefaceDxCmd::SetDeviceId(device_id));
                    }

                    ui.label("Ch:");
                    if ui
                        .add(egui::DragValue::new(&mut midi_ch).range(1..=16))
                        .changed()
                    {
                        let ch0 = midi_ch.saturating_sub(1);
                        self.receive_ch_choice = ch0;
                        ctx.push_cmd(RefaceDxCmd::SetMidiChannel(ch0));
                    }

                    let rx_lbl = if self.receive_ch_choice >= 16 {
                        "All".to_string()
                    } else {
                        format!("Ch {}", self.receive_ch_choice + 1)
                    };
                    egui::ComboBox::from_id_salt("dx_rx_ch_combo")
                        .selected_text(&rx_lbl)
                        .width(62.0)
                        .show_ui(ui, |ui| {
                            for ch in 0u8..16u8 {
                                ui.selectable_value(
                                    &mut self.receive_ch_choice,
                                    ch,
                                    format!("Ch {}", ch + 1),
                                );
                            }
                            ui.selectable_value(&mut self.receive_ch_choice, 16, "All");
                        });
                    if ui
                        .button("Set Rx Ch")
                        .on_hover_text("Send System Parameter Change (00 00 01) to Reface DX")
                        .clicked()
                    {
                        ctx.push_cmd(RefaceDxCmd::SetReceiveChannel(self.receive_ch_choice));
                        ctx.set_status(format!("Sent Reface DX Receive Channel = {rx_lbl}"));
                    }

                    ui.separator();
                    let t0 = ui.selectable_label(self.active_tab == 0, "Overview & Common");
                    let t1 = ui.selectable_label(self.active_tab == 1, "Operator Editor");
                    if t0.clicked() && self.active_tab != 0 {
                        self.active_tab = 0;
                        ctx.unlatch_context_bank();
                    }
                    if t1.clicked() && self.active_tab != 1 {
                        self.active_tab = 1;
                        ctx.unlatch_context_bank();
                    }
                });
            },
        );
    }

    fn render_tab_overview(
        &mut self,
        ui: &mut egui::Ui,
        device: &RefaceDx,
        ctx: &mut HostUiContext<'_, RefaceDx>,
    ) {
        let st = ctx.device_state().clone();
        let algos = dx_algorithms();
        let active_algo_idx = usize::from(st.algorithm().min(11));
        let active_algo = &algos.algorithms[active_algo_idx];
        let cat = dx_catalog();

        let fb_levels = [
            st.param(RefaceDxParamId::OpFeedbackLevel(0)),
            st.param(RefaceDxParamId::OpFeedbackLevel(1)),
            st.param(RefaceDxParamId::OpFeedbackLevel(2)),
            st.param(RefaceDxParamId::OpFeedbackLevel(3)),
        ];
        let fb_types = [
            st.param(RefaceDxParamId::OpFeedbackType(0)),
            st.param(RefaceDxParamId::OpFeedbackType(1)),
            st.param(RefaceDxParamId::OpFeedbackType(2)),
            st.param(RefaceDxParamId::OpFeedbackType(3)),
        ];
        let op_on = [
            st.param(RefaceDxParamId::OpEnabled(0)) != 0,
            st.param(RefaceDxParamId::OpEnabled(1)) != 0,
            st.param(RefaceDxParamId::OpEnabled(2)) != 0,
            st.param(RefaceDxParamId::OpEnabled(3)) != 0,
        ];

        // Row 1: Interactive 12-Algorithm Selector
        let algo_card_resp = section_frame(Color32::from_rgb(22, 26, 34), Color32::from_rgb(76, 136, 205))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "FM ALGORITHM - {} ({})",
                                active_algo.name, active_algo.description
                            ))
                            .strong()
                            .size(11.5)
                            .color(Color32::from_rgb(135, 200, 255)),
                        );
                        ui.add_space(6.0);
                        let mut algo_val = active_algo_idx as u8;
                        let algo_opts: &[(u8, &str)] = &[
                            (0, "ALGO 1"),
                            (1, "ALGO 2"),
                            (2, "ALGO 3"),
                            (3, "ALGO 4"),
                            (4, "ALGO 5"),
                            (5, "ALGO 6"),
                            (6, "ALGO 7"),
                            (7, "ALGO 8"),
                            (8, "ALGO 9"),
                            (9, "ALGO 10"),
                            (10, "ALGO 11"),
                            (11, "ALGO 12"),
                        ];
                        if ctx.learnable_combo(
                            ui,
                            device,
                            "dx_algo_learn_combo",
                            RefaceDxParamId::Algorithm,
                            &mut algo_val,
                            algo_opts,
                            0,
                            86.0,
                        ) {
                            ctx.push_cmd(RefaceDxCmd::SetAlgorithm(algo_val));
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal_top(|ui| {
                        // Large active algorithm vector diagram
                        draw_algorithm_diagram(
                            ui,
                            active_algo,
                            Vec2::new(150.0, 128.0),
                            true,
                            Some(fb_levels),
                            Some(fb_types),
                            Some(op_on),
                            true,
                        );

                        ui.add_space(6.0);

                        // 6x2 clickable selector grid for all 12 algorithms
                        egui::Grid::new("dx_algo_grid")
                            .spacing(Vec2::new(4.0, 4.0))
                            .show(ui, |ui| {
                                for (idx, algo) in algos.algorithms.iter().enumerate() {
                                    let selected = idx == active_algo_idx;
                                    let resp = draw_algorithm_diagram(
                                        ui,
                                        algo,
                                        Vec2::new(62.0, 60.0),
                                        selected,
                                        None,
                                        None,
                                        None,
                                        false,
                                    );
                                    #[cfg(test)]
                                    if idx == 7 {
                                        self.last_layout_rects.algo_btn_8 = resp.rect;
                                    }
                                    if resp.clicked() && !selected {
                                        ctx.push_cmd(RefaceDxCmd::SetAlgorithm(idx as u8));
                                    }
                                    if idx == 5 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });
                });
            });
        #[cfg(test)]
        {
            self.last_layout_rects.algo_card = algo_card_resp.response.rect;
        }
        let _ = algo_card_resp;

        ui.add_space(6.0);

        // Row 2: 4-Operator Compact Strip
        let op_strip_resp = section_frame(Color32::from_rgb(23, 27, 32), Color32::from_rgb(80, 165, 130))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("4-OPERATOR MIX & QUICK ACCESS")
                            .strong()
                            .size(11.5)
                            .color(Color32::from_rgb(115, 225, 175)),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for op in 0u8..4u8 {
                            let is_carrier = active_algo.is_carrier(op + 1);
                            let enabled = op_on[usize::from(op)];
                            let border = if is_carrier {
                                Color32::from_rgb(90, 215, 155)
                            } else {
                                Color32::from_rgb(100, 165, 240)
                            };

                            Frame::new()
                                .fill(if enabled {
                                    Color32::from_rgb(28, 33, 41)
                                } else {
                                    Color32::from_rgb(22, 22, 26)
                                })
                                .stroke(Stroke::new(1.0, border.gamma_multiply(0.75)))
                                .corner_radius(CornerRadius::same(5))
                                .inner_margin(Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            let role = if is_carrier { "CAR" } else { "MOD" };
                                            ui.label(
                                                RichText::new(format!("OP {} [{role}]", op + 1))
                                                    .strong()
                                                    .size(11.0)
                                                    .color(border),
                                            );
                                            if ui
                                                .add(
                                                    egui::Button::new(if enabled { "ON" } else { "MUTE" })
                                                        .small()
                                                        .selected(!enabled),
                                                )
                                                .on_hover_text("Toggle operator ON/OFF (audition mute)")
                                                .clicked()
                                            {
                                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                                    param: RefaceDxParamId::OpEnabled(op),
                                                    value: u8::from(!enabled),
                                                });
                                            }
                                            let is_solo = op_on
                                                .iter()
                                                .enumerate()
                                                .all(|(i, &on)| on == (i == usize::from(op)));
                                            if ui
                                                .add(
                                                    egui::Button::new("S")
                                                        .small()
                                                        .selected(is_solo),
                                                )
                                                .on_hover_text("Solo this operator (or un-solo all)")
                                                .clicked()
                                            {
                                                for other in 0u8..4u8 {
                                                    let target = if is_solo {
                                                        1u8
                                                    } else {
                                                        u8::from(other == op)
                                                    };
                                                    ctx.push_cmd(RefaceDxCmd::SetParam {
                                                        param: RefaceDxParamId::OpEnabled(other),
                                                        value: target,
                                                    });
                                                }
                                            }
                                        });

                                        let freq_str = format_op_freq(
                                            st.param(RefaceDxParamId::OpFreqMode(op)),
                                            st.param(RefaceDxParamId::OpFreqCoarse(op)),
                                            st.param(RefaceDxParamId::OpFreqFine(op)),
                                        );
                                        let fb_type_str = if fb_types[usize::from(op)] == 0 {
                                            "Saw"
                                        } else {
                                            "Sq"
                                        };
                                        ui.label(
                                            RichText::new(format!("{freq_str} | FB:{fb_type_str}"))
                                                .monospace()
                                                .size(10.0)
                                                .color(Color32::from_gray(195)),
                                        );

                                        ui.horizontal(|ui| {
                                            let mut lvl = st.param(RefaceDxParamId::OpLevel(op));
                                            let lvl_txt = format!("{lvl}");
                                            if ctx.learnable_knob(
                                                ui,
                                                device,
                                                RefaceDxParamId::OpLevel(op),
                                                "Level",
                                                &mut lvl,
                                                0..=127,
                                                RefaceDxParamId::OpLevel(op).default_value(),
                                                false,
                                                border,
                                                40.0,
                                                &lvl_txt,
                                                None,
                                            ) {
                                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                                    param: RefaceDxParamId::OpLevel(op),
                                                    value: lvl,
                                                });
                                            }

                                            let mut fb = st.param(RefaceDxParamId::OpFeedbackLevel(op));
                                            let fb_txt = format!("{fb}");
                                            if ctx.learnable_knob(
                                                ui,
                                                device,
                                                RefaceDxParamId::OpFeedbackLevel(op),
                                                "FB",
                                                &mut fb,
                                                0..=127,
                                                0,
                                                false,
                                                Color32::from_rgb(245, 165, 75),
                                                40.0,
                                                &fb_txt,
                                                None,
                                            ) {
                                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                                    param: RefaceDxParamId::OpFeedbackLevel(op),
                                                    value: fb,
                                                });
                                            }
                                        });

                                        if ui.small_button(format!("Edit OP {} ->", op + 1)).clicked()
                                        {
                                            ctx.push_cmd(RefaceDxCmd::SelectActiveOp(op));
                                            self.active_tab = 1;
                                            ctx.unlatch_context_bank();
                                        }
                                    });
                                });
                        }
                    });
                });
            });
        #[cfg(test)]
        {
            self.last_layout_rects.op_strip = op_strip_resp.response.rect;
        }
        let _ = op_strip_resp;

        ui.add_space(6.0);

        // Row 3: Voice Common (Play Mode + LFO + Pitch EG + Effect 1 + Effect 2)
        let mut mode_lfo_rect = Rect::NOTHING;
        let mut pitch_eg_rect = Rect::NOTHING;
        let mut effects_rect = Rect::NOTHING;
        let wide_common = ui.available_width() >= 860.0;
        let draw_common_row = |ui: &mut egui::Ui,
                               ctx: &mut HostUiContext<'_, RefaceDx>,
                               mode_lfo_rect: &mut Rect,
                               pitch_eg_rect: &mut Rect,
                               effects_rect: &mut Rect| {
            // Play Mode & LFO
            let r_mode = section_frame(Color32::from_rgb(25, 25, 34), Color32::from_rgb(155, 115, 220))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("VOICE MODE & LFO")
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(190, 160, 255)),
                        );
                        ui.add_space(4.0);

                        let mut mode = st.param(RefaceDxParamId::PartMode);
                        ui.horizontal(|ui| {
                            ui.label("Mode:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "dx_part_mode",
                                RefaceDxParamId::PartMode,
                                &mut mode,
                                &[(0, "Poly"), (1, "Mono-Full"), (2, "Mono-Legato")],
                                0,
                                110.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::PartMode,
                                    value: mode,
                                });
                            }
                        });

                        let mut wave = st.param(RefaceDxParamId::LfoWave);
                        ui.horizontal(|ui| {
                            ui.label("LFO Wave:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "dx_lfo_wave",
                                RefaceDxParamId::LfoWave,
                                &mut wave,
                                &[
                                    (0, "Sine"),
                                    (1, "Triangle"),
                                    (2, "Saw Up"),
                                    (3, "Saw Down"),
                                    (4, "Square"),
                                    (5, "S&H 8"),
                                    (6, "S&H"),
                                ],
                                0,
                                105.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::LfoWave,
                                    value: wave,
                                });
                            }
                        });

                        ui.horizontal(|ui| {
                            let mut porta = st.param(RefaceDxParamId::PortamentoTime);
                            let p_txt = format!("{porta}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::PortamentoTime,
                                "Porta",
                                &mut porta,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(145, 195, 255),
                                40.0,
                                &p_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::PortamentoTime,
                                    value: porta,
                                });
                            }

                            let mut pb = st.param(RefaceDxParamId::PitchBendRange);
                            let pb_signed = i16::from(pb) - 64;
                            let pb_txt = format!("{pb_signed:+} st");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::PitchBendRange,
                                "PB Range",
                                &mut pb,
                                0x28..=0x58,
                                0x42,
                                true,
                                Color32::from_rgb(145, 195, 255),
                                40.0,
                                &pb_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::PitchBendRange,
                                    value: pb,
                                });
                            }

                            let mut tp = st.param(RefaceDxParamId::Transpose);
                            let tp_signed = i16::from(tp) - 64;
                            let tp_txt = format!("{tp_signed:+} st");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::Transpose,
                                "Transp",
                                &mut tp,
                                0x28..=0x58,
                                0x40,
                                true,
                                Color32::from_rgb(145, 195, 255),
                                40.0,
                                &tp_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::Transpose,
                                    value: tp,
                                });
                            }
                        });

                        ui.horizontal(|ui| {
                            for (param, lbl) in [
                                (RefaceDxParamId::LfoSpeed, "Speed"),
                                (RefaceDxParamId::LfoDelay, "Delay"),
                                (RefaceDxParamId::LfoPmd, "PMD"),
                            ] {
                                let mut v = st.param(param);
                                let txt = format!("{v}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    param,
                                    lbl,
                                    &mut v,
                                    0..=127,
                                    param.default_value(),
                                    false,
                                    Color32::from_rgb(185, 145, 255),
                                    40.0,
                                    &txt,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam { param, value: v });
                                }
                            }
                        });
                    });
                });
            *mode_lfo_rect = r_mode.response.rect;

            // Pitch EG section + live vector plot
            let r_peg = section_frame(Color32::from_rgb(24, 30, 30), Color32::from_rgb(80, 185, 185))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("PITCH EG")
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(115, 225, 225)),
                        );
                        let rates = [
                            st.param(RefaceDxParamId::PitchEgRate(1)),
                            st.param(RefaceDxParamId::PitchEgRate(2)),
                            st.param(RefaceDxParamId::PitchEgRate(3)),
                            st.param(RefaceDxParamId::PitchEgRate(4)),
                        ];
                        let levels = [
                            st.param(RefaceDxParamId::PitchEgLevel(1)),
                            st.param(RefaceDxParamId::PitchEgLevel(2)),
                            st.param(RefaceDxParamId::PitchEgLevel(3)),
                            st.param(RefaceDxParamId::PitchEgLevel(4)),
                        ];
                        draw_rate_level_eg_plot(ui, rates, levels, true, Vec2::new(260.0, 74.0));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            for s in 1u8..=4u8 {
                                let p = RefaceDxParamId::PitchEgRate(s);
                                let mut v = st.param(p);
                                let txt = format!("{v}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    p,
                                    &format!("R{s}"),
                                    &mut v,
                                    0..=127,
                                    127,
                                    false,
                                    Color32::from_rgb(95, 210, 210),
                                    36.0,
                                    &txt,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam { param: p, value: v });
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            for s in 1u8..=4u8 {
                                let p = RefaceDxParamId::PitchEgLevel(s);
                                let mut v = st.param(p);
                                let signed = i16::from(v) - 64;
                                let txt = format!("{signed:+}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    p,
                                    &format!("L{s}"),
                                    &mut v,
                                    0x10..=0x70,
                                    0x40,
                                    true,
                                    Color32::from_rgb(240, 195, 85),
                                    36.0,
                                    &txt,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam { param: p, value: v });
                                }
                            }
                        });
                    });
                });
            *pitch_eg_rect = r_peg.response.rect;

            // Effect 1 & Effect 2 section (bounded width so FX divider never expands horizontally)
            let r_fx = section_frame(Color32::from_rgb(32, 26, 24), Color32::from_rgb(225, 130, 75))
                .show(ui, |ui| {
                    ui.set_max_width(225.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("EFFECT 1 & EFFECT 2")
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(255, 175, 115)),
                        );
                        let fx_opts: &[(u8, &str)] = &[
                            (0, "Thru (Off)"),
                            (1, "Distortion"),
                            (2, "Touch Wah"),
                            (3, "Chorus"),
                            (4, "Flanger"),
                            (5, "Phaser"),
                            (6, "Delay"),
                            (7, "Reverb"),
                        ];
                        for (slot, (t_param, p1_param, p2_param)) in [
                            (
                                RefaceDxParamId::Effect1Type,
                                RefaceDxParamId::Effect1Param1,
                                RefaceDxParamId::Effect1Param2,
                            ),
                            (
                                RefaceDxParamId::Effect2Type,
                                RefaceDxParamId::Effect2Param1,
                                RefaceDxParamId::Effect2Param2,
                            ),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let fx_t = st.param(t_param);
                            let meta = cat.effect_types.get(&fx_t.to_string());
                            let p1_lbl = meta.map_or("Param 1", |m| m.param1.as_str());
                            let p2_lbl = meta.map_or("Param 2", |m| m.param2.as_str());

                            if slot > 0 {
                                ui.add_space(4.0);
                            }
                            let mut t_val = fx_t;
                            ui.horizontal(|ui| {
                                ui.label(format!("FX {}:", slot + 1));
                                if ctx.learnable_combo(
                                    ui,
                                    device,
                                    ("dx_fx_type", slot),
                                    t_param,
                                    &mut t_val,
                                    fx_opts,
                                    0,
                                    115.0,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam {
                                        param: t_param,
                                        value: t_val,
                                    });
                                }
                            });

                            ui.horizontal(|ui| {
                                let mut v1 = st.param(p1_param);
                                let s1 = format!("{v1}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    p1_param,
                                    p1_lbl,
                                    &mut v1,
                                    0..=127,
                                    64,
                                    false,
                                    Color32::from_rgb(245, 155, 90),
                                    40.0,
                                    &s1,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam {
                                        param: p1_param,
                                        value: v1,
                                    });
                                }
                                let mut v2 = st.param(p2_param);
                                let s2 = format!("{v2}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    p2_param,
                                    p2_lbl,
                                    &mut v2,
                                    0..=127,
                                    64,
                                    false,
                                    Color32::from_rgb(245, 155, 90),
                                    40.0,
                                    &s2,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam {
                                        param: p2_param,
                                        value: v2,
                                    });
                                }
                            });

                            if fx_t == 6 {
                                let q = subdivision_ms(ctx.host_bpm, NoteSubdivision::Quarter);
                                let e = subdivision_ms(ctx.host_bpm, NoteSubdivision::Eighth);
                                ui.label(
                                    RichText::new(format!(
                                        "@{:.0} BPM: 1/4={:.0}ms  1/8={:.0}ms",
                                        ctx.host_bpm, q, e
                                    ))
                                    .monospace()
                                    .size(9.5)
                                    .color(Color32::from_rgb(245, 200, 150)),
                                );
                            }
                        }
                    });
                });
            *effects_rect = r_fx.response.rect;
        };

        if wide_common {
            ui.horizontal_top(|ui| {
                draw_common_row(
                    ui,
                    ctx,
                    &mut mode_lfo_rect,
                    &mut pitch_eg_rect,
                    &mut effects_rect,
                )
            });
        } else {
            ui.vertical(|ui| {
                draw_common_row(
                    ui,
                    ctx,
                    &mut mode_lfo_rect,
                    &mut pitch_eg_rect,
                    &mut effects_rect,
                )
            });
        }
        #[cfg(test)]
        {
            self.last_layout_rects.mode_lfo = mode_lfo_rect;
            self.last_layout_rects.pitch_eg = pitch_eg_rect;
            self.last_layout_rects.effects = effects_rect;
        }
        let _ = (mode_lfo_rect, pitch_eg_rect, effects_rect);
    }

    fn render_tab_operator(
        &mut self,
        ui: &mut egui::Ui,
        device: &RefaceDx,
        ctx: &mut HostUiContext<'_, RefaceDx>,
    ) {
        let st = ctx.device_state().clone();
        let op = st.active_op.min(3);
        let algos = dx_algorithms();
        let active_algo = &algos.algorithms[usize::from(st.algorithm().min(11))];

        // Operator selector bar + Copy Op -> Op
        section_frame(Color32::from_rgb(24, 28, 36), Color32::from_rgb(76, 136, 205)).show(
            ui,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Select Operator:").strong());
                    for idx in 0u8..4u8 {
                        let is_car = active_algo.is_carrier(idx + 1);
                        let on = st.param(RefaceDxParamId::OpEnabled(idx)) != 0;
                        let tag = if is_car { "CAR" } else { "MOD" };
                        let state_sym = if on { "ON" } else { "OFF" };
                        let lbl = format!("OP {} [{tag}|{state_sym}]", idx + 1);
                        if ui.selectable_label(op == idx, lbl).clicked() && op != idx {
                            ctx.push_cmd(RefaceDxCmd::SelectActiveOp(idx));
                            ctx.unlatch_context_bank();
                        }
                    }

                    ui.separator();
                    ui.label("Copy OP");
                    ui.label(RichText::new(format!("{}", op + 1)).strong());
                    ui.label("->");
                    if self.copy_dst_op == op {
                        self.copy_dst_op = (op + 1) % 4;
                    }
                    egui::ComboBox::from_id_salt("dx_copy_op_dst")
                        .selected_text(format!("OP {}", self.copy_dst_op + 1))
                        .width(68.0)
                        .show_ui(ui, |ui| {
                            for dst in 0u8..4u8 {
                                if dst != op {
                                    ui.selectable_value(
                                        &mut self.copy_dst_op,
                                        dst,
                                        format!("OP {}", dst + 1),
                                    );
                                }
                            }
                        });
                    if ui.button("Copy").clicked() && self.copy_dst_op != op {
                        ctx.push_cmd(RefaceDxCmd::CopyOperator {
                            src: op,
                            dst: self.copy_dst_op,
                        });
                        ctx.set_status(format!(
                            "Copied OP {} -> OP {}",
                            op + 1,
                            self.copy_dst_op + 1
                        ));
                    }
                });
            },
        );

        ui.add_space(6.0);

        // Row 1: Pitch / Frequency / Feedback + Output / Velocity / Modulation / Key Scaling
        let mut op_freq_rect = Rect::NOTHING;
        let mut op_out_rect = Rect::NOTHING;
        let wide_op = ui.available_width() >= 820.0;
        let draw_op_row = |ui: &mut egui::Ui,
                           ctx: &mut HostUiContext<'_, RefaceDx>,
                           op_freq_rect: &mut Rect,
                           op_out_rect: &mut Rect| {
            // Oscillator, Frequency & Feedback
            let r_freq = section_frame(Color32::from_rgb(24, 30, 38), Color32::from_rgb(90, 160, 235))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        let role = if active_algo.is_carrier(op + 1) {
                            "CARRIER"
                        } else {
                            "MODULATOR"
                        };
                        ui.label(
                            RichText::new(format!("OP {} ({role}) - FREQUENCY & FEEDBACK", op + 1))
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(135, 200, 255)),
                        );
                        ui.add_space(4.0);

                        let mut op_on = st.param(RefaceDxParamId::OpEnabled(op)) != 0;
                        let mut freq_mode = st.param(RefaceDxParamId::OpFreqMode(op));
                        let mut fb_type = st.param(RefaceDxParamId::OpFeedbackType(op));

                        ui.horizontal_wrapped(|ui| {
                            if ctx.learnable_checkbox(
                                ui,
                                device,
                                RefaceDxParamId::OpEnabled(op),
                                &mut op_on,
                                "OP Enabled",
                                true,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpEnabled(op),
                                    value: u8::from(op_on),
                                });
                            }

                            ui.label("Freq Mode:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                ("dx_op_freq_mode", op),
                                RefaceDxParamId::OpFreqMode(op),
                                &mut freq_mode,
                                &[(0, "Ratio"), (1, "Fixed (Hz)")],
                                0,
                                92.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFreqMode(op),
                                    value: freq_mode,
                                });
                            }

                            ui.label("FB Wave:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                ("dx_op_fb_type", op),
                                RefaceDxParamId::OpFeedbackType(op),
                                &mut fb_type,
                                &[(0, "Sawtooth"), (1, "Square")],
                                0,
                                88.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFeedbackType(op),
                                    value: fb_type,
                                });
                            }
                        });

                        let coarse = st.param(RefaceDxParamId::OpFreqCoarse(op));
                        let fine = st.param(RefaceDxParamId::OpFreqFine(op));
                        ui.label(
                            RichText::new(format!(
                                "Effective Frequency: {}",
                                format_op_freq(freq_mode, coarse, fine)
                            ))
                            .monospace()
                            .size(11.0)
                            .color(Color32::from_rgb(175, 225, 255)),
                        );

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let mut c_val = coarse;
                            let c_txt = if freq_mode == 0 && c_val == 0 {
                                "0.5x".to_string()
                            } else {
                                format!("{c_val}")
                            };
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpFreqCoarse(op),
                                "Coarse",
                                &mut c_val,
                                0..=31,
                                1,
                                false,
                                Color32::from_rgb(95, 185, 255),
                                46.0,
                                &c_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFreqCoarse(op),
                                    value: c_val,
                                });
                            }

                            let mut f_val = fine;
                            let f_txt = format!(".{f_val:02}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpFreqFine(op),
                                "Fine",
                                &mut f_val,
                                0..=99,
                                0,
                                false,
                                Color32::from_rgb(95, 185, 255),
                                46.0,
                                &f_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFreqFine(op),
                                    value: f_val,
                                });
                            }

                            let mut dt = st.param(RefaceDxParamId::OpDetune(op));
                            let dt_signed = i16::from(dt) - 64;
                            let dt_txt = format!("{dt_signed:+}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpDetune(op),
                                "Detune",
                                &mut dt,
                                0..=127,
                                0x40,
                                true,
                                Color32::from_rgb(140, 210, 255),
                                46.0,
                                &dt_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpDetune(op),
                                    value: dt,
                                });
                            }

                            let mut fb = st.param(RefaceDxParamId::OpFeedbackLevel(op));
                            let fb_txt = format!("{fb}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpFeedbackLevel(op),
                                "Feedback",
                                &mut fb,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(245, 165, 75),
                                46.0,
                                &fb_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFeedbackLevel(op),
                                    value: fb,
                                });
                            }
                        });
                    });
                });
            *op_freq_rect = r_freq.response.rect;

            // Output, Velocity, AMS, Key Scaling
            let r_out = section_frame(Color32::from_rgb(24, 30, 28), Color32::from_rgb(80, 185, 145))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("OUTPUT, VELOCITY, MODULATION & KEY SCALING")
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(115, 225, 175)),
                        );
                        ui.add_space(4.0);

                        ui.horizontal(|ui| {
                            let mut lvl = st.param(RefaceDxParamId::OpLevel(op));
                            let lvl_txt = format!("{lvl}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpLevel(op),
                                "Level",
                                &mut lvl,
                                0..=127,
                                RefaceDxParamId::OpLevel(op).default_value(),
                                false,
                                Color32::from_rgb(90, 220, 165),
                                46.0,
                                &lvl_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpLevel(op),
                                    value: lvl,
                                });
                            }

                            let mut vel = st.param(RefaceDxParamId::OpVelSens(op));
                            let vel_txt = format!("{vel}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpVelSens(op),
                                "Vel Sens",
                                &mut vel,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(120, 210, 180),
                                46.0,
                                &vel_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpVelSens(op),
                                    value: vel,
                                });
                            }

                            let mut amd = st.param(RefaceDxParamId::OpLfoAmd(op));
                            let amd_txt = format!("{amd}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpLfoAmd(op),
                                "AMS (AMD)",
                                &mut amd,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(185, 145, 255),
                                46.0,
                                &amd_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpLfoAmd(op),
                                    value: amd,
                                });
                            }

                            let mut kscr = st.param(RefaceDxParamId::OpKscRate(op));
                            let kscr_txt = format!("{kscr}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpKscRate(op),
                                "KSC-R",
                                &mut kscr,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(130, 195, 235),
                                46.0,
                                &kscr_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpKscRate(op),
                                    value: kscr,
                                });
                            }
                        });

                        ui.horizontal_wrapped(|ui| {
                            let mut pmd_on = st.param(RefaceDxParamId::OpLfoPmdOn(op)) != 0;
                            if ctx.learnable_checkbox(
                                ui,
                                device,
                                RefaceDxParamId::OpLfoPmdOn(op),
                                &mut pmd_on,
                                "LFO PMD On",
                                true,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpLfoPmdOn(op),
                                    value: u8::from(pmd_on),
                                });
                            }
                            let mut peg_on = st.param(RefaceDxParamId::OpPegOn(op)) != 0;
                            if ctx.learnable_checkbox(
                                ui,
                                device,
                                RefaceDxParamId::OpPegOn(op),
                                &mut peg_on,
                                "Pitch EG On",
                                true,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpPegOn(op),
                                    value: u8::from(peg_on),
                                });
                            }
                        });

                        let curve_opts: &[(u8, &str)] =
                            &[(0, "-LIN"), (1, "-EXP"), (2, "+EXP"), (3, "+LIN")];
                        ui.horizontal_wrapped(|ui| {
                            ui.label("KSC L:");
                            let mut ld = st.param(RefaceDxParamId::OpKscLeftDepth(op));
                            if ctx.learnable_drag(
                                ui,
                                device,
                                RefaceDxParamId::OpKscLeftDepth(op),
                                &mut ld,
                                0..=127,
                                0,
                                0.5,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpKscLeftDepth(op),
                                    value: ld,
                                });
                            }
                            let mut lc = st.param(RefaceDxParamId::OpKscLeftCurve(op));
                            if ctx.learnable_combo(
                                ui,
                                device,
                                ("dx_ksc_lc", op),
                                RefaceDxParamId::OpKscLeftCurve(op),
                                &mut lc,
                                curve_opts,
                                0,
                                68.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpKscLeftCurve(op),
                                    value: lc,
                                });
                            }

                            ui.label("R:");
                            let mut rd = st.param(RefaceDxParamId::OpKscRightDepth(op));
                            if ctx.learnable_drag(
                                ui,
                                device,
                                RefaceDxParamId::OpKscRightDepth(op),
                                &mut rd,
                                0..=127,
                                0,
                                0.5,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpKscRightDepth(op),
                                    value: rd,
                                });
                            }
                            let mut rc = st.param(RefaceDxParamId::OpKscRightCurve(op));
                            if ctx.learnable_combo(
                                ui,
                                device,
                                ("dx_ksc_rc", op),
                                RefaceDxParamId::OpKscRightCurve(op),
                                &mut rc,
                                curve_opts,
                                0,
                                68.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpKscRightCurve(op),
                                    value: rc,
                                });
                            }
                        });
                    });
                });
            *op_out_rect = r_out.response.rect;
        };

        if wide_op {
            ui.horizontal_top(|ui| draw_op_row(ui, ctx, &mut op_freq_rect, &mut op_out_rect));
        } else {
            ui.vertical(|ui| draw_op_row(ui, ctx, &mut op_freq_rect, &mut op_out_rect));
        }

        ui.add_space(6.0);

        // Row 2: 4-Stage Rate/Level Operator EG + live vector envelope plot
        let eg_resp = section_frame(Color32::from_rgb(24, 28, 34), Color32::from_rgb(80, 195, 165))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("OP {} - 4-STAGE RATE / LEVEL ENVELOPE GENERATOR", op + 1))
                            .strong()
                            .size(11.5)
                            .color(Color32::from_rgb(115, 230, 195)),
                    );
                    ui.add_space(4.0);

                    let rates = [
                        st.param(RefaceDxParamId::OpEgRate(op, 1)),
                        st.param(RefaceDxParamId::OpEgRate(op, 2)),
                        st.param(RefaceDxParamId::OpEgRate(op, 3)),
                        st.param(RefaceDxParamId::OpEgRate(op, 4)),
                    ];
                    let levels = [
                        st.param(RefaceDxParamId::OpEgLevel(op, 1)),
                        st.param(RefaceDxParamId::OpEgLevel(op, 2)),
                        st.param(RefaceDxParamId::OpEgLevel(op, 3)),
                        st.param(RefaceDxParamId::OpEgLevel(op, 4)),
                    ];

                    ui.horizontal_top(|ui| {
                        draw_rate_level_eg_plot(ui, rates, levels, false, Vec2::new(340.0, 130.0));
                        ui.add_space(10.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                for s in 1u8..=4u8 {
                                    let p = RefaceDxParamId::OpEgRate(op, s);
                                    let mut v = st.param(p);
                                    let txt = format!("{v}");
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        p,
                                        &format!("Rate {s}"),
                                        &mut v,
                                        0..=127,
                                        p.default_value(),
                                        false,
                                        Color32::from_rgb(90, 220, 175),
                                        42.0,
                                        &txt,
                                        None,
                                    ) {
                                        ctx.push_cmd(RefaceDxCmd::SetParam { param: p, value: v });
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                for s in 1u8..=4u8 {
                                    let p = RefaceDxParamId::OpEgLevel(op, s);
                                    let mut v = st.param(p);
                                    let txt = format!("{v}");
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        p,
                                        &format!("Level {s}"),
                                        &mut v,
                                        0..=127,
                                        p.default_value(),
                                        false,
                                        Color32::from_rgb(245, 195, 85),
                                        42.0,
                                        &txt,
                                        None,
                                    ) {
                                        ctx.push_cmd(RefaceDxCmd::SetParam { param: p, value: v });
                                    }
                                }
                            });
                        });
                    });
                });
            });
        #[cfg(test)]
        {
            self.last_layout_rects.op_freq_card = op_freq_rect;
            self.last_layout_rects.op_out_card = op_out_rect;
            self.last_layout_rects.op_eg_card = eg_resp.response.rect;
        }
        let _ = (op_freq_rect, op_out_rect, eg_resp);
    }
}

impl SynthUi<RefaceDx> for RefaceDxUi {
    fn active_tab_id(&self) -> u8 {
        self.active_tab
    }

    fn ui(&mut self, ui: &mut egui::Ui, device: &RefaceDx, ctx: &mut HostUiContext<'_, RefaceDx>) {
        self.render_header(ui, ctx);
        ctx.active_tab_id = self.active_tab;
        ui.add_space(6.0);

        egui::ScrollArea::both()
            .id_salt(("dx_tab_scroll", self.active_tab))
            .auto_shrink([false, false])
            .show(ui, |ui| match self.active_tab {
                0 => self.render_tab_overview(ui, device, ctx),
                _ => self.render_tab_operator(ui, device, ctx),
            });
    }
}

fn section_frame(fill: Color32, border: Color32) -> Frame {
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border.gamma_multiply(0.75)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8))
}

fn format_op_freq(mode: u8, coarse: u8, fine: u8) -> String {
    if mode == 0 {
        if coarse == 0 {
            let ratio = 0.5 + f32::from(fine) * 0.005;
            format!("{ratio:.2}x")
        } else {
            format!("{coarse}.{fine:02}x")
        }
    } else {
        // Fixed frequency display approximation for Yamaha 4-op fixed mode
        let hz = 10.0f32.powf((f32::from(coarse) / 31.0) * 3.0 + (f32::from(fine) / 100.0) * 0.1);
        format!("{hz:.1} Hz")
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_algorithm_diagram(
    ui: &mut egui::Ui,
    algo: &DxAlgorithm,
    size: Vec2,
    selected: bool,
    fb_levels: Option<[u8; 4]>,
    fb_types: Option<[u8; 4]>,
    op_on: Option<[bool; 4]>,
    detailed: bool,
) -> egui::Response {
    let sense = if detailed {
        Sense::hover()
    } else {
        Sense::click()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let painter = ui.painter_at(rect);

    let bg = if selected {
        Color32::from_rgb(24, 42, 62)
    } else if resp.hovered() {
        Color32::from_rgb(28, 34, 44)
    } else {
        Color32::from_rgb(15, 18, 23)
    };
    let border = if selected {
        Color32::from_rgb(110, 195, 255)
    } else {
        Color32::from_rgb(56, 64, 78)
    };
    painter.rect_filled(rect, CornerRadius::same(4), bg);
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(if selected { 1.6 } else { 1.0 }, border),
        egui::StrokeKind::Inside,
    );

    let pad_x = if detailed { 20.0 } else { 8.0 };
    let pad_top = if detailed { 22.0 } else { 13.0 };
    let pad_bot = if detailed { 16.0 } else { 7.0 };
    let plot = Rect::from_min_max(
        Pos2::new(rect.left() + pad_x, rect.top() + pad_top),
        Pos2::new(rect.right() - pad_x, rect.bottom() - pad_bot),
    );
    let node_r = if detailed { 12.5 } else { 6.2 };

    let op_center = |op_1based: u8| -> Pos2 {
        let [nx, ny] = algo.pos(op_1based);
        Pos2::new(
            plot.left() + nx * plot.width(),
            plot.top() + ny * plot.height(),
        )
    };

    // Header label
    painter.text(
        Pos2::new(rect.left() + 4.0, rect.top() + 2.0),
        egui::Align2::LEFT_TOP,
        if detailed {
            format!("ALGO {}", algo.id)
        } else {
            format!("{}", algo.id)
        },
        egui::FontId::monospace(if detailed { 10.5 } else { 9.0 }),
        if selected {
            Color32::from_rgb(145, 215, 255)
        } else {
            Color32::from_gray(175)
        },
    );

    // Output bus line at bottom for carriers
    let bus_y = rect.bottom() - if detailed { 6.0 } else { 3.5 };
    if algo.carriers.len() > 1 {
        let mut xs: Vec<f32> = algo.carriers.iter().map(|&c| op_center(c).x).collect();
        xs.sort_by(|a, b| a.total_cmp(b));
        painter.line_segment(
            [Pos2::new(xs[0], bus_y), Pos2::new(*xs.last().unwrap(), bus_y)],
            Stroke::new(if detailed { 1.6 } else { 1.0 }, Color32::from_rgb(80, 200, 145)),
        );
    }
    for &c in &algo.carriers {
        let p = op_center(c);
        painter.line_segment(
            [Pos2::new(p.x, p.y + node_r), Pos2::new(p.x, bus_y)],
            Stroke::new(if detailed { 1.6 } else { 1.0 }, Color32::from_rgb(80, 200, 145)),
        );
    }

    // Directed modulator -> target edges
    let edge_stroke = Stroke::new(
        if detailed { 1.6 } else { 1.0 },
        Color32::from_rgb(165, 200, 235),
    );
    for &[src, dst] in &algo.edges {
        let p0 = op_center(src);
        let p1 = op_center(dst);
        let dir = (p1 - p0).normalized();
        let start = p0 + dir * node_r;
        let end = p1 - dir * node_r;
        painter.line_segment([start, end], edge_stroke);

        if detailed {
            // Arrowhead pointing into target operator
            let perp = Vec2::new(-dir.y, dir.x);
            let tip = end;
            let left = tip - dir * 5.0 + perp * 3.0;
            let right = tip - dir * 5.0 - perp * 3.0;
            painter.line_segment([left, tip], edge_stroke);
            painter.line_segment([right, tip], edge_stroke);
        }
    }

    // Draw operator nodes (squares for Carriers, circles for Modulators, plus per-op feedback loops)
    for op_1 in 1u8..=4u8 {
        let c = op_center(op_1);
        let is_car = algo.is_carrier(op_1);
        let idx = usize::from(op_1 - 1);
        let enabled = op_on.map_or(true, |arr| arr[idx]);
        let fb_lvl = fb_levels.map_or(0, |arr| arr[idx]);
        let fb_sq = fb_types.map_or(false, |arr| arr[idx] != 0);

        // Feedback loop arc on right side of operator when active (or faint in detailed mode)
        if detailed && fb_lvl > 0 {
            let fb_col = if fb_sq {
                Color32::from_rgb(245, 130, 80)
            } else {
                Color32::from_rgb(245, 200, 75)
            };
            let loop_w = 10.0;
            let loop_pts = vec![
                Pos2::new(c.x + node_r, c.y + 3.0),
                Pos2::new(c.x + node_r + loop_w, c.y + 3.0),
                Pos2::new(c.x + node_r + loop_w, c.y - 5.0),
                Pos2::new(c.x + node_r, c.y - 5.0),
            ];
            painter.add(Shape::line(loop_pts, Stroke::new(1.5, fb_col)));
        }

        let fill = if !enabled {
            Color32::from_rgb(30, 32, 36)
        } else if is_car {
            Color32::from_rgb(35, 125, 88)
        } else {
            Color32::from_rgb(42, 76, 128)
        };
        let stroke_col = if !enabled {
            Color32::from_gray(90)
        } else if is_car {
            Color32::from_rgb(115, 235, 180)
        } else {
            Color32::from_rgb(135, 195, 255)
        };

        if is_car {
            let sq = Rect::from_center_size(c, Vec2::splat(node_r * 1.9));
            painter.rect_filled(sq, CornerRadius::same(2), fill);
            painter.rect_stroke(
                sq,
                CornerRadius::same(2),
                Stroke::new(if detailed { 1.5 } else { 1.0 }, stroke_col),
                egui::StrokeKind::Inside,
            );
        } else {
            painter.circle(
                c,
                node_r,
                fill,
                Stroke::new(if detailed { 1.5 } else { 1.0 }, stroke_col),
            );
        }

        painter.text(
            c,
            egui::Align2::CENTER_CENTER,
            format!("{op_1}"),
            egui::FontId::monospace(if detailed { 10.5 } else { 8.0 }),
            if enabled {
                Color32::WHITE
            } else {
                Color32::from_gray(120)
            },
        );
    }

    resp.on_hover_text(format!("{}: {}", algo.name, algo.description))
}

fn draw_rate_level_eg_plot(
    ui: &mut egui::Ui,
    rates: [u8; 4],
    levels: [u8; 4],
    bipolar_pitch: bool,
    size: Vec2,
) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(13, 16, 20));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_rgb(56, 76, 82)),
        egui::StrokeKind::Inside,
    );

    let pad_x = 12.0;
    let pad_y = 14.0;
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + pad_x, rect.top() + pad_y),
        Pos2::new(rect.right() - pad_x, rect.bottom() - pad_y),
    );
    let w = inner.width();
    let h = inner.height();

    if bipolar_pitch {
        let mid_y = inner.center().y;
        painter.line_segment(
            [Pos2::new(inner.left(), mid_y), Pos2::new(inner.right(), mid_y)],
            Stroke::new(0.8, Color32::from_gray(65)),
        );
    } else {
        for i in 1..4 {
            let y = inner.top() + h * (i as f32 / 4.0);
            painter.line_segment(
                [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
                Stroke::new(0.6, Color32::from_gray(35)),
            );
        }
    }

    let lvl_to_y = |raw: u8| -> f32 {
        let norm = if bipolar_pitch {
            (f32::from(raw.clamp(0x10, 0x70) - 0x10) / 96.0).clamp(0.0, 1.0)
        } else {
            (f32::from(raw.min(127)) / 127.0).clamp(0.0, 1.0)
        };
        inner.bottom() - norm * h
    };

    // Higher Yamaha DX rate = faster transition (shorter segment width)
    let seg_w = |rate: u8| -> f32 {
        let slowness = 1.0 - (f32::from(rate.min(127)) / 127.0);
        (0.04 + slowness * 0.19) * w
    };

    let y0 = lvl_to_y(levels[3]); // Yamaha DX EG starts from L4!
    let x0 = inner.left();
    let x1 = x0 + seg_w(rates[0]);
    let x2 = x1 + seg_w(rates[1]);
    let x3 = x2 + seg_w(rates[2]);
    let x_hold = (x3 + 0.14 * w).min(inner.right() - 0.08 * w);
    let x4 = (x_hold + seg_w(rates[3])).min(inner.right());

    let pts = vec![
        Pos2::new(x0, y0),
        Pos2::new(x1, lvl_to_y(levels[0])),
        Pos2::new(x2, lvl_to_y(levels[1])),
        Pos2::new(x3, lvl_to_y(levels[2])),
        Pos2::new(x_hold, lvl_to_y(levels[2])),
        Pos2::new(x4, lvl_to_y(levels[3])),
    ];

    let line_col = if bipolar_pitch {
        Color32::from_rgb(100, 215, 225)
    } else {
        Color32::from_rgb(90, 225, 175)
    };
    painter.add(Shape::line(pts.clone(), Stroke::new(2.0, line_col)));

    // Key-off dashed marker at x_hold
    painter.line_segment(
        [Pos2::new(x_hold, inner.top()), Pos2::new(x_hold, inner.bottom())],
        Stroke::new(0.8, Color32::from_rgba_unmultiplied(245, 195, 85, 130)),
    );

    // Stage vertex dots
    for &p in &pts[1..=3] {
        painter.circle_filled(p, 2.8, Color32::from_rgb(245, 200, 90));
    }
    painter.circle_filled(pts[5], 2.8, Color32::from_rgb(245, 200, 90));

    resp.on_hover_text("4-Stage Yamaha DX Rate/Level EG (starts at L4 -> R1/L1 -> R2/L2 -> R3/L3 hold -> Key-Off R4/L4)");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dx::RefaceDxState;
    use midi_host_core::{HostPersistedState, MidiLearnEngine};

    #[test]
    fn reface_dx_ui_controls_visible_non_overlapping_and_interactive() {
        let dev = RefaceDx::new();
        let mut ui_state = RefaceDxUi::default();
        let mut persisted = HostPersistedState::for_device(&dev, RefaceDxState::default());
        let mut learn = MidiLearnEngine::default();
        let mut status = String::new();
        let egui_ctx = egui::Context::default();
        let vp = Vec2::new(1220.0, 780.0);

        // Tab 0 layout verification
        ui_state.active_tab = 0;
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                });
            });
            out.textures_delta.clear();
        }
        let r0 = ui_state.last_layout_rects;
        for (name, rect) in [
            ("ALGO_CARD", r0.algo_card),
            ("OP_STRIP", r0.op_strip),
            ("MODE_LFO", r0.mode_lfo),
            ("PITCH_EG", r0.pitch_eg),
            ("EFFECTS", r0.effects),
        ] {
            assert!(
                rect.width() >= 180.0 && rect.height() >= 120.0,
                "{name} collapsed: {rect:?}"
            );
            assert!(
                rect.right() <= vp.x + 1.0,
                "{name} overflowed right of 1220px viewport: {rect:?}"
            );
        }
        assert!(!r0.mode_lfo.shrink(1.0).intersects(r0.pitch_eg.shrink(1.0)));
        assert!(!r0.pitch_eg.shrink(1.0).intersects(r0.effects.shrink(1.0)));

        // Click Algorithm 8 diagram card -> must emit SetAlgorithm(7)
        let click_pos = r0.algo_btn_8.center();
        let mut emitted = Vec::new();
        for (t, events) in [
            (
                0.10,
                vec![
                    egui::Event::PointerMoved(click_pos),
                    egui::Event::PointerButton {
                        pos: click_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ),
            (
                0.15,
                vec![egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(t),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                    emitted.extend(hctx.pending_cmds);
                });
            });
            out.textures_delta.clear();
        }
        assert!(
            emitted.contains(&RefaceDxCmd::SetAlgorithm(7)),
            "clicking ALGO 8 diagram must emit SetAlgorithm(7), got {emitted:?}"
        );

        // Tab 1 layout verification across viewports
        ui_state.active_tab = 1;
        for (w, h) in [(1220.0, 780.0), (880.0, 620.0), (640.0, 480.0)] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 1, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                });
            });
            out.textures_delta.clear();
            let r1 = ui_state.last_layout_rects;
            assert!(r1.op_freq_card.width() >= 250.0);
            assert!(r1.op_out_card.width() >= 250.0);
            assert!(r1.op_eg_card.width() >= 300.0);
            assert!(!r1.op_freq_card.shrink(1.0).intersects(r1.op_out_card.shrink(1.0)));
        }
    }
}
