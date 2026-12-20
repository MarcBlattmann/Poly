//! CFUUID (`<CoreFoundation/CFUUID.h>`). Formatting/parsing/v4 bytes live in
//! `poly_cf::uuid`.

use crate::base::{self, Header, Ref, id};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

/// `CFUUIDBytes` (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CFUUIDBytes {
    pub byte0: u8,
    pub byte1: u8,
    pub byte2: u8,
    pub byte3: u8,
    pub byte4: u8,
    pub byte5: u8,
    pub byte6: u8,
    pub byte7: u8,
    pub byte8: u8,
    pub byte9: u8,
    pub byte10: u8,
    pub byte11: u8,
    pub byte12: u8,
    pub byte13: u8,
    pub byte14: u8,
    pub byte15: u8,
}

impl CFUUIDBytes {
    fn from_array(b: [u8; 16]) -> Self {
        Self {
            byte0: b[0],
            byte1: b[1],
            byte2: b[2],
            byte3: b[3],
            byte4: b[4],
            byte5: b[5],
            byte6: b[6],
            byte7: b[7],
            byte8: b[8],
            byte9: b[9],
            byte10: b[10],
            byte11: b[11],
            byte12: b[12],
            byte13: b[13],
            byte14: b[14],
            byte15: b[15],
        }
    }

    fn to_array(self) -> [u8; 16] {
        [
            self.byte0,
            self.byte1,
            self.byte2,
            self.byte3,
            self.byte4,
            self.byte5,
            self.byte6,
            self.byte7,
            self.byte8,
            self.byte9,
            self.byte10,
            self.byte11,
            self.byte12,
            self.byte13,
            self.byte14,
            self.byte15,
        ]
    }
}

#[repr(C)]
pub struct Uuid {
    h: Header,
    bytes: [u8; 16],
}

static COUNTER: AtomicU64 = AtomicU64::new(1);
static CONSTANTS: crate::Global<Vec<Ref>> = crate::Global::new(Vec::new());

fn get<'a>(cf: Ref) -> &'a Uuid {
    if base::type_of(cf) != id::UUID {
        base::crash("not a CFUUID");
    }
    // SAFETY: verified type id is `UUID`.
    unsafe { &*(cf as *const Uuid) }
}

fn make(alloc: Ref, bytes: [u8; 16], immortal: bool) -> Ref {
    base::make(alloc, id::UUID, false, |mut h| {
        if immortal {
            h.info |= base::IMMORTAL;
        }
        Uuid { h, bytes }
    }) as Ref
}

/// # Safety
/// The object's retain count reached zero.
pub unsafe fn destroy(cf: Ref) {
    // SAFETY: object was constructed by `base::make`.
    unsafe { base::destroy::<Uuid>(cf) }
}

pub fn equal(a: Ref, b: Ref) -> bool {
    get(a).bytes == get(b).bytes
}

pub fn hash(cf: Ref) -> u64 {
    poly_cf::text::hash_bytes(&get(cf).bytes)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFUUIDGetTypeID() -> usize {
    id::UUID
}

#[unsafe(no_mangle)]
pub extern "C" fn CFUUIDCreate(alloc: Ref) -> Ref {
    let time_bits = crate::sys::unix_time().to_bits();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = crate::sys::pid() as u64;
    let seed = time_bits ^ (seq.rotate_left(17)) ^ (pid.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    make(alloc, poly_cf::uuid::generate_v4(seed), false)
}

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "C" fn CFUUIDCreateWithBytes(
    alloc: Ref,
    byte0: u8,
    byte1: u8,
    byte2: u8,
    byte3: u8,
    byte4: u8,
    byte5: u8,
    byte6: u8,
    byte7: u8,
    byte8: u8,
    byte9: u8,
    byte10: u8,
    byte11: u8,
    byte12: u8,
    byte13: u8,
    byte14: u8,
    byte15: u8,
) -> Ref {
    make(
        alloc,
        [
            byte0, byte1, byte2, byte3, byte4, byte5, byte6, byte7, byte8, byte9, byte10, byte11, byte12, byte13,
            byte14, byte15,
        ],
        false,
    )
}

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "C" fn CFUUIDGetConstantUUIDWithBytes(
    alloc: Ref,
    byte0: u8,
    byte1: u8,
    byte2: u8,
    byte3: u8,
    byte4: u8,
    byte5: u8,
    byte6: u8,
    byte7: u8,
    byte8: u8,
    byte9: u8,
    byte10: u8,
    byte11: u8,
    byte12: u8,
    byte13: u8,
    byte14: u8,
    byte15: u8,
) -> Ref {
    let bytes = [
        byte0, byte1, byte2, byte3, byte4, byte5, byte6, byte7, byte8, byte9, byte10, byte11, byte12, byte13, byte14,
        byte15,
    ];
    // SAFETY: v0 is single-threaded.
    let cache = unsafe { CONSTANTS.get() };
    if let Some(&existing) = cache.iter().find(|&&r| get(r).bytes == bytes) {
        return existing;
    }
    let u = make(alloc, bytes, true);
    cache.push(u);
    u
}

#[unsafe(no_mangle)]
pub extern "C" fn CFUUIDCreateFromUUIDBytes(alloc: Ref, bytes: CFUUIDBytes) -> Ref {
    make(alloc, bytes.to_array(), false)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFUUIDGetUUIDBytes(uuid: Ref) -> CFUUIDBytes {
    CFUUIDBytes::from_array(get(uuid).bytes)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFUUIDCreateString(alloc: Ref, uuid: Ref) -> Ref {
    let text = poly_cf::uuid::format_uuid(&get(uuid).bytes);
    crate::string::from_units(alloc, base::units_of(&text), false)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFUUIDCreateFromString(alloc: Ref, uuid_str: Ref) -> Ref {
    if uuid_str.is_null() {
        return core::ptr::null();
    }
    let text = crate::string::text(uuid_str);
    match poly_cf::uuid::parse_uuid(&text) {
        Some(bytes) => make(alloc, bytes, false),
        None => core::ptr::null(),
    }
}
