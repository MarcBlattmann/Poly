//! Thin shim for `AVFoundation.framework` (27 Chrome x86_64 imports).
//!
//! Exposes 0 cameras/microphones cleanly via empty `CFArray` responses.

use crate::cf::empty_array;
use crate::objc::{List, ret_nil, ret_nil_1, ret_nil_3, ret_noop, ret_self};
use crate::{Shared, cfstr_export, define_objc_class, objc_method};
use poly_mac_extra::constants::*;

cfstr_export!(
    AVCaptureDeviceTypeBuiltInWideAngleCamera,
    DATA_DEV_BUILTIN_WIDE,
    AV_CAPTURE_DEVICE_TYPE_BUILT_IN_WIDE_ANGLE_CAMERA_Z
);
cfstr_export!(
    AVCaptureDeviceTypeContinuityCamera,
    DATA_DEV_CONTINUITY,
    AV_CAPTURE_DEVICE_TYPE_CONTINUITY_CAMERA_Z
);
cfstr_export!(AVCaptureDeviceTypeExternal, DATA_DEV_EXTERNAL, AV_CAPTURE_DEVICE_TYPE_EXTERNAL_Z);
cfstr_export!(
    AVCaptureDeviceTypeExternalUnknown,
    DATA_DEV_EXTERNAL_UNKNOWN,
    AV_CAPTURE_DEVICE_TYPE_EXTERNAL_UNKNOWN_Z
);
cfstr_export!(
    AVCaptureDeviceTypeMicrophone,
    DATA_DEV_MICROPHONE,
    AV_CAPTURE_DEVICE_TYPE_MICROPHONE_Z
);
cfstr_export!(
    AVCaptureDeviceWasConnectedNotification,
    DATA_DEV_CONNECTED,
    AV_CAPTURE_DEVICE_WAS_CONNECTED_NOTIFICATION_Z
);
cfstr_export!(
    AVCaptureDeviceWasDisconnectedNotification,
    DATA_DEV_DISCONNECTED,
    AV_CAPTURE_DEVICE_WAS_DISCONNECTED_NOTIFICATION_Z
);
cfstr_export!(AVCaptureSessionErrorKey, DATA_SESSION_ERR, AV_CAPTURE_SESSION_ERROR_KEY_Z);
cfstr_export!(
    AVCaptureSessionRuntimeErrorNotification,
    DATA_SESSION_RUNTIME_ERR,
    AV_CAPTURE_SESSION_RUNTIME_ERROR_NOTIFICATION_Z
);
cfstr_export!(AVLayerVideoGravityResize, DATA_GRAVITY_RESIZE, AV_LAYER_VIDEO_GRAVITY_RESIZE_Z);
cfstr_export!(AVMediaTypeAudio, DATA_MEDIA_AUDIO, AV_MEDIA_TYPE_AUDIO_Z);
cfstr_export!(AVMediaTypeMuxed, DATA_MEDIA_MUXED, AV_MEDIA_TYPE_MUXED_Z);
cfstr_export!(AVMediaTypeVideo, DATA_MEDIA_VIDEO, AV_MEDIA_TYPE_VIDEO_Z);
cfstr_export!(AVVideoCodecKey, DATA_VIDEO_CODEC_KEY, AV_VIDEO_CODEC_KEY_Z);
cfstr_export!(AVVideoCodecTypeJPEG, DATA_VIDEO_CODEC_JPEG, AV_VIDEO_CODEC_TYPE_JPEG_Z);
cfstr_export!(AVVideoScalingModeKey, DATA_SCALING_KEY, AV_VIDEO_SCALING_MODE_KEY_Z);
cfstr_export!(
    AVVideoScalingModeResizeAspectFill,
    DATA_SCALING_FILL,
    AV_VIDEO_SCALING_MODE_RESIZE_ASPECT_FILL_Z
);

extern "C" fn ret_empty_array(_this: u64, _cmd: u64) -> u64 {
    empty_array() as u64
}

extern "C" fn ret_empty_array_1(_this: u64, _cmd: u64, _arg: u64) -> u64 {
    empty_array() as u64
}

extern "C" fn ret_false_1(_this: u64, _cmd: u64, _arg: u64) -> u8 {
    0
}

extern "C" fn ret_zero_1(_this: u64, _cmd: u64, _arg: u64) -> isize {
    0
}

static CAPTURE_DEV_CLS_METHODS: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        objc_method!("devices", "@16@0:8", ret_empty_array),
        objc_method!("devicesWithMediaType:", "@24@0:8@16", ret_empty_array_1),
        objc_method!("defaultDeviceWithMediaType:", "@24@0:8@16", ret_nil_1),
        objc_method!("authorizationStatusForMediaType:", "q24@0:8@16", ret_zero_1),
    ],
});

static DISCOVERY_CLS_METHODS: Shared<List<1>> = Shared(List {
    entsize: 24,
    count: 1,
    entries: [objc_method!(
        "discoverySessionWithDeviceTypes:mediaType:position:",
        "@40@0:8@16@24q32",
        ret_nil_3
    )],
});

static DISCOVERY_INST_METHODS: Shared<List<1>> = Shared(List {
    entsize: 24,
    count: 1,
    entries: [objc_method!("devices", "@16@0:8", ret_empty_array)],
});

static SESSION_INST_METHODS: Shared<List<7>> = Shared(List {
    entsize: 24,
    count: 7,
    entries: [
        objc_method!("init", "@16@0:8", ret_self),
        objc_method!("inputs", "@16@0:8", ret_empty_array),
        objc_method!("outputs", "@16@0:8", ret_empty_array),
        objc_method!("canAddInput:", "B24@0:8@16", ret_false_1),
        objc_method!("canAddOutput:", "B24@0:8@16", ret_false_1),
        objc_method!("startRunning", "v16@0:8", ret_noop),
        objc_method!("stopRunning", "v16@0:8", ret_noop),
    ],
});

static INIT_ONLY: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [objc_method!("init", "@16@0:8", ret_self)] });

static NIL_METHODS: Shared<List<1>> = Shared(List {
    entsize: 24,
    count: 1,
    entries: [objc_method!("layer", "@16@0:8", ret_nil)],
});

define_objc_class!(
    "AVCaptureDevice",
    OBJC_CLASS_AVCAPTUREDEVICE,
    META_AVCAPTUREDEVICE,
    RO_AVCAPTUREDEVICE,
    MRO_AVCAPTUREDEVICE,
    core::ptr::null(),
    (&raw const CAPTURE_DEV_CLS_METHODS.0).cast()
);
define_objc_class!(
    "AVCaptureDeviceDiscoverySession",
    OBJC_CLASS_AVCAPTUREDEVICEDISCOVERYSESSION,
    META_AVCAPTUREDEVICEDISCOVERYSESSION,
    RO_AVCAPTUREDEVICEDISCOVERYSESSION,
    MRO_AVCAPTUREDEVICEDISCOVERYSESSION,
    (&raw const DISCOVERY_INST_METHODS.0).cast(),
    (&raw const DISCOVERY_CLS_METHODS.0).cast()
);
define_objc_class!(
    "AVCaptureDeviceInput",
    OBJC_CLASS_AVCAPTUREDEVICEINPUT,
    META_AVCAPTUREDEVICEINPUT,
    RO_AVCAPTUREDEVICEINPUT,
    MRO_AVCAPTUREDEVICEINPUT,
    (&raw const INIT_ONLY.0).cast(),
    core::ptr::null()
);
define_objc_class!(
    "AVCapturePhotoOutput",
    OBJC_CLASS_AVCAPTUREPHOTOOUTPUT,
    META_AVCAPTUREPHOTOOUTPUT,
    RO_AVCAPTUREPHOTOOUTPUT,
    MRO_AVCAPTUREPHOTOOUTPUT,
    (&raw const INIT_ONLY.0).cast(),
    core::ptr::null()
);
define_objc_class!(
    "AVCapturePhotoSettings",
    OBJC_CLASS_AVCAPTUREPHOTOSETTINGS,
    META_AVCAPTUREPHOTOSETTINGS,
    RO_AVCAPTUREPHOTOSETTINGS,
    MRO_AVCAPTUREPHOTOSETTINGS,
    (&raw const INIT_ONLY.0).cast(),
    core::ptr::null()
);
define_objc_class!(
    "AVCaptureSession",
    OBJC_CLASS_AVCAPTURESESSION,
    META_AVCAPTURESESSION,
    RO_AVCAPTURESESSION,
    MRO_AVCAPTURESESSION,
    (&raw const SESSION_INST_METHODS.0).cast(),
    core::ptr::null()
);
define_objc_class!(
    "AVCaptureVideoDataOutput",
    OBJC_CLASS_AVCAPTUREVIDEODATAOUTPUT,
    META_AVCAPTUREVIDEODATAOUTPUT,
    RO_AVCAPTUREVIDEODATAOUTPUT,
    MRO_AVCAPTUREVIDEODATAOUTPUT,
    (&raw const INIT_ONLY.0).cast(),
    core::ptr::null()
);
define_objc_class!(
    "AVSampleBufferAudioRenderer",
    OBJC_CLASS_AVSAMPLEBUFFERAUDIORENDERER,
    META_AVSAMPLEBUFFERAUDIORENDERER,
    RO_AVSAMPLEBUFFERAUDIORENDERER,
    MRO_AVSAMPLEBUFFERAUDIORENDERER,
    (&raw const INIT_ONLY.0).cast(),
    core::ptr::null()
);
define_objc_class!(
    "AVSampleBufferDisplayLayer",
    OBJC_CLASS_AVSAMPLEBUFFERDISPLAYLAYER,
    META_AVSAMPLEBUFFERDISPLAYLAYER,
    RO_AVSAMPLEBUFFERDISPLAYLAYER,
    MRO_AVSAMPLEBUFFERDISPLAYLAYER,
    (&raw const INIT_ONLY.0).cast(),
    (&raw const NIL_METHODS.0).cast()
);
define_objc_class!(
    "AVSampleBufferRenderSynchronizer",
    OBJC_CLASS_AVSAMPLEBUFFERRENDERSYNCHRONIZER,
    META_AVSAMPLEBUFFERRENDERSYNCHRONIZER,
    RO_AVSAMPLEBUFFERRENDERSYNCHRONIZER,
    MRO_AVSAMPLEBUFFERRENDERSYNCHRONIZER,
    (&raw const INIT_ONLY.0).cast(),
    core::ptr::null()
);
