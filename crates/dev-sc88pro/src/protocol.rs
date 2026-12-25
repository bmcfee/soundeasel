//! Roland GS MIDI & SysEx (DT1 / RQ1) protocol encoders and decoders for the SC-88Pro.

use midi_host_core::checksum::roland_7bit;
use midi_host_core::{OutboundPacket, OutboundQueue};

/// Roland manufacturer ID (`41H`).
pub const ROLAND_MANUFACTURER_ID: u8 = 0x41;
/// Roland GS model ID (`42H`).
pub const GS_MODEL_ID: u8 = 0x42;
/// Data Request 1 (RQ1) command ID (`11H`).
pub const RQ1_COMMAND_ID: u8 = 0x11;
/// Data Set 1 (DT1) command ID (`12H`).
pub const DT1_COMMAND_ID: u8 = 0x12;
/// Factory default Roland Device ID (`10H`, displayed as "17").
pub const DEFAULT_DEVICE_ID: u8 = 0x10;

/// Maps a 0-indexed part number (`0..=15` for Parts 1..=16) to its Roland GS
/// block nibble (`0x0..=0xF`):
/// - Part 10 (`part = 9`) -> `0x0`
/// - Parts 1..=9 (`part = 0..=8`) -> `0x1..=0x9`
/// - Parts 11..=16 (`part = 10..=15`) -> `0xA..=0xF`
///
/// # Panics
/// Panics if `part >= 16`.
#[inline]
pub const fn part_to_gs_block(part: u8) -> u8 {
    assert!(part < 16, "SC-88Pro part index must be in 0..16");
    if part == 9 {
        0x00
    } else if part < 9 {
        part + 1
    } else {
        part
    }
}

/// Maps a Roland GS block nibble (`0x0..=0xF`) back to a 0-indexed part (`0..=15`):
/// - `0x0` -> Part 10 (`Some(9)`)
/// - `0x1..=0x9` -> Parts 1..=9 (`Some(block - 1)`)
/// - `0xA..=0xF` -> Parts 11..=16 (`Some(block)`)
#[inline]
pub const fn gs_block_to_part(block: u8) -> Option<u8> {
    match block {
        0x00 => Some(9),
        0x01..=0x09 => Some(block - 1),
        0x0A..=0x0F => Some(block),
        _ => None,
    }
}

/// Advances a 3-byte 7-bit Roland GS address `[aa, bb, cc]` by `offset` bytes
/// with 7-bit (`0x00..=0x7F`) carry across `cc -> bb -> aa`.
#[inline]
pub const fn advance_gs_address(addr: [u8; 3], offset: usize) -> Option<[u8; 3]> {
    let linear = ((addr[0] as usize & 0x7F) << 14)
        | ((addr[1] as usize & 0x7F) << 7)
        | (addr[2] as usize & 0x7F);
    let next = match linear.checked_add(offset) {
        Some(v) => v,
        None => return None,
    };
    if next > 0x1F_FFFF {
        return None;
    }
    Some([
        ((next >> 14) & 0x7F) as u8,
        ((next >> 7) & 0x7F) as u8,
        (next & 0x7F) as u8,
    ])
}

/// Encodes a Roland GS RQ1 (Data Request 1) SysEx message on logical port `0`:
/// `F0 41 <dev> 42 11 <aa> <bb> <cc> <ss> <tt> <uu> <checksum> F7`
/// with `coalesce_key = None`.
pub fn encode_gs_rq1(device_id: u8, addr: [u8; 3], size: [u8; 3]) -> OutboundPacket {
    encode_gs_rq1_on_port(0, device_id, addr, size)
}

/// Encodes a Roland GS RQ1 (Data Request 1) SysEx message on `port`:
/// `F0 41 <dev> 42 11 <aa> <bb> <cc> <ss> <tt> <uu> <checksum> F7`
/// with `coalesce_key = None`.
pub fn encode_gs_rq1_on_port(
    port: u8,
    device_id: u8,
    addr: [u8; 3],
    size: [u8; 3],
) -> OutboundPacket {
    let aa = addr[0] & 0x7F;
    let bb = addr[1] & 0x7F;
    let cc = addr[2] & 0x7F;
    let ss = size[0] & 0x7F;
    let tt = size[1] & 0x7F;
    let uu = size[2] & 0x7F;
    let checksum = roland_7bit(&[aa, bb, cc, ss, tt, uu]);
    let bytes = [
        0xF0,
        ROLAND_MANUFACTURER_ID,
        device_id & 0x7F,
        GS_MODEL_ID,
        RQ1_COMMAND_ID,
        aa,
        bb,
        cc,
        ss,
        tt,
        uu,
        checksum,
        0xF7,
    ];
    OutboundPacket::sysex(port, &bytes, None)
}

/// Decoded Roland GS `DT1` (`12H`) SysEx message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedGsDt1<'a> {
    pub device_id: u8,
    pub addr: [u8; 3],
    pub data: &'a [u8],
}

/// Parses and checksum-verifies an incoming Roland GS `DT1` (`12H`) frame:
/// `F0 41 <dev> 42 12 <aa> <bb> <cc> <data...> <checksum> F7`.
pub fn parse_gs_dt1(raw: &[u8]) -> Option<ParsedGsDt1<'_>> {
    // Minimum 1-byte DT1 frame: F0 41 dev 42 12 aa bb cc dd sum F7 (11 bytes)
    if raw.len() < 11
        || raw[0] != 0xF0
        || *raw.last()? != 0xF7
        || raw[1] != ROLAND_MANUFACTURER_ID
        || raw[3] != GS_MODEL_ID
        || raw[4] != DT1_COMMAND_ID
    {
        return None;
    }
    let body = &raw[5..raw.len() - 2];
    let checksum = raw[raw.len() - 2];
    if body.iter().any(|&b| b > 0x7F) || checksum > 0x7F {
        return None;
    }
    if roland_7bit(body) != checksum {
        return None;
    }
    Some(ParsedGsDt1 {
        device_id: raw[2] & 0x7F,
        addr: [body[0], body[1], body[2]],
        data: &body[3..],
    })
}

/// Returns the GS Patch Part middle address byte (`40 1x xx`) for a 0-indexed
/// part (`0..=15`):
/// - Part 10 (`part = 9`) -> `0x10`
/// - Parts 1..=9 (`part = 0..=8`) -> `0x11..=0x19`
/// - Parts 11..=16 (`part = 10..=15`) -> `0x1A..=0x1F`
#[inline]
pub const fn part_patch_addr_mid(part: u8) -> u8 {
    0x10 | part_to_gs_block(part)
}

/// Returns the GS Patch Part Controller middle address byte (`40 2x xx`).
#[inline]
pub const fn part_ctrl_addr_mid(part: u8) -> u8 {
    0x20 | part_to_gs_block(part)
}

/// Returns the GS Patch Part Extension middle address byte (`40 4x xx`, used
/// for Tone Map Number, EQ On/Off, Output Assign, and Part EFX Assign).
#[inline]
pub const fn part_ext_addr_mid(part: u8) -> u8 {
    0x40 | part_to_gs_block(part)
}

/// Returns the GS Drum Setup Parameter address (`41 mX rr`) for:
/// - `map`: `0` = Drum Map 1 (`41 0X rr`), `1` = Drum Map 2 (`41 1X rr`)
/// - `field_nibble`: `1..=9` (`Pitch..=DelaySend`)
/// - `note`: `0..=127`
#[inline]
pub const fn drum_setup_addr(map: u8, field_nibble: u8, note: u8) -> [u8; 3] {
    [
        0x41,
        ((map & 0x01) << 4) | (field_nibble & 0x0F),
        note & 0x7F,
    ]
}

/// Encodes a Roland GS DT1 SysEx message:
/// `F0 41 <dev> 42 12 <aa> <bb> <cc> <data...> <checksum> F7`
///
/// When `coalesce` is `true`, sets `coalesce_key = Some([port, aa, bb, cc])`
/// so rapid parameter drags overwrite in place. When `false`, sets
/// `coalesce_key = None` to guarantee strict FIFO ordering.
pub fn encode_gs_dt1(
    port: u8,
    device_id: u8,
    addr: [u8; 3],
    data: &[u8],
    coalesce: bool,
) -> OutboundPacket {
    // 5 header bytes + 3 address bytes + data + 1 checksum + 1 F7
    let total_len = 5 + 3 + data.len() + 2;
    assert!(
        total_len <= midi_host_core::MAX_PACKET_LEN,
        "GS DT1 payload too large ({total_len} bytes)"
    );

    let mut buf = [0u8; midi_host_core::MAX_PACKET_LEN];
    buf[0] = 0xF0;
    buf[1] = ROLAND_MANUFACTURER_ID;
    buf[2] = device_id & 0x7F;
    buf[3] = GS_MODEL_ID;
    buf[4] = DT1_COMMAND_ID;
    buf[5] = addr[0] & 0x7F;
    buf[6] = addr[1] & 0x7F;
    buf[7] = addr[2] & 0x7F;
    for (i, &b) in data.iter().enumerate() {
        buf[8 + i] = b & 0x7F;
    }
    let checksum = roland_7bit(&buf[5..(8 + data.len())]);
    buf[8 + data.len()] = checksum;
    buf[9 + data.len()] = 0xF7;

    let coalesce_key = if coalesce {
        Some([port, buf[5], buf[6], buf[7]])
    } else {
        None
    };

    OutboundPacket::sysex(port, &buf[..total_len], coalesce_key)
}

/// Encodes a Roland GS Reset message (`40 00 7F 00`) with `coalesce_key = None`:
/// `F0 41 <dev> 42 12 40 00 7F 00 41 F7`.
pub fn encode_gs_reset(port: u8, device_id: u8) -> OutboundPacket {
    encode_gs_dt1(port, device_id, [0x40, 0x00, 0x7F], &[0x00], false)
}

/// Encodes Master Tune offset in tenths of a cent (`-1000..=+1000`, i.e. `-100.0..=+100.0` cents)
/// into 4 Roland 4-bit nibbles (`00 00 01 08` = `0x0018` to `00 07 0E 08` = `0x07E8`, center `00 04 00 00`).
#[inline]
pub const fn master_tune_tenths_to_nibbles(tenths: i16) -> [u8; 4] {
    let clamped = if tenths < -1000 {
        -1000
    } else if tenths > 1000 {
        1000
    } else {
        tenths
    };
    let raw = (1024 + clamped) as u16;
    [
        ((raw >> 12) & 0x0F) as u8,
        ((raw >> 8) & 0x0F) as u8,
        ((raw >> 4) & 0x0F) as u8,
        (raw & 0x0F) as u8,
    ]
}

/// Decodes 4 Roland 4-bit nibbles (`40 00 00..03`) into Master Tune tenths of a cent (`-1000..=+1000`).
#[inline]
pub const fn master_tune_nibbles_to_tenths(nibbles: [u8; 4]) -> i16 {
    let raw = (((nibbles[0] & 0x0F) as u16) << 12)
        | (((nibbles[1] & 0x0F) as u16) << 8)
        | (((nibbles[2] & 0x0F) as u16) << 4)
        | ((nibbles[3] & 0x0F) as u16);
    let tenths = raw as i16 - 1024;
    if tenths < -1000 {
        -1000
    } else if tenths > 1000 {
        1000
    } else {
        tenths
    }
}

/// Encodes Master Tune (`40 00 00`) as a 4-byte nibblized GS `DT1` packet (`coalesce = true`).
pub fn encode_master_tune(port: u8, device_id: u8, tenths: i16) -> OutboundPacket {
    let nibbles = master_tune_tenths_to_nibbles(tenths);
    encode_gs_dt1(port, device_id, [0x40, 0x00, 0x00], &nibbles, true)
}

/// Converts `name` into a 16-byte space-padded printable ASCII (`0x20..=0x7F`) GS Patch Name buffer.
/// Non-ASCII or control characters are replaced with ASCII space (`0x20`), and names > 16 bytes are truncated.
pub fn sanitize_patch_name_bytes(name: &str) -> [u8; 16] {
    let mut buf = [b' '; 16];
    for (dst, ch) in buf.iter_mut().zip(name.chars()) {
        let b = if ch.is_ascii() { ch as u8 } else { b' ' };
        *dst = if (0x20..=0x7F).contains(&b) { b } else { b' ' };
    }
    buf
}

/// Sanitizes `name` to printable ASCII up to 16 characters with trailing spaces trimmed.
pub fn sanitize_patch_name(name: &str) -> String {
    let bytes = sanitize_patch_name_bytes(name);
    let s = String::from_utf8_lossy(&bytes);
    s.trim_end_matches(' ').to_string()
}

/// Encodes GS Patch Name (`40 01 00..0F`, Model ID `0x42`) as a 16-byte `DT1` packet (`coalesce = true`).
pub fn encode_patch_name(port: u8, device_id: u8, name: &str) -> OutboundPacket {
    let bytes = sanitize_patch_name_bytes(name);
    encode_gs_dt1(port, device_id, [0x40, 0x01, 0x00], &bytes, true)
}

/// Total hardware polyphony ceiling for Roland SC-88Pro Voice Reserve (`40 01 10..1F`).
pub const MAX_VOICE_RESERVE_TOTAL: u8 = 64;

/// Encodes per-part Pitch Offset Fine in tenths of a Hz (`-120..=+120`, i.e. `-12.0..=+12.0 Hz`)
/// into 2 Roland 4-bit nibbles (`[0x00, 0x08]` .. `[0x0F, 0x08]`, center `[0x08, 0x00]`).
#[inline]
pub const fn pitch_offset_fine_tenths_to_nibbles(tenths: i16) -> [u8; 2] {
    let clamped = if tenths < -120 {
        -120
    } else if tenths > 120 {
        120
    } else {
        tenths
    };
    let raw = (128 + clamped) as u8;
    [(raw >> 4) & 0x0F, raw & 0x0F]
}

/// Decodes 2 Roland 4-bit nibbles (`40 1x 17..18`) into Pitch Offset Fine tenths of a Hz (`-120..=+120`).
#[inline]
pub const fn pitch_offset_fine_nibbles_to_tenths(nibbles: [u8; 2]) -> i16 {
    let raw = (((nibbles[0] & 0x0F) << 4) | (nibbles[1] & 0x0F)) as i16;
    let tenths = raw - 128;
    if tenths < -120 {
        -120
    } else if tenths > 120 {
        120
    } else {
        tenths
    }
}

/// Encodes per-part Pitch Offset Fine (`40 1x 17..18`) as a 2-byte nibblized `DT1` packet (`coalesce = true`).
pub fn encode_pitch_offset_fine(port: u8, device_id: u8, part: u8, tenths: i16) -> OutboundPacket {
    let nibbles = pitch_offset_fine_tenths_to_nibbles(tenths);
    encode_gs_dt1(
        port,
        device_id,
        [0x40, part_patch_addr_mid(part), 0x17],
        &nibbles,
        true,
    )
}

/// Enforces `0..=64` bounds and `sum(reserves) <= 64` across all 16 parts.
pub fn sanitize_voice_reserves(reserves: &mut [u8; 16]) {
    let mut remaining = u16::from(MAX_VOICE_RESERVE_TOTAL);
    for slot in reserves.iter_mut() {
        let clamped = u16::from(*slot).min(remaining);
        *slot = clamped as u8;
        remaining -= clamped;
    }
}

/// Sets a single part's Voice Reserve clamped to `64 - sum(other parts)` and returns the stored value.
pub fn set_voice_reserve_clamped(reserves: &mut [u8; 16], part: u8, value: u8) -> u8 {
    if part >= 16 {
        return 0;
    }
    let idx = usize::from(part);
    let other_sum: u16 = reserves
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != idx)
        .map(|(_, &v)| u16::from(v))
        .sum();
    let max_for_part = MAX_VOICE_RESERVE_TOTAL.saturating_sub(other_sum.min(64) as u8);
    let clamped = value.min(max_for_part);
    reserves[idx] = clamped;
    clamped
}

/// Encodes Voice Reserve (`40 01 10..1F`) as a single 16-byte GS-block-ordered `DT1` packet
/// (index `0` = Part 10, `1..=9` = Parts 1..=9, `10..=15` = Parts 11..=16).
pub fn encode_voice_reserve(
    port: u8,
    device_id: u8,
    reserves_by_part: &[u8; 16],
) -> OutboundPacket {
    let mut sanitized = *reserves_by_part;
    sanitize_voice_reserves(&mut sanitized);
    let mut wire = [0u8; 16];
    for (part_idx, &val) in sanitized.iter().enumerate() {
        wire[usize::from(part_to_gs_block(part_idx as u8))] = val;
    }
    encode_gs_dt1(port, device_id, [0x40, 0x01, 0x10], &wire, true)
}

/// Encodes a 3-byte MIDI Control Change message on `channel` (`0..=15`).
#[inline]
pub fn encode_cc(port: u8, channel: u8, cc: u8, value: u8) -> OutboundPacket {
    OutboundPacket::channel_3(port, 0xB0 | (channel & 0x0F), cc & 0x7F, value & 0x7F)
}

/// Enqueues a complete Bank Select MSB (CC#0), Bank Select LSB (CC#32), and
/// Program Change sequence strictly ordered after any preceding SysEx packets
/// (e.g. GS Reset or Rhythm Map switches), while still emitting immediately when
/// no SysEx is pending.
pub fn encode_bank_and_program(
    port: u8,
    channel: u8,
    bank_msb: u8,
    bank_lsb: u8,
    program: u8,
    out: &mut OutboundQueue,
) {
    let ch = channel & 0x0F;
    out.push_ordered(OutboundPacket::channel_3(
        port,
        0xB0 | ch,
        0x00,
        bank_msb & 0x7F,
    ));
    out.push_ordered(OutboundPacket::channel_3(
        port,
        0xB0 | ch,
        0x20,
        bank_lsb & 0x7F,
    ));
    out.push_ordered(OutboundPacket::channel_2(port, 0xC0 | ch, program & 0x7F));
}
