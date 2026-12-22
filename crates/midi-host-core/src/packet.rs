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
}

impl OutboundPacket {
    /// Creates an outbound packet from raw bytes.
    ///
    /// # Panics
    /// Panics if `data.len() > MAX_PACKET_LEN`.
    pub fn from_slice(
        port: u8,
        data: &[u8],
        is_sysex: bool,
        coalesce_key: Option<[u8; 4]>,
    ) -> Self {
        assert!(
            data.len() <= MAX_PACKET_LEN,
            "MIDI packet length {} exceeds MAX_PACKET_LEN ({})",
            data.len(),
            MAX_PACKET_LEN
        );
        let mut bytes = [0u8; MAX_PACKET_LEN];
        bytes[..data.len()].copy_from_slice(data);
        Self {
            port,
            bytes,
            len: data.len() as u16,
            is_sysex,
            coalesce_key,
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
        }
    }

    /// Creates a SysEx packet with an optional coalescing key.
    #[inline]
    pub fn sysex(port: u8, data: &[u8], coalesce_key: Option<[u8; 4]>) -> Self {
        Self::from_slice(port, data, true, coalesce_key)
    }

    /// Returns the valid byte slice of this packet.
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}
