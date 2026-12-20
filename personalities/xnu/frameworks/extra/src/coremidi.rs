//! Thin shim for `CoreMIDI.framework` (22 Chrome x86_64 imports).

use core::ffi::c_void;
use poly_mac_extra::constants::{
    MIDI_PROP_DISPLAY_NAME_Z, MIDI_PROP_DRIVER_VERSION_Z, MIDI_PROP_MANUFACTURER_Z,
    MIDI_PROP_UNIQUE_ID_Z,
};
use poly_mac_extra::midi::{
    K_MIDI_INVALID_CLIENT, K_MIDI_OBJECT_NOT_FOUND, K_MIDI_UNKNOWN_PROPERTY, MIDIClientRef,
    MIDIEndpointRef, MIDIObjectRef, MIDIPortRef, MIDITimeStamp, MidiState, NO_ERR, OSStatus,
    event_list_add, event_list_init, packet_list_add, packet_list_init,
};

use crate::{Global, cfstr_export};

static MIDI: Global<MidiState> = Global::new(MidiState::new());

cfstr_export!(kMIDIPropertyDisplayName, DATA_MIDI_DISPLAY_NAME, MIDI_PROP_DISPLAY_NAME_Z);
cfstr_export!(kMIDIPropertyDriverVersion, DATA_MIDI_DRIVER_VERSION, MIDI_PROP_DRIVER_VERSION_Z);
cfstr_export!(kMIDIPropertyManufacturer, DATA_MIDI_MANUFACTURER, MIDI_PROP_MANUFACTURER_Z);
cfstr_export!(kMIDIPropertyUniqueID, DATA_MIDI_UNIQUE_ID, MIDI_PROP_UNIQUE_ID_Z);

#[unsafe(no_mangle)]
pub extern "C" fn MIDIClientCreate(
    _name: *const c_void,
    _notify_proc: *const c_void,
    _notify_ref_con: *mut c_void,
    out_client: *mut MIDIClientRef,
) -> OSStatus {
    if out_client.is_null() {
        return K_MIDI_INVALID_CLIENT;
    }
    let id = MIDI.get().create_client();
    // SAFETY: checked non-null out pointer.
    unsafe { *out_client = id };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIClientDispose(client: MIDIClientRef) -> OSStatus {
    MIDI.get().dispose_client(client)
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIGetNumberOfDestinations() -> usize {
    MIDI.get().destination_count()
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIGetNumberOfSources() -> usize {
    MIDI.get().source_count()
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIGetDestination(_dest_index: usize) -> MIDIEndpointRef {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIGetSource(_source_index: usize) -> MIDIEndpointRef {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIInputPortCreate(
    client: MIDIClientRef,
    _port_name: *const c_void,
    _read_proc: *const c_void,
    _ref_con: *mut c_void,
    out_port: *mut MIDIPortRef,
) -> OSStatus {
    if out_port.is_null() {
        return K_MIDI_INVALID_CLIENT;
    }
    match MIDI.get().create_port(client) {
        Ok(id) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *out_port = id };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIInputPortCreateWithProtocol(
    client: MIDIClientRef,
    _port_name: *const c_void,
    _protocol: i32,
    out_port: *mut MIDIPortRef,
    _receive_block: *const c_void,
) -> OSStatus {
    if out_port.is_null() {
        return K_MIDI_INVALID_CLIENT;
    }
    match MIDI.get().create_port(client) {
        Ok(id) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *out_port = id };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIOutputPortCreate(
    client: MIDIClientRef,
    _port_name: *const c_void,
    out_port: *mut MIDIPortRef,
) -> OSStatus {
    if out_port.is_null() {
        return K_MIDI_INVALID_CLIENT;
    }
    match MIDI.get().create_port(client) {
        Ok(id) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *out_port = id };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIPortConnectSource(
    _port: MIDIPortRef,
    _source: MIDIEndpointRef,
    _conn_ref_con: *mut c_void,
) -> OSStatus {
    K_MIDI_OBJECT_NOT_FOUND
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDISend(
    _port: MIDIPortRef,
    _dest: MIDIEndpointRef,
    _pktlist: *const c_void,
) -> OSStatus {
    K_MIDI_OBJECT_NOT_FOUND
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDISendEventList(
    _port: MIDIPortRef,
    _dest: MIDIEndpointRef,
    _evtlist: *const c_void,
) -> OSStatus {
    K_MIDI_OBJECT_NOT_FOUND
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIObjectGetIntegerProperty(
    _obj: MIDIObjectRef,
    _property_id: *const c_void,
    out_value: *mut i32,
) -> OSStatus {
    if !out_value.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *out_value = 0 };
    }
    K_MIDI_UNKNOWN_PROPERTY
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIObjectGetStringProperty(
    _obj: MIDIObjectRef,
    _property_id: *const c_void,
    out_str: *mut *const c_void,
) -> OSStatus {
    if !out_str.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *out_str = core::ptr::null() };
    }
    K_MIDI_UNKNOWN_PROPERTY
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIPacketListInit(pktlist: *mut u8) -> *mut u8 {
    if pktlist.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: caller provides a writable `MIDIPacketList` buffer of at least 4 bytes.
    let buf = unsafe { core::slice::from_raw_parts_mut(pktlist, 4) };
    let _ = packet_list_init(buf);
    // SAFETY: first packet starts immediately after the 4-byte `numPackets` field.
    unsafe { pktlist.add(4) }
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIPacketListAdd(
    pktlist: *mut u8,
    list_size: usize,
    cur_packet: *mut u8,
    time: MIDITimeStamp,
    n_data: usize,
    data: *const u8,
) -> *mut u8 {
    if pktlist.is_null() || cur_packet.is_null() || list_size < 4 {
        return core::ptr::null_mut();
    }
    let offset = (cur_packet as usize).wrapping_sub(pktlist as usize);
    // SAFETY: caller provides writable `pktlist` of length `list_size`.
    let buf = unsafe { core::slice::from_raw_parts_mut(pktlist, list_size) };
    let slice = if n_data == 0 || data.is_null() {
        &[][..]
    } else {
        // SAFETY: caller provides `n_data` readable bytes.
        unsafe { core::slice::from_raw_parts(data, n_data) }
    };
    let Some(wrote) = packet_list_add(buf, offset, time, slice) else {
        return core::ptr::null_mut();
    };
    // SAFETY: `wrote` is inside `pktlist..pktlist+list_size`.
    unsafe { pktlist.add(wrote) }
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIEventListInit(evtlist: *mut u8, protocol: i32) -> *mut u8 {
    if evtlist.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: caller provides a writable `MIDIEventList` header of at least 8 bytes.
    let buf = unsafe { core::slice::from_raw_parts_mut(evtlist, 8) };
    let _ = event_list_init(buf, protocol);
    // SAFETY: first packet starts immediately after the 8-byte header.
    unsafe { evtlist.add(8) }
}

#[unsafe(no_mangle)]
pub extern "C" fn MIDIEventListAdd(
    evtlist: *mut u8,
    list_size: usize,
    cur_packet: *mut u8,
    time: MIDITimeStamp,
    word_count: usize,
    words: *const u32,
) -> *mut u8 {
    if evtlist.is_null() || cur_packet.is_null() || list_size < 8 {
        return core::ptr::null_mut();
    }
    let offset = (cur_packet as usize).wrapping_sub(evtlist as usize);
    // SAFETY: caller provides writable `evtlist` of length `list_size`.
    let buf = unsafe { core::slice::from_raw_parts_mut(evtlist, list_size) };
    let slice = if word_count == 0 || words.is_null() {
        &[][..]
    } else {
        // SAFETY: caller provides `word_count` readable `u32` UMP words.
        unsafe { core::slice::from_raw_parts(words, word_count) }
    };
    let Some(wrote) = event_list_add(buf, offset, time, slice) else {
        return core::ptr::null_mut();
    };
    // SAFETY: `wrote` is inside `evtlist..evtlist+list_size`.
    unsafe { evtlist.add(wrote) }
}
