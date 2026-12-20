//! Thin shim for `AVFAudio.framework` (5 Chrome x86_64 imports).

use crate::objc::{List, ret_nil, ret_self};
use crate::{Shared, define_objc_class, objc_method};
use poly_mac_extra::constants::{
    AV_SPEECH_UTTERANCE_DEFAULT_SPEECH_RATE, AV_SPEECH_UTTERANCE_MAXIMUM_SPEECH_RATE,
};

#[unsafe(no_mangle)]
pub static AVSpeechUtteranceDefaultSpeechRate: f32 = AV_SPEECH_UTTERANCE_DEFAULT_SPEECH_RATE;
#[unsafe(no_mangle)]
pub static AVSpeechUtteranceMaximumSpeechRate: f32 = AV_SPEECH_UTTERANCE_MAXIMUM_SPEECH_RATE;

static VOICE_CLS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        objc_method!("speechVoices", "@16@0:8", ret_nil),
        objc_method!("currentLanguageCode", "@16@0:8", ret_nil),
    ],
});

static INIT_ONLY: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [objc_method!("init", "@16@0:8", ret_self)] });

define_objc_class!(
    "AVSpeechSynthesisVoice",
    OBJC_CLASS_AVSPEECHSYNTHESISVOICE,
    META_AVSPEECHSYNTHESISVOICE,
    RO_AVSPEECHSYNTHESISVOICE,
    MRO_AVSPEECHSYNTHESISVOICE,
    core::ptr::null(),
    (&raw const VOICE_CLS_METHODS.0).cast()
);
define_objc_class!(
    "AVSpeechSynthesizer",
    OBJC_CLASS_AVSPEECHSYNTHESIZER,
    META_AVSPEECHSYNTHESIZER,
    RO_AVSPEECHSYNTHESIZER,
    MRO_AVSPEECHSYNTHESIZER,
    (&raw const INIT_ONLY.0).cast(),
    core::ptr::null()
);
define_objc_class!(
    "AVSpeechUtterance",
    OBJC_CLASS_AVSPEECHUTTERANCE,
    META_AVSPEECHUTTERANCE,
    RO_AVSPEECHUTTERANCE,
    MRO_AVSPEECHUTTERANCE,
    (&raw const INIT_ONLY.0).cast(),
    core::ptr::null()
);
