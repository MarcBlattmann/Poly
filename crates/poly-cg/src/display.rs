//! Clean-room CoreGraphics display mode metadata, sfnt table lookup for
//! `CGFontCopyTableForTag`, and `CGRect` dictionary key constants.

/// Virtual main display identifier.
pub const MAIN_DISPLAY_ID: u32 = 1;

/// Default virtual display mode matching Poly's desktop viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayMode {
    pub width: usize,
    pub height: usize,
    pub refresh_rate: f64,
}

impl DisplayMode {
    pub const DEFAULT: Self = Self { width: 1920, height: 1080, refresh_rate: 60.0 };
}

/// Extract the byte slice for sfnt table `tag` (big-endian 4-byte code) from
/// raw TrueType/OpenType/TTC font data.
#[must_use]
pub fn sfnt_table(data: &[u8], tag: u32) -> Option<&[u8]> {
    if data.len() < 12 {
        return None;
    }
    let sfnt = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    let base = if sfnt == u32::from_be_bytes(*b"ttcf") {
        if data.len() < 16 {
            return None;
        }
        u32::from_be_bytes([data[12], data[13], data[14], data[15]]) as usize
    } else {
        0
    };
    if base + 12 > data.len() {
        return None;
    }
    let num_tables = u16::from_be_bytes([data[base + 4], data[base + 5]]) as usize;
    for i in 0..num_tables {
        let rec = base + 12 + i * 16;
        if rec + 16 > data.len() {
            break;
        }
        let rec_tag = u32::from_be_bytes([data[rec], data[rec + 1], data[rec + 2], data[rec + 3]]);
        if rec_tag == tag {
            let offset = u32::from_be_bytes([data[rec + 8], data[rec + 9], data[rec + 10], data[rec + 11]]) as usize;
            let length = u32::from_be_bytes([data[rec + 12], data[rec + 13], data[rec + 14], data[rec + 15]]) as usize;
            let end = offset.checked_add(length)?;
            if end <= data.len() {
                return Some(&data[offset..end]);
            }
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn default_display_mode_values() {
        assert_eq!(MAIN_DISPLAY_ID, 1);
        assert_eq!(DisplayMode::DEFAULT.width, 1920);
        assert_eq!(DisplayMode::DEFAULT.height, 1080);
        assert_eq!(DisplayMode::DEFAULT.refresh_rate, 60.0);
    }

    #[test]
    fn sfnt_table_finds_and_rejects() {
        let mut sfnt = vec![0u8; 12 + 16];
        sfnt[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        sfnt[4..6].copy_from_slice(&1u16.to_be_bytes());
        sfnt[12..16].copy_from_slice(b"name");
        sfnt[20..24].copy_from_slice(&28u32.to_be_bytes());
        sfnt[24..28].copy_from_slice(&4u32.to_be_bytes());
        sfnt.extend_from_slice(b"TEST");
        assert_eq!(sfnt_table(&sfnt, u32::from_be_bytes(*b"name")), Some(&b"TEST"[..]));
        assert_eq!(sfnt_table(&sfnt, u32::from_be_bytes(*b"head")), None);
        assert_eq!(sfnt_table(&[0u8; 4], u32::from_be_bytes(*b"name")), None);
    }
}
