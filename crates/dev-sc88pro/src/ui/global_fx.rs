//! Global Reverb, Chorus, Delay, and 2-Band EQ tabs for [`Sc88ProUi`].

use egui::{Color32, RichText};
use midi_host_core::{subdivision_ms, NoteSubdivision};
use midi_host_ui::HostUiContext;

use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::sc88pro_viz::{
    global_delay_center_ms, global_delay_ratio_multiplier, nearest_global_delay_center_byte,
};

use super::{hardware_module_frame, viz_ui, Sc88ProUi};

impl Sc88ProUi {
    pub(super) fn render_global_rev_cho_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let viewport_w = (ui.available_width() - 16.0).max(240.0);

        let scroll_out = egui::ScrollArea::both()
            .id_salt("global_rev_cho_scroll")
            .min_scrolled_height(48.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                if state.system.patch_name != self.last_synced_patch_name {
                    self.patch_name_draft = state.system.patch_name.clone();
                    self.last_synced_patch_name = state.system.patch_name.clone();
                }

                hardware_module_frame(
                    ui,
                    "GLOBAL SYSTEM & HARDWARE LCD (40 00 00..06 • 40 01 00)",
                    Color32::from_rgb(240, 175, 80),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let mut cents = f32::from(state.system.master_tune_tenths) / 10.0;
                            let hz = 440.0 * 2.0f64.powf(f64::from(cents) / 1200.0);
                            ui.label("Master Tune:");
                            let tune_resp = ui
                                .add(
                                    egui::DragValue::new(&mut cents)
                                        .range(-100.0..=100.0)
                                        .speed(0.1)
                                        .max_decimals(1)
                                        .suffix(" ct"),
                                )
                                .on_hover_text(format!(
                                    "40 00 00..03 nibblized ({:.2} Hz at A4) • Right-click for MIDI Learn",
                                    hz
                                ));
                            if tune_resp.changed() {
                                let next_tenths = (cents * 10.0).round() as i16;
                                ctx.push_cmd(Sc88ProCmd::SetMasterTuneTenths(next_tenths));
                                ctx.unlatch_param(device, &Sc88ProParamId::MasterTune);
                            }
                            if ctx.attach_learn_chrome(
                                device,
                                &tune_resp,
                                &Sc88ProParamId::MasterTune,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetMasterTuneTenths(0));
                            }
                            if ui
                                .small_button("440 Hz")
                                .on_hover_text("Reset Master Tune to 0.0 cents (A4 = 440.0 Hz)")
                                .clicked()
                                && state.system.master_tune_tenths != 0
                            {
                                ctx.push_cmd(Sc88ProCmd::SetMasterTuneTenths(0));
                                ctx.unlatch_param(device, &Sc88ProParamId::MasterTune);
                            }
                            ui.label(
                                RichText::new(format!("A4={hz:.1} Hz"))
                                    .monospace()
                                    .size(10.5)
                                    .weak(),
                            );

                            ui.separator();

                            let sys_accent = Color32::from_rgb(240, 175, 80);
                            let mut mvol = state.system.master_volume;
                            let mvol_d = format!("{mvol}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::MasterVolume,
                                "Master Vol",
                                &mut mvol,
                                0..=127,
                                127,
                                false,
                                sys_accent,
                                40.0,
                                &mvol_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::MasterVolume,
                                    value: mvol,
                                });
                            }

                            let mut mkey = state.system.master_key_shift;
                            let mkey_d = format!("{:+} st", i32::from(mkey) - 64);
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::MasterKeyShift,
                                "Key-Shift",
                                &mut mkey,
                                0x28..=0x58,
                                64,
                                true,
                                sys_accent,
                                40.0,
                                &mkey_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::MasterKeyShift,
                                    value: mkey,
                                });
                            }

                            let mut mpan = state.system.master_pan;
                            let mpan_d = super::format_pan_gs(mpan);
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::MasterPan,
                                "Master Pan",
                                &mut mpan,
                                1..=127,
                                64,
                                true,
                                sys_accent,
                                40.0,
                                &mpan_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::MasterPan,
                                    value: mpan,
                                });
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label("GS Patch Name (LCD 40 01 00):");
                            let name_resp = ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.patch_name_draft)
                                        .char_limit(16)
                                        .desired_width(145.0)
                                        .hint_text("16 ASCII chars"),
                                )
                                .on_hover_text("16 printable ASCII bytes sent under Model ID 42H to address 40 01 00");
                            let enter_pressed = name_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if enter_pressed || ui.button("Send LCD").clicked() {
                                let sanitized = crate::protocol::sanitize_patch_name(&self.patch_name_draft);
                                self.patch_name_draft = sanitized.clone();
                                self.last_synced_patch_name = sanitized.clone();
                                ctx.push_cmd(Sc88ProCmd::SetPatchName(sanitized));
                                ctx.set_status("Queued 16-byte GS Patch Name (40 01 00)");
                            }

                            let mut sync_lcd = state.system.sync_scene_name_to_lcd;
                            if ui
                                .checkbox(&mut sync_lcd, "Sync Scene Name to Hardware LCD")
                                .on_hover_text("Automatically transmit recalled Scene name to SC-88Pro Patch Name (40 01 00)")
                                .changed()
                            {
                                ctx.push_cmd(Sc88ProCmd::SetSyncSceneNameToLcd(sync_lcd));
                            }
                        });
                    },
                );

                ui.add_space(6.0);

                hardware_module_frame(
                    ui,
                    "GLOBAL REVERB (40 01 30..37)",
                    Color32::from_rgb(135, 165, 250),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let macros: &[(u8, &str)] = &[
                                (0, "Room 1"),
                                (1, "Room 2"),
                                (2, "Room 3"),
                                (3, "Hall 1"),
                                (4, "Hall 2"),
                                (5, "Plate"),
                                (6, "Delay"),
                                (7, "Panning Delay"),
                            ];
                            ui.label("Macro:");
                            let mut mac = state.reverb.r#macro;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_rev_macro",
                                Sc88ProParamId::ReverbMacro,
                                &mut mac,
                                macros,
                                4,
                                120.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbMacro,
                                    value: mac,
                                });
                            }

                            ui.separator();
                            ui.label("Char:");
                            let mut ch = state.reverb.character;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_rev_char",
                                Sc88ProParamId::ReverbCharacter,
                                &mut ch,
                                macros,
                                4,
                                120.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbCharacter,
                                    value: ch,
                                });
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut lvl = state.reverb.level;
                            let lvl_d = format!("{lvl}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::ReverbLevel,
                                "Level",
                                &mut lvl,
                                0..=127,
                                64,
                                false,
                                Color32::from_rgb(135, 165, 250),
                                42.0,
                                &lvl_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbLevel,
                                    value: lvl,
                                });
                            }

                            let mut tm = state.reverb.time;
                            let tm_d = format!("{tm}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::ReverbTime,
                                "Time",
                                &mut tm,
                                0..=127,
                                64,
                                false,
                                Color32::from_rgb(135, 165, 250),
                                42.0,
                                &tm_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbTime,
                                    value: tm,
                                });
                            }

                            let mut lpf = state.reverb.pre_lpf;
                            let lpf_d = format!("{lpf}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::ReverbPreLpf,
                                "Pre-LPF",
                                &mut lpf,
                                0..=7,
                                0,
                                false,
                                Color32::from_rgb(135, 165, 250),
                                42.0,
                                &lpf_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbPreLpf,
                                    value: lpf,
                                });
                            }

                            let mut fb = state.reverb.delay_feedback;
                            let fb_d = format!("{fb}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::ReverbDelayFeedback,
                                "Dly Fbk",
                                &mut fb,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(135, 165, 250),
                                42.0,
                                &fb_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbDelayFeedback,
                                    value: fb,
                                });
                            }

                            let mut pre = state.reverb.predelay_time;
                            let pre_d = format!("{pre} ms");
                            ui.scope(|ui| {
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    Sc88ProParamId::ReverbPredelayTime,
                                    "Pre-Dly",
                                    &mut pre,
                                    0..=127,
                                    0,
                                    false,
                                    Color32::from_rgb(135, 165, 250),
                                    42.0,
                                    &pre_d,
                                    None,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: Sc88ProParamId::ReverbPredelayTime,
                                        value: pre,
                                    });
                                }
                            })
                            .response
                            .on_hover_text("40 01 37 Reverb Pre-Delay Time (0..127 ms; bypassed in Mode-2 Double Module mode)");
                        });
                    },
                );

                ui.add_space(6.0);

                hardware_module_frame(
                    ui,
                    "GLOBAL CHORUS (40 01 38..40)",
                    Color32::from_rgb(95, 215, 225),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let macros: &[(u8, &str)] = &[
                                (0, "Chorus 1"),
                                (1, "Chorus 2"),
                                (2, "Chorus 3"),
                                (3, "Chorus 4"),
                                (4, "Feedback Chorus"),
                                (5, "Flanger"),
                                (6, "Short Delay"),
                                (7, "Short Delay FB"),
                            ];
                            ui.label("Macro:");
                            let mut mac = state.chorus.r#macro;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_cho_macro",
                                Sc88ProParamId::ChorusMacro,
                                &mut mac,
                                macros,
                                2,
                                140.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ChorusMacro,
                                    value: mac,
                                });
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let accent = Color32::from_rgb(95, 215, 225);
                            for (id, label, mut val, max_v, def_v) in [
                                (Sc88ProParamId::ChorusLevel, "Level", state.chorus.level, 127, 64),
                                (Sc88ProParamId::ChorusRate, "Rate", state.chorus.rate, 127, 3),
                                (Sc88ProParamId::ChorusDepth, "Depth", state.chorus.depth, 127, 19),
                                (Sc88ProParamId::ChorusFeedback, "Feedback", state.chorus.feedback, 127, 8),
                                (Sc88ProParamId::ChorusDelay, "Delay", state.chorus.delay, 127, 80),
                                (Sc88ProParamId::ChorusPreLpf, "Pre-LPF", state.chorus.pre_lpf, 7, 0),
                                (Sc88ProParamId::ChorusSendToReverb, "To Rev", state.chorus.send_to_reverb, 127, 0),
                                (Sc88ProParamId::ChorusSendToDelay, "To Dly", state.chorus.send_to_delay, 127, 0),
                            ] {
                                let d = format!("{val}");
                                let tip = if matches!(id, Sc88ProParamId::ChorusSendToDelay) {
                                    Some("40 01 40 Chorus Send Level to Delay (bypassed in Mode-2 Double Module mode)")
                                } else {
                                    None
                                };
                                let scope_resp = ui
                                    .scope(|ui| {
                                        if ctx.learnable_knob(
                                            ui,
                                            device,
                                            id,
                                            label,
                                            &mut val,
                                            0..=max_v,
                                            def_v,
                                            false,
                                            accent,
                                            40.0,
                                            &d,
                                            None,
                                        ) {
                                            ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: val });
                                        }
                                    })
                                    .response;
                                if let Some(msg) = tip {
                                    scope_resp.on_hover_text(msg);
                                }
                            }
                        });
                    },
                );
                ui.min_rect().width()
            });
        #[cfg(test)]
        {
            self.last_content_width = self.last_content_width.max(scroll_out.inner);
        }
        let _ = scroll_out;
    }

    pub(super) fn render_global_delay_eq_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let host_bpm = ctx.host_bpm;
        let viewport_w = (ui.available_width() - 16.0).max(240.0);

        let scroll_out = egui::ScrollArea::both()
            .id_salt("global_delay_eq_scroll")
            .min_scrolled_height(48.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                hardware_module_frame(
                    ui,
                    "GLOBAL DELAY (40 01 50..5A)",
                    Color32::from_rgb(80, 185, 245),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let macros: &[(u8, &str)] = &[
                                (0, "Delay 1"),
                                (1, "Delay 2"),
                                (2, "Delay 3"),
                                (3, "Delay 4"),
                                (4, "Pan Delay 1"),
                                (5, "Pan Delay 2"),
                                (6, "Pan Delay 3"),
                                (7, "Pan Delay 4"),
                                (8, "Delay to Reverb"),
                                (9, "Pan Repeat"),
                            ];
                            ui.label("Macro:");
                            let mut mac = state.delay.r#macro;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_delay_macro",
                                Sc88ProParamId::DelayMacro,
                                &mut mac,
                                macros,
                                0,
                                135.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayMacro,
                                    value: mac,
                                });
                            }

                            ui.separator();
                            let mut tc = state.delay.time_center;
                            let tc_ms = global_delay_center_ms(tc);
                            ui.label(format!("Time Center ({tc_ms:.1} ms):"));
                            if ctx.learnable_slider(
                                ui,
                                device,
                                Sc88ProParamId::DelayTimeCenter,
                                &mut tc,
                                0x01..=0x73,
                                0x61,
                                Some(|b| format!("{:.1} ms", global_delay_center_ms(b))),
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayTimeCenter,
                                    value: tc,
                                });
                            }
                        });

                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("Sync @ {host_bpm:.1} BPM:"))
                                    .size(10.5)
                                    .weak(),
                            );
                            for sub in NoteSubdivision::ALL {
                                let target_ms = subdivision_ms(host_bpm, sub);
                                let snapped_byte = nearest_global_delay_center_byte(target_ms as f32);
                                let actual_ms = global_delay_center_ms(snapped_byte);
                                let is_cur = state.delay.time_center == snapped_byte;
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(sub.short_label()).monospace().size(10.0),
                                        )
                                        .small()
                                        .selected(is_cur),
                                    )
                                    .on_hover_text(format!(
                                        "{} @ {:.1} BPM = {:.1} ms -> {:.1} ms (0x{:02X})",
                                        sub.short_label(),
                                        host_bpm,
                                        target_ms,
                                        actual_ms,
                                        snapped_byte
                                    ))
                                    .clicked()
                                {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: Sc88ProParamId::DelayTimeCenter,
                                        value: snapped_byte,
                                    });
                                    ctx.set_status(format!(
                                        "Global Delay Time Center -> {} ({:.1} ms @ {:.1} BPM)",
                                        sub.short_label(),
                                        actual_ms,
                                        host_bpm
                                    ));
                                }
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut lvl = state.delay.level;
                            let lvl_disp = format!("{lvl}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayLevel,
                                "Level",
                                &mut lvl,
                                0..=127,
                                64,
                                false,
                                Color32::from_rgb(80, 185, 245),
                                42.0,
                                &lvl_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayLevel,
                                    value: lvl,
                                });
                            }

                            let mut fb = state.delay.feedback;
                            let fb_pct = i32::from(fb) - 64;
                            let fb_disp = format!("{fb_pct:+}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayFeedback,
                                "Feedback",
                                &mut fb,
                                0..=127,
                                80,
                                true,
                                Color32::from_rgb(80, 185, 245),
                                42.0,
                                &fb_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayFeedback,
                                    value: fb,
                                });
                            }

                            let mut lpf = state.delay.pre_lpf;
                            let lpf_disp = format!("{lpf}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayPreLpf,
                                "Pre-LPF",
                                &mut lpf,
                                0..=7,
                                0,
                                false,
                                Color32::from_rgb(80, 185, 245),
                                42.0,
                                &lpf_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayPreLpf,
                                    value: lpf,
                                });
                            }

                            let mut to_rev = state.delay.send_to_reverb;
                            let to_rev_disp = format!("{to_rev}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelaySendToReverb,
                                "To Rev",
                                &mut to_rev,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(80, 185, 245),
                                42.0,
                                &to_rev_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelaySendToReverb,
                                    value: to_rev,
                                });
                            }

                            let mut rat_l = state.delay.time_ratio_left;
                            let rat_l_disp =
                                format!("{:.0}%", global_delay_ratio_multiplier(rat_l) * 100.0);
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayTimeRatioLeft,
                                "Ratio L",
                                &mut rat_l,
                                0x01..=0x78,
                                1,
                                false,
                                Color32::from_rgb(0x3F, 0x90, 0xDA),
                                42.0,
                                &rat_l_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayTimeRatioLeft,
                                    value: rat_l,
                                });
                            }

                            let mut rat_r = state.delay.time_ratio_right;
                            let rat_r_disp =
                                format!("{:.0}%", global_delay_ratio_multiplier(rat_r) * 100.0);
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayTimeRatioRight,
                                "Ratio R",
                                &mut rat_r,
                                0x01..=0x78,
                                1,
                                false,
                                Color32::from_rgb(0xFF, 0xA9, 0x0E),
                                42.0,
                                &rat_r_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayTimeRatioRight,
                                    value: rat_r,
                                });
                            }

                            let mut lvl_l = state.delay.level_left;
                            let lvl_l_disp = format!("{lvl_l}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayLevelLeft,
                                "Lvl L",
                                &mut lvl_l,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(0x3F, 0x90, 0xDA),
                                42.0,
                                &lvl_l_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayLevelLeft,
                                    value: lvl_l,
                                });
                            }

                            let mut lvl_c = state.delay.level_center;
                            let lvl_c_disp = format!("{lvl_c}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayLevelCenter,
                                "Lvl C",
                                &mut lvl_c,
                                0..=127,
                                127,
                                false,
                                Color32::from_rgb(205, 220, 235),
                                42.0,
                                &lvl_c_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayLevelCenter,
                                    value: lvl_c,
                                });
                            }

                            let mut lvl_r = state.delay.level_right;
                            let lvl_r_disp = format!("{lvl_r}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayLevelRight,
                                "Lvl R",
                                &mut lvl_r,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(0xFF, 0xA9, 0x0E),
                                42.0,
                                &lvl_r_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayLevelRight,
                                    value: lvl_r,
                                });
                            }
                        });

                        ui.add_space(6.0);
                        viz_ui::render_global_delay_impulse_plot(
                            ui,
                            &state,
                            host_bpm,
                            (viewport_w - 24.0).min(780.0),
                            112.0,
                        );
                    },
                );

                ui.add_space(6.0);

                if state.double_module_mode {
                    egui::Frame::new()
                        .fill(Color32::from_rgb(56, 38, 12))
                        .stroke(egui::Stroke::new(1.0, Color32::from_rgb(255, 169, 14)))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Disabled in Double Module Mode (MODE-2): hardware bypasses Global 2-Band EQ & Global Delay.")
                                    .strong()
                                    .size(11.0)
                                    .color(Color32::from_rgb(255, 220, 145)),
                            );
                        });
                    ui.add_space(4.0);
                }

                ui.add_enabled_ui(!state.double_module_mode, |ui| {
                    hardware_module_frame(
                        ui,
                        "GLOBAL 2-BAND EQ (40 02 00..03)",
                        Color32::from_rgb(120, 215, 145),
                        |ui| {
                        viz_ui::render_global_eq_bode_plot(
                            ui,
                            device,
                            &state,
                            (viewport_w - 24.0).min(780.0),
                            126.0,
                            ctx,
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut lf = state.eq.low_freq;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_eq_lf",
                                Sc88ProParamId::EqLowFreq,
                                &mut lf,
                                &[(0, "200 Hz"), (1, "400 Hz")],
                                0,
                                80.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::EqLowFreq,
                                    value: lf,
                                });
                            }

                            let mut lg = state.eq.low_gain;
                            let lg_disp = format!("{:+} dB", i32::from(lg) - 64);
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::EqLowGain,
                                "Low Gain",
                                &mut lg,
                                0x34..=0x4C,
                                0x40,
                                true,
                                Color32::from_rgb(120, 215, 145),
                                42.0,
                                &lg_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::EqLowGain,
                                    value: lg,
                                });
                            }

                            let mut hf = state.eq.high_freq;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_eq_hf",
                                Sc88ProParamId::EqHighFreq,
                                &mut hf,
                                &[(0, "3 kHz"), (1, "6 kHz")],
                                0,
                                80.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::EqHighFreq,
                                    value: hf,
                                });
                            }

                            let mut hg = state.eq.high_gain;
                            let hg_disp = format!("{:+} dB", i32::from(hg) - 64);
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::EqHighGain,
                                "High Gain",
                                &mut hg,
                                0x34..=0x4C,
                                0x40,
                                true,
                                Color32::from_rgb(120, 215, 145),
                                42.0,
                                &hg_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::EqHighGain,
                                    value: hg,
                                });
                            }
                        });
                    },
                    );
                });
                ui.min_rect().width()
            });
        #[cfg(test)]
        {
            self.last_content_width = self.last_content_width.max(scroll_out.inner);
        }
        let _ = scroll_out;
    }
}
