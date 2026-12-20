//! Our `d2d1.dll`: Direct2D factories, geometries, stroke styles, brushes,
//! bitmaps, and BGRA8 CPU software render targets wired to DirectWrite.
//!
//! Exports: `D2D1CreateFactory`, `D2D1MakeRotateMatrix`, `D2D1MakeSkewMatrix`,
//! `D2D1InvertMatrix`, `D2D1IsMatrixInvertible`.

#![no_std]
#![allow(clippy::missing_safety_doc, clippy::missing_transmute_annotations, clippy::upper_case_acronyms)]

extern crate alloc;

use core::ffi::c_void;

use poly_d2d::math::{Matrix3x2F, Point2F};
use poly_win32_gui as _;
use poly_win32_rt as _;

mod abi;
mod com;
mod factory;
mod geom;
mod target;
mod text;

fn unpack_pt(bits: u64) -> Point2F {
    Point2F::new(f32::from_bits(bits as u32), f32::from_bits((bits >> 32) as u32))
}

/// `D2D1CreateFactory(factoryType, riid, pFactoryOptions, ppIFactory)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn D2D1CreateFactory(
    factory_type: u32,
    riid: *const abi::GUID,
    opts: *const c_void,
    out: *mut *mut c_void,
) -> i32 {
    // SAFETY: validated inside.
    unsafe { factory::d2d1_create_factory(factory_type, riid, opts, out) }
}

/// `D2D1MakeRotateMatrix(angle, center, matrix)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn D2D1MakeRotateMatrix(angle: f32, center_bits: u64, matrix: *mut Matrix3x2F) {
    if !matrix.is_null() {
        // SAFETY: caller provides writable `D2D1_MATRIX_3X2_F`.
        unsafe { *matrix = Matrix3x2F::rotation(angle, unpack_pt(center_bits)) };
    }
}

/// `D2D1MakeSkewMatrix(angleX, angleY, center, matrix)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn D2D1MakeSkewMatrix(
    angle_x: f32,
    angle_y: f32,
    center_bits: u64,
    matrix: *mut Matrix3x2F,
) {
    if !matrix.is_null() {
        // SAFETY: caller provides writable `D2D1_MATRIX_3X2_F`.
        unsafe { *matrix = Matrix3x2F::skew(angle_x, angle_y, unpack_pt(center_bits)) };
    }
}

/// `D2D1InvertMatrix(matrix)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn D2D1InvertMatrix(matrix: *mut Matrix3x2F) -> i32 {
    if matrix.is_null() {
        return 0;
    }
    // SAFETY: caller provides readable/writable `D2D1_MATRIX_3X2_F`.
    unsafe {
        match (*matrix).invert() {
            Some(inv) => {
                *matrix = inv;
                1
            }
            None => 0,
        }
    }
}

/// `D2D1IsMatrixInvertible(matrix)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn D2D1IsMatrixInvertible(matrix: *const Matrix3x2F) -> i32 {
    if matrix.is_null() {
        return 0;
    }
    // SAFETY: caller provides readable `D2D1_MATRIX_3X2_F`.
    i32::from(unsafe { (*matrix).is_invertible() })
}

/// Entry point (`DllMain`): nothing to initialize.
#[unsafe(no_mangle)]
pub extern "system" fn d2d1_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    1
}
