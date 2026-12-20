//! Clean-room `OpenGL.framework` CGL pixel format attribute parser and error
//! constants (`OpenGL/CGLTypes.h`, `OpenGL/OpenGL.h`).

/// `kCGLNoError` (`OpenGL/CGLTypes.h`).
pub const CGL_NO_ERROR: i32 = 0;
/// `kCGLBadAttribute` (`OpenGL/CGLTypes.h`).
pub const CGL_BAD_ATTRIBUTE: i32 = 10_000;
/// `kCGLBadRendererInfo` (`OpenGL/CGLTypes.h`).
pub const CGL_BAD_RENDERER_INFO: i32 = 10_003;
/// `kCGLBadMatch` (`OpenGL/CGLTypes.h`).
pub const CGL_BAD_MATCH: i32 = 10_009;
/// `kCGLBadAddress` (`OpenGL/CGLTypes.h`).
pub const CGL_BAD_ADDRESS: i32 = 10_014;

/// Common `CGLPixelFormatAttribute` values (`OpenGL/CGLTypes.h`).
pub const CGL_PFA_DOUBLE_BUFFER: i32 = 5;
pub const CGL_PFA_COLOR_SIZE: i32 = 8;
pub const CGL_PFA_ALPHA_SIZE: i32 = 11;
pub const CGL_PFA_DEPTH_SIZE: i32 = 12;
pub const CGL_PFA_STENCIL_SIZE: i32 = 13;
pub const CGL_PFA_SUPERSAMPLE: i32 = 60;
pub const CGL_PFA_NO_RECOVERY: i32 = 72;
pub const CGL_PFA_ACCELERATED: i32 = 73;
pub const CGL_PFA_ALLOW_OFFLINE_RENDERERS: i32 = 96;
pub const CGL_PFA_OPENGL_PROFILE: i32 = 99;

/// Parsed summary of a 0-terminated `CGLPixelFormatAttribute` array.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PixelFormatRequest {
    pub double_buffer: bool,
    pub accelerated: bool,
    pub allow_offline: bool,
    pub no_recovery: bool,
    pub color_size: i32,
    pub alpha_size: i32,
    pub depth_size: i32,
    pub stencil_size: i32,
    pub opengl_profile: i32,
}

/// Returns true if the attribute consumes one following integer parameter.
pub const fn attribute_takes_value(attr: i32) -> bool {
    matches!(
        attr,
        8 | 11 | 12 | 13 | 14 | 15 | 51 | 52 | 55 | 56 | 59 | 70 | 76 | 77 | 78 | 83 | 84 | 99 | 100 | 101 | 102
    )
}

/// Parses a 0-terminated `CGLPixelFormatAttribute` list.
///
/// Returns `Err(CGL_BAD_ATTRIBUTE)` if a value-bearing attribute lacks a value
/// or a negative attribute identifier is encountered.
pub fn parse_pixel_format_attributes(attribs: &[i32]) -> Result<PixelFormatRequest, i32> {
    let mut req = PixelFormatRequest::default();
    let mut i = 0;
    while i < attribs.len() {
        let attr = attribs[i];
        if attr == 0 {
            return Ok(req);
        }
        if attr < 0 {
            return Err(CGL_BAD_ATTRIBUTE);
        }
        i += 1;
        let val = if attribute_takes_value(attr) {
            let Some(&v) = attribs.get(i) else {
                return Err(CGL_BAD_ATTRIBUTE);
            };
            i += 1;
            Some(v)
        } else {
            None
        };
        match attr {
            CGL_PFA_DOUBLE_BUFFER => req.double_buffer = true,
            CGL_PFA_ACCELERATED => req.accelerated = true,
            CGL_PFA_ALLOW_OFFLINE_RENDERERS => req.allow_offline = true,
            CGL_PFA_NO_RECOVERY => req.no_recovery = true,
            CGL_PFA_COLOR_SIZE => req.color_size = val.unwrap_or(0),
            CGL_PFA_ALPHA_SIZE => req.alpha_size = val.unwrap_or(0),
            CGL_PFA_DEPTH_SIZE => req.depth_size = val.unwrap_or(0),
            CGL_PFA_STENCIL_SIZE => req.stencil_size = val.unwrap_or(0),
            CGL_PFA_OPENGL_PROFILE => req.opengl_profile = val.unwrap_or(0),
            _ => {}
        }
    }
    Ok(req)
}

/// Clean-room decision for `CGLChoosePixelFormat`.
///
/// Validates the attribute list and returns `CGL_BAD_MATCH` (0 matching
/// renderers/pixel formats) because Poly exposes no hardware OpenGL renderer
/// in v0.
pub fn choose_pixel_format(attribs: Option<&[i32]>) -> (i32, i32) {
    let Some(list) = attribs else {
        return (CGL_BAD_ADDRESS, 0);
    };
    if let Err(err) = parse_pixel_format_attributes(list) {
        return (err, 0);
    }
    (CGL_BAD_MATCH, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_typical_chrome_cgl_attributes() {
        let attribs = [
            CGL_PFA_ACCELERATED,
            CGL_PFA_DOUBLE_BUFFER,
            CGL_PFA_COLOR_SIZE,
            24,
            CGL_PFA_ALPHA_SIZE,
            8,
            CGL_PFA_DEPTH_SIZE,
            24,
            CGL_PFA_STENCIL_SIZE,
            8,
            CGL_PFA_OPENGL_PROFILE,
            0x3200,
            CGL_PFA_ALLOW_OFFLINE_RENDERERS,
            0,
        ];
        let req = parse_pixel_format_attributes(&attribs).unwrap();
        assert!(req.accelerated);
        assert!(req.double_buffer);
        assert!(req.allow_offline);
        assert_eq!(req.color_size, 24);
        assert_eq!(req.alpha_size, 8);
        assert_eq!(req.depth_size, 24);
        assert_eq!(req.stencil_size, 8);
        assert_eq!(req.opengl_profile, 0x3200);
    }

    #[test]
    fn rejects_truncated_value_attribute() {
        assert_eq!(parse_pixel_format_attributes(&[CGL_PFA_COLOR_SIZE]), Err(CGL_BAD_ATTRIBUTE));
        assert_eq!(parse_pixel_format_attributes(&[-1, 0]), Err(CGL_BAD_ATTRIBUTE));
    }

    #[test]
    fn choose_pixel_format_reports_no_match() {
        assert_eq!(choose_pixel_format(None), (CGL_BAD_ADDRESS, 0));
        assert_eq!(choose_pixel_format(Some(&[CGL_PFA_COLOR_SIZE])), (CGL_BAD_ATTRIBUTE, 0));
        assert_eq!(choose_pixel_format(Some(&[CGL_PFA_ACCELERATED, 0])), (CGL_BAD_MATCH, 0));
    }
}
