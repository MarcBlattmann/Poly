//! Clean-room CoreMIDI state, status codes, and packet/event list helpers.
//!
//! References: public Apple CoreMIDI headers (`MIDIServices.h`, `MIDIThruConnection.h`).

use alloc::collections::BTreeSet;

pub type OSStatus = i32;
pub type MIDIObjectRef = u32;
pub type MIDIClientRef = u32;
pub type MIDIPortRef = u32;
pub type MIDIEndpointRef = u32;
pub type MIDITimeStamp = u64;

pub const NO_ERR: OSStatus = 0;
pub const K_MIDI_INVALID_CLIENT: OSStatus = -10830;
pub const K_MIDI_INVALID_PORT: OSStatus = -10831;
pub const K_MIDI_OBJECT_NOT_FOUND: OSStatus = -10842;
pub const K_MIDI_UNKNOWN_ENDPOINT: OSStatus = -10834;
pub const K_MIDI_WRONG_PROPERTY_TYPE: OSStatus = -10837;
pub const K_MIDI_NO_CONNECTION: OSStatus = -10833;
pub const K_MIDI_UNKNOWN_PROPERTY: OSStatus = -10835;

/// Minimal in-memory tracker for CoreMIDI clients and ports.
///
/// Poly exposes 0 MIDI hardware devices, sources, and destinations cleanly.
#[derive(Debug, Default)]
pub struct MidiState {
    next_ref: u32,
    clients: BTreeSet<MIDIClientRef>,
    ports: BTreeSet<MIDIPortRef>,
}

impl MidiState {
    pub const fn new() -> Self {
        Self { next_ref: 1, clients: BTreeSet::new(), ports: BTreeSet::new() }
    }

    fn alloc_ref(&mut self) -> u32 {
        let id = self.next_ref;
        self.next_ref = self.next_ref.saturating_add(1).max(1);
        id
    }

    pub fn create_client(&mut self) -> MIDIClientRef {
        let id = self.alloc_ref();
        self.clients.insert(id);
        id
    }

    pub fn dispose_client(&mut self, client: MIDIClientRef) -> OSStatus {
        if self.clients.remove(&client) { NO_ERR } else { K_MIDI_INVALID_CLIENT }
    }

    pub fn create_port(&mut self, client: MIDIClientRef) -> Result<MIDIPortRef, OSStatus> {
        if !self.clients.contains(&client) {
            return Err(K_MIDI_INVALID_CLIENT);
        }
        let id = self.alloc_ref();
        self.ports.insert(id);
        Ok(id)
    }

    pub fn has_port(&self, port: MIDIPortRef) -> bool {
        self.ports.contains(&port)
    }

    pub fn device_count(&self) -> usize {
        0
    }

    pub fn source_count(&self) -> usize {
        0
    }

    pub fn destination_count(&self) -> usize {
        0
    }
}

/// Initializes a `MIDIPacketList` header inside `buf` and returns byte offset of first packet.
///
/// Layout (`MIDIServices.h`, x86_64):
/// - `numPackets: u32` at offset 0
/// - `packet[0]: MIDIPacket` starting at offset 4 (`timeStamp: u64`, `length: u16`, `data[..]`)
pub fn packet_list_init(buf: &mut [u8]) -> Option<usize> {
    if buf.len() < 4 {
        return None;
    }
    buf[0..4].copy_from_slice(&0u32.to_le_bytes());
    Some(4)
}

/// Appends one MIDI packet to a `MIDIPacketList` buffer.
///
/// Returns the byte offset of the appended packet, or `None` if `buf` is too small.
pub fn packet_list_add(buf: &mut [u8], offset: usize, timestamp: MIDITimeStamp, data: &[u8]) -> Option<usize> {
    if buf.len() < 4 || offset < 4 || data.len() > u16::MAX as usize {
        return None;
    }
    let header_len = 8 + 2; // timeStamp (u64) + length (u16)
    let end = offset.checked_add(header_len)?.checked_add(data.len())?;
    if end > buf.len() {
        return None;
    }
    buf[offset..offset + 8].copy_from_slice(&timestamp.to_le_bytes());
    buf[offset + 8..offset + 10].copy_from_slice(&(data.len() as u16).to_le_bytes());
    buf[offset + 10..end].copy_from_slice(data);
    let count = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]).saturating_add(1);
    buf[0..4].copy_from_slice(&count.to_le_bytes());
    Some(offset)
}

/// Initializes a `MIDIEventList` header inside `buf`.
///
/// Layout (`MIDIServices.h`, x86_64):
/// - `protocol: i32` at offset 0
/// - `numPackets: u32` at offset 4
/// - `packet[0]: MIDIEventPacket` starting at offset 8 (`timeStamp: u64`, `wordCount: u32`, `words[..]`)
pub fn event_list_init(buf: &mut [u8], protocol: i32) -> Option<usize> {
    if buf.len() < 8 {
        return None;
    }
    buf[0..4].copy_from_slice(&protocol.to_le_bytes());
    buf[4..8].copy_from_slice(&0u32.to_le_bytes());
    Some(8)
}

/// Appends one `MIDIEventPacket` (array of 32-bit UMP words) to a `MIDIEventList` buffer.
pub fn event_list_add(buf: &mut [u8], offset: usize, timestamp: MIDITimeStamp, words: &[u32]) -> Option<usize> {
    if buf.len() < 8 || offset < 8 || words.len() > u32::MAX as usize {
        return None;
    }
    let header_len = 8 + 4; // timeStamp (u64) + wordCount (u32)
    let data_bytes = words.len().checked_mul(4)?;
    let end = offset.checked_add(header_len)?.checked_add(data_bytes)?;
    if end > buf.len() {
        return None;
    }
    buf[offset..offset + 8].copy_from_slice(&timestamp.to_le_bytes());
    buf[offset + 8..offset + 12].copy_from_slice(&(words.len() as u32).to_le_bytes());
    let mut pos = offset + 12;
    for &w in words {
        buf[pos..pos + 4].copy_from_slice(&w.to_le_bytes());
        pos += 4;
    }
    let count = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]).saturating_add(1);
    buf[4..8].copy_from_slice(&count.to_le_bytes());
    Some(offset)
}
