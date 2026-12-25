//! Part Synth & Modulation Matrix tab for [`Sc88ProUi`].

use egui::Color32;
use midi_host_ui::viz::segmented_toggle;
use midi_host_ui::HostUiContext;

use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::state::{ModDest, ModSource, PartModMatrix, RhythmMode};

use super::{hardware_module_frame, render_part_strip, viz_ui, PartSynthSubTab, Sc88ProUi};

impl Sc88ProUi {
    pub(super) fn render_part_synth_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let part_idx = state.selected_part.min(15);
        let p = &state.parts[usize::from(part_idx)];
        let viewport_w = (ui.available_width() - 14.0).max(260.0);

        let scroll_out = egui::ScrollArea::both()
            .id_salt("part_synth_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                let mut modified_mod_cells = 0usize;
                for &src in &ModSource::ALL {
                    for &dst in &ModDest::ALL {
                        let cur = if src == ModSource::Bend && dst == ModDest::Pitch {
                            p.effective_bend_pitch()
                        } else {
                            p.mod_matrix.get(src, dst)
                        };
                        if cur != PartModMatrix::default_raw(src, dst) {
                            modified_mod_cells += 1;
                        }
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    render_part_strip(ui, &state, |new_p| {
                        ctx.push_cmd(Sc88ProCmd::SelectPart { part: new_p });
                        ctx.unlatch_context_bank();
                    });
                    ui.separator();
                    let mut cur_rm = p.effective_rhythm_mode();
                    if segmented_toggle(
                        ui,
                        &mut cur_rm,
                        &[
                            (RhythmMode::Normal, RhythmMode::Normal.label()),
                            (RhythmMode::DrumMap1, RhythmMode::DrumMap1.label()),
                            (RhythmMode::DrumMap2, RhythmMode::DrumMap2.label()),
                        ],
                    ) {
                        ctx.push_cmd(Sc88ProCmd::SetPartRhythmMode {
                            part: part_idx,
                            mode: cur_rm,
                        });
                    }
                    ui.separator();
                    if ui
                        .selectable_label(
                            self.part_synth_subtab == PartSynthSubTab::TonePitch,
                            "Tone & Pitch",
                        )
                        .clicked()
                    {
                        self.part_synth_subtab = PartSynthSubTab::TonePitch;
                    }
                    let mod_lbl = if modified_mod_cells > 0 {
                        format!("Mod Matrix ({modified_mod_cells})")
                    } else {
                        "Mod Matrix".to_string()
                    };
                    if ui
                        .selectable_label(
                            self.part_synth_subtab == PartSynthSubTab::ModMatrix,
                            mod_lbl,
                        )
                        .clicked()
                    {
                        self.part_synth_subtab = PartSynthSubTab::ModMatrix;
                    }
                    let modified_scale_notes = p.scale_tuning.iter().filter(|&&c| c != 0).count();
                    let scale_lbl = if modified_scale_notes > 0 {
                        format!("Scale Tuning ({modified_scale_notes})")
                    } else {
                        "Scale Tuning".to_string()
                    };
                    if ui
                        .selectable_label(
                            self.part_synth_subtab == PartSynthSubTab::ScaleTuning,
                            scale_lbl,
                        )
                        .clicked()
                    {
                        self.part_synth_subtab = PartSynthSubTab::ScaleTuning;
                    }
                    if self.part_synth_subtab == PartSynthSubTab::TonePitch {
                        ui.separator();
                        if ui.button("Reset Part Offsets").clicked() {
                            for (id, val) in [
                                (Sc88ProParamId::PartCutoff(part_idx), 64),
                                (Sc88ProParamId::PartResonance(part_idx), 64),
                                (Sc88ProParamId::PartAttack(part_idx), 64),
                                (Sc88ProParamId::PartDecay(part_idx), 64),
                                (Sc88ProParamId::PartRelease(part_idx), 64),
                                (Sc88ProParamId::PartVibratoRate(part_idx), 64),
                                (Sc88ProParamId::PartVibratoDepth(part_idx), 64),
                                (Sc88ProParamId::PartVibratoDelay(part_idx), 64),
                                (Sc88ProParamId::PartKeyShift(part_idx), 64),
                                (Sc88ProParamId::PartFineTune(part_idx), 64),
                                (Sc88ProParamId::PartPitchBendRange(part_idx), 0x42),
                                (Sc88ProParamId::PartPortamentoOn(part_idx), 0),
                                (Sc88ProParamId::PartPortamentoTime(part_idx), 0),
                            ] {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: val });
                            }
                            ctx.unlatch_context_bank();
                            ctx.set_status(format!(
                                "Reset Part {} synth parameters to neutral",
                                part_idx + 1
                            ));
                        }
                    }
                });

                ui.add_space(6.0);

                if self.part_synth_subtab == PartSynthSubTab::ModMatrix {
                    viz_ui::render_mod_matrix_heatmap(
                        ui, device, &state, part_idx, viewport_w, ctx,
                    );
                    return ui.min_rect().width();
                }
                if self.part_synth_subtab == PartSynthSubTab::ScaleTuning {
                    self.render_scale_tuning_panel(ui, device, &state, part_idx, viewport_w, ctx);
                    return ui.min_rect().width();
                }

                let render_left_col =
                    |ui: &mut egui::Ui, max_w: f32, ctx: &mut HostUiContext<'_, Sc88Pro>| {
                        ui.set_max_width(max_w);
                        hardware_module_frame(
                            ui,
                            "TVF — TIME VARIANT FILTER",
                            Color32::from_rgb(56, 155, 220),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    let mut cut = p.cutoff;
                                    let disp = format!("{:+}", i32::from(cut) - 64);
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartCutoff(part_idx),
                                        "Cutoff",
                                        &mut cut,
                                        0..=127,
                                        64,
                                        true,
                                        Color32::from_rgb(80, 195, 255),
                                        48.0,
                                        &disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartCutoff(part_idx),
                                            value: cut,
                                        });
                                    }

                                    let mut res = p.resonance;
                                    let disp = format!("{:+}", i32::from(res) - 64);
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartResonance(part_idx),
                                        "Resonance",
                                        &mut res,
                                        0..=127,
                                        64,
                                        true,
                                        Color32::from_rgb(80, 195, 255),
                                        48.0,
                                        &disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartResonance(part_idx),
                                            value: res,
                                        });
                                    }
                                });
                                viz_ui::render_bipolar_delta_bars(
                                    ui,
                                    (max_w - 20.0).max(160.0),
                                    "TVF Offset (relative, not absolute Hz)",
                                    "-64",
                                    "+63",
                                    &[("Cutoff", p.cutoff), ("Reso", p.resonance)],
                                );
                            },
                        );

                        ui.add_space(6.0);

                        hardware_module_frame(
                            ui,
                            "TVA / TVF ENVELOPE",
                            Color32::from_rgb(76, 185, 110),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (lbl, cur, id) in [
                                        ("Attack", p.attack, Sc88ProParamId::PartAttack(part_idx)),
                                        ("Decay", p.decay, Sc88ProParamId::PartDecay(part_idx)),
                                        (
                                            "Release",
                                            p.release,
                                            Sc88ProParamId::PartRelease(part_idx),
                                        ),
                                    ] {
                                        let mut val = cur;
                                        let disp = format!("{:+}", i32::from(val) - 64);
                                        if ctx.learnable_knob(
                                            ui,
                                            device,
                                            id,
                                            lbl,
                                            &mut val,
                                            0..=127,
                                            64,
                                            true,
                                            Color32::from_rgb(110, 225, 140),
                                            46.0,
                                            &disp,
                                            None,
                                        ) {
                                            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                                id,
                                                value: val,
                                            });
                                        }
                                    }
                                });
                                viz_ui::render_bipolar_delta_bars(
                                    ui,
                                    (max_w - 20.0).max(160.0),
                                    "TVA/TVF Env Offset (relative, not absolute ms)",
                                    "Faster (-64)",
                                    "Slower (+63)",
                                    &[
                                        ("Attack", p.attack),
                                        ("Decay", p.decay),
                                        ("Release", p.release),
                                    ],
                                );
                            },
                        );
                    };

                let render_right_col =
                    |ui: &mut egui::Ui, max_w: f32, ctx: &mut HostUiContext<'_, Sc88Pro>| {
                        ui.set_max_width(max_w);
                        hardware_module_frame(
                            ui,
                            "PART SYSTEM FX SENDS",
                            Color32::from_rgb(65, 175, 175),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (lbl, cur, def, id) in [
                                        (
                                            "Reverb",
                                            p.reverb_send,
                                            40,
                                            Sc88ProParamId::PartReverbSend(part_idx),
                                        ),
                                        (
                                            "Chorus",
                                            p.chorus_send,
                                            0,
                                            Sc88ProParamId::PartChorusSend(part_idx),
                                        ),
                                        (
                                            "Delay",
                                            p.delay_send,
                                            0,
                                            Sc88ProParamId::PartDelaySend(part_idx),
                                        ),
                                    ] {
                                        let mut val = cur;
                                        let disp = format!("{val}");
                                        if ctx.learnable_knob(
                                            ui,
                                            device,
                                            id,
                                            lbl,
                                            &mut val,
                                            0..=127,
                                            def,
                                            false,
                                            Color32::from_rgb(80, 210, 210),
                                            44.0,
                                            &disp,
                                            None,
                                        ) {
                                            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                                id,
                                                value: val,
                                            });
                                        }
                                    }
                                });
                            },
                        );

                        ui.add_space(6.0);

                        hardware_module_frame(
                            ui,
                            "VIBRATO (LFO)",
                            Color32::from_rgb(165, 110, 220),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (lbl, cur, id) in [
                                        (
                                            "Rate",
                                            p.vibrato_rate,
                                            Sc88ProParamId::PartVibratoRate(part_idx),
                                        ),
                                        (
                                            "Depth",
                                            p.vibrato_depth,
                                            Sc88ProParamId::PartVibratoDepth(part_idx),
                                        ),
                                        (
                                            "Delay",
                                            p.vibrato_delay,
                                            Sc88ProParamId::PartVibratoDelay(part_idx),
                                        ),
                                    ] {
                                        let mut val = cur;
                                        let disp = format!("{:+}", i32::from(val) - 64);
                                        if ctx.learnable_knob(
                                            ui,
                                            device,
                                            id,
                                            lbl,
                                            &mut val,
                                            0..=127,
                                            64,
                                            true,
                                            Color32::from_rgb(190, 135, 250),
                                            44.0,
                                            &disp,
                                            None,
                                        ) {
                                            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                                id,
                                                value: val,
                                            });
                                        }
                                    }
                                });
                            },
                        );

                        ui.add_space(6.0);

                        hardware_module_frame(
                            ui,
                            "PITCH, TUNING & PORTAMENTO",
                            Color32::from_rgb(225, 155, 65),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    let mut pb = p.pitch_bend_range;
                                    let pb_disp = format!("{} st", i32::from(pb) - 64);
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartPitchBendRange(part_idx),
                                        "Bend Rng",
                                        &mut pb,
                                        0x40..=0x58,
                                        0x42,
                                        false,
                                        Color32::from_rgb(245, 175, 80),
                                        44.0,
                                        &pb_disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartPitchBendRange(part_idx),
                                            value: pb,
                                        });
                                    }

                                    let mut ks = p.key_shift;
                                    let ks_disp = format!("{:+} st", i32::from(ks) - 64);
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartKeyShift(part_idx),
                                        "Coarse",
                                        &mut ks,
                                        0x28..=0x58,
                                        64,
                                        true,
                                        Color32::from_rgb(245, 175, 80),
                                        44.0,
                                        &ks_disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartKeyShift(part_idx),
                                            value: ks,
                                        });
                                    }

                                    let mut ft = p.fine_tune;
                                    let cents =
                                        ((f32::from(ft) - 64.0) * (100.0 / 64.0)).round() as i32;
                                    let ft_disp = format!("{cents:+} ct");
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartFineTune(part_idx),
                                        "Fine Tune",
                                        &mut ft,
                                        0..=127,
                                        64,
                                        true,
                                        Color32::from_rgb(245, 175, 80),
                                        44.0,
                                        &ft_disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartFineTune(part_idx),
                                            value: ft,
                                        });
                                    }

                                    let mut pt = p.portamento_time;
                                    let pt_disp = format!("{pt}");
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartPortamentoTime(part_idx),
                                        "Porta Tm",
                                        &mut pt,
                                        0..=127,
                                        0,
                                        false,
                                        Color32::from_rgb(245, 175, 80),
                                        44.0,
                                        &pt_disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartPortamentoTime(part_idx),
                                            value: pt,
                                        });
                                    }
                                });

                                ui.add_space(4.0);
                                let mut porta_on = p.portamento_on;
                                if ctx.learnable_checkbox(
                                    ui,
                                    device,
                                    Sc88ProParamId::PartPortamentoOn(part_idx),
                                    &mut porta_on,
                                    "Portamento Switch (CC#65)",
                                    false,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: Sc88ProParamId::PartPortamentoOn(part_idx),
                                        value: u8::from(porta_on),
                                    });
                                }
                            },
                        );
                    };

                let gap = 8.0;
                if viewport_w >= 760.0 {
                    let col_w = ((viewport_w - gap) / 2.0).floor();
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            render_left_col(ui, col_w, ctx);
                        });
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            render_right_col(ui, col_w, ctx);
                        });
                    });
                } else {
                    render_left_col(ui, viewport_w, ctx);
                    ui.add_space(6.0);
                    render_right_col(ui, viewport_w, ctx);
                }
                ui.min_rect().width()
            });
        #[cfg(test)]
        {
            self.last_content_width = self.last_content_width.max(scroll_out.inner);
        }
        let _ = scroll_out;
    }
}
