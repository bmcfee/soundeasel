//! Shared Yamaha Reface `F0 43` SysEx protocol codec and parser.
//!
//! Supports:
//! - Parameter Change (`F0 43 1n 7F 1C <model> <ah> <am> <al> <data...> F7`, NO byte count, NO checksum)
//! - Bulk Dump (`F0 43 0n 7F 1C <bh> <bl> <model> <ah> <am> <al> <data...> <checksum> F7`)
//! - Dump Request (`F0 43 2n 7F 1C <model> <ah> <am> <al> F7`)
//!
//! All [`OutboundPacket`] builders encode directly into stack buffers with zero heap
//! allocations so they are safe to call on real-time CLAP audio threads.
//!
//! Erratum handling: Bulk Header (`0E 0F 00`) and Bulk Footer (`0F 0F 00`) always transmit
//! byte count `00 04` (model + 3 address bytes), never `00 00`. On reception, both `00 04`
//! and `00 00` are defensively accepted on Header/Footer frames.

use midi_host_core::checksum::yamaha_7bit;
use midi_host_core::{OutboundPacket, MAX_PACKET_LEN};

/// Yamaha SysEx Manufacturer ID (`0x43`).
pub const YAMAHA_MANUFACTURER_ID: u8 = 0x43;
/// Reface series Group Number High (`0x7F`).
pub const REFACE_GROUP_HIGH: u8 = 0x7F;
/// Reface series Group Number Low (`0x1C`).
pub const REFACE_GROUP_LOW: u8 = 0x1C;
/// Yamaha Reface CS Model ID (`0x03`).
pub const MODEL_CS: u8 = 0x03;
/// Yamaha Reface DX Model ID (`0x05`).
pub const MODEL_DX: u8 = 0x05;

/// System parameter table base address (`00 00 00`).
pub const SYSTEM_BASE_ADDR: [u8; 3] = [0x00, 0x00, 0x00];
/// System MIDI Receive Channel parameter address (`00 00 01`).
pub const SYSTEM_RX_CHANNEL_ADDR: [u8; 3] = [0x00, 0x00, 0x01];
/// System MIDI Control parameter address (`00 00 0E`).
pub const SYSTEM_MIDI_CONTROL_ADDR: [u8; 3] = [0x00, 0x00, 0x0E];
/// Voice / TG Bulk Header address (`0E 0F 00`).
pub const BULK_HEADER_ADDR: [u8; 3] = [0x0E, 0x0F, 0x00];
/// Voice / TG Bulk Footer address (`0F 0F 00`).
pub const BULK_FOOTER_ADDR: [u8; 3] = [0x0F, 0x0F, 0x00];

/// Parsed Yamaha Reface SysEx message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YamahaMessage<'a> {
    /// Incoming Bulk Dump block (`F0 43 0n 7F 1C <bh> <bl> <model> <ah> <am> <al> <data...> <cksum> F7`).
    BulkDump {
        device_id: u8,
        model_id: u8,
        addr: [u8; 3],
        data: &'a [u8],
    },
    /// Incoming Parameter Change (`F0 43 1n 7F 1C <model> <ah> <am> <al> <data...> F7`).
    ParamChange {
        device_id: u8,
        model_id: u8,
        addr: [u8; 3],
        data: &'a [u8],
    },
}

/// Builds a coalesced [`OutboundPacket`] for a Yamaha Reface Parameter Change with zero heap allocations:
/// `F0 43 (0x10 | dev) 7F 1C <model> <ah> <am> <al> <data...> F7` (NO byte count, NO checksum).
///
/// Uses coalesce key `[0, ah, am, al]` so rapid knob drags collapse in place.
pub fn param_change_packet(
    port: u8,
    device_id: u8,
    model_id: u8,
    addr: [u8; 3],
    data: &[u8],
) -> OutboundPacket {
    let data = &data[..data.len().min(MAX_PACKET_LEN - 10)];
    let total_len = 10 + data.len();
    let mut buf = [0u8; MAX_PACKET_LEN];
    buf[0] = 0xF0;
    buf[1] = YAMAHA_MANUFACTURER_ID;
    buf[2] = 0x10 | (device_id & 0x0F);
    buf[3] = REFACE_GROUP_HIGH;
    buf[4] = REFACE_GROUP_LOW;
    buf[5] = model_id & 0x7F;
    buf[6] = addr[0] & 0x7F;
    buf[7] = addr[1] & 0x7F;
    buf[8] = addr[2] & 0x7F;
    for (i, &b) in data.iter().enumerate() {
        buf[9 + i] = b & 0x7F;
    }
    buf[9 + data.len()] = 0xF7;

    OutboundPacket::sysex(port, &buf[..total_len], Some([0, buf[6], buf[7], buf[8]]))
}

/// Encodes a Yamaha Reface Parameter Change SysEx frame into a `Vec<u8>`.
pub fn encode_param_change(device_id: u8, model_id: u8, addr: [u8; 3], data: &[u8]) -> Vec<u8> {
    param_change_packet(0, device_id, model_id, addr, data)
        .as_slice()
        .to_vec()
}

/// Builds a strictly FIFO (non-coalescing) [`OutboundPacket`] for a Bulk Dump frame with zero heap allocations:
/// `F0 43 (0x00 | dev) 7F 1C <bh> <bl> <model> <ah> <am> <al> <data...> <checksum> F7`.
///
/// Byte count is always `4 + data.len()` (model ID + 3 address bytes + data bytes),
/// so Bulk Header (`0E 0F 00`) and Bulk Footer (`0F 0F 00`) encode `00 04`.
pub fn bulk_dump_packet(
    port: u8,
    device_id: u8,
    model_id: u8,
    addr: [u8; 3],
    data: &[u8],
) -> OutboundPacket {
    let data = &data[..data.len().min(MAX_PACKET_LEN - 13)];
    let byte_count = 4 + data.len();
    let total_len = 9 + byte_count;

    let mut buf = [0u8; MAX_PACKET_LEN];
    buf[0] = 0xF0;
    buf[1] = YAMAHA_MANUFACTURER_ID;
    buf[2] = device_id & 0x0F;
    buf[3] = REFACE_GROUP_HIGH;
    buf[4] = REFACE_GROUP_LOW;
    buf[5] = ((byte_count >> 7) & 0x7F) as u8;
    buf[6] = (byte_count & 0x7F) as u8;
    buf[7] = model_id & 0x7F;
    buf[8] = addr[0] & 0x7F;
    buf[9] = addr[1] & 0x7F;
    buf[10] = addr[2] & 0x7F;
    for (i, &b) in data.iter().enumerate() {
        buf[11 + i] = b & 0x7F;
    }
    let checksum = yamaha_7bit(&buf[7..(7 + byte_count)]);
    buf[7 + byte_count] = checksum;
    buf[8 + byte_count] = 0xF7;

    OutboundPacket::sysex(port, &buf[..total_len], None)
}

/// Encodes a Yamaha Reface Bulk Dump SysEx frame into a `Vec<u8>`.
pub fn encode_bulk_dump(device_id: u8, model_id: u8, addr: [u8; 3], data: &[u8]) -> Vec<u8> {
    bulk_dump_packet(0, device_id, model_id, addr, data)
        .as_slice()
        .to_vec()
}

/// Builds a strictly FIFO [`OutboundPacket`] for a Yamaha Reface Dump Request with zero heap allocations:
/// `F0 43 (0x20 | dev) 7F 1C <model> <ah> <am> <al> F7`.
pub fn dump_request_packet(port: u8, device_id: u8, model_id: u8, addr: [u8; 3]) -> OutboundPacket {
    let bytes = [
        0xF0,
        YAMAHA_MANUFACTURER_ID,
        0x20 | (device_id & 0x0F),
        REFACE_GROUP_HIGH,
        REFACE_GROUP_LOW,
        model_id & 0x7F,
        addr[0] & 0x7F,
        addr[1] & 0x7F,
        addr[2] & 0x7F,
        0xF7,
    ];
    OutboundPacket::sysex(port, &bytes, None)
}

/// Encodes a Yamaha Reface Dump Request SysEx frame into a `Vec<u8>`.
pub fn encode_dump_request(device_id: u8, model_id: u8, addr: [u8; 3]) -> Vec<u8> {
    dump_request_packet(0, device_id, model_id, addr)
        .as_slice()
        .to_vec()
}

/// Builds a zero-allocation [`OutboundPacket`] for a System Parameter Change setting
/// MIDI Receive Channel (`00 00 01`), where `0..=15` = Ch 1..16 and `16` (`0x10`) = All.
pub fn receive_channel_packet(
    port: u8,
    device_id: u8,
    model_id: u8,
    rx_channel: u8,
) -> OutboundPacket {
    param_change_packet(
        port,
        device_id,
        model_id,
        SYSTEM_RX_CHANNEL_ADDR,
        &[rx_channel.min(0x10)],
    )
}

/// Encodes a System Parameter Change setting MIDI Receive Channel (`00 00 01`) into a `Vec<u8>`.
pub fn encode_receive_channel_change(device_id: u8, model_id: u8, rx_channel: u8) -> Vec<u8> {
    receive_channel_packet(0, device_id, model_id, rx_channel)
        .as_slice()
        .to_vec()
}

/// Builds a zero-allocation [`OutboundPacket`] for a System Parameter Change setting
/// MIDI Control (`00 00 0E`): `0` = Off, `1` = On.
pub fn midi_control_packet(port: u8, device_id: u8, model_id: u8, enabled: bool) -> OutboundPacket {
    param_change_packet(
        port,
        device_id,
        model_id,
        SYSTEM_MIDI_CONTROL_ADDR,
        &[u8::from(enabled)],
    )
}

/// Encodes a System Parameter Change setting MIDI Control (`00 00 0E`) into a `Vec<u8>`.
pub fn encode_midi_control_change(device_id: u8, model_id: u8, enabled: bool) -> Vec<u8> {
    midi_control_packet(0, device_id, model_id, enabled)
        .as_slice()
        .to_vec()
}

/// Parses and validates an incoming Yamaha Reface SysEx frame for `expected_model`.
///
/// Returns `None` for non-SysEx messages, realtime bytes (such as `0xFE` Active Sensing),
/// mismatched manufacturer/group/model IDs, invalid byte counts, or bad Bulk Dump checksums.
/// Defensively accepts both `00 04` and `00 00` byte counts on Bulk Header/Footer frames.
pub fn parse_yamaha_sysex(raw: &[u8], expected_model: u8) -> Option<YamahaMessage<'_>> {
    if raw.len() < 11 || raw[0] != 0xF0 || *raw.last()? != 0xF7 {
        return None;
    }
    if raw[1] != YAMAHA_MANUFACTURER_ID || raw[3] != REFACE_GROUP_HIGH || raw[4] != REFACE_GROUP_LOW
    {
        return None;
    }

    let cmd_hi = raw[2] & 0xF0;
    let device_id = raw[2] & 0x0F;

    match cmd_hi {
        // Parameter Change: F0 43 1n 7F 1C <model> <ah> <am> <al> <data...> F7
        0x10 => {
            let model_id = raw[5];
            if model_id != expected_model {
                return None;
            }
            let addr = [raw[6], raw[7], raw[8]];
            let data = &raw[9..raw.len() - 1];
            if data.is_empty() {
                return None;
            }
            Some(YamahaMessage::ParamChange {
                device_id,
                model_id,
                addr,
                data,
            })
        }
        // Bulk Dump: F0 43 0n 7F 1C <bh> <bl> <model> <ah> <am> <al> <data...> <cksum> F7
        0x00 => {
            if raw.len() < 13 {
                return None;
            }
            let bh = raw[5];
            let bl = raw[6];
            if bh > 0x7F || bl > 0x7F {
                return None;
            }
            let declared_count = (usize::from(bh) << 7) | usize::from(bl);
            let payload = &raw[7..raw.len() - 2];
            let model_id = payload[0];
            if model_id != expected_model {
                return None;
            }
            let addr = [payload[1], payload[2], payload[3]];
            let data = &payload[4..];

            let is_header_or_footer =
                (addr == BULK_HEADER_ADDR || addr == BULK_FOOTER_ADDR) && data.is_empty();
            let count_ok =
                declared_count == payload.len() || (is_header_or_footer && declared_count == 0);
            if !count_ok {
                return None;
            }

            let expected_cksum = yamaha_7bit(payload);
            let actual_cksum = raw[raw.len() - 2];
            if actual_cksum != expected_cksum {
                return None;
            }

            Some(YamahaMessage::BulkDump {
                device_id,
                model_id,
                addr,
                data,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_cs_and_dx_bulk_headers_and_footers() {
        assert_eq!(
            encode_bulk_dump(0, MODEL_CS, BULK_HEADER_ADDR, &[]),
            vec![0xF0, 0x43, 0x00, 0x7F, 0x1C, 0x00, 0x04, 0x03, 0x0E, 0x0F, 0x00, 0x60, 0xF7]
        );
        assert_eq!(
            encode_bulk_dump(0, MODEL_CS, BULK_FOOTER_ADDR, &[]),
            vec![0xF0, 0x43, 0x00, 0x7F, 0x1C, 0x00, 0x04, 0x03, 0x0F, 0x0F, 0x00, 0x5F, 0xF7]
        );
        assert_eq!(
            encode_bulk_dump(0, MODEL_DX, BULK_HEADER_ADDR, &[]),
            vec![0xF0, 0x43, 0x00, 0x7F, 0x1C, 0x00, 0x04, 0x05, 0x0E, 0x0F, 0x00, 0x5E, 0xF7]
        );
        assert_eq!(
            encode_bulk_dump(0, MODEL_DX, BULK_FOOTER_ADDR, &[]),
            vec![0xF0, 0x43, 0x00, 0x7F, 0x1C, 0x00, 0x04, 0x05, 0x0F, 0x0F, 0x00, 0x5D, 0xF7]
        );
    }

    #[test]
    fn parser_accepts_erratum_zero_count_on_header_and_footer_only() {
        // Defensive acceptance of 00 00 on Header/Footer
        let erratum_hdr = [
            0xF0, 0x43, 0x00, 0x7F, 0x1C, 0x00, 0x00, 0x03, 0x0E, 0x0F, 0x00, 0x60, 0xF7,
        ];
        assert_eq!(
            parse_yamaha_sysex(&erratum_hdr, MODEL_CS),
            Some(YamahaMessage::BulkDump {
                device_id: 0,
                model_id: MODEL_CS,
                addr: BULK_HEADER_ADDR,
                data: &[],
            })
        );

        // Bad checksum is rejected
        let mut bad_cksum = erratum_hdr;
        bad_cksum[11] = 0x61;
        assert_eq!(parse_yamaha_sysex(&bad_cksum, MODEL_CS), None);

        // Wrong model ID is rejected
        assert_eq!(parse_yamaha_sysex(&erratum_hdr, MODEL_DX), None);
    }

    #[test]
    fn golden_param_change_has_no_byte_count_and_no_checksum() {
        // CS Filter Cutoff (30 00 09) = 0x50
        let cs_cutoff = encode_param_change(0, MODEL_CS, [0x30, 0x00, 0x09], &[0x50]);
        assert_eq!(
            cs_cutoff,
            vec![0xF0, 0x43, 0x10, 0x7F, 0x1C, 0x03, 0x30, 0x00, 0x09, 0x50, 0xF7]
        );

        // DX Op 2 Output Level (31 01 12) = 0x64
        let dx_op2_lvl = encode_param_change(0, MODEL_DX, [0x31, 0x01, 0x12], &[0x64]);
        assert_eq!(
            dx_op2_lvl,
            vec![0xF0, 0x43, 0x10, 0x7F, 0x1C, 0x05, 0x31, 0x01, 0x12, 0x64, 0xF7]
        );
    }

    #[test]
    fn golden_midi_control_on_bytes() {
        assert_eq!(
            encode_midi_control_change(0, MODEL_CS, true),
            vec![0xF0, 0x43, 0x10, 0x7F, 0x1C, 0x03, 0x00, 0x00, 0x0E, 0x01, 0xF7]
        );
        assert_eq!(
            encode_midi_control_change(0, MODEL_DX, true),
            vec![0xF0, 0x43, 0x10, 0x7F, 0x1C, 0x05, 0x00, 0x00, 0x0E, 0x01, 0xF7]
        );
    }

    #[test]
    fn malformed_and_truncated_yamaha_sysex_never_panics() {
        let valid_pc = encode_param_change(0, MODEL_CS, [0x30, 0x00, 0x09], &[0x50]);
        for len in 0..valid_pc.len() {
            assert_eq!(parse_yamaha_sysex(&valid_pc[..len], MODEL_CS), None);
        }

        let valid_bd = encode_bulk_dump(0, MODEL_DX, [0x30, 0x00, 0x00], &[1, 2, 3, 4]);
        for len in 0..valid_bd.len() {
            assert_eq!(parse_yamaha_sysex(&valid_bd[..len], MODEL_DX), None);
        }

        // ParamChange with zero data bytes
        let empty_pc = [0xF0, 0x43, 0x10, 0x7F, 0x1C, 0x03, 0x30, 0x00, 0x09, 0xF7];
        assert_eq!(parse_yamaha_sysex(&empty_pc, MODEL_CS), None);

        // BulkDump erratum `00 00` count must be rejected for non-header/footer data blocks
        let mut bad_zero_cnt = valid_bd.clone();
        bad_zero_cnt[5] = 0x00;
        bad_zero_cnt[6] = 0x00;
        assert_eq!(parse_yamaha_sysex(&bad_zero_cnt, MODEL_DX), None);

        // Non-7-bit byte count in BulkDump
        let mut hi_cnt = valid_bd;
        hi_cnt[6] = 0x80;
        assert_eq!(parse_yamaha_sysex(&hi_cnt, MODEL_DX), None);

        // Wrong manufacturer, group, and unsupported command nibble (0x20 = dump request)
        let dump_req = encode_dump_request(0, MODEL_CS, BULK_HEADER_ADDR);
        assert_eq!(parse_yamaha_sysex(&dump_req, MODEL_CS), None);

        let mut wrong_mfg = valid_pc.clone();
        wrong_mfg[1] = 0x41;
        assert_eq!(parse_yamaha_sysex(&wrong_mfg, MODEL_CS), None);

        let mut wrong_grp = valid_pc;
        wrong_grp[4] = 0x1B;
        assert_eq!(parse_yamaha_sysex(&wrong_grp, MODEL_CS), None);

        // Oversized packet clamps instead of panicking
        let huge = [0x55u8; 400];
        let clamped_pc = param_change_packet(0, 0, MODEL_CS, [0x30, 0x00, 0x00], &huge);
        assert_eq!(clamped_pc.as_slice().len(), MAX_PACKET_LEN);
        let clamped_bd = bulk_dump_packet(0, 0, MODEL_DX, [0x30, 0x00, 0x00], &huge);
        assert_eq!(clamped_bd.as_slice().len(), MAX_PACKET_LEN);

        // Deterministic PRNG byte slices must never panic
        let mut rng: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut buf = Vec::new();
        for case in 0..256u32 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let len = (rng as usize % 64) + if case % 8 == 0 { 0 } else { 1 };
            buf.clear();
            for i in 0..len {
                rng = rng
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(case as u64 + i as u64);
                buf.push((rng >> 24) as u8);
            }
            if case % 3 == 0 && !buf.is_empty() {
                buf[0] = 0xF0;
                *buf.last_mut().unwrap() = 0xF7;
            }
            let _ = parse_yamaha_sysex(&buf, MODEL_CS);
            let _ = parse_yamaha_sysex(&buf, MODEL_DX);
        }
    }
}
