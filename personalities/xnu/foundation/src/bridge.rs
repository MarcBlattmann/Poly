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
