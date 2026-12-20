//! COM ABI declarations for Direct2D (`d2d1.h`, `d2d1_1.h`) and the
//! DirectWrite interfaces used by `DrawText` / `DrawTextLayout`.
#![allow(non_snake_case, non_upper_case_globals, dead_code)]

use core::ffi::c_void;

pub type HRESULT = i32;

/// `guiddef.h`.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct GUID {
    pub d1: u32,
    pub d2: u16,
    pub d3: u16,
    pub d4: [u8; 8],
}

macro_rules! guid {
    ($name:ident, $d1:expr, $d2:expr, $d3:expr, $($d4:expr),*) => {
        pub const $name: GUID = GUID { d1: $d1, d2: $d2, d3: $d3, d4: [$($d4),*] };
    };
}

guid!(IID_IUnknown, 0x00000000, 0x0000, 0x0000, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46);
guid!(IID_ID2D1Factory, 0x06152247, 0x6F50, 0x465A, 0x92, 0x45, 0x11, 0x8B, 0xFD, 0x3B, 0x60, 0x07);
guid!(IID_ID2D1Factory1, 0xBB12D362, 0xDAEE, 0x4B9A, 0xAA, 0x1D, 0x14, 0xBA, 0x40, 0x1C, 0xFA, 0x1F);
guid!(IID_ID2D1Resource, 0x2CD90691, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1RenderTarget, 0x2CD90694, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1BitmapRenderTarget, 0x2CD90695, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1HwndRenderTarget, 0x2CD90698, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1DCRenderTarget, 0x1C51BC64, 0xDE61, 0x46FD, 0x98, 0x99, 0x63, 0xA5, 0xD8, 0xF0, 0x39, 0x50);
guid!(IID_ID2D1Brush, 0x2CD906A8, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1SolidColorBrush, 0x2CD906A9, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1BitmapBrush, 0x2CD906AA, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1LinearGradientBrush, 0x2CD906AB, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1RadialGradientBrush, 0x2CD906AC, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1GradientStopCollection, 0x2CD906A7, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1Bitmap, 0xA2296057, 0xEA42, 0x4099, 0x98, 0x3B, 0x53, 0x9F, 0xB6, 0x50, 0x54, 0x26);
guid!(IID_ID2D1Image, 0x65019F75, 0x8DA2, 0x497C, 0xB3, 0x2C, 0xDF, 0xA3, 0x4E, 0x48, 0xED, 0xE6);
guid!(IID_ID2D1Geometry, 0x2CD906A1, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1RectangleGeometry, 0x2CD906A2, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1RoundedRectangleGeometry, 0x2CD906A3, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1EllipseGeometry, 0x2CD906A4, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1GeometryGroup, 0x2CD906A6, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1TransformedGeometry, 0x2CD906BB, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1PathGeometry, 0x2CD906A5, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1PathGeometry1, 0x62BAA2D2, 0xAB54, 0x41B7, 0xB8, 0x72, 0x78, 0x7E, 0x01, 0x06, 0xA4, 0x21);
guid!(IID_ID2D1SimplifiedGeometrySink, 0x2CD9069E, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1GeometrySink, 0x2CD9069F, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1StrokeStyle, 0x2CD9069D, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1StrokeStyle1, 0x10A72A66, 0xE91C, 0x43F4, 0x99, 0x3F, 0xDD, 0xF4, 0xB8, 0x2B, 0x0B, 0x4A);
guid!(IID_ID2D1Layer, 0x2CD9069B, 0x12E2, 0x11DC, 0x9F, 0xED, 0x00, 0x11, 0x43, 0xA0, 0x55, 0xF9);
guid!(IID_ID2D1DrawingStateBlock, 0x28506E39, 0xEBF6, 0x46A1, 0xBB, 0x47, 0xFD, 0x85, 0x56, 0x5A, 0xB9, 0x57);

// DirectWrite IIDs used for interop.
guid!(IID_IDWriteFactory, 0xB859EE5A, 0xD838, 0x4B5B, 0xA2, 0xE8, 0x1A, 0xDC, 0x7D, 0x93, 0xDB, 0x48);
guid!(IID_IDWriteTextRenderer, 0xEF8A8135, 0x5CC6, 0x45FE, 0x88, 0x25, 0xC5, 0xA0, 0x72, 0x4E, 0xB8, 0x19);

// Common D2D1 structs.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_PIXEL_FORMAT {
    pub format: u32,
    pub alpha_mode: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_RENDER_TARGET_PROPERTIES {
    pub kind: u32,
    pub pixel_format: D2D1_PIXEL_FORMAT,
    pub dpi_x: f32,
    pub dpi_y: f32,
    pub usage: u32,
    pub min_level: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_HWND_RENDER_TARGET_PROPERTIES {
    pub hwnd: usize,
    pub pixel_size: poly_d2d::math::SizeU,
    pub present_options: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_BITMAP_PROPERTIES {
    pub pixel_format: D2D1_PIXEL_FORMAT,
    pub dpi_x: f32,
    pub dpi_y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_BRUSH_PROPERTIES {
    pub opacity: f32,
    pub transform: poly_d2d::math::Matrix3x2F,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_BITMAP_BRUSH_PROPERTIES {
    pub extend_mode_x: u32,
    pub extend_mode_y: u32,
    pub interpolation_mode: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
    pub start_point: poly_d2d::math::Point2F,
    pub end_point: poly_d2d::math::Point2F,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
    pub center: poly_d2d::math::Point2F,
    pub gradient_origin_offset: poly_d2d::math::Point2F,
    pub radius_x: f32,
    pub radius_y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_STROKE_STYLE_PROPERTIES {
    pub start_cap: u32,
    pub end_cap: u32,
    pub dash_cap: u32,
    pub line_join: u32,
    pub miter_limit: f32,
    pub dash_style: u32,
    pub dash_offset: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_LAYER_PARAMETERS {
    pub content_bounds: poly_d2d::math::RectF,
    pub geometric_mask: *mut c_void,
    pub mask_antialias_mode: u32,
    pub mask_transform: poly_d2d::math::Matrix3x2F,
    pub opacity: f32,
    pub opacity_brush: *mut c_void,
    pub layer_options: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct D2D1_DRAWING_STATE_DESCRIPTION {
    pub antialias_mode: u32,
    pub text_antialias_mode: u32,
    pub tag1: u64,
    pub tag2: u64,
    pub transform: poly_d2d::math::Matrix3x2F,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct D2D1_BEZIER_SEGMENT {
    pub point1: poly_d2d::math::Point2F,
    pub point2: poly_d2d::math::Point2F,
    pub point3: poly_d2d::math::Point2F,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct D2D1_QUADRATIC_BEZIER_SEGMENT {
    pub point1: poly_d2d::math::Point2F,
    pub point2: poly_d2d::math::Point2F,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct D2D1_ARC_SEGMENT {
    pub point: poly_d2d::math::Point2F,
    pub size: poly_d2d::math::SizeF,
    pub rotation_angle: f32,
    pub sweep_direction: u32,
    pub arc_size: u32,
}

// ----- Vtables

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1Factory1Vtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub ReloadSystemMetrics: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    pub GetDesktopDpi: unsafe extern "system" fn(*mut c_void, *mut f32, *mut f32),
    pub CreateRectangleGeometry:
        unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::RectF, *mut *mut c_void) -> HRESULT,
    pub CreateRoundedRectangleGeometry:
        unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::RoundedRect, *mut *mut c_void) -> HRESULT,
    pub CreateEllipseGeometry:
        unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::Ellipse, *mut *mut c_void) -> HRESULT,
    pub CreateGeometryGroup:
        unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void, u32, *mut *mut c_void) -> HRESULT,
    pub CreateTransformedGeometry: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const poly_d2d::math::Matrix3x2F,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreatePathGeometry: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    pub CreateStrokeStyle: unsafe extern "system" fn(
        *mut c_void,
        *const D2D1_STROKE_STYLE_PROPERTIES,
        *const f32,
        u32,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateDrawingStateBlock: unsafe extern "system" fn(
        *mut c_void,
        *const D2D1_DRAWING_STATE_DESCRIPTION,
        *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateWicBitmapRenderTarget: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const D2D1_RENDER_TARGET_PROPERTIES,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateHwndRenderTarget: unsafe extern "system" fn(
        *mut c_void,
        *const D2D1_RENDER_TARGET_PROPERTIES,
        *const D2D1_HWND_RENDER_TARGET_PROPERTIES,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateDxgiSurfaceRenderTarget: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const D2D1_RENDER_TARGET_PROPERTIES,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateDCRenderTarget:
        unsafe extern "system" fn(*mut c_void, *const D2D1_RENDER_TARGET_PROPERTIES, *mut *mut c_void) -> HRESULT,
    // ID2D1Factory1 methods
    pub CreateDevice: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
    pub CreateStrokeStyle_1: unsafe extern "system" fn(
        *mut c_void,
        *const D2D1_STROKE_STYLE_PROPERTIES,
        *const f32,
        u32,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreatePathGeometry_1: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    pub CreateDrawingStateBlock_1: unsafe extern "system" fn(
        *mut c_void,
        *const D2D1_DRAWING_STATE_DESCRIPTION,
        *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateGdiMetafile: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
    pub RegisterEffectFromStream:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut c_void, *const c_void, u32, *mut c_void) -> HRESULT,
    pub RegisterEffectFromString:
        unsafe extern "system" fn(*mut c_void, *const GUID, *const u16, *const c_void, u32, *mut c_void) -> HRESULT,
    pub UnregisterEffect: unsafe extern "system" fn(*mut c_void, *const GUID) -> HRESULT,
    pub GetRegisteredEffects: unsafe extern "system" fn(*mut c_void, *mut GUID, u32, *mut u32, *mut u32) -> HRESULT,
    pub GetEffectProperties: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1StrokeStyleVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetFactory: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
    pub GetStartCap: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetEndCap: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetDashCap: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetMiterLimit: unsafe extern "system" fn(*mut c_void) -> f32,
    pub GetLineJoin: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetDashOffset: unsafe extern "system" fn(*mut c_void) -> f32,
    pub GetDashStyle: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetDashesCount: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetDashes: unsafe extern "system" fn(*mut c_void, *mut f32, u32),
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1GeometryVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetFactory: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
    pub GetBounds: unsafe extern "system" fn(
        *mut c_void,
        *const poly_d2d::math::Matrix3x2F,
        *mut poly_d2d::math::RectF,
    ) -> HRESULT,
    pub GetWidenedBounds: unsafe extern "system" fn(
        *mut c_void,
        f32,
        *mut c_void,
        *const poly_d2d::math::Matrix3x2F,
        f32,
        *mut poly_d2d::math::RectF,
    ) -> HRESULT,
    pub StrokeContainsPoint: unsafe extern "system" fn(
        *mut c_void,
        u64,
        f32,
        *mut c_void,
        *const poly_d2d::math::Matrix3x2F,
        f32,
        *mut i32,
    ) -> HRESULT,
    pub FillContainsPoint:
        unsafe extern "system" fn(*mut c_void, u64, *const poly_d2d::math::Matrix3x2F, f32, *mut i32) -> HRESULT,
    pub CompareWithGeometry: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const poly_d2d::math::Matrix3x2F,
        f32,
        *mut u32,
    ) -> HRESULT,
    pub Simplify:
        unsafe extern "system" fn(*mut c_void, u32, *const poly_d2d::math::Matrix3x2F, f32, *mut c_void) -> HRESULT,
    pub Tessellate:
        unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::Matrix3x2F, f32, *mut c_void) -> HRESULT,
    pub CombineWithGeometry: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        u32,
        *const poly_d2d::math::Matrix3x2F,
        f32,
        *mut c_void,
    ) -> HRESULT,
    pub Outline: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::Matrix3x2F, f32, *mut c_void) -> HRESULT,
    pub ComputeArea:
        unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::Matrix3x2F, f32, *mut f32) -> HRESULT,
    pub ComputeLength:
        unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::Matrix3x2F, f32, *mut f32) -> HRESULT,
    pub ComputePointAtLength: unsafe extern "system" fn(
        *mut c_void,
        f32,
        *const poly_d2d::math::Matrix3x2F,
        f32,
        *mut poly_d2d::math::Point2F,
        *mut poly_d2d::math::Point2F,
    ) -> HRESULT,
    pub Widen: unsafe extern "system" fn(
        *mut c_void,
        f32,
        *mut c_void,
        *const poly_d2d::math::Matrix3x2F,
        f32,
        *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1RectangleGeometryVtbl {
    pub base: ID2D1GeometryVtbl,
    pub GetRect: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::RectF),
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1RoundedRectangleGeometryVtbl {
    pub base: ID2D1GeometryVtbl,
    pub GetRoundedRect: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::RoundedRect),
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1EllipseGeometryVtbl {
    pub base: ID2D1GeometryVtbl,
    pub GetEllipse: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::Ellipse),
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1PathGeometryVtbl {
    pub base: ID2D1GeometryVtbl,
    pub Open: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    pub Stream: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    pub GetSegmentCount: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    pub GetFigureCount: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1GeometrySinkVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub SetFillMode: unsafe extern "system" fn(*mut c_void, u32),
    pub SetSegmentFlags: unsafe extern "system" fn(*mut c_void, u32),
    pub BeginFigure: unsafe extern "system" fn(*mut c_void, u64, u32),
    pub AddLines: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::Point2F, u32),
    pub AddBeziers: unsafe extern "system" fn(*mut c_void, *const D2D1_BEZIER_SEGMENT, u32),
    pub EndFigure: unsafe extern "system" fn(*mut c_void, u32),
    pub Close: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    pub AddLine: unsafe extern "system" fn(*mut c_void, u64),
    pub AddBezier: unsafe extern "system" fn(*mut c_void, *const D2D1_BEZIER_SEGMENT),
    pub AddQuadraticBezier: unsafe extern "system" fn(*mut c_void, *const D2D1_QUADRATIC_BEZIER_SEGMENT),
    pub AddQuadraticBeziers: unsafe extern "system" fn(*mut c_void, *const D2D1_QUADRATIC_BEZIER_SEGMENT, u32),
    pub AddArc: unsafe extern "system" fn(*mut c_void, *const D2D1_ARC_SEGMENT),
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1DrawingStateBlockVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetFactory: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
    pub GetDescription: unsafe extern "system" fn(*mut c_void, *mut D2D1_DRAWING_STATE_DESCRIPTION),
    pub SetDescription: unsafe extern "system" fn(*mut c_void, *const D2D1_DRAWING_STATE_DESCRIPTION),
    pub SetTextRenderingParams: unsafe extern "system" fn(*mut c_void, *mut c_void),
    pub GetTextRenderingParams: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1BrushBaseVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetFactory: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
    pub SetOpacity: unsafe extern "system" fn(*mut c_void, f32),
    pub SetTransform: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::Matrix3x2F),
    pub GetOpacity: unsafe extern "system" fn(*mut c_void) -> f32,
    pub GetTransform: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::Matrix3x2F),
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1SolidColorBrushVtbl {
    pub base: ID2D1BrushBaseVtbl,
    pub SetColor: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::ColorF),
    pub GetColor: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::ColorF) -> *mut poly_d2d::math::ColorF,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1LinearGradientBrushVtbl {
    pub base: ID2D1BrushBaseVtbl,
    pub SetStartPoint: unsafe extern "system" fn(*mut c_void, u64),
    pub SetEndPoint: unsafe extern "system" fn(*mut c_void, u64),
    pub GetStartPoint:
        unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::Point2F) -> *mut poly_d2d::math::Point2F,
    pub GetEndPoint:
        unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::Point2F) -> *mut poly_d2d::math::Point2F,
    pub GetGradientStopCollection: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1RadialGradientBrushVtbl {
    pub base: ID2D1BrushBaseVtbl,
    pub SetCenter: unsafe extern "system" fn(*mut c_void, u64),
    pub SetGradientOriginOffset: unsafe extern "system" fn(*mut c_void, u64),
    pub SetRadiusX: unsafe extern "system" fn(*mut c_void, f32),
    pub SetRadiusY: unsafe extern "system" fn(*mut c_void, f32),
    pub GetCenter: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::Point2F) -> *mut poly_d2d::math::Point2F,
    pub GetGradientOriginOffset:
        unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::Point2F) -> *mut poly_d2d::math::Point2F,
    pub GetRadiusX: unsafe extern "system" fn(*mut c_void) -> f32,
    pub GetRadiusY: unsafe extern "system" fn(*mut c_void) -> f32,
    pub GetGradientStopCollection: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1GradientStopCollectionVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetFactory: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
    pub GetGradientStopCount: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetGradientStops: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::brush::GradientStop, u32),
    pub GetColorInterpolationGamma: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetExtendMode: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1BitmapVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetFactory: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
    pub GetSize: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::SizeF) -> *mut poly_d2d::math::SizeF,
    pub GetPixelSize: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::SizeU) -> *mut poly_d2d::math::SizeU,
    pub GetPixelFormat: unsafe extern "system" fn(*mut c_void, *mut D2D1_PIXEL_FORMAT) -> *mut D2D1_PIXEL_FORMAT,
    pub GetDpi: unsafe extern "system" fn(*mut c_void, *mut f32, *mut f32),
    pub CopyFromBitmap:
        unsafe extern "system" fn(*mut c_void, *const (u32, u32), *mut c_void, *const poly_d2d::math::RectU) -> HRESULT,
    pub CopyFromRenderTarget:
        unsafe extern "system" fn(*mut c_void, *const (u32, u32), *mut c_void, *const poly_d2d::math::RectU) -> HRESULT,
    pub CopyFromMemory:
        unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::RectU, *const c_void, u32) -> HRESULT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1LayerVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetFactory: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
    pub GetSize: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::SizeF) -> *mut poly_d2d::math::SizeF,
}

/// `ID2D1RenderTarget` (57 slots, `d2d1.h`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1RenderTargetVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetFactory: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
    pub CreateBitmap: unsafe extern "system" fn(
        *mut c_void,
        u64,
        *const c_void,
        u32,
        *const D2D1_BITMAP_PROPERTIES,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateBitmapFromWicBitmap:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *const D2D1_BITMAP_PROPERTIES, *mut *mut c_void) -> HRESULT,
    pub CreateSharedBitmap: unsafe extern "system" fn(
        *mut c_void,
        *const GUID,
        *mut c_void,
        *const D2D1_BITMAP_PROPERTIES,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateBitmapBrush: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const D2D1_BITMAP_BRUSH_PROPERTIES,
        *const D2D1_BRUSH_PROPERTIES,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateSolidColorBrush: unsafe extern "system" fn(
        *mut c_void,
        *const poly_d2d::math::ColorF,
        *const D2D1_BRUSH_PROPERTIES,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateGradientStopCollection: unsafe extern "system" fn(
        *mut c_void,
        *const poly_d2d::brush::GradientStop,
        u32,
        u32,
        u32,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateLinearGradientBrush: unsafe extern "system" fn(
        *mut c_void,
        *const D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
        *const D2D1_BRUSH_PROPERTIES,
        *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateRadialGradientBrush: unsafe extern "system" fn(
        *mut c_void,
        *const D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
        *const D2D1_BRUSH_PROPERTIES,
        *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateCompatibleRenderTarget: unsafe extern "system" fn(
        *mut c_void,
        *const poly_d2d::math::SizeF,
        *const poly_d2d::math::SizeU,
        *const D2D1_PIXEL_FORMAT,
        u32,
        *mut *mut c_void,
    ) -> HRESULT,
    pub CreateLayer: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::SizeF, *mut *mut c_void) -> HRESULT,
    pub CreateMesh: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    pub DrawLine: unsafe extern "system" fn(*mut c_void, u64, u64, *mut c_void, f32, *mut c_void),
    pub DrawRectangle:
        unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::RectF, *mut c_void, f32, *mut c_void),
    pub FillRectangle: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::RectF, *mut c_void),
    pub DrawRoundedRectangle:
        unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::RoundedRect, *mut c_void, f32, *mut c_void),
    pub FillRoundedRectangle: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::RoundedRect, *mut c_void),
    pub DrawEllipse:
        unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::Ellipse, *mut c_void, f32, *mut c_void),
    pub FillEllipse: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::Ellipse, *mut c_void),
    pub DrawGeometry: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, f32, *mut c_void),
    pub FillGeometry: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void),
    pub FillMesh: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void),
    pub FillOpacityMask: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *mut c_void,
        u32,
        *const poly_d2d::math::RectF,
        *const poly_d2d::math::RectF,
    ),
    pub DrawBitmap: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const poly_d2d::math::RectF,
        f32,
        u32,
        *const poly_d2d::math::RectF,
    ),
    pub DrawText: unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        u32,
        *mut c_void,
        *const poly_d2d::math::RectF,
        *mut c_void,
        u32,
        u32,
    ),
    pub DrawTextLayout: unsafe extern "system" fn(*mut c_void, u64, *mut c_void, *mut c_void, u32),
    pub DrawGlyphRun: unsafe extern "system" fn(*mut c_void, u64, *const c_void, *mut c_void, u32),
    pub SetTransform: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::Matrix3x2F),
    pub GetTransform: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::Matrix3x2F),
    pub SetAntialiasMode: unsafe extern "system" fn(*mut c_void, u32),
    pub GetAntialiasMode: unsafe extern "system" fn(*mut c_void) -> u32,
    pub SetTextAntialiasMode: unsafe extern "system" fn(*mut c_void, u32),
    pub GetTextAntialiasMode: unsafe extern "system" fn(*mut c_void) -> u32,
    pub SetTextRenderingParams: unsafe extern "system" fn(*mut c_void, *mut c_void),
    pub GetTextRenderingParams: unsafe extern "system" fn(*mut c_void, *mut *mut c_void),
    pub SetTags: unsafe extern "system" fn(*mut c_void, u64, u64),
    pub GetTags: unsafe extern "system" fn(*mut c_void, *mut u64, *mut u64),
    pub PushLayer: unsafe extern "system" fn(*mut c_void, *const D2D1_LAYER_PARAMETERS, *mut c_void),
    pub PopLayer: unsafe extern "system" fn(*mut c_void),
    pub Flush: unsafe extern "system" fn(*mut c_void, *mut u64, *mut u64) -> HRESULT,
    pub SaveDrawingState: unsafe extern "system" fn(*mut c_void, *mut c_void),
    pub RestoreDrawingState: unsafe extern "system" fn(*mut c_void, *mut c_void),
    pub PushAxisAlignedClip: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::RectF, u32),
    pub PopAxisAlignedClip: unsafe extern "system" fn(*mut c_void),
    pub Clear: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::ColorF),
    pub BeginDraw: unsafe extern "system" fn(*mut c_void),
    pub EndDraw: unsafe extern "system" fn(*mut c_void, *mut u64, *mut u64) -> HRESULT,
    pub GetPixelFormat: unsafe extern "system" fn(*mut c_void, *mut D2D1_PIXEL_FORMAT) -> *mut D2D1_PIXEL_FORMAT,
    pub SetDpi: unsafe extern "system" fn(*mut c_void, f32, f32),
    pub GetDpi: unsafe extern "system" fn(*mut c_void, *mut f32, *mut f32),
    pub GetSize: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::SizeF) -> *mut poly_d2d::math::SizeF,
    pub GetPixelSize: unsafe extern "system" fn(*mut c_void, *mut poly_d2d::math::SizeU) -> *mut poly_d2d::math::SizeU,
    pub GetMaximumBitmapSize: unsafe extern "system" fn(*mut c_void) -> u32,
    pub IsSupported: unsafe extern "system" fn(*mut c_void, *const D2D1_RENDER_TARGET_PROPERTIES) -> i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1HwndRenderTargetVtbl {
    pub base: ID2D1RenderTargetVtbl,
    pub CheckWindowState: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Resize: unsafe extern "system" fn(*mut c_void, *const poly_d2d::math::SizeU) -> HRESULT,
    pub GetHwnd: unsafe extern "system" fn(*mut c_void) -> usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1DCRenderTargetVtbl {
    pub base: ID2D1RenderTargetVtbl,
    pub BindDC: unsafe extern "system" fn(*mut c_void, usize, *const [i32; 4]) -> HRESULT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ID2D1BitmapRenderTargetVtbl {
    pub base: ID2D1RenderTargetVtbl,
    pub GetBitmap: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

/// Minimal `IDWriteTextRenderer` vtable handed to `IDWriteTextLayout::Draw`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IDWriteTextRendererVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub IsPixelSnappingDisabled: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i32) -> HRESULT,
    pub GetCurrentTransform:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut poly_d2d::math::Matrix3x2F) -> HRESULT,
    pub GetPixelsPerDip: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut f32) -> HRESULT,
    pub DrawGlyphRun: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        f32,
        f32,
        u32,
        *const c_void,
        *const c_void,
        *mut c_void,
    ) -> HRESULT,
    pub DrawUnderline:
        unsafe extern "system" fn(*mut c_void, *mut c_void, f32, f32, *const c_void, *mut c_void) -> HRESULT,
    pub DrawStrikethrough:
        unsafe extern "system" fn(*mut c_void, *mut c_void, f32, f32, *const c_void, *mut c_void) -> HRESULT,
    pub DrawInlineObject:
        unsafe extern "system" fn(*mut c_void, *mut c_void, f32, f32, *mut c_void, i32, i32, *mut c_void) -> HRESULT,
}

/// Subset of `IDWriteFactory` vtable needed for `DrawText` and `DrawGlyphRun`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IDWriteFactoryVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub _pad: [*const c_void; 15], // slots 3..=17
    pub CreateTextLayout:
        unsafe extern "system" fn(*mut c_void, *const u16, u32, *mut c_void, f32, f32, *mut *mut c_void) -> HRESULT,
    pub _pad2: [*const c_void; 4], // slots 19..=22
    pub CreateGlyphRunAnalysis: unsafe extern "system" fn(
        *mut c_void,
        *const c_void,
        f32,
        *const poly_d2d::math::Matrix3x2F,
        u32,
        u32,
        f32,
        f32,
        *mut *mut c_void,
    ) -> HRESULT,
}

/// `IDWriteGlyphRunAnalysis` vtable.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IDWriteGlyphRunAnalysisVtbl {
    pub QueryInterface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "system" fn(*mut c_void) -> u32,
    pub Release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub GetAlphaTextureBounds: unsafe extern "system" fn(*mut c_void, u32, *mut [i32; 4]) -> HRESULT,
    pub CreateAlphaTexture: unsafe extern "system" fn(*mut c_void, u32, *const [i32; 4], *mut u8, u32) -> HRESULT,
    pub GetAlphaBlendParams:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut f32, *mut f32, *mut f32) -> HRESULT,
}
