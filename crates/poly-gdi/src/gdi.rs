//! A process's GDI: its objects (DCs, bitmaps, brushes, pens, fonts,
//! regions), their handles, and the drawing calls of the first slice
//! (`specs/windows/gdi32.dll/`). `gdi32.dll` keeps one [`Gdi`] behind a lock
//! and maps each export onto a method; errors come back as the Win32 code
//! the export sets (0: none).

use crate::bitmap::{Bitmap, Rgb, Storage, rop3};
use crate::font::{Face, TextMetric};
use crate::fontmap::{self, LogFont};
use crate::fonttab::{self, FontTable};
use crate::outline::{FaceStyle, FontFiles, Outline, Src as FontSrc, Typeface};
pub use crate::region::Rect;
use crate::region::{COMPLEXREGION, NULLREGION, RGN_AND, RGN_COPY, Region, SIMPLEREGION};
use crate::shapes::{self, MM_ANISOTROPIC, MM_ISOTROPIC, MM_TEXT};
use crate::xform::{GM_ADVANCED, GM_COMPATIBLE, Xform};
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use poly_font::GlyphCache;

// Object types (`wingdi.h`).
pub const OBJ_PEN: u32 = 1;
/// `sizeof(BITMAP)` for pointers of `ptr` bytes: five `LONG`s and two `WORD`s (20 bytes), then
/// `bmBits` at its alignment.
pub const fn bitmap_size(ptr: usize) -> usize {
    if ptr == 4 { 24 } else { 32 }
}

/// `sizeof(DIBSECTION)`: a `BITMAP`, a `BITMAPINFOHEADER` (40), `dsBitfields[3]` (12), `dshSection`
/// (a handle, aligned) and `dsOffset` (a `DWORD`, padded to the alignment).
pub const fn dibsection_size(ptr: usize) -> usize {
    if ptr == 4 { 84 } else { 104 }
}

pub const OBJ_BRUSH: u32 = 2;
pub const OBJ_DC: u32 = 3;
pub const OBJ_PAL: u32 = 5;
pub const OBJ_FONT: u32 = 6;
pub const OBJ_BITMAP: u32 = 7;
pub const OBJ_REGION: u32 = 8;
pub const OBJ_MEMDC: u32 = 10;

pub const ERROR_INVALID_HANDLE: u32 = 6;
pub const ERROR_INVALID_PARAMETER: u32 = 87;
pub const CLR_INVALID: u32 = 0xFFFF_FFFF;
/// `SetStretchBltMode` modes (wingdi.h): `BLACKONWHITE` .. `HALFTONE`.
pub const BLACKONWHITE: i32 = 1;
pub const HALFTONE: i32 = 4;

/// `ExtTextOutW` options (`wingdi.h`).
pub const ETO_OPAQUE: u32 = 0x0002;
pub const ETO_CLIPPED: u32 = 0x0004;
pub const ETO_GLYPH_INDEX: u32 = 0x0010;
pub const ETO_RTLREADING: u32 = 0x0080;
pub const ETO_NUMERICSLOCAL: u32 = 0x0400;
pub const ETO_NUMERICSLATIN: u32 = 0x0800;
pub const ETO_IGNORELANGUAGE: u32 = 0x1000;
pub const ETO_PDY: u32 = 0x2000;
pub const ETO_REVERSE_INDEX_MAP: u32 = 0x1_0000;
/// Every option `wingdi.h` defines (`ExtTextOutW.yaml`, option_bits).
pub const ETO_DEFINED: u32 = ETO_OPAQUE
    | ETO_CLIPPED
    | ETO_GLYPH_INDEX
    | ETO_RTLREADING
    | ETO_NUMERICSLOCAL
    | ETO_NUMERICSLATIN
    | ETO_IGNORELANGUAGE
    | ETO_PDY
    | ETO_REVERSE_INDEX_MAP;

/// Why `ExtTextOutW` drew nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextOutError {
    /// Not a DC: the only failure with an error code
    /// (`ERROR_INVALID_HANDLE`).
    BadDc,
    /// Options the call cannot have; no error code.
    Refused,
}

/// Where the reference point of a text lies in its cell, from the bits of
/// `SetTextAlign`'s value (`ExtTextOutW.yaml`, alignment): of the
/// horizontal bits (mask 6) 2 alone and 4 alone are the right edge and 6
/// the centre; of the vertical ones (mask 24) 8 alone is the bottom and 16
/// or 24 the baseline. The other bits do not move the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextAlign {
    pub horizontal: HAlign,
    pub vertical: VAlign,
    /// `TA_UPDATECP`: the current position is the reference point.
    pub update_cp: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HAlign {
    Left,
    Right,
    Center,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VAlign {
    Top,
    Bottom,
    Baseline,
}

impl TextAlign {
    pub fn from_bits(align: u32) -> TextAlign {
        TextAlign {
            horizontal: match align & TA_CENTER {
                0 => HAlign::Left,
                TA_CENTER => HAlign::Center,
                _ => HAlign::Right,
            },
            vertical: match align & TA_BASELINE {
                0 => VAlign::Top,
                TA_BOTTOM => VAlign::Bottom,
                _ => VAlign::Baseline,
            },
            update_cp: align & TA_UPDATECP != 0,
        }
    }

    /// The first origin of a text `width` long (the sum of `lpDx`, which
    /// may be zero or negative) for the reference `x`: a centred text with
    /// an odd width has its extra pixel on the left.
    pub fn first_origin(self, x: i32, width: i32) -> i32 {
        match self.horizontal {
            HAlign::Left => x,
            HAlign::Right => x.wrapping_sub(width),
            HAlign::Center => (2 * i64::from(x) - i64::from(width)).div_euclid(2) as i32,
        }
    }

    /// Where `TA_UPDATECP` leaves the current position's x: the other end
    /// of the text; a centred text does not move it.
    pub fn end_x(self, x: i32, width: i32) -> i32 {
        match self.horizontal {
            HAlign::Left => x.wrapping_add(width),
            HAlign::Right => x.wrapping_sub(width),
            HAlign::Center => x,
        }
    }
}

/// The columns of the background of text drawn with `lpDx` in OPAQUE mode
/// (`ExtTextOutW.yaml`, dx_cell): from the first origin to the first origin
/// plus the sum where the sum is positive, widened to hold the ink of
/// every glyph (`ink`: the leftmost ink column and the column after the
/// rightmost one).
pub fn dx_cell_columns(first_origin: i32, sum: i32, ink: Option<(i32, i32)>) -> (i32, i32) {
    let (mut left, mut right) = (first_origin, first_origin.saturating_add(sum.max(0)));
    if let Some((l, r)) = ink {
        left = left.min(l);
        right = right.max(r);
    }
    (left, right)
}

/// What `GetTextExtentExPointW` got as its DC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DcArg {
    Null,
    /// A handle that is not a DC.
    NotDc,
    Dc,
}

/// What `GetTextExtentExPointW` does before it measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtentExCheck {
    /// FALSE and no output written, with the error code if there is one.
    Fail(Option<u32>),
    /// TRUE: the size is 0x0, the fit 0, `alpDx` is not touched.
    Empty,
    Measure,
}

/// `GetTextExtentExPointW`'s checks in their order
/// (`GetTextExtentExPointW.yaml`, order): the DC (only a handle that is
/// not a DC sets an error code) and `lpSize`; a NULL string is an empty
/// string whatever the count and the maximum are; a count of 0; a negative
/// count; a negative maximum, which only counts when `lpnFit` is given.
pub fn extent_ex_check(
    dc: DcArg,
    null_size: bool,
    null_text: bool,
    count: i32,
    max: i32,
    wants_fit: bool,
) -> ExtentExCheck {
    match dc {
        DcArg::Null => return ExtentExCheck::Fail(None),
        DcArg::NotDc => return ExtentExCheck::Fail(Some(ERROR_INVALID_HANDLE)),
        DcArg::Dc => {}
    }
    if null_size {
        ExtentExCheck::Fail(None)
    } else if null_text || count == 0 {
        ExtentExCheck::Empty
    } else if count < 0 || (wants_fit && max < 0) {
        ExtentExCheck::Fail(None)
    } else {
        ExtentExCheck::Measure
    }
}

/// The fit and how many `alpDx` entries `GetTextExtentExPointW` writes
/// for the running extents of a string: with `lpnFit` the characters
/// whose running extent is at most the maximum, and only those entries;
/// without it the maximum plays no part and every entry is written.
pub fn extent_ex_fit(running: &[i32], max: i32, wants_fit: bool) -> (usize, usize) {
    let fit = running.iter().take_while(|&&w| w <= max).count();
    (fit, if wants_fit { fit } else { running.len() })
}

/// Whether `ExtTextOutW` takes `options` (`ExtTextOutW.yaml`, option_bits
/// and pdy): `ETO_PDY` needs an `lpDx` array; a bit `wingdi.h` does not
/// define is ignored, unless `ETO_GLYPH_INDEX` or `ETO_IGNORELANGUAGE` is
/// set too.
pub fn eto_options_ok(options: u32, has_dx: bool) -> bool {
    if options & ETO_PDY != 0 && !has_dx {
        return false;
    }
    options & !ETO_DEFINED == 0 || options & (ETO_GLYPH_INDEX | ETO_IGNORELANGUAGE) == 0
}

pub const TRANSPARENT: i32 = 1;
pub const OPAQUE: i32 = 2;

// Text alignment.
pub const TA_UPDATECP: u32 = 1;
pub const TA_RIGHT: u32 = 2;
pub const TA_CENTER: u32 = 6;
pub const TA_BOTTOM: u32 = 8;
pub const TA_BASELINE: u32 = 24;

// Brush styles.
pub const BS_SOLID: u32 = 0;
pub const BS_NULL: u32 = 1;
/// `BS_HATCHED`, `BS_PATTERN`, `BS_DIBPATTERNPT` (wingdi.h).
pub const BS_HATCHED: u32 = 2;
pub const BS_PATTERN: u32 = 3;
pub const BS_DIBPATTERNPT: u32 = 6;
// Pen styles.
pub const PS_NULL: u32 = 5;

/// `GetRandomRgn`'s system region (`wingdi.h`).
pub const SYSRGN: i32 = 4;

/// The coordinates a region may have when made (`CreateRectRgn.yaml`,
/// observed: -2^27 to 2^27-1; others fail with ERROR_INVALID_PARAMETER).
const RGN_MIN: i32 = -(1 << 27);
const RGN_MAX: i32 = (1 << 27) - 1;

fn rgn_coord_ok(v: i32) -> bool {
    (RGN_MIN..=RGN_MAX).contains(&v)
}

/// What a DC draws on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DcKind {
    /// `CreateCompatibleDC`: the bitmap selected into it.
    Memory,
    /// `GetDC` of a window (or the screen, `hwnd` 0); `persistent` for a
    /// class or own DC, which survives `ReleaseDC`.
    Display { hwnd: u64, persistent: bool },
}

#[derive(Clone, Debug)]
struct DcState {
    text: u32,
    bk: u32,
    bk_mode: i32,
    /// `SetROP2`'s drawing mode (`R2_COPYPEN`, 13, at first).
    rop2: i32,
    align: u32,
    brush: u32,
    pen: u32,
    font: u32,
    pos: (i32, i32),
    dc_brush: u32,
    dc_pen: u32,
    /// The palette `SelectPalette` selected (the stock one at first).
    palette: u32,
    /// The DC has drawn with the selected brush / pen since it was selected
    /// (or the state was saved with it): what a brush or pen deleted while
    /// selected still draws with (DeleteObject.yaml `selected_brush_pen`).
    brush_used: bool,
    pen_used: bool,
    /// The DC has drawn with the selected brush / pen itself (a save does
    /// not count): a brush or pen deleted then stays whole (`second_dc`).
    brush_drawn: bool,
    pen_drawn: bool,
    /// The clip region, in device coordinates (`SelectClipRgn.yaml`).
    clip: Option<Region>,
    /// `SetViewportOrgEx` / `SetWindowOrgEx`: device = logical - window
    /// origin + viewport origin.
    viewport_org: (i32, i32),
    window_org: (i32, i32),
    /// Where a child window's client origin is in its top-level window's
    /// surface (user32 sets it, [`Gdi::set_display_base`]): added to every
    /// logical coordinate, not visible through `GetViewportOrgEx`.
    base_org: (i32, i32),
    /// `SetGraphicsMode`: `GM_COMPATIBLE` (1) or `GM_ADVANCED` (2).
    graphics_mode: i32,
    /// `SetWorldTransform`: world space to page space (identity unless
    /// the graphics mode is advanced).
    xform: Xform,
    /// `SetStretchBltMode` (`BLACKONWHITE` at first).
    stretch_mode: i32,
    /// `SetMapMode` (`MM_TEXT` at first) and the extents it or `SetWindowExtEx` /
    /// `SetViewportExtEx` set: page to device is `(p - window_org) * viewport_ext / window_ext +
    /// viewport_org` (Learn, "Window and Viewport Extents").
    map_mode: i32,
    window_ext: (i32, i32),
    viewport_ext: (i32, i32),
    /// `SetBrushOrgEx`: where hatch patterns start, in device coordinates.
    brush_org: (i32, i32),
}

impl DcState {
    /// What to add to page coordinates for device ones.
    fn to_device(&self) -> (i32, i32) {
        (
            self.viewport_org.0.wrapping_sub(self.window_org.0).wrapping_add(self.base_org.0),
            self.viewport_org.1.wrapping_sub(self.window_org.1).wrapping_add(self.base_org.1),
        )
    }

    /// Whether the extents scale (a mapping mode other than `MM_TEXT` with unequal extents).
    fn scaled(&self) -> bool {
        self.window_ext != self.viewport_ext
    }

    /// A page point in device coordinates, without the base origin (what `LPtoDP` reports).
    fn page_to_device(&self, px: f32, py: f32) -> (i32, i32) {
        let axis = |p: f32, wo: i32, we: i32, ve: i32, vo: i32| -> i32 {
            let v = (f64::from(p) - f64::from(wo)) * f64::from(ve) / f64::from(we);
            let r = if v >= 0.0 { (v + 0.5) as i64 } else { -((-v + 0.5) as i64) };
            (r + i64::from(vo)) as i32
        };
        (
            axis(px, self.window_org.0, self.window_ext.0, self.viewport_ext.0, self.viewport_org.0),
            axis(py, self.window_org.1, self.window_ext.1, self.viewport_ext.1, self.viewport_org.1),
        )
    }

    /// A logical point as `LPtoDP` gives it: the world transformation, the window origin, the
    /// extents' scale and the viewport origin.
    fn lp_to_dp(&self, x: i32, y: i32) -> (i32, i32) {
        if !self.scaled() {
            let (x, y) = if self.xform.is_identity() { (x, y) } else { self.xform.apply(x, y) };
            return (
                x.wrapping_sub(self.window_org.0).wrapping_add(self.viewport_org.0),
                y.wrapping_sub(self.window_org.1).wrapping_add(self.viewport_org.1),
            );
        }
        let (px, py) =
            if self.xform.is_identity() { (x as f32, y as f32) } else { self.xform.apply_f(x as f32, y as f32) };
        self.page_to_device(px, py)
    }

    /// `DPtoLP`: the inverse of [`DcState::lp_to_dp`].
    fn dp_to_lp(&self, x: i32, y: i32) -> (i32, i32) {
        let axis = |d: i32, vo: i32, ve: i32, we: i32, wo: i32| -> f64 {
            (f64::from(d) - f64::from(vo)) * f64::from(we) / f64::from(ve) + f64::from(wo)
        };
        let px = axis(x, self.viewport_org.0, self.viewport_ext.0, self.window_ext.0, self.window_org.0);
        let py = axis(y, self.viewport_org.1, self.viewport_ext.1, self.window_ext.1, self.window_org.1);
        let (px, py) = match self.xform.inverse() {
            Some(inv) if !self.xform.is_identity() => {
                let (a, b) = inv.apply_f(px as f32, py as f32);
                (f64::from(a), f64::from(b))
            }
            _ => (px, py),
        };
        let round = |v: f64| if v >= 0.0 { (v + 0.5) as i64 as i32 } else { -((-v + 0.5) as i64) as i32 };
        (round(px), round(py))
    }

    /// The device size of a logical length along x and y (absolute values; the extents' scale and
    /// the world transformation's, rotation and shear left out).
    fn device_lengths(&self, w: i64, h: i64) -> (i64, i64) {
        let sx =
            (f64::from(self.viewport_ext.0) / f64::from(self.window_ext.0)).abs() * f64::from(self.xform.m11).abs();
        let sy =
            (f64::from(self.viewport_ext.1) / f64::from(self.window_ext.1)).abs() * f64::from(self.xform.m22).abs();
        let scale = |v: i64, s: f64| {
            let r = v as f64 * s;
            if r >= 9.0e18 { i64::MAX / 4 } else { (r + 0.5) as i64 }
        };
        (scale(w, sx), scale(h, sy))
    }

    /// A logical (world) point in device coordinates: the world
    /// transformation, then the window and viewport origins.
    fn map(&self, x: i32, y: i32) -> (i32, i32) {
        if self.scaled() {
            let (x, y) = self.lp_to_dp(x, y);
            return (x.wrapping_add(self.base_org.0), y.wrapping_add(self.base_org.1));
        }
        let (dx, dy) = self.to_device();
        let (x, y) = if self.xform.is_identity() { (x, y) } else { self.xform.apply(x, y) };
        (x.wrapping_add(dx), y.wrapping_add(dy))
    }

    /// A logical rectangle in device coordinates (the box around its
    /// corners when the world transformation turns it).
    fn map_rect(&self, r: Rect) -> Rect {
        if self.scaled() {
            let (l, t, rr, b) = if self.xform.is_identity() {
                (r.left, r.top, r.right, r.bottom)
            } else {
                self.xform.apply_rect(r.left, r.top, r.right, r.bottom)
            };
            let (x0, y0) = self.page_to_device(l as f32, t as f32);
            let (x1, y1) = self.page_to_device(rr as f32, b as f32);
            return Rect::new(x0, y0, x1, y1).normalized().offset(self.base_org.0, self.base_org.1);
        }
        let (dx, dy) = self.to_device();
        if self.xform.is_identity() {
            return r.offset(dx, dy);
        }
        let (l, t, rr, b) = self.xform.apply_rect(r.left, r.top, r.right, r.bottom);
        Rect::new(l, t, rr, b).offset(dx, dy)
    }

    /// A device rectangle in logical coordinates (`GetClipBox`).
    fn unmap_rect(&self, r: Rect) -> Rect {
        if self.scaled() {
            let r = r.offset(self.base_org.0.wrapping_neg(), self.base_org.1.wrapping_neg());
            let (x0, y0) = self.dp_to_lp(r.left, r.top);
            let (x1, y1) = self.dp_to_lp(r.right, r.bottom);
            return Rect::new(x0, y0, x1, y1).normalized();
        }
        let (dx, dy) = self.to_device();
        let r = r.offset(dx.wrapping_neg(), dy.wrapping_neg());
        match self.xform.inverse() {
            Some(inv) if !self.xform.is_identity() => {
                let (l, t, rr, b) = inv.apply_rect(r.left, r.top, r.right, r.bottom);
                Rect::new(l, t, rr, b)
            }
            _ => r,
        }
    }

    /// Whether logical to device mapping mirrors x / y (the extents' signs and the world
    /// transformation's together).
    fn mirrors(&self) -> (bool, bool) {
        let (fx, fy) = self.flips();
        let ex = (self.viewport_ext.0 < 0) != (self.window_ext.0 < 0);
        let ey = (self.viewport_ext.1 < 0) != (self.window_ext.1 < 0);
        (fx != ex, fy != ey)
    }

    /// Whether the world transformation mirrors x / y.
    fn flips(&self) -> (bool, bool) {
        (self.xform.m11 < 0.0, self.xform.m22 < 0.0)
    }
}

#[derive(Debug)]
struct Dc {
    kind: DcKind,
    state: DcState,
    saved: Vec<DcState>,
    bitmap: u32,
    /// A window surface a display DC draws into (the desktop link).
    surface: Option<u32>,
    /// A window DC's visible region in device coordinates (the part of
    /// the window on the screen, less clipped children and siblings), as
    /// user32 tells it ([`Gdi::set_display_geometry`]); `None`: not told
    /// (the screen, or the surface bitmap when there is one).
    vis: Option<Region>,
    /// Where device 0,0 is on the screen (`GetRandomRgn` answers in screen
    /// coordinates).
    vis_origin: (i32, i32),
    /// A system clip on top of the visible region (device coordinates),
    /// [`Gdi::set_system_clip`].
    sys_clip: Option<Region>,
}

#[derive(Debug)]
enum Obj {
    Dc(Dc),
    /// A deleted DC: still answers `OBJ_DC` (`CreateCompatibleDC.yaml`).
    DeadDc,
    /// A deleted object whose handle still answers `GetObjectType` with its
    /// old type and nothing else (DeleteObject.yaml `type_after_delete`,
    /// `after_deselect`): pens, fonts, bitmaps, regions, palettes.
    Dead(u32),
    Bitmap {
        bmp: Bitmap,
        selected_in: u32,
        delete_pending: bool,
        stock: bool,
    },
    /// A brush. Deleted (DeleteObject.yaml `deleted_not_selected_brush`,
    /// `selected_brush_pen`, `second_dc`, `handle_after_delete`):
    /// `deleted`, while no DC had it: the handle still answers and can be
    /// selected, painting white, until another brush is deleted or a few
    /// dozen brushes were created (`age`); `delete_pending`, while a DC
    /// that had not drawn with it had it selected: it still has its type
    /// and another DC accepts it, both painting white; `dead`, once a DC
    /// painted with such a brush or the time of a `deleted` one is up:
    /// the handle answers nothing any more, though the DCs that have it
    /// keep naming it and paint white.
    Brush {
        style: u32,
        color: u32,
        hatch: u64,
        stock: bool,
        deleted: bool,
        delete_pending: bool,
        dead: bool,
        age: u8,
        /// Deleted while a DC that had drawn with it had it selected: it
        /// stays whole, and every later delete returns 1 without doing
        /// anything (`second_dc`).
        kept: bool,
    },
    Pen {
        style: u32,
        width: i32,
        color: u32,
        stock: bool,
        delete_pending: bool,
        /// As a brush's `kept`.
        kept: bool,
    },
    Font {
        /// The bitmap face of a stock font.
        face: Face,
        stock: bool,
        logfont: Vec<u8>,
        /// What the font mapper made of `logfont`, with the font table's
        /// generation it was made at (a font added or removed since
        /// maps the font again).
        mapped: Cell<Option<Mapped>>,
        delete_pending: bool,
    },
    Region(Region),
    Palette,
    /// The stock colour space (`GetStockObject(20)`, `OBJ_COLORSPACE`).
    ColorSpace,
}

/// Stock object indexes (`GetStockObject`, `wingdi.h`).
pub const WHITE_BRUSH: u32 = 0;
pub const BLACK_BRUSH: u32 = 4;
pub const NULL_BRUSH: u32 = 5;
pub const BLACK_PEN: u32 = 7;
pub const NULL_PEN: u32 = 8;
pub const ANSI_VAR_FONT: u32 = 12;

/// The face name of a stock font (`stock`: its `GetStockObject` index,
/// `u32::MAX` for a font that is not one) of kind `face`.
fn stock_face_name(stock: u32, face: Face) -> &'static str {
    if stock == ANSI_VAR_FONT {
        return "MS Sans Serif";
    }
    match face {
        Face::System => "System",
        Face::Gui => "MS Shell Dlg",
        Face::AnsiFixed => "Courier",
        Face::OemFixed => "Terminal",
    }
}

/// The `LOGFONTW` `GetObjectW` reports for a stock font: size, width and
/// weight of its metrics, the ANSI (or OEM) character set, its pitch and
/// family, and its face name (`GetObjectW.yaml` `stock_fonts`).
fn stock_logfont(stock: u32, face: Face) -> Vec<u8> {
    let mut b = vec![0u8; 92];
    let tm = face.metrics();
    b[0..4].copy_from_slice(&tm.height.to_le_bytes());
    b[4..8].copy_from_slice(&tm.ave_char_width.to_le_bytes());
    b[16..20].copy_from_slice(&tm.weight.to_le_bytes());
    b[23] = tm.char_set;
    // OUT_STRING_PRECIS, CLIP_STROKE_PRECIS, DRAFT_QUALITY: a raster font.
    b[24] = 1;
    b[25] = 2;
    b[26] = 1;
    b[27] = tm.pitch_and_family;
    for (i, u) in stock_face_name(stock, face).encode_utf16().take(31).enumerate() {
        b[28 + 2 * i..30 + 2 * i].copy_from_slice(&u.to_le_bytes());
    }
    b
}
pub const SYSTEM_FONT: u32 = 13;
/// `DEFAULT_PALETTE` (wingdi.h).
pub const DEFAULT_PALETTE: u32 = 15;
pub const DC_BRUSH: u32 = 18;
pub const DC_PEN: u32 = 19;
/// Poly's own index for the default 1x1 monochrome bitmap.
const STOCK_BITMAP: u32 = 20;
/// Poly's slot of the stock colour space (`GetStockObject(20)`; the bitmap is 21 in Windows' numbering).
const STOCK_COLORSPACE: u32 = 21;
const STOCK_COUNT: u32 = 22;

/// Handles are `generation << 24 | index << 2`: a slot used again gets a
/// new generation (1 to 127), so a deleted object's handle stays invalid
/// (observed: a PatBlt after selecting a deleted brush's handle paints
/// nothing, even when a new brush took its place).
const MAX_GENERATION: u8 = 0x7F;
/// How many freed slots wait before the oldest is used again: a deleted
/// object's handle keeps answering `GetObjectType` (DeleteObject.yaml: the
/// old type "forever") until its slot comes round.
const DEAD_SLOTS: usize = 256;
/// How many brushes can be created before a brush deleted while no DC had
/// it stops answering (DeleteObject.yaml `handle_after_delete`: "still 2
/// after 8 creations, 0 after 64").
const BRUSH_LINGER: u8 = 32;

/// What `GetDeviceCaps` of the screen reports.
#[derive(Clone, Copy, Debug)]
pub struct Screen {
    pub width: i32,
    pub height: i32,
}

/// A process's GDI objects.
#[derive(Debug)]
pub struct Gdi {
    objs: Vec<Option<Obj>>,
    /// Each slot's generation (the handle's top byte).
    gens: Vec<u8>,
    /// Freed slots, oldest first (see [`DEAD_SLOTS`]).
    free: VecDeque<usize>,
    /// The common DC a window released last (window, slot): the window's
    /// next DC is that one again, under the same handle value
    /// (BeginPaint.yaml `dc_value`: consecutive paints of one window see
    /// the same HDC). Released, the handle names nothing meanwhile.
    parked: Option<(u64, usize)>,
    pub screen: Screen,
    /// The region deleted last, which still answers `GetRgnBox`, `PtInRegion` and a second
    /// `DeleteObject` until the next region is made (CreateRectRgnIndirect.yaml, crri_basic).
    ghost_region: Option<(u32, Region)>,
    /// The font files and the rendered glyphs of outline fonts.
    text: TextState,
}

/// A logical font as the mapper resolved it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mapped {
    generation: u32,
    face: Face,
    outline: Option<Outline>,
}

/// What outline text needs besides the font objects.
struct TextState {
    /// The font store's files and the built-in fonts.
    files: RefCell<FontFiles>,
    /// The fonts the program added.
    table: FontTable,
    glyphs: Option<GlyphCache>,
}

impl core::fmt::Debug for TextState {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TextState")
            .field("glyph_bytes", &self.glyphs.as_ref().map(GlyphCache::bytes))
            .finish_non_exhaustive()
    }
}

/// The glyph cache's budget: enough for a few hundred glyphs at
/// ordinary sizes.
const GLYPH_CACHE_BYTES: usize = 1 << 20;

impl Default for Gdi {
    fn default() -> Self {
        Gdi::new()
    }
}

/// The font a DC has selected, with the file of an outline font.
pub(crate) struct FontSel {
    face: Face,
    outline: Option<Outline>,
    data: Option<Arc<Vec<u8>>>,
    underline: bool,
    strike: bool,
}

impl FontSel {
    /// To measure and draw with.
    pub(crate) fn typeface(&self) -> Typeface<'_> {
        Typeface::new(self.face, self.outline, self.data.as_deref().map(Vec::as_slice))
    }

    /// `TEXTMETRICW` of the font, with the `LOGFONTW`'s underline and
    /// strike-out where a bitmap face stands in.
    pub(crate) fn metrics(&self) -> TextMetric {
        let mut tm = self.typeface().metrics();
        if self.underline {
            tm.underlined = 255;
        }
        if self.strike {
            tm.struck_out = 255;
        }
        tm
    }
}

/// A pixel source for blits: a bitmap and its DC's colours.
/// Where a blit's pixels come from.
enum BlitSrc<'a> {
    /// A DC's bitmap.
    Dc(u64),
    /// A caller's DIB.
    Bitmap(&'a Bitmap),
}

/// [`Gdi::blit`]'s plain copy: source rectangle `s` onto destination `d` of the same size, both
/// bitmaps 32 bits a pixel, inside `clip` and `reach`. False (nothing done) for other formats.
fn copy32(b: &mut Bitmap, clip: &Region, reach: Rect, d: Rect, sb: &Bitmap, s: Rect) -> bool {
    if b.bpp != 32 || sb.bpp != 32 {
        return false;
    }
    // The source's own bounds, in destination coordinates.
    let (ox, oy) = (s.left - d.left, s.top - d.top);
    let from = Rect::new(-ox, -oy, sb.width - ox, sb.height - oy);
    for r in clip.rects() {
        let r = r.intersect(&reach).intersect(&from);
        if r.is_empty() {
            continue;
        }
        // A source in the same memory further up (a scroll down within one
        // surface) is copied from the bottom, so no row is read after it was
        // overwritten.
        let down = b.row_address(r.top) > sb.row_address(r.top + oy);
        let mut copy = |y: i32| b.copy_row32(r.left, y, sb, r.left + ox, y + oy, r.right - r.left);
        if down {
            (r.top..r.bottom).rev().for_each(&mut copy);
        } else {
            (r.top..r.bottom).for_each(&mut copy);
        }
    }
    true
}

/// [`copy32`] when source and destination are the same 32-bpp bitmap (e.g. `ScrollWindowEx` /
/// same-DC `BitBlt`). Handles single- or multi-rect clip regions directly in place without
/// allocating a full-surface `Cells` buffer.
fn copy_self32(b: &mut Bitmap, clip: &Region, reach: Rect, d: Rect, s: Rect) -> bool {
    if b.bpp != 32 {
        return false;
    }
    let (ox, oy) = (s.left - d.left, s.top - d.top);
    let from = Rect::new(-ox, -oy, b.width - ox, b.height - oy);
    let rects = clip.rects();
    if rects.is_empty() {
        return true;
    }
    let rev_rows = oy < 0;
    // Copy bands bottom-to-top when scrolling down (`oy < 0`), or right-to-left when scrolling
    // right within the same row (`oy == 0 && ox < 0`), so no source pixel is overwritten before
    // it is read.
    let rev_rects = rev_rows || (oy == 0 && ox < 0);
    let mut run = |piece: &Rect| {
        let r = piece.intersect(&reach).intersect(&from);
        if r.is_empty() {
            return;
        }
        let mut copy = |y: i32| b.copy_self_row32(r.left, y, r.left + ox, y + oy, r.right - r.left);
        if rev_rows {
            (r.top..r.bottom).rev().for_each(&mut copy);
        } else {
            (r.top..r.bottom).for_each(&mut copy);
        }
    };
    if rev_rects {
        rects.iter().rev().for_each(&mut run);
    } else {
        rects.iter().for_each(&mut run);
    }
    true
}

/// Fast 32-bpp stretched/flipped/ROP blit from `sb` to `b` without allocating a `Cells` buffer.
/// `sb` must not alias `b`'s pixel storage.
#[allow(clippy::too_many_arguments)]
fn blit32(
    b: &mut Bitmap,
    clip: &Region,
    reach: Rect,
    d: Rect,
    sb: &Bitmap,
    s: Rect,
    flip: (bool, bool),
    code: u8,
    pattern: u32,
) {
    let (sw, sh) = (s.right.wrapping_sub(s.left), s.bottom.wrapping_sub(s.top));
    let (dw, dh) = (d.right.wrapping_sub(d.left), d.bottom.wrapping_sub(d.top));
    let rw = (reach.right - reach.left) as usize;
    // Precompute source X column for every visible destination X column once.
    let mut x_stack = [0i32; 2048];
    let mut x_heap = Vec::new();
    let x_map: &mut [i32] = if rw <= x_stack.len() {
        &mut x_stack[..rw]
    } else {
        x_heap.resize(rw, 0);
        &mut x_heap
    };
    let dw2 = 2 * i64::from(dw);
    let sw64 = i64::from(sw);
    for (i, slot) in x_map.iter_mut().enumerate() {
        let dx_off = reach.left + i as i32 - d.left;
        let v = if dw == sw { dx_off } else { ((2 * i64::from(dx_off) + 1) * sw64 / dw2) as i32 };
        let col = if flip.0 { sw - 1 - v } else { v };
        let qx = s.left.wrapping_add(col);
        *slot = if qx >= 0 && qx < sb.width { qx } else { -1 };
    }
    let dh2 = 2 * i64::from(dh);
    let sh64 = i64::from(sh);
    for piece in clip.rects() {
        let r = piece.intersect(&reach);
        if r.is_empty() {
            continue;
        }
        let x0 = (r.left - reach.left) as usize;
        let x1 = (r.right - reach.left) as usize;
        let cols = &x_map[x0..x1];
        // Find contiguous valid-source X range inside `cols` (monotonic because `col` is linear).
        let Some(first_valid) = cols.iter().position(|&qx| qx >= 0) else { continue };
        let last_valid = cols.iter().rposition(|&qx| qx >= 0).expect("present") + 1;
        let valid_cols = &cols[first_valid..last_valid];
        let dst_x0 = r.left + first_valid as i32;
        let dst_x1 = r.left + last_valid as i32;
        let mut drawn_top = i32::MAX;
        let mut drawn_bot = i32::MIN;
        for dy in r.top..r.bottom {
            let dy_off = dy - d.top;
            let v = if dh == sh { dy_off } else { ((2 * i64::from(dy_off) + 1) * sh64 / dh2) as i32 };
            let row = if flip.1 { sh - 1 - v } else { v };
            let py = s.top.wrapping_add(row);
            if py < 0 || py >= sb.height {
                continue;
            }
            drawn_top = drawn_top.min(dy);
            drawn_bot = drawn_bot.max(dy + 1);
            let srow = sb.row_ptr(py) as *const u8;
            // SAFETY: `[dst_x0, dst_x1)` lies inside row `dy` of this 32-bpp bitmap, and every
            // `qx` in `valid_cols` lies in `0..sb.width` on row `py` of `sb`.
            unsafe {
                let drow = b.row_ptr(dy).add(dst_x0 as usize * 4);
                match code {
                    0xCC => {
                        for (k, &qx) in valid_cols.iter().enumerate() {
                            let sv = (srow.add(qx as usize * 4) as *const u32).read_unaligned();
                            (drow.add(k * 4) as *mut u32).write_unaligned(sv);
                        }
                    }
                    0xEE => {
                        for (k, &qx) in valid_cols.iter().enumerate() {
                            let sv = (srow.add(qx as usize * 4) as *const u32).read_unaligned();
                            let dp = drow.add(k * 4) as *mut u32;
                            dp.write_unaligned(sv | dp.read_unaligned());
                        }
                    }
                    0x88 => {
                        for (k, &qx) in valid_cols.iter().enumerate() {
                            let sv = (srow.add(qx as usize * 4) as *const u32).read_unaligned();
                            let dp = drow.add(k * 4) as *mut u32;
                            dp.write_unaligned(sv & dp.read_unaligned());
                        }
                    }
                    0x66 => {
                        for (k, &qx) in valid_cols.iter().enumerate() {
                            let sv = (srow.add(qx as usize * 4) as *const u32).read_unaligned();
                            let dp = drow.add(k * 4) as *mut u32;
                            dp.write_unaligned(sv ^ dp.read_unaligned());
                        }
                    }
                    0x33 => {
                        for (k, &qx) in valid_cols.iter().enumerate() {
                            let sv = (srow.add(qx as usize * 4) as *const u32).read_unaligned();
                            (drow.add(k * 4) as *mut u32).write_unaligned(!sv);
                        }
                    }
                    _ => {
                        for (k, &qx) in valid_cols.iter().enumerate() {
                            let sv = (srow.add(qx as usize * 4) as *const u32).read_unaligned();
                            let dp = drow.add(k * 4) as *mut u32;
                            dp.write_unaligned(rop3(code, pattern, sv, dp.read_unaligned()));
                        }
                    }
                }
            }
        }
        if drawn_top < drawn_bot {
            b.mark_drawn([dst_x0, drawn_top, dst_x1, drawn_bot]);
        }
    }
}

/// Fast 32-bpp `AlphaBlend` directly from `sb` into `b` (non-aliasing), using precomputed
/// source X indices and packed integer blending without floating-point or per-pixel division.
#[allow(clippy::too_many_arguments)]
fn alpha_blend32(b: &mut Bitmap, clip: &Region, drect: Rect, sb: &Bitmap, srect: Rect, premultiplied: bool, a: u8) {
    use crate::alphablend::{blend_const32, blend_premul32, blend_premul32_opaque_a, source_index};
    let area = clip.intersect_rect(drect);
    if area.is_empty() {
        return;
    }
    let (dw, dh) = ((drect.right - drect.left) as u32, (drect.bottom - drect.top) as u32);
    let (sw, sh) = ((srect.right - srect.left) as u32, (srect.bottom - srect.top) as u32);
    let a32 = u32::from(a);
    let unstretched = dw == sw && dh == sh;

    if unstretched {
        let (ox, oy) = (srect.left - drect.left, srect.top - drect.top);
        for piece in area.rects() {
            let n = (piece.right - piece.left) as usize;
            if n == 0 {
                continue;
            }
            if !premultiplied && a == 255 {
                for py in piece.top..piece.bottom {
                    b.copy_row32(piece.left, py, sb, piece.left + ox, py + oy, n as i32);
                }
                continue;
            }
            for py in piece.top..piece.bottom {
                // SAFETY: `piece` is clipped to `b` and `drect`, and `srect` is validated inside
                // `sb`; `b` and `sb` do not alias.
                unsafe {
                    let srow = sb.row_ptr(py + oy).add((piece.left + ox) as usize * 4) as *const u32;
                    let drow = b.row_ptr(py).add(piece.left as usize * 4) as *mut u32;
                    if premultiplied && a == 255 {
                        for k in 0..n {
                            let sp = srow.add(k).read_unaligned();
                            let sa = sp >> 24;
                            if sa == 0 {
                                continue;
                            }
                            let dp = drow.add(k);
                            if sa == 255 {
                                dp.write_unaligned(sp);
                            } else {
                                dp.write_unaligned(blend_premul32_opaque_a(sp, dp.read_unaligned()));
                            }
                        }
                    } else if premultiplied {
                        for k in 0..n {
                            let sp = srow.add(k).read_unaligned();
                            if sp >> 24 == 0 {
                                continue;
                            }
                            let dp = drow.add(k);
                            dp.write_unaligned(blend_premul32(sp, dp.read_unaligned(), a32));
                        }
                    } else {
                        for k in 0..n {
                            let sp = srow.add(k).read_unaligned();
                            let dp = drow.add(k);
                            dp.write_unaligned(blend_const32(sp, dp.read_unaligned(), a32));
                        }
                    }
                }
            }
            b.mark_drawn([piece.left, piece.top, piece.right, piece.bottom]);
        }
        return;
    }

    // Stretched 32-bpp: precompute X source offsets for the clipped horizontal bounds once.
    let bounds = area.bounds();
    let bw = (bounds.right - bounds.left) as usize;
    let mut x_stack = [0usize; 2048];
    let mut x_heap = Vec::new();
    let x_map: &mut [usize] = if bw <= x_stack.len() {
        &mut x_stack[..bw]
    } else {
        x_heap.resize(bw, 0);
        &mut x_heap
    };
    for (i, slot) in x_map.iter_mut().enumerate() {
        let dx = (bounds.left + i as i32 - drect.left) as u32;
        *slot = (srect.left as usize + source_index(dx, sw, dw) as usize) * 4;
    }

    for piece in area.rects() {
        let x0 = (piece.left - bounds.left) as usize;
        let x1 = (piece.right - bounds.left) as usize;
        let cols = &x_map[x0..x1];
        if cols.is_empty() {
            continue;
        }
        for py in piece.top..piece.bottom {
            let sy = srect.top + source_index((py - drect.top) as u32, sh, dh) as i32;
            // SAFETY: `piece` lies inside `b`, `sy` and `cols` lie inside `srect` (validated in
            // `sb`), and `b` and `sb` do not alias.
            unsafe {
                let srow = sb.row_ptr(sy) as *const u8;
                let drow = b.row_ptr(py).add(piece.left as usize * 4) as *mut u32;
                if !premultiplied && a == 255 {
                    for (k, &soff) in cols.iter().enumerate() {
                        let sp = (srow.add(soff) as *const u32).read_unaligned();
                        drow.add(k).write_unaligned(sp);
                    }
                } else if premultiplied && a == 255 {
                    for (k, &soff) in cols.iter().enumerate() {
                        let sp = (srow.add(soff) as *const u32).read_unaligned();
                        let sa = sp >> 24;
                        if sa == 0 {
                            continue;
                        }
                        let dp = drow.add(k);
                        if sa == 255 {
                            dp.write_unaligned(sp);
                        } else {
                            dp.write_unaligned(blend_premul32_opaque_a(sp, dp.read_unaligned()));
                        }
                    }
                } else if premultiplied {
                    for (k, &soff) in cols.iter().enumerate() {
                        let sp = (srow.add(soff) as *const u32).read_unaligned();
                        if sp >> 24 == 0 {
                            continue;
                        }
                        let dp = drow.add(k);
                        dp.write_unaligned(blend_premul32(sp, dp.read_unaligned(), a32));
                    }
                } else {
                    for (k, &soff) in cols.iter().enumerate() {
                        let sp = (srow.add(soff) as *const u32).read_unaligned();
                        let dp = drow.add(k);
                        dp.write_unaligned(blend_const32(sp, dp.read_unaligned(), a32));
                    }
                }
            }
        }
        b.mark_drawn([piece.left, piece.top, piece.right, piece.bottom]);
    }
}

/// Whether two bitmaps' pixel buffers overlap in memory.
fn bitmaps_overlap(a: &Bitmap, b: &Bitmap) -> bool {
    let a0 = a.bits_address();
    let b0 = b.bits_address();
    let alen = (a.stride as u64).saturating_mul(a.height.max(0) as u64);
    let blen = (b.stride as u64).saturating_mul(b.height.max(0) as u64);
    a0 < b0.saturating_add(blen) && b0 < a0.saturating_add(alen)
}

/// The source pixels of a blit, one per destination pixel: (colour, raw
/// value, whether it is the source's background colour); `None` outside
/// the source. With the source's format.
struct Cells {
    px: Vec<Option<(Rgb, u32, bool)>>,
    bpp: u16,
    dib: bool,
    colors: Vec<u32>,
    mono: bool,
}

impl Gdi {
    pub fn new() -> Gdi {
        let mut g = Gdi {
            objs: Vec::new(),
            gens: Vec::new(),
            free: VecDeque::new(),
            parked: None,
            screen: Screen { width: 1024, height: 768 },
            ghost_region: None,
            text: TextState {
                files: RefCell::new(FontFiles::new()),
                table: FontTable::new(),
                glyphs: Some(GlyphCache::new(GLYPH_CACHE_BYTES)),
            },
        };
        g.objs.push(None); // index 0 is never a handle
        let brush = |c: u32, style: u32| Obj::Brush {
            style,
            color: c,
            hatch: 0,
            stock: true,
            deleted: false,
            delete_pending: false,
            dead: false,
            age: 0,
            kept: false,
        };
        let pen = |c: u32, style: u32| Obj::Pen {
            style,
            width: 0,
            color: c,
            stock: true,
            delete_pending: false,
            kept: false,
        };
        let font = |f: Face| Obj::Font {
            face: f,
            stock: true,
            logfont: Vec::new(),
            mapped: Cell::new(None),
            delete_pending: false,
        };
        let stock: [Obj; STOCK_COUNT as usize] = [
            brush(0x00FF_FFFF, BS_SOLID), // WHITE_BRUSH
            brush(0x00C0_C0C0, BS_SOLID), // LTGRAY_BRUSH
            brush(0x0080_8080, BS_SOLID), // GRAY_BRUSH
            brush(0x0040_4040, BS_SOLID), // DKGRAY_BRUSH
            brush(0, BS_SOLID),           // BLACK_BRUSH
            brush(0, BS_NULL),            // NULL_BRUSH
            pen(0x00FF_FFFF, 0),          // WHITE_PEN
            pen(0, 0),                    // BLACK_PEN
            Obj::Pen { style: PS_NULL, width: 1, color: 0, stock: true, delete_pending: false, kept: false }, // NULL_PEN
            Obj::Palette,                 // 9: unused
            font(Face::OemFixed),         // OEM_FIXED_FONT
            font(Face::AnsiFixed),        // ANSI_FIXED_FONT
            font(Face::Gui),              // ANSI_VAR_FONT
            font(Face::System),           // SYSTEM_FONT
            font(Face::System),           // DEVICE_DEFAULT_FONT
            Obj::Palette,                 // DEFAULT_PALETTE
            font(Face::AnsiFixed),        // SYSTEM_FIXED_FONT
            font(Face::Gui),              // DEFAULT_GUI_FONT
            brush(0x00FF_FFFF, BS_SOLID), // DC_BRUSH
            pen(0, 0),                    // DC_PEN
            Obj::Bitmap { bmp: Bitmap::ddb(1, 1, 1), selected_in: 0, delete_pending: false, stock: true },
            Obj::ColorSpace, // 20 in Windows' numbering
        ];
        for o in stock {
            g.objs.push(Some(o));
        }
        g
    }

    fn handle_of(&self, index: usize) -> u32 {
        let generation = self.gens.get(index).copied().unwrap_or(1);
        (u32::from(generation) << 24) | ((index as u32) << 2)
    }

    fn index_of(&self, h: u64) -> Option<usize> {
        let h = h as u32;
        if h & 3 != 0 || h >> 24 == 0 || h >> 24 > u32::from(MAX_GENERATION) {
            return None;
        }
        let i = ((h & 0x00FF_FFFF) >> 2) as usize;
        let current = self.gens.get(i).map_or(1, |&g| u32::from(g));
        (i > 0 && i < self.objs.len() && self.objs[i].is_some() && h >> 24 == current).then_some(i)
    }

    fn add(&mut self, o: Obj) -> u32 {
        // How long a deleted handle answers (DeleteObject.yaml
        // `handle_after_delete`): a deleted pen or region reads type 0 as
        // soon as the next pen or region is created; a brush deleted while
        // no DC had it, after a few dozen other brushes.
        match &o {
            Obj::Pen { .. } => self.forget_dead(OBJ_PEN),
            Obj::Region(_) => self.forget_dead(OBJ_REGION),
            Obj::Brush { .. } => self.age_deleted_brushes(false),
            _ => {}
        }
        let reuse = if self.free.len() > DEAD_SLOTS { self.free.pop_front() } else { None };
        let i = match reuse {
            Some(i) => {
                if self.gens.len() <= i {
                    self.gens.resize(i + 1, 1);
                }
                self.gens[i] = if self.gens[i] >= MAX_GENERATION { 1 } else { self.gens[i] + 1 };
                i
            }
            None => {
                self.objs.push(None);
                self.objs.len() - 1
            }
        };
        if self.gens.len() <= i {
            self.gens.resize(i + 1, 1);
        }
        self.objs[i] = Some(o);
        self.handle_of(i)
    }

    /// `GetStockObject`.
    pub fn stock(&self, i: u32) -> u32 {
        // Windows' 20 is the colour space and 21 the 1x1 bitmap; Poly keeps them the other way round.
        let slot = match i {
            20 => STOCK_COLORSPACE,
            21 => STOCK_BITMAP,
            9 | 22.. => return 0,
            _ => i,
        };
        self.handle_of(1 + slot as usize)
    }

    fn obj(&self, h: u64) -> Option<&Obj> {
        self.index_of(h).and_then(|i| self.objs[i].as_ref())
    }

    fn obj_mut(&mut self, h: u64) -> Option<&mut Obj> {
        let i = self.index_of(h)?;
        self.objs[i].as_mut()
    }

    /// Whether `h` is a live DC.
    pub fn is_dc(&self, h: u64) -> bool {
        self.dc(h).is_some()
    }

    fn dc(&self, h: u64) -> Option<&Dc> {
        match self.obj(h) {
            Some(Obj::Dc(d)) => Some(d),
            _ => None,
        }
    }

    fn dc_mut(&mut self, h: u64) -> Option<&mut Dc> {
        match self.obj_mut(h) {
            Some(Obj::Dc(d)) => Some(d),
            _ => None,
        }
    }

    fn default_state(&self) -> DcState {
        DcState {
            text: 0,
            bk: 0x00FF_FFFF,
            bk_mode: OPAQUE,
            rop2: 13,
            align: 0,
            brush: self.stock(WHITE_BRUSH),
            pen: self.stock(BLACK_PEN),
            font: self.stock(SYSTEM_FONT),
            pos: (0, 0),
            dc_brush: 0x00FF_FFFF,
            dc_pen: 0,
            palette: self.stock(DEFAULT_PALETTE),
            brush_used: false,
            pen_used: false,
            brush_drawn: false,
            pen_drawn: false,
            clip: None,
            viewport_org: (0, 0),
            window_org: (0, 0),
            base_org: (0, 0),
            graphics_mode: GM_COMPATIBLE,
            xform: Xform::IDENTITY,
            stretch_mode: BLACKONWHITE,
            map_mode: MM_TEXT,
            window_ext: (1, 1),
            viewport_ext: (1, 1),
            brush_org: (0, 0),
        }
    }

    // ----- DCs

    /// `CreateCompatibleDC`: a memory DC with the default bitmap.
    pub fn create_compatible_dc(&mut self, _of: u64) -> u32 {
        let state = self.default_state();
        let bitmap = self.handle_of(1 + STOCK_BITMAP as usize);
        self.add(Obj::Dc(Dc {
            kind: DcKind::Memory,
            state,
            saved: Vec::new(),
            bitmap,
            surface: None,
            vis: None,
            vis_origin: (0, 0),
            sys_clip: None,
        }))
    }

    /// `CreateDCW("DISPLAY")` / `CreateICW("DISPLAY")` (CreateDCW.yaml): a DC of
    /// the whole screen that stays until `DeleteDC`, with the stock 1x1
    /// bitmap selected (a `GetDC(NULL)` DC has none).
    pub fn create_device_dc(&mut self) -> u32 {
        let state = self.default_state();
        let bitmap = self.handle_of(1 + STOCK_BITMAP as usize);
        self.add(Obj::Dc(Dc {
            kind: DcKind::Display { hwnd: 0, persistent: true },
            state,
            saved: Vec::new(),
            bitmap,
            surface: None,
            vis: None,
            vis_origin: (0, 0),
            sys_clip: None,
        }))
    }

    /// A DC for a window's client area or the screen (`GetDC`).
    pub fn create_display_dc(&mut self, hwnd: u64, persistent: bool) -> u32 {
        let state = self.default_state();
        let dc = Obj::Dc(Dc {
            kind: DcKind::Display { hwnd, persistent },
            state,
            saved: Vec::new(),
            bitmap: 0,
            surface: None,
            vis: None,
            vis_origin: (0, 0),
            sys_clip: None,
        });
        // The window's last common DC again (in its default state), unless
        // another window took a DC since.
        if !persistent && hwnd != 0 {
            match self.parked.take() {
                Some((w, i)) if w == hwnd && self.objs[i].is_none() => {
                    self.objs[i] = Some(dc);
                    return self.handle_of(i);
                }
                Some((_, i)) => self.free.push_back(i),
                None => {}
            }
        }
        self.add(dc)
    }

    /// `ReleaseDC`: a common display DC goes, a persistent one stays; 1
    /// when it was a display DC.
    pub fn release_display_dc(&mut self, h: u64) -> bool {
        match self.dc(h).map(|d| d.kind) {
            Some(DcKind::Display { persistent: false, hwnd }) => {
                self.free_dc(h, false);
                // A window's DC waits for the window's next one.
                if hwnd != 0
                    && let Some(i) = self.free.pop_back()
                    && let Some((_, old)) = self.parked.replace((hwnd, i))
                {
                    self.free.push_back(old);
                }
                true
            }
            Some(DcKind::Display { persistent: true, .. }) => true,
            _ => false,
        }
    }

    /// Whether a handle is a DC of a window (`hwnd`), for `ReleaseDC`.
    pub fn display_hwnd(&self, h: u64) -> Option<u64> {
        match self.dc(h)?.kind {
            DcKind::Display { hwnd, .. } => Some(hwnd),
            DcKind::Memory => None,
        }
    }

    /// Reclaim all display DCs (common, persistent, or parked) belonging to a
    /// destroyed window so they do not leak across window lifecycles.
    pub fn destroy_window_dcs(&mut self, hwnd: u64) {
        if hwnd == 0 {
            return;
        }
        if let Some((w, i)) = self.parked
            && w == hwnd
        {
            self.parked = None;
            self.free.push_back(i);
        }
        let handles: Vec<u64> = self
            .objs
            .iter()
            .enumerate()
            .filter_map(|(i, o)| match o {
                Some(Obj::Dc(d)) if matches!(d.kind, DcKind::Display { hwnd: w, .. } if w == hwnd) => {
                    Some(u64::from(self.handle_of(i)))
                }
                _ => None,
            })
            .collect();
        for h in handles {
            self.free_dc(h, false);
        }
    }

    /// Number of live non-stock GDI objects currently allocated in the table.
    pub fn live_object_count(&self) -> usize {
        self.objs
            .iter()
            .enumerate()
            .skip(1 + STOCK_COUNT as usize)
            .filter(|(_, o)| match o {
                None | Some(Obj::Dead(_) | Obj::DeadDc) => false,
                Some(Obj::Brush { deleted: true, .. }) => false,
                Some(_) => true,
            })
            .count()
    }

    /// Total slot table length (stock + dynamic slots).
    pub fn slot_capacity(&self) -> usize {
        self.objs.len()
    }

    /// Number of freed slots queued for delayed handle reuse.
    pub fn free_slot_count(&self) -> usize {
        self.free.len()
    }

    /// A bitmap's size and `B, G, R, A` pixels, top-down, whatever DC it is
    /// selected into (the icon and clipboard calls copy bitmaps with it).
    pub fn bitmap_bgra(&self, h: u64) -> Option<(i32, i32, Vec<u8>)> {
        let Some(Obj::Bitmap { bmp, .. }) = self.obj(h) else { return None };
        let (w, ht) = (bmp.width, bmp.height);
        if w <= 0 || ht <= 0 || w > 1 << 14 || ht > 1 << 14 {
            return None;
        }
        let mut out = Vec::with_capacity((w * ht * 4) as usize);
        for y in 0..ht {
            for x in 0..w {
                let raw = bmp.raw(x, y);
                let c = bmp.to_rgb(raw).colorref();
                let a = if bmp.bpp == 32 { (raw >> 24) as u8 } else { 255 };
                out.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, a]);
            }
        }
        Some((w, ht, out))
    }

    /// `SetDIBits`: the rows `src` holds (its row `k`, top-down in its own order) become rows
    /// `first_row + k` of the bitmap `h`, converted to its format (a 32-bit bitmap keeps the source's
    /// alpha when the source has it). The rows set, or `None` for a bitmap that is not one or is
    /// selected into a DC (Learn: it must not be).
    pub fn set_bitmap_rows(&mut self, h: u64, src: &Bitmap, first_row: i32) -> Option<i32> {
        let Some(Obj::Bitmap { bmp, selected_in, .. }) = self.obj_mut(h) else { return None };
        if *selected_in != 0 {
            return None;
        }
        let mut done = 0;
        for k in 0..src.height {
            let y = first_row + k;
            if y < 0 || y >= bmp.height {
                continue;
            }
            for x in 0..src.width.min(bmp.width) {
                let raw = src.raw(x, k);
                let rgb = src.to_rgb(raw);
                let mut v = bmp.from_rgb(rgb);
                if bmp.bpp == 32 && src.bpp == 32 {
                    v = (v & 0x00FF_FFFF) | (raw & 0xFF00_0000);
                }
                bmp.set_raw(x, y, v);
            }
            done += 1;
        }
        Some(done)
    }

    /// A display DC's origin on the screen (`None`: not a display DC).
    pub fn display_origin(&self, h: u64) -> Option<(i32, i32)> {
        let d = self.dc(h)?;
        matches!(d.kind, DcKind::Display { .. })
            .then_some((d.vis_origin.0 + d.state.base_org.0, d.vis_origin.1 + d.state.base_org.1))
    }

    /// A child window's DC draws into its top-level window's surface: its logical
    /// origin is `base` from the surface's (and `vis_origin` is the surface's on the screen).
    pub fn set_display_base(&mut self, dc: u64, base: (i32, i32)) -> bool {
        let Some(d) = self.dc_mut(dc) else { return false };
        if d.kind == DcKind::Memory {
            return false;
        }
        d.state.base_org = base;
        for s in &mut d.saved {
            s.base_org = base;
        }
        true
    }

    /// The handles of deleted objects of type `ty` stop answering
    /// `GetObjectType` (their slots wait for reuse as before).
    fn forget_dead(&mut self, ty: u32) {
        if ty == OBJ_REGION {
            self.ghost_region = None;
        }
        for o in self.objs.iter_mut() {
            if matches!(o, Some(Obj::Dead(t)) if *t == ty) {
                *o = None;
            }
        }
    }

    /// Another brush was created, or (`now`) deleted: the brushes deleted
    /// while no DC had them grow older, and the ones whose time is up stop
    /// answering (DeleteObject.yaml `handle_after_delete`).
    fn age_deleted_brushes(&mut self, now: bool) {
        let mut over: Vec<usize> = Vec::new();
        for (i, o) in self.objs.iter_mut().enumerate() {
            if let Some(Obj::Brush { deleted: true, dead: false, age, .. }) = o {
                *age = age.saturating_add(1);
                if now || *age >= BRUSH_LINGER {
                    over.push(i);
                }
            }
        }
        for i in over {
            let h = u64::from(self.handle_of(i));
            if self.held(h) {
                if let Some(Obj::Brush { dead, .. }) = self.objs[i].as_mut() {
                    *dead = true;
                }
            } else {
                self.release(i, 0);
            }
        }
    }

    /// Whether a DC has drawn with brush or pen `h` since it selected it,
    /// in its state now or a saved one.
    fn held_drawn(&self, h: u64) -> bool {
        let h = h as u32;
        self.objs.iter().flatten().any(|o| match o {
            Obj::Dc(d) => core::iter::once(&d.state)
                .chain(d.saved.iter())
                .any(|s| (s.brush == h && s.brush_drawn) || (s.pen == h && s.pen_drawn)),
            _ => false,
        })
    }

    /// Slot `i`'s object is gone: its handle answers `GetObjectType` with
    /// `ty` (0: nothing) until the slot is used again.
    fn release(&mut self, i: usize, ty: u32) {
        self.objs[i] = if ty == 0 { None } else { Some(Obj::Dead(ty)) };
        self.free.push_back(i);
    }

    fn free_dc(&mut self, h: u64, zombie: bool) {
        let Some(i) = self.index_of(h) else { return };
        let Some(Obj::Dc(d)) = self.objs[i].take() else { return };
        // Objects selected into it (or into a saved state of it) whose
        // deletion waited go now.
        for st in core::iter::once(&d.state).chain(d.saved.iter()) {
            for o in [st.brush, st.pen, st.font] {
                self.finish_pending_ex(u64::from(o), true);
            }
        }
        if let Some(Obj::Bitmap { selected_in, .. }) = self.obj_mut(u64::from(d.bitmap)) {
            *selected_in = 0;
        }
        self.finish_pending(u64::from(d.bitmap));
        if zombie {
            self.objs[i] = Some(Obj::DeadDc);
        }
        self.free.push_back(i);
    }

    /// An object whose deletion waited because it was selected: gone once
    /// no DC holds it. A brush leaves nothing (type 0); a pen, a font and a
    /// bitmap keep answering their type (DeleteObject.yaml `after_deselect`,
    /// `selected_bitmap`).
    fn finish_pending(&mut self, h: u64) {
        self.finish_pending_ex(h, false);
    }

    /// As [`Gdi::finish_pending`]; `dc_gone`: a DC was deleted with the object selected, which makes a
    /// pen read as no object at all (ddc_basic: types 0 0), where deselecting it leaves OBJ_PEN.
    fn finish_pending_ex(&mut self, h: u64, dc_gone: bool) {
        let held = self.held(h);
        let Some(i) = self.index_of(h) else { return };
        let (pending, ty) = match &self.objs[i] {
            Some(Obj::Brush { delete_pending, dead, .. }) => (*delete_pending || *dead, 0),
            Some(Obj::Pen { delete_pending, .. }) => (*delete_pending, if dc_gone { 0 } else { OBJ_PEN }),
            Some(Obj::Font { delete_pending, .. }) => (*delete_pending, OBJ_FONT),
            Some(Obj::Bitmap { delete_pending, selected_in, .. }) => (*delete_pending && *selected_in == 0, OBJ_BITMAP),
            _ => (false, 0),
        };
        if pending && !held {
            self.release(i, ty);
        }
    }

    /// Whether a DC has `h` selected, now or in a state `SaveDC` kept.
    fn held(&self, h: u64) -> bool {
        let h = h as u32;
        self.objs.iter().flatten().any(|o| match o {
            Obj::Dc(d) => {
                d.bitmap == h
                    || core::iter::once(&d.state)
                        .chain(d.saved.iter())
                        .any(|s| s.brush == h || s.pen == h || s.font == h)
            }
            _ => false,
        })
    }

    /// Whether a DC has palette `h` selected.
    fn palette_held(&self, h: u32) -> bool {
        self.objs.iter().flatten().any(|o| match o {
            Obj::Dc(d) => core::iter::once(&d.state).chain(d.saved.iter()).any(|s| s.palette == h),
            _ => false,
        })
    }

    /// `CreatePalette`: a logical palette (its colours are not kept: Poly's
    /// screens are true-colour).
    pub fn create_palette(&mut self) -> u32 {
        self.add(Obj::Palette)
    }

    /// `SelectPalette`: the palette selected before, 0 when `dc` or `pal`
    /// is not what it should be.
    pub fn select_palette(&mut self, dc: u64, pal: u64) -> u32 {
        if !matches!(self.obj(pal), Some(Obj::Palette)) {
            return 0;
        }
        match self.state(dc) {
            Some(s) => core::mem::replace(&mut s.palette, pal as u32),
            None => 0,
        }
    }

    /// `CreateHatchBrush` / `CreatePatternBrush` / `CreateDIBPatternBrushPt`:
    /// a brush of that style. It paints as a solid brush of `color` for
    /// now (the hatch lines' colour; black for a pattern).
    pub fn create_styled_brush(&mut self, style: u32, color: u32, hatch: u64) -> u32 {
        self.add(Obj::Brush {
            style,
            color,
            hatch,
            stock: false,
            deleted: false,
            delete_pending: false,
            dead: false,
            age: 0,
            kept: false,
        })
    }

    /// `DeleteDC`: (result, error).
    pub fn delete_dc(&mut self, h: u64) -> (bool, u32) {
        match self.obj(h) {
            Some(Obj::Dc(_)) => {
                self.free_dc(h, true);
                (true, 0)
            }
            // A DC deleted before: nothing to report (DeleteDC.yaml `result`); no DC at all: 6.
            Some(Obj::DeadDc) => (false, 0),
            _ => (false, ERROR_INVALID_HANDLE),
        }
    }

    /// `DeleteObject` (DeleteObject.yaml). A stock object stays; an object
    /// a DC has selected waits (`delete_pending`) and goes when it is
    /// deselected; a second delete of either fails. A brush or pen that a
    /// DC which has it selected has drawn with stays whole: the call
    /// returns 1 and changes nothing (`second_dc`: GetObject still works,
    /// another DC accepts it and draws in its colour, a second delete
    /// returns 1 again, and when every DC has let go the handle still is
    /// the object). One that a state was only saved with waits like an
    /// unused one, but draws in its own colour in the states that were
    /// saved with it (`savedc_states`, do_brush_uses: gone when the last
    /// state lets go).
    pub fn delete_object(&mut self, h: u64) -> bool {
        let held = self.held(h);
        let used = held && self.held_drawn(h);
        if matches!(
            self.obj(h),
            Some(Obj::Brush { stock: false, deleted: false, delete_pending: false, dead: false, .. })
        ) && !used
        {
            // A brush is deleted: the ones deleted before it while no DC
            // had them stop answering (`handle_after_delete`).
            self.age_deleted_brushes(true);
        }
        if matches!(self.ghost_region, Some((gh, _)) if u64::from(gh) == h) {
            return true;
        }
        let Some(i) = self.index_of(h) else { return false };
        let stock_slot = i <= STOCK_COUNT as usize;
        let Some(o) = self.objs[i].as_mut() else { return false };
        match o {
            Obj::Dc(_) => {
                self.free_dc(h, true);
                true
            }
            Obj::DeadDc | Obj::Dead(_) => false,
            Obj::Brush { stock: true, .. } | Obj::Pen { stock: true, .. } | Obj::Font { stock: true, .. } => true,
            Obj::Brush { kept: true, .. } | Obj::Pen { kept: true, .. } => true,
            Obj::Bitmap { stock: true, .. } => true,
            Obj::Palette | Obj::ColorSpace if stock_slot => true,
            Obj::Brush { deleted, delete_pending, dead, kept, .. } => {
                if *deleted || *delete_pending || *dead {
                    return false;
                }
                if used {
                    *kept = true;
                    return true;
                }
                if held {
                    *delete_pending = true;
                } else {
                    // Observed: a brush deleted while no DC has it stays
                    // readable and can still be selected (it paints white).
                    *deleted = true;
                }
                true
            }
            Obj::Pen { delete_pending, .. } | Obj::Font { delete_pending, .. } => {
                if *delete_pending {
                    return false;
                }
                if used {
                    if let Obj::Pen { kept, .. } = o {
                        *kept = true;
                    }
                    return true;
                }
                if held {
                    *delete_pending = true;
                } else {
                    let ty = if matches!(o, Obj::Pen { .. }) { OBJ_PEN } else { OBJ_FONT };
                    self.release(i, ty);
                }
                true
            }
            Obj::Bitmap { selected_in, delete_pending, .. } => {
                if *delete_pending {
                    return false;
                }
                if *selected_in != 0 {
                    *delete_pending = true;
                } else {
                    self.release(i, OBJ_BITMAP);
                }
                true
            }
            Obj::Region(r) => {
                let r = r.clone();
                self.release(i, OBJ_REGION);
                self.ghost_region = Some((h as u32, r));
                true
            }
            Obj::Palette => {
                // A palette a DC has selected is not deleted: the call
                // fails and it stays (DeleteObject.yaml `palette`).
                if self.palette_held(h as u32) {
                    return false;
                }
                self.release(i, OBJ_PAL);
                true
            }
            // Only the stock one exists; it is not deleted.
            Obj::ColorSpace => false,
        }
    }

    /// `GetObjectType`.
    pub fn object_type(&self, h: u64) -> u32 {
        match self.obj(h) {
            Some(Obj::Dc(d)) => {
                if d.kind == DcKind::Memory {
                    OBJ_MEMDC
                } else {
                    OBJ_DC
                }
            }
            Some(Obj::DeadDc) => OBJ_DC,
            Some(Obj::Dead(ty)) => *ty,
            Some(Obj::Bitmap { .. }) => OBJ_BITMAP,
            Some(Obj::Brush { dead: true, .. }) => 0,
            Some(Obj::Brush { .. }) => OBJ_BRUSH,
            Some(Obj::Pen { .. }) => OBJ_PEN,
            Some(Obj::Font { .. }) => OBJ_FONT,
            Some(Obj::Region(_)) => OBJ_REGION,
            Some(Obj::Palette) => OBJ_PAL,
            Some(Obj::ColorSpace) => 14,
            None => 0,
        }
    }

    /// `GetObjectW` into a buffer of `size` bytes: as [`Gdi::object_bytes`],
    /// but a DIB section answers its `DIBSECTION` (wingdi.h, 104 bytes) when
    /// the buffer holds one (Learn: GetObject; DeleteObject.yaml
    /// `selected_bitmap`), and a font fills a larger buffer than `LOGFONTW`
    /// (observed: 128 bytes for a buffer of 128; the rest of
    /// `ENUMLOGFONTEXW`, 348 bytes, zero here). The layouts are a 64-bit process's.
    pub fn object_bytes_for(&self, h: u64, size: usize) -> Option<Vec<u8>> {
        self.object_bytes_for_width(h, size, 8)
    }

    /// [`Gdi::object_bytes_for`] for a process whose pointers are `ptr` bytes (4 or 8): `BITMAP`,
    /// `LOGBRUSH` and `DIBSECTION` hold a pointer (`bmBits`, `lbHatch`, `dshSection`), so their
    /// size and the offsets after it depend on the width (wingdi.h: `BITMAP` is 24 bytes in a
    /// 32-bit process and 32 in a 64-bit one, `LOGBRUSH` 12 and 16, `DIBSECTION` 84 and 104).
    pub fn object_bytes_for_width(&self, h: u64, size: usize, ptr: usize) -> Option<Vec<u8>> {
        let mut b = self.object_bytes_width(h, ptr)?;
        match self.obj(h)? {
            Obj::Bitmap { bmp, .. } if bmp.dib && size >= dibsection_size(ptr) => {
                let height = bmp.height.unsigned_abs();
                let bih = bitmap_size(ptr);
                b.resize(dibsection_size(ptr), 0);
                b[bih..bih + 4].copy_from_slice(&40u32.to_le_bytes());
                b[bih + 4..bih + 8].copy_from_slice(&bmp.width.to_le_bytes());
                b[bih + 8..bih + 12].copy_from_slice(&height.to_le_bytes());
                b[bih + 12..bih + 14].copy_from_slice(&1u16.to_le_bytes());
                b[bih + 14..bih + 16].copy_from_slice(&bmp.bpp.to_le_bytes());
                b[bih + 20..bih + 24].copy_from_slice(&((bmp.stride as u32) * height).to_le_bytes());
            }
            // DeleteObject.yaml `font_getobject`: min(size asked, 356) bytes.
            Obj::Font { .. } => b.resize(356, 0),
            _ => {}
        }
        Some(b)
    }

    /// Whether `h` is a font (logical or stock).
    pub fn is_font(&self, h: u64) -> bool {
        matches!(self.obj(h), Some(Obj::Font { .. }))
    }

    /// Whether `h` is a region (`GetObject` has nothing to say about one:
    /// 0 with ERROR_INVALID_HANDLE, CreateRectRgn.yaml `in_a_dc`).
    pub fn is_region(&self, h: u64) -> bool {
        matches!(self.obj(h), Some(Obj::Region(_)))
    }

    /// `GetObjectW`'s bytes for an object (`LOGBRUSH`, `BITMAP`, `LOGPEN`,
    /// `LOGFONTW`), in a 64-bit process's layouts.
    pub fn object_bytes(&self, h: u64) -> Option<Vec<u8>> {
        self.object_bytes_width(h, 8)
    }

    /// [`Gdi::object_bytes`] for a process whose pointers are `ptr` bytes (4 or 8).
    pub fn object_bytes_width(&self, h: u64, ptr: usize) -> Option<Vec<u8>> {
        Some(match self.obj(h)? {
            // A brush or pen deleted while selected answers nothing
            // (DeleteObject.yaml `selected_brush_pen`: GetObject 0).
            Obj::Brush { delete_pending: true, .. } | Obj::Pen { delete_pending: true, .. } => return None,
            Obj::Brush { dead: true, .. } => return None,
            Obj::Brush { style, color, hatch, .. } => {
                let mut b = vec![0u8; 8 + ptr];
                b[0..4].copy_from_slice(&style.to_le_bytes());
                b[4..8].copy_from_slice(&color.to_le_bytes());
                b[8..8 + ptr].copy_from_slice(&hatch.to_le_bytes()[..ptr]);
                b
            }
            Obj::Bitmap { bmp, .. } => {
                let mut b = vec![0u8; bitmap_size(ptr)];
                b[4..8].copy_from_slice(&bmp.width.to_le_bytes());
                b[8..12].copy_from_slice(&bmp.height.unsigned_abs().to_le_bytes());
                b[12..16].copy_from_slice(&(bmp.width_bytes() as u32).to_le_bytes());
                b[16..18].copy_from_slice(&1u16.to_le_bytes());
                b[18..20].copy_from_slice(&bmp.bpp.to_le_bytes());
                let bits = if bmp.dib { bmp.bits_address() } else { 0 };
                // `bmBits` follows the two WORDs, at the pointer's alignment.
                let at = bitmap_size(ptr) - ptr;
                b[at..at + ptr].copy_from_slice(&bits.to_le_bytes()[..ptr]);
                b
            }
            Obj::Pen { style, width, color, .. } => {
                let mut b = vec![0u8; 16];
                b[0..4].copy_from_slice(&style.to_le_bytes());
                b[4..8].copy_from_slice(&width.to_le_bytes());
                b[12..16].copy_from_slice(&color.to_le_bytes());
                b
            }
            Obj::Font { face, logfont, .. } => {
                if logfont.len() == 92 {
                    logfont.clone()
                } else {
                    // A stock font (GetObjectW.yaml `stock_fonts`: 92 bytes
                    // and a face name): the LOGFONTW of the raster font.
                    let stock = self.index_of(h).map_or(u32::MAX, |i| i as u32 - 1);
                    stock_logfont(stock, *face)
                }
            }
            _ => return None,
        })
    }

    /// `SelectObject`: the replaced object, or the error.
    pub fn select_object(&mut self, dc: u64, obj: u64) -> Result<u32, u32> {
        if self.dc(dc).is_none() {
            return Err(ERROR_INVALID_HANDLE);
        }
        let kind = match self.obj(obj) {
            // An object whose deletion waits for its DC cannot be selected
            // anywhere (DeleteObject.yaml `selected_brush_pen`: NULL), but a
            // brush no DC has painted with yet (`second_dc`: the second DC
            // accepts it and both paint white); once one has, the handle is
            // dead.
            Some(Obj::Brush { dead: true, .. })
            | Some(Obj::Pen { delete_pending: true, .. })
            | Some(Obj::Font { delete_pending: true, .. })
            | Some(Obj::Bitmap { delete_pending: true, .. }) => return Ok(0),
            Some(Obj::Brush { .. }) => OBJ_BRUSH,
            Some(Obj::Pen { .. }) => OBJ_PEN,
            Some(Obj::Font { .. }) => OBJ_FONT,
            Some(Obj::Bitmap { selected_in, .. }) => {
                if *selected_in != 0 && u64::from(*selected_in) != dc & 0xFFFF_FFFF {
                    return Ok(0);
                }
                OBJ_BITMAP
            }
            // Selecting a region is SelectClipRgn (Learn: SelectObject).
            Some(Obj::Region(_)) => return Ok(self.select_clip_rgn(dc, obj).0 as u32),
            _ => return Ok(0),
        };
        let h = obj as u32;
        let d = self.dc_mut(dc).expect("checked");
        let old = match kind {
            OBJ_BRUSH => {
                d.state.brush_used = false;
                d.state.brush_drawn = false;
                core::mem::replace(&mut d.state.brush, h)
            }
            OBJ_PEN => {
                d.state.pen_used = false;
                d.state.pen_drawn = false;
                core::mem::replace(&mut d.state.pen, h)
            }
            OBJ_FONT => core::mem::replace(&mut d.state.font, h),
            _ => {
                if d.kind != DcKind::Memory {
                    return Ok(0);
                }
                let old = core::mem::replace(&mut d.bitmap, h);
                if let Some(Obj::Bitmap { selected_in, .. }) = self.obj_mut(u64::from(old)) {
                    *selected_in = 0;
                }
                if let Some(Obj::Bitmap { selected_in, stock: false, .. }) = self.obj_mut(obj) {
                    *selected_in = dc as u32;
                }
                self.finish_pending(u64::from(old));
                return Ok(old);
            }
        };
        self.finish_pending(u64::from(old));
        Ok(old)
    }

    /// `GetCurrentObject`.
    pub fn current_object(&self, dc: u64, kind: u32) -> u32 {
        let Some(d) = self.dc(dc) else { return 0 };
        match kind {
            OBJ_PEN => d.state.pen,
            OBJ_BRUSH => d.state.brush,
            OBJ_FONT => d.state.font,
            OBJ_BITMAP => d.bitmap,
            OBJ_PAL => d.state.palette,
            _ => 0,
        }
    }

    // ----- creating objects

    pub fn create_solid_brush(&mut self, color: u32) -> u32 {
        self.add(Obj::Brush {
            style: BS_SOLID,
            color,
            hatch: 0,
            stock: false,
            deleted: false,
            delete_pending: false,
            dead: false,
            age: 0,
            kept: false,
        })
    }

    pub fn create_pen(&mut self, style: u32, width: i32, color: u32) -> u32 {
        self.add(Obj::Pen { style, width, color, stock: false, delete_pending: false, kept: false })
    }

    /// `CreateFontIndirectW`: the font mapper (ADR 0142, `crate::fontmap`)
    /// picks the font from the face name, pitch and family and the height:
    /// an outline font of Poly's font store when its file is there (see
    /// [`Gdi::set_font_loader`]), else a bitmap face. A `LOGFONTW` that is
    /// too short gives the system font's face.
    pub fn create_font(&mut self, logfont: &[u8]) -> u32 {
        self.add(Obj::Font {
            face: Face::System,
            stock: false,
            logfont: logfont.to_vec(),
            mapped: Cell::new(None),
            delete_pending: false,
        })
    }

    /// `CreateBitmap`: monochrome for 1 bit per pixel, else 32 bits;
    /// `bits` (rows rounded to 2 bytes) initialise it.
    pub fn create_bitmap(&mut self, w: i32, h: i32, bpp: u16, bits: Option<&[u8]>) -> u32 {
        let (w, h) = if w <= 0 || h <= 0 { (1, 1) } else { (w, h) };
        let mut b = Bitmap::ddb(w, h, bpp);
        if let Some(src) = bits {
            let src_stride = (w as usize * usize::from(b.bpp)).div_ceil(16) * 2;
            for y in 0..h {
                for x in 0..w {
                    let off = y as usize * src_stride;
                    let v = if b.bpp == 1 {
                        src.get(off + x as usize / 8).map_or(0, |&byte| u32::from(byte >> (7 - x % 8)) & 1)
                    } else {
                        let o = off + x as usize * 4;
                        src.get(o..o + 4).map_or(0, |q| u32::from_le_bytes([q[0], q[1], q[2], q[3]]))
                    };
                    b.set_raw(x, y, v);
                }
            }
        }
        self.add(Obj::Bitmap { bmp: b, selected_in: 0, delete_pending: false, stock: false })
    }

    /// `CreateCompatibleBitmap`: the format of the DC's bitmap (a memory
    /// DC with its default bitmap: monochrome), 32 bits for display DCs;
    /// 0x0 is a 1x1 monochrome bitmap.
    pub fn create_compatible_bitmap(&mut self, dc: u64, w: i32, h: i32) -> u32 {
        let Some(d) = self.dc(dc) else { return 0 };
        if w == 0 || h == 0 {
            return self.create_bitmap(1, 1, 1, None);
        }
        let bpp = match d.kind {
            DcKind::Memory => match self.obj(u64::from(d.bitmap)) {
                Some(Obj::Bitmap { bmp, .. }) if bmp.bpp != 1 => 32,
                _ => 1,
            },
            DcKind::Display { .. } => 32,
        };
        self.create_bitmap(w, h, bpp, None)
    }

    /// Check a `BITMAPINFO` for `CreateDIBSection` (`CreateDIBSection.yaml`):
    /// (width, height, bpp, colours, bytes) or the error code.
    pub fn check_dib(info: &[u8]) -> Result<(i32, i32, u16, Vec<u32>, usize), u32> {
        let rd32 = |o: usize| info.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let rd16 = |o: usize| info.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let size = rd32(0).ok_or(0u32)?;
        if !(40..=124).contains(&size) {
            return Err(0);
        }
        let w = rd32(4).ok_or(0u32)? as i32;
        let h = rd32(8).ok_or(0u32)? as i32;
        let planes = rd16(12).ok_or(0u32)?;
        let bpp = rd16(14).ok_or(0u32)?;
        let compression = rd32(16).ok_or(0u32)?;
        let clr_used = rd32(32).unwrap_or(0);
        if planes != 1 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        if !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) || w <= 0 || h == 0 || compression != 0 {
            return Err(0);
        }
        let stride = Bitmap::dib_stride(w, bpp);
        let bytes = (stride as u64).checked_mul(u64::from(h.unsigned_abs())).ok_or(0u32)?;
        if bytes > 1 << 30 {
            return Err(0);
        }
        let mut colors = Vec::new();
        if bpp <= 8 {
            let n = if clr_used == 0 { 1usize << bpp } else { (clr_used as usize).min(1 << bpp) };
            for i in 0..n {
                colors.push(rd32(size as usize + 4 * i).unwrap_or(0) & 0x00FF_FFFF);
            }
        }
        Ok((w, h, bpp, colors, bytes as usize))
    }

    /// Make a DIB section over `bits` (zeroed memory of `bytes` bytes the
    /// caller allocated for `check_dib`'s answer).
    pub fn create_dib(&mut self, w: i32, h: i32, bpp: u16, colors: Vec<u32>, bits: u64, bytes: usize) -> u32 {
        let b = Bitmap {
            width: w,
            height: h.abs(),
            bpp,
            stride: Bitmap::dib_stride(w, bpp),
            top_down: h < 0,
            dib: true,
            colors,
            storage: Storage::External(bits, bytes),
            drawn: None,
        };
        self.add(Obj::Bitmap { bmp: b, selected_in: 0, delete_pending: false, stock: false })
    }

    /// What was drawn on bitmap `h` since the last call: left, top, right,
    /// bottom (exclusive); `None` for nothing or no bitmap (ADR 0219).
    pub fn take_drawn(&mut self, h: u64) -> Option<[i32; 4]> {
        match self.obj_mut(h) {
            Some(Obj::Bitmap { bmp, .. }) => bmp.take_drawn(),
            _ => None,
        }
    }

    /// The memory of a DIB section whose object is gone, for the caller to
    /// free: none while the object exists.
    pub fn dib_memory(&self, h: u64) -> Option<(u64, usize)> {
        match self.obj(h) {
            Some(Obj::Bitmap { bmp: Bitmap { storage: Storage::External(a, n), .. }, .. }) => Some((*a, *n)),
            _ => None,
        }
    }

    // ----- DC attributes

    fn state(&mut self, dc: u64) -> Option<&mut DcState> {
        self.dc_mut(dc).map(|d| &mut d.state)
    }

    pub fn set_text_color(&mut self, dc: u64, c: u32) -> u32 {
        self.state(dc).map_or(CLR_INVALID, |s| core::mem::replace(&mut s.text, c))
    }
    pub fn text_color(&mut self, dc: u64) -> u32 {
        self.state(dc).map_or(CLR_INVALID, |s| s.text)
    }
    pub fn set_bk_color(&mut self, dc: u64, c: u32) -> u32 {
        self.state(dc).map_or(CLR_INVALID, |s| core::mem::replace(&mut s.bk, c))
    }
    pub fn bk_color(&mut self, dc: u64) -> u32 {
        self.state(dc).map_or(CLR_INVALID, |s| s.bk)
    }
    pub fn set_bk_mode(&mut self, dc: u64, m: i32) -> i32 {
        self.state(dc).map_or(0, |s| core::mem::replace(&mut s.bk_mode, m))
    }
    pub fn bk_mode(&mut self, dc: u64) -> i32 {
        self.state(dc).map_or(0, |s| s.bk_mode)
    }
    /// `SetROP2`: the previous mode, 0 for a mode outside `R2_BLACK` (1) to `R2_LAST` (16) or a bad DC.
    /// Drawing does not honour any mode but `R2_COPYPEN` yet; the mode is kept for `GetROP2`.
    pub fn set_rop2(&mut self, dc: u64, mode: i32) -> i32 {
        if !(1..=16).contains(&mode) {
            return 0;
        }
        self.state(dc).map_or(0, |s| core::mem::replace(&mut s.rop2, mode))
    }
    pub fn rop2(&mut self, dc: u64) -> i32 {
        self.state(dc).map_or(0, |s| s.rop2)
    }
    pub fn set_text_align(&mut self, dc: u64, a: u32) -> u32 {
        self.state(dc).map_or(0xFFFF_FFFF, |s| core::mem::replace(&mut s.align, a))
    }
    pub fn text_align(&mut self, dc: u64) -> u32 {
        self.state(dc).map_or(0xFFFF_FFFF, |s| s.align)
    }
    /// `GetCurrentPositionEx`: the current position (`MoveToEx`, `LineTo`,
    /// `TA_UPDATECP` text).
    pub fn current_position(&mut self, dc: u64) -> Option<(i32, i32)> {
        self.state(dc).map(|s| s.pos)
    }
    pub fn set_dc_brush_color(&mut self, dc: u64, c: u32) -> u32 {
        self.state(dc).map_or(CLR_INVALID, |s| core::mem::replace(&mut s.dc_brush, c))
    }
    pub fn set_dc_pen_color(&mut self, dc: u64, c: u32) -> u32 {
        self.state(dc).map_or(CLR_INVALID, |s| core::mem::replace(&mut s.dc_pen, c))
    }

    /// `MoveToEx`: the previous position.
    pub fn move_to(&mut self, dc: u64, x: i32, y: i32) -> Option<(i32, i32)> {
        self.state(dc).map(|s| core::mem::replace(&mut s.pos, (x, y)))
    }

    /// `SaveDC`: the new level (0 on failure).
    pub fn save_dc(&mut self, dc: u64) -> i32 {
        // Saving the state takes the brush and the pen as the DC's own: one
        // that is deleted afterwards still draws in its colour, also when
        // the DC never drew with it (DeleteObject.yaml `selected_brush_pen`).
        let Some(d) = self.dc(dc) else { return 0 };
        let (brush, pen) = (d.state.brush, d.state.pen);
        let brush_alive =
            matches!(self.obj(u64::from(brush)), Some(Obj::Brush { deleted: false, delete_pending: false, .. }));
        let pen_alive = matches!(self.obj(u64::from(pen)), Some(Obj::Pen { delete_pending: false, .. }));
        let Some(d) = self.dc_mut(dc) else { return 0 };
        d.state.brush_used |= brush_alive;
        d.state.pen_used |= pen_alive;
        d.saved.push(d.state.clone());
        d.saved.len() as i32
    }

    /// `RestoreDC`.
    pub fn restore_dc(&mut self, dc: u64, level: i32) -> bool {
        let Some(d) = self.dc_mut(dc) else { return false };
        let n = d.saved.len() as i32;
        let target = if level < 0 { n + level } else { level - 1 };
        if target < 0 || target >= n {
            return false;
        }
        let dropped: Vec<DcState> = d.saved.drain(target as usize + 1..).collect();
        let old = core::mem::replace(&mut d.state, d.saved.pop().expect("present"));
        // What only the dropped states had selected and waits to be deleted
        // goes now.
        for st in dropped.iter().chain(core::iter::once(&old)) {
            for o in [st.brush, st.pen, st.font] {
                self.finish_pending(u64::from(o));
            }
        }
        true
    }

    /// `GetDeviceCaps` (GetSystemMetrics.yaml `device_caps_screen`): the
    /// screen's capabilities, the same for every DC (the screen's, a
    /// window's, a memory DC); an index that is not defined answers 0;
    /// `None`: not a DC (ERROR_INVALID_HANDLE).
    pub fn device_caps(&self, dc: u64, index: i32) -> Option<i32> {
        self.dc(dc)?;
        // Millimetres at 96 pixels per inch, rounded.
        let mm = |px: i32| (px * 254 + 480) / 960;
        Some(match index {
            0 => 0x4000,                    // DRIVERVERSION
            2 => 1,                         // TECHNOLOGY: DT_RASDISPLAY
            4 => mm(self.screen.width),     // HORZSIZE
            6 => mm(self.screen.height),    // VERTSIZE
            8 | 118 => self.screen.width,   // HORZRES, DESKTOPHORZRES
            10 | 117 => self.screen.height, // VERTRES, DESKTOPVERTRES
            12 => 32,                       // BITSPIXEL
            14 => 1,                        // PLANES
            16 | 18 | 24 => -1,             // NUMBRUSHES, NUMPENS, NUMCOLORS
            28 => 511,                      // CURVECAPS
            30 => 254,                      // LINECAPS
            32 => 255,                      // POLYGONALCAPS
            34 => 30727,                    // TEXTCAPS
            36 => 1,                        // CLIPCAPS: CP_RECTANGLE
            38 => 32409,                    // RASTERCAPS
            40 | 42 => 36,                  // ASPECTX, ASPECTY
            44 => 51,                       // ASPECTXY
            88 | 90 => 96,                  // LOGPIXELSX, LOGPIXELSY
            106 => 20,                      // NUMRESERVED
            108 => 24,                      // COLORRES
            116 => 60,                      // VREFRESH
            119 => 1,                       // BLTALIGNMENT
            121 => 2,                       // COLORMGMTCAPS: CM_GAMMA_RAMP
            _ => 0,
        })
    }

    // ----- regions (`CreateRectRgn.yaml`, `CombineRgn.yaml`, `GetRgnBox.yaml`, `PtInRegion.yaml`)

    /// The region behind a handle.
    /// The region deleted last, while its handle still answers.
    fn ghost(&self, h: u64) -> Option<&Region> {
        self.ghost_region.as_ref().filter(|(gh, _)| u64::from(*gh) == h).map(|(_, r)| r)
    }

    pub fn region(&self, h: u64) -> Option<&Region> {
        match self.obj(h) {
            Some(Obj::Region(r)) => Some(r),
            _ => None,
        }
    }

    fn region_mut(&mut self, h: u64) -> Option<&mut Region> {
        match self.obj_mut(h) {
            Some(Obj::Region(r)) => Some(r),
            _ => None,
        }
    }

    /// `CreateRectRgn`: the new region, or the error for coordinates
    /// outside -2^27..2^27-1.
    pub fn create_rect_rgn(&mut self, r: Rect) -> Result<u32, u32> {
        if ![r.left, r.top, r.right, r.bottom].into_iter().all(rgn_coord_ok) {
            return Err(ERROR_INVALID_PARAMETER);
        }
        Ok(self.create_region(Region::from_rect(r)))
    }

    /// A new region handle for `rgn`.
    pub fn create_region(&mut self, rgn: Region) -> u32 {
        self.add(Obj::Region(rgn))
    }

    /// The system takes a region over (`SetWindowRgn`): its pixels, and the
    /// handle is no object at all from then on (`GetObjectType` 0 at once,
    /// where a deleted region still answers OBJ_REGION for a while;
    /// SetWindowRgn.yaml `ownership`). `None` when `h` is not a region.
    pub fn take_region(&mut self, h: u64) -> Option<Region> {
        let i = self.index_of(h)?;
        if !matches!(self.objs[i], Some(Obj::Region(_))) {
            return None;
        }
        let Some(Obj::Region(r)) = self.objs[i].take() else { return None };
        self.release(i, 0);
        Some(r)
    }

    /// `SetRectRgn`: any coordinates are kept (observed); false when `h`
    /// is not a region.
    pub fn set_rect_rgn(&mut self, h: u64, r: Rect) -> bool {
        // Observed: on a region deleted just before the call still answers
        // 1 (CreateRectRgn.yaml `indirect_and_set`; nothing is changed).
        if matches!(self.obj(h), Some(Obj::Dead(OBJ_REGION))) {
            return true;
        }
        let Some(rgn) = self.region_mut(h) else { return false };
        *rgn = Region::from_rect(r);
        true
    }

    /// Replace a region's contents: its new kind, ERROR (0) when `h` is not
    /// a region.
    pub fn set_region(&mut self, h: u64, rgn: Region) -> i32 {
        let Some(r) = self.region_mut(h) else { return 0 };
        *r = rgn;
        r.kind()
    }

    /// `CombineRgn`: (kind, error); the destination is untouched on error.
    pub fn combine_rgn(&mut self, dst: u64, src1: u64, src2: u64, mode: i32) -> (i32, u32) {
        if !(RGN_AND..=RGN_COPY).contains(&mode) {
            return (0, ERROR_INVALID_PARAMETER);
        }
        if self.region(dst).is_none() {
            return (0, ERROR_INVALID_HANDLE);
        }
        let Some(a) = self.region(src1) else { return (0, ERROR_INVALID_HANDLE) };
        let out = if mode == RGN_COPY {
            a.clone()
        } else {
            let Some(b) = self.region(src2) else { return (0, ERROR_INVALID_HANDLE) };
            a.combine(b, mode).expect("mode checked")
        };
        let kind = out.kind();
        *self.region_mut(dst).expect("checked") = out;
        (kind, 0)
    }

    /// `GetRgnBox`: (kind, box); `None` when `h` is not a region.
    pub fn rgn_box(&self, h: u64) -> Option<(i32, Rect)> {
        self.region(h).or_else(|| self.ghost(h)).map(|r| (r.kind(), r.bounds()))
    }

    /// `OffsetRgn`: the kind, or ERROR (0) when `h` is not a region or a
    /// coordinate would leave -2^27..2^27-1 (the region stays as it was).
    pub fn offset_rgn(&mut self, h: u64, dx: i32, dy: i32) -> i32 {
        let Some(rgn) = self.region_mut(h) else { return 0 };
        let mut moved = rgn.clone();
        let fits = moved.offset(dx, dy)
            && moved.rects().iter().all(|r| [r.left, r.top, r.right, r.bottom].into_iter().all(rgn_coord_ok));
        if !fits {
            return 0;
        }
        *rgn = moved;
        rgn.kind()
    }

    /// `EqualRgn`: 1 when both are regions with the same pixels.
    pub fn equal_rgn(&self, a: u64, b: u64) -> i32 {
        match (self.region(a), self.region(b)) {
            (Some(a), Some(b)) => i32::from(a == b),
            _ => 0,
        }
    }

    /// `GetRegionData`'s bytes: an `RGNDATAHEADER` (`wingdi.h`: dwSize 32,
    /// iType RDH_RECTANGLES 1, nCount, nRgnSize, rcBound) and the
    /// rectangles.
    pub fn region_data(&self, h: u64) -> Option<Vec<u8>> {
        const RDH_RECTANGLES: u32 = 1;
        let rgn = self.region(h)?;
        let mut b = Vec::with_capacity(32 + 16 * rgn.rects().len());
        let n = rgn.rects().len() as u32;
        for v in [32, RDH_RECTANGLES, n, 16 * n] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for r in core::iter::once(rgn.bounds()).chain(rgn.rects().iter().copied()) {
            for v in [r.left, r.top, r.right, r.bottom] {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        Some(b)
    }

    /// `PtInRegion`: whether the point is in it, or the error.
    pub fn pt_in_region(&self, h: u64, x: i32, y: i32) -> Result<bool, u32> {
        self.region(h).or_else(|| self.ghost(h)).map(|r| r.contains_point(x, y)).ok_or(ERROR_INVALID_HANDLE)
    }

    /// `RectInRegion`: `None` when `h` is not a region (no error set).
    pub fn rect_in_region(&self, h: u64, r: Rect) -> Option<bool> {
        self.region(h).map(|g| g.intersects_rect(r))
    }

    // ----- clipping (`GetClipBox.yaml`, `SelectClipRgn.yaml`)

    /// What a DC can draw on, in device coordinates, before its clip
    /// region: a memory DC's bitmap; a window DC's visible region; the
    /// surface bitmap or the screen for display DCs nobody described.
    fn surface_region(&self, d: &Dc) -> Region {
        let bitmap = match d.kind {
            DcKind::Memory => Some(d.bitmap),
            DcKind::Display { .. } => d.surface,
        };
        let base = match (&d.vis, bitmap.and_then(|h| self.obj(u64::from(h)))) {
            (Some(v), _) if d.kind != DcKind::Memory => v.clone(),
            (_, Some(Obj::Bitmap { bmp, .. })) => Region::from_rect(Rect::new(0, 0, bmp.width, bmp.height)),
            _ => Region::from_rect(Rect::new(0, 0, self.screen.width, self.screen.height)),
        };
        match &d.sys_clip {
            Some(s) => base.intersect(s),
            None => base,
        }
    }

    /// What drawing on a DC reaches, in device coordinates: the surface
    /// within the clip region.
    fn drawable(&self, d: &Dc) -> Region {
        let s = self.surface_region(d);
        match &d.state.clip {
            Some(c) => s.intersect(c),
            None => s,
        }
    }

    /// `GetClipBox`: (kind, box in logical coordinates); kind 0 for a bad
    /// DC.
    pub fn clip_box(&self, dc: u64) -> (i32, Rect) {
        let Some(d) = self.dc(dc) else { return (0, Rect::default()) };
        let r = self.drawable(d);
        if r.is_empty() {
            return (NULLREGION, Rect::default());
        }
        (r.kind(), d.state.unmap_rect(r.bounds()))
    }

    /// `PtVisible`: whether the logical point is within what the DC draws
    /// on (BeginPaint.yaml `visible_points`: inside the update region of a
    /// paint DC and not cut away by the windows that clip it); `None` for
    /// a bad DC.
    pub fn pt_visible(&self, dc: u64, x: i32, y: i32) -> Option<bool> {
        let d = self.dc(dc)?;
        let (x, y) = d.state.map(x, y);
        Some(self.drawable(d).contains_point(x, y))
    }

    /// `RectVisible`: whether any part of the logical rectangle is within
    /// what the DC draws on; `None` for a bad DC.
    pub fn rect_visible(&self, dc: u64, r: Rect) -> Option<bool> {
        let d = self.dc(dc)?;
        Some(self.drawable(d).intersects_rect(d.state.map_rect(r.normalized())))
    }

    /// The kind of what a DC draws on now (the clip calls' result).
    fn drawable_kind(&self, dc: u64) -> i32 {
        self.dc(dc).map_or(0, |d| self.drawable(d).kind())
    }

    /// `SelectClipRgn`: (kind, error). A copy of the region becomes the
    /// clip region (device coordinates); none removes it (SIMPLEREGION); a
    /// handle that is no region fails without an error.
    pub fn select_clip_rgn(&mut self, dc: u64, rgn: u64) -> (i32, u32) {
        self.ext_select_clip_rgn(dc, rgn, RGN_COPY)
    }

    /// `ExtSelectClipRgn`: (kind, error). The modes combine the region with
    /// the clip region (none: the whole surface); RGN_COPY replaces it.
    pub fn ext_select_clip_rgn(&mut self, dc: u64, rgn: u64, mode: i32) -> (i32, u32) {
        let Some(d) = self.dc(dc) else { return (0, ERROR_INVALID_HANDLE) };
        if !(RGN_AND..=RGN_COPY).contains(&mode) {
            return (0, ERROR_INVALID_PARAMETER);
        }
        let new = if rgn == 0 {
            if mode != RGN_COPY {
                return (0, 0);
            }
            None
        } else {
            let Some(r) = self.region(rgn) else { return (0, 0) };
            if mode == RGN_COPY {
                Some(r.clone())
            } else {
                let base = d.state.clip.clone().unwrap_or_else(|| self.surface_region(d));
                base.combine(r, mode)
            }
        };
        let removed = new.is_none();
        self.dc_mut(dc).expect("checked").state.clip = new;
        if removed { (SIMPLEREGION, 0) } else { (self.drawable_kind(dc), 0) }
    }

    /// `GetClipRgn`: 1 and the clip region copied into `rgn`, 0 without a
    /// clip region, -1 for a bad DC or region (with the error).
    pub fn clip_rgn(&mut self, dc: u64, rgn: u64) -> (i32, u32) {
        let Some(d) = self.dc(dc) else { return (-1, ERROR_INVALID_PARAMETER) };
        let Some(c) = d.state.clip.clone() else { return (0, 0) };
        let Some(out) = self.region_mut(rgn) else { return (-1, ERROR_INVALID_HANDLE) };
        *out = c;
        (1, 0)
    }

    /// `IntersectClipRect` (`exclude` false) and `ExcludeClipRect`: the
    /// clip region (none: the surface) within / less a logical rectangle;
    /// (COMPLEXREGION, or NULLREGION when nothing is left, observed; error).
    pub fn clip_rect(&mut self, dc: u64, r: Rect, exclude: bool) -> (i32, u32) {
        let Some(d) = self.dc(dc) else { return (0, ERROR_INVALID_HANDLE) };
        let r = Region::from_rect(d.state.map_rect(r.normalized()));
        let base = d.state.clip.clone().unwrap_or_else(|| self.surface_region(d));
        let new = if exclude { base.subtract(&r) } else { base.intersect(&r) };
        self.dc_mut(dc).expect("checked").state.clip = Some(new);
        (if self.drawable_kind(dc) == NULLREGION { NULLREGION } else { COMPLEXREGION }, 0)
    }

    /// `GetRandomRgn`: SYSRGN copies the system region (what the DC can
    /// draw on, in screen coordinates) into `rgn`: 1; -1 on failure.
    pub fn random_rgn(&mut self, dc: u64, rgn: u64, which: i32) -> i32 {
        let Some(d) = self.dc(dc) else { return -1 };
        if which != SYSRGN {
            return -1;
        }
        let sys = self.surface_region(d).offset_by(d.vis_origin.0, d.vis_origin.1);
        let Some(out) = self.region_mut(rgn) else { return -1 };
        *out = sys;
        1
    }

    /// `SetViewportOrgEx` (`viewport`) / `SetWindowOrgEx`: the old origin.
    pub fn set_origin(&mut self, dc: u64, viewport: bool, x: i32, y: i32) -> Option<(i32, i32)> {
        let s = self.state(dc)?;
        let o = if viewport { &mut s.viewport_org } else { &mut s.window_org };
        Some(core::mem::replace(o, (x, y)))
    }

    /// The error a call taking a DC reports for a handle that is not one: none for a DC that was
    /// deleted (`OffsetWindowOrgEx.yaml` `deleted_dc`), `ERROR_INVALID_HANDLE` otherwise.
    fn not_a_dc_error(&self, dc: u64) -> u32 {
        if matches!(self.obj(dc), Some(Obj::DeadDc)) { 0 } else { ERROR_INVALID_HANDLE }
    }

    /// `GetViewportOrgEx` (`viewport`) / `GetWindowOrgEx`.
    pub fn origin(&self, dc: u64, viewport: bool) -> Option<(i32, i32)> {
        let s = &self.dc(dc)?.state;
        Some(if viewport { s.viewport_org } else { s.window_org })
    }

    /// `OffsetViewportOrgEx` (`viewport`) / `OffsetWindowOrgEx`: the origin moves by (`dx`, `dy`),
    /// wrapping as 32-bit integers (`OffsetWindowOrgEx.yaml` `wrap`); the old origin, or the error
    /// to report.
    pub fn offset_origin(&mut self, dc: u64, viewport: bool, dx: i32, dy: i32) -> Result<(i32, i32), u32> {
        let error = self.not_a_dc_error(dc);
        let s = self.state(dc).ok_or(error)?;
        let o = if viewport { &mut s.viewport_org } else { &mut s.window_org };
        let old = *o;
        *o = (old.0.wrapping_add(dx), old.1.wrapping_add(dy));
        Ok(old)
    }

    /// `GetMapMode`: 0 for a bad DC.
    pub fn map_mode(&self, dc: u64) -> i32 {
        self.dc(dc).map_or(0, |d| d.state.map_mode)
    }

    /// `SetMapMode`: the old mode, or the error (`ERROR_INVALID_PARAMETER` for a mode out of
    /// range). `MM_TEXT` resets the extents to 1:1, the fixed modes and `MM_ISOTROPIC` set theirs
    /// (`shapes::fixed_extents`), `MM_ANISOTROPIC` keeps the current ones.
    pub fn set_map_mode(&mut self, dc: u64, mode: i32) -> Result<i32, u32> {
        let error = self.not_a_dc_error(dc);
        let s = self.state(dc).ok_or(error)?;
        if !(MM_TEXT..=MM_ANISOTROPIC).contains(&mode) {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let old = core::mem::replace(&mut s.map_mode, mode);
        if mode == MM_TEXT {
            s.window_ext = (1, 1);
            s.viewport_ext = (1, 1);
        } else if let Some((w, v)) = shapes::fixed_extents(mode) {
            s.window_ext = w;
            s.viewport_ext = v;
        }
        Ok(old)
    }

    /// `GetViewportExtEx` (`viewport`) / `GetWindowExtEx`.
    pub fn extent(&self, dc: u64, viewport: bool) -> Option<(i32, i32)> {
        let s = &self.dc(dc)?.state;
        Some(if viewport { s.viewport_ext } else { s.window_ext })
    }

    /// `SetViewportExtEx` (`viewport`) / `SetWindowExtEx`: the old extent. Only `MM_ISOTROPIC`
    /// and `MM_ANISOTROPIC` take a new one (Learn: the other modes ignore the call); a zero
    /// extent fails; `MM_ISOTROPIC` then evens out the viewport extent.
    pub fn set_extent(&mut self, dc: u64, viewport: bool, x: i32, y: i32) -> Result<(i32, i32), u32> {
        let error = self.not_a_dc_error(dc);
        let s = self.state(dc).ok_or(error)?;
        let old = if viewport { s.viewport_ext } else { s.window_ext };
        if s.map_mode != MM_ISOTROPIC && s.map_mode != MM_ANISOTROPIC {
            return Ok(old);
        }
        if x == 0 || y == 0 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        if viewport {
            s.viewport_ext = (x, y);
        } else {
            s.window_ext = (x, y);
        }
        if s.map_mode == MM_ISOTROPIC {
            s.viewport_ext = shapes::isotropic(s.window_ext, s.viewport_ext);
        }
        Ok(old)
    }

    /// `LPtoDP` (`to_device`) / `DPtoLP` of `points` in place; false for a bad DC.
    pub fn convert_points(&self, dc: u64, to_device: bool, points: &mut [(i32, i32)]) -> bool {
        let Some(d) = self.dc(dc) else { return false };
        for p in points.iter_mut() {
            *p = if to_device { d.state.lp_to_dp(p.0, p.1) } else { d.state.dp_to_lp(p.0, p.1) };
        }
        true
    }

    /// `SetBrushOrgEx`: the old brush origin.
    pub fn set_brush_org(&mut self, dc: u64, x: i32, y: i32) -> Option<(i32, i32)> {
        let s = self.state(dc)?;
        Some(core::mem::replace(&mut s.brush_org, (x, y)))
    }

    /// `GetBrushOrgEx`.
    pub fn brush_org(&self, dc: u64) -> Option<(i32, i32)> {
        Some(self.dc(dc)?.state.brush_org)
    }

    /// Paint `area` (device coordinates) of the DC's bitmap with `color` under the DC's binary
    /// raster operation, within the clip; `hatch`: only the pattern's pixels get `color`, the
    /// others the background colour when the background mode is opaque (Learn, "Hatch styles",
    /// `SetBkMode`), the pattern starting at the brush origin.
    fn paint_area(&mut self, dc: u64, area: &Region, color: Rgb, hatch: Option<u32>, state: &DcState) {
        let code = shapes::rop2_code(state.rop2);
        let bk = (state.bk_mode == OPAQUE).then(|| Rgb::from_colorref(state.bk));
        let org = state.brush_org;
        self.with_target(dc, |b, _, clip, _| {
            let fore = b.from_rgb(color);
            let back = bk.map(|c| b.from_rgb(c));
            let mask = b.raw_mask();
            let solid32 = if b.bpp == 32 && hatch.is_none() {
                match code {
                    0x00 => Some(0u32),
                    0xF0 => Some(fore & mask),
                    0xFF => Some(mask),
                    _ => None,
                }
            } else {
                None
            };
            for piece in clip.rects() {
                for r in area.rects() {
                    let r = r.intersect(piece);
                    if r.is_empty() {
                        continue;
                    }
                    if let Some(v) = solid32 {
                        b.fill_rect32(r.left, r.top, r.right - r.left, r.bottom - r.top, v);
                        continue;
                    }
                    for y in r.top..r.bottom {
                        for x in r.left..r.right {
                            let p = match hatch {
                                None => fore,
                                Some(style) => {
                                    if shapes::hatch_bit(style, x.wrapping_sub(org.0), y.wrapping_sub(org.1)) {
                                        fore
                                    } else if let Some(bk) = back {
                                        bk
                                    } else {
                                        continue;
                                    }
                                }
                            };
                            let d = b.raw(x, y);
                            b.set_raw(x, y, rop3(code, p, 0, d) & mask);
                        }
                    }
                }
            }
        });
    }

    /// Paint `area` with brush `brush` (a handle): its colour and, for a hatched brush, its
    /// pattern; nothing for a null brush.
    fn paint_brush_area(&mut self, dc: u64, area: &Region, brush: u32, state: &DcState) {
        let Some(color) = self.handle_brush_color(brush, state) else { return };
        let hatch = match self.obj(u64::from(brush)) {
            Some(Obj::Brush { style: BS_HATCHED, hatch, .. }) => Some(*hatch as u32),
            _ => None,
        };
        self.paint_area(dc, area, color, hatch, state);
    }

    /// A region of logical coordinates in device coordinates.
    fn device_region(&self, dc: u64, rgn: &Region) -> Region {
        let rects: Vec<Rect> = rgn.rects().iter().map(|r| self.device_rect(dc, *r)).collect();
        Region::from_rects(&rects)
    }

    /// `FrameRgn` (`FrameRgn.yaml`): a border `w` x `h` logical units wide inside region `rgn`,
    /// painted with `brush`; (result, error to set).
    pub fn frame_rgn(&mut self, dc: u64, rgn: u64, brush: u64, w: i32, h: i32) -> (bool, u32) {
        let Some(d) = self.dc(dc) else { return (false, ERROR_INVALID_HANDLE) };
        let state = d.state.clone();
        // `zero_width`, and `large`: -2^31 fails, ±(2^31 - 1) paints like 1.
        if w == 0 || h == 0 || w == i32::MIN || h == i32::MIN {
            return (false, 0);
        }
        let Some(region) = self.region(rgn).cloned() else { return (false, 0) };
        match self.obj(brush) {
            Some(Obj::Brush { .. }) => {}
            // `pen_as_brush`.
            Some(Obj::Pen { .. }) => return (true, 0),
            _ => return (false, 0),
        }
        let size = |v: i32| if v.unsigned_abs() == i32::MAX as u32 { 1 } else { i64::from(v).abs() };
        let (dw, dh) = state.device_lengths(size(w), size(h));
        let device = self.device_region(dc, &region);
        let painted = shapes::frame(&device, dw.max(1), dh.max(1));
        if brush as u32 == state.brush {
            self.mark_used(dc, true, false);
        }
        self.paint_brush_area(dc, &painted, brush as u32, &state);
        (true, 0)
    }

    /// `AlphaBlend` / `GdiAlphaBlend` (`specs/windows/msimg32.dll/AlphaBlend.yaml`): the source
    /// rectangle of `src` blended onto the destination rectangle of `dst` (logical units of each
    /// DC), stretched by picking source pixels; (result, error to set).
    #[allow(clippy::too_many_arguments)]
    pub fn alpha_blend(
        &mut self,
        dst: u64,
        dest: (i32, i32, i32, i32),
        src: u64,
        source: (i32, i32, i32, i32),
        blend: u32,
    ) -> (bool, u32) {
        use crate::alphablend::{AC_SRC_ALPHA, BlendFunction, blend_constant, blend_premultiplied, source_index};
        let Some(d) = self.dc(dst) else { return (false, ERROR_INVALID_HANDLE) };
        let dstate = d.state.clone();
        if src == 0 {
            return (false, 0);
        }
        let Some(s) = self.dc(src) else { return (false, ERROR_INVALID_PARAMETER) };
        let sstate = s.state.clone();
        let f = BlendFunction::from_u32(blend);
        if !f.valid() {
            return (false, ERROR_INVALID_PARAMETER);
        }
        let (x, y, w, h) = dest;
        let (sx, sy, sw, sh) = source;
        if w < 0 || h < 0 || sw < 0 || sh < 0 {
            return (false, ERROR_INVALID_PARAMETER);
        }
        if w == 0 || h == 0 || sw == 0 || sh == 0 {
            return (true, 0);
        }
        // The source's pixels, as (colour bytes b, g, r; alpha byte or 255 without one).
        let Some(sbmp) = self.target(s) else { return (false, ERROR_INVALID_PARAMETER) };
        if f.format == AC_SRC_ALPHA && sbmp.bpp != 32 {
            return (false, ERROR_INVALID_PARAMETER);
        }
        // A mirrored axis turns a rectangle's excluded right or bottom edge into its left or top
        // one: the pixels covered move by one (`dc_state`, the y-up destination of the tests).
        let device = |st: &DcState, r: Rect| {
            let n = st.map_rect(r).normalized();
            let (mx, my) = st.mirrors();
            n.offset(i32::from(mx), i32::from(my))
        };
        let srect = device(&sstate, Rect::new(sx, sy, sx.wrapping_add(sw), sy.wrapping_add(sh)));
        if srect.left < 0 || srect.top < 0 || srect.right > sbmp.width || srect.bottom > sbmp.height || srect.is_empty()
        {
            return (false, ERROR_INVALID_PARAMETER);
        }
        let drect = device(&dstate, Rect::new(x, y, x.wrapping_add(w), y.wrapping_add(h)));
        if src == dst && !drect.intersect(&srect).is_empty() {
            return (false, ERROR_INVALID_PARAMETER);
        }
        let (dw, dh) = (drect.right - drect.left, drect.bottom - drect.top);
        let (sw, sh) = (srect.right - srect.left, srect.bottom - srect.top);
        if dw <= 0 || dh <= 0 {
            return (true, 0);
        }
        // Destinations far larger than the source, as the visible tests recorded them: when the
        // stretch's products overflow 32 bits nothing is drawn; beyond 65535 pixels the source
        // reads as transparent black.
        let over = |d: i32, s: i32| i64::from(d) * i64::from(s) > i64::from(i32::MAX);
        if over(dw, sw) || over(dh, sh) {
            return (true, 0);
        }
        let blank = dw > 0xFFFF || dh > 0xFFFF;
        let a = f.constant;
        let premultiplied = f.format == AC_SRC_ALPHA;
        // Constant alpha 0 leaves every destination pixel untouched for both blend modes.
        if a == 0 {
            return (true, 0);
        }
        // Fast path: 32-bpp source onto 32-bpp destination without allocating a source copy.
        if !blank && sbmp.bpp == 32 {
            let target_h = |d: &Dc| match d.kind {
                DcKind::Memory => Some(d.bitmap),
                DcKind::Display { .. } => d.surface,
            };
            let same_handle =
                self.dc(dst).and_then(target_h).zip(self.dc(src).and_then(target_h)).is_some_and(|(a, b)| a == b);
            if !same_handle {
                let fast = self
                    .with_target(dst, |b, _, clip, g| {
                        if b.bpp != 32 {
                            return false;
                        }
                        let Some(sb) = g.dc(src).and_then(|sdc| g.target(sdc)) else { return false };
                        if sb.bpp != 32 || bitmaps_overlap(b, sb) {
                            return false;
                        }
                        alpha_blend32(b, clip, drect, sb, srect, premultiplied, a);
                        true
                    })
                    .unwrap_or(false);
                if fast {
                    return (true, 0);
                }
            }
        }
        let Some(s) = self.dc(src) else { return (false, ERROR_INVALID_PARAMETER) };
        let Some(sbmp) = self.target(s) else { return (false, ERROR_INVALID_PARAMETER) };
        let pixel = |b: &Bitmap, px: i32, py: i32| -> ([u8; 3], u8) {
            let v = b.raw(px, py);
            if b.bpp == 32 {
                let q = v.to_le_bytes();
                ([q[0], q[1], q[2]], q[3])
            } else {
                let c = b.to_rgb(v);
                ([c.b, c.g, c.r], 255)
            }
        };
        // The source rectangle's pixels (it lies inside the source bitmap), read before the
        // destination is written: the two may be the same bitmap.
        let copy: Vec<(([u8; 3], u8), u32)> = (srect.top..srect.bottom)
            .flat_map(|ry| (srect.left..srect.right).map(move |rx| (rx, ry)))
            .map(|(rx, ry)| (pixel(sbmp, rx, ry), sbmp.raw(rx, ry)))
            .collect();
        let source16 = sbmp.bpp == 16;
        self.with_target(dst, |b, _, clip, _| {
            let area = clip.intersect_rect(drect);
            for piece in area.rects() {
                for py in piece.top..piece.bottom {
                    let row = source_index((py - drect.top) as u32, sh as u32, dh as u32) as usize;
                    for px in piece.left..piece.right {
                        let col = source_index((px - drect.left) as u32, sw as u32, dw as u32) as usize;
                        let ((s, sa), sraw) = if blank { (([0; 3], 0), 0) } else { copy[row * sw as usize + col] };
                        if source16 && b.bpp == 16 && !premultiplied {
                            // 5-5-5 onto 5-5-5: both widened to eight bits, blended, and the
                            // result rounded back to five (from a deeper source it is cut).
                            let d = b.raw(px, py);
                            let wide = |v: u32, at: u32| {
                                let f = (v >> at) & 31;
                                ((f << 3) | (f >> 2)) as u8
                            };
                            let mix = |at: u32| {
                                let v = u32::from(blend_constant(wide(sraw, at), wide(d, at), a));
                                ((v * 31 + 127) / 255) << at
                            };
                            b.set_raw(px, py, mix(10) | mix(5) | mix(0));
                            continue;
                        }
                        let (dcol, da) = pixel(b, px, py);
                        let (out, oa) = if premultiplied {
                            blend_premultiplied(s, sa, dcol, da, a)
                        } else {
                            (
                                [
                                    blend_constant(s[0], dcol[0], a),
                                    blend_constant(s[1], dcol[1], a),
                                    blend_constant(s[2], dcol[2], a),
                                ],
                                blend_constant(sa, da, a),
                            )
                        };
                        let v = if b.bpp == 32 {
                            u32::from_le_bytes([out[0], out[1], out[2], oa])
                        } else {
                            b.from_rgb(Rgb { r: out[2], g: out[1], b: out[0] })
                        };
                        b.set_raw(px, py, v);
                    }
                }
            }
        });
        (true, 0)
    }

    /// `RoundRect` (`RoundRect.yaml`): the box `l, t, r, b` with corners `w` x `h`, filled with
    /// the DC's brush and outlined with its pen (the brush first); false for a bad DC.
    #[allow(clippy::too_many_arguments)]
    pub fn round_rect(&mut self, dc: u64, l: i32, t: i32, r: i32, b: i32, w: i32, h: i32) -> bool {
        let Some(d) = self.dc(dc) else { return false };
        let state = d.state.clone();
        let pen_color = self.pen_color(state.pen, &state);
        let (pen_style, pen_width) = match self.obj(u64::from(state.pen)) {
            Some(Obj::Pen { style, width, .. }) => (*style, *width),
            _ => (0, 1),
        };
        self.mark_used(dc, true, true);
        let bx = self.device_rect(dc, Rect::new(l, t, r, b).normalized());
        let clamp = |v: i64| v.clamp(0, i64::from(i32::MAX)) as i32;
        let (cw, ch) = state.device_lengths(i64::from(w.unsigned_abs()), i64::from(h.unsigned_abs()));
        let pen = pen_color.map(|_| {
            let (n, _) = state.device_lengths(i64::from(pen_width.unsigned_abs()), 0);
            // PS_INSIDEFRAME (6), the style in the low four bits (PS_STYLE_MASK).
            (clamp(n).max(1), pen_style & 0xF == 6)
        });
        let brush = !matches!(self.obj(u64::from(state.brush)), Some(Obj::Brush { style: BS_NULL, .. }));
        let (fill, outline) =
            shapes::round_rect(bx.left, bx.top, bx.right, bx.bottom, clamp(cw), clamp(ch), pen, brush);
        self.paint_brush_area(dc, &fill, state.brush, &state);
        if let Some(c) = pen_color {
            self.paint_area(dc, &outline, c, None, &state);
        }
        true
    }

    /// Describe a window DC (user32's `GetDC`/`GetWindowDC`): device 0,0
    /// is at `origin` on the screen and the DC can draw on the union of
    /// `include` less the union of `exclude` (screen coordinates; empty or
    /// inverted rectangles count as nothing). False for a DC that is not a
    /// display DC.
    pub fn set_display_geometry(&mut self, dc: u64, origin: (i32, i32), include: &[Rect], exclude: &[Rect]) -> bool {
        let Some(d) = self.dc_mut(dc) else { return false };
        if d.kind == DcKind::Memory {
            return false;
        }
        let union = |rs: &[Rect]| {
            let solid: Vec<Rect> = rs.iter().filter(|r| !r.is_empty()).copied().collect();
            Region::from_rects(&solid)
        };
        let vis = union(include).subtract(&union(exclude));
        d.vis = Some(vis.offset_by(origin.0.wrapping_neg(), origin.1.wrapping_neg()));
        d.vis_origin = origin;
        // A DC taken anew is not limited to an update region
        // (`GetClipBox.yaml`, `begin_paint`).
        d.sys_clip = None;
        true
    }

    /// Set (`Some`) or remove a display DC's system clip: a region in
    /// device coordinates (`BeginPaint`'s update region) that limits what
    /// it draws on as the visible region does. `GetClipBox` reflects it,
    /// `GetClipRgn` does not (`BeginPaint.yaml`). False for a DC that is
    /// not a display DC.
    pub fn set_system_clip(&mut self, dc: u64, clip: Option<Region>) -> bool {
        let Some(d) = self.dc_mut(dc) else { return false };
        if d.kind == DcKind::Memory {
            return false;
        }
        let base = d.state.base_org;
        d.sys_clip = clip.map(|c| c.offset_by(base.0, base.1));
        true
    }

    // ----- drawing

    fn target<'a>(&'a self, d: &Dc) -> Option<&'a Bitmap> {
        let h = match d.kind {
            DcKind::Memory => d.bitmap,
            DcKind::Display { .. } => d.surface?,
        };
        match self.obj(u64::from(h)) {
            // The default 1x1 bitmap is not drawn on (`SetPixel.yaml`).
            Some(Obj::Bitmap { bmp, stock: false, .. }) => Some(bmp),
            _ => None,
        }
    }

    /// The bitmap a DC draws on, with the DC's state and what drawing may
    /// reach (device coordinates: the visible part of the surface within
    /// the clip region and the bitmap).
    fn with_target<R>(&mut self, dc: u64, f: impl FnOnce(&mut Bitmap, &DcState, &Region, &Gdi) -> R) -> Option<R> {
        let d = self.dc(dc)?;
        let state = d.state.clone();
        let drawable = self.drawable(d);
        let h = match d.kind {
            DcKind::Memory => d.bitmap,
            DcKind::Display { .. } => d.surface?,
        };
        let i = self.index_of(u64::from(h))?;
        let mut taken = self.objs[i].take();
        let r = match &mut taken {
            Some(Obj::Bitmap { bmp, stock: false, .. }) => {
                let clip = drawable.intersect_rect(Rect::new(0, 0, bmp.width, bmp.height));
                Some(f(bmp, &state, &clip, self))
            }
            _ => None,
        };
        self.objs[i] = taken;
        r
    }

    /// The colour the DC's selected brush paints in (`None`: a null brush).
    /// A brush deleted while selected keeps its colour if the DC drew with
    /// it before (or saved its state with it); one the DC never used, and
    /// one that was deleted before it was selected, paints as the default
    /// white brush (DeleteObject.yaml `selected_brush_pen`,
    /// `deleted_not_selected_brush`).
    fn brush_color(&self, brush: u32, state: &DcState) -> Option<Rgb> {
        const WHITE: u32 = 0x00FF_FFFF;
        match self.obj(u64::from(brush)) {
            Some(Obj::Brush { style: BS_NULL, .. }) => None,
            Some(Obj::Brush { deleted: true, .. } | Obj::Brush { dead: true, .. }) => Some(Rgb::from_colorref(WHITE)),
            Some(Obj::Brush { delete_pending: true, color, .. }) => {
                Some(Rgb::from_colorref(if brush == state.brush && state.brush_used { *color } else { WHITE }))
            }
            Some(Obj::Brush { .. }) if brush == self.stock(DC_BRUSH) => Some(Rgb::from_colorref(state.dc_brush)),
            Some(Obj::Brush { color, .. }) => Some(Rgb::from_colorref(*color)),
            _ => None,
        }
    }

    /// The colour a brush named by its handle paints in (`FillRect`,
    /// `FillRgn`): as [`Gdi::brush_color`], but a brush deleted while
    /// selected that the DC has not drawn with paints nothing
    /// (DeleteObject.yaml `selected_brush_pen`).
    fn handle_brush_color(&self, brush: u32, state: &DcState) -> Option<Rgb> {
        match self.obj(u64::from(brush)) {
            Some(Obj::Brush { dead: true, .. }) => None,
            Some(Obj::Brush { delete_pending: true, .. }) if !(brush == state.brush && state.brush_used) => None,
            _ => self.brush_color(brush, state),
        }
    }

    /// The colour the DC's selected pen draws in (`None`: a null pen). A pen
    /// deleted while selected: its own colour if the DC drew with it before,
    /// else the default black pen's.
    fn pen_color(&self, pen: u32, state: &DcState) -> Option<Rgb> {
        match self.obj(u64::from(pen)) {
            Some(Obj::Pen { style: PS_NULL, .. }) => None,
            Some(Obj::Pen { delete_pending: true, color, .. }) => {
                Some(Rgb::from_colorref(if state.pen_used { *color } else { 0 }))
            }
            Some(Obj::Pen { .. }) if pen == self.stock(DC_PEN) => Some(Rgb::from_colorref(state.dc_pen)),
            Some(Obj::Pen { color, .. }) => Some(Rgb::from_colorref(*color)),
            _ => None,
        }
    }

    /// The DC draws with its selected brush (`brush`) and / or pen now: a
    /// live one counts as used from here on. A brush that was deleted
    /// while a DC had it selected unused is dead once a DC has painted
    /// with it (DeleteObject.yaml `second_dc`: GetObjectType 0, SelectObject
    /// NULL, though the DCs keep naming it and paint white).
    fn mark_used(&mut self, dc: u64, brush: bool, pen: bool) {
        let Some(d) = self.dc(dc) else { return };
        let (current, own) = (u64::from(d.state.brush), d.state.brush_used);
        if brush
            && !own
            && let Some(Obj::Brush { delete_pending: true, dead, .. }) = self.obj_mut(current)
        {
            *dead = true;
        }
        let Some(d) = self.dc(dc) else { return };
        let b = brush
            && matches!(
                self.obj(u64::from(d.state.brush)),
                Some(Obj::Brush { deleted: false, delete_pending: false, dead: false, .. })
            );
        let p = pen && matches!(self.obj(u64::from(d.state.pen)), Some(Obj::Pen { delete_pending: false, .. }));
        if let Some(s) = self.state(dc) {
            s.brush_used |= b;
            s.pen_used |= p;
            s.brush_drawn |= b;
            s.pen_drawn |= p;
        }
    }

    /// Logical point (`x`, `y`) of a DC in device coordinates.
    fn device_point(&self, dc: u64, x: i32, y: i32) -> (i32, i32) {
        self.dc(dc).map_or((x, y), |d| d.state.map(x, y))
    }

    /// A logical rectangle of a DC in device coordinates.
    fn device_rect(&self, dc: u64, r: Rect) -> Rect {
        self.dc(dc).map_or(r, |d| d.state.map_rect(r))
    }

    /// `SetPixel`: the colour stored, `CLR_INVALID` outside.
    pub fn set_pixel(&mut self, dc: u64, x: i32, y: i32, c: u32) -> u32 {
        let (x, y) = self.device_point(dc, x, y);
        self.with_target(dc, |b, _, clip, _| {
            if !clip.contains_point(x, y) {
                return CLR_INVALID;
            }
            let v = b.from_rgb(Rgb::from_colorref(c));
            b.set_raw(x, y, v);
            b.to_rgb(b.raw(x, y)).colorref()
        })
        .unwrap_or(CLR_INVALID)
    }

    /// `GetPixel`.
    pub fn get_pixel(&mut self, dc: u64, x: i32, y: i32) -> u32 {
        let (x, y) = self.device_point(dc, x, y);
        self.with_target(dc, |b, _, _, _| if b.contains(x, y) { b.to_rgb(b.raw(x, y)).colorref() } else { CLR_INVALID })
            .unwrap_or(CLR_INVALID)
    }

    /// Fill `r` with raster operation `code` and pattern colour `pattern`,
    /// within `clip`.
    fn fill(b: &mut Bitmap, clip: &Region, r: Rect, code: u8, pattern: Option<Rgb>) {
        let p = pattern.map_or(0, |c| b.from_rgb(c));
        let mask = b.raw_mask();
        let solid32 = if b.bpp == 32 {
            match code {
                0x00 => Some(0u32),
                0xF0 => Some(p & mask),
                0xFF => Some(mask),
                _ => None,
            }
        } else {
            None
        };
        for piece in clip.rects() {
            let r = r.intersect(piece);
            if r.is_empty() {
                continue;
            }
            if let Some(v) = solid32 {
                b.fill_rect32(r.left, r.top, r.right - r.left, r.bottom - r.top, v);
                continue;
            }
            for y in r.top..r.bottom {
                for x in r.left..r.right {
                    let d = b.raw(x, y);
                    b.set_raw(x, y, rop3(code, p, 0, d) & mask);
                }
            }
        }
    }

    /// `PatBlt`.
    pub fn pat_blt(&mut self, dc: u64, x: i32, y: i32, w: i32, h: i32, rop: u32) -> bool {
        let Some(d) = self.dc(dc) else { return false };
        let state = d.state.clone();
        let pattern = self.brush_color(state.brush, &state);
        let code = (rop >> 16) as u8;
        // A null brush paints nothing with a pattern operation.
        let uses_pattern = (code >> 4) & 0xF != code & 0xF;
        if uses_pattern && pattern.is_none() {
            return true;
        }
        if uses_pattern {
            self.mark_used(dc, true, false);
        }
        let r = self.device_rect(dc, normalize(x, y, w, h));
        self.with_target(dc, |b, _, clip, _| Self::fill(b, clip, r, code, pattern));
        true
    }

    /// `FillRect` with `brush` (0: the DC's), not changing the DC.
    pub fn fill_rect(&mut self, dc: u64, r: Rect, brush: u64) -> bool {
        let Some(d) = self.dc(dc) else { return false };
        let state = d.state.clone();
        let b = if brush == 0 { state.brush } else { brush as u32 };
        let Some(c) = self.handle_brush_color(b, &state) else { return true };
        if b == state.brush {
            self.mark_used(dc, true, false);
        }
        let r = self.device_rect(dc, normalized(r));
        self.with_target(dc, |bmp, _, clip, _| Self::fill(bmp, clip, r, 0xF0, Some(c)));
        true
    }

    /// `FillRgn` (Learn): region `rgn` (logical coordinates) filled with
    /// `brush`; false when one of them is not what it should be.
    pub fn fill_rgn(&mut self, dc: u64, rgn: u64, brush: u64) -> bool {
        let Some(d) = self.dc(dc) else { return false };
        let state = d.state.clone();
        let Some(rects) = self.region(rgn).map(|r| r.rects().to_vec()) else { return false };
        if !matches!(self.obj(brush), Some(Obj::Brush { .. })) {
            return false;
        }
        let Some(c) = self.handle_brush_color(brush as u32, &state) else { return true };
        if brush as u32 == state.brush {
            self.mark_used(dc, true, false);
        }
        let rects: Vec<Rect> = rects.into_iter().map(|r| self.device_rect(dc, r)).collect();
        self.with_target(dc, |bmp, _, clip, _| {
            for r in rects {
                Self::fill(bmp, clip, r, 0xF0, Some(c));
            }
        });
        true
    }

    /// `FillRect` with a system colour (`COLOR_* + 1` as the brush).
    pub fn fill_rect_color(&mut self, dc: u64, r: Rect, color: u32) -> bool {
        if self.dc(dc).is_none() {
            return false;
        }
        let r = self.device_rect(dc, normalized(r));
        self.with_target(dc, |bmp, _, clip, _| Self::fill(bmp, clip, r, 0xF0, Some(Rgb::from_colorref(color))));
        true
    }

    /// `Rectangle`: the pen's 1-pixel outline, the brush inside; without a
    /// pen the filled area is a pixel smaller right and bottom.
    pub fn rectangle(&mut self, dc: u64, l: i32, t: i32, r: i32, b: i32) -> bool {
        let Some(d) = self.dc(dc) else { return false };
        let state = d.state.clone();
        let fill = self.brush_color(state.brush, &state);
        let pen = self.pen_color(state.pen, &state);
        self.mark_used(dc, true, true);
        let n = self.device_rect(dc, Rect::new(l, t, r, b).normalized());
        let (l, t, r, b) = (n.left, n.top, n.right, n.bottom);
        self.with_target(dc, |bmp, _, clip, _| match pen {
            Some(pc) => {
                if let Some(fc) = fill {
                    Self::fill(bmp, clip, Rect::new(l + 1, t + 1, r - 1, b - 1), 0xF0, Some(fc));
                }
                for edge in [
                    Rect::new(l, t, r, t + 1),
                    Rect::new(l, b - 1, r, b),
                    Rect::new(l, t, l + 1, b),
                    Rect::new(r - 1, t, r, b),
                ] {
                    Self::fill(bmp, clip, edge, 0xF0, Some(pc));
                }
            }
            None => {
                if let Some(fc) = fill {
                    Self::fill(bmp, clip, Rect::new(l, t, r - 1, b - 1), 0xF0, Some(fc));
                }
            }
        });
        true
    }

    /// `LineTo`: a 1-pixel line from the current position, which moves.
    pub fn line_to(&mut self, dc: u64, x: i32, y: i32) -> bool {
        let Some(d) = self.dc(dc) else { return false };
        let state = d.state.clone();
        let pen = self.pen_color(state.pen, &state);
        self.mark_used(dc, false, true);
        if let Some(c) = pen {
            let (x0, y0) = self.device_point(dc, state.pos.0, state.pos.1);
            let (x, y) = self.device_point(dc, x, y);
            self.with_target(dc, |b, _, clip, _| {
                let v = b.from_rgb(c);
                let (dx, dy) = ((x - x0).abs(), -(y - y0).abs());
                let (sx, sy) = (if x0 < x { 1 } else { -1 }, if y0 < y { 1 } else { -1 });
                let (mut cx, mut cy, mut e) = (x0, y0, dx + dy);
                while (cx, cy) != (x, y) {
                    if clip.contains_point(cx, cy) {
                        b.set_raw(cx, cy, v);
                    }
                    let e2 = 2 * e;
                    if e2 >= dy {
                        e += dy;
                        cx += sx;
                    }
                    if e2 <= dx {
                        e += dx;
                        cy += sy;
                    }
                }
            });
        }
        if let Some(s) = self.state(dc) {
            s.pos = (x, y);
        }
        true
    }

    /// `BitBlt` (`BitBlt.yaml`): (result, error). With world
    /// transformations (Learn, `BitBlt`): a rotation or shear in the source
    /// DC fails; otherwise the source rectangle is stretched or compressed
    /// to the destination's when the two DCs transform it differently.
    #[allow(clippy::too_many_arguments)]
    pub fn bit_blt(
        &mut self,
        dst: u64,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        src: u64,
        sx: i32,
        sy: i32,
        rop: u32,
    ) -> (bool, u32) {
        let Some(d) = self.dc(dst) else { return (false, ERROR_INVALID_HANDLE) };
        let dstate = d.state.clone();
        let code = (rop >> 16) as u8;
        let uses_source = (code >> 2) & 0x33 != code & 0x33;
        if !uses_source {
            let pattern = self.brush_color(dstate.brush, &dstate);
            let r = self.device_rect(dst, normalize(x, y, w, h));
            self.with_target(dst, |b, _, clip, _| Self::fill(b, clip, r, code, pattern));
            return (true, 0);
        }
        let Some(sdc) = self.dc(src) else { return (false, 0) };
        let sstate = sdc.state.clone();
        if !sstate.xform.is_axis_aligned() {
            return (false, 0);
        }
        let (mut x, mut y, mut sx, mut sy, mut w, mut h) = (x, y, sx, sy, w, h);
        if w < 0 {
            x += w;
            sx += w;
            w = -w;
        }
        if h < 0 {
            y += h;
            sy += h;
            h = -h;
        }
        if w == 0 || h == 0 {
            return (true, 0);
        }
        let drect = dstate.map_rect(Rect::new(x, y, x.wrapping_add(w), y.wrapping_add(h)));
        let srect = sstate.map_rect(Rect::new(sx, sy, sx.wrapping_add(w), sy.wrapping_add(h)));
        let (dfx, dfy) = dstate.flips();
        let (sfx, sfy) = sstate.flips();
        self.blit(dst, drect, (dfx != sfx, dfy != sfy), BlitSrc::Dc(src), srect, code);
        (true, 0)
    }

    /// `StretchBlt` (Learn): the source rectangle (`sx`, `sy`, `sw`, `sh`)
    /// stretched or compressed into the destination's, mirrored where the
    /// signs of the widths or heights differ; (result, error).
    #[allow(clippy::too_many_arguments)]
    pub fn stretch_blt(
        &mut self,
        dst: u64,
        (x, y, w, h): (i32, i32, i32, i32),
        src: u64,
        (sx, sy, sw, sh): (i32, i32, i32, i32),
        rop: u32,
    ) -> (bool, u32) {
        let Some(d) = self.dc(dst) else { return (false, ERROR_INVALID_HANDLE) };
        let dstate = d.state.clone();
        let code = (rop >> 16) as u8;
        let uses_source = (code >> 2) & 0x33 != code & 0x33;
        if !uses_source {
            let pattern = self.brush_color(dstate.brush, &dstate);
            let r = self.device_rect(dst, normalize(x, y, w, h));
            self.with_target(dst, |b, _, clip, _| Self::fill(b, clip, r, code, pattern));
            return (true, 0);
        }
        let Some(sdc) = self.dc(src) else { return (false, ERROR_INVALID_HANDLE) };
        let sstate = sdc.state.clone();
        if !sstate.xform.is_axis_aligned() {
            return (false, 0);
        }
        if w == 0 || h == 0 || sw == 0 || sh == 0 {
            return (true, 0);
        }
        let drect = dstate.map_rect(normalize(x, y, w, h));
        let srect = sstate.map_rect(normalize(sx, sy, sw, sh));
        let (dfx, dfy) = dstate.flips();
        let (sfx, sfy) = sstate.flips();
        let flip = (((w < 0) != (sw < 0)) != (dfx != sfx), ((h < 0) != (sh < 0)) != (dfy != sfy));
        self.blit(dst, drect, flip, BlitSrc::Dc(src), srect, code);
        (true, 0)
    }

    /// `StretchDIBits` / `SetDIBitsToDevice` (Learn): `bmp` (the caller's
    /// DIB, or the rows of it the caller passed) copied from its rectangle
    /// `s` (top-down rows; what is outside `bmp` is not drawn) into the
    /// destination rectangle (logical; `flip` mirrors). False for a bad DC.
    #[allow(clippy::too_many_arguments)]
    pub fn dib_to_device(
        &mut self,
        dst: u64,
        (x, y, w, h): (i32, i32, i32, i32),
        bmp: &Bitmap,
        s: Rect,
        flip: (bool, bool),
        rop: u32,
    ) -> bool {
        let Some(d) = self.dc(dst) else { return false };
        let dstate = d.state.clone();
        let code = (rop >> 16) as u8;
        if w == 0 || h == 0 || s.is_empty() {
            return true;
        }
        let drect = dstate.map_rect(normalize(x, y, w, h));
        let (dfx, dfy) = dstate.flips();
        let flip = (flip.0 != dfx, flip.1 != dfy);
        self.blit(dst, drect, flip, BlitSrc::Bitmap(bmp), s, code);
        true
    }

    /// Copy `s` of the source (device coordinates) onto the destination's
    /// device rectangle `d` with raster operation `code`, stretched or
    /// compressed to its size (nearest pixel) and mirrored per `flip`.
    fn blit(&mut self, dst: u64, d: Rect, flip: (bool, bool), src: BlitSrc<'_>, s: Rect, code: u8) {
        let (sw, sh) = (s.right.wrapping_sub(s.left), s.bottom.wrapping_sub(s.top));
        let (dw, dh) = (d.right.wrapping_sub(d.left), d.bottom.wrapping_sub(d.top));
        if sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0 {
            return;
        }
        let Some(dd) = self.dc(dst) else { return };
        let dstate = dd.state.clone();
        // What the destination can be drawn on bounds the work (a huge
        // rectangle on a small surface costs only the surface).
        let reach = self.drawable(dd).bounds().intersect(&d);
        if reach.is_empty() {
            return;
        }
        // The source pixels each destination pixel takes, read first (one
        // DC may be both).
        let col = |i: i32| -> i32 {
            let v = if dw == sw { i } else { ((2 * i64::from(i) + 1) * i64::from(sw) / (2 * i64::from(dw))) as i32 };
            if flip.0 { sw - 1 - v } else { v }
        };
        let row = |j: i32| -> i32 {
            let v = if dh == sh { j } else { ((2 * i64::from(j) + 1) * i64::from(sh) / (2 * i64::from(dh))) as i32 };
            if flip.1 { sh - 1 - v } else { v }
        };
        let target_h = |d: &Dc| match d.kind {
            DcKind::Memory => Some(d.bitmap),
            DcKind::Display { .. } => d.surface,
        };
        let same_target = matches!(src, BlitSrc::Dc(h) if {
            self.dc(dst).and_then(target_h).zip(self.dc(h).and_then(target_h)).is_some_and(|(a, b)| a == b)
        });
        // A plain copy between 32-bit pixels of the same size (a swap chain's
        // frame into its window, ADR 0219): row by row, no per-pixel work.
        if code == 0xCC && dw == sw && dh == sh && !flip.0 && !flip.1 {
            let done = match src {
                BlitSrc::Bitmap(sb) => self.with_target(dst, |b, _, clip, _| copy32(b, clip, reach, d, sb, s)),
                BlitSrc::Dc(_) if same_target => {
                    self.with_target(dst, |b, _, clip, _| copy_self32(b, clip, reach, d, s))
                }
                BlitSrc::Dc(h) => self
                    .with_target(dst, |b, _, clip, g| {
                        let sb = g.dc(h).and_then(|sdc| g.target(sdc))?;
                        Some(copy32(b, clip, reach, d, sb, s))
                    })
                    .flatten(),
            };
            if done == Some(true) {
                return;
            }
        }
        // Fast 32-bpp stretched/flipped/ROP blit when source and destination are distinct 32-bpp
        // bitmaps: direct row stepping with precomputed X indices, clipped spans, zero `Cells`.
        let pattern = self.brush_color(dstate.brush, &dstate);
        if !same_target {
            let done32 = match src {
                BlitSrc::Bitmap(sb) if sb.bpp == 32 => self.with_target(dst, |b, _, clip, _| {
                    if b.bpp != 32 || bitmaps_overlap(b, sb) {
                        return false;
                    }
                    let p = pattern.map_or(0, |c| b.from_rgb(c));
                    blit32(b, clip, reach, d, sb, s, flip, code, p);
                    true
                }),
                BlitSrc::Dc(h) => self.with_target(dst, |b, _, clip, g| {
                    if b.bpp != 32 {
                        return false;
                    }
                    let Some(sb) = g.dc(h).and_then(|sdc| g.target(sdc)) else { return false };
                    if sb.bpp != 32 || bitmaps_overlap(b, sb) {
                        return false;
                    }
                    let p = pattern.map_or(0, |c| b.from_rgb(c));
                    blit32(b, clip, reach, d, sb, s, flip, code, p);
                    true
                }),
                _ => None,
            };
            if done32 == Some(true) {
                return;
            }
        }
        let (rw, rh) = (reach.right - reach.left, reach.bottom - reach.top);
        let x_cols: Vec<i32> = (0..rw).map(|i| s.left.wrapping_add(col(reach.left + i - d.left))).collect();
        let read = |sb: &Bitmap, bk: Rgb| -> Cells {
            let mut px = Vec::with_capacity((rw as usize) * (rh as usize));
            for j in 0..rh {
                let py = s.top.wrapping_add(row(reach.top + j - d.top));
                let y_ok = py >= 0 && py < sb.height;
                for &qx in &x_cols {
                    px.push(if y_ok && qx >= 0 && qx < sb.width {
                        let raw = sb.raw(qx, py);
                        let rgb = sb.to_rgb(raw);
                        Some((rgb, raw, rgb == bk))
                    } else {
                        None
                    });
                }
            }
            Cells { px, bpp: sb.bpp, dib: sb.dib, colors: sb.colors.clone(), mono: !sb.dib && sb.bpp == 1 }
        };
        let cells = match src {
            BlitSrc::Dc(h) => {
                let Some(sdc) = self.dc(h) else { return };
                let bk = Rgb::from_colorref(sdc.state.bk);
                let Some(sb) = self.target(sdc) else { return };
                read(sb, bk)
            }
            BlitSrc::Bitmap(sb) => read(sb, Rgb::WHITE),
        };
        let text = Rgb::from_colorref(dstate.text);
        let bk = Rgb::from_colorref(dstate.bk);
        self.with_target(dst, |b, _, clip, _| {
            let p = pattern.map_or(0, |c| b.from_rgb(c));
            let mask = b.raw_mask();
            for piece in clip.rects() {
                let r = piece.intersect(&reach);
                if r.is_empty() {
                    continue;
                }
                for dy in r.top..r.bottom {
                    let j = dy - reach.top;
                    let row_base = (j * rw) as usize;
                    for dx in r.left..r.right {
                        let i = dx - reach.left;
                        let Some((rgb, raw, is_bk)) = cells.px[row_base + i as usize] else { continue };
                        let s = if cells.mono && !(b.bpp == 1 && !b.dib) {
                            b.from_rgb(if raw & 1 == 0 { text } else { bk })
                        } else if b.bpp == 1 && !b.dib && !cells.mono {
                            u32::from(is_bk)
                        } else if cells.bpp == b.bpp
                            && (b.bpp >= 16 || (cells.dib == b.dib && cells.colors == b.colors))
                        {
                            raw
                        } else {
                            b.from_rgb(rgb)
                        };
                        let d = b.raw(dx, dy);
                        b.set_raw(dx, dy, rop3(code, p, s, d) & mask);
                    }
                }
            }
        });
    }

    // ----- coordinate spaces

    /// `SetGraphicsMode`: (old mode, error). Going back to
    /// `GM_COMPATIBLE` fails while the world transformation is not the
    /// identity (Learn).
    pub fn set_graphics_mode(&mut self, dc: u64, mode: i32) -> (i32, u32) {
        let Some(s) = self.state(dc) else { return (0, ERROR_INVALID_HANDLE) };
        if mode != GM_COMPATIBLE && mode != GM_ADVANCED {
            return (0, ERROR_INVALID_PARAMETER);
        }
        if mode == GM_COMPATIBLE && !s.xform.is_identity() {
            return (0, 0);
        }
        (core::mem::replace(&mut s.graphics_mode, mode), 0)
    }

    /// `GetGraphicsMode`: 0 for a bad DC.
    pub fn graphics_mode(&self, dc: u64) -> i32 {
        self.dc(dc).map_or(0, |d| d.state.graphics_mode)
    }

    /// `SetWorldTransform`: fails unless the DC is in `GM_ADVANCED`, and
    /// for a transformation that cannot be inverted.
    pub fn set_world_transform(&mut self, dc: u64, x: Xform) -> bool {
        let Some(s) = self.state(dc) else { return false };
        if s.graphics_mode != GM_ADVANCED || !x.invertible() {
            return false;
        }
        s.xform = x;
        true
    }

    /// `GetWorldTransform`.
    pub fn world_transform(&self, dc: u64) -> Option<Xform> {
        self.dc(dc).map(|d| d.state.xform)
    }

    /// `ModifyWorldTransform`: as `SetWorldTransform`, with the new
    /// transformation made of the current one and `x` by `mode`.
    pub fn modify_world_transform(&mut self, dc: u64, x: Xform, mode: u32) -> bool {
        let Some(s) = self.state(dc) else { return false };
        if s.graphics_mode != GM_ADVANCED {
            return false;
        }
        match s.xform.modify(&x, mode) {
            Some(n) if n.invertible() => {
                s.xform = n;
                true
            }
            _ => false,
        }
    }

    /// `SetStretchBltMode`: the old mode, 0 for a bad DC or mode.
    pub fn set_stretch_mode(&mut self, dc: u64, mode: i32) -> i32 {
        if !(BLACKONWHITE..=HALFTONE).contains(&mode) {
            return 0;
        }
        self.state(dc).map_or(0, |s| core::mem::replace(&mut s.stretch_mode, mode))
    }

    /// `GetStretchBltMode`: 0 for a bad DC.
    pub fn stretch_mode(&self, dc: u64) -> i32 {
        self.dc(dc).map_or(0, |d| d.state.stretch_mode)
    }

    // ----- text

    /// Where the font files of outline fonts come from (ADR 0142).
    pub fn set_font_loader(&mut self, loader: crate::outline::Loader) {
        self.text.files.borrow_mut().set_loader(loader);
        self.text.table.generation += 1;
    }

    /// Put a file in the font store directly (hosts without a loader).
    pub fn add_store_file(&mut self, class: fontmap::Class, bold: bool, italic: bool, data: Vec<u8>) -> bool {
        let ok = self.text.files.borrow_mut().add(class, bold, italic, data);
        self.text.table.generation += 1;
        ok
    }

    /// `AddFontMemResourceEx`: the handle of the font added from `data`
    /// (copied), or `None` where it is no usable font.
    pub fn add_font_mem(&mut self, data: &[u8]) -> Option<u32> {
        self.text.table.add_memory(data)
    }

    /// `RemoveFontMemResourceEx`.
    pub fn remove_font_mem(&mut self, handle: u64) -> bool {
        u32::try_from(handle).is_ok_and(|h| self.text.table.remove_memory(h))
    }

    /// `AddFontResourceExW` with the bytes of the file `path` names.
    pub fn add_font_file(&mut self, path: &[u16], flags: u32, data: Vec<u8>) -> bool {
        self.text.table.add_file(path, flags, data)
    }

    /// `RemoveFontResourceExW`: one earlier add of `path` with `flags`.
    pub fn remove_font_file(&mut self, path: &[u16], flags: u32) -> bool {
        self.text.table.remove_file(path, flags)
    }

    /// `EnumFontFamiliesExW`: the faces for a face name (empty: all) and a
    /// character set.
    pub fn enum_fonts(&self, name: &[u16], charset: u8) -> Vec<fonttab::EnumFace> {
        self.text.table.enumerate(name, charset)
    }

    /// The font file of an outline.
    fn font_data(&self, src: FontSrc) -> Option<Arc<Vec<u8>>> {
        match src {
            FontSrc::Installed(slot) => self.text.files.borrow().data(slot),
            FontSrc::Builtin(mono) => Some(self.text.files.borrow_mut().builtin(mono)),
            FontSrc::Private(id) => self.text.table.get(id).map(|f| Arc::clone(&f.data)),
        }
    }

    /// The font mapper (ADR 0142): which font a `LOGFONTW` gets. A face the
    /// program added by that name; else a raster name's bitmap face; else
    /// Poly's font of the name's class: the font store's DejaVu, or the
    /// built-in font where those files are not there.
    fn resolve(&self, lf_bytes: &[u8]) -> (Face, Option<Outline>) {
        let Some(lf) = LogFont::parse(lf_bytes) else { return (Face::System, None) };
        let bitmap = fontmap::bitmap_face(&lf);
        if let Some(found) = self.text.table.find(lf.face_name(), lf.weight >= 600, lf.italic)
            && let Ok(font) = poly_font::Font::parse(&found.face.data)
        {
            return (bitmap, Some(Outline::new(&font, FontSrc::Private(found.face.id), &lf, found.face.style, None)));
        }
        let m = fontmap::map(&lf);
        if m.raster.is_some() {
            return (bitmap, None);
        }
        (bitmap, self.installed_outline(&lf, &m))
    }

    fn installed_outline(&self, lf: &LogFont, m: &fontmap::Mapping) -> Option<Outline> {
        let mut files = self.text.files.borrow_mut();
        if let Some(slot) = files.find(m.class, m.bold, m.italic)
            && let Some(data) = files.data(slot)
            && let Ok(font) = poly_font::Font::parse(&data)
        {
            let bold = slot & 2 != 0;
            let style = FaceStyle { bold, italic: slot & 1 != 0, weight: if bold { 700 } else { 400 } };
            return Some(Outline::new(&font, FontSrc::Installed(slot), lf, style, Some(m.class)));
        }
        let mono = m.class == fontmap::Class::Mono;
        let data = files.builtin(mono);
        let font = poly_font::Font::parse(&data).ok()?;
        let style = FaceStyle { bold: false, italic: false, weight: 400 };
        Some(Outline::new(&font, FontSrc::Builtin(mono), lf, style, Some(m.class)))
    }

    /// The font a DC has selected (the system font for a bad DC).
    pub(crate) fn font_sel(&self, dc: u64) -> FontSel {
        let sel = |face, outline: Option<Outline>, logfont: &[u8]| {
            let data = outline.and_then(|o| self.font_data(o.src));
            FontSel {
                face,
                outline: outline.filter(|_| data.is_some()),
                data,
                underline: logfont.get(21).is_some_and(|&b| b != 0),
                strike: logfont.get(22).is_some_and(|&b| b != 0),
            }
        };
        let Some(d) = self.dc(dc) else { return sel(Face::System, None, &[]) };
        match self.obj(u64::from(d.state.font)) {
            Some(Obj::Font { face, stock: true, logfont, .. }) => sel(*face, None, logfont),
            Some(Obj::Font { logfont, mapped, .. }) => {
                let generation = self.text.table.generation;
                let m = match mapped.get() {
                    Some(m) if m.generation == generation => m,
                    _ => {
                        let (face, outline) = self.resolve(logfont);
                        let m = Mapped { generation, face, outline };
                        mapped.set(Some(m));
                        m
                    }
                };
                sel(m.face, m.outline, logfont)
            }
            _ => sel(Face::System, None, &[]),
        }
    }

    /// The metrics of the stock system font (`SYSTEM_FONT`), whose line
    /// height `DT_INTERNAL` lays text out with.
    pub(crate) fn system_font_metrics(&self) -> TextMetric {
        FontSel { face: Face::System, outline: None, data: None, underline: false, strike: false }.metrics()
    }

    /// `GetTextMetricsW`.
    pub fn text_metrics(&self, dc: u64) -> Option<TextMetric> {
        self.dc(dc)?;
        Some(self.font_sel(dc).metrics())
    }

    /// `GetTextExtentPoint32W`.
    pub fn text_extent(&self, dc: u64, text: &[u16]) -> Option<(i32, i32)> {
        self.dc(dc)?;
        Some(self.font_sel(dc).typeface().extent(text))
    }

    /// `GetTextExtentExPointW`: the extent, how many characters fit in
    /// `max_width` (those whose running extent is at most it), and for every
    /// character the width of the text up to and including it. The caller
    /// hands out the running extents of the characters that fit, or all of
    /// them where it was not asked for the fit (Learn: without `lpnFit` the
    /// maximum is not used).
    pub fn text_extent_ex(&self, dc: u64, text: &[u16], max_width: i32) -> Option<((i32, i32), usize, Vec<i32>)> {
        self.dc(dc)?;
        let sel = self.font_sel(dc);
        let tf = sel.typeface();
        let mut total = 0;
        let mut running = Vec::with_capacity(text.len());
        for &c in text {
            total += tf.advance(c);
            running.push(total);
        }
        let fit = running.iter().take_while(|&&w| w <= max_width).count();
        Some((tf.extent(text), fit, running))
    }

    /// `GetFontData`: the bytes of `table` of the DC's font from `offset` to the table's end
    /// (`crate::glyphs::table_range`). `None`: not a DC; `Some(None)`: `GDI_ERROR` (a bitmap face,
    /// no such table, an offset past the table's end).
    pub fn font_table(&self, dc: u64, table: u32, offset: u32) -> Option<Option<Vec<u8>>> {
        self.dc(dc)?;
        let sel = self.font_sel(dc);
        let Some(file) = sel.data.as_deref().filter(|_| sel.outline.is_some()) else { return Some(None) };
        let Some((start, end)) = crate::glyphs::table_range(file, table) else { return Some(None) };
        let from = start.checked_add(offset as usize).filter(|&f| f <= end);
        Some(from.map(|f| file[f..end].to_vec()))
    }

    /// `GetOutlineTextMetricsA/W` of the DC's font (`crate::otm`): `None`: not a DC;
    /// `Some(None)`: not a TrueType font (or one without the tables the structure needs).
    pub fn outline_text_metrics(&self, dc: u64) -> Option<Option<crate::otm::OutlineMetrics>> {
        self.dc(dc)?;
        let sel = self.font_sel(dc);
        let tf = sel.typeface();
        let (Some(file), Some((o, _))) = (sel.data.as_deref(), tf.parts()) else { return Some(None) };
        Some(crate::otm::OutlineMetrics::new(file, o.ex, o.ey, sel.metrics()))
    }

    /// `GetGlyphOutlineW` of the DC's font (`crate::glyphs::glyph_outline`); `None`: not a DC.
    pub fn glyph_outline(
        &self,
        dc: u64,
        c: u16,
        format: u32,
        mat: crate::glyphs::Mat2,
    ) -> Option<Result<(crate::glyphs::GlyphMetrics, Vec<u8>), crate::glyphs::GlyphError>> {
        self.dc(dc)?;
        let sel = self.font_sel(dc);
        Some(crate::glyphs::glyph_outline(&sel.typeface(), c, format, mat))
    }

    /// `GetCharABCWidthsFloatW`: `ABCFLOAT` of each character `first..=last`.
    pub fn char_abc_float(&self, dc: u64, first: u32, last: u32) -> Option<Vec<[f32; 3]>> {
        self.dc(dc)?;
        if first > last || last > 0xFFFF {
            return None;
        }
        let sel = self.font_sel(dc);
        let tf = sel.typeface();
        Some((first..=last).map(|c| crate::glyphs::abc_float(&tf, c as u16)).collect())
    }

    /// `GetCharABCWidthsW` (characters) / `GetCharABCWidthsI` (glyph indices): the `ABC` of each
    /// of `chars` (`crate::glyphs::abc_int`). `None`: not a DC; `Some(None)`: a bitmap face.
    pub fn char_abc(&self, dc: u64, chars: &[u16], glyph_index: bool) -> Option<Option<Vec<(i32, u32, i32)>>> {
        self.dc(dc)?;
        let sel = self.font_sel(dc);
        let tf = sel.typeface();
        Some(chars.iter().map(|&c| crate::glyphs::abc_int(&tf, c, glyph_index)).collect())
    }

    /// `GetCharWidthI`: the advance of each glyph index of `glyphs` in whole pixels. `None`: not
    /// a DC; `Some(None)`: a bitmap face (it has no glyph indices).
    pub fn glyph_widths(&self, dc: u64, glyphs: &[u16]) -> Option<Option<Vec<i32>>> {
        self.dc(dc)?;
        let sel = self.font_sel(dc);
        let tf = sel.typeface();
        Some(glyphs.iter().map(|&g| tf.glyph_advance(tf.glyph_of(g, true)?)).collect())
    }

    /// `GetCharWidth32W`: the advance of each character `first..=last`.
    pub fn char_widths(&self, dc: u64, first: u32, last: u32) -> Option<Vec<i32>> {
        self.dc(dc)?;
        if first > last || last > 0xFFFF {
            return None;
        }
        let sel = self.font_sel(dc);
        let tf = sel.typeface();
        Some((first..=last).map(|c| tf.width(c as u16)).collect())
    }

    /// `GetTextFaceW`: the face name of the selected font. A face the
    /// program added reports its own spelling of the name (of the family, or
    /// the full name when that was asked for); a name Poly knows its Windows
    /// spelling; a name it does not know the stand-in family's name. A stock
    /// font has the name of its stock object (`GetTextFaceW.yaml`): two
    /// stock fonts that draw with the same face still differ in name.
    pub fn text_face(&self, dc: u64) -> Option<Vec<u16>> {
        let d = self.dc(dc)?;
        let name = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let font = u64::from(d.state.font);
        Some(match self.obj(font) {
            Some(Obj::Font { face, stock: false, logfont, .. }) => match LogFont::parse(logfont) {
                Some(lf) => self.face_name_of(&lf),
                None => name(stock_face_name(u32::MAX, *face)),
            },
            Some(Obj::Font { face, .. }) => {
                let stock = self.index_of(font).map_or(u32::MAX, |i| i as u32 - 1);
                name(stock_face_name(stock, *face))
            }
            _ => name("System"),
        })
    }

    fn face_name_of(&self, lf: &LogFont) -> Vec<u16> {
        let req = lf.face_name();
        if let Some(f) = self.text.table.find(req, lf.weight >= 600, lf.italic) {
            return if f.by_full_name { f.face.full.clone() } else { f.face.family.clone() };
        }
        if let Some(c) = fonttab::canonical_name(req) {
            return c.encode_utf16().collect();
        }
        if !req.is_empty() && fontmap::is_known(lf) {
            return req.to_vec();
        }
        let stand_in = match fontmap::map(lf).class {
            fontmap::Class::Sans => "Arial",
            fontmap::Class::Serif => "Times New Roman",
            fontmap::Class::Mono => "Courier New",
        };
        stand_in.encode_utf16().collect()
    }

    /// `TextOutW` (`TextOutW.yaml`): false for a bad DC.
    pub fn text_out(&mut self, dc: u64, x: i32, y: i32, text: &[u16]) -> bool {
        self.ext_text_out(dc, x, y, 0, None, text, None)
    }

    /// `ExtTextOutW`, as a yes or no: see [`Gdi::try_ext_text_out`].
    #[allow(clippy::too_many_arguments)]
    pub fn ext_text_out(
        &mut self,
        dc: u64,
        x: i32,
        y: i32,
        options: u32,
        rect: Option<Rect>,
        text: &[u16],
        advances: Option<&[i32]>,
    ) -> bool {
        self.try_ext_text_out(dc, x, y, options, rect, text, advances).is_ok()
    }

    /// `ExtTextOutW` (`ExtTextOutW.yaml`): `options` are `ETO_OPAQUE` (the
    /// rectangle is filled with the background colour first),
    /// `ETO_CLIPPED` (the text is clipped to it), `ETO_GLYPH_INDEX` (`text`
    /// holds glyph indices) and `ETO_PDY` (`advances` holds two values for
    /// every character); `advances` are `lpDx`, the distance from each
    /// character's origin to the next, which may be zero or negative. Their
    /// sum is the text's width for the alignment and the current position.
    #[allow(clippy::too_many_arguments)]
    pub fn try_ext_text_out(
        &mut self,
        dc: u64,
        x: i32,
        y: i32,
        options: u32,
        rect: Option<Rect>,
        text: &[u16],
        advances: Option<&[i32]>,
    ) -> Result<(), TextOutError> {
        let Some(d) = self.dc(dc) else { return Err(TextOutError::BadDc) };
        if !eto_options_ok(options, advances.is_some()) {
            return Err(TextOutError::Refused);
        }
        let state = d.state.clone();
        let rect = rect.map(normalized);
        if options & ETO_OPAQUE != 0
            && let Some(r) = rect
        {
            self.fill_rect_color(dc, r, state.bk);
        }
        if text.is_empty() {
            return Ok(());
        }
        let glyph_index = options & ETO_GLYPH_INDEX != 0;
        let sel = self.font_sel(dc);
        let tf = sel.typeface();
        let tm = tf.metrics();
        // `ETO_PDY`: pairs, along the line and across it.
        let pdy = options & ETO_PDY != 0;
        let step = if pdy { 2 } else { 1 };
        let own = |c: u16| if glyph_index { tf.glyph_width(c) } else { tf.advance(c) };
        let along: Option<Vec<i32>> = advances.map(|a| {
            text.iter().enumerate().map(|(i, &c)| a.get(i * step).copied().unwrap_or_else(|| own(c))).collect()
        });
        let across: Option<Vec<i32>> =
            advances.filter(|_| pdy).map(|a| (0..text.len()).map(|i| a.get(i * 2 + 1).copied().unwrap_or(0)).collect());
        let cx: i32 = match &along {
            Some(a) => a.iter().fold(0i32, |s, &v| s.wrapping_add(v)),
            None => text.iter().fold(0i32, |s, &c| s.wrapping_add(own(c))),
        };
        let rise: i32 = across.as_ref().map_or(0, |a| a.iter().fold(0i32, |s, &v| s.wrapping_add(v)));
        let align = TextAlign::from_bits(state.align);
        let (rx, ry) = if align.update_cp { state.pos } else { (x, y) };
        let x0 = align.first_origin(rx, cx);
        let top = match align.vertical {
            VAlign::Top => ry,
            VAlign::Bottom => ry - tm.height,
            VAlign::Baseline => ry - tm.ascent,
        };
        // The baseline origin: with an escapement the text's own axes turn
        // about the reference point.
        let esc = tf.outline().map_or(0, |o| o.escapement);
        let (ox, oy) = if esc == 0 {
            (x0, top + tm.ascent)
        } else {
            let (sn, cs) = crate::outline::sin_cos(esc);
            let (vx, vy) = ((x0 - rx) as f32, (top + tm.ascent - ry) as f32);
            // A quarter turn about the reference point puts the baseline one
            // pixel further away (`CreateFontIndirectW.yaml`, escapement).
            let bias = match esc {
                900 => 1.0,
                2700 => -1.0,
                _ => 0.0,
            };
            let dx = vx * cs + vy * sn + bias;
            let dy = -vx * sn + vy * cs;
            (rx + round_pixel(dx), ry + round_pixel(dy))
        };
        let clip = if options & ETO_CLIPPED != 0 { rect } else { None };
        let run = Run { text, glyph_index, advances: along.as_deref(), rises: across.as_deref(), cx, fill: true };
        let end = self.draw_run(dc, ox, oy, &run, clip);
        if align.update_cp
            && let Some(s) = self.state(dc)
        {
            s.pos.0 = align.end_x(rx, cx);
            // `ETO_PDY`: against the sum of all the second values, for every
            // horizontal alignment (the centre too).
            if rise != 0 || across.is_some() {
                s.pos.1 = ry.wrapping_sub(rise);
            }
            if esc != 0 {
                s.pos = end;
            }
        }
        Ok(())
    }

    /// Draw `text` (as in [`Gdi::draw_run`]) with its cell's top left at
    /// (`x0`, `y0`), for `DrawText`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_text_run(
        &mut self,
        dc: u64,
        x0: i32,
        y0: i32,
        text: &[u16],
        clip: Option<Rect>,
        advances: Option<&[i32]>,
        fill: bool,
    ) {
        let sel = self.font_sel(dc);
        let tf = sel.typeface();
        let ascent = tf.metrics().ascent;
        let cx = match advances {
            Some(a) => text.iter().enumerate().map(|(i, &c)| a.get(i).copied().unwrap_or_else(|| tf.advance(c))).sum(),
            None => tf.extent(text).0,
        };
        let run = Run { text, glyph_index: false, advances, rises: None, cx, fill };
        self.draw_run(dc, x0, y0 + ascent, &run, clip);
    }

    /// Fill the background cell of a line of text `w` wide whose top left is
    /// (`x`, `y`), in OPAQUE mode (`DrawText` does it once for a line whose
    /// tabs leave gaps).
    pub(crate) fn fill_text_cell(&mut self, dc: u64, x: i32, y: i32, w: i32, clip: Option<Rect>) {
        let height = self.font_sel(dc).typeface().metrics().height;
        let (x, y) = self.device_point(dc, x, y);
        let clip = clip.map(|c| self.device_rect(dc, c));
        self.with_target(dc, |b, state, dclip, _| {
            if state.bk_mode == TRANSPARENT {
                return;
            }
            let clip = match clip {
                Some(c) => dclip.intersect_rect(c),
                None => dclip.clone(),
            };
            Self::fill(b, &clip, Rect::new(x, y, x + w, y + height), 0xF0, Some(Rgb::from_colorref(state.bk)));
        });
    }

    /// Draw `run` with its first pen position at (`ox`, `oy`) on the
    /// baseline, in logical coordinates, clipped to `clip` too when given.
    /// A glyph of an outline font is blended into the surface by its
    /// coverage (grey scale antialiasing) or, for a bi-level font, set; a
    /// bitmap face's pixels are set. Underline and strike-out follow the
    /// `LOGFONTW`. Returns where the pen ends (logical).
    pub(crate) fn draw_run(&mut self, dc: u64, ox: i32, oy: i32, run: &Run<'_>, clip: Option<Rect>) -> (i32, i32) {
        let sel = self.font_sel(dc);
        let tf = sel.typeface();
        let tm = tf.metrics();
        let (dx0, dy0) = self.device_point(dc, ox, oy);
        let shift = (dx0 - ox, dy0 - oy);
        let clip = clip.map(|c| self.device_rect(dc, c));
        let (under, strike) = tf.line_metrics();
        let esc = tf.outline().map_or(0, |o| o.escapement);
        let hard = tf.outline().is_none_or(|o| o.bilevel);
        let cx = run.cx;
        let mut cache = self.text.glyphs.take().unwrap_or_else(|| GlyphCache::new(GLYPH_CACHE_BYTES));
        let mut end = (dx0, dy0);
        // Every pixel of the glyphs with its coverage; the pen's end.
        let glyphs = |cache: &mut GlyphCache, put: &mut dyn FnMut(i32, i32, [u8; 3])| -> (i32, i32) {
            if tf.is_outline() {
                return tf.draw_outline(cache, run.text, run.glyph_index, dx0, dy0, run.advances, run.rises, put);
            }
            let (mut x, mut y0) = (dx0, dy0 - tm.ascent);
            for (i, &c) in run.text.iter().enumerate() {
                let (w, rows) = tf.face.glyph(c);
                for (r, &row) in rows.iter().enumerate().take(tm.height as usize) {
                    if row == 0 {
                        continue;
                    }
                    for col in 0..w.min(16) {
                        if row & (0x8000 >> col) != 0 {
                            put(x + col, y0 + r as i32, [255; 3]);
                        }
                    }
                }
                x += run.advances.and_then(|a| a.get(i).copied()).unwrap_or(w);
                y0 -= run.rises.and_then(|a| a.get(i).copied()).unwrap_or(0);
            }
            (x, y0 + tm.ascent)
        };
        self.with_target(dc, |b, state, dclip, _| {
            let clip = match clip {
                Some(c) => dclip.intersect_rect(c),
                None => dclip.clone(),
            };
            let fg_rgb = Rgb::from_colorref(state.text);
            if state.bk_mode != TRANSPARENT && run.fill {
                let top = dy0 - tm.ascent;
                let cell = if esc != 0 {
                    // The box around the turned cell.
                    let (sn, cs) = crate::outline::sin_cos(esc);
                    let mut bb = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                    for s in [0, cx] {
                        for t in [-tm.ascent, tm.descent] {
                            let px = dx0 as f32 + s as f32 * cs + t as f32 * sn;
                            let py = dy0 as f32 - s as f32 * sn + t as f32 * cs;
                            let (px, py) = (round_pixel(px), round_pixel(py));
                            bb = (bb.0.min(px), bb.1.min(py), bb.2.max(px), bb.3.max(py));
                        }
                    }
                    Rect::new(bb.0, bb.1, bb.2, bb.3)
                } else if run.advances.is_none() {
                    Rect::new(dx0, top, dx0 + cx, top + tm.height)
                } else {
                    // `lpDx`: one rectangle that also holds the ink of every
                    // glyph, and with `ETO_PDY` every character's cell at
                    // its own height.
                    let mut ink: Option<(i32, i32)> = None;
                    glyphs(&mut cache, &mut |px, _, a| {
                        if is_ink(a, hard) {
                            ink = Some(ink.map_or((px, px + 1), |(l, r)| (l.min(px), r.max(px + 1))));
                        }
                    });
                    let (left, mut right) = dx_cell_columns(dx0, cx, ink);
                    // `ETO_PDY`: the right edge is one pixel farther.
                    if run.rises.is_some() {
                        right += 1;
                    }
                    let (mut up, mut high, mut low) = (0i32, 0i32, 0i32);
                    for r in run.rises.unwrap_or(&[]).iter().take(run.text.len().saturating_sub(1)) {
                        up = up.wrapping_add(*r);
                        high = high.max(up);
                        low = low.min(up);
                    }
                    Rect::new(left, top - high, right, top + tm.height - low)
                };
                Self::fill(b, &clip, cell, 0xF0, Some(Rgb::from_colorref(state.bk)));
            }
            end = glyphs(&mut cache, &mut |px, py, a| {
                if clip.contains_point(px, py) {
                    Self::blend(b, px, py, fg_rgb, a, hard);
                }
            });
            if esc == 0 {
                if sel.underline {
                    let top = dy0 + under.0;
                    Self::fill(b, &clip, Rect::new(dx0, top, dx0 + cx, top + under.1), 0xF0, Some(fg_rgb));
                }
                if sel.strike {
                    let top = dy0 + strike.0;
                    Self::fill(b, &clip, Rect::new(dx0, top, dx0 + cx, top + strike.1), 0xF0, Some(fg_rgb));
                }
            }
        });
        self.text.glyphs = Some(cache);
        (end.0 - shift.0, end.1 - shift.1)
    }

    /// `DrawText`'s mnemonic underline: `w` pixels wide at `x`, a single
    /// row one below the baseline of the cell whose top is `y` (logical
    /// coordinates), whatever the font's own underline says.
    pub(crate) fn draw_underline(&mut self, dc: u64, x: i32, w: i32, y: i32, clip: Option<Rect>) {
        let sel = self.font_sel(dc);
        let baseline = y + sel.typeface().metrics().ascent;
        let (x, y) = self.device_point(dc, x, baseline + 1);
        let clip = clip.map(|c| self.device_rect(dc, c));
        self.with_target(dc, |b, state, dclip, _| {
            let clip = match clip {
                Some(c) => dclip.intersect_rect(c),
                None => dclip.clone(),
            };
            Self::fill(b, &clip, Rect::new(x, y, x + w, y + 1), 0xF0, Some(Rgb::from_colorref(state.text)));
        });
    }

    /// Paint `fg` over the pixel with `alpha` (1 to 255) of coverage;
    /// `bilevel` text is all or nothing.
    fn blend(b: &mut Bitmap, x: i32, y: i32, fg: Rgb, alpha: [u8; 3], bilevel: bool) {
        if !b.contains(x, y) {
            return;
        }
        if b.bpp <= 8 || bilevel {
            // Too few colours to mix, or no mixing asked for: ink above half
            // coverage (of the average, for colour channels of their own).
            let avg = (u32::from(alpha[0]) + u32::from(alpha[1]) + u32::from(alpha[2])) / 3;
            if avg >= 128 {
                let v = b.from_rgb(fg);
                b.set_raw(x, y, v);
            }
            return;
        }
        let d = b.to_rgb(b.raw(x, y));
        let mix = |f: u8, d: u8, a: u8| {
            let a = u32::from(a);
            crate::alphablend::div255(u32::from(f) * a + u32::from(d) * (255 - a)) as u8
        };
        let out = Rgb { r: mix(fg.r, d.r, alpha[0]), g: mix(fg.g, d.g, alpha[1]), b: mix(fg.b, d.b, alpha[2]) };
        let v = b.from_rgb(out);
        b.set_raw(x, y, v);
    }

    /// Point a display DC at a window surface bitmap (the desktop link):
    /// `bitmap` is a DIB made with [`Gdi::create_dib`].
    pub fn set_surface(&mut self, dc: u64, bitmap: Option<u32>) {
        if let Some(d) = self.dc_mut(dc) {
            d.surface = bitmap;
        }
    }
}

/// A run of text for [`Gdi::draw_run`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Run<'a> {
    /// Characters, or glyph indices if `glyph_index`.
    pub text: &'a [u16],
    pub glyph_index: bool,
    /// `lpDx`: the distance from each character's origin to the next.
    pub advances: Option<&'a [i32]>,
    /// `ETO_PDY`'s second values: how far the characters after each one
    /// move up.
    pub rises: Option<&'a [i32]>,
    /// The text's length along the baseline.
    pub cx: i32,
    /// Fill the background cell in OPAQUE mode.
    pub fill: bool,
}

/// Whether a pixel with this coverage gets text colour: a bi-level glyph's
/// pixel from half coverage on, any coverage of a smoothed one.
fn is_ink(alpha: [u8; 3], hard: bool) -> bool {
    if hard { (u32::from(alpha[0]) + u32::from(alpha[1]) + u32::from(alpha[2])) / 3 >= 128 } else { alpha != [0; 3] }
}

/// `FillRect`'s rectangle: an inverted one is filled with its sides
/// swapped (observed: 9,5 to 8,4 fills the pixel at 8,4); an empty one
/// stays empty.
fn normalized(r: Rect) -> Rect {
    Rect::new(r.left.min(r.right), r.top.min(r.bottom), r.left.max(r.right), r.top.max(r.bottom))
}

/// A float coordinate rounded to the nearest pixel (halves away from zero).
fn round_pixel(v: f32) -> i32 {
    if v < 0.0 { -((-v + 0.5) as i32) } else { (v + 0.5) as i32 }
}

fn normalize(x: i32, y: i32, w: i32, h: i32) -> Rect {
    let (l, r) = if w < 0 { (x + w, x) } else { (x, x + w) };
    let (t, b) = if h < 0 { (y + h, y) } else { (y, y + h) };
    Rect::new(l, t, r, b)
}
