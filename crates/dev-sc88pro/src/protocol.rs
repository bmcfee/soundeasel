//! Roland GS MIDI & SysEx (DT1 / RQ1) protocol encoders and decoders for the SC-88Pro.

use midi_host_core::checksum::roland_7bit;
use midi_host_core::{OutboundPacket, OutboundQueue};
use serde::{Deserialize, Serialize};

/// Roland manufacturer ID (`41H`).
pub const ROLAND_MANUFACTURER_ID: u8 = 0x41;
/// Roland GS model ID (`42H`).
pub const GS_MODEL_ID: u8 = 0x42;
/// Roland SC-88Pro LCD Frame Draw / Display model ID (`45H`).
pub const DISPLAY_MODEL_ID: u8 = 0x45;
/// Data Request 1 (RQ1) command ID (`11H`).
pub const RQ1_COMMAND_ID: u8 = 0x11;
/// Data Set 1 (DT1) command ID (`12H`).
pub const DT1_COMMAND_ID: u8 = 0x12;
/// Factory default Roland Device ID (`10H`, displayed as "17").
pub const DEFAULT_DEVICE_ID: u8 = 0x10;

/// Maps a 0-indexed part number (`0..=15` for Parts 1..=16, masked with `0x0F`) to its
/// Roland GS block nibble (`0x0..=0xF`):
/// - Part 10 (`part = 9`) -> `0x0`
/// - Parts 1..=9 (`part = 0..=8`) -> `0x1..=0x9`
/// - Parts 11..=16 (`part = 10..=15`) -> `0xA..=0xF`
#[inline]
pub const fn part_to_gs_block(part: u8) -> u8 {
    let part = part & 0x0F;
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

/// Parses and checksum-verifies an incoming Roland `DT1` (`12H`) frame for `expected_model`
/// (e.g. `GS_MODEL_ID` `0x42` or `DISPLAY_MODEL_ID` `0x45`):
/// `F0 41 <dev> <model> 12 <aa> <bb> <cc> <data...> <checksum> F7`.
pub fn parse_roland_dt1(raw: &[u8], expected_model: u8) -> Option<ParsedGsDt1<'_>> {
    // Minimum 1-byte DT1 frame: F0 41 dev model 12 aa bb cc dd sum F7 (11 bytes)
    if raw.len() < 11
        || raw[0] != 0xF0
        || *raw.last()? != 0xF7
        || raw[1] != ROLAND_MANUFACTURER_ID
        || raw[3] != expected_model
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

/// Parses and checksum-verifies an incoming Roland GS `DT1` (`12H`) frame:
/// `F0 41 <dev> 42 12 <aa> <bb> <cc> <data...> <checksum> F7`.
pub fn parse_gs_dt1(raw: &[u8]) -> Option<ParsedGsDt1<'_>> {
    parse_roland_dt1(raw, GS_MODEL_ID)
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

/// Encodes a Roland DT1 SysEx message for any `model_id` (`0x42` = GS, `0x45` = LCD Display):
/// `F0 41 <dev> <model> 12 <aa> <bb> <cc> <data...> <checksum> F7`.
pub fn encode_roland_dt1(
    port: u8,
    device_id: u8,
    model_id: u8,
    addr: [u8; 3],
    data: &[u8],
    coalesce: bool,
) -> OutboundPacket {
    // 5 header bytes + 3 address bytes + data + 1 checksum + 1 F7
    let data = &data[..data
        .len()
        .min(midi_host_core::MAX_PACKET_LEN.saturating_sub(10))];
    let total_len = 5 + 3 + data.len() + 2;

    let mut buf = [0u8; midi_host_core::MAX_PACKET_LEN];
    buf[0] = 0xF0;
    buf[1] = ROLAND_MANUFACTURER_ID;
    buf[2] = device_id & 0x7F;
    buf[3] = model_id & 0x7F;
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

/// Encodes a Roland GS DT1 (`model_id = 0x42`) SysEx message.
pub fn encode_gs_dt1(
    port: u8,
    device_id: u8,
    addr: [u8; 3],
    data: &[u8],
    coalesce: bool,
) -> OutboundPacket {
    encode_roland_dt1(port, device_id, GS_MODEL_ID, addr, data, coalesce)
}

/// SC-88Pro operating System Mode (`00 00 7F`, `docs/SC-88PRO_OM.pdf` pp. 118, 193, 196).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SystemMode {
    #[default]
    Mode1Single = 0,
    Mode2Double = 1,
}

impl SystemMode {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Mode1Single => 0x00,
            Self::Mode2Double => 0x01,
        }
    }

    #[inline]
    pub const fn from_u8(val: u8) -> Self {
        if val == 0 {
            Self::Mode1Single
        } else {
            Self::Mode2Double
        }
    }
}

/// Encodes SC-88Pro System Mode Set (`F0 41 <dev> 42 12 00 00 7F <mode> <cs> F7`)
/// with `coalesce_key = None` and `post_delay_us = Some(50_000)`.
pub fn encode_system_mode_set(port: u8, device_id: u8, mode: SystemMode) -> OutboundPacket {
    encode_gs_dt1(port, device_id, [0x00, 0x00, 0x7F], &[mode.as_u8()], false)
        .with_post_delay_ms(50)
}

/// Encodes Universal Non-Realtime General MIDI System On (`F0 7E 7F 09 01 F7`)
/// with `coalesce_key = None` and `post_delay_us = Some(50_000)`.
pub fn encode_gm_system_on(port: u8) -> OutboundPacket {
    OutboundPacket::sysex(port, &[0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7], None).with_post_delay_ms(50)
}

/// Encodes a GS DT1 message targeting either Part Group A (`addr_msb = 0x40`) or
/// Part Group B (`addr_msb = 0x50` from Port A, `0x40` on Port B, per manual p. 198).
pub fn encode_part_group_dt1(
    port: u8,
    device_id: u8,
    group_b: bool,
    mid: u8,
    lsb: u8,
    data: &[u8],
    coalesce: bool,
) -> OutboundPacket {
    let msb = if group_b && port == 0 { 0x50 } else { 0x40 };
    encode_gs_dt1(port, device_id, [msb, mid, lsb], data, coalesce)
}

/// Built-in 16×16 icons for the SC-88Pro LCD Frame Draw editor (row 0 = top, bit 0 = col 0).
pub const LCD_ICON_NOTE: [u16; 16] = [
    0x0000, 0x0380, 0x0F80, 0x3C80, 0x3080, 0x0080, 0x0080, 0x0080, 0x0080, 0x0080, 0x00F8, 0x00FC,
    0x00FC, 0x0078, 0x0000, 0x0000,
];
pub const LCD_ICON_WAVE: [u16; 16] = [
    0x0000, 0x0000, 0x0030, 0x0048, 0x0084, 0x0084, 0x8102, 0x4201, 0x4201, 0x2400, 0x2400, 0x1800,
    0x0000, 0x0000, 0x0000, 0x0000,
];
pub const LCD_ICON_SMILE: [u16; 16] = [
    0x07E0, 0x1FF8, 0x3FFC, 0x6006, 0x4002, 0xC663, 0xC663, 0xC003, 0xC003, 0xC423, 0xC3C3, 0x6006,
    0x3FFC, 0x1FF8, 0x07E0, 0x0000,
];

/// Packs a 16×16 LCD pixel grid (`pixels[row]` bit `col` = leftmost `0` .. rightmost `15`)
/// into 64 Roland Frame Draw dot bytes (`0x00..=0x1F`) per `docs/SC-88PRO_OM.pdf` p. 195:
/// strip 0 (`d00..=d15`) = cols 0..4, strip 1 (`d16..=d31`) = cols 5..9,
/// strip 2 (`d32..=d47`) = cols 10..14, strip 3 (`d48..=d63`) = col 15 in bit 4 (`0x10`).
pub fn pack_lcd_bitmap_16x16(pixels: &[u16; 16]) -> [u8; 64] {
    let mut out = [0u8; 64];
    for (row, &row_bits) in pixels.iter().enumerate() {
        for col in 0..16usize {
            if (row_bits & (1u16 << col)) != 0 {
                let strip = col / 5;
                let bit = 4 - (col % 5);
                out[strip * 16 + row] |= 1u8 << bit;
            }
        }
    }
    out
}

/// Unpacks 64 Roland Frame Draw dot bytes (`45h 10 0p 00/40`) back into 16×16 row bitmasks.
pub fn unpack_lcd_bitmap_16x16(bytes: &[u8; 64]) -> [u16; 16] {
    let mut pixels = [0u16; 16];
    for (row, row_bits) in pixels.iter_mut().enumerate() {
        for col in 0..16usize {
            let strip = col / 5;
            let bit = 4 - (col % 5);
            if (bytes[strip * 16 + row] & (1u8 << bit)) != 0 {
                *row_bits |= 1u16 << col;
            }
        }
    }
    pixels
}

/// Encodes Model ID `45h` ASCII Display Text (`10 00 00`, `1..=32` sanitized ASCII bytes `0x20..=0x7F`).
pub fn encode_lcd_text(port: u8, device_id: u8, text: &str) -> OutboundPacket {
    let mut bytes = [b' '; 32];
    let mut len = 0usize;
    for ch in text.chars().take(32) {
        let b = ch as u32;
        bytes[len] = if (0x20..=0x7F).contains(&b) {
            b as u8
        } else {
            b' '
        };
        len += 1;
    }
    let send_len = len.max(1);
    encode_roland_dt1(
        port,
        device_id,
        DISPLAY_MODEL_ID,
        [0x10, 0x00, 0x00],
        &bytes[..send_len],
        true,
    )
}

/// Encodes Model ID `45h` 16×16 Dot-Matrix Bitmap (`10 0p 00/40`, `page` in `1..=10`, Page 1 displays immediately).
pub fn encode_lcd_bitmap_page(
    port: u8,
    device_id: u8,
    page: u8,
    pixels: &[u16; 16],
) -> OutboundPacket {
    let p_num = page.clamp(1, 10);
    let mid = p_num.div_ceil(2);
    let lsb = if p_num % 2 == 1 { 0x00 } else { 0x40 };
    let packed = pack_lcd_bitmap_16x16(pixels);
    encode_roland_dt1(
        port,
        device_id,
        DISPLAY_MODEL_ID,
        [0x10, mid, lsb],
        &packed,
        true,
    )
}

/// Encodes Model ID `45h` Display Page selector (`10 20 00`: `0` = Bar Display, `1..=10` = Page 1..10).
pub fn encode_lcd_display_page(port: u8, device_id: u8, page: u8) -> OutboundPacket {
    encode_roland_dt1(
        port,
        device_id,
        DISPLAY_MODEL_ID,
        [0x10, 0x20, 0x00],
        &[page.min(10)],
        true,
    )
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

/// Encodes an 11-byte User Instrument block (`20 b0..bA pp`, Variation `64 + bank_idx`, `pp = program`).
pub fn encode_user_instrument(
    port: u8,
    device_id: u8,
    bank_idx: u8,
    program: u8,
    params_b0_to_ba: [u8; 11],
) -> Vec<OutboundPacket> {
    let b = bank_idx & 0x01;
    let pp = program & 0x7F;
    params_b0_to_ba
        .into_iter()
        .enumerate()
        .map(|(idx, val)| {
            encode_gs_dt1(
                port,
                device_id,
                [0x20, (b << 4) | (idx as u8), pp],
                &[val & 0x7F],
                false,
            )
        })
        .collect()
}

/// Encodes User Drum Set Name (`21 d0 00`, 12 ASCII bytes, `d = 0` for #65 / `1` for #66).
pub fn encode_user_drum_name(port: u8, device_id: u8, drum_idx: u8, name: &str) -> OutboundPacket {
    let d = drum_idx & 0x01;
    let mut ascii = [b' '; 12];
    for (slot, ch) in ascii.iter_mut().zip(name.chars()) {
        let b = ch as u32;
        if (0x20..=0x7F).contains(&b) {
            *slot = b as u8;
        }
    }
    encode_gs_dt1(port, device_id, [0x21, d << 4, 0x00], &ascii, true)
}

/// Encodes a single User Drum note parameter (`21 d1..dC rr`).
pub fn encode_user_drum_param(
    port: u8,
    device_id: u8,
    drum_idx: u8,
    field_nibble: u8,
    note: u8,
    val: u8,
) -> OutboundPacket {
    let d = drum_idx & 0x01;
    encode_gs_dt1(
        port,
        device_id,
        [0x21, (d << 4) | (field_nibble & 0x0F), note & 0x7F],
        &[val & 0x7F],
        true,
    )
}

/// Encodes a User Effect slot (`22 00 pp` 2 bytes + `22 03..16 pp`, `pp = 0..=63`).
pub fn encode_user_efx(
    port: u8,
    device_id: u8,
    slot_idx: u8,
    type_msb: u8,
    type_lsb: u8,
    params: &[u8; 20],
) -> Vec<OutboundPacket> {
    let pp = slot_idx.min(63);
    let mut pkts = Vec::with_capacity(21);
    pkts.push(encode_gs_dt1(
        port,
        device_id,
        [0x22, 0x00, pp],
        &[type_msb & 0x7F, type_lsb & 0x7F],
        false,
    ));
    for (idx, &v) in params.iter().enumerate() {
        pkts.push(encode_gs_dt1(
            port,
            device_id,
            [0x22, 0x03 + (idx as u8), pp],
            &[v & 0x7F],
            false,
        ));
    }
    pkts
}

/// Encodes User Patch Name (`23 pp 08`, 16 sanitized ASCII bytes, `pp = 0..=15` for `U01..=U16`).
pub fn encode_user_patch_name(
    port: u8,
    device_id: u8,
    patch_idx: u8,
    name: &str,
) -> OutboundPacket {
    let pp = patch_idx.min(15);
    let ascii = sanitize_patch_name_bytes(name);
    encode_gs_dt1(port, device_id, [0x23, pp, 0x08], &ascii, true)
}
