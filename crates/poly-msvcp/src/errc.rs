//! The C threading error codes, generic error category texts (`_Syserror_map`), Windows error
//! mapping (`_Winerror_map`), `_Winerror_message` CRLF trimming, `_Throw_C_error`, and the
//! standard `std::error_category` identity words (`_Throw_Cpp_error.yaml`,
//! `?_Syserror_map@std@@YAPEBDH@Z.yaml`, `?_Winerror_map@std@@YAHH@Z.yaml`,
//! `?_Winerror_message@std@@YAKKPEADK@Z.yaml`).

/// `std::error_category` identity words stored at offset `+8` (`_Addr`).
pub const IDENTITY_FUTURE: u64 = 1;
pub const IDENTITY_GENERIC: u64 = 3;
pub const IDENTITY_IOSTREAM: u64 = 5;
pub const IDENTITY_SYSTEM: u64 = 7;

/// The `std::errc` value (an `errno.h` number) of each `_Throw_Cpp_error` code
/// (`_DEVICE_OR_RESOURCE_BUSY` 0 .. `_RESOURCE_UNAVAILABLE_TRY_AGAIN` 6).
const CPP_ERRORS: [i32; 7] = [EBUSY, EINVAL, ESRCH, ENOMEM, EPERM, EDEADLK, EAGAIN];

// errno.h (Universal C runtime, Windows SDK).
const EPERM: i32 = 1;
const ESRCH: i32 = 3;
const EAGAIN: i32 = 11;
const ENOMEM: i32 = 12;
const EBUSY: i32 = 16;
const EINVAL: i32 = 22;
const EDEADLK: i32 = 36;

/// The `std::errc` value `_Throw_Cpp_error(code)` reports, or `None` for a code the sheet
/// does not list.
pub fn cpp_error_value(code: i32) -> Option<i32> {
    usize::try_from(code).ok().and_then(|i| CPP_ERRORS.get(i)).copied()
}

/// The `std::errc` value `_Throw_C_error(code)` reports (`?_Winerror_message@std@@YAKKPEADK@Z.yaml`):
/// 1 (`_Thrd_nomem`) -> 11, 2 (`_Thrd_timedout`) -> 11, 3 (`_Thrd_busy`) -> 16, 4 (`_Thrd_error`) -> 22.
pub fn c_error_value(code: i32) -> Option<i32> {
    match code {
        1 | 2 => Some(EAGAIN),
        3 => Some(EBUSY),
        4 => Some(EINVAL),
        _ => None,
    }
}

/// One text of the generic category: the `errno.h` value, the text, and the text twice as
/// `system_error::what()` has it (NUL-terminated, for the exception object).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    pub value: i32,
    pub text: &'static str,
    pub what: &'static str,
}

macro_rules! texts {
    ($($value:literal $text:literal),* $(,)?) => {
        &[$(Text { value: $value, text: concat!($text, "\0"), what: concat!($text, ": ", $text, "\0") }),*]
    };
}

/// The generic category's texts by `errno.h` value (NUL-terminated), matching
/// `?_Syserror_map@std@@YAPEBDH@Z.yaml` for all values `-2..=141`.
pub const TEXTS: &[Text] = texts![
    0 "success",
    1 "operation not permitted",
    2 "no such file or directory",
    3 "no such process",
    4 "interrupted",
    5 "io error",
    6 "no such device or address",
    7 "argument list too long",
    8 "executable format error",
    9 "bad file descriptor",
    10 "no child process",
    11 "resource unavailable try again",
    12 "not enough memory",
    13 "permission denied",
    14 "bad address",
    16 "device or resource busy",
    17 "file exists",
    18 "cross device link",
    19 "no such device",
    20 "not a directory",
    21 "is a directory",
    22 "invalid argument",
    23 "too many files open in system",
    24 "too many files open",
    25 "inappropriate io control operation",
    27 "file too large",
    28 "no space on device",
    29 "invalid seek",
    30 "read only file system",
    31 "too many links",
    32 "broken pipe",
    33 "argument out of domain",
    34 "result out of range",
    36 "resource deadlock would occur",
    38 "filename too long",
    39 "no lock available",
    40 "function not supported",
    41 "directory not empty",
    42 "illegal byte sequence",
    100 "address in use",
    101 "address not available",
    102 "address family not supported",
    103 "connection already in progress",
    104 "bad message",
    105 "operation canceled",
    106 "connection aborted",
    107 "connection refused",
    108 "connection reset",
    109 "destination address required",
    110 "host unreachable",
    111 "identifier removed",
    112 "operation in progress",
    113 "already connected",
    114 "too many symbolic link levels",
    115 "message size",
    116 "network down",
    117 "network reset",
    118 "network unreachable",
    119 "no buffer space",
    120 "no message available",
    121 "no link",
    122 "no message",
    123 "no protocol option",
    124 "no stream resources",
    125 "not a stream",
    126 "not connected",
    127 "state not recoverable",
    128 "not a socket",
    129 "not supported",
    130 "operation not supported",
    132 "value too large",
    133 "owner dead",
    134 "protocol error",
    135 "protocol not supported",
    136 "wrong protocol type",
    137 "stream timeout",
    138 "timed out",
    139 "text file busy",
    140 "operation would block",
];

/// The text for a value with no entry (NUL-terminated).
pub const UNKNOWN: &str = "unknown error\0";

/// The generic category's text of an `errno.h` value.
pub fn text(value: i32) -> Option<&'static Text> {
    TEXTS.binary_search_by_key(&value, |t| t.value).ok().map(|i| &TEXTS[i])
}

/// The generic category's message for `value` (NUL-terminated), falling back to `"unknown error\0"`.
pub fn syserror_text(value: i32) -> &'static str {
    text(value).map_or(UNKNOWN, |t| t.text)
}

/// The exact 84-entry Windows error -> `errno` table (`?_Winerror_map@std@@YAHH@Z.yaml`), sorted
/// by Windows error code.
pub const WINERROR_TABLE: &[(i32, i32)] = &[
    (1, 40),
    (2, 2),
    (3, 2),
    (4, 24),
    (5, 13),
    (6, 22),
    (8, 12),
    (12, 13),
    (14, 12),
    (15, 19),
    (16, 13),
    (17, 18),
    (19, 13),
    (20, 19),
    (21, 11),
    (25, 5),
    (29, 5),
    (30, 5),
    (32, 13),
    (33, 39),
    (39, 28),
    (50, 129),
    (53, 2),
    (55, 19),
    (67, 2),
    (80, 17),
    (82, 13),
    (87, 22),
    (109, 32),
    (110, 5),
    (111, 38),
    (112, 28),
    (121, 138),
    (123, 2),
    (131, 22),
    (142, 16),
    (145, 41),
    (170, 16),
    (183, 17),
    (206, 38),
    (212, 39),
    (258, 138),
    (267, 22),
    (995, 105),
    (998, 13),
    (1011, 5),
    (1012, 5),
    (1013, 5),
    (1237, 11),
    (1460, 138),
    (2401, 16),
    (2404, 16),
    (4393, 22),
    (10004, 4),
    (10009, 9),
    (10013, 13),
    (10014, 14),
    (10022, 22),
    (10024, 24),
    (10035, 140),
    (10036, 112),
    (10037, 103),
    (10038, 128),
    (10039, 109),
    (10040, 115),
    (10041, 136),
    (10042, 123),
    (10043, 135),
    (10045, 130),
    (10047, 102),
    (10048, 100),
    (10049, 101),
    (10050, 116),
    (10051, 118),
    (10052, 117),
    (10053, 106),
    (10054, 108),
    (10055, 119),
    (10056, 113),
    (10057, 126),
    (10060, 138),
    (10061, 107),
    (10063, 38),
    (10065, 110),
];

/// Map a Windows error code to its generic `errno` value, or `0` if unmapped.
pub fn winerror_map(code: i32) -> i32 {
    WINERROR_TABLE.binary_search_by_key(&code, |&(w, _)| w).map_or(0, |i| WINERROR_TABLE[i].1)
}

/// Strip trailing `\r\n` (or `\r`/`\n`) from a `FormatMessageA` result without modifying the
/// buffer bytes (`?_Winerror_message@std@@YAKKPEADK@Z.yaml`: leaves `0x0D` at `buf[ret]`).
pub fn trim_winerror_message(buf: &[u8]) -> usize {
    let mut len = buf.len();
    while len > 0 && matches!(buf[len - 1], b'\r' | b'\n') {
        len -= 1;
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sheets_seven_codes() {
        let want = [
            (0, 16, "device or resource busy: device or resource busy"),
            (1, 22, "invalid argument: invalid argument"),
            (2, 3, "no such process: no such process"),
            (3, 12, "not enough memory: not enough memory"),
            (4, 1, "operation not permitted: operation not permitted"),
            (5, 36, "resource deadlock would occur: resource deadlock would occur"),
            (6, 11, "resource unavailable try again: resource unavailable try again"),
        ];
        for (code, value, what) in want {
            assert_eq!(cpp_error_value(code), Some(value), "code {code}");
            let t = text(value).unwrap();
            assert_eq!(t.what.strip_suffix('\0'), Some(what));
        }
        assert_eq!(cpp_error_value(7), None);
        assert_eq!(cpp_error_value(-1), None);
    }

    #[test]
    fn c_error_codes() {
        assert_eq!(c_error_value(1), Some(11));
        assert_eq!(c_error_value(2), Some(11));
        assert_eq!(c_error_value(3), Some(16));
        assert_eq!(c_error_value(4), Some(22));
        assert_eq!(c_error_value(0), None);
        assert_eq!(c_error_value(5), None);
    }

    #[test]
    fn texts_are_sorted_terminated_and_unique() {
        for (i, t) in TEXTS.iter().enumerate() {
            assert!(t.text.ends_with('\0') && t.what.ends_with('\0'));
            assert_eq!(t.text.matches('\0').count(), 1);
            if i > 0 {
                assert!(TEXTS[i - 1].value < t.value, "not sorted at {}", t.value);
            }
            assert!(!t.text.contains('_'));
        }
        assert_eq!(syserror_text(0), "success\0");
        assert_eq!(syserror_text(15), UNKNOWN);
        assert_eq!(syserror_text(100), "address in use\0");
        assert_eq!(syserror_text(131), UNKNOWN);
        assert_eq!(syserror_text(140), "operation would block\0");
        assert_eq!(syserror_text(141), UNKNOWN);
        assert_eq!(syserror_text(-1), UNKNOWN);
    }

    #[test]
    fn winerror_table_exact_84() {
        assert_eq!(WINERROR_TABLE.len(), 84);
        for w in WINERROR_TABLE.windows(2) {
            assert!(w[0].0 < w[1].0, "WINERROR_TABLE not strictly sorted at {:?}", w);
        }
        let count = (-5..=69_999).filter(|&c| winerror_map(c) != 0).count();
        assert_eq!(count, 84);
        assert_eq!(winerror_map(0), 0);
        assert_eq!(winerror_map(5), 13);
        assert_eq!(winerror_map(1314), 0);
        assert_eq!(winerror_map(10061), 107);
        assert_eq!(winerror_map(i32::MAX), 0);
    }

    #[test]
    fn winerror_message_trimming() {
        let msg = b"Access is denied.\r\n";
        let n = trim_winerror_message(msg);
        assert_eq!(n, 17);
        assert_eq!(&msg[..n], b"Access is denied.");
        assert_eq!(msg[n], 0x0D);
        assert_eq!(trim_winerror_message(b""), 0);
        assert_eq!(trim_winerror_message(b"ok"), 2);
    }
}
