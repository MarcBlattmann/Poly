use alloc::boxed::Box;
use alloc::vec;

use crate::bitmap::{AlphaMode, Bitmap, InterpolationMode};
use crate::brush::{Brush, ExtendMode, GradientStop, GradientStops};
use crate::geometry::{
    ArcSize, FigureBegin, FigureEnd, FillMode, Geometry, PathCmd, PathFigure, PathGeometry, SweepDirection,
};
use crate::math::{ColorF, Ellipse, Matrix3x2F, Point2F, RectF, RoundedRect};
use crate::raster::{AntialiasMode, RenderTarget};
use crate::stroke::{CapStyle, DashStyle, LineJoin, StrokeStyle};

#[test]
fn matrix_rotate_skew_invert() {
    let r = Matrix3x2F::rotation(90.0, Point2F::new(0.0, 0.0));
    let p = r.transform_point(Point2F::new(10.0, 0.0));
    assert!(p.x.abs() < 1e-4);
    assert!((p.y - 10.0).abs() < 1e-4);

    assert!(r.is_invertible());
    let inv = r.invert().unwrap();
    let id = r.multiply(inv);
    assert!((id.m11 - 1.0).abs() < 1e-4);
    assert!(id.m12.abs() < 1e-4);
    assert!(id.m21.abs() < 1e-4);
    assert!((id.m22 - 1.0).abs() < 1e-4);

    let singular = Matrix3x2F::new(1.0, 2.0, 2.0, 4.0, 0.0, 0.0);
    assert!(!singular.is_invertible());
    assert!(singular.invert().is_none());

    let sk = Matrix3x2F::skew(45.0, 0.0, Point2F::new(0.0, 0.0));
    let sp = sk.transform_point(Point2F::new(0.0, 10.0));
    assert!((sp.x - 10.0).abs() < 1e-3);
    assert!((sp.y - 10.0).abs() < 1e-3);
}

#[test]
fn clear_and_fill_rectangle() {
    let mut rt = RenderTarget::new(32, 32, 96.0, 96.0, AlphaMode::Premultiplied);
    rt.begin_draw();
    rt.clear(ColorF::BLACK);
    assert_eq!(rt.pixel(0, 0), [0, 0, 0, 255]);

    let red = Brush::solid(ColorF::rgb(1.0, 0.0, 0.0), 1.0);
    rt.fill_rectangle(RectF::new(4.0, 4.0, 12.0, 12.0), &red);
    assert_eq!(rt.pixel(6, 6), [0, 0, 255, 255]);
    assert_eq!(rt.pixel(2, 2), [0, 0, 0, 255]);
    assert!(rt.end_draw().is_ok());
}

#[test]
fn alpha_blend_and_clip_stack() {
    let mut rt = RenderTarget::new(32, 32, 96.0, 96.0, AlphaMode::Premultiplied);
    rt.begin_draw();
    rt.clear(ColorF::rgb(0.0, 0.0, 1.0)); // pure blue
    rt.push_axis_aligned_clip(RectF::new(10.0, 10.0, 20.0, 20.0), AntialiasMode::Aliased);
    rt.push_axis_aligned_clip(RectF::new(15.0, 10.0, 25.0, 20.0), AntialiasMode::Aliased);
    let semi_red = Brush::solid(ColorF::rgba(1.0, 0.0, 0.0, 0.5), 1.0);
    rt.fill_rectangle(RectF::new(0.0, 0.0, 32.0, 32.0), &semi_red);
    rt.pop_axis_aligned_clip();
    rt.pop_axis_aligned_clip();

    // Outside intersection remains pure blue.
    assert_eq!(rt.pixel(12, 12), [255, 0, 0, 255]);
    assert_eq!(rt.pixel(22, 12), [255, 0, 0, 255]);
    // Inside [15, 20) x [10, 20) is blended ~50% red + 50% blue.
    let mid = rt.pixel(17, 15);
    assert!((mid[0] as i32 - 128).abs() <= 2);
    assert_eq!(mid[1], 0);
    assert!((mid[2] as i32 - 128).abs() <= 2);
    assert_eq!(mid[3], 255);
}

#[test]
fn transform_rotation_draws_rotated_rect() {
    let mut rt = RenderTarget::new(64, 64, 96.0, 96.0, AlphaMode::Premultiplied);
    rt.begin_draw();
    rt.clear(ColorF::BLACK);
    rt.set_transform(Matrix3x2F::translation(32.0, 32.0));
    rt.set_transform(Matrix3x2F::rotation(45.0, Point2F::new(32.0, 32.0)));
    let green = Brush::solid(ColorF::rgb(0.0, 1.0, 0.0), 1.0);
    rt.fill_rectangle(RectF::new(22.0, 22.0, 42.0, 42.0), &green);
    // Center is green.
    assert_eq!(rt.pixel(32, 32), [0, 255, 0, 255]);
    // Original top-left corner (23, 23) rotated 45 deg around (32, 32) moves outside!
    assert_eq!(rt.pixel(23, 23), [0, 0, 0, 255]);
    // Diamond top tip (32, 20) is inside!
    assert_eq!(rt.pixel(32, 20), [0, 255, 0, 255]);
}

#[test]
fn rounded_rect_and_ellipse_fill() {
    let mut rt = RenderTarget::new(40, 40, 96.0, 96.0, AlphaMode::Premultiplied);
    rt.clear(ColorF::BLACK);
    let white = Brush::solid(ColorF::WHITE, 1.0);
    rt.fill_rounded_rectangle(
        RoundedRect { rect: RectF::new(2.0, 2.0, 20.0, 20.0), radius_x: 6.0, radius_y: 6.0 },
        &white,
    );
    // Center filled, extreme corner outside rounded radius.
    assert_eq!(rt.pixel(11, 11), [255, 255, 255, 255]);
    assert_eq!(rt.pixel(2, 2), [0, 0, 0, 255]);

    rt.fill_ellipse(Ellipse { point: Point2F::new(30.0, 30.0), radius_x: 6.0, radius_y: 6.0 }, &white);
    assert_eq!(rt.pixel(30, 30), [255, 255, 255, 255]);
    assert_eq!(rt.pixel(24, 24), [0, 0, 0, 255]);
}

#[test]
fn draw_line_and_dashed_stroke() {
    let mut rt = RenderTarget::new(40, 20, 96.0, 96.0, AlphaMode::Premultiplied);
    rt.clear(ColorF::BLACK);
    let white = Brush::solid(ColorF::WHITE, 1.0);
    let style = StrokeStyle {
        start_cap: CapStyle::Flat,
        end_cap: CapStyle::Flat,
        dash_cap: CapStyle::Flat,
        line_join: LineJoin::Miter,
        miter_limit: 10.0,
        dash_style: DashStyle::Dash,
        dash_offset: 0.0,
        dashes: vec![],
    };
    rt.draw_line(Point2F::new(0.0, 10.0), Point2F::new(40.0, 10.0), &white, 4.0, Some(&style));
    // Dash pattern [2, 2] * 4 = 8px on, 8px off.
    assert_eq!(rt.pixel(3, 10), [255, 255, 255, 255]);
    assert_eq!(rt.pixel(11, 10), [0, 0, 0, 255]);
    assert_eq!(rt.pixel(19, 10), [255, 255, 255, 255]);
}

#[test]
fn path_geometry_hole_alternate_and_winding() {
    let mut path = PathGeometry { fill_mode: FillMode::Alternate, figures: vec![] };
    path.figures.push(PathFigure {
        start: Point2F::new(2.0, 2.0),
        begin: FigureBegin::Filled,
        end: FigureEnd::Closed,
        commands: vec![
            PathCmd::Line(Point2F::new(30.0, 2.0)),
            PathCmd::Line(Point2F::new(30.0, 30.0)),
            PathCmd::Line(Point2F::new(2.0, 30.0)),
        ],
    });
    path.figures.push(PathFigure {
        start: Point2F::new(10.0, 10.0),
        begin: FigureBegin::Filled,
        end: FigureEnd::Closed,
        commands: vec![
            PathCmd::Line(Point2F::new(22.0, 10.0)),
            PathCmd::Line(Point2F::new(22.0, 22.0)),
            PathCmd::Line(Point2F::new(10.0, 22.0)),
        ],
    });
    let g = Geometry::Path(path);
    assert!(g.fill_contains_point(Point2F::new(5.0, 5.0), Matrix3x2F::IDENTITY, 0.25));
    assert!(!g.fill_contains_point(Point2F::new(16.0, 16.0), Matrix3x2F::IDENTITY, 0.25));

    let mut rt = RenderTarget::new(32, 32, 96.0, 96.0, AlphaMode::Premultiplied);
    rt.clear(ColorF::BLACK);
    let yellow = Brush::solid(ColorF::rgb(1.0, 1.0, 0.0), 1.0);
    rt.fill_geometry(&g, &yellow);
    assert_eq!(rt.pixel(5, 5), [0, 255, 255, 255]);
    assert_eq!(rt.pixel(16, 16), [0, 0, 0, 255]);

    // Arc flattening check.
    let mut arc_path = PathGeometry::new();
    arc_path.figures.push(PathFigure {
        start: Point2F::new(0.0, 10.0),
        begin: FigureBegin::Filled,
        end: FigureEnd::Open,
        commands: vec![PathCmd::Arc {
            end: Point2F::new(20.0, 10.0),
            size: (10.0, 10.0),
            rotation_deg: 0.0,
            sweep: SweepDirection::Clockwise,
            arc_size: ArcSize::Small,
        }],
    });
    let len = Geometry::Path(arc_path).compute_length(Matrix3x2F::IDENTITY, 0.25);
    assert!((len - core::f32::consts::PI * 10.0).abs() < 1.0);

    // Transformed geometry check.
    let tg = Geometry::Transformed {
        inner: Box::new(Geometry::Rectangle(RectF::new(0.0, 0.0, 10.0, 10.0))),
        transform: Matrix3x2F::translation(5.0, 7.0),
    };
    let b = tg.bounds(Matrix3x2F::IDENTITY);
    assert_eq!(b, RectF::new(5.0, 7.0, 15.0, 17.0));
}

#[test]
fn linear_gradient_brush_and_bitmap_draw() {
    let stops = GradientStops::new(
        vec![
            GradientStop { position: 0.0, color: ColorF::rgb(1.0, 0.0, 0.0) },
            GradientStop { position: 1.0, color: ColorF::rgb(0.0, 0.0, 1.0) },
        ],
        ExtendMode::Clamp,
    );
    let brush = Brush::LinearGradient {
        start: Point2F::new(0.0, 0.0),
        end: Point2F::new(100.0, 0.0),
        stops,
        opacity: 1.0,
        inv_transform: Matrix3x2F::IDENTITY,
    };
    let mut rt = RenderTarget::new(100, 10, 96.0, 96.0, AlphaMode::Premultiplied);
    rt.clear(ColorF::TRANSPARENT);
    rt.fill_rectangle(RectF::new(0.0, 0.0, 100.0, 10.0), &brush);
    assert!(rt.pixel(0, 5)[2] > 240); // red
    assert!(rt.pixel(99, 5)[0] > 240); // blue
    let mid = rt.pixel(50, 5);
    assert!((mid[0] as i32 - 128).abs() <= 4);
    assert!((mid[2] as i32 - 128).abs() <= 4);

    // Bitmap blit check.
    let src = [
        0u8, 255, 0, 255, 255, 0, 0, 255, // row 0: green, blue
        0, 0, 255, 255, 255, 255, 255, 255, // row 1: red, white
    ];
    let bmp = Bitmap::from_memory(2, 2, &src, 8, 96.0, 96.0, AlphaMode::Premultiplied);
    rt.draw_bitmap(&bmp, Some(RectF::new(10.0, 0.0, 14.0, 4.0)), 1.0, InterpolationMode::NearestNeighbor, None);
    assert_eq!(rt.pixel(10, 0), [0, 255, 0, 255]);
    assert_eq!(rt.pixel(13, 3), [255, 255, 255, 255]);
}

#[test]
fn blend_alpha_mask_grayscale_and_cleartype() {
    let mut rt = RenderTarget::new(16, 16, 96.0, 96.0, AlphaMode::Premultiplied);
    rt.clear(ColorF::BLACK);
    let white = Brush::solid(ColorF::WHITE, 1.0);
    let gray_mask = [0u8, 128, 255, 64];
    rt.blend_alpha_mask(2, 2, 2, 2, &gray_mask, false, &white);
    assert_eq!(rt.pixel(2, 2), [0, 0, 0, 255]);
    assert!((rt.pixel(3, 2)[2] as i32 - 128).abs() <= 1);
    assert_eq!(rt.pixel(2, 3), [255, 255, 255, 255]);

    // ClearType mask (RGB per pixel).
    let ct_mask = [255u8, 0, 128];
    rt.blend_alpha_mask(8, 8, 1, 1, &ct_mask, true, &white);
    let px = rt.pixel(8, 8);
    assert_eq!(px[2], 255); // R
    assert_eq!(px[1], 0); // G
    assert!((px[0] as i32 - 128).abs() <= 1); // B
}
