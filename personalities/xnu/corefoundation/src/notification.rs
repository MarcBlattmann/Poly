//! CFNotificationCenter (`<CoreFoundation/CFNotificationCenter.h>`):
//! local, distributed, and Darwin notification centers with in-process
//! observer registration, filtering, and delivery.

use crate::base::{self, Boolean, CFIndex, Header, Ref, id};
use crate::string;
use alloc::vec::Vec;
use core::ffi::c_void;

pub type NotificationCallBack = Option<unsafe extern "C" fn(Ref, *mut c_void, Ref, *const c_void, Ref)>;

#[derive(Clone, Copy)]
struct Entry {
    observer: *const c_void,
    callout: NotificationCallBack,
    name: Ref,
    object: *const c_void,
}

#[repr(C)]
pub struct NotificationCenter {
    h: Header,
    entries: Vec<Entry>,
}

static LOCAL: crate::Global<Ref> = crate::Global::new(core::ptr::null());
static DISTRIBUTED: crate::Global<Ref> = crate::Global::new(core::ptr::null());
static DARWIN: crate::Global<Ref> = crate::Global::new(core::ptr::null());

fn get_or_init(slot: &crate::Global<Ref>) -> Ref {
    // SAFETY: v0 is single-threaded.
    let p = unsafe { slot.get() };
    if p.is_null() {
        let nc = base::make(core::ptr::null(), id::NOTIFICATION_CENTER, false, |mut h| {
            h.info |= base::IMMORTAL;
            NotificationCenter { h, entries: Vec::new() }
        });
        *p = nc as Ref;
    }
    *p
}

fn get_mut<'a>(cf: Ref) -> &'a mut NotificationCenter {
    if base::type_of(cf) != id::NOTIFICATION_CENTER {
        base::crash("not a CFNotificationCenter");
    }
    // SAFETY: verified type id is `NOTIFICATION_CENTER`; v0 is single-threaded.
    unsafe { &mut *(cf as *mut NotificationCenter) }
}

#[unsafe(no_mangle)]
pub extern "C" fn CFNotificationCenterGetTypeID() -> usize {
    id::NOTIFICATION_CENTER
}

#[unsafe(no_mangle)]
pub extern "C" fn CFNotificationCenterGetLocalCenter() -> Ref {
    get_or_init(&LOCAL)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFNotificationCenterGetDistributedCenter() -> Ref {
    get_or_init(&DISTRIBUTED)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFNotificationCenterGetDarwinNotifyCenter() -> Ref {
    get_or_init(&DARWIN)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFNotificationCenterAddObserver(
    center: Ref,
    observer: *const c_void,
    callout: NotificationCallBack,
    name: Ref,
    object: *const c_void,
    _suspension_behavior: CFIndex,
) {
    let nc = get_mut(center);
    let name_copy =
        if name.is_null() { core::ptr::null() } else { string::CFStringCreateCopy(core::ptr::null(), name) };
    nc.entries.push(Entry { observer, callout, name: name_copy, object });
}

#[unsafe(no_mangle)]
pub extern "C" fn CFNotificationCenterRemoveObserver(
    center: Ref,
    observer: *const c_void,
    name: Ref,
    object: *const c_void,
) {
    let nc = get_mut(center);
    let mut i = 0;
    while i < nc.entries.len() {
        let e = nc.entries[i];
        let obs_match = e.observer == observer;
        let name_match = name.is_null() || (!e.name.is_null() && base::equal(e.name, name));
        let obj_match = object.is_null() || e.object == object;
        if obs_match && name_match && obj_match {
            let removed = nc.entries.remove(i);
            base::release_opt(removed.name);
        } else {
            i += 1;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CFNotificationCenterRemoveEveryObserver(center: Ref, observer: *const c_void) {
    CFNotificationCenterRemoveObserver(center, observer, core::ptr::null(), core::ptr::null());
}

#[unsafe(no_mangle)]
pub extern "C" fn CFNotificationCenterPostNotificationWithOptions(
    center: Ref,
    name: Ref,
    object: *const c_void,
    user_info: Ref,
    _options: u64,
) {
    let matches: Vec<Entry> = {
        let nc = get_mut(center);
        nc.entries
            .iter()
            .copied()
            .filter(|e| {
                let name_ok = e.name.is_null() || (!name.is_null() && base::equal(e.name, name));
                let obj_ok = e.object.is_null() || e.object == object;
                name_ok && obj_ok
            })
            .collect()
    };
    for e in matches {
        if let Some(f) = e.callout {
            // SAFETY: user-registered notification observer callback.
            unsafe { f(center, e.observer as *mut c_void, name, object, user_info) };
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CFNotificationCenterPostNotification(
    center: Ref,
    name: Ref,
    object: *const c_void,
    user_info: Ref,
    _deliver_immediately: Boolean,
) {
    CFNotificationCenterPostNotificationWithOptions(center, name, object, user_info, 0);
}
