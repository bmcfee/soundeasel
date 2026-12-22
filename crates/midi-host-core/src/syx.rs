//! Standard `.syx` binary SysEx export helpers.

use crate::{OutboundQueue, SynthDevice};

/// Drains all queued SysEx packets from `queue` and concatenates their raw
/// `0xF0 .. 0xF7` bytes into a standard `.syx` byte vector.
pub fn drain_syx_bytes(queue: &mut OutboundQueue) -> Vec<u8> {
    let mut bytes = Vec::new();
    for pkt in queue.drain_all_sysex() {
        bytes.extend_from_slice(pkt.as_slice());
    }
    bytes
}

/// Builds a standard `.syx` dump for `state` by draining SysEx packets emitted
/// by `device.reset_messages()` (optional) and `device.sync_diff()`.
pub fn export_device_sync_syx<D: SynthDevice>(
    device: &D,
    state: &D::State,
    include_reset: bool,
) -> Vec<u8> {
    let mut queue = OutboundQueue::new(device.default_sysex_cooldown_ms());
    if include_reset {
        device.reset_messages(state, &mut queue);
    }
    device.sync_diff(state, &mut queue);
    drain_syx_bytes(&mut queue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutboundPacket;

    #[test]
    fn drain_syx_bytes_concatenates_only_sysex_in_order() {
        let mut q = OutboundQueue::new(30);
        q.push(OutboundPacket::channel_3(0, 0xB0, 0x07, 100));
        q.push(OutboundPacket::sysex(0, &[0xF0, 0x41, 0x10, 0xF7], None));
        q.push(OutboundPacket::sysex(0, &[0xF0, 0x41, 0x11, 0xF7], Some([0, 1, 2, 3])));

        let raw = drain_syx_bytes(&mut q);
        assert_eq!(raw, vec![0xF0, 0x41, 0x10, 0xF7, 0xF0, 0x41, 0x11, 0xF7]);
        assert_eq!(q.sysex_len(), 0);
        // Channel packet remains untouched
        assert_eq!(q.channel_len(), 1);
    }
}
