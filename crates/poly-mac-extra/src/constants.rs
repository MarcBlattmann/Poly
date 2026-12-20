//! Clean-room constants and public value definitions for Poly's extra macOS
//! frameworks (`AVFoundation`, `AVFAudio`, `CoreMIDI`, `Vision`,
//! `AuthenticationServices`, `ScreenCaptureKit`, `GameController`,
//! `MediaAccessibility`, `MediaPlayer`, `CoreBluetooth`, `CoreHaptics`,
//! `OpenDirectory`, `Accessibility`, `CoreLocation`).
//!
//! All values come from public Apple SDK documentation and header constants.

/// Defines a `&str` constant alongside its NUL-terminated byte slice (`*_Z`)
/// so Mach-O `CFString`/`NSString` exports are guaranteed NUL-terminated.
macro_rules! pub_cfstr {
    ($name:ident, $zname:ident, $val:literal) => {
        pub const $name: &str = $val;
        pub const $zname: &[u8] = concat!($val, "\0").as_bytes();
    };
}

// ----- AVFoundation (`AVCaptureDevice.h`, `AVCaptureSession.h`, `AVMediaFormat.h`, `AVVideoSettings.h`, `AVAnimation.h`) -----
pub_cfstr!(
    AV_CAPTURE_DEVICE_TYPE_BUILT_IN_WIDE_ANGLE_CAMERA,
    AV_CAPTURE_DEVICE_TYPE_BUILT_IN_WIDE_ANGLE_CAMERA_Z,
    "AVCaptureDeviceTypeBuiltInWideAngleCamera"
);
pub_cfstr!(
    AV_CAPTURE_DEVICE_TYPE_CONTINUITY_CAMERA,
    AV_CAPTURE_DEVICE_TYPE_CONTINUITY_CAMERA_Z,
    "AVCaptureDeviceTypeContinuityCamera"
);
pub_cfstr!(AV_CAPTURE_DEVICE_TYPE_EXTERNAL, AV_CAPTURE_DEVICE_TYPE_EXTERNAL_Z, "AVCaptureDeviceTypeExternal");
pub_cfstr!(
    AV_CAPTURE_DEVICE_TYPE_EXTERNAL_UNKNOWN,
    AV_CAPTURE_DEVICE_TYPE_EXTERNAL_UNKNOWN_Z,
    "AVCaptureDeviceTypeExternalUnknown"
);
pub_cfstr!(AV_CAPTURE_DEVICE_TYPE_MICROPHONE, AV_CAPTURE_DEVICE_TYPE_MICROPHONE_Z, "AVCaptureDeviceTypeMicrophone");
pub_cfstr!(
    AV_CAPTURE_DEVICE_WAS_CONNECTED_NOTIFICATION,
    AV_CAPTURE_DEVICE_WAS_CONNECTED_NOTIFICATION_Z,
    "AVCaptureDeviceWasConnectedNotification"
);
pub_cfstr!(
    AV_CAPTURE_DEVICE_WAS_DISCONNECTED_NOTIFICATION,
    AV_CAPTURE_DEVICE_WAS_DISCONNECTED_NOTIFICATION_Z,
    "AVCaptureDeviceWasDisconnectedNotification"
);
pub_cfstr!(AV_CAPTURE_SESSION_ERROR_KEY, AV_CAPTURE_SESSION_ERROR_KEY_Z, "AVCaptureSessionErrorKey");
pub_cfstr!(
    AV_CAPTURE_SESSION_RUNTIME_ERROR_NOTIFICATION,
    AV_CAPTURE_SESSION_RUNTIME_ERROR_NOTIFICATION_Z,
    "AVCaptureSessionRuntimeErrorNotification"
);
pub_cfstr!(AV_LAYER_VIDEO_GRAVITY_RESIZE, AV_LAYER_VIDEO_GRAVITY_RESIZE_Z, "AVLayerVideoGravityResize");
pub_cfstr!(AV_MEDIA_TYPE_AUDIO, AV_MEDIA_TYPE_AUDIO_Z, "soun");
pub_cfstr!(AV_MEDIA_TYPE_MUXED, AV_MEDIA_TYPE_MUXED_Z, "muxx");
pub_cfstr!(AV_MEDIA_TYPE_VIDEO, AV_MEDIA_TYPE_VIDEO_Z, "vide");
pub_cfstr!(AV_VIDEO_CODEC_KEY, AV_VIDEO_CODEC_KEY_Z, "AVVideoCodecKey");
pub_cfstr!(AV_VIDEO_CODEC_TYPE_JPEG, AV_VIDEO_CODEC_TYPE_JPEG_Z, "jpeg");
pub_cfstr!(AV_VIDEO_SCALING_MODE_KEY, AV_VIDEO_SCALING_MODE_KEY_Z, "AVVideoScalingModeKey");
pub_cfstr!(
    AV_VIDEO_SCALING_MODE_RESIZE_ASPECT_FILL,
    AV_VIDEO_SCALING_MODE_RESIZE_ASPECT_FILL_Z,
    "AVVideoScalingModeResizeAspectFill"
);

// ----- AVFAudio (`AVSpeechSynthesis.h`) -----
pub const AV_SPEECH_UTTERANCE_DEFAULT_SPEECH_RATE: f32 = 0.5;
pub const AV_SPEECH_UTTERANCE_MAXIMUM_SPEECH_RATE: f32 = 1.0;

// ----- CoreMIDI (`MIDIServices.h`) -----
pub_cfstr!(MIDI_PROP_DISPLAY_NAME, MIDI_PROP_DISPLAY_NAME_Z, "displayName");
pub_cfstr!(MIDI_PROP_DRIVER_VERSION, MIDI_PROP_DRIVER_VERSION_Z, "driverVersion");
pub_cfstr!(MIDI_PROP_MANUFACTURER, MIDI_PROP_MANUFACTURER_Z, "manufacturer");
pub_cfstr!(MIDI_PROP_UNIQUE_ID, MIDI_PROP_UNIQUE_ID_Z, "uniqueID");

// ----- Vision (`VNObservation.h` / `VNTypes.h`) -----
pub_cfstr!(VN_BARCODE_SYMBOLOGY_AZTEC, VN_BARCODE_SYMBOLOGY_AZTEC_Z, "VNBarcodeSymbologyAztec");
pub_cfstr!(VN_BARCODE_SYMBOLOGY_CODE128, VN_BARCODE_SYMBOLOGY_CODE128_Z, "VNBarcodeSymbologyCode128");
pub_cfstr!(VN_BARCODE_SYMBOLOGY_CODE39, VN_BARCODE_SYMBOLOGY_CODE39_Z, "VNBarcodeSymbologyCode39");
pub_cfstr!(
    VN_BARCODE_SYMBOLOGY_CODE39_CHECKSUM,
    VN_BARCODE_SYMBOLOGY_CODE39_CHECKSUM_Z,
    "VNBarcodeSymbologyCode39Checksum"
);
pub_cfstr!(
    VN_BARCODE_SYMBOLOGY_CODE39_FULL_ASCII,
    VN_BARCODE_SYMBOLOGY_CODE39_FULL_ASCII_Z,
    "VNBarcodeSymbologyCode39FullASCII"
);
pub_cfstr!(
    VN_BARCODE_SYMBOLOGY_CODE39_FULL_ASCII_CHECKSUM,
    VN_BARCODE_SYMBOLOGY_CODE39_FULL_ASCII_CHECKSUM_Z,
    "VNBarcodeSymbologyCode39FullASCIIChecksum"
);
pub_cfstr!(VN_BARCODE_SYMBOLOGY_CODE93, VN_BARCODE_SYMBOLOGY_CODE93_Z, "VNBarcodeSymbologyCode93");
pub_cfstr!(VN_BARCODE_SYMBOLOGY_CODE93I, VN_BARCODE_SYMBOLOGY_CODE93I_Z, "VNBarcodeSymbologyCode93i");
pub_cfstr!(VN_BARCODE_SYMBOLOGY_DATA_MATRIX, VN_BARCODE_SYMBOLOGY_DATA_MATRIX_Z, "VNBarcodeSymbologyDataMatrix");
pub_cfstr!(VN_BARCODE_SYMBOLOGY_EAN13, VN_BARCODE_SYMBOLOGY_EAN13_Z, "VNBarcodeSymbologyEAN13");
pub_cfstr!(VN_BARCODE_SYMBOLOGY_EAN8, VN_BARCODE_SYMBOLOGY_EAN8_Z, "VNBarcodeSymbologyEAN8");
pub_cfstr!(VN_BARCODE_SYMBOLOGY_I2OF5, VN_BARCODE_SYMBOLOGY_I2OF5_Z, "VNBarcodeSymbologyI2of5");
pub_cfstr!(
    VN_BARCODE_SYMBOLOGY_I2OF5_CHECKSUM,
    VN_BARCODE_SYMBOLOGY_I2OF5_CHECKSUM_Z,
    "VNBarcodeSymbologyI2of5Checksum"
);
pub_cfstr!(VN_BARCODE_SYMBOLOGY_ITF14, VN_BARCODE_SYMBOLOGY_ITF14_Z, "VNBarcodeSymbologyITF14");
pub_cfstr!(VN_BARCODE_SYMBOLOGY_PDF417, VN_BARCODE_SYMBOLOGY_PDF417_Z, "VNBarcodeSymbologyPDF417");
pub_cfstr!(VN_BARCODE_SYMBOLOGY_QR, VN_BARCODE_SYMBOLOGY_QR_Z, "VNBarcodeSymbologyQR");
pub_cfstr!(VN_BARCODE_SYMBOLOGY_UPCE, VN_BARCODE_SYMBOLOGY_UPCE_Z, "VNBarcodeSymbologyUPCE");

// ----- AuthenticationServices (`ASAuthorizationError.h`, `ASAuthorizationPublicKeyCredentialConstants.h`) -----
pub_cfstr!(
    AS_AUTHORIZATION_ERROR_DOMAIN,
    AS_AUTHORIZATION_ERROR_DOMAIN_Z,
    "com.apple.AuthenticationServices.AuthorizationError"
);
pub_cfstr!(AS_ATTESTATION_KIND_NONE, AS_ATTESTATION_KIND_NONE_Z, "none");
pub_cfstr!(AS_USER_VERIFICATION_DISCOURAGED, AS_USER_VERIFICATION_DISCOURAGED_Z, "discouraged");
pub_cfstr!(AS_USER_VERIFICATION_PREFERRED, AS_USER_VERIFICATION_PREFERRED_Z, "preferred");
pub_cfstr!(AS_USER_VERIFICATION_REQUIRED, AS_USER_VERIFICATION_REQUIRED_Z, "required");
pub_cfstr!(
    AS_WEB_AUTH_SESSION_ERROR_DOMAIN,
    AS_WEB_AUTH_SESSION_ERROR_DOMAIN_Z,
    "com.apple.AuthenticationServices.WebAuthenticationSession"
);

// ----- ScreenCaptureKit (`SCStream.h`) -----
pub_cfstr!(SC_FRAME_INFO_BOUNDING_RECT, SC_FRAME_INFO_BOUNDING_RECT_Z, "SCStreamUpdateFrameBoundingRect");
pub_cfstr!(SC_FRAME_INFO_CONTENT_RECT, SC_FRAME_INFO_CONTENT_RECT_Z, "SCStreamUpdateFrameContentRect");
pub_cfstr!(SC_FRAME_INFO_CONTENT_SCALE, SC_FRAME_INFO_CONTENT_SCALE_Z, "SCStreamUpdateFrameContentScale");
pub_cfstr!(SC_FRAME_INFO_DIRTY_RECTS, SC_FRAME_INFO_DIRTY_RECTS_Z, "SCStreamUpdateFrameDirtyRects");
pub_cfstr!(
    SC_FRAME_INFO_PRESENTER_OVERLAY_CONTENT_RECT,
    SC_FRAME_INFO_PRESENTER_OVERLAY_CONTENT_RECT_Z,
    "SCStreamUpdateFramePresenterOverlayContentRect"
);
pub_cfstr!(SC_FRAME_INFO_SCALE_FACTOR, SC_FRAME_INFO_SCALE_FACTOR_Z, "SCStreamUpdateFrameScaleFactor");
pub_cfstr!(SC_FRAME_INFO_STATUS, SC_FRAME_INFO_STATUS_Z, "SCStreamUpdateFrameStatus");

// ----- GameController (`GCController.h`, `GCDeviceHaptics.h`) -----
pub_cfstr!(
    GC_CONTROLLER_DID_CONNECT_NOTIFICATION,
    GC_CONTROLLER_DID_CONNECT_NOTIFICATION_Z,
    "GCControllerDidConnectNotification"
);
pub_cfstr!(
    GC_CONTROLLER_DID_DISCONNECT_NOTIFICATION,
    GC_CONTROLLER_DID_DISCONNECT_NOTIFICATION_Z,
    "GCControllerDidDisconnectNotification"
);
pub const GC_HAPTIC_DURATION_INFINITE: f32 = -1.0;
pub_cfstr!(GC_HAPTICS_LOCALITY_DEFAULT, GC_HAPTICS_LOCALITY_DEFAULT_Z, "Default");
pub_cfstr!(GC_HAPTICS_LOCALITY_LEFT_HANDLE, GC_HAPTICS_LOCALITY_LEFT_HANDLE_Z, "Left Handle");
pub_cfstr!(GC_HAPTICS_LOCALITY_LEFT_TRIGGER, GC_HAPTICS_LOCALITY_LEFT_TRIGGER_Z, "Left Trigger");
pub_cfstr!(GC_HAPTICS_LOCALITY_RIGHT_HANDLE, GC_HAPTICS_LOCALITY_RIGHT_HANDLE_Z, "Right Handle");
pub_cfstr!(GC_HAPTICS_LOCALITY_RIGHT_TRIGGER, GC_HAPTICS_LOCALITY_RIGHT_TRIGGER_Z, "Right Trigger");

// ----- MediaAccessibility (`MACaptionAppearance.h`) -----
pub_cfstr!(
    MA_CAPTION_SETTINGS_CHANGED_NOTIFICATION,
    MA_CAPTION_SETTINGS_CHANGED_NOTIFICATION_Z,
    "kMACaptionAppearanceSettingsChangedNotification"
);

// ----- MediaPlayer (`MPMediaItem.h`, `MPNowPlayingInfoCenter.h`) -----
pub_cfstr!(MP_MEDIA_ITEM_PROP_ALBUM_TITLE, MP_MEDIA_ITEM_PROP_ALBUM_TITLE_Z, "albumTitle");
pub_cfstr!(MP_MEDIA_ITEM_PROP_ARTIST, MP_MEDIA_ITEM_PROP_ARTIST_Z, "artist");
pub_cfstr!(MP_MEDIA_ITEM_PROP_ARTWORK, MP_MEDIA_ITEM_PROP_ARTWORK_Z, "artwork");
pub_cfstr!(MP_MEDIA_ITEM_PROP_PLAYBACK_DURATION, MP_MEDIA_ITEM_PROP_PLAYBACK_DURATION_Z, "playbackDuration");
pub_cfstr!(MP_MEDIA_ITEM_PROP_TITLE, MP_MEDIA_ITEM_PROP_TITLE_Z, "title");
pub_cfstr!(
    MP_NOW_PLAYING_PROP_CURRENT_PLAYBACK_DATE,
    MP_NOW_PLAYING_PROP_CURRENT_PLAYBACK_DATE_Z,
    "MPNowPlayingInfoPropertyCurrentPlaybackDate"
);
pub_cfstr!(
    MP_NOW_PLAYING_PROP_ELAPSED_PLAYBACK_TIME,
    MP_NOW_PLAYING_PROP_ELAPSED_PLAYBACK_TIME_Z,
    "MPNowPlayingInfoPropertyElapsedPlaybackTime"
);
pub_cfstr!(
    MP_NOW_PLAYING_PROP_PLAYBACK_RATE,
    MP_NOW_PLAYING_PROP_PLAYBACK_RATE_Z,
    "MPNowPlayingInfoPropertyPlaybackRate"
);

// ----- CoreBluetooth (`CBAdvertisementData.h`, `CBCentralManagerConstants.h`) -----
pub_cfstr!(CB_ADV_DATA_LOCAL_NAME_KEY, CB_ADV_DATA_LOCAL_NAME_KEY_Z, "kCBAdvDataLocalName");
pub_cfstr!(CB_ADV_DATA_MANUFACTURER_DATA_KEY, CB_ADV_DATA_MANUFACTURER_DATA_KEY_Z, "kCBAdvDataManufacturerData");
pub_cfstr!(
    CB_ADV_DATA_OVERFLOW_SERVICE_UUIDS_KEY,
    CB_ADV_DATA_OVERFLOW_SERVICE_UUIDS_KEY_Z,
    "kCBAdvDataOverflowServiceUUIDs"
);
pub_cfstr!(CB_ADV_DATA_SERVICE_DATA_KEY, CB_ADV_DATA_SERVICE_DATA_KEY_Z, "kCBAdvDataServiceData");
pub_cfstr!(CB_ADV_DATA_SERVICE_UUIDS_KEY, CB_ADV_DATA_SERVICE_UUIDS_KEY_Z, "kCBAdvDataServiceUUIDs");
pub_cfstr!(CB_ADV_DATA_TX_POWER_LEVEL_KEY, CB_ADV_DATA_TX_POWER_LEVEL_KEY_Z, "kCBAdvDataTxPowerLevel");
pub_cfstr!(CB_SCAN_OPTION_ALLOW_DUPLICATES_KEY, CB_SCAN_OPTION_ALLOW_DUPLICATES_KEY_Z, "kCBScanOptionAllowDuplicates");

// ----- CoreHaptics (`CHHapticParameter.h`, `CHHapticEvent.h`) -----
pub_cfstr!(CH_DYNAMIC_PARAM_INTENSITY_CONTROL, CH_DYNAMIC_PARAM_INTENSITY_CONTROL_Z, "HapticIntensityControl");
pub_cfstr!(CH_DYNAMIC_PARAM_SHARPNESS_CONTROL, CH_DYNAMIC_PARAM_SHARPNESS_CONTROL_Z, "HapticSharpnessControl");
pub_cfstr!(CH_EVENT_PARAM_INTENSITY, CH_EVENT_PARAM_INTENSITY_Z, "HapticIntensity");
pub_cfstr!(CH_EVENT_PARAM_SHARPNESS, CH_EVENT_PARAM_SHARPNESS_Z, "HapticSharpness");
pub_cfstr!(CH_EVENT_TYPE_HAPTIC_CONTINUOUS, CH_EVENT_TYPE_HAPTIC_CONTINUOUS_Z, "HapticContinuous");

// ----- OpenDirectory (`CFOpenDirectoryConstants.h`) -----
pub_cfstr!(OD_ATTR_ALL_ATTRIBUTES, OD_ATTR_ALL_ATTRIBUTES_Z, "dsAttributesAll");
pub_cfstr!(
    OD_ATTR_ALT_SECURITY_IDENTITIES,
    OD_ATTR_ALT_SECURITY_IDENTITIES_Z,
    "dsAttrTypeStandard:AltSecurityIdentities"
);
pub_cfstr!(OD_ATTR_META_RECORD_NAME, OD_ATTR_META_RECORD_NAME_Z, "dsAttrTypeStandard:MetaRecordName");
pub_cfstr!(OD_ATTR_RECORD_NAME, OD_ATTR_RECORD_NAME_Z, "dsAttrTypeStandard:RecordName");
pub_cfstr!(OD_RECORD_TYPE_USERS, OD_RECORD_TYPE_USERS_Z, "dsRecTypeStandard:Users");

// ----- Accessibility (`AXSettings.h`) -----
pub_cfstr!(
    AX_PREFERS_NON_BLINKING_CURSOR_NOTIFICATION,
    AX_PREFERS_NON_BLINKING_CURSOR_NOTIFICATION_Z,
    "AXPrefersNonBlinkingTextInsertionIndicatorDidChangeNotification"
);

// ----- CoreLocation (`CLLocation.h`) -----
pub const CL_LOCATION_ACCURACY_BEST: f64 = -1.0;
pub const CL_LOCATION_ACCURACY_HUNDRED_METERS: f64 = 100.0;
