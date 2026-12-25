//! 16-part Mixer tab for [`Sc88ProUi`].

use egui::{Color32, RichText, Vec2};
use midi_host_ui::viz::{segmented_toggle, COLOR_SECONDARY_AMBER};
use midi_host_ui::HostUiContext;

use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::state::RhythmMode;

use super::{
    current_part_voice_label, format_pan_gs, render_activity_led, viz_ui, Sc88ProTab, Sc88ProUi,
};

impl Sc88ProUi {
    pub(super) fn render_mixer_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let group_b = state.double_module_mode && state.editing_group_b;
        let parts_slice = if group_b {
            &state.parts_b
        } else {
            &state.parts
        };
        let any_solo = parts_slice.iter().any(|p| p.soloed);
        let viewport_w = (ui.available_width() - 14.0).max(240.0);

        egui::ScrollArea::both()
            .id_salt("mixer_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if state.double_module_mode {
                        let mut grp_b = state.editing_group_b;
                        if segmented_toggle(
                            ui,
                            &mut grp_b,
                            &[(false, "Group A (1-16)"), (true, "Group B (17-32)")],
                        ) {
                            ctx.push_cmd(Sc88ProCmd::SetEditingGroupB(grp_b));
                        }
                        ui.label(
                            RichText::new("MODE-2 Double: EQ & Out disabled")
                                .size(10.5)
                                .color(COLOR_SECONDARY_AMBER),
                        );
                        ui.separator();
                    }
                    if ui
                        .add(egui::Button::new("2D Mix Stage").selected(self.show_mix_stage))
                        .on_hover_text("Toggle interactive Pan × Wet Send stereo mix stage")
                        .clicked()
                    {
                        self.show_mix_stage = !self.show_mix_stage;
                    }
                    if self.show_mix_stage {
                        ui.label(RichText::new("Y-Axis:").size(11.0).weak());
                        let _ = segmented_toggle(
                            ui,
                            &mut self.mix_stage_y,
                            &[
                                (
                                    viz_ui::MixStageYAxis::Reverb,
                                    viz_ui::MixStageYAxis::Reverb.label(),
                                ),
                                (
                                    viz_ui::MixStageYAxis::Chorus,
                                    viz_ui::MixStageYAxis::Chorus.label(),
                                ),
                                (
                                    viz_ui::MixStageYAxis::Delay,
                                    viz_ui::MixStageYAxis::Delay.label(),
                                ),
                                (
                                    viz_ui::MixStageYAxis::MaxWet,
                                    viz_ui::MixStageYAxis::MaxWet.label(),
                                ),
                            ],
                        );
                    }
                });

                if self.show_mix_stage {
                    ui.add_space(4.0);
                    viz_ui::render_mix_stage(ui, device, &state, self.mix_stage_y, viewport_w, ctx);
                    ui.add_space(6.0);
                }

                let grid_resp = ui.scope(|ui| {
                    ui.spacing_mut().interact_size.x = 30.0;
                    ui.spacing_mut().item_spacing.x = 3.0;
                    egui::Grid::new("sc88pro_mixer_grid")
                        .striped(true)
                        .spacing([4.0, 3.0])
                        .show(ui, |ui| {
                            for h in [
                                "Part",
                                "Ch",
                                "Mode",
                                "Tone / Drum Set",
                                "Level",
                                "Pan",
                                "Rnd",
                                "Rev",
                                "Cho",
                                "Dly",
                                "EQ",
                                "Out",
                                "EFX",
                                "M",
                                "S",
                            ] {
                                ui.label(
                                    RichText::new(h)
                                        .strong()
                                        .size(11.5)
                                        .color(Color32::from_gray(205)),
                                );
                            }
                            ui.end_row();

                            for part_idx in 0u8..16u8 {
                                let p = &parts_slice[usize::from(part_idx)];
                                let is_selected = state.selected_part == part_idx;
                                let is_silenced = p.muted || (any_solo && !p.soloed);
                                let rmode = p.effective_rhythm_mode();
                                let disp_num = if group_b { part_idx + 17 } else { part_idx + 1 };

                                let part_lbl = if rmode.is_drum() {
                                    format!("P{:02}*", disp_num)
                                } else {
                                    format!("P{:02}", disp_num)
                                };
                                let part_btn = if is_selected {
                                    RichText::new(part_lbl)
                                        .monospace()
                                        .strong()
                                        .color(Color32::WHITE)
                                } else {
                                    RichText::new(part_lbl).monospace()
                                };
                                let led_intensity = if p.midi_channel < 16 {
                                    ctx.telemetry.channel_led[usize::from(p.midi_channel)]
                                } else {
                                    0.0
                                };
                                ui.horizontal(|ui| {
                                    render_activity_led(ui, led_intensity, is_silenced);
                                    if ui
                                        .add(
                                            egui::Button::new(part_btn)
                                                .min_size(Vec2::new(36.0, 22.0))
                                                .selected(is_selected),
                                        )
                                        .on_hover_text("Select active part")
                                        .clicked()
                                        && state.selected_part != part_idx
                                    {
                                        ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
                                        ctx.unlatch_context_bank();
                                    }
                                });

                                if group_b {
                                    let ch_text = if p.midi_channel < 16 {
                                        format!("{}", p.midi_channel + 1)
                                    } else {
                                        "OFF".to_string()
                                    };
                                    egui::ComboBox::from_id_salt(("mixer_b_ch", part_idx))
                                        .selected_text(ch_text)
                                        .width(38.0)
                                        .show_ui(ui, |ui| {
                                            for ch in 0u8..=16u8 {
                                                let lbl = if ch < 16 {
                                                    format!("{}", ch + 1)
                                                } else {
                                                    "OFF".to_string()
                                                };
                                                if ui
                                                    .selectable_label(p.midi_channel == ch, lbl)
                                                    .clicked()
                                                    && p.midi_channel != ch
                                                {
                                                    let mut next = p.clone();
                                                    next.midi_channel = ch;
                                                    ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                                        part: part_idx,
                                                        updated: Box::new(next),
                                                    });
                                                }
                                            }
                                        });

                                    let mut rm_val = rmode.as_u8();
                                    egui::ComboBox::from_id_salt(("mixer_b_rm", part_idx))
                                        .selected_text(rmode.label())
                                        .width(56.0)
                                        .show_ui(ui, |ui| {
                                            for (v, lbl) in
                                                [(0u8, "Normal"), (1, "Drum 1"), (2, "Drum 2")]
                                            {
                                                if ui.selectable_label(rm_val == v, lbl).clicked() {
                                                    rm_val = v;
                                                    let mut next = p.clone();
                                                    next.set_rhythm_mode(RhythmMode::from_u8(v));
                                                    ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                                        part: part_idx,
                                                        updated: Box::new(next),
                                                    });
                                                }
                                            }
                                        });

                                    let voice_lbl =
                                        format!("MSB {:03} PC {:03}", p.bank_msb, p.program + 1);
                                    ui.add_sized(
                                        Vec2::new(124.0, 22.0),
                                        egui::Label::new(
                                            RichText::new(voice_lbl).monospace().size(11.0),
                                        )
                                        .truncate(),
                                    );

                                    let mut lvl = p.level;
                                    if ui.add(egui::Slider::new(&mut lvl, 0..=127)).changed() {
                                        let mut next = p.clone();
                                        next.level = lvl;
                                        ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                            part: part_idx,
                                            updated: Box::new(next),
                                        });
                                    }

                                    let mut pan = p.pan.clamp(1, 127);
                                    if ui.add(egui::Slider::new(&mut pan, 1..=127)).changed() {
                                        let mut next = p.clone();
                                        next.pan = pan;
                                        next.random_pan = false;
                                        ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                            part: part_idx,
                                            updated: Box::new(next),
                                        });
                                    }

                                    if ui
                                        .add(egui::Button::new("Rnd").selected(p.random_pan))
                                        .clicked()
                                    {
                                        let mut next = p.clone();
                                        next.random_pan = !p.random_pan;
                                        ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                            part: part_idx,
                                            updated: Box::new(next),
                                        });
                                    }

                                    let mut rev = p.reverb_send;
                                    if ui
                                        .add(egui::DragValue::new(&mut rev).range(0..=127))
                                        .changed()
                                    {
                                        let mut next = p.clone();
                                        next.reverb_send = rev;
                                        ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                            part: part_idx,
                                            updated: Box::new(next),
                                        });
                                    }

                                    let mut cho = p.chorus_send;
                                    if ui
                                        .add(egui::DragValue::new(&mut cho).range(0..=127))
                                        .changed()
                                    {
                                        let mut next = p.clone();
                                        next.chorus_send = cho;
                                        ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                            part: part_idx,
                                            updated: Box::new(next),
                                        });
                                    }

                                    let mut dly = p.delay_send;
                                    if ui
                                        .add(egui::DragValue::new(&mut dly).range(0..=127))
                                        .changed()
                                    {
                                        let mut next = p.clone();
                                        next.delay_send = dly;
                                        ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                            part: part_idx,
                                            updated: Box::new(next),
                                        });
                                    }

                                    ui.add_enabled_ui(false, |ui| {
                                        let _ = ui
                                            .add(egui::Button::new("EQ").selected(p.eq_enabled))
                                            .on_disabled_hover_text(
                                                "Disabled in Double Module Mode",
                                            );
                                        let _ = ui.button("Out").on_disabled_hover_text(
                                            "Disabled in Double Module Mode",
                                        );
                                    });

                                    if ui
                                        .add(egui::Button::new("EFX").selected(p.efx_enabled))
                                        .clicked()
                                    {
                                        let mut next = p.clone();
                                        next.efx_enabled = !p.efx_enabled;
                                        ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                            part: part_idx,
                                            updated: Box::new(next),
                                        });
                                    }

                                    if ui
                                        .add(
                                            egui::Button::new("M")
                                                .min_size(Vec2::new(22.0, 22.0))
                                                .selected(p.muted),
                                        )
                                        .clicked()
                                    {
                                        let mut next = p.clone();
                                        next.muted = !p.muted;
                                        ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                            part: part_idx,
                                            updated: Box::new(next),
                                        });
                                    }

                                    if ui
                                        .add(
                                            egui::Button::new("S")
                                                .min_size(Vec2::new(22.0, 22.0))
                                                .selected(p.soloed),
                                        )
                                        .clicked()
                                    {
                                        let mut next = p.clone();
                                        next.soloed = !p.soloed;
                                        ctx.push_cmd(Sc88ProCmd::UpdatePartB {
                                            part: part_idx,
                                            updated: Box::new(next),
                                        });
                                    }

                                    ui.end_row();
                                    continue;
                                }

                                let ch_text = if p.midi_channel < 16 {
                                    format!("{}", p.midi_channel + 1)
                                } else {
                                    "OFF".to_string()
                                };
                                egui::ComboBox::from_id_salt(("mixer_ch", part_idx))
                                    .selected_text(ch_text)
                                    .width(38.0)
                                    .show_ui(ui, |ui| {
                                        for ch in 0u8..=16u8 {
                                            let lbl = if ch < 16 {
                                                format!("{}", ch + 1)
                                            } else {
                                                "OFF".to_string()
                                            };
                                            if ui
                                                .selectable_label(p.midi_channel == ch, lbl)
                                                .clicked()
                                                && p.midi_channel != ch
                                            {
                                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                                    id: Sc88ProParamId::PartRxChannel(part_idx),
                                                    value: ch,
                                                });
                                            }
                                        }
                                    });

                                let mut rm_val = rmode.as_u8();
                                if ctx.learnable_combo(
                                    ui,
                                    device,
                                    ("mixer_rhythm_mode", part_idx),
                                    Sc88ProParamId::PartRhythmMap(part_idx),
                                    &mut rm_val,
                                    &[(0, "Normal"), (1, "Drum 1"), (2, "Drum 2")],
                                    if part_idx == 9 { 1 } else { 0 },
                                    56.0,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetPartRhythmMode {
                                        part: part_idx,
                                        mode: RhythmMode::from_u8(rm_val),
                                    });
                                }

                                let voice_label = current_part_voice_label(&state, part_idx);
                                let mut voice_text = RichText::new(voice_label).size(11.5);
                                if is_silenced {
                                    voice_text = voice_text.weak();
                                }
                                if ui
                                    .add_sized(
                                        Vec2::new(124.0, 22.0),
                                        egui::Button::new(voice_text)
                                            .selected(is_selected)
                                            .truncate(),
                                    )
                                    .on_hover_text("Click to browse tones/drums for this part")
                                    .clicked()
                                {
                                    if state.selected_part != part_idx {
                                        ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
                                    }
                                    self.focus_browser_on_part(&state, part_idx);
                                    self.active_tab = Sc88ProTab::Browser;
                                    ctx.unlatch_context_bank();
                                }

                                let mut level = p.level;
                                ui.scope(|ui| {
                                    ui.spacing_mut().slider_width = 56.0;
                                    if ctx.learnable_slider::<fn(u8) -> String>(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartLevel(part_idx),
                                        &mut level,
                                        0..=127,
                                        100,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartLevel(part_idx),
                                            value: level,
                                        });
                                    }
                                });

                                let mut pan = p.pan.clamp(1, 127);
                                ui.scope(|ui| {
                                    ui.spacing_mut().slider_width = 50.0;
                                    if ctx.learnable_slider(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartPan(part_idx),
                                        &mut pan,
                                        1..=127,
                                        64,
                                        Some(format_pan_gs),
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartPan(part_idx),
                                            value: pan,
                                        });
                                    }
                                });

                                let mut rnd_pan = p.random_pan;
                                if ctx.learnable_toggle_button(
                                    ui,
                                    device,
                                    Sc88ProParamId::PartRandomPan(part_idx),
                                    &mut rnd_pan,
                                    "Rnd",
                                    false,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetPartRandomPan {
                                        part: part_idx,
                                        enabled: rnd_pan,
                                    });
                                }

                                let mut rev = p.reverb_send;
                                if ctx.learnable_drag(
                                    ui,
                                    device,
                                    Sc88ProParamId::PartReverbSend(part_idx),
                                    &mut rev,
                                    0..=127,
                                    40,
                                    0.5,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: Sc88ProParamId::PartReverbSend(part_idx),
                                        value: rev,
                                    });
                                }

                                let mut cho = p.chorus_send;
                                if ctx.learnable_drag(
                                    ui,
                                    device,
                                    Sc88ProParamId::PartChorusSend(part_idx),
                                    &mut cho,
                                    0..=127,
                                    0,
                                    0.5,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: Sc88ProParamId::PartChorusSend(part_idx),
                                        value: cho,
                                    });
                                }

                                let mut dly = p.delay_send;
                                if ctx.learnable_drag(
                                    ui,
                                    device,
                                    Sc88ProParamId::PartDelaySend(part_idx),
                                    &mut dly,
                                    0..=127,
                                    0,
                                    0.5,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: Sc88ProParamId::PartDelaySend(part_idx),
                                        value: dly,
                                    });
                                }

                                ui.add_enabled_ui(!state.double_module_mode, |ui| {
                                    let mut eq_on = p.eq_enabled;
                                    if ctx.learnable_toggle_button(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartEqEnabled(part_idx),
                                        &mut eq_on,
                                        "EQ",
                                        true,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetPartEqEnabled {
                                            part: part_idx,
                                            enabled: eq_on,
                                        });
                                    }
                                })
                                .response
                                .on_disabled_hover_text(
                                    "Disabled in Double Module Mode (00 00 7F = 01)",
                                );

                                ui.add_enabled_ui(!state.double_module_mode, |ui| {
                                    let mut out_assign = p.output_assign;
                                    if ctx.learnable_combo(
                                        ui,
                                        device,
                                        ("mixer_output_assign", part_idx),
                                        Sc88ProParamId::PartOutputAssign(part_idx),
                                        &mut out_assign,
                                        &[(0, "1"), (1, "2"), (2, "2L"), (3, "2R")],
                                        0,
                                        36.0,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartOutputAssign(part_idx),
                                            value: out_assign,
                                        });
                                    }
                                })
                                .response
                                .on_disabled_hover_text(
                                    "Disabled in Double Module Mode (00 00 7F = 01)",
                                );

                                let mut efx_on = p.efx_enabled;
                                if ctx.learnable_toggle_button(
                                    ui,
                                    device,
                                    Sc88ProParamId::PartEfxEnabled(part_idx),
                                    &mut efx_on,
                                    "EFX",
                                    false,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetPartEfxEnabled {
                                        part: part_idx,
                                        enabled: efx_on,
                                    });
                                }

                                let mute_btn = egui::Button::new(
                                    RichText::new("M").strong().color(if p.muted {
                                        Color32::WHITE
                                    } else {
                                        Color32::from_gray(190)
                                    }),
                                )
                                .min_size(Vec2::new(22.0, 22.0))
                                .fill(if p.muted {
                                    Color32::from_rgb(170, 50, 45)
                                } else {
                                    Color32::from_rgb(33, 37, 45)
                                });
                                if ui.add(mute_btn).on_hover_text("Mute part").clicked() {
                                    ctx.push_cmd(Sc88ProCmd::SetPartMute {
                                        part: part_idx,
                                        muted: !p.muted,
                                    });
                                }

                                let solo_btn = egui::Button::new(
                                    RichText::new("S").strong().color(if p.soloed {
                                        Color32::BLACK
                                    } else {
                                        Color32::from_gray(190)
                                    }),
                                )
                                .min_size(Vec2::new(22.0, 22.0))
                                .fill(if p.soloed {
                                    Color32::from_rgb(235, 185, 55)
                                } else {
                                    Color32::from_rgb(33, 37, 45)
                                });
                                if ui.add(solo_btn).on_hover_text("Solo part").clicked() {
                                    ctx.push_cmd(Sc88ProCmd::SetPartSolo {
                                        part: part_idx,
                                        soloed: !p.soloed,
                                    });
                                }

                                ui.end_row();
                            }
                        })
                });
                #[cfg(test)]
                {
                    self.last_content_width = self
                        .last_content_width
                        .max(grid_resp.inner.response.rect.width());
                }
                let _ = grid_resp;
            });
    }
}
