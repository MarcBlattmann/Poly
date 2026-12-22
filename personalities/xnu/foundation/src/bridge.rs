//! Foundation's Objective-C class list (`__DATA,__objc_classlist`) and
//! CoreFoundation toll-free bridging registration.

use crate::objc_class::{ClassObj, Shared};
use crate::{bundle, collections, data, exception, file_manager, memory, number, runtime, string, sys};
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};

static BRIDGED: AtomicBool = AtomicBool::new(false);

/// Wire every CoreFoundation toll-free bridged type's `isa` to its Foundation
/// Objective-C class (immutable vs mutable) and install `NSString` methods onto
/// `__CFConstantStringClassReference`. Safe to call multiple times (idempotent).
pub fn install_bridges() {
    if BRIDGED.swap(true, Ordering::AcqRel) {
        return;
    }
    let pairs: &[(usize, *const ClassObj)] = &[
        (sys::CF_ID_STRING, string::class_ptr()),
        (sys::CF_ID_STRING | sys::CF_MUTABLE_BIT, string::mutable_class_ptr()),
        (sys::CF_ID_ARRAY, collections::array_class_ptr()),
        (sys::CF_ID_ARRAY | sys::CF_MUTABLE_BIT, collections::mutable_array_class_ptr()),
        (sys::CF_ID_DICTIONARY, collections::dict_class_ptr()),
        (sys::CF_ID_DICTIONARY | sys::CF_MUTABLE_BIT, collections::mutable_dict_class_ptr()),
        (sys::CF_ID_DATA, data::class_ptr()),
        (sys::CF_ID_DATA | sys::CF_MUTABLE_BIT, data::mutable_class_ptr()),
        (sys::CF_ID_SET, collections::set_class_ptr()),
        (sys::CF_ID_SET | sys::CF_MUTABLE_BIT, collections::mutable_set_class_ptr()),
        (sys::CF_ID_NUMBER, number::number_class_ptr()),
        (sys::CF_ID_BOOLEAN, number::number_class_ptr()),
        (sys::CF_ID_NULL, number::null_class_ptr()),
        (sys::CF_ID_DATE, number::date_class_ptr()),
        (sys::CF_ID_URL, number::url_class_ptr()),
    ];
    for &(id_flags, cls) in pairs {
        // SAFETY: `cls` is a static Objective-C `ClassObj` mapped by `libobjc`.
        unsafe { sys::_CFRuntimeBridgeClasses(id_flags, cls.cast::<c_void>()) };
    }
    string::bridge_constant_string();
    collections::bridge_constant_collections();
    install_nsobject_categories();
}

extern "C" fn nsobj_noop(_this: u64, _cmd: u64) {}
extern "C" fn nsobj_noop1(_this: u64, _cmd: u64, _a: u64) {}
extern "C" fn nsobj_noop2(_this: u64, _cmd: u64, _a: u64, _b: u64) {}
extern "C" fn nsobj_noop3(_this: u64, _cmd: u64, _a: u64, _b: u64, _c: u64) {}
extern "C" fn nsobj_noop4(_this: u64, _cmd: u64, _a: u64, _b: u64, _c: u64, _d: u64) {}
extern "C" fn nsobj_ret_nil(_this: u64, _cmd: u64, _a: u64) -> u64 {
    0
}
extern "C" fn nsobj_ret_yes(_this: u64, _cmd: u64, _a: u64) -> i8 {
    1
}
extern "C" fn nsobj_ret_self(this: u64, _cmd: u64) -> u64 {
    this
}
extern "C" fn nsobj_class_for_coder(this: u64, _cmd: u64) -> u64 {
    crate::objc_class::send0(this, crate::objc_class::sel(b"class\0"))
}

extern "C" fn nsobj_add_observer(
    this: u64,
    _cmd: u64,
    observer: u64,
    key_path: u64,
    options: u64,
    context: *mut c_void,
) {
    const NS_KVO_OPTION_NEW: u64 = 0x01;
    const NS_KVO_OPTION_INITIAL: u64 = 0x04;
    if this == 0 || observer == 0 || key_path == 0 || (options & NS_KVO_OPTION_INITIAL) == 0 {
        return;
    }
    let mut pairs: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::with_capacity(2);
    let kind_key = string::from_rust_str("kind");
    let kind_val = crate::objc_class::autorelease(number::number_with_i64_owned(1));
    pairs.push((kind_key, kind_val));
    if (options & NS_KVO_OPTION_NEW) != 0 {
        let new_key = string::from_rust_str("new");
        let val = crate::objc_class::send1(this, crate::objc_class::sel(b"valueForKeyPath:\0"), key_path);
        // SAFETY: `kCFNull` is an immortal singleton bridged to `NSNull`.
        let new_val = if val != 0 { val } else { unsafe { sys::kCFNull as u64 } };
        pairs.push((new_key, new_val));
    }
    let change = collections::dict_from_pairs(&pairs);
    let sel_obs = crate::objc_class::sel(b"observeValueForKeyPath:ofObject:change:context:\0");
    // SAFETY: `observeValueForKeyPath:ofObject:change:context:` takes (self, _cmd, keyPath, object, change, context).
    let f: unsafe extern "C" fn(u64, u64, u64, u64, u64, *mut c_void) =
        unsafe { core::mem::transmute(sys::objc_msgSend as *const ()) };
    // SAFETY: valid observer and KVO arguments.
    unsafe { f(observer, sel_obs, key_path, this, change, context) };
}

extern "C" fn nsobj_value_for_key(this: u64, _cmd: u64, key: u64) -> u64 {
    if this == 0 || key == 0 {
        return 0;
    }
    let name = string::to_rust_string(key);
    let mut z = name.into_bytes();
    z.push(0);
    // SAFETY: `z` is NUL-terminated.
    let s = unsafe { sys::sel_registerName(z.as_ptr().cast()) };
    if crate::objc_class::send1(this, crate::objc_class::sel(b"respondsToSelector:\0"), s) as i8 != 0 {
        crate::objc_class::send0(this, s)
    } else {
        0
    }
}

extern "C" fn nsobj_class_name(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    let cls = crate::objc_class::send0(this, crate::objc_class::sel(b"class\0"));
    if cls == 0 {
        return crate::string::from_rust_str("");
    }
    // SAFETY: `class_getName` returns a NUL-terminated static C string.
    let ptr = unsafe { sys::class_getName(cls) };
    if ptr.is_null() {
        return crate::string::from_rust_str("");
    }
    // SAFETY: `ptr` is a valid NUL-terminated UTF-8 class name.
    let name = unsafe { core::ffi::CStr::from_ptr(ptr) }.to_str().unwrap_or("");
    crate::string::from_rust_str(name)
}

extern "C" fn nsobj_perform_main(this: u64, _cmd: u64, sel_arg: u64, obj: u64, _wait: i8) {
    if this != 0 && sel_arg != 0 {
        let _ = crate::objc_class::send1(this, sel_arg, obj);
    }
}

extern "C" fn nsobj_perform_main_modes(this: u64, _cmd: u64, sel_arg: u64, obj: u64, _wait: i8, _modes: u64) {
    if this != 0 && sel_arg != 0 {
        let _ = crate::objc_class::send1(this, sel_arg, obj);
    }
}

extern "C" fn nsobj_perform_after_delay(this: u64, _cmd: u64, sel_arg: u64, obj: u64, _delay: f64) {
    if this != 0 && sel_arg != 0 {
        let _ = crate::objc_class::send1(this, sel_arg, obj);
    }
}

extern "C" fn nsobj_perform_after_delay_modes(this: u64, _cmd: u64, sel_arg: u64, obj: u64, _delay: f64, _modes: u64) {
    if this != 0 && sel_arg != 0 {
        let _ = crate::objc_class::send1(this, sel_arg, obj);
    }
}

/// Install Foundation's standard `NSObject` categories (KVO, KVC,
/// `NSDelayedPerforming`, `NSThreadPerformAdditions`, `NSCoderMethods`).
fn install_nsobject_categories() {
    let cls = (&raw const sys::OBJC_CLASS_NSOBJECT) as u64;
    let meta = (&raw const sys::OBJC_METACLASS_NSOBJECT) as u64;
    let inst_methods: &[(&[u8], &[u8], *const ())] = &[
        (b"addObserver:forKeyPath:options:context:\0", b"v48@0:8@16@24Q32^v40\0", nsobj_add_observer as *const ()),
        (b"removeObserver:forKeyPath:\0", b"v32@0:8@16@24\0", nsobj_noop2 as *const ()),
        (b"removeObserver:forKeyPath:context:\0", b"v40@0:8@16@24^v32\0", nsobj_noop3 as *const ()),
        (b"observeValueForKeyPath:ofObject:change:context:\0", b"v48@0:8@16@24@32^v40\0", nsobj_noop4 as *const ()),
        (b"willChangeValueForKey:\0", b"v24@0:8@16\0", nsobj_noop1 as *const ()),
        (b"didChangeValueForKey:\0", b"v24@0:8@16\0", nsobj_noop1 as *const ()),
        (b"valueForKey:\0", b"@24@0:8@16\0", nsobj_value_for_key as *const ()),
        (b"valueForKeyPath:\0", b"@24@0:8@16\0", nsobj_value_for_key as *const ()),
        (b"setValue:forKey:\0", b"v32@0:8@16@24\0", nsobj_noop2 as *const ()),
        (b"setValue:forKeyPath:\0", b"v32@0:8@16@24\0", nsobj_noop2 as *const ()),
        (b"valueForUndefinedKey:\0", b"@24@0:8@16\0", nsobj_ret_nil as *const ()),
        (b"setValue:forUndefinedKey:\0", b"v32@0:8@16@24\0", nsobj_noop2 as *const ()),
        (
            b"performSelectorOnMainThread:withObject:waitUntilDone:\0",
            b"v36@0:8:16@24c32\0",
            nsobj_perform_main as *const (),
        ),
        (
            b"performSelectorOnMainThread:withObject:waitUntilDone:modes:\0",
            b"v44@0:8:16@24c32@36\0",
            nsobj_perform_main_modes as *const (),
        ),
        (b"performSelector:withObject:afterDelay:\0", b"v40@0:8:16@24d32\0", nsobj_perform_after_delay as *const ()),
        (
            b"performSelector:withObject:afterDelay:inModes:\0",
            b"v48@0:8:16@24d32@40\0",
            nsobj_perform_after_delay_modes as *const (),
        ),
        (b"classForCoder\0", b"#16@0:8\0", nsobj_class_for_coder as *const ()),
        (b"classForKeyedArchiver\0", b"#16@0:8\0", nsobj_class_for_coder as *const ()),
        (b"className\0", b"@16@0:8\0", nsobj_class_name as *const ()),
        (b"description\0", b"@16@0:8\0", nsobj_class_name as *const ()),
        (b"debugDescription\0", b"@16@0:8\0", nsobj_class_name as *const ()),
        (b"awakeAfterUsingCoder:\0", b"@24@0:8@16\0", nsobj_ret_self as *const ()),
        (b"accessibilityAttributeNames\0", b"@16@0:8\0", nsobj_noop as *const ()),
    ];
    let cls_methods: &[(&[u8], &[u8], *const ())] = &[
        (b"className\0", b"@16@0:8\0", nsobj_class_name as *const ()),
        (b"description\0", b"@16@0:8\0", nsobj_class_name as *const ()),
        (b"debugDescription\0", b"@16@0:8\0", nsobj_class_name as *const ()),
        (b"automaticallyNotifiesObserversForKey:\0", b"c24@0:8@16\0", nsobj_ret_yes as *const ()),
        (b"keyPathsForValuesAffectingValueForKey:\0", b"@24@0:8@16\0", nsobj_ret_nil as *const ()),
        (b"cancelPreviousPerformRequestsWithTarget:\0", b"v24@0:8@16\0", nsobj_noop1 as *const ()),
        (
            b"cancelPreviousPerformRequestsWithTarget:selector:object:\0",
            b"v40@0:8@16:24@32\0",
            nsobj_noop3 as *const (),
        ),
    ];
    for &(name, types, imp) in inst_methods {
        // SAFETY: static NUL-terminated selector/type strings and valid `extern "C"` fn pointers.
        unsafe {
            let s = sys::sel_registerName(name.as_ptr().cast());
            let _ = sys::class_addMethod(cls, s, imp, types.as_ptr().cast());
        }
    }
    for &(name, types, imp) in cls_methods {
        // SAFETY: static NUL-terminated selector/type strings and valid `extern "C"` fn pointers.
        unsafe {
            let s = sys::sel_registerName(name.as_ptr().cast());
            let _ = sys::class_addMethod(meta, s, imp, types.as_ptr().cast());
        }
    }
}

/// Every Objective-C class defined by Foundation, listed in
/// `__DATA,__objc_classlist` so `libobjc` maps all of them at image load.
#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CLASS_LIST: Shared<[*const ClassObj; 26]> = Shared([
    &raw const string::CLASS.0,
    &raw const string::mutable::CLASS.0,
    &raw const data::CLASS.0,
    &raw const data::mutable::CLASS.0,
    &raw const collections::ARRAY_CLASS.0,
    &raw const collections::mutable_array::CLASS.0,
    &raw const collections::dict::CLASS.0,
    &raw const collections::mutable_dict::CLASS.0,
    &raw const collections::set::CLASS.0,
    &raw const collections::mutable_set::CLASS.0,
    &raw const number::value::CLASS.0,
    &raw const number::NUMBER_CLASS.0,
    &raw const number::null::CLASS.0,
    &raw const number::date::CLASS.0,
    &raw const number::url::CLASS.0,
    &raw const number::uuid::CLASS.0,
    &raw const memory::CLASS.0,
    &raw const exception::CLASS.0,
    &raw const bundle::CLASS.0,
    &raw const file_manager::error::CLASS.0,
    &raw const file_manager::CLASS.0,
    &raw const runtime::process_info::CLASS.0,
    &raw const runtime::notification::CLASS.0,
    &raw const runtime::notification_center::CLASS.0,
    &raw const runtime::operation_queue::CLASS.0,
    &raw const runtime::run_loop::CLASS.0,
]);

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CLASS_LIST_2: Shared<[*const ClassObj; 3]> = Shared([
    &raw const runtime::timer::CLASS.0,
    &raw const runtime::thread::CLASS.0,
    &raw const runtime::user_defaults::CLASS.0,
]);
