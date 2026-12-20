//! Render targets (`ID2D1HwndRenderTarget`, `ID2D1DCRenderTarget`,
//! `ID2D1BitmapRenderTarget`, WIC/software render target), brushes,
//! gradient stop collections, bitmaps, and layers.

use core::ffi::c_void;

use poly_d2d::bitmap::{AlphaMode, Bitmap, InterpolationMode};
use poly_d2d::brush::{Brush, ExtendMode, GradientStop, GradientStops};
use poly_d2d::math::{ColorF, Ellipse, Matrix3x2F, Point2F, RectF, RectU, RoundedRect, SizeF, SizeU};
use poly_d2d::raster::{AntialiasMode, RenderTarget, TextAntialiasMode};
use poly_win32_gui::SpinLock;

use crate::abi::*;
use crate::com::*;
use crate::geom::{dsb_ref, geometry_clone, stroke_of};

#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetDC(hwnd: usize) -> usize;
    fn ReleaseDC(hwnd: usize, hdc: usize) -> i32;
}

#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn SetDIBitsToDevice(
        hdc: usize,
        x_dest: i32,
        y_dest: i32,
        w: u32,
        h: u32,
        x_src: i32,
        y_src: i32,
        start_scan: u32,
        c_lines: u32,
        bits: *const c_void,
        bmi: *const BITMAPINFOHEADER,
        color_use: u32,
    ) -> i32;
}

#[repr(C)]
struct BITMAPINFOHEADER {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

unsafe fn blit_to_dc(hdc: usize, dx: i32, dy: i32, rt: &RenderTarget) {
    if hdc == 0 || rt.width == 0 || rt.height == 0 || rt.pixels.is_empty() {
        return;
    }
    let bmi = BITMAPINFOHEADER {
        bi_size: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
        bi_width: rt.width as i32,
        // Negative height = top-down BGRA8 DIB matching Direct2D's y-down origin.
        bi_height: -(rt.height as i32),
        bi_planes: 1,
        bi_bit_count: 32,
        bi_compression: 0, // BI_RGB
        bi_size_image: rt.pixels.len() as u32,
        bi_x_pels_per_meter: 0,
        bi_y_pels_per_meter: 0,
        bi_clr_used: 0,
        bi_clr_important: 0,
    };
    // SAFETY: `rt.pixels` holds `width * height * 4` bytes; `bmi` is initialized on stack.
    unsafe {
        SetDIBitsToDevice(
            hdc,
            dx,
            dy,
            rt.width,
            rt.height,
            0,
            0,
            0,
            rt.height,
            rt.pixels.as_ptr() as *const c_void,
            &bmi,
            0, // DIB_RGB_COLORS
        );
    }
}

unsafe extern "system" fn qi(this: *mut c_void, riid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: forwarded.
    unsafe { query_interface(this, riid, out) }
}

fn unpack_pt(bits: u64) -> Point2F {
    Point2F::new(f32::from_bits(bits as u32), f32::from_bits((bits >> 32) as u32))
}

fn unpack_size_u(bits: u64) -> SizeU {
    SizeU::new(bits as u32, (bits >> 32) as u32)
}

// ----- ID2D1GradientStopCollection

#[repr(C)]
pub struct StopsObj {
    head: Head,
    factory: *mut c_void,
    pub stops: GradientStops,
    gamma: u32,
}

static STOPS_IIDS: [GUID; 2] = [IID_ID2D1GradientStopCollection, IID_ID2D1Resource];
static STOPS_VTBL: ID2D1GradientStopCollectionVtbl = ID2D1GradientStopCollectionVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    GetFactory: stops_factory,
    GetGradientStopCount: stops_count,
    GetGradientStops: stops_get,
    GetColorInterpolationGamma: stops_gamma,
    GetExtendMode: stops_extend,
};

unsafe fn stops_dtor(h: *mut Head) {
    // SAFETY: last reference.
    unsafe {
        com_release((*(h as *const StopsObj)).factory);
        drop_box::<StopsObj>(h);
    }
}

unsafe extern "system" fn stops_factory(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: live factory.
    unsafe {
        let f = (*(this as *const StopsObj)).factory;
        com_add_ref(f);
        put(out, f);
    }
}
unsafe extern "system" fn stops_count(this: *mut c_void) -> u32 {
    // SAFETY: our object.
    unsafe { (*(this as *const StopsObj)).stops.stops.len() as u32 }
}
unsafe extern "system" fn stops_get(this: *mut c_void, out: *mut GradientStop, count: u32) {
    if out.is_null() || count == 0 {
        return;
    }
    // SAFETY: caller provides `count` stops.
    unsafe {
        let s = &(*(this as *const StopsObj)).stops.stops;
        let n = s.len().min(count as usize);
        for (i, st) in s[..n].iter().enumerate() {
            *out.add(i) = *st;
        }
    }
}
unsafe extern "system" fn stops_gamma(this: *mut c_void) -> u32 {
    // SAFETY: our object.
    unsafe { (*(this as *const StopsObj)).gamma }
}
unsafe extern "system" fn stops_extend(this: *mut c_void) -> u32 {
    // SAFETY: our object.
    unsafe { (*(this as *const StopsObj)).stops.extend_mode as u32 }
}

// ----- ID2D1Bitmap

#[repr(C)]
pub struct BitmapObj {
    head: Head,
    factory: *mut c_void,
    pub bmp: SpinLock<Bitmap>,
}

static BMP_IIDS: [GUID; 3] = [IID_ID2D1Bitmap, IID_ID2D1Image, IID_ID2D1Resource];
static BMP_VTBL: ID2D1BitmapVtbl = ID2D1BitmapVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    GetFactory: bmp_factory,
    GetSize: bmp_size,
    GetPixelSize: bmp_pixel_size,
    GetPixelFormat: bmp_pixel_format,
    GetDpi: bmp_dpi,
    CopyFromBitmap: bmp_copy_from_bitmap,
    CopyFromRenderTarget: crate::stub!(),
    CopyFromMemory: bmp_copy_from_memory,
};

unsafe fn bmp_dtor(h: *mut Head) {
    // SAFETY: last reference.
    unsafe {
        com_release((*(h as *const BitmapObj)).factory);
        drop_box::<BitmapObj>(h);
    }
}

pub fn new_bitmap(factory: *mut c_void, bmp: Bitmap) -> *mut c_void {
    // SAFETY: live factory.
    unsafe { com_add_ref(factory) };
    into_raw(BitmapObj {
        head: Head::new(&BMP_VTBL as *const _ as *const c_void, bmp_dtor, &BMP_IIDS),
        factory,
        bmp: SpinLock::new(bmp),
    }) as *mut c_void
}

unsafe fn bmp_clone(p: *mut c_void) -> Option<Bitmap> {
    if p.is_null() {
        return None;
    }
    // SAFETY: checking vtable pointer.
    unsafe {
        if *(p as *const *const c_void) == &BMP_VTBL as *const _ as *const c_void {
            Some((*(p as *const BitmapObj)).bmp.with(|b| b.clone()))
        } else {
            None
        }
    }
}

unsafe extern "system" fn bmp_factory(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: live factory.
    unsafe {
        let f = (*(this as *const BitmapObj)).factory;
        com_add_ref(f);
        put(out, f);
    }
}
unsafe extern "system" fn bmp_size(this: *mut c_void, out: *mut SizeF) -> *mut SizeF {
    // SAFETY: our bitmap.
    unsafe {
        put_val(out, (*(this as *const BitmapObj)).bmp.with(|b| b.size()));
    }
    out
}
unsafe extern "system" fn bmp_pixel_size(this: *mut c_void, out: *mut SizeU) -> *mut SizeU {
    // SAFETY: our bitmap.
    unsafe {
        put_val(out, (*(this as *const BitmapObj)).bmp.with(|b| b.pixel_size()));
    }
    out
}
unsafe extern "system" fn bmp_pixel_format(this: *mut c_void, out: *mut D2D1_PIXEL_FORMAT) -> *mut D2D1_PIXEL_FORMAT {
    // SAFETY: our bitmap.
    unsafe {
        let alpha = (*(this as *const BitmapObj)).bmp.with(|b| b.alpha_mode as u32);
        put_val(out, D2D1_PIXEL_FORMAT { format: 87, alpha_mode: alpha }); // DXGI_FORMAT_B8G8R8A8_UNORM
    }
    out
}
unsafe extern "system" fn bmp_dpi(this: *mut c_void, x: *mut f32, y: *mut f32) {
    // SAFETY: our bitmap.
    unsafe {
        let (dx, dy) = (*(this as *const BitmapObj)).bmp.with(|b| (b.dpi_x, b.dpi_y));
        put_val(x, dx);
        put_val(y, dy);
    }
}
unsafe extern "system" fn bmp_copy_from_bitmap(
    this: *mut c_void,
    dest_pt: *const (u32, u32),
    src: *mut c_void,
    src_rect: *const RectU,
) -> HRESULT {
    // SAFETY: our bitmap and optional source bitmap.
    unsafe {
        let Some(src_bmp) = bmp_clone(src) else { return E_INVALIDARG };
        let dp = if dest_pt.is_null() { (0, 0) } else { *dest_pt };
        let sr = if src_rect.is_null() { None } else { Some(*src_rect) };
        (*(this as *const BitmapObj)).bmp.with(|b| b.copy_from_bitmap(dp, &src_bmp, sr));
    }
    S_OK
}
unsafe extern "system" fn bmp_copy_from_memory(
    this: *mut c_void,
    dst_rect: *const RectU,
    src_data: *const c_void,
    pitch: u32,
) -> HRESULT {
    if src_data.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller provides `pitch * height` readable bytes.
    unsafe {
        (*(this as *const BitmapObj)).bmp.with(|b| {
            let dr = if dst_rect.is_null() { None } else { Some(*dst_rect) };
            let rows = dr.map_or(b.height, |r| r.bottom.saturating_sub(r.top)) as usize;
            let len = rows.saturating_mul(pitch as usize);
            let src = core::slice::from_raw_parts(src_data as *const u8, len);
            b.copy_from_memory(dr, src, pitch as usize);
        });
    }
    S_OK
}

// ----- Brushes

#[derive(Clone)]
enum BrushKind {
    Solid(ColorF),
    Linear { start: Point2F, end: Point2F, stops: GradientStops, stops_obj: *mut c_void },
    Radial { center: Point2F, offset: Point2F, rx: f32, ry: f32, stops: GradientStops, stops_obj: *mut c_void },
    Bitmap { bmp_obj: *mut c_void, extend_x: ExtendMode, extend_y: ExtendMode, interp: InterpolationMode },
}

// SAFETY: embedded COM pointers are refcounted.
unsafe impl Send for BrushKind {}

#[repr(C)]
pub struct BrushObj {
    head: Head,
    factory: *mut c_void,
    state: SpinLock<(f32, Matrix3x2F, BrushKind)>,
}

static SOLID_IIDS: [GUID; 3] = [IID_ID2D1SolidColorBrush, IID_ID2D1Brush, IID_ID2D1Resource];
static LINEAR_IIDS: [GUID; 3] = [IID_ID2D1LinearGradientBrush, IID_ID2D1Brush, IID_ID2D1Resource];
static RADIAL_IIDS: [GUID; 3] = [IID_ID2D1RadialGradientBrush, IID_ID2D1Brush, IID_ID2D1Resource];
static BBRUSH_IIDS: [GUID; 3] = [IID_ID2D1BitmapBrush, IID_ID2D1Brush, IID_ID2D1Resource];

const BRUSH_BASE_VTBL: ID2D1BrushBaseVtbl = ID2D1BrushBaseVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    GetFactory: br_factory,
    SetOpacity: br_set_opacity,
    SetTransform: br_set_transform,
    GetOpacity: br_get_opacity,
    GetTransform: br_get_transform,
};

static SOLID_VTBL: ID2D1SolidColorBrushVtbl =
    ID2D1SolidColorBrushVtbl { base: BRUSH_BASE_VTBL, SetColor: br_set_color, GetColor: br_get_color };

static LINEAR_VTBL: ID2D1LinearGradientBrushVtbl = ID2D1LinearGradientBrushVtbl {
    base: BRUSH_BASE_VTBL,
    SetStartPoint: br_set_start,
    SetEndPoint: br_set_end,
    GetStartPoint: br_get_start,
    GetEndPoint: br_get_end,
    GetGradientStopCollection: br_get_stops,
};

static RADIAL_VTBL: ID2D1RadialGradientBrushVtbl = ID2D1RadialGradientBrushVtbl {
    base: BRUSH_BASE_VTBL,
    SetCenter: br_set_center,
    SetGradientOriginOffset: br_set_offset,
    SetRadiusX: br_set_rx,
    SetRadiusY: br_set_ry,
    GetCenter: br_get_center,
    GetGradientOriginOffset: br_get_offset,
    GetRadiusX: br_get_rx,
    GetRadiusY: br_get_ry,
    GetGradientStopCollection: br_get_stops,
};

#[repr(C)]
struct BitmapBrushVtbl {
    base: ID2D1BrushBaseVtbl,
    set_ext_x: unsafe extern "system" fn(*mut c_void, u32),
    set_ext_y: unsafe extern "system" fn(*mut c_void, u32),
    set_interp: unsafe extern "system" fn(*mut c_void, u32),
    set_bmp: unsafe extern "system" fn(*mut c_void, *mut c_void),
    get_ext_x: unsafe extern "system" fn(*mut c_void) -> u32,
    get_ext_y: unsafe extern "system" fn(*mut c_void) -> u32,
    get_interp: unsafe extern "system" fn(*mut c_void) -> u32,
    get_bmp: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
}

static BBRUSH_VTBL: BitmapBrushVtbl = BitmapBrushVtbl {
    base: BRUSH_BASE_VTBL,
    set_ext_x: bb_set_ex,
    set_ext_y: bb_set_ey,
    set_interp: bb_set_interp,
    set_bmp: bb_set_bmp,
    get_ext_x: bb_get_ex,
    get_ext_y: bb_get_ey,
    get_interp: bb_get_interp,
    get_bmp: bb_get_bmp,
};

unsafe fn brush_dtor(h: *mut Head) {
    // SAFETY: last reference.
    unsafe {
        let b = &*(h as *const BrushObj);
        b.state.with(|(_, _, k)| match k {
            BrushKind::Linear { stops_obj, .. } | BrushKind::Radial { stops_obj, .. } => com_release(*stops_obj),
            BrushKind::Bitmap { bmp_obj, .. } => com_release(*bmp_obj),
            BrushKind::Solid(_) => {}
        });
        com_release(b.factory);
        drop_box::<BrushObj>(h);
    }
}

unsafe fn resolve_brush(p: *mut c_void, rt_transform: Matrix3x2F) -> Option<Brush> {
    if p.is_null() {
        return None;
    }
    // SAFETY: compare vtable pointer against our brush vtables.
    unsafe {
        let vt = *(p as *const *const c_void);
        let is_ours = vt == &SOLID_VTBL as *const _ as *const c_void
            || vt == &LINEAR_VTBL as *const _ as *const c_void
            || vt == &RADIAL_VTBL as *const _ as *const c_void
            || vt == &BBRUSH_VTBL as *const _ as *const c_void;
        if !is_ours {
            return None;
        }
        let b = &*(p as *const BrushObj);
        Some(b.state.with(|(op, xform, kind)| {
            let combined = xform.multiply(rt_transform);
            let inv = combined.invert().unwrap_or(Matrix3x2F::IDENTITY);
            match kind {
                BrushKind::Solid(c) => Brush::solid(*c, *op),
                BrushKind::Linear { start, end, stops, .. } => Brush::LinearGradient {
                    start: *start,
                    end: *end,
                    stops: stops.clone(),
                    opacity: *op,
                    inv_transform: inv,
                },
                BrushKind::Radial { center, offset, rx, ry, stops, .. } => Brush::RadialGradient {
                    center: *center,
                    offset: *offset,
                    radius_x: *rx,
                    radius_y: *ry,
                    stops: stops.clone(),
                    opacity: *op,
                    inv_transform: inv,
                },
                BrushKind::Bitmap { bmp_obj, extend_x, extend_y, interp } => {
                    let bitmap =
                        bmp_clone(*bmp_obj).unwrap_or_else(|| Bitmap::new(0, 0, 96.0, 96.0, AlphaMode::Premultiplied));
                    Brush::Bitmap {
                        bitmap,
                        extend_x: *extend_x,
                        extend_y: *extend_y,
                        interpolation: *interp,
                        opacity: *op,
                        inv_transform: inv,
                    }
                }
            }
        }))
    }
}

unsafe fn br<'a>(this: *mut c_void) -> &'a BrushObj {
    // SAFETY: our brush object.
    unsafe { &*(this as *const BrushObj) }
}
unsafe extern "system" fn br_factory(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: live factory.
    unsafe {
        let f = br(this).factory;
        com_add_ref(f);
        put(out, f);
    }
}
unsafe extern "system" fn br_set_opacity(this: *mut c_void, op: f32) {
    // SAFETY: our brush.
    unsafe { br(this).state.with(|s| s.0 = op) };
}
unsafe extern "system" fn br_set_transform(this: *mut c_void, m: *const Matrix3x2F) {
    if m.is_null() {
        return;
    }
    // SAFETY: our brush.
    unsafe { br(this).state.with(|s| s.1 = *m) };
}
unsafe extern "system" fn br_get_opacity(this: *mut c_void) -> f32 {
    // SAFETY: our brush.
    unsafe { br(this).state.with(|s| s.0) }
}
unsafe extern "system" fn br_get_transform(this: *mut c_void, out: *mut Matrix3x2F) {
    // SAFETY: our brush.
    unsafe { put_val(out, br(this).state.with(|s| s.1)) };
}
unsafe extern "system" fn br_set_color(this: *mut c_void, c: *const ColorF) {
    if c.is_null() {
        return;
    }
    // SAFETY: our solid brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Solid(col) = &mut s.2 {
                *col = *c;
            }
        });
    }
}
unsafe extern "system" fn br_get_color(this: *mut c_void, out: *mut ColorF) -> *mut ColorF {
    // SAFETY: our solid brush.
    unsafe {
        let col = br(this).state.with(|s| if let BrushKind::Solid(c) = s.2 { c } else { ColorF::TRANSPARENT });
        put_val(out, col);
    }
    out
}
unsafe extern "system" fn br_set_start(this: *mut c_void, pt: u64) {
    // SAFETY: our linear brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Linear { start, .. } = &mut s.2 {
                *start = unpack_pt(pt);
            }
        });
    }
}
unsafe extern "system" fn br_set_end(this: *mut c_void, pt: u64) {
    // SAFETY: our linear brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Linear { end, .. } = &mut s.2 {
                *end = unpack_pt(pt);
            }
        });
    }
}
unsafe extern "system" fn br_get_start(this: *mut c_void, out: *mut Point2F) -> *mut Point2F {
    // SAFETY: our linear brush.
    unsafe {
        let p =
            br(this).state.with(|s| if let BrushKind::Linear { start, .. } = s.2 { start } else { Point2F::default() });
        put_val(out, p);
    }
    out
}
unsafe extern "system" fn br_get_end(this: *mut c_void, out: *mut Point2F) -> *mut Point2F {
    // SAFETY: our linear brush.
    unsafe {
        let p = br(this).state.with(|s| if let BrushKind::Linear { end, .. } = s.2 { end } else { Point2F::default() });
        put_val(out, p);
    }
    out
}
unsafe extern "system" fn br_set_center(this: *mut c_void, pt: u64) {
    // SAFETY: our radial brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Radial { center, .. } = &mut s.2 {
                *center = unpack_pt(pt);
            }
        });
    }
}
unsafe extern "system" fn br_set_offset(this: *mut c_void, pt: u64) {
    // SAFETY: our radial brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Radial { offset, .. } = &mut s.2 {
                *offset = unpack_pt(pt);
            }
        });
    }
}
unsafe extern "system" fn br_set_rx(this: *mut c_void, r: f32) {
    // SAFETY: our radial brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Radial { rx, .. } = &mut s.2 {
                *rx = r;
            }
        });
    }
}
unsafe extern "system" fn br_set_ry(this: *mut c_void, r: f32) {
    // SAFETY: our radial brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Radial { ry, .. } = &mut s.2 {
                *ry = r;
            }
        });
    }
}
unsafe extern "system" fn br_get_center(this: *mut c_void, out: *mut Point2F) -> *mut Point2F {
    // SAFETY: our radial brush.
    unsafe {
        let p = br(this)
            .state
            .with(|s| if let BrushKind::Radial { center, .. } = s.2 { center } else { Point2F::default() });
        put_val(out, p);
    }
    out
}
unsafe extern "system" fn br_get_offset(this: *mut c_void, out: *mut Point2F) -> *mut Point2F {
    // SAFETY: our radial brush.
    unsafe {
        let p = br(this)
            .state
            .with(|s| if let BrushKind::Radial { offset, .. } = s.2 { offset } else { Point2F::default() });
        put_val(out, p);
    }
    out
}
unsafe extern "system" fn br_get_rx(this: *mut c_void) -> f32 {
    // SAFETY: our radial brush.
    unsafe { br(this).state.with(|s| if let BrushKind::Radial { rx, .. } = s.2 { rx } else { 0.0 }) }
}
unsafe extern "system" fn br_get_ry(this: *mut c_void) -> f32 {
    // SAFETY: our radial brush.
    unsafe { br(this).state.with(|s| if let BrushKind::Radial { ry, .. } = s.2 { ry } else { 0.0 }) }
}
unsafe extern "system" fn br_get_stops(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: our gradient brush.
    unsafe {
        let p = br(this).state.with(|s| match s.2 {
            BrushKind::Linear { stops_obj, .. } | BrushKind::Radial { stops_obj, .. } => {
                com_add_ref(stops_obj);
                stops_obj
            }
            _ => core::ptr::null_mut(),
        });
        put(out, p);
    }
}
unsafe extern "system" fn bb_set_ex(this: *mut c_void, v: u32) {
    // SAFETY: our bitmap brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Bitmap { extend_x, .. } = &mut s.2 {
                *extend_x = ExtendMode::from_u32(v);
            }
        });
    }
}
unsafe extern "system" fn bb_set_ey(this: *mut c_void, v: u32) {
    // SAFETY: our bitmap brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Bitmap { extend_y, .. } = &mut s.2 {
                *extend_y = ExtendMode::from_u32(v);
            }
        });
    }
}
unsafe extern "system" fn bb_set_interp(this: *mut c_void, v: u32) {
    // SAFETY: our bitmap brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Bitmap { interp, .. } = &mut s.2 {
                *interp = if v == 0 { InterpolationMode::NearestNeighbor } else { InterpolationMode::Linear };
            }
        });
    }
}
unsafe extern "system" fn bb_set_bmp(this: *mut c_void, bmp: *mut c_void) {
    // SAFETY: our bitmap brush.
    unsafe {
        br(this).state.with(|s| {
            if let BrushKind::Bitmap { bmp_obj, .. } = &mut s.2 {
                com_add_ref(bmp);
                let old = core::mem::replace(bmp_obj, bmp);
                com_release(old);
            }
        });
    }
}
unsafe extern "system" fn bb_get_ex(this: *mut c_void) -> u32 {
    // SAFETY: our bitmap brush.
    unsafe { br(this).state.with(|s| if let BrushKind::Bitmap { extend_x, .. } = s.2 { extend_x as u32 } else { 0 }) }
}
unsafe extern "system" fn bb_get_ey(this: *mut c_void) -> u32 {
    // SAFETY: our bitmap brush.
    unsafe { br(this).state.with(|s| if let BrushKind::Bitmap { extend_y, .. } = s.2 { extend_y as u32 } else { 0 }) }
}
unsafe extern "system" fn bb_get_interp(this: *mut c_void) -> u32 {
    // SAFETY: our bitmap brush.
    unsafe { br(this).state.with(|s| if let BrushKind::Bitmap { interp, .. } = s.2 { interp as u32 } else { 0 }) }
}
unsafe extern "system" fn bb_get_bmp(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: our bitmap brush.
    unsafe {
        let p = br(this).state.with(|s| {
            if let BrushKind::Bitmap { bmp_obj, .. } = s.2 {
                com_add_ref(bmp_obj);
                bmp_obj
            } else {
                core::ptr::null_mut()
            }
        });
        put(out, p);
    }
}

// ----- ID2D1Layer

#[repr(C)]
struct LayerObj {
    head: Head,
    factory: *mut c_void,
    size: SizeF,
}

static LAYER_IIDS: [GUID; 2] = [IID_ID2D1Layer, IID_ID2D1Resource];
static LAYER_VTBL: ID2D1LayerVtbl = ID2D1LayerVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    GetFactory: layer_factory,
    GetSize: layer_size,
};

unsafe fn layer_dtor(h: *mut Head) {
    // SAFETY: last reference.
    unsafe {
        com_release((*(h as *const LayerObj)).factory);
        drop_box::<LayerObj>(h);
    }
}
unsafe extern "system" fn layer_factory(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: live factory.
    unsafe {
        let f = (*(this as *const LayerObj)).factory;
        com_add_ref(f);
        put(out, f);
    }
}
unsafe extern "system" fn layer_size(this: *mut c_void, out: *mut SizeF) -> *mut SizeF {
    // SAFETY: our layer.
    unsafe { put_val(out, (*(this as *const LayerObj)).size) };
    out
}

// ----- Render target

enum TargetKind {
    Hwnd { hwnd: usize },
    DC { hdc: usize, rect: [i32; 4] },
    Memory,
}

struct RtState {
    rt: RenderTarget,
    kind: TargetKind,
    tags: (u64, u64),
    text_params: *mut c_void,
}

// SAFETY: `text_params` is a refcounted COM pointer.
unsafe impl Send for RtState {}

#[repr(C)]
pub struct RenderTargetObj {
    head: Head,
    factory: *mut c_void,
    state: SpinLock<RtState>,
}

static RT_IIDS: [GUID; 2] = [IID_ID2D1RenderTarget, IID_ID2D1Resource];
static HWND_IIDS: [GUID; 3] = [IID_ID2D1HwndRenderTarget, IID_ID2D1RenderTarget, IID_ID2D1Resource];
static DC_IIDS: [GUID; 3] = [IID_ID2D1DCRenderTarget, IID_ID2D1RenderTarget, IID_ID2D1Resource];
static BITMAP_RT_IIDS: [GUID; 3] = [IID_ID2D1BitmapRenderTarget, IID_ID2D1RenderTarget, IID_ID2D1Resource];

const RT_BASE_VTBL: ID2D1RenderTargetVtbl = ID2D1RenderTargetVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    GetFactory: rt_factory,
    CreateBitmap: rt_create_bitmap,
    CreateBitmapFromWicBitmap: crate::stub!(),
    CreateSharedBitmap: crate::stub!(),
    CreateBitmapBrush: rt_create_bitmap_brush,
    CreateSolidColorBrush: rt_create_solid_brush,
    CreateGradientStopCollection: rt_create_stops,
    CreateLinearGradientBrush: rt_create_linear_brush,
    CreateRadialGradientBrush: rt_create_radial_brush,
    CreateCompatibleRenderTarget: rt_create_compat_rt,
    CreateLayer: rt_create_layer,
    CreateMesh: crate::stub!(),
    DrawLine: rt_draw_line,
    DrawRectangle: rt_draw_rect,
    FillRectangle: rt_fill_rect,
    DrawRoundedRectangle: rt_draw_rrect,
    FillRoundedRectangle: rt_fill_rrect,
    DrawEllipse: rt_draw_ellipse,
    FillEllipse: rt_fill_ellipse,
    DrawGeometry: rt_draw_geometry,
    FillGeometry: rt_fill_geometry,
    FillMesh: rt_noop_2,
    FillOpacityMask: rt_noop_mask,
    DrawBitmap: rt_draw_bitmap,
    DrawText: rt_draw_text,
    DrawTextLayout: rt_draw_text_layout,
    DrawGlyphRun: rt_noop_glyph_run,
    SetTransform: rt_set_transform,
    GetTransform: rt_get_transform,
    SetAntialiasMode: rt_set_aa,
    GetAntialiasMode: rt_get_aa,
    SetTextAntialiasMode: rt_set_text_aa,
    GetTextAntialiasMode: rt_get_text_aa,
    SetTextRenderingParams: rt_set_text_params,
    GetTextRenderingParams: rt_get_text_params,
    SetTags: rt_set_tags,
    GetTags: rt_get_tags,
    PushLayer: rt_push_layer,
    PopLayer: rt_pop_layer,
    Flush: rt_flush,
    SaveDrawingState: rt_save_state,
    RestoreDrawingState: rt_restore_state,
    PushAxisAlignedClip: rt_push_clip,
    PopAxisAlignedClip: rt_pop_clip,
    Clear: rt_clear,
    BeginDraw: rt_begin_draw,
    EndDraw: rt_end_draw,
    GetPixelFormat: rt_pixel_format,
    SetDpi: rt_set_dpi,
    GetDpi: rt_get_dpi,
    GetSize: rt_size,
    GetPixelSize: rt_pixel_size,
    GetMaximumBitmapSize: rt_max_bmp_size,
    IsSupported: rt_is_supported,
};

static HWND_VTBL: ID2D1HwndRenderTargetVtbl = ID2D1HwndRenderTargetVtbl {
    base: RT_BASE_VTBL,
    CheckWindowState: hwnd_check_state,
    Resize: hwnd_resize,
    GetHwnd: hwnd_get_hwnd,
};

static DC_VTBL: ID2D1DCRenderTargetVtbl = ID2D1DCRenderTargetVtbl { base: RT_BASE_VTBL, BindDC: dc_bind };

static BITMAP_RT_VTBL: ID2D1BitmapRenderTargetVtbl =
    ID2D1BitmapRenderTargetVtbl { base: RT_BASE_VTBL, GetBitmap: brt_get_bitmap };

static MEM_VTBL: ID2D1RenderTargetVtbl = RT_BASE_VTBL;

unsafe fn rt_dtor(h: *mut Head) {
    // SAFETY: last reference.
    unsafe {
        let r = &*(h as *const RenderTargetObj);
        r.state.with(|s| com_release(s.text_params));
        com_release(r.factory);
        drop_box::<RenderTargetObj>(h);
    }
}

fn make_rt(
    factory: *mut c_void,
    vtbl: *const c_void,
    iids: &'static [GUID],
    width: u32,
    height: u32,
    props: Option<&D2D1_RENDER_TARGET_PROPERTIES>,
    kind: TargetKind,
) -> *mut c_void {
    let (dx, dy, alpha) = match props {
        Some(p) => (
            if p.dpi_x > 0.0 { p.dpi_x } else { 96.0 },
            if p.dpi_y > 0.0 { p.dpi_y } else { 96.0 },
            AlphaMode::from_u32(p.pixel_format.alpha_mode),
        ),
        None => (96.0, 96.0, AlphaMode::Premultiplied),
    };
    let alpha = if alpha == AlphaMode::Unknown { AlphaMode::Premultiplied } else { alpha };
    // SAFETY: live factory.
    unsafe { com_add_ref(factory) };
    into_raw(RenderTargetObj {
        head: Head::new(vtbl, rt_dtor, iids),
        factory,
        state: SpinLock::new(RtState {
            rt: RenderTarget::new(width, height, dx, dy, alpha),
            kind,
            tags: (0, 0),
            text_params: core::ptr::null_mut(),
        }),
    }) as *mut c_void
}

pub fn new_hwnd_target(
    factory: *mut c_void,
    props: Option<&D2D1_RENDER_TARGET_PROPERTIES>,
    hwnd: usize,
    w: u32,
    h: u32,
) -> *mut c_void {
    make_rt(factory, &HWND_VTBL as *const _ as *const c_void, &HWND_IIDS, w, h, props, TargetKind::Hwnd { hwnd })
}

pub fn new_dc_target(factory: *mut c_void, props: Option<&D2D1_RENDER_TARGET_PROPERTIES>) -> *mut c_void {
    make_rt(
        factory,
        &DC_VTBL as *const _ as *const c_void,
        &DC_IIDS,
        0,
        0,
        props,
        TargetKind::DC { hdc: 0, rect: [0; 4] },
    )
}

pub fn new_wic_target(
    factory: *mut c_void,
    props: Option<&D2D1_RENDER_TARGET_PROPERTIES>,
    width: u32,
    height: u32,
) -> *mut c_void {
    make_rt(factory, &MEM_VTBL as *const _ as *const c_void, &RT_IIDS, width, height, props, TargetKind::Memory)
}

unsafe fn rt<'a>(this: *mut c_void) -> &'a RenderTargetObj {
    // SAFETY: our render target object.
    unsafe { &*(this as *const RenderTargetObj) }
}

unsafe extern "system" fn rt_factory(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: live factory.
    unsafe {
        let f = rt(this).factory;
        com_add_ref(f);
        put(out, f);
    }
}

unsafe extern "system" fn rt_create_bitmap(
    this: *mut c_void,
    size_bits: u64,
    src_data: *const c_void,
    pitch: u32,
    props: *const D2D1_BITMAP_PROPERTIES,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let sz = unpack_size_u(size_bits);
    // SAFETY: our render target; caller's optional props and source pixels.
    unsafe {
        put(out, core::ptr::null_mut());
        let (dx, dy, alpha) = if props.is_null() {
            (96.0, 96.0, AlphaMode::Premultiplied)
        } else {
            let p = &*props;
            (p.dpi_x, p.dpi_y, AlphaMode::from_u32(p.pixel_format.alpha_mode))
        };
        let bmp = if src_data.is_null() {
            Bitmap::new(sz.width, sz.height, dx, dy, alpha)
        } else {
            let len = (sz.height as usize).saturating_mul(pitch as usize);
            let src = core::slice::from_raw_parts(src_data as *const u8, len);
            Bitmap::from_memory(sz.width, sz.height, src, pitch as usize, dx, dy, alpha)
        };
        put(out, new_bitmap(rt(this).factory, bmp));
    }
    S_OK
}

unsafe extern "system" fn rt_create_bitmap_brush(
    this: *mut c_void,
    bmp: *mut c_void,
    bb_props: *const D2D1_BITMAP_BRUSH_PROPERTIES,
    br_props: *const D2D1_BRUSH_PROPERTIES,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's optional properties.
    unsafe {
        put(out, core::ptr::null_mut());
        let (op, xf) =
            if br_props.is_null() { (1.0, Matrix3x2F::IDENTITY) } else { ((*br_props).opacity, (*br_props).transform) };
        let (ex, ey, interp) = if bb_props.is_null() {
            (ExtendMode::Clamp, ExtendMode::Clamp, InterpolationMode::Linear)
        } else {
            let p = &*bb_props;
            (
                ExtendMode::from_u32(p.extend_mode_x),
                ExtendMode::from_u32(p.extend_mode_y),
                if p.interpolation_mode == 0 { InterpolationMode::NearestNeighbor } else { InterpolationMode::Linear },
            )
        };
        com_add_ref(bmp);
        let fac = rt(this).factory;
        com_add_ref(fac);
        put(
            out,
            into_raw(BrushObj {
                head: Head::new(&BBRUSH_VTBL as *const _ as *const c_void, brush_dtor, &BBRUSH_IIDS),
                factory: fac,
                state: SpinLock::new((op, xf, BrushKind::Bitmap { bmp_obj: bmp, extend_x: ex, extend_y: ey, interp })),
            }) as *mut c_void,
        );
    }
    S_OK
}

unsafe extern "system" fn rt_create_solid_brush(
    this: *mut c_void,
    color: *const ColorF,
    br_props: *const D2D1_BRUSH_PROPERTIES,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || color.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's color and optional properties.
    unsafe {
        put(out, core::ptr::null_mut());
        let (op, xf) =
            if br_props.is_null() { (1.0, Matrix3x2F::IDENTITY) } else { ((*br_props).opacity, (*br_props).transform) };
        let fac = rt(this).factory;
        com_add_ref(fac);
        put(
            out,
            into_raw(BrushObj {
                head: Head::new(&SOLID_VTBL as *const _ as *const c_void, brush_dtor, &SOLID_IIDS),
                factory: fac,
                state: SpinLock::new((op, xf, BrushKind::Solid(*color))),
            }) as *mut c_void,
        );
    }
    S_OK
}

unsafe extern "system" fn rt_create_stops(
    this: *mut c_void,
    stops: *const GradientStop,
    count: u32,
    gamma: u32,
    extend: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || stops.is_null() || count == 0 {
        return E_INVALIDARG;
    }
    // SAFETY: caller provides `count` stops.
    unsafe {
        put(out, core::ptr::null_mut());
        let sl = core::slice::from_raw_parts(stops, count as usize).to_vec();
        let fac = rt(this).factory;
        com_add_ref(fac);
        put(
            out,
            into_raw(StopsObj {
                head: Head::new(&STOPS_VTBL as *const _ as *const c_void, stops_dtor, &STOPS_IIDS),
                factory: fac,
                stops: GradientStops::new(sl, ExtendMode::from_u32(extend)),
                gamma,
            }) as *mut c_void,
        );
    }
    S_OK
}

unsafe extern "system" fn rt_create_linear_brush(
    this: *mut c_void,
    props: *const D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    br_props: *const D2D1_BRUSH_PROPERTIES,
    stops_obj: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || props.is_null() || stops_obj.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's properties and our stop collection.
    unsafe {
        put(out, core::ptr::null_mut());
        if *(stops_obj as *const *const c_void) != &STOPS_VTBL as *const _ as *const c_void {
            return E_INVALIDARG;
        }
        let (op, xf) =
            if br_props.is_null() { (1.0, Matrix3x2F::IDENTITY) } else { ((*br_props).opacity, (*br_props).transform) };
        let p = *props;
        let stops = (*(stops_obj as *const StopsObj)).stops.clone();
        com_add_ref(stops_obj);
        let fac = rt(this).factory;
        com_add_ref(fac);
        put(
            out,
            into_raw(BrushObj {
                head: Head::new(&LINEAR_VTBL as *const _ as *const c_void, brush_dtor, &LINEAR_IIDS),
                factory: fac,
                state: SpinLock::new((
                    op,
                    xf,
                    BrushKind::Linear { start: p.start_point, end: p.end_point, stops, stops_obj },
                )),
            }) as *mut c_void,
        );
    }
    S_OK
}

unsafe extern "system" fn rt_create_radial_brush(
    this: *mut c_void,
    props: *const D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    br_props: *const D2D1_BRUSH_PROPERTIES,
    stops_obj: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || props.is_null() || stops_obj.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's properties and our stop collection.
    unsafe {
        put(out, core::ptr::null_mut());
        if *(stops_obj as *const *const c_void) != &STOPS_VTBL as *const _ as *const c_void {
            return E_INVALIDARG;
        }
        let (op, xf) =
            if br_props.is_null() { (1.0, Matrix3x2F::IDENTITY) } else { ((*br_props).opacity, (*br_props).transform) };
        let p = *props;
        let stops = (*(stops_obj as *const StopsObj)).stops.clone();
        com_add_ref(stops_obj);
        let fac = rt(this).factory;
        com_add_ref(fac);
        put(
            out,
            into_raw(BrushObj {
                head: Head::new(&RADIAL_VTBL as *const _ as *const c_void, brush_dtor, &RADIAL_IIDS),
                factory: fac,
                state: SpinLock::new((
                    op,
                    xf,
                    BrushKind::Radial {
                        center: p.center,
                        offset: p.gradient_origin_offset,
                        rx: p.radius_x,
                        ry: p.radius_y,
                        stops,
                        stops_obj,
                    },
                )),
            }) as *mut c_void,
        );
    }
    S_OK
}

unsafe extern "system" fn rt_create_compat_rt(
    this: *mut c_void,
    desired_size: *const SizeF,
    desired_px: *const SizeU,
    format: *const D2D1_PIXEL_FORMAT,
    _opts: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our render target and optional parameters.
    unsafe {
        put(out, core::ptr::null_mut());
        let (w, h) = if !desired_px.is_null() {
            ((*desired_px).width, (*desired_px).height)
        } else if !desired_size.is_null() {
            ((*desired_size).width.max(1.0) as u32, (*desired_size).height.max(1.0) as u32)
        } else {
            rt(this).state.with(|s| (s.rt.width, s.rt.height))
        };
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixel_format: if format.is_null() { D2D1_PIXEL_FORMAT { format: 87, alpha_mode: 1 } } else { *format },
            dpi_x: 96.0,
            dpi_y: 96.0,
            ..D2D1_RENDER_TARGET_PROPERTIES::default()
        };
        put(
            out,
            make_rt(
                rt(this).factory,
                &BITMAP_RT_VTBL as *const _ as *const c_void,
                &BITMAP_RT_IIDS,
                w,
                h,
                Some(&props),
                TargetKind::Memory,
            ),
        );
    }
    S_OK
}

unsafe extern "system" fn rt_create_layer(this: *mut c_void, size: *const SizeF, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our render target.
    unsafe {
        put(out, core::ptr::null_mut());
        let sz = if size.is_null() { rt(this).state.with(|s| s.rt.size()) } else { *size };
        let fac = rt(this).factory;
        com_add_ref(fac);
        put(
            out,
            into_raw(LayerObj {
                head: Head::new(&LAYER_VTBL as *const _ as *const c_void, layer_dtor, &LAYER_IIDS),
                factory: fac,
                size: sz,
            }) as *mut c_void,
        );
    }
    S_OK
}

unsafe extern "system" fn rt_draw_line(
    this: *mut c_void,
    p0: u64,
    p1: u64,
    brush: *mut c_void,
    stroke_w: f32,
    style: *mut c_void,
) {
    // SAFETY: our render target, optional brush and stroke style.
    unsafe {
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                s.rt.draw_line(unpack_pt(p0), unpack_pt(p1), &b, stroke_w, stroke_of(style));
            }
        });
    }
}
unsafe extern "system" fn rt_draw_rect(
    this: *mut c_void,
    rect: *const RectF,
    brush: *mut c_void,
    stroke_w: f32,
    style: *mut c_void,
) {
    if rect.is_null() {
        return;
    }
    // SAFETY: our render target.
    unsafe {
        let r = *rect;
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                s.rt.draw_rectangle(r, &b, stroke_w, stroke_of(style));
            }
        });
    }
}
unsafe extern "system" fn rt_fill_rect(this: *mut c_void, rect: *const RectF, brush: *mut c_void) {
    if rect.is_null() {
        return;
    }
    // SAFETY: our render target.
    unsafe {
        let r = *rect;
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                s.rt.fill_rectangle(r, &b);
            }
        });
    }
}
unsafe extern "system" fn rt_draw_rrect(
    this: *mut c_void,
    rr: *const RoundedRect,
    brush: *mut c_void,
    stroke_w: f32,
    style: *mut c_void,
) {
    if rr.is_null() {
        return;
    }
    // SAFETY: our render target.
    unsafe {
        let r = *rr;
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                s.rt.draw_rounded_rectangle(r, &b, stroke_w, stroke_of(style));
            }
        });
    }
}
unsafe extern "system" fn rt_fill_rrect(this: *mut c_void, rr: *const RoundedRect, brush: *mut c_void) {
    if rr.is_null() {
        return;
    }
    // SAFETY: our render target.
    unsafe {
        let r = *rr;
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                s.rt.fill_rounded_rectangle(r, &b);
            }
        });
    }
}
unsafe extern "system" fn rt_draw_ellipse(
    this: *mut c_void,
    e: *const Ellipse,
    brush: *mut c_void,
    stroke_w: f32,
    style: *mut c_void,
) {
    if e.is_null() {
        return;
    }
    // SAFETY: our render target.
    unsafe {
        let el = *e;
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                s.rt.draw_ellipse(el, &b, stroke_w, stroke_of(style));
            }
        });
    }
}
unsafe extern "system" fn rt_fill_ellipse(this: *mut c_void, e: *const Ellipse, brush: *mut c_void) {
    if e.is_null() {
        return;
    }
    // SAFETY: our render target.
    unsafe {
        let el = *e;
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                s.rt.fill_ellipse(el, &b);
            }
        });
    }
}
unsafe extern "system" fn rt_draw_geometry(
    this: *mut c_void,
    geom: *mut c_void,
    brush: *mut c_void,
    stroke_w: f32,
    style: *mut c_void,
) {
    // SAFETY: our render target and geometry.
    unsafe {
        let Some(g) = geometry_clone(geom) else { return };
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                s.rt.draw_geometry(&g, &b, stroke_w, stroke_of(style));
            }
        });
    }
}
unsafe extern "system" fn rt_fill_geometry(
    this: *mut c_void,
    geom: *mut c_void,
    brush: *mut c_void,
    _opacity_brush: *mut c_void,
) {
    // SAFETY: our render target and geometry.
    unsafe {
        let Some(g) = geometry_clone(geom) else { return };
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                s.rt.fill_geometry(&g, &b);
            }
        });
    }
}
unsafe extern "system" fn rt_draw_bitmap(
    this: *mut c_void,
    bmp: *mut c_void,
    dst: *const RectF,
    opacity: f32,
    interp: u32,
    src: *const RectF,
) {
    // SAFETY: our render target and bitmap.
    unsafe {
        let Some(bitmap) = bmp_clone(bmp) else { return };
        let dr = if dst.is_null() { None } else { Some(*dst) };
        let sr = if src.is_null() { None } else { Some(*src) };
        let im = if interp == 0 { InterpolationMode::NearestNeighbor } else { InterpolationMode::Linear };
        rt(this).state.with(|s| s.rt.draw_bitmap(&bitmap, dr, opacity, im, sr));
    }
}
unsafe extern "system" fn rt_draw_text(
    this: *mut c_void,
    string: *const u16,
    len: u32,
    format: *mut c_void,
    rect: *const RectF,
    brush: *mut c_void,
    _opts: u32,
    _measuring: u32,
) {
    if rect.is_null() {
        return;
    }
    // SAFETY: our render target, brush, and caller's UTF-16 string.
    unsafe {
        let r = *rect;
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                crate::text::draw_text(&mut s.rt, string, len, format, r, &b);
            }
        });
    }
}
unsafe extern "system" fn rt_draw_text_layout(
    this: *mut c_void,
    origin: u64,
    layout: *mut c_void,
    brush: *mut c_void,
    _opts: u32,
) {
    let pt = unpack_pt(origin);
    // SAFETY: our render target, brush, and caller's `IDWriteTextLayout`.
    unsafe {
        rt(this).state.with(|s| {
            if let Some(b) = resolve_brush(brush, s.rt.transform) {
                crate::text::draw_text_layout(&mut s.rt, pt.x, pt.y, layout, &b);
            }
        });
    }
}

unsafe extern "system" fn rt_noop_2(_: *mut c_void, _: *mut c_void, _: *mut c_void) {}
unsafe extern "system" fn rt_noop_mask(
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: u32,
    _: *const RectF,
    _: *const RectF,
) {
}
unsafe extern "system" fn rt_noop_glyph_run(_: *mut c_void, _: u64, _: *const c_void, _: *mut c_void, _: u32) {}

unsafe extern "system" fn rt_set_transform(this: *mut c_void, m: *const Matrix3x2F) {
    if m.is_null() {
        return;
    }
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.rt.set_transform(*m)) };
}
unsafe extern "system" fn rt_get_transform(this: *mut c_void, out: *mut Matrix3x2F) {
    // SAFETY: our render target.
    unsafe { put_val(out, rt(this).state.with(|s| s.rt.get_transform())) };
}
unsafe extern "system" fn rt_set_aa(this: *mut c_void, mode: u32) {
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.rt.antialias_mode = AntialiasMode::from_u32(mode)) };
}
unsafe extern "system" fn rt_get_aa(this: *mut c_void) -> u32 {
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.rt.antialias_mode as u32) }
}
unsafe extern "system" fn rt_set_text_aa(this: *mut c_void, mode: u32) {
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.rt.text_antialias_mode = TextAntialiasMode::from_u32(mode)) };
}
unsafe extern "system" fn rt_get_text_aa(this: *mut c_void) -> u32 {
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.rt.text_antialias_mode as u32) }
}
unsafe extern "system" fn rt_set_text_params(this: *mut c_void, params: *mut c_void) {
    // SAFETY: our render target.
    unsafe {
        rt(this).state.with(|s| {
            com_add_ref(params);
            let old = core::mem::replace(&mut s.text_params, params);
            com_release(old);
        });
    }
}
unsafe extern "system" fn rt_get_text_params(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: our render target.
    unsafe {
        let p = rt(this).state.with(|s| {
            com_add_ref(s.text_params);
            s.text_params
        });
        put(out, p);
    }
}
unsafe extern "system" fn rt_set_tags(this: *mut c_void, t1: u64, t2: u64) {
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.tags = (t1, t2)) };
}
unsafe extern "system" fn rt_get_tags(this: *mut c_void, t1: *mut u64, t2: *mut u64) {
    // SAFETY: our render target.
    unsafe {
        let tags = rt(this).state.with(|s| s.tags);
        put_val(t1, tags.0);
        put_val(t2, tags.1);
    }
}
unsafe extern "system" fn rt_push_layer(this: *mut c_void, params: *const D2D1_LAYER_PARAMETERS, _layer: *mut c_void) {
    if params.is_null() {
        return;
    }
    // SAFETY: our render target.
    unsafe {
        let p = *params;
        rt(this).state.with(|s| s.rt.push_layer(p.content_bounds, p.opacity));
    }
}
unsafe extern "system" fn rt_pop_layer(this: *mut c_void) {
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.rt.pop_layer()) };
}
unsafe extern "system" fn rt_flush(_this: *mut c_void, t1: *mut u64, t2: *mut u64) -> HRESULT {
    // SAFETY: outputs optional.
    unsafe {
        put_val(t1, 0u64);
        put_val(t2, 0u64);
    }
    S_OK
}
unsafe extern "system" fn rt_save_state(this: *mut c_void, block: *mut c_void) {
    // SAFETY: our render target and optional drawing state block.
    unsafe {
        let Some(b) = dsb_ref(block) else { return };
        let (desc, params) = rt(this).state.with(|s| {
            com_add_ref(s.text_params);
            (
                D2D1_DRAWING_STATE_DESCRIPTION {
                    antialias_mode: s.rt.antialias_mode as u32,
                    text_antialias_mode: s.rt.text_antialias_mode as u32,
                    tag1: s.tags.0,
                    tag2: s.tags.1,
                    transform: s.rt.transform,
                },
                s.text_params,
            )
        });
        b.state.with(|st| {
            st.0 = desc;
            let old = core::mem::replace(&mut st.1, params);
            com_release(old);
        });
    }
}
unsafe extern "system" fn rt_restore_state(this: *mut c_void, block: *mut c_void) {
    // SAFETY: our render target and optional drawing state block.
    unsafe {
        let Some(b) = dsb_ref(block) else { return };
        let (desc, params) = b.state.with(|st| {
            com_add_ref(st.1);
            (st.0, st.1)
        });
        rt(this).state.with(|s| {
            s.rt.antialias_mode = AntialiasMode::from_u32(desc.antialias_mode);
            s.rt.text_antialias_mode = TextAntialiasMode::from_u32(desc.text_antialias_mode);
            s.tags = (desc.tag1, desc.tag2);
            s.rt.transform = desc.transform;
            let old = core::mem::replace(&mut s.text_params, params);
            com_release(old);
        });
    }
}
unsafe extern "system" fn rt_push_clip(this: *mut c_void, rect: *const RectF, aa: u32) {
    if rect.is_null() {
        return;
    }
    // SAFETY: our render target.
    unsafe {
        let r = *rect;
        rt(this).state.with(|s| s.rt.push_axis_aligned_clip(r, AntialiasMode::from_u32(aa)));
    }
}
unsafe extern "system" fn rt_pop_clip(this: *mut c_void) {
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.rt.pop_axis_aligned_clip()) };
}
unsafe extern "system" fn rt_clear(this: *mut c_void, color: *const ColorF) {
    let c = if color.is_null() {
        ColorF::TRANSPARENT
    } else {
        // SAFETY: caller's color pointer.
        unsafe { *color }
    };
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.rt.clear(c)) };
}
unsafe extern "system" fn rt_begin_draw(this: *mut c_void) {
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.rt.begin_draw()) };
}
unsafe extern "system" fn rt_end_draw(this: *mut c_void, t1: *mut u64, t2: *mut u64) -> HRESULT {
    // SAFETY: our render target; outputs optional.
    unsafe {
        put_val(t1, 0u64);
        put_val(t2, 0u64);
        rt(this).state.with(|s| {
            let res = s.rt.end_draw();
            if res.is_ok() {
                match s.kind {
                    TargetKind::Hwnd { hwnd } if hwnd != 0 => {
                        let hdc = GetDC(hwnd);
                        if hdc != 0 {
                            blit_to_dc(hdc, 0, 0, &s.rt);
                            ReleaseDC(hwnd, hdc);
                        }
                    }
                    TargetKind::DC { hdc, rect } if hdc != 0 => {
                        blit_to_dc(hdc, rect[0], rect[1], &s.rt);
                    }
                    _ => {}
                }
            }
            match res {
                Ok(()) => S_OK,
                Err(hr) => hr,
            }
        })
    }
}
unsafe extern "system" fn rt_pixel_format(this: *mut c_void, out: *mut D2D1_PIXEL_FORMAT) -> *mut D2D1_PIXEL_FORMAT {
    // SAFETY: our render target.
    unsafe {
        let alpha = rt(this).state.with(|s| s.rt.alpha_mode as u32);
        put_val(out, D2D1_PIXEL_FORMAT { format: 87, alpha_mode: alpha });
    }
    out
}
unsafe extern "system" fn rt_set_dpi(this: *mut c_void, x: f32, y: f32) {
    // SAFETY: our render target.
    unsafe { rt(this).state.with(|s| s.rt.set_dpi(x, y)) };
}
unsafe extern "system" fn rt_get_dpi(this: *mut c_void, x: *mut f32, y: *mut f32) {
    // SAFETY: our render target.
    unsafe {
        let (dx, dy) = rt(this).state.with(|s| (s.rt.dpi_x, s.rt.dpi_y));
        put_val(x, dx);
        put_val(y, dy);
    }
}
unsafe extern "system" fn rt_size(this: *mut c_void, out: *mut SizeF) -> *mut SizeF {
    // SAFETY: our render target.
    unsafe { put_val(out, rt(this).state.with(|s| s.rt.size())) };
    out
}
unsafe extern "system" fn rt_pixel_size(this: *mut c_void, out: *mut SizeU) -> *mut SizeU {
    // SAFETY: our render target.
    unsafe { put_val(out, rt(this).state.with(|s| s.rt.pixel_size())) };
    out
}
unsafe extern "system" fn rt_max_bmp_size(_this: *mut c_void) -> u32 {
    16384
}
unsafe extern "system" fn rt_is_supported(_this: *mut c_void, _props: *const D2D1_RENDER_TARGET_PROPERTIES) -> i32 {
    1
}

// ----- Hwnd / DC / BitmapRenderTarget extensions

unsafe extern "system" fn hwnd_check_state(_this: *mut c_void) -> u32 {
    0 // D2D1_WINDOW_STATE_NONE
}
unsafe extern "system" fn hwnd_resize(this: *mut c_void, size: *const SizeU) -> HRESULT {
    if size.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our hwnd render target.
    unsafe {
        let sz = *size;
        rt(this).state.with(|s| s.rt.resize(sz.width, sz.height));
    }
    S_OK
}
unsafe extern "system" fn hwnd_get_hwnd(this: *mut c_void) -> usize {
    // SAFETY: our hwnd render target.
    unsafe { rt(this).state.with(|s| if let TargetKind::Hwnd { hwnd } = s.kind { hwnd } else { 0 }) }
}

unsafe extern "system" fn dc_bind(this: *mut c_void, hdc: usize, rect: *const [i32; 4]) -> HRESULT {
    if rect.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our DC render target.
    unsafe {
        let r = *rect;
        let w = r[2].saturating_sub(r[0]).max(0) as u32;
        let h = r[3].saturating_sub(r[1]).max(0) as u32;
        rt(this).state.with(|s| {
            s.kind = TargetKind::DC { hdc, rect: r };
            s.rt.resize(w, h);
        });
    }
    S_OK
}

unsafe extern "system" fn brt_get_bitmap(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our bitmap render target.
    unsafe {
        let (fac, bmp) = rt(this).state.with(|s| {
            let mut b = Bitmap::new(s.rt.width, s.rt.height, s.rt.dpi_x, s.rt.dpi_y, s.rt.alpha_mode);
            b.pixels.copy_from_slice(&s.rt.pixels);
            (rt(this).factory, b)
        });
        put(out, new_bitmap(fac, bmp));
    }
    S_OK
}
