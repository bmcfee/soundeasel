//! Pure-Rust core primitives for hardware MIDI synthesizer hosts.
//!
//! Zero GUI or MIDI I/O dependencies: suitable for both standalone wall-clock
//! hosts and real-time CLAP audio plugin `process()` callbacks.

pub mod checksum;
pub mod device;
pub mod packet;
pub mod persist;
pub mod queue;
pub mod syx;

pub use device::SynthDevice;
pub use packet::{OutboundPacket, MAX_PACKET_LEN};
pub use persist::{HostPersistedState, MidiLearnState};
pub use queue::{OutboundQueue, DEFAULT_SYSEX_COOLDOWN_MS};
pub use syx::{drain_syx_bytes, export_device_sync_syx};
