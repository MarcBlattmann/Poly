//! `D2D1CreateFactory` and `ID2D1Factory` / `ID2D1Factory1`.

use alloc::vec::Vec;
use core::ffi::c_void;

use poly_d2d::geometry::FillMode;
use poly_d2d::math::{Ellipse, Matrix3x2F, RectF, RoundedRect};

use crate::abi::*;
use crate::com::*;
use crate::geom::*;
use crate::target::*;

#[repr(C)]
struct FactoryObj {
    head: Head,
}

static FACTORY_IIDS: [GUID; 2] = [IID_ID2D1Factory1, IID_ID2D1Factory];

static FACTORY_VTBL: ID2D1Factory1Vtbl = ID2D1Factory1Vtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    ReloadSystemMetrics: f_reload_metrics,
    GetDesktopDpi: f_desktop_dpi,
    CreateRectangleGeometry: f_create_rect,
    CreateRoundedRectangleGeometry: f_create_rrect,
    CreateEllipseGeometry: f_create_ellipse,
    CreateGeometryGroup: f_create_group,
    CreateTransformedGeometry: f_create_transformed,
    CreatePathGeometry: f_create_path,
    CreateStrokeStyle: f_create_stroke_style,
    CreateDrawingStateBlock: f_create_dsb,
    CreateWicBitmapRenderTarget: f_create_wic_rt,
    CreateHwndRenderTarget: f_create_hwnd_rt,
    CreateDxgiSurfaceRenderTarget: crate::stub!(),
    CreateDCRenderTarget: f_create_dc_rt,
    CreateDevice: crate::stub!(),
    CreateStrokeStyle_1: f_create_stroke_style,
    CreatePathGeometry_1: f_create_path,
    CreateDrawingStateBlock_1: f_create_dsb,
    CreateGdiMetafile: crate::stub!(),
    RegisterEffectFromStream: crate::stub!(),
    RegisterEffectFromString: crate::stub!(),
    UnregisterEffect: crate::stub!(),
    GetRegisteredEffects: crate::stub!(),
    GetEffectProperties: crate::stub!(),
};

unsafe extern "system" fn qi(this: *mut c_void, riid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: forwarded.
    unsafe { query_interface(this, riid, out) }
}

pub unsafe fn d2d1_create_factory(
    factory_type: u32,
    riid: *const GUID,
    _opts: *const c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's output pointer.
    unsafe { *out = core::ptr::null_mut() };
    if factory_type > 1 || riid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller passes a valid GUID.
    let iid = unsafe { *riid };
    if iid != IID_IUnknown && iid != IID_ID2D1Factory && iid != IID_ID2D1Factory1 {
        return E_NOINTERFACE;
    }
    let f = into_raw(FactoryObj {
        head: Head::new(&FACTORY_VTBL as *const _ as *const c_void, drop_box::<FactoryObj>, &FACTORY_IIDS),
    }) as *mut c_void;
    // SAFETY: caller's output pointer.
    unsafe { put(out, f) };
    S_OK
}

unsafe extern "system" fn f_reload_metrics(_this: *mut c_void) -> HRESULT {
    S_OK
}

unsafe extern "system" fn f_desktop_dpi(_this: *mut c_void, x: *mut f32, y: *mut f32) {
    // SAFETY: caller's optional outputs.
    unsafe {
        put_val(x, 96.0f32);
        put_val(y, 96.0f32);
    }
}

unsafe extern "system" fn f_create_rect(this: *mut c_void, r: *const RectF, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() || r.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's rect and output pointer.
    unsafe { put(out, new_rect_geometry(this, *r)) };
    S_OK
}

unsafe extern "system" fn f_create_rrect(this: *mut c_void, rr: *const RoundedRect, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() || rr.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's rounded rect and output pointer.
    unsafe { put(out, new_rrect_geometry(this, *rr)) };
    S_OK
}

unsafe extern "system" fn f_create_ellipse(this: *mut c_void, e: *const Ellipse, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() || e.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's ellipse and output pointer.
    unsafe { put(out, new_ellipse_geometry(this, *e)) };
    S_OK
}

unsafe extern "system" fn f_create_group(
    this: *mut c_void,
    fill_mode: u32,
    geoms: *const *mut c_void,
    count: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || (geoms.is_null() && count > 0) {
        return E_INVALIDARG;
    }
    let mut items = Vec::with_capacity(count as usize);
    // SAFETY: caller passes `count` geometry pointers.
    unsafe {
        if count > 0 {
            for &g in core::slice::from_raw_parts(geoms, count as usize) {
                if let Some(cloned) = geometry_clone(g) {
                    items.push(cloned);
                }
            }
        }
        put(out, new_group_geometry(this, FillMode::from_u32(fill_mode), items));
    }
    S_OK
}

unsafe extern "system" fn f_create_transformed(
    this: *mut c_void,
    src: *mut c_void,
    transform: *const Matrix3x2F,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || src.is_null() || transform.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's source geometry and transform.
    unsafe {
        let Some(inner) = geometry_clone(src) else { return E_INVALIDARG };
        put(out, new_transformed_geometry(this, inner, *transform));
    }
    S_OK
}

unsafe extern "system" fn f_create_path(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output pointer.
    unsafe { put(out, new_path_geometry(this)) };
    S_OK
}

unsafe extern "system" fn f_create_stroke_style(
    this: *mut c_void,
    props: *const D2D1_STROKE_STYLE_PROPERTIES,
    dashes: *const f32,
    dash_count: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's optional properties and dash slice.
    unsafe {
        let p = if props.is_null() { None } else { Some(&*props) };
        let ds: &[f32] = if dashes.is_null() || dash_count == 0 {
            &[]
        } else {
            core::slice::from_raw_parts(dashes, dash_count as usize)
        };
        put(out, new_stroke_style(this, p, ds));
    }
    S_OK
}

unsafe extern "system" fn f_create_dsb(
    this: *mut c_void,
    desc: *const D2D1_DRAWING_STATE_DESCRIPTION,
    params: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's optional description and params.
    unsafe {
        let d = if desc.is_null() { None } else { Some(&*desc) };
        put(out, new_drawing_state_block(this, d, params));
    }
    S_OK
}

/// `IWICBitmapSource::GetSize` is slot 3 (`wincodec.h`).
unsafe fn query_wic_size(wic: *mut c_void) -> Option<(u32, u32)> {
    if wic.is_null() {
        return None;
    }
    // SAFETY: calling documented `IWICBitmapSource::GetSize(UINT*, UINT*)`.
    unsafe {
        let vt = *(wic as *const *const usize);
        let get_size: unsafe extern "system" fn(*mut c_void, *mut u32, *mut u32) -> HRESULT =
            core::mem::transmute(*vt.add(3));
        let (mut w, mut h) = (0u32, 0u32);
        if get_size(wic, &mut w, &mut h) >= 0 && w > 0 && h > 0 { Some((w, h)) } else { None }
    }
}

unsafe extern "system" fn f_create_wic_rt(
    this: *mut c_void,
    wic: *mut c_void,
    props: *const D2D1_RENDER_TARGET_PROPERTIES,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || wic.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's WIC bitmap and optional properties.
    unsafe {
        let p = if props.is_null() { None } else { Some(&*props) };
        let (w, h) = query_wic_size(wic).unwrap_or((1, 1));
        put(out, new_wic_target(this, p, w, h));
    }
    S_OK
}

unsafe extern "system" fn f_create_hwnd_rt(
    this: *mut c_void,
    props: *const D2D1_RENDER_TARGET_PROPERTIES,
    hwnd_props: *const D2D1_HWND_RENDER_TARGET_PROPERTIES,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || hwnd_props.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's properties and output pointer.
    unsafe {
        let p = if props.is_null() { None } else { Some(&*props) };
        let hp = *hwnd_props;
        put(out, new_hwnd_target(this, p, hp.hwnd, hp.pixel_size.width, hp.pixel_size.height));
    }
    S_OK
}

unsafe extern "system" fn f_create_dc_rt(
    this: *mut c_void,
    props: *const D2D1_RENDER_TARGET_PROPERTIES,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's optional properties and output pointer.
    unsafe {
        let p = if props.is_null() { None } else { Some(&*props) };
        put(out, new_dc_target(this, p));
    }
    S_OK
}
