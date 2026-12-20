//! Clean-room host-testable state, constants, and helpers for Poly's extra
//! macOS frameworks and `libcups.2.dylib`.
//!
//! Covers the 18 medium-sized libraries imported by Chrome for macOS x86_64:
//! `AVFoundation`, `AVFAudio`, `libcups.2`, `CoreMIDI`, `Vision`,
//! `AuthenticationServices`, `ScreenCaptureKit`, `GameController`,
//! `MediaAccessibility`, `MediaPlayer`, `CoreBluetooth`, `CoreML`,
//! `CoreHaptics`, `ForceFeedback`, `IOBluetooth`, `OpenDirectory`,
//! `Accessibility`, and `CoreLocation`.

#![no_std]

extern crate alloc;

pub mod constants;
pub mod cups;
pub mod midi;
pub mod misc;

#[cfg(test)]
mod tests {
    use super::constants;
    use super::cups::{
        CupsState, DEFAULT_IPP_PORT, IPP_STATUS_ERROR_SERVICE_UNAVAILABLE, IPP_STATUS_OK, IPP_TAG_BOOLEAN,
        IPP_TAG_CHARSET, IPP_TAG_INTEGER, IPP_TAG_KEYWORD, IPP_TAG_OPERATION, IPP_TAG_PRINTER, IppMessage, IppValue,
        find_pwg_media,
    };
    use super::midi::{
        K_MIDI_INVALID_CLIENT, MidiState, NO_ERR, event_list_add, event_list_init, packet_list_add, packet_list_init,
    };
    use super::misc::{
        CAPTION_DEFAULTS, FF_OK, FFERR_GENERIC, FFERR_NOINTERFACE, MA_TEXT_EDGE_STYLE_UNDEFINED,
        is_force_feedback_device,
    };
    use alloc::vec;

    #[test]
    fn cups_state_defaults_and_error_strings() {
        let mut state = CupsState::new();
        assert_eq!(state.last_error, IPP_STATUS_OK);
        assert_eq!(state.last_error_cstr(), b"successful-ok\0");
        assert_eq!(DEFAULT_IPP_PORT, 631);
        state.set_unavailable();
        assert_eq!(state.last_error, IPP_STATUS_ERROR_SERVICE_UNAVAILABLE);
        assert_eq!(state.last_error_cstr(), b"server-error-service-unavailable\0");
        state.set_ok();
        assert_eq!(state.last_error, IPP_STATUS_OK);
    }

    #[test]
    fn ipp_message_roundtrip_attributes() {
        let mut msg = IppMessage::new_request(0x0002); // Print-Job
        assert_eq!(msg.status_code(), 0x0002);
        assert!(msg.set_version(2, 0));
        assert!(!msg.set_version(9, 0));
        assert_eq!(msg.attributes.len(), 2);

        let b_idx = msg.add_boolean(IPP_TAG_OPERATION, b"ipp-attribute-fidelity", true);
        let i_idx = msg.add_integer(IPP_TAG_PRINTER, IPP_TAG_INTEGER, b"copies", 3);
        let r_idx = msg.add_range(IPP_TAG_PRINTER, b"page-ranges", 1, 5);
        let s_idx = msg.add_strings(
            IPP_TAG_PRINTER,
            IPP_TAG_KEYWORD,
            b"media-supported",
            &[b"na_letter_8.5x11in", b"iso_a4_210x297mm"],
        );
        let c_idx = msg.add_collection(IPP_TAG_PRINTER, b"media-col", 0x1234);

        assert_eq!(msg.attributes[b_idx].get_integer(0), 1);
        assert_eq!(msg.attributes[i_idx].get_integer(0), 3);
        assert_eq!(msg.attributes[r_idx].get_range(0).map(|r| (r.lower, r.upper)), Some((1, 5)));
        assert_eq!(msg.attributes[s_idx].count(), 2);
        assert_eq!(msg.attributes[s_idx].get_string(1), Some(&b"iso_a4_210x297mm\0"[..]));
        assert_eq!(msg.attributes[c_idx].get_collection(0), 0x1234);

        assert!(msg.find_attribute(b"attributes-charset", IPP_TAG_CHARSET).is_some());
        assert_eq!(msg.first_attribute(), Some(0));
        assert_eq!(msg.next_attribute(), Some(1));
        assert!(msg.validate_attributes());

        let copied = msg.attributes[i_idx].clone();
        let copy_idx = msg.copy_attribute(&copied);
        assert_eq!(msg.attributes[copy_idx].values, vec![IppValue::Integer(3)]);
        assert!(msg.delete_attribute(copy_idx));
        assert!(!msg.delete_attribute(999));
        assert_eq!(msg.attributes[b_idx].value_tag, IPP_TAG_BOOLEAN);
    }

    #[test]
    fn pwg_media_lookup() {
        let letter = find_pwg_media(21590, 27940).expect("letter");
        assert_eq!(letter.pwg, b"na_letter_8.5x11in\0");
        let a4 = find_pwg_media(21000, 29700).expect("a4");
        assert_eq!(a4.ppd, b"A4\0");
        assert!(find_pwg_media(0, 0).is_none());
        assert!(find_pwg_media(1234, 5678).is_none());
    }

    #[test]
    fn midi_state_and_lists() {
        let mut midi = MidiState::new();
        assert_eq!(midi.device_count(), 0);
        assert_eq!(midi.source_count(), 0);
        assert_eq!(midi.destination_count(), 0);

        let client = midi.create_client();
        let port = midi.create_port(client).expect("port");
        assert!(midi.has_port(port));
        assert_eq!(midi.dispose_client(client), NO_ERR);
        assert_eq!(midi.dispose_client(client), K_MIDI_INVALID_CLIENT);
        assert!(midi.create_port(client).is_err());

        let mut pbuf = [0u8; 64];
        let off = packet_list_init(&mut pbuf).expect("init");
        let wrote = packet_list_add(&mut pbuf, off, 42, &[0x90, 60, 100]).expect("add");
        assert_eq!(wrote, 4);
        assert_eq!(u32::from_le_bytes([pbuf[0], pbuf[1], pbuf[2], pbuf[3]]), 1);
        assert_eq!(u64::from_le_bytes(pbuf[4..12].try_into().unwrap()), 42);
        assert_eq!(u16::from_le_bytes(pbuf[12..14].try_into().unwrap()), 3);
        assert_eq!(&pbuf[14..17], &[0x90, 60, 100]);

        let mut ebuf = [0u8; 64];
        let eoff = event_list_init(&mut ebuf, 1).expect("event init");
        let ewrote = event_list_add(&mut ebuf, eoff, 99, &[0x2090_3c64]).expect("event add");
        assert_eq!(ewrote, 8);
        assert_eq!(i32::from_le_bytes(ebuf[0..4].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(ebuf[4..8].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(ebuf[20..24].try_into().unwrap()), 0x2090_3c64);
    }

    #[test]
    fn misc_and_constants_sanity() {
        assert_eq!(CAPTION_DEFAULTS.foreground_opacity, 1.0);
        assert_eq!(CAPTION_DEFAULTS.background_opacity, 0.0);
        assert_eq!(CAPTION_DEFAULTS.text_edge_style, MA_TEXT_EDGE_STYLE_UNDEFINED);
        assert!(!is_force_feedback_device(1));
        assert_eq!(FF_OK, 0);
        assert_ne!(FFERR_GENERIC, FFERR_NOINTERFACE);

        assert_eq!(constants::AV_MEDIA_TYPE_VIDEO, "vide");
        assert_eq!(constants::AV_MEDIA_TYPE_AUDIO, "soun");
        assert_eq!(constants::AV_SPEECH_UTTERANCE_DEFAULT_SPEECH_RATE, 0.5);
        assert_eq!(constants::GC_HAPTIC_DURATION_INFINITE, -1.0);
        assert_eq!(constants::CL_LOCATION_ACCURACY_BEST, -1.0);
        assert_eq!(constants::CL_LOCATION_ACCURACY_HUNDRED_METERS, 100.0);
        assert!(!constants::VN_BARCODE_SYMBOLOGY_QR.is_empty());
        assert!(!constants::AS_AUTHORIZATION_ERROR_DOMAIN.is_empty());
        assert!(!constants::OD_RECORD_TYPE_USERS.is_empty());
    }
}
