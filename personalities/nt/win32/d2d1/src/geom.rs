//! COM glue for geometries (`ID2D1RectangleGeometry`,
//! `ID2D1RoundedRectangleGeometry`, `ID2D1EllipseGeometry`,
//! `ID2D1GeometryGroup`, `ID2D1TransformedGeometry`, `ID2D1PathGeometry`,
//! `ID2D1GeometrySink`), `ID2D1StrokeStyle`, and `ID2D1DrawingStateBlock`.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ffi::c_void;

use poly_d2d::geometry::{
    ArcSize, FigureBegin, FigureEnd, FillMode, Geometry, PathCmd, PathFigure, PathGeometry, SweepDirection,
};
use poly_d2d::math::{Ellipse, Matrix3x2F, Point2F, RectF, RoundedRect};
use poly_d2d::stroke::{CapStyle, DashStyle, LineJoin, StrokeStyle};
use poly_win32_gui::SpinLock;

use crate::abi::*;
use crate::com::*;

unsafe extern "system" fn qi(this: *mut c_void, riid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: forwarded.
    unsafe { query_interface(this, riid, out) }
}

fn unpack_pt(bits: u64) -> Point2F {
    Point2F::new(f32::from_bits(bits as u32), f32::from_bits((bits >> 32) as u32))
}

// ----- ID2D1StrokeStyle

#[repr(C)]
pub struct StrokeStyleObj {
    head: Head,
    factory: *mut c_void,
    pub style: StrokeStyle,
}

static STROKE_IIDS: [GUID; 3] = [IID_ID2D1StrokeStyle1, IID_ID2D1StrokeStyle, IID_ID2D1Resource];

static STROKE_VTBL: ID2D1StrokeStyleVtbl = ID2D1StrokeStyleVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    GetFactory: st_get_factory,
    GetStartCap: st_start_cap,
    GetEndCap: st_end_cap,
    GetDashCap: st_dash_cap,
    GetMiterLimit: st_miter,
    GetLineJoin: st_join,
    GetDashOffset: st_dash_offset,
    GetDashStyle: st_dash_style,
    GetDashesCount: st_dash_count,
    GetDashes: st_get_dashes,
};

unsafe fn st_dtor(h: *mut Head) {
    // SAFETY: last reference.
    unsafe {
        com_release((*(h as *const StrokeStyleObj)).factory);
        drop_box::<StrokeStyleObj>(h);
    }
}

pub unsafe fn stroke_of<'a>(p: *mut c_void) -> Option<&'a StrokeStyle> {
    if p.is_null() {
        return None;
    }
    // SAFETY: checking vtable pointer of our stroke style.
    unsafe {
        if *(p as *const *const c_void) != &STROKE_VTBL as *const _ as *const c_void {
            return None;
        }
        Some(&(*(p as *const StrokeStyleObj)).style)
    }
}

pub fn new_stroke_style(
    factory: *mut c_void,
    props: Option<&D2D1_STROKE_STYLE_PROPERTIES>,
    dashes: &[f32],
) -> *mut c_void {
    let style = match props {
        Some(p) => StrokeStyle {
            start_cap: CapStyle::from_u32(p.start_cap),
            end_cap: CapStyle::from_u32(p.end_cap),
            dash_cap: CapStyle::from_u32(p.dash_cap),
            line_join: LineJoin::from_u32(p.line_join),
            miter_limit: if p.miter_limit > 0.0 { p.miter_limit } else { 10.0 },
            dash_style: DashStyle::from_u32(p.dash_style),
            dash_offset: p.dash_offset,
            dashes: dashes.to_vec(),
        },
        None => StrokeStyle::default(),
    };
    // SAFETY: live factory.
    unsafe { com_add_ref(factory) };
    into_raw(StrokeStyleObj {
        head: Head::new(&STROKE_VTBL as *const _ as *const c_void, st_dtor, &STROKE_IIDS),
        factory,
        style,
    }) as *mut c_void
}

unsafe fn st<'a>(this: *mut c_void) -> &'a StrokeStyleObj {
    // SAFETY: our stroke style object.
    unsafe { &*(this as *const StrokeStyleObj) }
}

unsafe extern "system" fn st_get_factory(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: live factory.
    unsafe {
        let f = st(this).factory;
        com_add_ref(f);
        put(out, f);
    }
}
unsafe extern "system" fn st_start_cap(this: *mut c_void) -> u32 {
    // SAFETY: our object.
    unsafe { st(this).style.start_cap as u32 }
}
unsafe extern "system" fn st_end_cap(this: *mut c_void) -> u32 {
    // SAFETY: our object.
    unsafe { st(this).style.end_cap as u32 }
}
unsafe extern "system" fn st_dash_cap(this: *mut c_void) -> u32 {
    // SAFETY: our object.
    unsafe { st(this).style.dash_cap as u32 }
}
unsafe extern "system" fn st_miter(this: *mut c_void) -> f32 {
    // SAFETY: our object.
    unsafe { st(this).style.miter_limit }
}
unsafe extern "system" fn st_join(this: *mut c_void) -> u32 {
    // SAFETY: our object.
    unsafe { st(this).style.line_join as u32 }
}
unsafe extern "system" fn st_dash_offset(this: *mut c_void) -> f32 {
    // SAFETY: our object.
    unsafe { st(this).style.dash_offset }
}
unsafe extern "system" fn st_dash_style(this: *mut c_void) -> u32 {
    // SAFETY: our object.
    unsafe { st(this).style.dash_style as u32 }
}
unsafe extern "system" fn st_dash_count(this: *mut c_void) -> u32 {
    // SAFETY: our object.
    unsafe { st(this).style.dashes.len() as u32 }
}
unsafe extern "system" fn st_get_dashes(this: *mut c_void, out: *mut f32, count: u32) {
    if out.is_null() || count == 0 {
        return;
    }
    // SAFETY: caller provides `count` floats.
    unsafe {
        let src = &st(this).style.dashes;
        let n = src.len().min(count as usize);
        for (i, &v) in src[..n].iter().enumerate() {
            *out.add(i) = v;
        }
    }
}

// ----- Geometries

#[repr(C)]
pub struct GeometryObj {
    head: Head,
    factory: *mut c_void,
    geom: SpinLock<Geometry>,
}

static RECT_IIDS: [GUID; 3] = [IID_ID2D1RectangleGeometry, IID_ID2D1Geometry, IID_ID2D1Resource];
static RRECT_IIDS: [GUID; 3] = [IID_ID2D1RoundedRectangleGeometry, IID_ID2D1Geometry, IID_ID2D1Resource];
static ELLIPSE_IIDS: [GUID; 3] = [IID_ID2D1EllipseGeometry, IID_ID2D1Geometry, IID_ID2D1Resource];
static GROUP_IIDS: [GUID; 3] = [IID_ID2D1GeometryGroup, IID_ID2D1Geometry, IID_ID2D1Resource];
static XFORM_IIDS: [GUID; 3] = [IID_ID2D1TransformedGeometry, IID_ID2D1Geometry, IID_ID2D1Resource];
static PATH_IIDS: [GUID; 4] = [IID_ID2D1PathGeometry1, IID_ID2D1PathGeometry, IID_ID2D1Geometry, IID_ID2D1Resource];

const GEOM_BASE_VTBL: ID2D1GeometryVtbl = ID2D1GeometryVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    GetFactory: g_get_factory,
    GetBounds: g_get_bounds,
    GetWidenedBounds: g_get_widened_bounds,
    StrokeContainsPoint: g_stroke_contains,
    FillContainsPoint: g_fill_contains,
    CompareWithGeometry: crate::stub!(),
    Simplify: crate::stub!(),
    Tessellate: crate::stub!(),
    CombineWithGeometry: crate::stub!(),
    Outline: crate::stub!(),
    ComputeArea: crate::stub!(),
    ComputeLength: g_compute_length,
    ComputePointAtLength: crate::stub!(),
    Widen: crate::stub!(),
};

static RECT_VTBL: ID2D1RectangleGeometryVtbl = ID2D1RectangleGeometryVtbl { base: GEOM_BASE_VTBL, GetRect: g_get_rect };
static RRECT_VTBL: ID2D1RoundedRectangleGeometryVtbl =
    ID2D1RoundedRectangleGeometryVtbl { base: GEOM_BASE_VTBL, GetRoundedRect: g_get_rrect };
static ELLIPSE_VTBL: ID2D1EllipseGeometryVtbl =
    ID2D1EllipseGeometryVtbl { base: GEOM_BASE_VTBL, GetEllipse: g_get_ellipse };
static GROUP_VTBL: ID2D1GeometryVtbl = GEOM_BASE_VTBL;
static XFORM_VTBL: ID2D1GeometryVtbl = GEOM_BASE_VTBL;
static PATH_VTBL: ID2D1PathGeometryVtbl = ID2D1PathGeometryVtbl {
    base: GEOM_BASE_VTBL,
    Open: p_open,
    Stream: crate::stub!(),
    GetSegmentCount: p_seg_count,
    GetFigureCount: p_fig_count,
};

unsafe fn geom_dtor(h: *mut Head) {
    // SAFETY: last reference.
    unsafe {
        com_release((*(h as *const GeometryObj)).factory);
        drop_box::<GeometryObj>(h);
    }
}

pub unsafe fn geometry_clone(p: *mut c_void) -> Option<Geometry> {
    if p.is_null() {
        return None;
    }
    // SAFETY: compare vtable pointer against all our geometry vtables.
    unsafe {
        let vt = *(p as *const *const c_void);
        let is_ours = vt == &RECT_VTBL as *const _ as *const c_void
            || vt == &RRECT_VTBL as *const _ as *const c_void
            || vt == &ELLIPSE_VTBL as *const _ as *const c_void
            || vt == &GROUP_VTBL as *const _ as *const c_void
            || vt == &XFORM_VTBL as *const _ as *const c_void
            || vt == &PATH_VTBL as *const _ as *const c_void;
        if is_ours { Some((*(p as *const GeometryObj)).geom.with(|g| g.clone())) } else { None }
    }
}

fn new_geom(factory: *mut c_void, vtbl: *const c_void, iids: &'static [GUID], geom: Geometry) -> *mut c_void {
    // SAFETY: live factory.
    unsafe { com_add_ref(factory) };
    into_raw(GeometryObj { head: Head::new(vtbl, geom_dtor, iids), factory, geom: SpinLock::new(geom) }) as *mut c_void
}

pub fn new_rect_geometry(factory: *mut c_void, r: RectF) -> *mut c_void {
    new_geom(factory, &RECT_VTBL as *const _ as *const c_void, &RECT_IIDS, Geometry::Rectangle(r))
}
pub fn new_rrect_geometry(factory: *mut c_void, rr: RoundedRect) -> *mut c_void {
    new_geom(factory, &RRECT_VTBL as *const _ as *const c_void, &RRECT_IIDS, Geometry::RoundedRectangle(rr))
}
pub fn new_ellipse_geometry(factory: *mut c_void, e: Ellipse) -> *mut c_void {
    new_geom(factory, &ELLIPSE_VTBL as *const _ as *const c_void, &ELLIPSE_IIDS, Geometry::Ellipse(e))
}
pub fn new_path_geometry(factory: *mut c_void) -> *mut c_void {
    new_geom(factory, &PATH_VTBL as *const _ as *const c_void, &PATH_IIDS, Geometry::Path(PathGeometry::new()))
}
pub fn new_group_geometry(factory: *mut c_void, fill_mode: FillMode, items: Vec<Geometry>) -> *mut c_void {
    new_geom(factory, &GROUP_VTBL as *const _ as *const c_void, &GROUP_IIDS, Geometry::Group { fill_mode, items })
}
pub fn new_transformed_geometry(factory: *mut c_void, inner: Geometry, transform: Matrix3x2F) -> *mut c_void {
    new_geom(
        factory,
        &XFORM_VTBL as *const _ as *const c_void,
        &XFORM_IIDS,
        Geometry::Transformed { inner: Box::new(inner), transform },
    )
}

unsafe fn gobj<'a>(this: *mut c_void) -> &'a GeometryObj {
    // SAFETY: our geometry object.
    unsafe { &*(this as *const GeometryObj) }
}

unsafe extern "system" fn g_get_factory(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: live factory.
    unsafe {
        let f = gobj(this).factory;
        com_add_ref(f);
        put(out, f);
    }
}

unsafe extern "system" fn g_get_bounds(this: *mut c_void, m: *const Matrix3x2F, out: *mut RectF) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's optional matrix and output rect.
    unsafe {
        let xf = if m.is_null() { Matrix3x2F::IDENTITY } else { *m };
        put_val(out, gobj(this).geom.with(|g| g.bounds(xf)));
    }
    S_OK
}

unsafe extern "system" fn g_get_widened_bounds(
    this: *mut c_void,
    stroke_w: f32,
    _style: *mut c_void,
    m: *const Matrix3x2F,
    _tol: f32,
    out: *mut RectF,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's optional matrix and output rect.
    unsafe {
        let xf = if m.is_null() { Matrix3x2F::IDENTITY } else { *m };
        let b = gobj(this).geom.with(|g| g.bounds(xf));
        let pad = stroke_w.max(0.0) * 0.5 * xf.average_scale();
        put_val(out, RectF::new(b.left - pad, b.top - pad, b.right + pad, b.bottom + pad));
    }
    S_OK
}

unsafe extern "system" fn g_stroke_contains(
    this: *mut c_void,
    pt_bits: u64,
    stroke_w: f32,
    style: *mut c_void,
    m: *const Matrix3x2F,
    tol: f32,
    out: *mut i32,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our geometry and optional stroke style.
    unsafe {
        let xf = if m.is_null() { Matrix3x2F::IDENTITY } else { *m };
        let st = stroke_of(style);
        let hit = gobj(this).geom.with(|g| g.stroke_contains_point(unpack_pt(pt_bits), stroke_w, st, xf, tol));
        put_val(out, i32::from(hit));
    }
    S_OK
}

unsafe extern "system" fn g_fill_contains(
    this: *mut c_void,
    pt_bits: u64,
    m: *const Matrix3x2F,
    tol: f32,
    out: *mut i32,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our geometry.
    unsafe {
        let xf = if m.is_null() { Matrix3x2F::IDENTITY } else { *m };
        let hit = gobj(this).geom.with(|g| g.fill_contains_point(unpack_pt(pt_bits), xf, tol));
        put_val(out, i32::from(hit));
    }
    S_OK
}

unsafe extern "system" fn g_compute_length(
    this: *mut c_void,
    m: *const Matrix3x2F,
    tol: f32,
    out: *mut f32,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our geometry.
    unsafe {
        let xf = if m.is_null() { Matrix3x2F::IDENTITY } else { *m };
        put_val(out, gobj(this).geom.with(|g| g.compute_length(xf, tol)));
    }
    S_OK
}

unsafe extern "system" fn g_get_rect(this: *mut c_void, out: *mut RectF) {
    // SAFETY: our rectangle geometry.
    unsafe {
        if let Geometry::Rectangle(r) = gobj(this).geom.with(|g| g.clone()) {
            put_val(out, r);
        }
    }
}
unsafe extern "system" fn g_get_rrect(this: *mut c_void, out: *mut RoundedRect) {
    // SAFETY: our rounded rectangle geometry.
    unsafe {
        if let Geometry::RoundedRectangle(rr) = gobj(this).geom.with(|g| g.clone()) {
            put_val(out, rr);
        }
    }
}
unsafe extern "system" fn g_get_ellipse(this: *mut c_void, out: *mut Ellipse) {
    // SAFETY: our ellipse geometry.
    unsafe {
        if let Geometry::Ellipse(e) = gobj(this).geom.with(|g| g.clone()) {
            put_val(out, e);
        }
    }
}

unsafe extern "system" fn p_seg_count(this: *mut c_void, out: *mut u32) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our path geometry.
    unsafe {
        let n = gobj(this).geom.with(|g| if let Geometry::Path(p) = g { p.segment_count() } else { 0 });
        put_val(out, n);
    }
    S_OK
}

unsafe extern "system" fn p_fig_count(this: *mut c_void, out: *mut u32) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our path geometry.
    unsafe {
        let n = gobj(this).geom.with(|g| if let Geometry::Path(p) = g { p.figure_count() } else { 0 });
        put_val(out, n);
    }
    S_OK
}

// ----- ID2D1GeometrySink

#[repr(C)]
struct SinkObj {
    head: Head,
    owner: *mut c_void,
    path: SpinLock<(PathGeometry, Option<PathFigure>, bool)>,
}

static SINK_IIDS: [GUID; 2] = [IID_ID2D1GeometrySink, IID_ID2D1SimplifiedGeometrySink];

static SINK_VTBL: ID2D1GeometrySinkVtbl = ID2D1GeometrySinkVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    SetFillMode: s_fill_mode,
    SetSegmentFlags: s_seg_flags,
    BeginFigure: s_begin,
    AddLines: s_add_lines,
    AddBeziers: s_add_beziers,
    EndFigure: s_end,
    Close: s_close,
    AddLine: s_add_line,
    AddBezier: s_add_bezier,
    AddQuadraticBezier: s_add_quad,
    AddQuadraticBeziers: s_add_quads,
    AddArc: s_add_arc,
};

unsafe fn sink_dtor(h: *mut Head) {
    // SAFETY: last reference.
    unsafe {
        com_release((*(h as *const SinkObj)).owner);
        drop_box::<SinkObj>(h);
    }
}

unsafe extern "system" fn p_open(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our path geometry.
    unsafe {
        com_add_ref(this);
        put(
            out,
            into_raw(SinkObj {
                head: Head::new(&SINK_VTBL as *const _ as *const c_void, sink_dtor, &SINK_IIDS),
                owner: this,
                path: SpinLock::new((PathGeometry::new(), None, false)),
            }) as *mut c_void,
        );
    }
    S_OK
}

unsafe fn sink<'a>(this: *mut c_void) -> &'a SinkObj {
    // SAFETY: our sink object.
    unsafe { &*(this as *const SinkObj) }
}

unsafe extern "system" fn s_fill_mode(this: *mut c_void, mode: u32) {
    // SAFETY: our sink.
    unsafe {
        sink(this).path.with(|(p, _, closed)| {
            if !*closed {
                p.fill_mode = FillMode::from_u32(mode);
            }
        });
    }
}
unsafe extern "system" fn s_seg_flags(_this: *mut c_void, _flags: u32) {}
unsafe extern "system" fn s_begin(this: *mut c_void, pt_bits: u64, begin: u32) {
    // SAFETY: our sink.
    unsafe {
        sink(this).path.with(|(_, cur, closed)| {
            if !*closed {
                *cur = Some(PathFigure {
                    start: unpack_pt(pt_bits),
                    begin: if begin == 1 { FigureBegin::Hollow } else { FigureBegin::Filled },
                    end: FigureEnd::Open,
                    commands: Vec::new(),
                });
            }
        });
    }
}
unsafe extern "system" fn s_add_lines(this: *mut c_void, pts: *const Point2F, count: u32) {
    if pts.is_null() || count == 0 {
        return;
    }
    // SAFETY: caller provides `count` points.
    unsafe {
        let sl = core::slice::from_raw_parts(pts, count as usize);
        sink(this).path.with(|(_, cur, closed)| {
            if !*closed && let Some(fig) = cur.as_mut() {
                for &p in sl {
                    fig.commands.push(PathCmd::Line(p));
                }
            }
        });
    }
}
unsafe extern "system" fn s_add_beziers(this: *mut c_void, segs: *const D2D1_BEZIER_SEGMENT, count: u32) {
    if segs.is_null() || count == 0 {
        return;
    }
    // SAFETY: caller provides `count` segments.
    unsafe {
        let sl = core::slice::from_raw_parts(segs, count as usize);
        sink(this).path.with(|(_, cur, closed)| {
            if !*closed && let Some(fig) = cur.as_mut() {
                for s in sl {
                    fig.commands.push(PathCmd::Cubic(s.point1, s.point2, s.point3));
                }
            }
        });
    }
}
unsafe extern "system" fn s_end(this: *mut c_void, end: u32) {
    // SAFETY: our sink.
    unsafe {
        sink(this).path.with(|(p, cur, closed)| {
            if !*closed && let Some(mut fig) = cur.take() {
                fig.end = if end == 1 { FigureEnd::Closed } else { FigureEnd::Open };
                p.figures.push(fig);
            }
        });
    }
}
unsafe extern "system" fn s_close(this: *mut c_void) -> HRESULT {
    // SAFETY: our sink and owner path geometry.
    unsafe {
        let s = sink(this);
        let built = s.path.with(|(p, _, closed)| {
            if *closed {
                None
            } else {
                *closed = true;
                Some(p.clone())
            }
        });
        if let Some(pg) = built {
            gobj(s.owner).geom.with(|g| *g = Geometry::Path(pg));
        }
    }
    S_OK
}
unsafe extern "system" fn s_add_line(this: *mut c_void, pt_bits: u64) {
    // SAFETY: our sink.
    unsafe {
        sink(this).path.with(|(_, cur, closed)| {
            if !*closed && let Some(fig) = cur.as_mut() {
                fig.commands.push(PathCmd::Line(unpack_pt(pt_bits)));
            }
        });
    }
}
unsafe extern "system" fn s_add_bezier(this: *mut c_void, seg: *const D2D1_BEZIER_SEGMENT) {
    if seg.is_null() {
        return;
    }
    // SAFETY: caller passes a segment pointer.
    unsafe {
        let s = *seg;
        sink(this).path.with(|(_, cur, closed)| {
            if !*closed && let Some(fig) = cur.as_mut() {
                fig.commands.push(PathCmd::Cubic(s.point1, s.point2, s.point3));
            }
        });
    }
}
unsafe extern "system" fn s_add_quad(this: *mut c_void, seg: *const D2D1_QUADRATIC_BEZIER_SEGMENT) {
    if seg.is_null() {
        return;
    }
    // SAFETY: caller passes a segment pointer.
    unsafe {
        let s = *seg;
        sink(this).path.with(|(_, cur, closed)| {
            if !*closed && let Some(fig) = cur.as_mut() {
                fig.commands.push(PathCmd::Quad(s.point1, s.point2));
            }
        });
    }
}
unsafe extern "system" fn s_add_quads(this: *mut c_void, segs: *const D2D1_QUADRATIC_BEZIER_SEGMENT, count: u32) {
    if segs.is_null() || count == 0 {
        return;
    }
    // SAFETY: caller passes `count` segments.
    unsafe {
        let sl = core::slice::from_raw_parts(segs, count as usize);
        sink(this).path.with(|(_, cur, closed)| {
            if !*closed && let Some(fig) = cur.as_mut() {
                for s in sl {
                    fig.commands.push(PathCmd::Quad(s.point1, s.point2));
                }
            }
        });
    }
}
unsafe extern "system" fn s_add_arc(this: *mut c_void, seg: *const D2D1_ARC_SEGMENT) {
    if seg.is_null() {
        return;
    }
    // SAFETY: caller passes an arc segment pointer.
    unsafe {
        let s = *seg;
        sink(this).path.with(|(_, cur, closed)| {
            if !*closed && let Some(fig) = cur.as_mut() {
                fig.commands.push(PathCmd::Arc {
                    end: s.point,
                    size: (s.size.width, s.size.height),
                    rotation_deg: s.rotation_angle,
                    sweep: if s.sweep_direction == 1 {
                        SweepDirection::Clockwise
                    } else {
                        SweepDirection::CounterClockwise
                    },
                    arc_size: if s.arc_size == 1 { ArcSize::Large } else { ArcSize::Small },
                });
            }
        });
    }
}

// ----- ID2D1DrawingStateBlock

#[repr(C)]
pub struct DrawingStateBlockObj {
    head: Head,
    factory: *mut c_void,
    pub state: SpinLock<(D2D1_DRAWING_STATE_DESCRIPTION, *mut c_void)>,
}

// SAFETY: embedded COM pointer is refcounted.
unsafe impl Send for DrawingStateBlockObj {}

static DSB_IIDS: [GUID; 2] = [IID_ID2D1DrawingStateBlock, IID_ID2D1Resource];

static DSB_VTBL: ID2D1DrawingStateBlockVtbl = ID2D1DrawingStateBlockVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    GetFactory: dsb_get_factory,
    GetDescription: dsb_get_desc,
    SetDescription: dsb_set_desc,
    SetTextRenderingParams: dsb_set_params,
    GetTextRenderingParams: dsb_get_params,
};

unsafe fn dsb_dtor(h: *mut Head) {
    // SAFETY: last reference.
    unsafe {
        let b = &*(h as *const DrawingStateBlockObj);
        b.state.with(|s| com_release(s.1));
        com_release(b.factory);
        drop_box::<DrawingStateBlockObj>(h);
    }
}

pub fn new_drawing_state_block(
    factory: *mut c_void,
    desc: Option<&D2D1_DRAWING_STATE_DESCRIPTION>,
    params: *mut c_void,
) -> *mut c_void {
    let d = desc.copied().unwrap_or(D2D1_DRAWING_STATE_DESCRIPTION {
        antialias_mode: 0,
        text_antialias_mode: 0,
        tag1: 0,
        tag2: 0,
        transform: Matrix3x2F::IDENTITY,
    });
    // SAFETY: live factory and optional params.
    unsafe {
        com_add_ref(factory);
        com_add_ref(params);
    }
    into_raw(DrawingStateBlockObj {
        head: Head::new(&DSB_VTBL as *const _ as *const c_void, dsb_dtor, &DSB_IIDS),
        factory,
        state: SpinLock::new((d, params)),
    }) as *mut c_void
}

pub unsafe fn dsb_ref<'a>(p: *mut c_void) -> Option<&'a DrawingStateBlockObj> {
    if p.is_null() {
        return None;
    }
    // SAFETY: checking vtable pointer.
    unsafe {
        if *(p as *const *const c_void) == &DSB_VTBL as *const _ as *const c_void {
            Some(&*(p as *const DrawingStateBlockObj))
        } else {
            None
        }
    }
}

unsafe extern "system" fn dsb_get_factory(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: live factory.
    unsafe {
        let f = (*(this as *const DrawingStateBlockObj)).factory;
        com_add_ref(f);
        put(out, f);
    }
}
unsafe extern "system" fn dsb_get_desc(this: *mut c_void, out: *mut D2D1_DRAWING_STATE_DESCRIPTION) {
    // SAFETY: our block.
    unsafe {
        let d = (*(this as *const DrawingStateBlockObj)).state.with(|s| s.0);
        put_val(out, d);
    }
}
unsafe extern "system" fn dsb_set_desc(this: *mut c_void, desc: *const D2D1_DRAWING_STATE_DESCRIPTION) {
    if desc.is_null() {
        return;
    }
    // SAFETY: our block.
    unsafe {
        (*(this as *const DrawingStateBlockObj)).state.with(|s| s.0 = *desc);
    }
}
unsafe extern "system" fn dsb_set_params(this: *mut c_void, params: *mut c_void) {
    // SAFETY: our block.
    unsafe {
        (*(this as *const DrawingStateBlockObj)).state.with(|s| {
            com_add_ref(params);
            let old = core::mem::replace(&mut s.1, params);
            com_release(old);
        });
    }
}
unsafe extern "system" fn dsb_get_params(this: *mut c_void, out: *mut *mut c_void) {
    // SAFETY: our block.
    unsafe {
        let p = (*(this as *const DrawingStateBlockObj)).state.with(|s| {
            com_add_ref(s.1);
            s.1
        });
        put(out, p);
    }
}
