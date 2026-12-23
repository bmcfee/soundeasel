//! Shared Yamaha Reface `F0 43` SysEx protocol codec and parser.
//!
//! Supports:
//! - Parameter Change (`F0 43 1n 7F 1C <model> <ah> <am> <al> <data...> F7`, NO byte count, NO checksum)
//! - Bulk Dump (`F0 43 0n 7F 1C <bh> <bl> <model> <ah> <am> <al> <data...> <checksum> F7`)
//! - Dump Request (`F0 43 2n 7F 1C <model> <ah> <am> <al> F7`)
//!
//! Erratum handling: Bulk Header (`0E 0F 00`) and Bulk Footer (`0F 0F 00`) always transmit
//! byte count `00 04` (model + 3 address bytes), never `00 00`. On reception, both `00 04`
//! and `00 00` are defensively accepted on Header/Footer frames.

use midi_host_core::checksum::yamaha_7bit;
use midi_host_core::OutboundPacket;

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

/// Encodes a Yamaha Reface Parameter Change SysEx frame (NO byte count, NO checksum):
/// `F0 43 (0x10 | dev) 7F 1C <model> <ah> <am> <al> <data...> F7`.
pub fn encode_param_change(
    device_id: u8,
    model_id: u8,
    addr: [u8; 3],
    data: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(10 + data.len());
    out.push(0xF0);
    out.push(YAMAHA_MANUFACTURER_ID);
    out.push(0x10 | (device_id & 0x0F));
    out.push(REFACE_GROUP_HIGH);
    out.push(REFACE_GROUP_LOW);
    out.push(model_id & 0x7F);
    out.push(addr[0] & 0x7F);
    out.push(addr[1] & 0x7F);
    out.push(addr[2] & 0x7F);
    for &b in data {
        out.push(b & 0x7F);
    }
    out.push(0xF7);
    out
}

/// Builds a coalesced [`OutboundPacket`] for a Yamaha Reface Parameter Change.
///
/// Uses coalesce key `[0, ah, am, al]` so rapid knob drags collapse in place.
pub fn param_change_packet(
    port: u8,
    device_id: u8,
    model_id: u8,
    addr: [u8; 3],
    data: &[u8],
) -> OutboundPacket {
    let bytes = encode_param_change(device_id, model_id, addr, data);
    OutboundPacket::sysex(
        port,
        &bytes,
        Some([0, addr[0] & 0x7F, addr[1] & 0x7F, addr[2] & 0x7F]),
    )
}

/// Encodes a Yamaha Reface Bulk Dump SysEx frame:
/// `F0 43 (0x00 | dev) 7F 1C <bh> <bl> <model> <ah> <am> <al> <data...> <checksum> F7`.
///
/// Byte count is always `4 + data.len()` (model ID + 3 address bytes + data bytes),
/// so Bulk Header (`0E 0F 00`) and Bulk Footer (`0F 0F 00`) encode `00 04`.
pub fn encode_bulk_dump(
    device_id: u8,
    model_id: u8,
    addr: [u8; 3],
    data: &[u8],
) -> Vec<u8> {
    let byte_count = 4 + data.len();
    let bh = ((byte_count >> 7) & 0x7F) as u8;
    let bl = (byte_count & 0x7F) as u8;

    let mut payload = Vec::with_capacity(byte_count);
    payload.push(model_id & 0x7F);
    payload.push(addr[0] & 0x7F);
    payload.push(addr[1] & 0x7F);
    payload.push(addr[2] & 0x7F);
    for &b in data {
        payload.push(b & 0x7F);
    }
    let checksum = yamaha_7bit(&payload);

    let mut out = Vec::with_capacity(9 + payload.len());
    out.push(0xF0);
    out.push(YAMAHA_MANUFACTURER_ID);
    out.push(device_id & 0x0F);
    out.push(REFACE_GROUP_HIGH);
    out.push(REFACE_GROUP_LOW);
    out.push(bh);
    out.push(bl);
    out.extend_from_slice(&payload);
    out.push(checksum);
    out.push(0xF7);
    out
}

/// Builds a strictly FIFO (non-coalescing) [`OutboundPacket`] for a Bulk Dump frame.
pub fn bulk_dump_packet(
    port: u8,
    device_id: u8,
    model_id: u8,
    addr: [u8; 3],
    data: &[u8],
) -> OutboundPacket {
    let bytes = encode_bulk_dump(device_id, model_id, addr, data);
    OutboundPacket::sysex(port, &bytes, None)
}

/// Encodes a Yamaha Reface Dump Request SysEx frame:
/// `F0 43 (0x20 | dev) 7F 1C <model> <ah> <am> <al> F7`.
pub fn encode_dump_request(device_id: u8, model_id: u8, addr: [u8; 3]) -> Vec<u8> {
    vec![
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
    ]
}

/// Builds a strictly FIFO [`OutboundPacket`] for a Yamaha Reface Dump Request.
pub fn dump_request_packet(
    port: u8,
    device_id: u8,
    model_id: u8,
    addr: [u8; 3],
) -> OutboundPacket {
    let bytes = encode_dump_request(device_id, model_id, addr);
    OutboundPacket::sysex(port, &bytes, None)
}

/// Encodes a System Parameter Change setting MIDI Receive Channel (`00 00 01`).
///
/// `rx_channel`: `0..=15` for Ch 1..16, `16` (`0x10`) for All/Omni.
pub fn encode_receive_channel_change(device_id: u8, model_id: u8, rx_channel: u8) -> Vec<u8> {
    let clamped = rx_channel.min(0x10);
    encode_param_change(device_id, model_id, SYSTEM_RX_CHANNEL_ADDR, &[clamped])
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
    if raw[1] != YAMAHA_MANUFACTURER_ID
        || raw[3] != REFACE_GROUP_HIGH
        || raw[4] != REFACE_GROUP_LOW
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
}
