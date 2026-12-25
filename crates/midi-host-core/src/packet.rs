//! Allocation-free outbound MIDI packet representation.

/// Maximum MIDI message length supported by [`OutboundPacket`].
pub const MAX_PACKET_LEN: usize = 256;

/// Stack-allocated outbound MIDI packet.
///
/// Suitable for real-time audio threads without heap allocations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboundPacket {
    /// Logical output port index (e.g. `0` = Port A, `1` = Port B).
    pub port: u8,
    /// Raw MIDI message bytes (only `bytes[..len as usize]` are valid).
    pub bytes: [u8; MAX_PACKET_LEN],
    /// Number of valid bytes in [`Self::bytes`].
    pub len: u16,
    /// `true` for SysEx (`0xF0 .. 0xF7`), `false` for channel/short MIDI.
    pub is_sysex: bool,
    /// Optional 4-byte coalescing key for paced SysEx writes.
    ///
    /// When `Some(key)`, enqueuing overwrites any pending SysEx packet in
    /// [`crate::OutboundQueue`] that carries the same key.
    /// When `None`, the packet is queued strictly FIFO without coalescing.
    pub coalesce_key: Option<[u8; 4]>,
    /// Optional explicit post-transmission delay in microseconds (e.g. `50_000`
    /// after Roland GS Reset). When `0`, callers fall back to the configured
    /// SysEx cooldown for SysEx packets or `0` for channel MIDI.
    pub post_delay_us: u32,
}

impl OutboundPacket {
    /// Creates an outbound packet from raw bytes, clamping lengths above [`MAX_PACKET_LEN`].
    pub fn from_slice(
        port: u8,
        data: &[u8],
        is_sysex: bool,
        coalesce_key: Option<[u8; 4]>,
    ) -> Self {
        let len = data.len().min(MAX_PACKET_LEN);
        let mut bytes = [0u8; MAX_PACKET_LEN];
        bytes[..len].copy_from_slice(&data[..len]);
        Self {
            port,
            bytes,
            len: len as u16,
            is_sysex,
            coalesce_key,
            post_delay_us: 0,
        }
    }

    /// Creates a non-SysEx channel MIDI packet from a slice.
    #[inline]
    pub fn channel(port: u8, data: &[u8]) -> Self {
        Self::from_slice(port, data, false, None)
    }

    /// Creates a 2-byte channel MIDI packet (e.g. Program Change, Channel Pressure).
    #[inline]
    pub fn channel_2(port: u8, status: u8, data1: u8) -> Self {
        let mut bytes = [0u8; MAX_PACKET_LEN];
        bytes[0] = status;
        bytes[1] = data1;
        Self {
            port,
            bytes,
            len: 2,
            is_sysex: false,
            coalesce_key: None,
            post_delay_us: 0,
        }
    }

    /// Creates a 3-byte channel MIDI packet (e.g. Control Change, Note On/Off).
    #[inline]
    pub fn channel_3(port: u8, status: u8, data1: u8, data2: u8) -> Self {
        let mut bytes = [0u8; MAX_PACKET_LEN];
        bytes[0] = status;
        bytes[1] = data1;
        bytes[2] = data2;
        Self {
            port,
            bytes,
            len: 3,
            is_sysex: false,
            coalesce_key: None,
            post_delay_us: 0,
        }
    }

    /// Creates a SysEx packet with an optional coalescing key.
    #[inline]
    pub fn sysex(port: u8, data: &[u8], coalesce_key: Option<[u8; 4]>) -> Self {
        Self::from_slice(port, data, true, coalesce_key)
    }

    /// Sets an explicit post-transmission delay in microseconds on this packet.
    #[inline]
    pub fn with_post_delay_us(mut self, post_delay_us: u32) -> Self {
        self.post_delay_us = post_delay_us;
        self
    }

    /// Sets an explicit post-transmission delay in milliseconds on this packet.
    #[inline]
    pub fn with_post_delay_ms(mut self, post_delay_ms: u32) -> Self {
        self.post_delay_us = post_delay_ms.saturating_mul(1_000);
        self
    }

    /// Returns the valid byte slice of this packet.
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outbound_packet_constructors_delays_and_clamping() {
        let ch2 = OutboundPacket::channel_2(1, 0xC2, 42);
        assert_eq!(ch2.port, 1);
        assert!(!ch2.is_sysex);
        assert_eq!(ch2.as_slice(), &[0xC2, 42]);

        let ch3 = OutboundPacket::channel_3(0, 0xB0, 7, 100);
        assert_eq!(ch3.as_slice(), &[0xB0, 7, 100]);

        let ch_slice = OutboundPacket::channel(0, &[0x90, 60, 127]);
        assert_eq!(ch_slice.as_slice(), &[0x90, 60, 127]);

        let syx = OutboundPacket::sysex(0, &[0xF0, 0x7E, 0x7F, 0xF7], Some([0, 1, 2, 3]))
            .with_post_delay_us(12_500);
        assert!(syx.is_sysex);
        assert_eq!(syx.coalesce_key, Some([0, 1, 2, 3]));
        assert_eq!(syx.post_delay_us, 12_500);

        let ms_pkt = syx.with_post_delay_ms(50);
        assert_eq!(ms_pkt.post_delay_us, 50_000);
        assert_eq!(syx.with_post_delay_ms(u32::MAX).post_delay_us, u32::MAX);

        // Oversized buffer clamps to MAX_PACKET_LEN without panicking
        let huge = [0x5Au8; MAX_PACKET_LEN + 64];
        let clamped = OutboundPacket::from_slice(0, &huge, true, None);
        assert_eq!(clamped.as_slice().len(), MAX_PACKET_LEN);
        assert!(clamped.as_slice().iter().all(|&b| b == 0x5A));
    }
}
