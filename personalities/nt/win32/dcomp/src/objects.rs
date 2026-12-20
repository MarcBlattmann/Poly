//! DirectComposition surface, surface-factory, clip, transform, effect and animation objects.
//!
//! All validation rules live in `poly_d3d::dcomp`; vtable slots match the public `dcomp.h`
//! declarations, including the reversed overload order (animation/object overload first, plain
//! value/matrix/rect overload second) observed in `specs/windows/dcomp.dll/*.yaml`.

use crate::{
    E_INVALIDARG, E_NOINTERFACE, Guid, HRESULT, IID_ID3D11TEXTURE2D, IID_IDXGISURFACE, IID_IUNKNOWN, Lock, Obj, S_OK,
    Vt, add_ref, com_add_ref, com_release, drop_box, into_raw, log_iid, query_interface, release,
};
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use poly_d3d::dcomp as rules;

// dcomp.h interface identifiers (verified against visible tests in specs/windows/dcomp.dll/).
pub const IID_SURFACE: Guid = crate::guid(0xbb8a4953, 0x2c99, 0x4f5a, 0x96f5, 0x4819027fa3ac);
pub const IID_VIRTUAL_SURFACE: Guid = crate::guid(0xae471c51, 0x5f53, 0x4a24, 0x8d3e, 0xd0c39c30b3f0);
pub const IID_SURFACE_FACTORY: Guid = crate::guid(0xe334bc12, 0x3937, 0x4e02, 0x85eb, 0xfdcfebda4f20);
pub const IID_CLIP: Guid = crate::guid(0x64ac3703, 0x9d3f, 0x45ec, 0xa109, 0x7cac0e7a13a7);
pub const IID_RECTANGLE_CLIP: Guid = crate::guid(0x9842ad7d, 0xd9cf, 0x4908, 0xaed7, 0x48b51da5e7c2);
pub const IID_EFFECT: Guid = crate::guid(0xec81b08f, 0xbfcb, 0x4e8d, 0xb193, 0xa915587999e8);
pub const IID_EFFECT_GROUP: Guid = crate::guid(0xa7929a74, 0xe6b2, 0x4bd6, 0x8b95, 0x4040119ca34d);
pub const IID_TRANSFORM: Guid = crate::guid(0xfd55faa7, 0x37e0, 0x4c20, 0x95d2, 0x9be45bc33f55);
pub const IID_TRANSFORM_3D: Guid = crate::guid(0x71185722, 0x246b, 0x41f2, 0xaad1, 0x0443f7f4bfc2);
pub const IID_MATRIX_TRANSFORM: Guid = crate::guid(0x16cdff07, 0xc503, 0x419c, 0x83f2, 0x0965c7af1fa6);
pub const IID_TRANSLATE_TRANSFORM: Guid = crate::guid(0x06791122, 0xc6f0, 0x417d, 0x8323, 0x269e987f5954);
pub const IID_SCALE_TRANSFORM: Guid = crate::guid(0x71fde914, 0x40ef, 0x45ef, 0xbd51, 0x68b037c339f9);
pub const IID_ROTATE_TRANSFORM: Guid = crate::guid(0x641ed83c, 0xae96, 0x46c5, 0x90dc, 0x32774cc5c6d5);
pub const IID_SKEW_TRANSFORM: Guid = crate::guid(0xe57aa735, 0xdcbd, 0x4c72, 0x9c61, 0x0591f58889ee);
pub const IID_ANIMATION: Guid = crate::guid(0xcbfd91d9, 0x51b2, 0x45e4, 0xb3de, 0xd19ccfb863c5);

// ----- kind checks (used by Visual::SetContent / SetTransform / SetClip / SetEffect / TransformGroup)

/// Whether `p` is one of our `IDCompositionSurface` objects (including handle/hwnd surfaces).
pub unsafe fn is_surface(p: *mut c_void) -> bool {
    if p.is_null() {
        return false;
    }
    // SAFETY: a COM object's first word is its vtable.
    let vt = unsafe { *(p as *const *const c_void) };
    vt == SURFACE_VTBL.ptr() || vt == VIRTUAL_SURFACE_VTBL.ptr() || vt == HANDLE_SURFACE_VTBL.ptr()
}

/// Whether `p` is a `Transform` (`IDCompositionTransform`) object made by this DLL.
pub unsafe fn is_transform(p: *mut c_void) -> bool {
    if p.is_null() {
        return false;
    }
    // SAFETY: a COM object's first word is its vtable.
    let vt = unsafe { *(p as *const *const c_void) };
    vt == MATRIX_TRANSFORM_VTBL.ptr() || vt == TRANSFORM_2D_VTBL.ptr() || vt == GROUP_VTBL.ptr()
}

/// Whether `p` is a `Transform3D` (`IDCompositionTransform3D`) object made by this DLL.
pub unsafe fn is_transform_3d(p: *mut c_void) -> bool {
    if p.is_null() {
        return false;
    }
    // SAFETY: a COM object's first word is its vtable.
    let vt = unsafe { *(p as *const *const c_void) };
    vt == TRANSFORM_3D_VTBL.ptr() || vt == GROUP_3D_VTBL.ptr() || unsafe { is_transform(p) }
}

/// Whether `p` is a `RectangleClip` (`IDCompositionClip`) made by this DLL.
pub unsafe fn is_clip(p: *mut c_void) -> bool {
    if p.is_null() {
        return false;
    }
    // SAFETY: a COM object's first word is its vtable.
    unsafe { *(p as *const *const c_void) == RECT_CLIP_VTBL.ptr() }
}

/// Whether `p` is an `Effect` (`IDCompositionEffect`) made by this DLL.
pub unsafe fn is_effect(p: *mut c_void) -> bool {
    if p.is_null() {
        return false;
    }
    // SAFETY: a COM object's first word is its vtable.
    let vt = unsafe { *(p as *const *const c_void) };
    vt == EFFECT_VTBL.ptr() || unsafe { is_transform_3d(p) }
}

/// The owning DirectComposition device pointer of one of our child objects (or null).
pub unsafe fn child_device(p: *mut c_void) -> *mut c_void {
    if p.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: child objects of this DLL are `OwnedObj` (first field `Obj`, second field `device`).
    unsafe { (*(p as *const OwnedObj)).device }
}

// ----- generic child object with owning device reference

#[repr(C)]
pub struct OwnedObj {
    obj: Obj,
    pub device: *mut c_void,
}

unsafe fn drop_owned(p: *mut c_void) {
    // SAFETY: made by `new_owned`.
    let dev = unsafe { (*(p as *mut OwnedObj)).device };
    // SAFETY: made by `new_owned`.
    unsafe { drop_box::<OwnedObj>(p) };
    if !dev.is_null() {
        // SAFETY: the reference `new_owned` took.
        unsafe { release(dev) };
    }
}

pub fn new_owned(vtbl: *const c_void, iids: &'static [Guid], device: *mut c_void, name: &'static str) -> *mut c_void {
    if !device.is_null() {
        // SAFETY: a live device of this DLL.
        unsafe { add_ref(device) };
    }
    into_raw(OwnedObj { obj: Obj::new(vtbl, iids, drop_owned, name), device })
}

// ----- handle/hwnd surfaces (`IUnknown` only per DCompositionCreateSurfaceHandle.yaml)

static HANDLE_SURFACE_IIDS: [Guid; 0] = [];
static HANDLE_SURFACE_VTBL: Vt<3> =
    Vt([query_interface as *const c_void, add_ref as *const c_void, release as *const c_void]);

pub fn new_handle_surface(device: *mut c_void) -> *mut c_void {
    new_owned(HANDLE_SURFACE_VTBL.ptr(), &HANDLE_SURFACE_IIDS, device, "IDCompositionHandleSurface")
}

// ----- surfaces & virtual surfaces

#[repr(C)]
pub struct Surface {
    obj: Obj,
    device: *mut c_void,
    surface_id: rules::SurfaceId,
    width: AtomicU32,
    height: AtomicU32,
    format: u32,
    virt: bool,
    huge: bool,
    drawing: AtomicBool,
    drawn_full: AtomicBool,
    texture: Lock<*mut c_void>,
}

// SAFETY: `texture` is protected by `Lock`.
unsafe impl Send for Surface {}

static SURFACE_IIDS: [Guid; 1] = [IID_SURFACE];
static VIRTUAL_SURFACE_IIDS: [Guid; 2] = [IID_SURFACE, IID_VIRTUAL_SURFACE];

static SURFACE_VTBL: Vt<8> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    surface_begin_draw as *const c_void,
    surface_end_draw as *const c_void,
    surface_suspend_draw as *const c_void,
    surface_resume_draw as *const c_void,
    surface_scroll as *const c_void,
]);

static VIRTUAL_SURFACE_VTBL: Vt<10> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    surface_begin_draw as *const c_void,
    surface_end_draw as *const c_void,
    surface_suspend_draw as *const c_void,
    surface_resume_draw as *const c_void,
    surface_scroll as *const c_void,
    virtual_resize as *const c_void,
    virtual_trim as *const c_void,
]);

unsafe fn drop_surface(p: *mut c_void) {
    // SAFETY: made by `new_surface`.
    let s = unsafe { alloc::boxed::Box::from_raw(p as *mut Surface) };
    if !s.device.is_null() {
        crate::with_device_scene(s.device, |scene| scene.drop_surface(s.surface_id));
    }
    let tex = s.texture.with(|t| core::mem::replace(t, core::ptr::null_mut()));
    // SAFETY: reference owned by this surface.
    unsafe { com_release(tex) };
    if !s.device.is_null() {
        // SAFETY: reference taken by `new_surface`.
        unsafe { release(s.device) };
    }
}

pub fn new_surface(
    device: *mut c_void,
    surface_id: rules::SurfaceId,
    width: u32,
    height: u32,
    format: u32,
    virt: bool,
    huge: bool,
) -> *mut c_void {
    if !device.is_null() {
        // SAFETY: a live device of this DLL.
        unsafe { add_ref(device) };
    }
    let (vtbl, iids, name): (_, &'static [Guid], _) = if virt {
        (VIRTUAL_SURFACE_VTBL.ptr(), &VIRTUAL_SURFACE_IIDS, "IDCompositionVirtualSurface")
    } else {
        (SURFACE_VTBL.ptr(), &SURFACE_IIDS, "IDCompositionSurface")
    };
    into_raw(Surface {
        obj: Obj::new(vtbl, iids, drop_surface, name),
        device,
        surface_id,
        width: AtomicU32::new(width),
        height: AtomicU32::new(height),
        format,
        virt,
        huge,
        drawing: AtomicBool::new(false),
        drawn_full: AtomicBool::new(false),
        texture: Lock::new(core::ptr::null_mut()),
    })
}

/// Return the `SurfaceId` of one of our `IDCompositionSurface` objects, if it has one.
pub unsafe fn surface_id(p: *mut c_void) -> Option<rules::SurfaceId> {
    if p.is_null() {
        return None;
    }
    // SAFETY: a COM object's first word is its vtable.
    let vt = unsafe { *(p as *const *const c_void) };
    if vt == SURFACE_VTBL.ptr() || vt == VIRTUAL_SURFACE_VTBL.ptr() {
        // SAFETY: verified `Surface` vtable.
        Some(unsafe { (*(p as *const Surface)).surface_id })
    } else {
        None
    }
}

/// Ensure the surface has a backing D3D11 2D texture for `BeginDraw`.
unsafe fn ensure_texture(s: &Surface) -> *mut c_void {
    let cur = s.texture.with(|t| *t);
    if !cur.is_null() {
        return cur;
    }
    let d3d = crate::device_d3d11(s.device);
    if d3d.is_null() {
        return core::ptr::null_mut();
    }
    let w = s.width.load(Ordering::Relaxed).clamp(1, 16384);
    let h = s.height.load(Ordering::Relaxed).clamp(1, 16384);
    // D3D11_TEXTURE2D_DESC: Width, Height, MipLevels, ArraySize, Format, Samples, Quality,
    // Usage (DEFAULT=0), BindFlags (SHADER_RESOURCE|RENDER_TARGET = 0x28), CPUAccess, Misc.
    let desc: [u32; 11] = [w, h, 1, 1, s.format, 1, 0, 0, 0x28, 0, 0];
    let mut tex: *mut c_void = core::ptr::null_mut();
    type CreateTex2D =
        unsafe extern "system" fn(*mut c_void, *const [u32; 11], *const c_void, *mut *mut c_void) -> HRESULT;
    // SAFETY: `d3d` is a live `ID3D11Device`; `CreateTexture2D` is vtable slot 5.
    let hr = unsafe {
        let vt = *(d3d as *const *const usize);
        let f: CreateTex2D = core::mem::transmute(*vt.add(5));
        f(d3d, &desc, core::ptr::null(), &mut tex)
    };
    if hr != S_OK || tex.is_null() {
        return core::ptr::null_mut();
    }
    s.texture.with(|t| {
        if t.is_null() {
            *t = tex;
            tex
        } else {
            // SAFETY: another call won the race; drop our duplicate.
            unsafe { com_release(tex) };
            *t
        }
    })
}

/// `IDCompositionSurface::BeginDraw(updateRect, iid, updateObject, updateOffset)`.
unsafe extern "system" fn surface_begin_draw(
    this: *mut c_void,
    rect: *const [i32; 4],
    riid: *const Guid,
    out_obj: *mut *mut c_void,
    out_off: *mut [i32; 2],
) -> HRESULT {
    if out_obj.is_null() || out_off.is_null() || riid.is_null() {
        if !out_obj.is_null() {
            // SAFETY: caller's output.
            unsafe { *out_obj = core::ptr::null_mut() };
        }
        if !out_off.is_null() {
            // SAFETY: caller's output.
            unsafe { *out_off = [0, 0] };
        }
        return E_INVALIDARG;
    }
    // SAFETY: caller's outputs.
    unsafe {
        *out_obj = core::ptr::null_mut();
        *out_off = [0, 0];
    }
    // SAFETY: a live surface of this DLL.
    let s = unsafe { &*(this as *const Surface) };
    let update = if rect.is_null() {
        None
    } else {
        // SAFETY: caller's RECT.
        Some(unsafe { *rect })
    };
    if let Err(hr) = rules::check_begin_draw_rect(
        update,
        s.width.load(Ordering::Relaxed),
        s.height.load(Ordering::Relaxed),
        s.drawn_full.load(Ordering::Acquire),
    ) {
        return hr;
    }
    // SAFETY: caller's GUID.
    let iid = unsafe { *riid };
    if iid != IID_ID3D11TEXTURE2D && iid != IID_IDXGISURFACE && iid != IID_IUNKNOWN {
        log_iid("IDCompositionSurface::BeginDraw", &iid);
        return E_NOINTERFACE;
    }
    // SAFETY: live surface.
    let tex = unsafe { ensure_texture(s) };
    if tex.is_null() {
        return E_NOINTERFACE;
    }
    // SAFETY: live COM texture; QueryInterface is vtable slot 0.
    let hr = unsafe {
        let vt = *(tex as *const *const usize);
        let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HRESULT =
            core::mem::transmute(*vt);
        qi(tex, &iid, out_obj)
    };
    if hr != S_OK {
        return hr;
    }
    if s.huge {
        crate::mark_device_poisoned(s.device);
    }
    if update.is_none() {
        s.drawn_full.store(true, Ordering::Release);
    }
    s.drawing.store(true, Ordering::Release);
    if !s.device.is_null() {
        crate::with_device_scene(s.device, |scene| {
            let _ = scene.begin_draw_surface(s.surface_id, update);
        });
    }
    S_OK
}

unsafe extern "system" fn surface_end_draw(this: *mut c_void) -> HRESULT {
    // SAFETY: a live surface.
    let s = unsafe { &*(this as *const Surface) };
    if !s.drawing.swap(false, Ordering::AcqRel) {
        return rules::DCOMPOSITION_ERROR_SURFACE_NOT_BEING_RENDERED;
    }
    if !s.device.is_null() {
        crate::with_device_scene(s.device, |scene| {
            let _ = scene.end_draw_surface(s.surface_id);
        });
    }
    S_OK
}

unsafe extern "system" fn surface_suspend_draw(_: *mut c_void) -> HRESULT {
    S_OK
}

unsafe extern "system" fn surface_resume_draw(_: *mut c_void) -> HRESULT {
    S_OK
}

unsafe extern "system" fn surface_scroll(
    _: *mut c_void,
    _: *const c_void,
    _: *const c_void,
    _: i32,
    _: i32,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn virtual_resize(this: *mut c_void, w: u32, h: u32) -> HRESULT {
    // SAFETY: a live virtual surface.
    let s = unsafe { &*(this as *const Surface) };
    if !s.virt {
        return E_INVALIDARG;
    }
    let huge = match rules::check_surface(w, h, s.format, 1, true, true) {
        Ok(h) => h,
        Err(hr) => return hr,
    };
    s.width.store(w, Ordering::Relaxed);
    s.height.store(h, Ordering::Relaxed);
    if huge {
        crate::mark_device_poisoned(s.device);
    }
    if !s.device.is_null() {
        crate::with_device_scene(s.device, |scene| {
            let _ = scene.resize_virtual_surface(s.surface_id, w, h);
        });
    }
    S_OK
}

unsafe extern "system" fn virtual_trim(_: *mut c_void, _: *const c_void, _: u32) -> HRESULT {
    S_OK
}

// ----- IDCompositionSurfaceFactory

#[repr(C)]
struct SurfaceFactory {
    obj: Obj,
    device: *mut c_void,
    rendering: *mut c_void,
}

static SURFACE_FACTORY_IIDS: [Guid; 1] = [IID_SURFACE_FACTORY];
static SURFACE_FACTORY_VTBL: Vt<5> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    factory_create_surface as *const c_void,
    factory_create_virtual_surface as *const c_void,
]);

unsafe fn drop_surface_factory(p: *mut c_void) {
    // SAFETY: made by `new_surface_factory`.
    let sf = unsafe { alloc::boxed::Box::from_raw(p as *mut SurfaceFactory) };
    // SAFETY: references held by the factory.
    unsafe {
        com_release(sf.rendering);
        if !sf.device.is_null() {
            release(sf.device);
        }
    }
}

pub fn new_surface_factory(device: *mut c_void, rendering: *mut c_void) -> *mut c_void {
    if !device.is_null() {
        // SAFETY: live device.
        unsafe { add_ref(device) };
    }
    // SAFETY: caller's validated rendering device.
    unsafe { com_add_ref(rendering) };
    into_raw(SurfaceFactory {
        obj: Obj::new(
            SURFACE_FACTORY_VTBL.ptr(),
            &SURFACE_FACTORY_IIDS,
            drop_surface_factory,
            "IDCompositionSurfaceFactory",
        ),
        device,
        rendering,
    })
}

unsafe extern "system" fn factory_create_surface(
    this: *mut c_void,
    w: u32,
    h: u32,
    format: u32,
    alpha: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = core::ptr::null_mut() };
    let huge = match rules::check_surface(w, h, format, alpha, true, false) {
        Ok(h) => h,
        Err(hr) => return hr,
    };
    // SAFETY: live surface factory.
    let dev = unsafe { (*(this as *const SurfaceFactory)).device };
    let surface_id = crate::with_device_scene(dev, |scene| scene.create_surface(w, h, format, alpha, true, false))
        .unwrap_or(Ok(rules::SurfaceId(0)));
    let Ok(surface_id) = surface_id else {
        return E_INVALIDARG;
    };
    // SAFETY: caller's output.
    unsafe { *out = new_surface(dev, surface_id, w, h, format, false, huge) };
    S_OK
}

unsafe extern "system" fn factory_create_virtual_surface(
    this: *mut c_void,
    w: u32,
    h: u32,
    format: u32,
    alpha: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = core::ptr::null_mut() };
    let huge = match rules::check_surface(w, h, format, alpha, true, true) {
        Ok(h) => h,
        Err(hr) => return hr,
    };
    // SAFETY: live surface factory.
    let dev = unsafe { (*(this as *const SurfaceFactory)).device };
    let surface_id = crate::with_device_scene(dev, |scene| scene.create_surface(w, h, format, alpha, true, true))
        .unwrap_or(Ok(rules::SurfaceId(0)));
    let Ok(surface_id) = surface_id else {
        return E_INVALIDARG;
    };
    // SAFETY: caller's output.
    unsafe { *out = new_surface(dev, surface_id, w, h, format, true, huge) };
    S_OK
}

// ----- generic float/animation setters (reversed overload order per dcomp.h)

unsafe extern "system" fn anim_setter(_: *mut c_void, anim: *mut c_void) -> HRESULT {
    if anim.is_null() { E_INVALIDARG } else { S_OK }
}

unsafe extern "system" fn float_setter(_: *mut c_void, val: f32) -> HRESULT {
    rules::check_finite(val).map_or_else(|hr| hr, |()| S_OK)
}

unsafe extern "system" fn accept_hr(_: *mut c_void) -> HRESULT {
    S_OK
}

// ----- IDCompositionRectangleClip (27 slots: 12 anim/float pairs after IUnknown)

#[repr(C)]
struct RectClip {
    obj: Obj,
    device: *mut c_void,
    rect: Lock<[f32; 4]>,
}

// SAFETY: `rect` is protected by `Lock`.
unsafe impl Send for RectClip {}

unsafe fn drop_rect_clip(p: *mut c_void) {
    // SAFETY: made by `new_rectangle_clip`.
    let rc = unsafe { alloc::boxed::Box::from_raw(p as *mut RectClip) };
    if !rc.device.is_null() {
        // SAFETY: reference taken by `new_rectangle_clip`.
        unsafe { release(rc.device) };
    }
}

unsafe fn set_clip_edge(this: *mut c_void, idx: usize, val: f32) -> HRESULT {
    if let Err(hr) = rules::check_finite(val) {
        return hr;
    }
    // SAFETY: live `RectClip`.
    let rc = unsafe { &*(this as *const RectClip) };
    rc.rect.with(|r| r[idx] = val);
    S_OK
}

unsafe extern "system" fn clip_set_left(this: *mut c_void, val: f32) -> HRESULT {
    // SAFETY: live `RectClip`.
    unsafe { set_clip_edge(this, 0, val) }
}
unsafe extern "system" fn clip_set_top(this: *mut c_void, val: f32) -> HRESULT {
    // SAFETY: live `RectClip`.
    unsafe { set_clip_edge(this, 1, val) }
}
unsafe extern "system" fn clip_set_right(this: *mut c_void, val: f32) -> HRESULT {
    // SAFETY: live `RectClip`.
    unsafe { set_clip_edge(this, 2, val) }
}
unsafe extern "system" fn clip_set_bottom(this: *mut c_void, val: f32) -> HRESULT {
    // SAFETY: live `RectClip`.
    unsafe { set_clip_edge(this, 3, val) }
}

/// Read the stored clip rectangle from an `IDCompositionRectangleClip` (if it is one).
pub unsafe fn clip_rect(p: *mut c_void) -> Option<rules::RectF> {
    if unsafe { is_clip(p) } {
        // SAFETY: verified `RectClip` vtable.
        Some(rules::RectF::from_array(unsafe { &*(p as *const RectClip) }.rect.with(|r| *r)))
    } else {
        None
    }
}

static RECT_CLIP_IIDS: [Guid; 2] = [IID_CLIP, IID_RECTANGLE_CLIP];
static RECT_CLIP_VTBL: Vt<27> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    // Left, Top, Right, Bottom
    anim_setter as *const c_void,
    clip_set_left as *const c_void,
    anim_setter as *const c_void,
    clip_set_top as *const c_void,
    anim_setter as *const c_void,
    clip_set_right as *const c_void,
    anim_setter as *const c_void,
    clip_set_bottom as *const c_void,
    // TopLeftRadiusX/Y, TopRightRadiusX/Y, BottomLeftRadiusX/Y, BottomRightRadiusX/Y
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
]);

pub fn new_rectangle_clip(device: *mut c_void) -> *mut c_void {
    if !device.is_null() {
        // SAFETY: live device of this DLL.
        unsafe { add_ref(device) };
    }
    into_raw(RectClip {
        obj: Obj::new(RECT_CLIP_VTBL.ptr(), &RECT_CLIP_IIDS, drop_rect_clip, "IDCompositionRectangleClip"),
        device,
        rect: Lock::new([0.0; 4]),
    })
}

// ----- transforms & matrix transform

static TRANSFORM_2D_IIDS: [Guid; 6] =
    [IID_EFFECT, IID_TRANSFORM_3D, IID_TRANSFORM, IID_TRANSLATE_TRANSFORM, IID_SCALE_TRANSFORM, IID_ROTATE_TRANSFORM];
static SKEW_IIDS: [Guid; 4] = [IID_EFFECT, IID_TRANSFORM_3D, IID_TRANSFORM, IID_SKEW_TRANSFORM];
static TRANSFORM_3D_IIDS: [Guid; 2] = [IID_EFFECT, IID_TRANSFORM_3D];
static MATRIX_TRANSFORM_IIDS: [Guid; 4] = [IID_EFFECT, IID_TRANSFORM_3D, IID_TRANSFORM, IID_MATRIX_TRANSFORM];
static GROUP_IIDS: [Guid; 3] = [IID_EFFECT, IID_TRANSFORM_3D, IID_TRANSFORM];
static EFFECT_IIDS: [Guid; 2] = [IID_EFFECT, IID_EFFECT_GROUP];
static ANIMATION_IIDS: [Guid; 1] = [IID_ANIMATION];

/// 2D transform vtable (covers Translate/Scale/Rotate/Skew up to 11 slots: 4 anim/float pairs).
static TRANSFORM_2D_VTBL: Vt<11> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
]);

/// 3D transform vtable (covers Translate3D/Scale3D/Rotate3D/MatrixTransform3D up to 17 slots).
static TRANSFORM_3D_VTBL: Vt<17> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
    anim_setter as *const c_void,
    float_setter as *const c_void,
]);

/// `IDCompositionMatrixTransform` (6 slots: SetMatrix, SetMatrixElement(anim), SetMatrixElement(float)).
#[repr(C)]
struct MatrixTransform {
    obj: Obj,
    device: *mut c_void,
    matrix: Lock<rules::Matrix3x2>,
}

// SAFETY: `matrix` is protected by `Lock`.
unsafe impl Send for MatrixTransform {}

unsafe fn drop_matrix_transform(p: *mut c_void) {
    // SAFETY: made by `new_matrix_transform`.
    let mt = unsafe { alloc::boxed::Box::from_raw(p as *mut MatrixTransform) };
    if !mt.device.is_null() {
        // SAFETY: reference taken by `new_matrix_transform`.
        unsafe { release(mt.device) };
    }
}

/// Read the stored 2D matrix from a transform object (identity for non-matrix transforms).
pub unsafe fn transform_matrix(p: *mut c_void) -> rules::Matrix3x2 {
    if p.is_null() {
        return rules::Matrix3x2::IDENTITY;
    }
    // SAFETY: a COM object's first word is its vtable.
    if unsafe { *(p as *const *const c_void) } == MATRIX_TRANSFORM_VTBL.ptr() {
        // SAFETY: verified `MatrixTransform` vtable.
        unsafe { &*(p as *const MatrixTransform) }.matrix.with(|m| *m)
    } else {
        rules::Matrix3x2::IDENTITY
    }
}

static MATRIX_TRANSFORM_VTBL: Vt<6> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    set_matrix as *const c_void,
    set_matrix_element_anim as *const c_void,
    set_matrix_element_float as *const c_void,
]);

unsafe extern "system" fn set_matrix(this: *mut c_void, matrix: *const [f32; 6]) -> HRESULT {
    if matrix.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's 6-float matrix; live `MatrixTransform`.
    let m = rules::Matrix3x2::from_array(unsafe { *matrix });
    // SAFETY: live `MatrixTransform`.
    unsafe { &*(this as *const MatrixTransform) }.matrix.with(|slot| *slot = m);
    S_OK
}

unsafe extern "system" fn set_matrix_element_anim(_: *mut c_void, row: i32, col: i32, anim: *mut c_void) -> HRESULT {
    if !(0..3).contains(&row) || !(0..2).contains(&col) || anim.is_null() { E_INVALIDARG } else { S_OK }
}

unsafe extern "system" fn set_matrix_element_float(this: *mut c_void, row: i32, col: i32, value: f32) -> HRESULT {
    if let Err(hr) = rules::check_matrix_element(row, col, value) {
        return hr;
    }
    // SAFETY: live `MatrixTransform`; row in 0..3 and col in 0..2 validated above.
    unsafe { &*(this as *const MatrixTransform) }.matrix.with(|m| {
        let mut arr = m.to_array();
        arr[(row * 2 + col) as usize] = value;
        *m = rules::Matrix3x2::from_array(arr);
    });
    S_OK
}

static GROUP_VTBL: Vt<3> = Vt([query_interface as *const c_void, add_ref as *const c_void, release as *const c_void]);
static GROUP_3D_VTBL: Vt<3> =
    Vt([query_interface as *const c_void, add_ref as *const c_void, release as *const c_void]);
static EFFECT_VTBL: Vt<16> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
]);
static ANIMATION_VTBL: Vt<10> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
    accept_hr as *const c_void,
]);

pub fn new_transform_2d(device: *mut c_void, skew: bool) -> *mut c_void {
    let iids: &'static [Guid] = if skew { &SKEW_IIDS } else { &TRANSFORM_2D_IIDS };
    new_owned(TRANSFORM_2D_VTBL.ptr(), iids, device, "IDCompositionTransform")
}

pub fn new_transform_3d(device: *mut c_void) -> *mut c_void {
    new_owned(TRANSFORM_3D_VTBL.ptr(), &TRANSFORM_3D_IIDS, device, "IDCompositionTransform3D")
}

pub fn new_matrix_transform(device: *mut c_void) -> *mut c_void {
    if !device.is_null() {
        // SAFETY: live device of this DLL.
        unsafe { add_ref(device) };
    }
    into_raw(MatrixTransform {
        obj: Obj::new(
            MATRIX_TRANSFORM_VTBL.ptr(),
            &MATRIX_TRANSFORM_IIDS,
            drop_matrix_transform,
            "IDCompositionMatrixTransform",
        ),
        device,
        matrix: Lock::new(rules::Matrix3x2::IDENTITY),
    })
}

pub fn new_transform_group(device: *mut c_void, is_3d: bool) -> *mut c_void {
    if is_3d {
        new_owned(GROUP_3D_VTBL.ptr(), &TRANSFORM_3D_IIDS, device, "IDCompositionTransform3DGroup")
    } else {
        new_owned(GROUP_VTBL.ptr(), &GROUP_IIDS, device, "IDCompositionTransformGroup")
    }
}

pub fn new_effect(device: *mut c_void) -> *mut c_void {
    new_owned(EFFECT_VTBL.ptr(), &EFFECT_IIDS, device, "IDCompositionEffect")
}

pub fn new_animation(device: *mut c_void) -> *mut c_void {
    new_owned(ANIMATION_VTBL.ptr(), &ANIMATION_IIDS, device, "IDCompositionAnimation")
}
