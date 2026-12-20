//! Direct2D <-> DirectWrite bridge for `DrawText` and `DrawTextLayout`.
//!
//! Dynamically loads `dwrite.dll` via `LoadLibraryW` + `GetProcAddress`,
//! creates a shared `IDWriteFactory`, and supplies an `IDWriteTextRenderer`
//! whose `DrawGlyphRun` calls `IDWriteFactory::CreateGlyphRunAnalysis` and
//! blends the resulting grayscale/ClearType alpha mask onto the BGRA8 render
//! target surface.

use alloc::vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicPtr, Ordering};

use poly_d2d::brush::Brush;
use poly_d2d::math::{Matrix3x2F, RectF};
use poly_d2d::raster::{RenderTarget, TextAntialiasMode};

use crate::abi::*;
use crate::com::*;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> usize;
    fn GetProcAddress(module: usize, name: *const u8) -> usize;
}

static DWRITE_FACTORY: AtomicPtr<c_void> = AtomicPtr::new(core::ptr::null_mut());

fn get_dwrite_factory() -> *mut c_void {
    let p = DWRITE_FACTORY.load(Ordering::Acquire);
    if !p.is_null() {
        return p;
    }
    let dll: [u16; 11] = [
        b'd' as u16,
        b'w' as u16,
        b'r' as u16,
        b'i' as u16,
        b't' as u16,
        b'e' as u16,
        b'.' as u16,
        b'd' as u16,
        b'l' as u16,
        b'l' as u16,
        0,
    ];
    // SAFETY: loading `dwrite.dll` and invoking its documented `DWriteCreateFactory`.
    unsafe {
        let m = LoadLibraryW(dll.as_ptr());
        if m == 0 {
            return core::ptr::null_mut();
        }
        let proc = GetProcAddress(m, c"DWriteCreateFactory".as_ptr() as *const u8);
        if proc == 0 {
            return core::ptr::null_mut();
        }
        type CreateFn = unsafe extern "system" fn(u32, *const GUID, *mut *mut c_void) -> HRESULT;
        let create: CreateFn = core::mem::transmute(proc);
        let mut fac: *mut c_void = core::ptr::null_mut();
        if create(0, &IID_IDWriteFactory, &mut fac) < 0 || fac.is_null() {
            return core::ptr::null_mut();
        }
        DWRITE_FACTORY.store(fac, Ordering::Release);
        fac
    }
}

struct DrawCtx<'a> {
    rt: &'a mut RenderTarget,
    brush: &'a Brush,
    dwrite: *mut c_void,
}

#[repr(C)]
struct TextRenderer {
    vtbl: *const IDWriteTextRendererVtbl,
}

static RENDERER_VTBL: IDWriteTextRendererVtbl = IDWriteTextRendererVtbl {
    QueryInterface: r_qi,
    AddRef: r_ref,
    Release: r_ref,
    IsPixelSnappingDisabled: r_snapping_disabled,
    GetCurrentTransform: r_transform,
    GetPixelsPerDip: r_ppd,
    DrawGlyphRun: r_draw_glyph_run,
    DrawUnderline: r_draw_underline,
    DrawStrikethrough: r_draw_strike,
    DrawInlineObject: r_draw_inline,
};

unsafe extern "system" fn r_qi(this: *mut c_void, riid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's output and GUID.
    unsafe {
        *out = core::ptr::null_mut();
        if riid.is_null() {
            return E_INVALIDARG;
        }
        if *riid == IID_IUnknown || *riid == IID_IDWriteTextRenderer {
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}
unsafe extern "system" fn r_ref(_this: *mut c_void) -> u32 {
    1
}
unsafe extern "system" fn r_snapping_disabled(_this: *mut c_void, _ctx: *mut c_void, out: *mut i32) -> HRESULT {
    // SAFETY: caller's output.
    unsafe { put_val(out, 0i32) };
    S_OK
}
unsafe extern "system" fn r_transform(_this: *mut c_void, ctx: *mut c_void, out: *mut Matrix3x2F) -> HRESULT {
    // SAFETY: stack-allocated `DrawCtx` passed via `IDWriteTextLayout::Draw`.
    unsafe {
        let dc = &*(ctx as *const DrawCtx<'_>);
        put_val(out, dc.rt.transform);
    }
    S_OK
}
unsafe extern "system" fn r_ppd(_this: *mut c_void, ctx: *mut c_void, out: *mut f32) -> HRESULT {
    // SAFETY: stack-allocated `DrawCtx`.
    unsafe {
        let dc = &*(ctx as *const DrawCtx<'_>);
        put_val(out, dc.rt.dpi_x / 96.0);
    }
    S_OK
}

unsafe extern "system" fn r_draw_glyph_run(
    _this: *mut c_void,
    ctx: *mut c_void,
    bx: f32,
    by: f32,
    measuring: u32,
    glyph_run: *const c_void,
    _desc: *const c_void,
    _effect: *mut c_void,
) -> HRESULT {
    if ctx.is_null() || glyph_run.is_null() {
        return S_OK;
    }
    // SAFETY: `ctx` is our stack-allocated `DrawCtx`; `dwrite` is a live `IDWriteFactory`.
    unsafe {
        let dc = &mut *(ctx as *mut DrawCtx<'_>);
        if dc.dwrite.is_null() {
            return S_OK;
        }
        let ppd = dc.rt.dpi_x / 96.0;
        let cleartype = matches!(dc.rt.text_antialias_mode, TextAntialiasMode::ClearType | TextAntialiasMode::Default);
        let render_mode = match dc.rt.text_antialias_mode {
            TextAntialiasMode::Aliased => 1u32, // DWRITE_RENDERING_MODE_ALIASED
            _ => 5u32,                          // DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC
        };
        let tex_type = if cleartype && render_mode != 1 { 1u32 } else { 0u32 };
        let fv = vtbl::<IDWriteFactoryVtbl>(dc.dwrite);
        let mut analysis: *mut c_void = core::ptr::null_mut();
        let hr = (fv.CreateGlyphRunAnalysis)(
            dc.dwrite,
            glyph_run,
            ppd,
            &dc.rt.transform,
            render_mode,
            measuring,
            bx,
            by,
            &mut analysis,
        );
        if hr < 0 || analysis.is_null() {
            return S_OK;
        }
        let av = vtbl::<IDWriteGlyphRunAnalysisVtbl>(analysis);
        let mut bounds = [0i32; 4];
        if (av.GetAlphaTextureBounds)(analysis, tex_type, &mut bounds) >= 0 {
            let w = bounds[2] - bounds[0];
            let h = bounds[3] - bounds[1];
            if w > 0 && h > 0 {
                let bpp = if tex_type == 1 { 3usize } else { 1usize };
                let size = (w as usize).saturating_mul(h as usize).saturating_mul(bpp);
                let mut buf = vec![0u8; size];
                if (av.CreateAlphaTexture)(analysis, tex_type, &bounds, buf.as_mut_ptr(), size as u32) >= 0 {
                    dc.rt.blend_alpha_mask(bounds[0], bounds[1], w as u32, h as u32, &buf, tex_type == 1, dc.brush);
                }
            }
        }
        com_release(analysis);
    }
    S_OK
}

#[repr(C)]
struct UnderlineStruct {
    width: f32,
    thickness: f32,
    offset: f32,
}

unsafe extern "system" fn r_draw_underline(
    _this: *mut c_void,
    ctx: *mut c_void,
    bx: f32,
    by: f32,
    underline: *const c_void,
    _effect: *mut c_void,
) -> HRESULT {
    if ctx.is_null() || underline.is_null() {
        return S_OK;
    }
    // SAFETY: `ctx` is our `DrawCtx`; `underline` is `DWRITE_UNDERLINE`.
    unsafe {
        let dc = &mut *(ctx as *mut DrawCtx<'_>);
        let ul = &*(underline as *const UnderlineStruct);
        dc.rt.fill_rectangle(RectF::new(bx, by + ul.offset, bx + ul.width, by + ul.offset + ul.thickness), dc.brush);
    }
    S_OK
}

unsafe extern "system" fn r_draw_strike(
    _this: *mut c_void,
    ctx: *mut c_void,
    bx: f32,
    by: f32,
    strike: *const c_void,
    _effect: *mut c_void,
) -> HRESULT {
    if ctx.is_null() || strike.is_null() {
        return S_OK;
    }
    // SAFETY: `ctx` is our `DrawCtx`; `strike` is `DWRITE_STRIKETHROUGH`.
    unsafe {
        let dc = &mut *(ctx as *mut DrawCtx<'_>);
        let st = &*(strike as *const UnderlineStruct);
        dc.rt.fill_rectangle(RectF::new(bx, by + st.offset, bx + st.width, by + st.offset + st.thickness), dc.brush);
    }
    S_OK
}

unsafe extern "system" fn r_draw_inline(
    _this: *mut c_void,
    _ctx: *mut c_void,
    _ox: f32,
    _oy: f32,
    _obj: *mut c_void,
    _sideways: i32,
    _rtl: i32,
    _effect: *mut c_void,
) -> HRESULT {
    S_OK
}

/// Slot 58 of `IDWriteTextLayout` is `Draw(ctx, renderer, originX, originY)`.
unsafe fn call_layout_draw(layout: *mut c_void, ctx: *mut c_void, renderer: *mut c_void, ox: f32, oy: f32) -> HRESULT {
    // SAFETY: `layout` is a live `IDWriteTextLayout`.
    unsafe {
        let vt = *(layout as *const *const usize);
        let draw_fn: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, f32, f32) -> HRESULT =
            core::mem::transmute(*vt.add(58));
        draw_fn(layout, ctx, renderer, ox, oy)
    }
}

pub fn draw_text_layout(rt: &mut RenderTarget, ox: f32, oy: f32, layout: *mut c_void, brush: &Brush) {
    if layout.is_null() {
        return;
    }
    let dwrite = get_dwrite_factory();
    if dwrite.is_null() {
        return;
    }
    let mut renderer = TextRenderer { vtbl: &RENDERER_VTBL };
    let mut ctx = DrawCtx { rt, brush, dwrite };
    // SAFETY: `ctx` and `renderer` live for the entire synchronous `Draw` call.
    unsafe {
        let _ =
            call_layout_draw(layout, &mut ctx as *mut _ as *mut c_void, &mut renderer as *mut _ as *mut c_void, ox, oy);
    }
}

pub fn draw_text(rt: &mut RenderTarget, text: *const u16, len: u32, format: *mut c_void, rect: RectF, brush: &Brush) {
    if text.is_null() || format.is_null() || len == 0 {
        return;
    }
    let dwrite = get_dwrite_factory();
    if dwrite.is_null() {
        return;
    }
    let mut layout: *mut c_void = core::ptr::null_mut();
    // SAFETY: live `IDWriteFactory` creating a temporary `IDWriteTextLayout`.
    unsafe {
        let fv = vtbl::<IDWriteFactoryVtbl>(dwrite);
        let hr = (fv.CreateTextLayout)(
            dwrite,
            text,
            len,
            format,
            rect.width().max(0.0),
            rect.height().max(0.0),
            &mut layout,
        );
        if hr < 0 || layout.is_null() {
            return;
        }
    }
    draw_text_layout(rt, rect.left, rect.top, layout, brush);
    // SAFETY: releasing temporary layout.
    unsafe { com_release(layout) };
}
