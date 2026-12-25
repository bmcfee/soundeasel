//! Driver tests for the Roland SC-88Pro [`SynthDevice`].

pub mod param_matrix;
pub mod protocol;

use midi_host_core::{OutboundPacket, OutboundQueue};

pub(super) fn drain_all_packets(q: &mut OutboundQueue) -> Vec<OutboundPacket> {
    let mut out = Vec::new();
    while !q.is_empty() {
        q.drain_ready(|p| out.push(p));
        if !q.is_empty() {
            q.advance_ms(q.cooldown_ms().max(1));
        }
    }
    out
}
