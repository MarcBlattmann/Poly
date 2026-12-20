//! `Metadata.framework` (`MDItem`) C API shims backed by `poly_coreservices::metadata`.

use alloc::boxed::Box;
use poly_coreservices::metadata::{MdItem, MdValue};

use crate::cf::{self, CfObjHeader, Ref};

#[repr(C)]
struct MdItemObj {
    header: CfObjHeader,
    inner: MdItem,
}

/// Creates an `MDItemRef` for `path`.
#[unsafe(no_mangle)]
pub extern "C" fn MDItemCreate(_allocator: Ref, path: Ref) -> Ref {
    let Some(path_str) = cf::read_string(path) else {
        return core::ptr::null();
    };
    let obj = Box::new(MdItemObj {
        header: CfObjHeader::new(&cf::MD_ITEM_CLASS, cf::id::MD_ITEM),
        inner: MdItem::new(path_str),
    });
    Box::into_raw(obj) as Ref
}

/// # Safety
/// `item` must be null or a valid `MDItemRef` created by `MDItemCreate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn MDItemSetAttribute(item: Ref, name: Ref, value: Ref) -> u8 {
    if item.is_null() || name.is_null() {
        return 0;
    }
    let Some(attr_name) = cf::read_string(name) else {
        return 0;
    };
    let md_val = if value.is_null() {
        MdValue::String(alloc::string::String::new())
    } else if let Some(s) = cf::read_string(value) {
        MdValue::String(s)
    } else {
        MdValue::Bool(true)
    };
    // SAFETY: `item` points to a valid `MdItemObj` per the contract.
    unsafe { (*(item as *mut MdItemObj)).inner.set_attribute(attr_name, md_val) };
    1
}
