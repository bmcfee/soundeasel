//! Roland GS MIDI & SysEx (DT1) protocol encoders for the SC-88Pro.

use midi_host_core::checksum::roland_7bit;
use midi_host_core::{OutboundPacket, OutboundQueue};

/// Roland manufacturer ID (`41H`).
pub const ROLAND_MANUFACTURER_ID: u8 = 0x41;
/// Roland GS model ID (`42H`).
pub const GS_MODEL_ID: u8 = 0x42;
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
