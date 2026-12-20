//! Direct2D without COM: the host-testable logic of Poly's `d2d1.dll`.
//!
//! Written from public Microsoft Learn Direct2D documentation and `d2d1.h` /
//! `d2d1_1.h` (CLEAN_ROOM.md).
//!
//! - [`math`]: `Matrix3x2F`, rectangles, rounded rectangles, ellipses, colors.
//! - [`geometry`]: path, rectangle, rounded-rectangle, ellipse, group, and
//!   transformed geometries with Bezier/arc flattening and hit-testing.
//! - [`stroke`]: stroke styles, dash patterns, and polyline-to-polygon
//!   expansion with caps and joins.
//! - [`brush`]: solid, linear gradient, and radial gradient brushes.
//! - [`bitmap`]: BGRA8 bitmaps with nearest and bilinear sampling.
//! - [`raster`]: CPU BGRA8 software rasterizer with transforms, clip stack,
//!   layer stack, anti-aliased polygon fill, and DirectWrite alpha mask
//!   blending (grayscale and ClearType).

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod bitmap;
pub mod brush;
pub mod geometry;
pub mod math;
pub mod raster;
pub mod stroke;

#[cfg(test)]
mod tests;
