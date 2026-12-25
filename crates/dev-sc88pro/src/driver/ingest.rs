//! Hardware RQ1 pull & incoming MIDI / Roland GS `DT1` ingestion for [`Sc88Pro`].

use serde::{Deserialize, Serialize};

use crate::data::{catalog, ToneMap};
use crate::protocol::{
    advance_gs_address, encode_gs_rq1_on_port, gs_block_to_part, master_tune_nibbles_to_tenths,
    master_tune_tenths_to_nibbles, parse_gs_dt1, part_ctrl_addr_mid, part_ext_addr_mid,
    part_patch_addr_mid, pitch_offset_fine_nibbles_to_tenths,
    pitch_offset_fine_tenths_to_nibbles, sanitize_patch_name_bytes, sanitize_voice_reserves,
    unpack_lcd_bitmap_16x16, DISPLAY_MODEL_ID, DT1_COMMAND_ID, ROLAND_MANUFACTURER_ID,
};
use crate::state::{
    source_byte_to_tone_map, user_instrument_key, DrumNoteField, ModSource, Sc88ProState,
    UserDrumSetSlot,
};

use midi_host_core::{is_midi_realtime, IngestOutcome, OutboundQueue, SynthDevice};

use super::{Sc88Pro, Sc88ProParamId};

/// Scoped hardware pull / bulk-dump backup targets for the Roland SC-88Pro.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Sc88ProPullScope {
    /// Live `40 xx xx` `RQ1` queries for Global Reverb, Chorus, Delay, 2-Band EQ, and EFX.
    SystemAndEfx,
    /// Live `40 xx xx` `RQ1` queries for the currently focused part (`selected_part`).
    ActivePartParams,
    /// Fast active-session pull (`SystemAndEfx` + all 16 Part Group A `40 xx xx` queries;
    /// bulk size `00 00 11` `16-part GS 2` when archiving).
    ActiveSession,
    /// 16-part GS 1 (`0C 00 00` / `00 00 10`, 72 packets incl. Drum Setup A).
    PartGroupA,
    /// ALL 2 (`0C 00 00` / `00 00 02`, 79 packets).
    All2,
    /// ALL 1 (`0C 00 00` / `00 00 01`, 143 packets).
    All1,
    /// ALL (`0C 00 00` / `00 00 00`, 301 packets, ~25s).
    All,
    /// User Tone Bank ALL (`0C 00 00` / `00 01 00`, 22 packets: #64 + #65).
    UserInstruments,
    /// User Tone Bank #64 (`0C 00 00` / `00 01 40`, 11 packets).
    UserInstruments64,
    /// User Tone Bank #65 (`0C 00 00` / `00 01 41`, 11 packets).
    UserInstruments65,
    /// User Drum Sets ALL (`0C 00 00` / `00 02 00`, 24 packets: #65 + #66).
    UserDrumSets,
    /// User Drum Set #65 (`0C 00 00` / `00 02 40`, 12 packets).
    UserDrumSet65,
    /// User Drum Set #66 (`0C 00 00` / `00 02 41`, 12 packets).
    UserDrumSet66,
    /// User Effects (`0C 00 00` / `00 03 00`, 16 packets).
    UserEffects,
    /// User Patches (`0C 00 00` / `00 04 00`, 96 packets).
    UserPatches,
}

impl Sc88ProPullScope {
    /// Returns the exact SC-88Pro manual `0C 00 00` Bulk Dump Request size bytes,
    /// or `None` for live individual-parameter `40 xx xx` scopes.
    #[inline]
    pub const fn bulk_size_bytes(self) -> Option<[u8; 3]> {
        match self {
            Self::All => Some([0x00, 0x00, 0x00]),
            Self::All1 => Some([0x00, 0x00, 0x01]),
            Self::All2 => Some([0x00, 0x00, 0x02]),
            Self::PartGroupA => Some([0x00, 0x00, 0x10]),
            Self::ActiveSession => Some([0x00, 0x00, 0x11]),
            Self::UserInstruments => Some([0x00, 0x01, 0x00]),
            Self::UserInstruments64 => Some([0x00, 0x01, 0x40]),
            Self::UserInstruments65 => Some([0x00, 0x01, 0x41]),
            Self::UserDrumSets => Some([0x00, 0x02, 0x00]),
            Self::UserDrumSet65 => Some([0x00, 0x02, 0x40]),
            Self::UserDrumSet66 => Some([0x00, 0x02, 0x41]),
            Self::UserEffects => Some([0x00, 0x03, 0x00]),
            Self::UserPatches => Some([0x00, 0x04, 0x00]),
            Self::SystemAndEfx | Self::ActivePartParams => None,
        }
    }

    /// Expected `DT1` packet count from the SC-88Pro manual Bulk Dump table (p.205).
    #[inline]
    pub const fn expected_packets(self) -> Option<usize> {
        match self {
            Self::All => Some(301),
            Self::All1 => Some(143),
            Self::All2 => Some(79),
            Self::PartGroupA => Some(72),
            Self::ActiveSession => Some(40),
            Self::UserInstruments => Some(22),
            Self::UserInstruments64 | Self::UserInstruments65 => Some(11),
            Self::UserDrumSets => Some(24),
            Self::UserDrumSet65 | Self::UserDrumSet66 => Some(12),
            Self::UserEffects => Some(16),
            Self::UserPatches => Some(96),
            Self::SystemAndEfx | Self::ActivePartParams => None,
        }
    }

    /// Human-readable scope label for UI menus and status pills.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SystemAndEfx => "Global FX + EFX",
            Self::ActivePartParams => "Active Part",
            Self::ActiveSession => "Active Session (Part A + FX)",
            Self::PartGroupA => "16-part GS 1 (Part A + Drums)",
            Self::All2 => "ALL 2 (System + A/B)",
            Self::All1 => "ALL 1 (System + A/B + Drums)",
            Self::All => "ALL (Full Backup)",
            Self::UserInstruments => "User Instruments (256)",
            Self::UserInstruments64 => "User Instruments #64",
            Self::UserInstruments65 => "User Instruments #65",
            Self::UserDrumSets => "User Drum Sets (2)",
            Self::UserDrumSet65 => "User Drum Set #65",
            Self::UserDrumSet66 => "User Drum Set #66",
            Self::UserEffects => "User Effects (64)",
            Self::UserPatches => "User Patches (16)",
        }
    }

    /// Filesystem-safe slug used in `.syx` archive filenames.
    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::SystemAndEfx => "system_efx",
            Self::ActivePartParams => "active_part",
            Self::ActiveSession => "active_session",
            Self::PartGroupA => "part_group_a",
            Self::All2 => "all2",
            Self::All1 => "all1",
            Self::All => "all",
            Self::UserInstruments => "user_instruments",
            Self::UserInstruments64 => "user_instruments_64",
            Self::UserInstruments65 => "user_instruments_65",
            Self::UserDrumSets => "user_drum_sets",
            Self::UserDrumSet65 => "user_drum_set_65",
            Self::UserDrumSet66 => "user_drum_set_66",
            Self::UserEffects => "user_efx",
            Self::UserPatches => "user_patches",
        }
    }
}

impl Sc88Pro {
    fn enqueue_rq1(
        state: &Sc88ProState,
        addr: [u8; 3],
        size: [u8; 3],
        post_delay_ms: u32,
        out: &mut OutboundQueue,
    ) {
        let pkt = encode_gs_rq1_on_port(state.port, state.device_id, addr, size)
            .with_post_delay_ms(post_delay_ms);
        out.push(pkt);
    }

    fn enqueue_system_and_efx_rq1(state: &Sc88ProState, out: &mut OutboundQueue) {
        Self::enqueue_rq1(state, [0x40, 0x00, 0x00], [0x00, 0x00, 0x07], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x01, 0x00], [0x00, 0x00, 0x10], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x01, 0x10], [0x00, 0x00, 0x10], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x01, 0x30], [0x00, 0x00, 0x06], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x01, 0x37], [0x00, 0x00, 0x01], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x01, 0x38], [0x00, 0x00, 0x09], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x01, 0x50], [0x00, 0x00, 0x0B], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x02, 0x00], [0x00, 0x00, 0x04], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x03, 0x00], [0x00, 0x00, 0x02], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x03, 0x03], [0x00, 0x00, 0x17], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x03, 0x1B], [0x00, 0x00, 0x05], 15, out);
    }

    fn enqueue_part_rq1(state: &Sc88ProState, part: u8, out: &mut OutboundQueue) {
        if part >= 16 {
            return;
        }
        let mid = part_patch_addr_mid(part);
        let ctrl = part_ctrl_addr_mid(part);
        let ext = part_ext_addr_mid(part);
        Self::enqueue_rq1(state, [0x40, mid, 0x00], [0x00, 0x00, 0x14], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x15], [0x00, 0x00, 0x10], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x2A], [0x00, 0x00, 0x03], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x30], [0x00, 0x00, 0x08], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x40], [0x00, 0x00, 0x0C], 15, out);
        for &src in &ModSource::ALL {
            Self::enqueue_rq1(
                state,
                [0x40, ctrl, src.addr_base()],
                [0x00, 0x00, 0x0B],
                15,
                out,
            );
        }
        Self::enqueue_rq1(state, [0x40, ext, 0x00], [0x00, 0x00, 0x02], 15, out);
        Self::enqueue_rq1(state, [0x40, ext, 0x20], [0x00, 0x00, 0x03], 15, out);
    }

    /// Enqueues `RQ1` (`11H`) messages for the requested [`Sc88ProPullScope`].
    pub fn request_scope(
        state: &Sc88ProState,
        scope: Sc88ProPullScope,
        archive_capture: bool,
        out: &mut OutboundQueue,
    ) {
        if archive_capture {
            let size = scope.bulk_size_bytes().unwrap_or([0x00, 0x00, 0x11]);
            state
                .syx_capture
                .arm(scope.label(), scope.expected_packets());
            out.push(encode_gs_rq1_on_port(
                state.port,
                state.device_id,
                [0x0C, 0x00, 0x00],
                size,
            ));
            return;
        }

        match scope {
            Sc88ProPullScope::SystemAndEfx => {
                Self::enqueue_system_and_efx_rq1(state, out);
            }
            Sc88ProPullScope::ActivePartParams => {
                Self::enqueue_part_rq1(state, state.selected_part.min(15), out);
            }
            Sc88ProPullScope::ActiveSession => {
                Self::enqueue_system_and_efx_rq1(state, out);
                for p in 0u8..16u8 {
                    Self::enqueue_part_rq1(state, p, out);
                }
            }
            other => {
                if let Some(size) = other.bulk_size_bytes() {
                    state
                        .syx_capture
                        .arm(other.label(), other.expected_packets());
                    out.push(encode_gs_rq1_on_port(
                        state.port,
                        state.device_id,
                        [0x0C, 0x00, 0x00],
                        size,
                    ));
                }
            }
        }
    }
}

pub(super) fn ingest_hardware_midi_impl(
    device: &Sc88Pro,
    state: &mut Sc88ProState,
    port: u8,
    raw_msg: &[u8],
) -> IngestOutcome<Sc88ProParamId> {
    if raw_msg.is_empty() || is_midi_realtime(raw_msg) || raw_msg[0] >= 0xF8 {
        return IngestOutcome::Ignored;
    }

    if raw_msg[0] == 0xF0 {
        if raw_msg == [0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7] {
            device.reset_state(state);
            for p in state.parts.iter_mut().chain(state.parts_b.iter_mut()) {
                p.rx_filters.bank_select = false;
                p.rx_filters.nrpn = false;
            }
            return IngestOutcome::StateChanged {
                touched_param: None,
                request_pull: false,
            };
        }
        return ingest_gs_sysex(device, state, port, raw_msg);
    }

    ingest_channel_midi(state, port, raw_msg)
}

fn ingest_gs_sysex(
    device: &Sc88Pro,
    state: &mut Sc88ProState,
    port: u8,
    raw_msg: &[u8],
) -> IngestOutcome<Sc88ProParamId> {
    // Handle Roland LCD Frame Draw / Display Model ID 0x45 (10 00 00 text, 10 0p 00/40 bitmap)
    if raw_msg.len() >= 11
        && raw_msg[0] == 0xF0
        && raw_msg.last().copied() == Some(0xF7)
        && raw_msg[1] == ROLAND_MANUFACTURER_ID
        && raw_msg[3] == DISPLAY_MODEL_ID
        && raw_msg[4] == DT1_COMMAND_ID
    {
        let dev_id = raw_msg[2] & 0x7F;
        if !state.omni_device_rx && dev_id != state.device_id {
            return IngestOutcome::Ignored;
        }
        let body = &raw_msg[5..raw_msg.len() - 2];
        let cs = raw_msg[raw_msg.len() - 2];
        if body.iter().any(|&b| b > 0x7F)
            || cs > 0x7F
            || midi_host_core::checksum::roland_7bit(body) != cs
        {
            return IngestOutcome::Ignored;
        }
        let addr = [body[0], body[1], body[2]];
        let data = &body[3..];
        if addr == [0x10, 0x00, 0x00] && !data.is_empty() {
            state.lcd_text = data
                .iter()
                .take(32)
                .map(|&b| {
                    if (0x20..=0x7F).contains(&b) {
                        b as char
                    } else {
                        ' '
                    }
                })
                .collect();
            return IngestOutcome::StateChanged {
                touched_param: None,
                request_pull: false,
            };
        }
        if matches!(addr, [0x10, 0x01..=0x05, 0x00 | 0x40]) && data.len() == 64 {
            let mut buf = [0u8; 64];
            for (i, &b) in data.iter().enumerate() {
                buf[i] = b & 0x1F;
            }
            state.lcd_bitmap = unpack_lcd_bitmap_16x16(&buf);
            return IngestOutcome::StateChanged {
                touched_param: None,
                request_pull: false,
            };
        }
        return IngestOutcome::Partial;
    }

    let Some(dt1) = parse_gs_dt1(raw_msg) else {
        return IngestOutcome::Ignored;
    };
    if !state.omni_device_rx && dt1.device_id != state.device_id {
        return IngestOutcome::Ignored;
    }
    let is_bulk_addr = matches!(
        dt1.addr[0],
        0x08 | 0x28 | 0x29 | 0x2A | 0x2B | 0x48 | 0x49 | 0x58 | 0x59
    );
    state.syx_capture.record_dt1_frame(raw_msg, is_bulk_addr);
    if is_bulk_addr {
        return IngestOutcome::Partial;
    }

    let mut mutated = false;
    let mut single_touched: Option<Sc88ProParamId> = None;
    let mut multi_param = dt1.data.len() > 1;
    let mut tune_nibbles = master_tune_tenths_to_nibbles(state.system.master_tune_tenths);
    let mut tune_touched = false;
    let mut patch_buf = sanitize_patch_name_bytes(&state.system.patch_name);
    let mut patch_touched = false;
    let mut voice_reserve_buf = state.system.voice_reserve;
    let mut voice_reserve_touched = false;
    let mut pof_nibbles_a = [[0u8; 2]; 16];
    let mut pof_touched_a = [false; 16];
    let mut pof_nibbles_b = [[0u8; 2]; 16];
    let mut pof_touched_b = [false; 16];

    for (offset, &raw_val) in dt1.data.iter().take(128).enumerate() {
        let Some(addr) = advance_gs_address(dt1.addr, offset) else {
            break;
        };
        let val = raw_val & 0x7F;
        let is_group_b = (addr[0] == 0x50 && port == 0) || (addr[0] == 0x40 && port == 1);
        let norm_addr = if is_group_b {
            [0x40, addr[1], addr[2]]
        } else {
            addr
        };
        match norm_addr {
            [0x00, 0x00, 0x7F] => {
                state.double_module_mode = val != 0;
                mutated = true;
                multi_param = true;
            }
            [0x40, 0x00, 0x7F] if val == 0 && !is_group_b => {
                device.reset_state(state);
                mutated = true;
                multi_param = true;
            }
            [0x20, field @ 0x00..=0x1A, pp] if !is_group_b => {
                let bank_idx = (field >> 4) & 0x01;
                let param_nib = field & 0x0F;
                let entry = state
                    .user_memory
                    .instruments
                    .entry(user_instrument_key(bank_idx, pp))
                    .or_default();
                match param_nib {
                    0 => entry.source_map = source_byte_to_tone_map(val),
                    1 => entry.source_bank_msb = val,
                    2 => entry.source_program = val,
                    3 => entry.vib_rate = val,
                    4 => entry.vib_depth = val,
                    5 => entry.cutoff = val,
                    6 => entry.resonance = val,
                    7 => entry.attack = val,
                    8 => entry.decay = val,
                    9 => entry.release = val,
                    10 => entry.vib_delay = val,
                    _ => {}
                }
                mutated = true;
                multi_param = true;
            }
            [0x21, bb @ 0x00..=0x19, rr] if !is_group_b => {
                let d_idx = usize::from((bb >> 4) & 0x01);
                let field_nib = bb & 0x0F;
                let slot = state.user_memory.drum_sets[d_idx]
                    .get_or_insert_with(UserDrumSetSlot::default);
                if field_nib == 0 && rr < 12 {
                    let mut chars: [u8; 12] = [b' '; 12];
                    for (slot_b, b) in chars.iter_mut().zip(slot.name.bytes()) {
                        *slot_b = b;
                    }
                    chars[usize::from(rr)] = if (0x20..=0x7F).contains(&val) { val } else { b' ' };
                    slot.name = String::from_utf8_lossy(&chars)
                        .trim_end_matches(' ')
                        .to_string();
                } else if let Some(field) = DrumNoteField::from_addr_nibble(field_nib) {
                    let (lo, hi) = field.bounds();
                    slot.notes.get_mut_or_default(rr).set(field, val.clamp(lo, hi));
                }
                mutated = true;
                multi_param = true;
            }
            [0x22, field, pp] if !is_group_b && pp < 64 => {
                let slot = state.user_memory.efx.entry(pp).or_default();
                match field {
                    0x00 => slot.source_type_msb = val,
                    0x01 => slot.source_type_lsb = val,
                    0x03..=0x16 => slot.params[usize::from(field - 0x03)] = val,
                    _ => {}
                }
                mutated = true;
                multi_param = true;
            }
            [0x23, pp, sub @ 0x08..=0x17] if !is_group_b && pp < 16 => {
                let slot = state.user_memory.patches.entry(pp).or_default();
                let mut chars = [b' '; 16];
                for (b_slot, b) in chars.iter_mut().zip(slot.name.bytes()) {
                    *b_slot = b;
                }
                chars[usize::from(sub - 0x08)] =
                    if (0x20..=0x7F).contains(&val) { val } else { b' ' };
                slot.name = String::from_utf8_lossy(&chars)
                    .trim_end_matches(' ')
                    .to_string();
                mutated = true;
                multi_param = true;
            }
            [0x40, 0x00, sub @ 0x00..=0x03] if !is_group_b => {
                tune_nibbles[usize::from(sub)] = val & 0x0F;
                tune_touched = true;
                mutated = true;
            }
            [0x40, 0x01, sub @ 0x00..=0x0F] if !is_group_b => {
                patch_buf[usize::from(sub)] =
                    if (0x20..=0x7F).contains(&val) { val } else { b' ' };
                patch_touched = true;
                mutated = true;
                multi_param = true;
            }
            [0x40, 0x01, sub @ 0x10..=0x1F] if !is_group_b => {
                if let Some(part_idx) = gs_block_to_part(sub - 0x10) {
                    voice_reserve_buf[usize::from(part_idx)] = val.min(64);
                    voice_reserve_touched = true;
                    single_touched = Some(Sc88ProParamId::VoiceReserve(part_idx));
                    mutated = true;
                }
            }
            [0x40, bb @ 0x10..=0x1F, sub @ 0x17..=0x18] => {
                if let Some(part_idx) = gs_block_to_part(bb & 0x0F) {
                    let p = usize::from(part_idx);
                    let (parts, nibs, touched) = if is_group_b {
                        (&state.parts_b, &mut pof_nibbles_b, &mut pof_touched_b)
                    } else {
                        (&state.parts, &mut pof_nibbles_a, &mut pof_touched_a)
                    };
                    if !touched[p] {
                        nibs[p] = pitch_offset_fine_tenths_to_nibbles(
                            parts[p].pitch_offset_fine_tenths,
                        );
                        touched[p] = true;
                    }
                    nibs[p][usize::from(sub - 0x17)] = val & 0x0F;
                    if !is_group_b {
                        single_touched = Some(Sc88ProParamId::PartPitchOffsetFine(part_idx));
                    }
                    mutated = true;
                }
            }
            [0x40, 0x03, 0x00] if !is_group_b => {
                state.efx.type_msb = val;
                mutated = true;
                multi_param = true;
            }
            [0x40, 0x03, 0x01] if !is_group_b => {
                state.efx.type_lsb = val;
                state.efx.params = [0u8; 20];
                if let Some(algo) = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)
                {
                    for param in &algo.parameters {
                        if (1..=20).contains(&param.param_index) {
                            state.efx.params[usize::from(param.param_index - 1)] = param.default;
                        }
                    }
                }
                mutated = true;
                multi_param = true;
            }
            [0x40, bb @ 0x10..=0x1F, 0x00] => {
                if let Some(part_idx) = gs_block_to_part(bb & 0x0F) {
                    let target = if is_group_b {
                        &mut state.parts_b[usize::from(part_idx)]
                    } else {
                        &mut state.parts[usize::from(part_idx)]
                    };
                    target.bank_msb = val;
                    mutated = true;
                    multi_param = true;
                }
            }
            [0x40, bb @ 0x10..=0x1F, 0x01] => {
                if let Some(part_idx) = gs_block_to_part(bb & 0x0F) {
                    let target = if is_group_b {
                        &mut state.parts_b[usize::from(part_idx)]
                    } else {
                        &mut state.parts[usize::from(part_idx)]
                    };
                    target.program = val;
                    mutated = true;
                    multi_param = true;
                }
            }
            [0x40, bb @ 0x40..=0x4F, 0x00] => {
                if let (Some(part_idx), Some(m)) =
                    (gs_block_to_part(bb & 0x0F), ToneMap::from_bank_lsb(val))
                {
                    let target = if is_group_b {
                        &mut state.parts_b[usize::from(part_idx)]
                    } else {
                        &mut state.parts[usize::from(part_idx)]
                    };
                    target.map = m;
                    mutated = true;
                    multi_param = true;
                }
            }
            [0x41, bb @ 0x00..=0x1F, _] if !is_group_b && (bb & 0x0F) == 0 => {
                mutated = true;
                multi_param = true;
            }
            _ => {
                if let Some(param_id) = Sc88Pro::param_from_gs_address(norm_addr, val) {
                    let store_val = if matches!(param_id, Sc88ProParamId::PartRandomPan(_)) {
                        1
                    } else {
                        Sc88Pro::param_bounds(state, &param_id)
                            .map_or(val, |(min_v, max_v)| val.clamp(min_v, max_v))
                    };
                    if is_group_b {
                        if let Some(part_idx) = gs_block_to_part(norm_addr[1] & 0x0F) {
                            Sc88Pro::write_part_param_on_slice(
                                &mut state.parts_b,
                                part_idx,
                                param_id,
                                store_val,
                            );
                            multi_param = true;
                            mutated = true;
                        }
                    } else {
                        Sc88Pro::write_param_state(state, param_id, store_val);
                        single_touched = Some(param_id);
                        mutated = true;
                    }
                }
            }
        }
    }

    if tune_touched {
        state.system.master_tune_tenths = master_tune_nibbles_to_tenths(tune_nibbles);
    }
    if patch_touched {
        state.system.patch_name = String::from_utf8_lossy(&patch_buf)
            .trim_end_matches(' ')
            .to_string();
    }
    if voice_reserve_touched {
        sanitize_voice_reserves(&mut voice_reserve_buf);
        state.system.voice_reserve = voice_reserve_buf;
    }
    for (p, &touched) in pof_touched_a.iter().enumerate() {
        if touched {
            state.parts[p].pitch_offset_fine_tenths =
                pitch_offset_fine_nibbles_to_tenths(pof_nibbles_a[p]);
        }
    }
    for (p, &touched) in pof_touched_b.iter().enumerate() {
        if touched {
            state.parts_b[p].pitch_offset_fine_tenths =
                pitch_offset_fine_nibbles_to_tenths(pof_nibbles_b[p]);
        }
    }

    if mutated {
        device.sanitize_state(state);
        return IngestOutcome::StateChanged {
            touched_param: if multi_param { None } else { single_touched },
            request_pull: false,
        };
    }
    IngestOutcome::Ignored
}

fn ingest_channel_midi(
    state: &mut Sc88ProState,
    port: u8,
    raw_msg: &[u8],
) -> IngestOutcome<Sc88ProParamId> {
    let status = raw_msg[0] & 0xF0;
    let ch = raw_msg[0] & 0x0F;
    let use_group_b = port == 1 && state.double_module_mode;
    let parts_slice = if use_group_b {
        &mut state.parts_b
    } else {
        &mut state.parts
    };
    match status {
        0xB0 if raw_msg.len() >= 3 => {
            let cc = raw_msg[1] & 0x7F;
            let val = raw_msg[2] & 0x7F;
            let mut mutated = false;
            let mut touched = None;
            for (part_idx_usize, p) in parts_slice.iter_mut().enumerate() {
                let part_idx = part_idx_usize as u8;
                if p.midi_channel != ch {
                    continue;
                }
                match cc {
                    0 => {
                        p.bank_msb = val;
                        mutated = true;
                    }
                    32 => {
                        if let Some(m) = ToneMap::from_bank_lsb(val) {
                            p.map = m;
                            mutated = true;
                        }
                    }
                    5 => {
                        p.portamento_time = val;
                        if !use_group_b {
                            touched = Some(Sc88ProParamId::PartPortamentoTime(part_idx));
                        }
                        mutated = true;
                    }
                    7 => {
                        p.level = val;
                        if !use_group_b {
                            touched = Some(Sc88ProParamId::PartLevel(part_idx));
                        }
                        mutated = true;
                    }
                    10 => {
                        p.random_pan = false;
                        p.pan = val.clamp(1, 127);
                        if !use_group_b {
                            touched = Some(Sc88ProParamId::PartPan(part_idx));
                        }
                        mutated = true;
                    }
                    65 => {
                        p.portamento_on = val >= 64;
                        if !use_group_b {
                            touched = Some(Sc88ProParamId::PartPortamentoOn(part_idx));
                        }
                        mutated = true;
                    }
                    91 => {
                        p.reverb_send = val;
                        if !use_group_b {
                            touched = Some(Sc88ProParamId::PartReverbSend(part_idx));
                        }
                        mutated = true;
                    }
                    93 => {
                        p.chorus_send = val;
                        if !use_group_b {
                            touched = Some(Sc88ProParamId::PartChorusSend(part_idx));
                        }
                        mutated = true;
                    }
                    94 => {
                        p.delay_send = val;
                        if !use_group_b {
                            touched = Some(Sc88ProParamId::PartDelaySend(part_idx));
                        }
                        mutated = true;
                    }
                    126 => {
                        p.poly_mode = false;
                        if !use_group_b {
                            touched = Some(Sc88ProParamId::PartMonoPoly(part_idx));
                        }
                        mutated = true;
                    }
                    127 => {
                        p.poly_mode = true;
                        if !use_group_b {
                            touched = Some(Sc88ProParamId::PartMonoPoly(part_idx));
                        }
                        mutated = true;
                    }
                    _ => {}
                }
            }
            if mutated {
                return IngestOutcome::StateChanged {
                    touched_param: touched,
                    request_pull: false,
                };
            }
        }
        0xC0 if raw_msg.len() >= 2 => {
            let prog = raw_msg[1] & 0x7F;
            let mut mutated = false;
            for p in parts_slice.iter_mut() {
                if p.midi_channel == ch {
                    p.program = prog;
                    mutated = true;
                }
            }
            if mutated {
                return IngestOutcome::StateChanged {
                    touched_param: None,
                    request_pull: false,
                };
            }
        }
        _ => {}
    }

    IngestOutcome::Ignored
}
