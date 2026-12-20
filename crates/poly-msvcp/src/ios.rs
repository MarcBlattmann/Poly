//! Shared constants, layout sizes/offsets, failure message rules, and C-locale `_Locinfo` strings
//! for `ios_base`, `basic_ios`, `basic_streambuf`, `basic_ostream`, `basic_istream`,
//! `basic_iostream`, `locale`, and `_Locinfo` (`spec-vcrt-2` sheets).

/// `ios_base::fmtflags` (`int`).
pub mod fmtflags {
    pub const SKIPWS: i32 = 0x0001;
    pub const UNITBUF: i32 = 0x0002;
    pub const UPPERCASE: i32 = 0x0004;
    pub const SHOWBASE: i32 = 0x0008;
    pub const SHOWPOINT: i32 = 0x0010;
    pub const SHOWPOS: i32 = 0x0020;
    pub const LEFT: i32 = 0x0040;
    pub const RIGHT: i32 = 0x0080;
    pub const INTERNAL: i32 = 0x0100;
    pub const DEC: i32 = 0x0200;
    pub const OCT: i32 = 0x0400;
    pub const HEX: i32 = 0x0800;
    pub const SCIENTIFIC: i32 = 0x1000;
    pub const FIXED: i32 = 0x2000;
    pub const BOOLALPHA: i32 = 0x4000;

    pub const ADJUSTFIELD: i32 = LEFT | RIGHT | INTERNAL; // 0x01C0
    pub const BASEFIELD: i32 = DEC | OCT | HEX; // 0x0E00
    pub const FLOATFIELD: i32 = SCIENTIFIC | FIXED; // 0x3000
    pub const MASK: i32 = 0xFFFF;
    pub const DEFAULT: i32 = SKIPWS | DEC; // 0x0201
}

/// `ios_base::iostate` (`int`).
pub mod iostate {
    pub const GOODBIT: i32 = 0x00;
    pub const EOFBIT: i32 = 0x01;
    pub const FAILBIT: i32 = 0x02;
    pub const BADBIT: i32 = 0x04;
    pub const HARDFAIL: i32 = 0x10;
    pub const MASK: i32 = 0x17;
}

/// `ios_base::openmode` (`int`).
pub mod openmode {
    pub const IN: i32 = 0x01;
    pub const OUT: i32 = 0x02;
    pub const ATE: i32 = 0x04;
    pub const APP: i32 = 0x08;
    pub const TRUNC: i32 = 0x10;
    pub const BINARY: i32 = 0x20;
}

/// `ios_base::seekdir` (`int`).
pub mod seekdir {
    pub const BEG: i32 = 0;
    pub const CUR: i32 = 1;
    pub const END: i32 = 2;
}

/// `ios_base::event` (`int`).
pub mod event {
    pub const ERASE_EVENT: i32 = 0;
    pub const IMBUE_EVENT: i32 = 1;
    pub const COPYFMT_EVENT: i32 = 2;
}

/// Exact x64 ABI sizes (verified by `spec-vcrt-2` sheets and visible tests).
pub mod sizes {
    pub const IOS_BASE: usize = 72;
    pub const BASIC_IOS: usize = 96;
    pub const BASIC_STREAMBUF: usize = 104;
    pub const BASIC_OSTREAM: usize = 112;
    pub const BASIC_ISTREAM: usize = 120;
    pub const BASIC_IOSTREAM: usize = 128;
    pub const LOCALE: usize = 16;
    pub const LOCALE_FACET: usize = 16;
    pub const LOCALE_ID: usize = 8;
    pub const LOCIMP: usize = 56;
    pub const CTYPE_CHAR: usize = 48;
    pub const NUMPUNCT_CHAR: usize = 48;
    pub const NUM_PUT: usize = 16;
    pub const NUM_GET: usize = 16;
    pub const LOCINFO: usize = 104;
    pub const FPOS: usize = 24;
    pub const STD_STRING: usize = 32;
    pub const CTYPEVEC: usize = 32;
    pub const CVTVEC: usize = 44;
    pub const COLLVEC: usize = 16;
    pub const ERROR_CATEGORY: usize = 16;
    pub const ERROR_CODE: usize = 16;
    pub const OSTREAMBUF_ITERATOR: usize = 16;
    pub const ISTREAMBUF_ITERATOR: usize = 16;
}

/// `std::io_errc::stream`.
pub const IO_ERRC_STREAM: i32 = 1;

/// Choose the exact NUL-terminated `what()` text for `std::ios_base::failure` from the
/// triggered state bits (`state & except`). Priority: `badbit > failbit > eofbit`.
pub fn failure_what(triggered: i32) -> &'static str {
    if triggered & iostate::BADBIT != 0 {
        "ios_base::badbit set: iostream stream error\0"
    } else if triggered & iostate::FAILBIT != 0 {
        "ios_base::failbit set: iostream stream error\0"
    } else {
        "ios_base::eofbit set: iostream stream error\0"
    }
}

/// C-locale `_Locinfo` strings (`??0_Locinfo@std@@QEAA@PEBD@Z.yaml`).
pub mod locinfo {
    pub const C_NAME: &str = "C\0";
    pub const UNKNOWN_NAME: &str = "*\0";
    pub const FALSE_STR: &str = "false\0";
    pub const TRUE_STR: &str = "true\0";
    pub const DAYS: &str = ":Sun:Sunday:Mon:Monday:Tue:Tuesday:Wed:Wednesday:Thu:Thursday:Fri:Friday:Sat:Saturday\0";
    pub const MONTHS: &str = ":Jan:January:Feb:February:Mar:March:Apr:April:May:May:Jun:June:Jul:July:Aug:August:Sep:September:Oct:October:Nov:November:Dec:December\0";
    pub const DATEORDER_MDY: i32 = 2;
    pub const BAD_LOCALE_NAME: &str = "bad locale name\0";

    /// Returns whether a locale name is accepted as the C locale.
    pub fn is_c_locale_name(name: &[u8]) -> bool {
        name.is_empty() || name == b"C" || name == b"POSIX" || name == b"*"
    }
}

/// Initial exported facet ids (`?classic@locale@std@@SAAEBV12@XZ.yaml`).
pub mod facet_ids {
    pub const CTYPE_CHAR: usize = 1;
    pub const CTYPE_USHORT: usize = 2;
    pub const CTYPE_WCHAR: usize = 3;
    pub const CODECVT_CHAR: usize = 4;
    pub const INITIAL_ID_CNT: i32 = 4;
}

/// `locale::category` constants (C++ standard & MSVC `<xlocale>`).
pub const LOCALE_CAT_ALL: i32 = 0x3F;
pub const LOCALE_CAT_CTYPE: i32 = 0x02;
pub const LOCALE_CAT_NUMERIC: i32 = 0x08;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_priority() {
        assert_eq!(
            failure_what(iostate::BADBIT | iostate::FAILBIT | iostate::EOFBIT),
            "ios_base::badbit set: iostream stream error\0"
        );
        assert_eq!(failure_what(iostate::FAILBIT | iostate::EOFBIT), "ios_base::failbit set: iostream stream error\0");
        assert_eq!(failure_what(iostate::EOFBIT), "ios_base::eofbit set: iostream stream error\0");
    }

    #[test]
    fn constants_match_specs() {
        assert_eq!(fmtflags::DEFAULT, 0x201);
        assert_eq!(fmtflags::ADJUSTFIELD, 0x1C0);
        assert_eq!(fmtflags::BASEFIELD, 0xE00);
        assert_eq!(fmtflags::FLOATFIELD, 0x3000);
        assert_eq!(iostate::MASK, 0x17);
        assert_eq!(locinfo::DATEORDER_MDY, 2);
        assert!(locinfo::is_c_locale_name(b"C"));
        assert!(locinfo::is_c_locale_name(b""));
        assert!(!locinfo::is_c_locale_name(b"no-such-locale-name"));
    }
}
