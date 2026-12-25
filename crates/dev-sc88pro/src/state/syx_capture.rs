//! Verbatim `.syx` raw bulk-dump capture handle.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Snapshot of an active or completed raw `.syx` bulk-dump capture buffer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyxCaptureSnapshot {
    pub armed: bool,
    pub scope_label: String,
    pub expected_packets: Option<usize>,
    pub packet_count: usize,
    pub byte_count: usize,
    pub is_streaming: bool,
    pub is_complete: bool,
}

#[derive(Debug, Default)]
struct SyxCaptureBuffer {
    armed: bool,
    scope_label: String,
    expected_packets: Option<usize>,
    packet_count: usize,
    raw_bytes: Vec<u8>,
    started_at: Option<Instant>,
    last_packet_at: Option<Instant>,
}

/// Shared, `#[serde(skip)]` handle for verbatim `.syx` bulk-dump capture.
///
/// Cloning shares the underlying buffer (`Arc`), and `PartialEq`/`Eq` always
/// yield `true` so undo history, scene diffs, and patch round-trip equality
/// compare only synthesizer parameter state.
#[derive(Clone, Debug, Default)]
pub struct SyxCaptureHandle {
    inner: Arc<Mutex<SyxCaptureBuffer>>,
}

impl PartialEq for SyxCaptureHandle {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for SyxCaptureHandle {}

impl SyxCaptureHandle {
    /// Arms a fresh `.syx` archive capture for `scope_label`.
    pub fn arm(&self, scope_label: impl Into<String>, expected_packets: Option<usize>) {
        if let Ok(mut buf) = self.inner.lock() {
            buf.armed = true;
            buf.scope_label = scope_label.into();
            buf.expected_packets = expected_packets;
            buf.packet_count = 0;
            buf.raw_bytes.clear();
            buf.started_at = Some(Instant::now());
            buf.last_packet_at = None;
        }
    }

    /// Clears any captured `.syx` data and disarms capture.
    pub fn clear(&self) {
        if let Ok(mut buf) = self.inner.lock() {
            *buf = SyxCaptureBuffer::default();
        }
    }

    /// Records a checksum-verified incoming `DT1` frame verbatim when capture is
    /// armed or when `is_bulk_addr` indicates a bulk-dump frame (`08/28..2B/48..59 xx xx`).
    pub fn record_dt1_frame(&self, raw: &[u8], is_bulk_addr: bool) {
        let Ok(mut buf) = self.inner.lock() else {
            return;
        };
        let now = Instant::now();
        if !buf.armed {
            if !is_bulk_addr {
                return;
            }
            buf.armed = true;
            buf.scope_label = "Bulk Dump".to_string();
            buf.expected_packets = None;
            buf.packet_count = 0;
            buf.raw_bytes.clear();
            buf.started_at = Some(now);
            buf.last_packet_at = None;
        } else if !is_bulk_addr
            && buf.packet_count > 0
            && buf
                .last_packet_at
                .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(1500))
        {
            // Previous capture finished; do not append unrelated single DT1 edits.
            return;
        } else if is_bulk_addr
            && buf.packet_count > 0
            && buf.scope_label == "Bulk Dump"
            && buf
                .last_packet_at
                .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(1500))
        {
            // New passive bulk dump started after previous completed.
            buf.packet_count = 0;
            buf.raw_bytes.clear();
            buf.started_at = Some(now);
        }

        buf.raw_bytes.extend_from_slice(raw);
        buf.packet_count += 1;
        buf.last_packet_at = Some(now);
    }

    /// Returns a non-blocking status snapshot of the capture buffer.
    pub fn snapshot(&self) -> SyxCaptureSnapshot {
        let Ok(buf) = self.inner.lock() else {
            return SyxCaptureSnapshot::default();
        };
        let since_last = buf.last_packet_at.map(|t| t.elapsed());
        let is_streaming = buf.armed
            && (since_last.is_some_and(|d| d < Duration::from_millis(1500))
                || (buf.packet_count == 0
                    && buf
                        .started_at
                        .is_some_and(|t| t.elapsed() < Duration::from_secs(3))));
        let is_complete =
            buf.packet_count > 0 && since_last.is_some_and(|d| d >= Duration::from_millis(1500));
        SyxCaptureSnapshot {
            armed: buf.armed,
            scope_label: buf.scope_label.clone(),
            expected_packets: buf.expected_packets,
            packet_count: buf.packet_count,
            byte_count: buf.raw_bytes.len(),
            is_streaming,
            is_complete,
        }
    }

    /// Clones the captured `.syx` bytes for saving to disk.
    pub fn bytes(&self) -> Vec<u8> {
        self.inner
            .lock()
            .map(|buf| buf.raw_bytes.clone())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syx_capture_arm_record_ignore_non_bulk_and_clear() {
        let h = SyxCaptureHandle::default();
        assert_eq!(h.snapshot(), SyxCaptureSnapshot::default());

        // Single non-bulk packet ignored while disarmed
        h.record_dt1_frame(&[0xF0, 0x41, 0xF7], false);
        assert_eq!(h.snapshot().packet_count, 0);

        // Passive bulk packet auto-arms
        h.record_dt1_frame(&[0xF0, 0x41, 0x01, 0xF7], true);
        let s = h.snapshot();
        assert!(s.armed);
        assert!(s.is_streaming);
        assert_eq!(s.packet_count, 1);
        assert_eq!(s.scope_label, "Bulk Dump");
        assert_eq!(h.bytes(), vec![0xF0, 0x41, 0x01, 0xF7]);

        h.clear();
        assert!(!h.snapshot().armed);
        assert!(h.bytes().is_empty());

        // Explicit arm captures both bulk and non-bulk until clear
        h.arm("Active Session", Some(2));
        h.record_dt1_frame(&[0xF0, 0x01, 0xF7], false);
        h.record_dt1_frame(&[0xF0, 0x02, 0xF7], false);
        let s2 = h.snapshot();
        assert_eq!(s2.scope_label, "Active Session");
        assert_eq!(s2.expected_packets, Some(2));
        assert_eq!(s2.packet_count, 2);
        assert_eq!(s2.byte_count, 6);
    }
}
