//! Host-testable CoreGraphics 2D engine for Poly's `CoreGraphics.framework`.
//!
//! `no_std` with `alloc` so the Mach-O framework dylib reuses the exact same
//! geometry, colour conversion, pixel packing, path, gradient, and exact
//! signed-area coverage rasterizer that unit tests verify on Windows and Linux
//! hosts.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod bitmap;
pub mod ca_layer;
pub mod color;
pub mod context;
pub mod display;
pub mod geom;
pub mod glass;
pub mod gradient;
pub mod path;

pub use bitmap::{
    ALPHA_FIRST, ALPHA_LAST, ALPHA_MASK, ALPHA_NONE, ALPHA_NONE_SKIP_FIRST, ALPHA_NONE_SKIP_LAST, ALPHA_ONLY,
    ALPHA_PREMULTIPLIED_FIRST, ALPHA_PREMULTIPLIED_LAST, BGRA8_PREMUL_INFO, BITMAP_BYTE_ORDER_16_BIG,
    BITMAP_BYTE_ORDER_16_LITTLE, BITMAP_BYTE_ORDER_32_BIG, BITMAP_BYTE_ORDER_32_LITTLE, BITMAP_BYTE_ORDER_DEFAULT,
    BITMAP_BYTE_ORDER_MASK, BITMAP_FLOAT_COMPONENTS, PixelFormat,
};
pub use ca_layer::{
    CaLayer, DEFAULT_METAL_DRAWABLES, LayerContents, LayerId, LayerTree, MetalDrawable, MetalLayerState,
    TransactionStack,
};
pub use color::{BlendMode, ColorSpaceKind, ColorSpaceModel, Rgba};
pub use context::{ContextState, GState, Image, InterpolationQuality, rasterize_path, rasterize_subpaths};
pub use geom::{AffineTransform, Point, Rect, Size};
pub use glass::{
    GlassMaterial, GlassVariant, apply_liquid_glass, rounded_rect_normal, rounded_rect_sdf, separable_box_blur_bgra8,
};
pub use gradient::{DRAWS_AFTER_END, DRAWS_BEFORE_START, Gradient, GradientStop};
pub use path::{CIRCLE_KAPPA, LineCap, LineJoin, Path, PathElement, PathElementType, Subpath};
