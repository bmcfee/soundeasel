//! Hardware state diffing, scoped synchronization, and state sanitization for [`Sc88Pro`].

use midi_host_core::{OutboundQueue, SyncScope, SynthDevice};

use crate::data::catalog;
use crate::protocol::{
    drum_setup_addr, encode_cc, encode_gs_dt1, encode_master_tune, encode_part_group_dt1,
    encode_patch_name, encode_pitch_offset_fine, encode_voice_reserve, part_ctrl_addr_mid,
    part_ext_addr_mid, part_patch_addr_mid, sanitize_patch_name, sanitize_patch_name_bytes,
    sanitize_voice_reserves,
};
use crate::scale_tuning::scale_cent_to_wire;
use crate::state::user_memory::sanitize_ascii_len;
use crate::state::{
    DrumNoteField, DrumNoteParams, ModDest, ModSource, PartModMatrix, PartState, RxSwitch,
    Sc88ProState,
};

use super::params::{
    GlobalParamSpec, CHORUS_SPECS, DELAY_SPECS, EFX_FIXED_SPECS, EQ_SPECS, PART_PARAM_SPECS,
    REVERB_SPECS, SYSTEM_SPECS,
};
use super::{Sc88Pro, Sc88ProParamId};

fn emit_dt1_if_diff(
    state: &Sc88ProState,
    addr: [u8; 3],
    val: u8,
    default_val: u8,
    out: &mut OutboundQueue,
) {
    if val != default_val {
        out.push(encode_gs_dt1(state.port, state.device_id, addr, &[val], true));
    }
}

fn emit_dt1_always(
    state: &Sc88ProState,
    addr: [u8; 3],
    val: u8,
    coalesce: bool,
    out: &mut OutboundQueue,
) {
    out.push(encode_gs_dt1(
        state.port,
        state.device_id,
        addr,
        &[val],
        coalesce,
    ));
}

pub(super) fn emit_reset_drum_note(
    state: &Sc88ProState,
    map: u8,
    note: u8,
    removed: &DrumNoteParams,
    out: &mut OutboundQueue,
) {
    for &field in &DrumNoteField::ALL {
        if removed.get(field).is_some() {
            emit_dt1_always(
                state,
                drum_setup_addr(map, field.addr_nibble(), note),
                field.default_raw(note),
                true,
                out,
            );
        }
    }
}

fn emit_macro_group_diff(
    from: &Sc88ProState,
    to: &Sc88ProState,
    macro_spec: &GlobalParamSpec,
    sub_specs: &[GlobalParamSpec],
    out: &mut OutboundQueue,
) {
    let to_macro = Sc88Pro::get_param_raw(to, &macro_spec.id).unwrap_or(0);
    let from_macro = Sc88Pro::get_param_raw(from, &macro_spec.id).unwrap_or(0);
    let macro_changed = to_macro != from_macro;
    if macro_changed {
        emit_dt1_always(to, macro_spec.addr, to_macro, !macro_spec.is_barrier, out);
    }
    for spec in sub_specs {
        let tv = Sc88Pro::get_param_raw(to, &spec.id).unwrap_or(0);
        let fv = Sc88Pro::get_param_raw(from, &spec.id).unwrap_or(0);
        if macro_changed || tv != fv {
            emit_dt1_always(to, spec.addr, tv, true, out);
        }
    }
}

pub(super) fn emit_part_diff_for_slice(
    from_parts: &[PartState; 16],
    to: &Sc88ProState,
    part_idx: u8,
    group_b: bool,
    force_tone: bool,
    force_efx_toggle: bool,
    out: &mut OutboundQueue,
) {
    let to_parts = if group_b { &to.parts_b } else { &to.parts };
    let p = &to_parts[usize::from(part_idx)];
    let fp = &from_parts[usize::from(part_idx)];
    let msb = if group_b && to.port == 0 { 0x50 } else { 0x40 };
    let mid = part_patch_addr_mid(part_idx);
    let ctrl = part_ctrl_addr_mid(part_idx);
    let ext = part_ext_addr_mid(part_idx);

    emit_dt1_if_diff(to, [msb, mid, 0x02], p.midi_channel, fp.midi_channel, out);
    let rhythm_changed = p.effective_rhythm_mode() != fp.effective_rhythm_mode();
    if rhythm_changed {
        emit_dt1_always(
            to,
            [msb, mid, 0x15],
            p.effective_rhythm_mode().as_u8(),
            false,
            out,
        );
    }

    if force_tone
        || rhythm_changed
        || p.map != fp.map
        || p.bank_msb != fp.bank_msb
        || p.program != fp.program
    {
        if force_tone || p.map != fp.map {
            emit_dt1_always(to, [msb, ext, 0x00], p.map.bank_lsb(), true, out);
        }
        out.push(encode_gs_dt1(
            to.port,
            to.device_id,
            [msb, mid, 0x00],
            &[p.bank_msb, p.program],
            true,
        ));
    }

    emit_dt1_if_diff(to, [msb, mid, 0x16], p.key_shift, fp.key_shift, out);
    if p.pitch_offset_fine_tenths != fp.pitch_offset_fine_tenths {
        if group_b {
            let nibs = crate::protocol::pitch_offset_fine_tenths_to_nibbles(
                p.pitch_offset_fine_tenths,
            );
            out.push(encode_part_group_dt1(
                to.port,
                to.device_id,
                true,
                mid,
                0x17,
                &nibs,
                true,
            ));
        } else {
            out.push(encode_pitch_offset_fine(
                to.port,
                to.device_id,
                part_idx,
                p.pitch_offset_fine_tenths,
            ));
        }
    }
    if p.fine_tune != fp.fine_tune {
        out.push(encode_gs_dt1(
            to.port,
            to.device_id,
            [msb, mid, 0x2A],
            &[p.fine_tune, 0x00],
            true,
        ));
    }
    let ch_port = if group_b && to.double_module_mode {
        1
    } else {
        to.port
    };
    if p.midi_channel < 16 {
        let ch_changed = p.midi_channel != fp.midi_channel;
        if p.portamento_on != fp.portamento_on || (ch_changed && p.portamento_on) {
            out.push_ordered(encode_cc(
                ch_port,
                p.midi_channel,
                65,
                if p.portamento_on { 127 } else { 0 },
            ));
        }
        if p.portamento_time != fp.portamento_time || (ch_changed && p.portamento_time > 0) {
            out.push_ordered(encode_cc(ch_port, p.midi_channel, 5, p.portamento_time));
        }
    }
    let to_eff_level = effective_level_on_slice(to_parts, part_idx);
    let from_eff_level = effective_level_on_slice(from_parts, part_idx);
    emit_dt1_if_diff(to, [msb, mid, 0x19], to_eff_level, from_eff_level, out);
    emit_dt1_if_diff(
        to,
        [msb, mid, 0x1C],
        p.effective_pan_byte(),
        fp.effective_pan_byte(),
        out,
    );
    let mut temp_from = to.clone_single_part(from_parts, part_idx);
    let mut temp_to = to.clone_single_part(to_parts, part_idx);
    for spec in PART_PARAM_SPECS {
        let id = (spec.make_id)(part_idx);
        if matches!(
            id,
            Sc88ProParamId::PartRxChannel(_)
                | Sc88ProParamId::PartRhythmMap(_)
                | Sc88ProParamId::PartLevel(_)
                | Sc88ProParamId::PartEfxEnabled(_)
        ) {
            continue;
        }
        // Double Module Mode (MODE-2) hardware bypasses Part EQ On/Off and Output Assign
        if to.double_module_mode
            && matches!(
                id,
                Sc88ProParamId::PartEqEnabled(_) | Sc88ProParamId::PartOutputAssign(_)
            )
        {
            continue;
        }
        if let Some(mut addr) = Sc88Pro::param_gs_address(&id) {
            addr[0] = msb;
            let tv = Sc88Pro::get_param_raw(&temp_to, &id).unwrap_or(0);
            let fv = Sc88Pro::get_param_raw(&temp_from, &id).unwrap_or(0);
            emit_dt1_if_diff(to, addr, tv, fv, out);
        }
    }
    let _ = (&mut temp_from, &mut temp_to);
    for src in ModSource::ALL {
        for dst in ModDest::ALL {
            let to_v = if src == ModSource::Bend && dst == ModDest::Pitch {
                p.effective_bend_pitch()
            } else {
                p.mod_matrix.get(src, dst)
            };
            let from_v = if src == ModSource::Bend && dst == ModDest::Pitch {
                fp.effective_bend_pitch()
            } else {
                fp.mod_matrix.get(src, dst)
            };
            emit_dt1_if_diff(
                to,
                [msb, ctrl, PartModMatrix::addr_lsb(src, dst)],
                to_v,
                from_v,
                out,
            );
        }
    }
    if force_efx_toggle || p.efx_enabled != fp.efx_enabled {
        if let Some(mut addr) =
            Sc88Pro::param_gs_address(&Sc88ProParamId::PartEfxEnabled(part_idx))
        {
            addr[0] = msb;
            emit_dt1_always(to, addr, u8::from(p.efx_enabled), true, out);
        }
    }
    for &sw in &RxSwitch::ALL {
        emit_dt1_if_diff(
            to,
            [msb, mid, sw.addr_lsb()],
            u8::from(p.rx_filters.get(sw)),
            u8::from(fp.rx_filters.get(sw)),
            out,
        );
    }
    if p.scale_tuning != fp.scale_tuning {
        let data: [u8; 12] = std::array::from_fn(|i| scale_cent_to_wire(p.scale_tuning[i]));
        out.push(encode_gs_dt1(
            to.port,
            to.device_id,
            [msb, mid, 0x40],
            &data,
            true,
        ));
    }
}

fn effective_level_on_slice(parts: &[PartState; 16], part: u8) -> u8 {
    if part >= 16 {
        return 0;
    }
    let any_solo = parts.iter().any(|p| p.soloed);
    let p = &parts[usize::from(part)];
    if p.muted || (any_solo && !p.soloed) {
        0
    } else {
        p.level
    }
}

trait PartViewHelper {
    fn clone_single_part(&self, slice: &[PartState; 16], part_idx: u8) -> Sc88ProState;
}

impl PartViewHelper for Sc88ProState {
    fn clone_single_part(&self, slice: &[PartState; 16], part_idx: u8) -> Sc88ProState {
        let mut s = Sc88ProState::default();
        s.parts[usize::from(part_idx)] = slice[usize::from(part_idx)].clone();
        s
    }
}

fn emit_part_diff(
    from: &Sc88ProState,
    to: &Sc88ProState,
    part_idx: u8,
    force_tone: bool,
    force_efx_toggle: bool,
    out: &mut OutboundQueue,
) {
    emit_part_diff_for_slice(
        &from.parts,
        to,
        part_idx,
        false,
        force_tone,
        force_efx_toggle,
        out,
    );
}

fn sanitize_part_slice(parts: &mut [PartState; 16]) {
    for p in parts {
        p.midi_channel = p.midi_channel.min(16);
        p.bank_msb &= 0x7F;
        p.program &= 0x7F;
        p.level &= 0x7F;
        if p.pan == 0 {
            p.random_pan = true;
            p.pan = 64;
        } else {
            p.pan = p.pan.clamp(1, 127);
        }
        p.reverb_send &= 0x7F;
        p.chorus_send &= 0x7F;
        p.delay_send &= 0x7F;
        p.key_shift = p.key_shift.clamp(0x28, 0x58);
        p.vibrato_rate &= 0x7F;
        p.vibrato_depth &= 0x7F;
        p.cutoff &= 0x7F;
        p.resonance &= 0x7F;
        p.attack &= 0x7F;
        p.decay &= 0x7F;
        p.release &= 0x7F;
        p.vibrato_delay &= 0x7F;
        let eff_rhythm = p.effective_rhythm_mode();
        p.set_rhythm_mode(eff_rhythm);
        p.output_assign = p.output_assign.min(3);
        p.mod_matrix.sanitize();
        let bend_pitch = p.effective_bend_pitch().clamp(0x40, 0x58);
        p.pitch_bend_range = bend_pitch;
        p.mod_matrix.set(ModSource::Bend, ModDest::Pitch, bend_pitch);
        p.fine_tune &= 0x7F;
        p.pitch_offset_fine_tenths = p.pitch_offset_fine_tenths.clamp(-120, 120);
        p.vel_sense_depth &= 0x7F;
        p.vel_sense_offset &= 0x7F;
        p.key_range_low &= 0x7F;
        p.key_range_high &= 0x7F;
        p.tone_map0_number = if p.tone_map0_number == 0 {
            3
        } else {
            p.tone_map0_number.clamp(1, 3)
        };
        p.portamento_time &= 0x7F;
        for c in &mut p.scale_tuning {
            *c = (*c).clamp(-64, 63);
        }
    }
}

pub(super) fn sanitize_state_impl(state: &mut Sc88ProState) {
    state.device_id = state.device_id.min(0x1F);
    state.port = state.port.min(1);
    state.selected_part = state.selected_part.min(15);

    sanitize_part_slice(&mut state.parts);
    sanitize_part_slice(&mut state.parts_b);
    state.user_memory.sanitize();
    state.lcd_text = sanitize_ascii_len(&state.lcd_text, 32);

    state.system.master_tune_tenths = state.system.master_tune_tenths.clamp(-1000, 1000);
    state.system.master_volume &= 0x7F;
    state.system.master_key_shift = state.system.master_key_shift.clamp(0x28, 0x58);
    state.system.master_pan = state.system.master_pan.clamp(1, 127);
    state.system.patch_name = sanitize_patch_name(&state.system.patch_name);
    sanitize_voice_reserves(&mut state.system.voice_reserve);

    state.reverb.r#macro = state.reverb.r#macro.min(7);
    state.reverb.character = state.reverb.character.min(7);
    state.reverb.pre_lpf = state.reverb.pre_lpf.min(7);
    state.reverb.level &= 0x7F;
    state.reverb.time &= 0x7F;
    state.reverb.delay_feedback &= 0x7F;
    state.reverb.predelay_time &= 0x7F;

    state.chorus.r#macro = state.chorus.r#macro.min(7);
    state.chorus.pre_lpf = state.chorus.pre_lpf.min(7);
    state.chorus.level &= 0x7F;
    state.chorus.feedback &= 0x7F;
    state.chorus.delay &= 0x7F;
    state.chorus.rate &= 0x7F;
    state.chorus.depth &= 0x7F;
    state.chorus.send_to_reverb &= 0x7F;
    state.chorus.send_to_delay &= 0x7F;

    state.delay.r#macro = state.delay.r#macro.min(9);
    state.delay.pre_lpf = state.delay.pre_lpf.min(7);
    state.delay.time_center = state.delay.time_center.clamp(0x01, 0x73);
    state.delay.time_ratio_left = state.delay.time_ratio_left.clamp(0x01, 0x78);
    state.delay.time_ratio_right = state.delay.time_ratio_right.clamp(0x01, 0x78);
    state.delay.level_center &= 0x7F;
    state.delay.level_left &= 0x7F;
    state.delay.level_right &= 0x7F;
    state.delay.level &= 0x7F;
    state.delay.feedback &= 0x7F;
    state.delay.send_to_reverb &= 0x7F;

    state.eq.low_freq = state.eq.low_freq.min(1);
    state.eq.low_gain = state.eq.low_gain.clamp(0x34, 0x4C);
    state.eq.high_freq = state.eq.high_freq.min(1);
    state.eq.high_gain = state.eq.high_gain.clamp(0x34, 0x4C);

    state.efx.type_msb &= 0x7F;
    state.efx.type_lsb &= 0x7F;
    for v in &mut state.efx.params {
        *v &= 0x7F;
    }
    if let Some(algo) = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb) {
        for param in &algo.parameters {
            if (1..=20).contains(&param.param_index) {
                let slot = &mut state.efx.params[usize::from(param.param_index - 1)];
                *slot = (*slot).clamp(param.min, param.max);
            }
        }
    }
    state.efx.send_to_reverb &= 0x7F;
    state.efx.send_to_chorus &= 0x7F;
    state.efx.send_to_delay &= 0x7F;
    state.efx.control_source_1 = state.efx.control_source_1.min(97);
    state.efx.control_depth_1 &= 0x7F;
    state.efx.control_source_2 = state.efx.control_source_2.min(97);
    state.efx.control_depth_2 &= 0x7F;

    state.selected_drum_map = state.selected_drum_map.min(1);
    state.selected_drum_note &= 0x7F;
    for dm in &mut state.drum_maps {
        dm.sanitize();
    }
}

pub(super) fn diff_states_impl(
    from: &Sc88ProState,
    to: &Sc88ProState,
    out: &mut OutboundQueue,
) {
    if to.double_module_mode != from.double_module_mode {
        out.push_sysex_with_min_cooldown(
            encode_gs_dt1(
                to.port,
                to.device_id,
                [0x00, 0x00, 0x7F],
                &[u8::from(to.double_module_mode)],
                false,
            ),
            50,
        );
    }

    if to.system.master_tune_tenths != from.system.master_tune_tenths {
        out.push(encode_master_tune(
            to.port,
            to.device_id,
            to.system.master_tune_tenths,
        ));
    }
    for spec in SYSTEM_SPECS {
        let tv = Sc88Pro::get_param_raw(to, &spec.id).unwrap_or(0);
        let fv = Sc88Pro::get_param_raw(from, &spec.id).unwrap_or(0);
        emit_dt1_if_diff(to, spec.addr, tv, fv, out);
    }
    if sanitize_patch_name_bytes(&to.system.patch_name)
        != sanitize_patch_name_bytes(&from.system.patch_name)
    {
        out.push(encode_patch_name(
            to.port,
            to.device_id,
            &to.system.patch_name,
        ));
    }
    if to.system.voice_reserve != from.system.voice_reserve {
        out.push(encode_voice_reserve(
            to.port,
            to.device_id,
            &to.system.voice_reserve,
        ));
    }

    emit_macro_group_diff(from, to, &REVERB_SPECS[0], &REVERB_SPECS[1..], out);
    emit_macro_group_diff(from, to, &CHORUS_SPECS[0], &CHORUS_SPECS[1..], out);
    emit_macro_group_diff(from, to, &DELAY_SPECS[0], &DELAY_SPECS[1..], out);

    // Global 2-Band EQ (40 02 00..03) is bypassed by SC-88Pro hardware in Double Module Mode
    if !to.double_module_mode {
        for spec in EQ_SPECS {
            let tv = Sc88Pro::get_param_raw(to, &spec.id).unwrap_or(0);
            let fv = Sc88Pro::get_param_raw(from, &spec.id).unwrap_or(0);
            emit_dt1_if_diff(to, spec.addr, tv, fv, out);
        }
    }

    let efx_type_changed =
        to.efx.type_msb != from.efx.type_msb || to.efx.type_lsb != from.efx.type_lsb;
    if efx_type_changed {
        out.push(encode_gs_dt1(
            to.port,
            to.device_id,
            [0x40, 0x03, 0x00],
            &[to.efx.type_msb, to.efx.type_lsb],
            false,
        ));
    }
    if let Some(algo) = catalog().find_efx_by_type(to.efx.type_msb, to.efx.type_lsb) {
        for param in &algo.parameters {
            if (1..=20).contains(&param.param_index) {
                let idx = usize::from(param.param_index - 1);
                let val = to.efx.params[idx];
                let baseline = if efx_type_changed {
                    param.default
                } else {
                    from.efx.params[idx]
                };
                if val != baseline {
                    out.push(encode_gs_dt1(
                        to.port,
                        to.device_id,
                        [0x40, 0x03, param.roland_address_lsb],
                        &[val],
                        true,
                    ));
                }
            }
        }
    }
    for spec in EFX_FIXED_SPECS {
        let tv = Sc88Pro::get_param_raw(to, &spec.id).unwrap_or(0);
        let fv = Sc88Pro::get_param_raw(from, &spec.id).unwrap_or(0);
        emit_dt1_if_diff(to, spec.addr, tv, fv, out);
    }

    for part_idx in 0u8..16u8 {
        emit_part_diff(from, to, part_idx, false, false, out);
    }

    if to.double_module_mode || to.parts_b != from.parts_b {
        for part_idx in 0u8..16u8 {
            emit_part_diff_for_slice(
                &from.parts_b,
                to,
                part_idx,
                true,
                false,
                false,
                out,
            );
        }
    }

    for map in 0u8..2u8 {
        let map_idx = usize::from(map);
        let kit_reinitialized = (0..16usize).any(|i| {
            let tp = &to.parts[i];
            let fp = &from.parts[i];
            tp.effective_rhythm_mode().drum_map_index() == Some(map)
                && (tp.effective_rhythm_mode() != fp.effective_rhythm_mode()
                    || tp.map != fp.map
                    || tp.program != fp.program)
        });

        if kit_reinitialized {
            for (note, params) in to.drum_maps[map_idx].iter() {
                for &field in &DrumNoteField::ALL {
                    if let Some(val) = params.get(field) {
                        emit_dt1_always(
                            to,
                            drum_setup_addr(map, field.addr_nibble(), note),
                            val,
                            true,
                            out,
                        );
                    }
                }
            }
        } else {
            for note in 0u8..=127u8 {
                let from_p = from.drum_maps[map_idx].get(&note);
                let to_p = to.drum_maps[map_idx].get(&note);
                if from_p.is_none() && to_p.is_none() {
                    continue;
                }
                for &field in &DrumNoteField::ALL {
                    let fv = from_p.and_then(|d| d.get(field));
                    let tv = to_p.and_then(|d| d.get(field));
                    match (fv, tv) {
                        (_, Some(v)) if fv != Some(v) => {
                            emit_dt1_always(
                                to,
                                drum_setup_addr(map, field.addr_nibble(), note),
                                v,
                                true,
                                out,
                            );
                        }
                        (Some(_), None) => {
                            emit_dt1_always(
                                to,
                                drum_setup_addr(map, field.addr_nibble(), note),
                                field.default_raw(note),
                                true,
                                out,
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

pub(super) fn sync_scope_impl(
    device: &Sc88Pro,
    state: &Sc88ProState,
    scope: SyncScope,
    out: &mut OutboundQueue,
) {
    match scope {
        SyncScope::Full => device.sync_hardware(state, out),
        SyncScope::ActivePart => {
            let def = Sc88ProState::default();
            let part_idx = state.selected_part.min(15);
            emit_part_diff(&def, state, part_idx, true, true, out);
            if let Some(map) = state.parts[usize::from(part_idx)]
                .effective_rhythm_mode()
                .drum_map_index()
            {
                for (note, params) in state.drum_maps[usize::from(map)].iter() {
                    for &field in &DrumNoteField::ALL {
                        if let Some(val) = params.get(field) {
                            emit_dt1_always(
                                state,
                                drum_setup_addr(map, field.addr_nibble(), note),
                                val,
                                true,
                                out,
                            );
                        }
                    }
                }
            }
        }
        SyncScope::EfxOnly => {
            out.push(encode_gs_dt1(
                state.port,
                state.device_id,
                [0x40, 0x03, 0x00],
                &[state.efx.type_msb, state.efx.type_lsb],
                false,
            ));
            if let Some(algo) = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)
            {
                for param in &algo.parameters {
                    if (1..=20).contains(&param.param_index) {
                        let val = state.efx.params[usize::from(param.param_index - 1)];
                        if val != param.default {
                            out.push(encode_gs_dt1(
                                state.port,
                                state.device_id,
                                [0x40, 0x03, param.roland_address_lsb],
                                &[val],
                                true,
                            ));
                        }
                    }
                }
            }
            for spec in EFX_FIXED_SPECS {
                let v = Sc88Pro::get_param_raw(state, &spec.id).unwrap_or(0);
                emit_dt1_always(state, spec.addr, v, true, out);
            }
            for part_idx in 0u8..16u8 {
                if let Some(addr) =
                    Sc88Pro::param_gs_address(&Sc88ProParamId::PartEfxEnabled(part_idx))
                {
                    emit_dt1_always(
                        state,
                        addr,
                        u8::from(state.parts[usize::from(part_idx)].efx_enabled),
                        true,
                        out,
                    );
                }
            }
        }
        SyncScope::DeviceSpecific(_) => {}
    }
}
