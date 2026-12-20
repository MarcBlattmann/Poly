//! Rules of Poly's DirectComposition objects (`dcomp.dll`): creation interface ids, surface
//! descriptions and draw rectangles, surface handle access masks, and visual / clip / transform
//! setter validation.
//!
//! Every rule here follows the observed behaviour recorded in `specs/windows/dcomp.dll/*.yaml`
//! (spec agent `spec-chrome-win-s5`, PR #270); constants are from the public SDK headers
//! (`dcomp.h`, `dcomptypes.h`, `dxgiformat.h`, `winerror.h`).

use crate::hr::*;

pub use crate::dcomp_tree::*;

/// `DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED` (`winerror.h`).
pub const DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED: HRESULT = 0x8898_0800u32 as i32;
/// `DCOMPOSITION_ERROR_SURFACE_NOT_BEING_RENDERED` (`winerror.h`).
pub const DCOMPOSITION_ERROR_SURFACE_NOT_BEING_RENDERED: HRESULT = 0x8898_0802u32 as i32;
/// Returned by `DCompositionCreateSurfaceHandle` when `desiredAccess` is `0xFFFFFFFF`
/// (`DCompositionCreateSurfaceHandle.yaml` `access`).
pub const SURFACE_HANDLE_ACCESS_DENIED: HRESULT = 0xD000_0061u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_INVALID_HANDLE)` (`winerror.h`).
pub const HRESULT_INVALID_HANDLE: HRESULT = 0x8007_0006u32 as i32;
/// `DXGI_ERROR_ALREADY_EXISTS` (`winerror.h`).
pub const DXGI_ERROR_ALREADY_EXISTS: HRESULT = 0x887A_0036u32 as i32;

/// Which `DCompositionCreateDevice*` export was called.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeviceVersion {
    V1,
    V2,
    V3,
}

/// Which device interface id a caller asked `DCompositionCreateDevice*` for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeviceIid {
    Device,
    Device2,
    DesktopDevice,
    Device3,
    Device4,
    Device5,
    DeviceDebug,
    Unknown,
    Other,
}

/// Whether `DCompositionCreateDevice{,2,3}` accepts `iid` (`DCompositionCreateDevice.yaml`
/// `ids_all`). Even though a v2/v3 object answers more interfaces via `QueryInterface`, the
/// creation functions accept only these exact ids.
pub fn check_create_device_iid(version: DeviceVersion, iid: DeviceIid) -> Result<(), HRESULT> {
    let ok = match version {
        DeviceVersion::V1 => iid == DeviceIid::Device,
        DeviceVersion::V2 => matches!(iid, DeviceIid::Device | DeviceIid::DesktopDevice),
        DeviceVersion::V3 => matches!(iid, DeviceIid::Device | DeviceIid::DesktopDevice | DeviceIid::Device4),
    };
    if ok { Ok(()) } else { Err(E_NOINTERFACE) }
}

/// Validate `DCompositionCreateSurfaceHandle`'s `desiredAccess`
/// (`DCompositionCreateSurfaceHandle.yaml` `access`).
pub fn check_surface_handle_access(access: u32) -> Result<(), HRESULT> {
    if access == u32::MAX { Err(SURFACE_HANDLE_ACCESS_DENIED) } else { Ok(()) }
}

/// Bytes per texel of the formats accepted by `CreateSurface` / `CreateVirtualSurface`.
pub fn surface_bpp(format: u32) -> Option<u64> {
    match format {
        // DXGI_FORMAT_B8G8R8A8_UNORM (87), DXGI_FORMAT_R8G8B8A8_UNORM (28)
        28 | 87 => Some(4),
        // DXGI_FORMAT_R16G16B16A16_FLOAT (10)
        10 => Some(8),
        _ => None,
    }
}

/// Validate `CreateSurface` / `CreateVirtualSurface` arguments
/// (`IDCompositionDevice.CreateSurface.yaml` `create_surface`, `huge_sizes`).
///
/// Returns `Ok(is_huge_virtual)` when valid: a virtual surface whose backing size exceeds 4 GiB
/// succeeds at creation, and later drawing + committing marks the device removed
/// (`huge_removes_device`).
pub fn check_surface(w: u32, h: u32, format: u32, alpha: u32, desktop: bool, virt: bool) -> Result<bool, HRESULT> {
    let Some(bpp) = surface_bpp(format) else {
        return Err(E_INVALIDARG);
    };
    // DXGI_ALPHA_MODE_UNSPECIFIED (0), PREMULTIPLIED (1), IGNORE (3); STRAIGHT (2) rejected.
    if !matches!(alpha, 0 | 1 | 3) {
        return Err(E_INVALIDARG);
    }
    if w == 0 || h == 0 {
        // v1 rejects every zero dimension. Desktop allows 0x0 on both, and a single zero
        // dimension only on virtual surfaces.
        let zero_ok = desktop && ((w == 0 && h == 0) || virt);
        if !zero_ok {
            return Err(E_INVALIDARG);
        }
        return Ok(false);
    }
    let bytes = (w as u128).saturating_mul(h as u128).saturating_mul(bpp as u128);
    if !virt {
        // Observed: 16385x1, 1x16385 and 4096x4096 succeed; 100000x100000 fails E_OUTOFMEMORY.
        if bytes > 1u128 << 30 {
            return Err(E_OUTOFMEMORY);
        }
        return Ok(false);
    }
    // Virtual surfaces accept huge sizes (32768x32768 stays healthy; 100000x100000 poisons Commit).
    Ok(bytes > 16u128 << 30)
}

/// Validate `IDCompositionSurface::BeginDraw`'s optional update rectangle
/// (`IDCompositionDevice.CreateSurface.yaml` `begin_draw`).
pub fn check_begin_draw_rect(rect: Option<[i32; 4]>, width: u32, height: u32, drawn_full: bool) -> Result<(), HRESULT> {
    let Some([left, top, right, bottom]) = rect else {
        return Ok(());
    };
    if !drawn_full {
        return Err(E_INVALIDARG);
    }
    let (w, h) = (width as i64, height as i64);
    let (l, t, r, b) = (left as i64, top as i64, right as i64, bottom as i64);
    if l < 0 || t < 0 || r <= l || b <= t || r > w || b > h {
        return Err(E_INVALIDARG);
    }
    Ok(())
}

/// Validate a finite float setter (`SetOffsetX/Y/Z`, `SetOpacity`, clip and transform setters).
pub fn check_finite(v: f32) -> Result<(), HRESULT> {
    if v.is_finite() { Ok(()) } else { Err(E_INVALIDARG) }
}

/// Validate `SetBitmapInterpolationMode` (0 nearest, 1 linear, -1 inherit).
pub fn check_interp_mode(mode: i32) -> Result<(), HRESULT> {
    if (-1..=1).contains(&mode) { Ok(()) } else { Err(E_INVALIDARG) }
}

/// Validate `SetBorderMode` (0 soft, 1 hard, -1 inherit).
pub fn check_border_mode(mode: i32) -> Result<(), HRESULT> {
    if (-1..=1).contains(&mode) { Ok(()) } else { Err(E_INVALIDARG) }
}

/// Validate `SetCompositeMode` (0 source over, 1 destination invert, 2 min blend, -1 inherit).
pub fn check_composite_mode(mode: i32) -> Result<(), HRESULT> {
    if (-1..=2).contains(&mode) { Ok(()) } else { Err(E_INVALIDARG) }
}

/// Validate `SetOpacityMode` (0 layer, 1 multiply, -1 inherit).
pub fn check_opacity_mode(mode: i32) -> Result<(), HRESULT> {
    if (-1..=1).contains(&mode) { Ok(()) } else { Err(E_INVALIDARG) }
}

/// Validate `SetBackFaceVisibility` (0 visible, 1 hidden, -1 inherit).
pub fn check_backface_visibility(mode: i32) -> Result<(), HRESULT> {
    if (-1..=1).contains(&mode) { Ok(()) } else { Err(E_INVALIDARG) }
}

/// Validate `SetDepthMode` (0 tree, 1 spatial, -1 inherit; 3 sorted is rejected on Windows 11).
pub fn check_depth_mode(mode: i32) -> Result<(), HRESULT> {
    if (-1..=1).contains(&mode) { Ok(()) } else { Err(E_INVALIDARG) }
}

/// Validate `IDCompositionMatrixTransform::SetMatrixElement(row, column, value)`
/// (`IDCompositionDevice2.CreateMatrixTransform.yaml` `matrix`).
pub fn check_matrix_element(row: i32, col: i32, value: f32) -> Result<(), HRESULT> {
    if (0..3).contains(&row) && (0..2).contains(&col) && value.is_finite() { Ok(()) } else { Err(E_INVALIDARG) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_device_iids() {
        assert_eq!(check_create_device_iid(DeviceVersion::V1, DeviceIid::Device), Ok(()));
        assert_eq!(check_create_device_iid(DeviceVersion::V1, DeviceIid::DesktopDevice), Err(E_NOINTERFACE));
        assert_eq!(check_create_device_iid(DeviceVersion::V1, DeviceIid::Device2), Err(E_NOINTERFACE));
        assert_eq!(check_create_device_iid(DeviceVersion::V1, DeviceIid::Unknown), Err(E_NOINTERFACE));

        assert_eq!(check_create_device_iid(DeviceVersion::V2, DeviceIid::Device), Ok(()));
        assert_eq!(check_create_device_iid(DeviceVersion::V2, DeviceIid::DesktopDevice), Ok(()));
        assert_eq!(check_create_device_iid(DeviceVersion::V2, DeviceIid::Device2), Err(E_NOINTERFACE));
        assert_eq!(check_create_device_iid(DeviceVersion::V2, DeviceIid::Device4), Err(E_NOINTERFACE));

        assert_eq!(check_create_device_iid(DeviceVersion::V3, DeviceIid::Device), Ok(()));
        assert_eq!(check_create_device_iid(DeviceVersion::V3, DeviceIid::DesktopDevice), Ok(()));
        assert_eq!(check_create_device_iid(DeviceVersion::V3, DeviceIid::Device4), Ok(()));
        assert_eq!(check_create_device_iid(DeviceVersion::V3, DeviceIid::Device3), Err(E_NOINTERFACE));
        assert_eq!(check_create_device_iid(DeviceVersion::V3, DeviceIid::Device5), Err(E_NOINTERFACE));
        assert_eq!(check_create_device_iid(DeviceVersion::V3, DeviceIid::DeviceDebug), Err(E_NOINTERFACE));
    }

    #[test]
    fn surface_handle_access() {
        for ok in [0, 1, 2, 3, 4, 0x1000_0000, 0xC000_0000, 0x1F_0003, 0x0200_0000, 0x0010_0000] {
            assert_eq!(check_surface_handle_access(ok), Ok(()));
        }
        assert_eq!(check_surface_handle_access(u32::MAX), Err(SURFACE_HANDLE_ACCESS_DENIED));
    }

    #[test]
    fn surfaces_and_virtual_surfaces() {
        // Formats and alpha modes.
        assert_eq!(check_surface(64, 64, 87, 1, true, false), Ok(false));
        assert_eq!(check_surface(64, 64, 87, 3, true, false), Ok(false));
        assert_eq!(check_surface(64, 64, 87, 0, true, false), Ok(false));
        assert_eq!(check_surface(64, 64, 87, 2, true, false), Err(E_INVALIDARG));
        assert_eq!(check_surface(64, 64, 28, 1, true, false), Ok(false));
        assert_eq!(check_surface(64, 64, 10, 1, true, false), Ok(false));
        assert_eq!(check_surface(64, 64, 24, 1, true, false), Err(E_INVALIDARG));
        assert_eq!(check_surface(64, 64, 61, 1, true, false), Err(E_INVALIDARG));
        assert_eq!(check_surface(64, 64, 0, 1, true, false), Err(E_INVALIDARG));

        // Zero sizes: desktop vs v1, surface vs virtual surface.
        assert_eq!(check_surface(0, 0, 87, 1, true, false), Ok(false));
        assert_eq!(check_surface(0, 0, 87, 1, true, true), Ok(false));
        assert_eq!(check_surface(0, 0, 87, 1, false, false), Err(E_INVALIDARG));
        assert_eq!(check_surface(0, 0, 87, 1, false, true), Err(E_INVALIDARG));
        assert_eq!(check_surface(0, 64, 87, 1, true, false), Err(E_INVALIDARG));
        assert_eq!(check_surface(0, 64, 87, 1, true, true), Ok(false));
        assert_eq!(check_surface(0, 64, 87, 1, false, true), Err(E_INVALIDARG));

        // Huge sizes.
        assert_eq!(check_surface(4096, 4096, 87, 1, true, false), Ok(false));
        assert_eq!(check_surface(16385, 1, 87, 1, true, false), Ok(false));
        assert_eq!(check_surface(1, 16385, 87, 1, true, false), Ok(false));
        assert_eq!(check_surface(100_000, 100_000, 87, 1, true, false), Err(E_OUTOFMEMORY));
        assert_eq!(check_surface(100_000, 100_000, 87, 1, false, false), Err(E_OUTOFMEMORY));
        assert_eq!(check_surface(16385, 16385, 87, 1, true, true), Ok(false));
        assert_eq!(check_surface(32768, 32768, 87, 1, true, true), Ok(false));
        assert_eq!(check_surface(100_000, 100_000, 87, 1, true, true), Ok(true));
    }

    #[test]
    fn begin_draw_rects() {
        assert_eq!(check_begin_draw_rect(None, 32, 32, false), Ok(()));
        assert_eq!(check_begin_draw_rect(Some([4, 4, 20, 20]), 32, 32, false), Err(E_INVALIDARG));
        assert_eq!(check_begin_draw_rect(Some([4, 4, 20, 20]), 32, 32, true), Ok(()));
        assert_eq!(check_begin_draw_rect(Some([0, 0, 32, 32]), 32, 32, true), Ok(()));
        assert_eq!(check_begin_draw_rect(Some([0, 0, 33, 33]), 32, 32, true), Err(E_INVALIDARG));
        assert_eq!(check_begin_draw_rect(Some([-1, 0, 8, 8]), 32, 32, true), Err(E_INVALIDARG));
        assert_eq!(check_begin_draw_rect(Some([8, 8, 8, 8]), 32, 32, true), Err(E_INVALIDARG));
        assert_eq!(check_begin_draw_rect(Some([10, 8, 8, 12]), 32, 32, true), Err(E_INVALIDARG));
    }

    #[test]
    fn visual_and_matrix_validation() {
        assert_eq!(check_finite(0.0), Ok(()));
        assert_eq!(check_finite(-0.0), Ok(()));
        assert_eq!(check_finite(f32::MAX), Ok(()));
        assert_eq!(check_finite(f32::MIN_POSITIVE), Ok(()));
        assert_eq!(check_finite(-1.0), Ok(()));
        assert_eq!(check_finite(f32::INFINITY), Err(E_INVALIDARG));
        assert_eq!(check_finite(f32::NEG_INFINITY), Err(E_INVALIDARG));
        assert_eq!(check_finite(f32::NAN), Err(E_INVALIDARG));

        for m in [-1, 0, 1] {
            assert_eq!(check_interp_mode(m), Ok(()));
            assert_eq!(check_border_mode(m), Ok(()));
            assert_eq!(check_opacity_mode(m), Ok(()));
            assert_eq!(check_backface_visibility(m), Ok(()));
            assert_eq!(check_depth_mode(m), Ok(()));
            assert_eq!(check_composite_mode(m), Ok(()));
        }
        assert_eq!(check_composite_mode(2), Ok(()));
        assert_eq!(check_composite_mode(3), Err(E_INVALIDARG));
        assert_eq!(check_interp_mode(2), Err(E_INVALIDARG));
        assert_eq!(check_interp_mode(i32::MIN), Err(E_INVALIDARG));
        assert_eq!(check_border_mode(2), Err(E_INVALIDARG));
        assert_eq!(check_opacity_mode(2), Err(E_INVALIDARG));
        assert_eq!(check_backface_visibility(2), Err(E_INVALIDARG));
        assert_eq!(check_depth_mode(2), Err(E_INVALIDARG));
        assert_eq!(check_depth_mode(3), Err(E_INVALIDARG));
        assert_eq!(check_depth_mode(4), Err(E_INVALIDARG));

        for r in 0..3 {
            for c in 0..2 {
                assert_eq!(check_matrix_element(r, c, 3.0), Ok(()));
            }
        }
        assert_eq!(check_matrix_element(0, 2, 3.0), Err(E_INVALIDARG));
        assert_eq!(check_matrix_element(3, 0, 3.0), Err(E_INVALIDARG));
        assert_eq!(check_matrix_element(-1, 0, 3.0), Err(E_INVALIDARG));
        assert_eq!(check_matrix_element(0, -1, 3.0), Err(E_INVALIDARG));
        assert_eq!(check_matrix_element(0, 0, f32::NAN), Err(E_INVALIDARG));
    }
}
