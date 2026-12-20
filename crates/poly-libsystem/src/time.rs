//! Darwin `<time.h>` broken-down time (`Tm`), UTC conversion (`gmtime_r`,
//! `timegm`) using Howard Hinnant's civil-date algorithms, `difftime`,
//! `strftime`, and basic `strptime`.

const UTC_ZONE: &[u8] = b"UTC\0";

const WD_ABBR: [&[u8]; 7] = [b"Sun", b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat"];
const WD_FULL: [&[u8]; 7] = [b"Sunday", b"Monday", b"Tuesday", b"Wednesday", b"Thursday", b"Friday", b"Saturday"];
const MON_ABBR: [&[u8]; 12] =
    [b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov", b"Dec"];
const MON_FULL: [&[u8]; 12] = [
    b"January",
    b"February",
    b"March",
    b"April",
    b"May",
    b"June",
    b"July",
    b"August",
    b"September",
    b"October",
    b"November",
    b"December",
];

/// Darwin `struct tm` from `<time.h>`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Tm {
    pub tm_sec: i32,
    pub tm_min: i32,
    pub tm_hour: i32,
    pub tm_mday: i32,
    pub tm_mon: i32,
    pub tm_year: i32,
    pub tm_wday: i32,
    pub tm_yday: i32,
    pub tm_isdst: i32,
    pub tm_gmtoff: isize,
    pub tm_zone: *const u8,
}

impl Default for Tm {
    fn default() -> Self {
        Self::new()
    }
}

impl Tm {
    /// Returns a zeroed `Tm` with `tm_zone` set to `"UTC"`.
    pub const fn new() -> Self {
        Self {
            tm_sec: 0,
            tm_min: 0,
            tm_hour: 0,
            tm_mday: 1,
            tm_mon: 0,
            tm_year: 70,
            tm_wday: 4,
            tm_yday: 0,
            tm_isdst: 0,
            tm_gmtoff: 0,
            tm_zone: UTC_ZONE.as_ptr(),
        }
    }
}

/// Howard Hinnant's `civil_from_days`: converts days since 1970-01-01 to
/// `(year, month 1..=12, day 1..=31)`.
const fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// Howard Hinnant's `days_from_civil`: converts `(year, month 1..=12, day 1..=31)`
/// to days since 1970-01-01.
const fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64; // [0, 399]
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe as i64 - 719_468
}

/// `gmtime_r`: converts Unix timestamp `timep` (seconds since 1970-01-01 UTC)
/// into `result`.
pub fn gmtime_r<'a>(timep: &i64, result: &'a mut Tm) -> &'a mut Tm {
    *result = gmtime_utc(*timep);
    result
}

/// Converts Unix seconds since epoch to a UTC [`Tm`].
pub fn gmtime_utc(secs: i64) -> Tm {
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let hour = (sod / 3600) as i32;
    let min = ((sod % 3600) / 60) as i32;
    let sec = (sod % 60) as i32;

    let (year, month, day) = civil_from_days(days);
    // 1970-01-01 was a Thursday (4).
    let wday = (days + 4).rem_euclid(7) as i32;
    let yday = (days - days_from_civil(year, 1, 1)) as i32;

    Tm {
        tm_sec: sec,
        tm_min: min,
        tm_hour: hour,
        tm_mday: day as i32,
        tm_mon: month as i32 - 1,
        tm_year: (year - 1900) as i32,
        tm_wday: wday,
        tm_yday: yday,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: UTC_ZONE.as_ptr(),
    }
}

/// `timegm`: converts a UTC broken-down time to Unix seconds since epoch and
/// normalizes all fields of `tm`.
pub fn timegm(tm: &mut Tm) -> i64 {
    let mut year = i64::from(tm.tm_year) + 1900;
    let mon = i64::from(tm.tm_mon);
    year += mon.div_euclid(12);
    let month = (mon.rem_euclid(12) + 1) as u32;

    let day_offset = i64::from(tm.tm_mday) - 1;
    let days = days_from_civil(year, month, 1) + day_offset;
    let secs = days * 86_400 + i64::from(tm.tm_hour) * 3600 + i64::from(tm.tm_min) * 60 + i64::from(tm.tm_sec);
    *tm = gmtime_utc(secs);
    secs
}

/// `difftime`: returns `time1 - time0` in seconds as `f64`.
pub fn difftime(time1: i64, time0: i64) -> f64 {
    (i128::from(time1) - i128::from(time0)) as f64
}

struct Writer<'a> {
    buf: &'a mut [u8],
    pos: usize,
    overflow: bool,
}

impl<'a> Writer<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, pos: 0, overflow: false }
    }

    fn push(&mut self, b: u8) {
        if self.overflow || self.pos + 1 >= self.buf.len() {
            self.overflow = true;
            return;
        }
        self.buf[self.pos] = b;
        self.pos += 1;
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.push(b);
            if self.overflow {
                return;
            }
        }
    }

    fn push_num(&mut self, val: i64, width: usize, pad: u8) {
        let mut tmp = [0u8; 24];
        let mut len = 0usize;
        let neg = val < 0;
        let mut n = val.unsigned_abs();
        if n == 0 {
            tmp[len] = b'0';
            len += 1;
        } else {
            while n > 0 {
                tmp[len] = b'0' + (n % 10) as u8;
                n /= 10;
                len += 1;
            }
        }
        if neg {
            self.push(b'-');
            let target = width.saturating_sub(1);
            for _ in len..target {
                self.push(pad);
            }
        } else {
            for _ in len..width {
                self.push(pad);
            }
        }
        while len > 0 {
            len -= 1;
            self.push(tmp[len]);
        }
    }
}

/// `strftime`: formats `tm` according to `format` into `buf` (NUL-terminated).
///
/// Returns the number of bytes written excluding the trailing NUL, or `0` if
/// the buffer is too small.
pub fn strftime(buf: &mut [u8], format: &[u8], tm: &Tm) -> usize {
    if buf.is_empty() {
        return 0;
    }
    let mut w = Writer::new(buf);
    format_into(&mut w, format, tm);
    if w.overflow {
        return 0;
    }
    let pos = w.pos;
    w.buf[pos] = 0;
    pos
}

fn format_into(w: &mut Writer<'_>, format: &[u8], tm: &Tm) {
    let mut i = 0;
    while i < format.len() && !w.overflow {
        let b = format[i];
        if b != b'%' {
            w.push(b);
            i += 1;
            continue;
        }
        i += 1;
        if i >= format.len() {
            w.push(b'%');
            break;
        }
        // Skip optional POSIX modifiers.
        if matches!(format[i], b'E' | b'O') && i + 1 < format.len() {
            i += 1;
        }
        let spec = format[i];
        i += 1;
        match spec {
            b'%' => w.push(b'%'),
            b'n' => w.push(b'\n'),
            b't' => w.push(b'\t'),
            b'Y' => w.push_num(i64::from(tm.tm_year) + 1900, 4, b'0'),
            b'y' => w.push_num((i64::from(tm.tm_year) + 1900).rem_euclid(100), 2, b'0'),
            b'm' => w.push_num(i64::from(tm.tm_mon) + 1, 2, b'0'),
            b'd' => w.push_num(i64::from(tm.tm_mday), 2, b'0'),
            b'e' => w.push_num(i64::from(tm.tm_mday), 2, b' '),
            b'H' => w.push_num(i64::from(tm.tm_hour), 2, b'0'),
            b'I' => {
                let h = tm.tm_hour.rem_euclid(12);
                w.push_num(i64::from(if h == 0 { 12 } else { h }), 2, b'0');
            }
            b'M' => w.push_num(i64::from(tm.tm_min), 2, b'0'),
            b'S' => w.push_num(i64::from(tm.tm_sec), 2, b'0'),
            b'p' => {
                if tm.tm_hour < 12 {
                    w.push_bytes(b"AM");
                } else {
                    w.push_bytes(b"PM");
                }
            }
            b'a' => {
                let wd = tm.tm_wday.rem_euclid(7) as usize;
                w.push_bytes(WD_ABBR[wd]);
            }
            b'A' => {
                let wd = tm.tm_wday.rem_euclid(7) as usize;
                w.push_bytes(WD_FULL[wd]);
            }
            b'b' | b'h' => {
                let m = tm.tm_mon.rem_euclid(12) as usize;
                w.push_bytes(MON_ABBR[m]);
            }
            b'B' => {
                let m = tm.tm_mon.rem_euclid(12) as usize;
                w.push_bytes(MON_FULL[m]);
            }
            b'j' => w.push_num(i64::from(tm.tm_yday) + 1, 3, b'0'),
            b'u' => {
                let u = if tm.tm_wday == 0 { 7 } else { tm.tm_wday };
                w.push_num(i64::from(u), 1, b'0');
            }
            b'w' => w.push_num(i64::from(tm.tm_wday.rem_euclid(7)), 1, b'0'),
            b'Z' => {
                if !tm.tm_zone.is_null() {
                    let mut k = 0;
                    // SAFETY: `tm.tm_zone` follows the C contract of a NUL-terminated string.
                    while unsafe { *tm.tm_zone.add(k) } != 0 {
                        // SAFETY: checked non-NUL immediately above.
                        w.push(unsafe { *tm.tm_zone.add(k) });
                        k += 1;
                    }
                }
            }
            b'z' => {
                let off = tm.tm_gmtoff as i64;
                if off < 0 {
                    w.push(b'-');
                } else {
                    w.push(b'+');
                }
                let abs = off.unsigned_abs() as i64;
                w.push_num(abs / 3600, 2, b'0');
                w.push_num((abs % 3600) / 60, 2, b'0');
            }
            b'F' => format_into(w, b"%Y-%m-%d", tm),
            b'T' => format_into(w, b"%H:%M:%S", tm),
            b'R' => format_into(w, b"%H:%M", tm),
            b'x' => format_into(w, b"%m/%d/%y", tm),
            b'X' => format_into(w, b"%H:%M:%S", tm),
            b'c' => format_into(w, b"%a %b %e %H:%M:%S %Y", tm),
            other => {
                w.push(b'%');
                w.push(other);
            }
        }
    }
}

fn parse_uint(input: &[u8], pos: &mut usize, max_digits: usize) -> Option<i32> {
    let start = *pos;
    let mut val = 0i32;
    let mut count = 0usize;
    while *pos < input.len() && count < max_digits && input[*pos].is_ascii_digit() {
        val = val * 10 + i32::from(input[*pos] - b'0');
        *pos += 1;
        count += 1;
    }
    if *pos == start { None } else { Some(val) }
}

fn match_name(input: &[u8], pos: &mut usize, table: &[&[u8]]) -> Option<usize> {
    for (idx, name) in table.iter().enumerate() {
        if input.len() - *pos >= name.len() && input[*pos..*pos + name.len()].eq_ignore_ascii_case(name) {
            *pos += name.len();
            return Some(idx);
        }
    }
    None
}

/// Basic `strptime`: parses `input` according to `format` into `tm`.
///
/// Returns `Some(bytes_consumed)` on match, or `None` on mismatch.
pub fn strptime(input: &[u8], format: &[u8], tm: &mut Tm) -> Option<usize> {
    let mut fi = 0;
    let mut ii = 0;
    let mut hour12 = false;
    let mut pm = false;

    while fi < format.len() {
        let fb = format[fi];
        if fb.is_ascii_whitespace() {
            while fi < format.len() && format[fi].is_ascii_whitespace() {
                fi += 1;
            }
            while ii < input.len() && input[ii].is_ascii_whitespace() {
                ii += 1;
            }
            continue;
        }
        if fb != b'%' {
            if ii >= input.len() || input[ii] != fb {
                return None;
            }
            fi += 1;
            ii += 1;
            continue;
        }
        fi += 1;
        if fi >= format.len() {
            return None;
        }
        let spec = format[fi];
        fi += 1;
        match spec {
            b'%' => {
                if ii >= input.len() || input[ii] != b'%' {
                    return None;
                }
                ii += 1;
            }
            b'n' | b't' => {
                while ii < input.len() && input[ii].is_ascii_whitespace() {
                    ii += 1;
                }
            }
            b'Y' => {
                let y = parse_uint(input, &mut ii, 4)?;
                tm.tm_year = y - 1900;
            }
            b'y' => {
                let y = parse_uint(input, &mut ii, 2)?;
                tm.tm_year = if y >= 69 { y } else { y + 100 };
            }
            b'm' => {
                let m = parse_uint(input, &mut ii, 2)?;
                if !(1..=12).contains(&m) {
                    return None;
                }
                tm.tm_mon = m - 1;
            }
            b'd' | b'e' => {
                while ii < input.len() && input[ii] == b' ' {
                    ii += 1;
                }
                let d = parse_uint(input, &mut ii, 2)?;
                if !(1..=31).contains(&d) {
                    return None;
                }
                tm.tm_mday = d;
            }
            b'H' => {
                let h = parse_uint(input, &mut ii, 2)?;
                if !(0..=23).contains(&h) {
                    return None;
                }
                tm.tm_hour = h;
                hour12 = false;
            }
            b'I' => {
                let h = parse_uint(input, &mut ii, 2)?;
                if !(1..=12).contains(&h) {
                    return None;
                }
                tm.tm_hour = h % 12;
                hour12 = true;
            }
            b'M' => {
                let m = parse_uint(input, &mut ii, 2)?;
                if !(0..=59).contains(&m) {
                    return None;
                }
                tm.tm_min = m;
            }
            b'S' => {
                let s = parse_uint(input, &mut ii, 2)?;
                if !(0..=60).contains(&s) {
                    return None;
                }
                tm.tm_sec = s;
            }
            b'p' => {
                if match_name(input, &mut ii, &[b"AM"]).is_some() {
                    pm = false;
                } else if match_name(input, &mut ii, &[b"PM"]).is_some() {
                    pm = true;
                } else {
                    return None;
                }
            }
            b'a' => {
                tm.tm_wday = match_name(input, &mut ii, &WD_ABBR)? as i32;
            }
            b'A' => {
                tm.tm_wday = match_name(input, &mut ii, &WD_FULL)? as i32;
            }
            b'b' | b'h' => {
                tm.tm_mon = match_name(input, &mut ii, &MON_ABBR)? as i32;
            }
            b'B' => {
                tm.tm_mon = match_name(input, &mut ii, &MON_FULL)? as i32;
            }
            b'j' => {
                let j = parse_uint(input, &mut ii, 3)?;
                if !(1..=366).contains(&j) {
                    return None;
                }
                tm.tm_yday = j - 1;
            }
            b'u' => {
                let u = parse_uint(input, &mut ii, 1)?;
                if !(1..=7).contains(&u) {
                    return None;
                }
                tm.tm_wday = if u == 7 { 0 } else { u };
            }
            b'w' => {
                let w = parse_uint(input, &mut ii, 1)?;
                if !(0..=6).contains(&w) {
                    return None;
                }
                tm.tm_wday = w;
            }
            b'F' => {
                let used = strptime(&input[ii..], b"%Y-%m-%d", tm)?;
                ii += used;
            }
            b'T' => {
                let used = strptime(&input[ii..], b"%H:%M:%S", tm)?;
                ii += used;
            }
            b'R' => {
                let used = strptime(&input[ii..], b"%H:%M", tm)?;
                ii += used;
            }
            _ => return None,
        }
    }

    if hour12 && pm {
        tm.tm_hour = (tm.tm_hour % 12) + 12;
    }
    Some(ii)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tm_darwin_layout() {
        assert_eq!(core::mem::offset_of!(Tm, tm_gmtoff), 40);
        assert_eq!(core::mem::offset_of!(Tm, tm_zone), 48);
        assert_eq!(core::mem::size_of::<Tm>(), 56);
    }

    #[test]
    fn epoch_and_roundtrip() {
        let mut tm = Tm::new();
        gmtime_r(&0, &mut tm);
        assert_eq!(tm.tm_year, 70);
        assert_eq!(tm.tm_mon, 0);
        assert_eq!(tm.tm_mday, 1);
        assert_eq!(tm.tm_wday, 4);
        assert_eq!(tm.tm_yday, 0);
        assert_eq!(timegm(&mut tm), 0);

        let samples = [-86_400i64, -1, 1_700_000_000, 1_709_164_800, 2_000_000_000];
        for s in samples {
            let mut t = gmtime_utc(s);
            assert_eq!(timegm(&mut t), s);
        }
    }

    #[test]
    fn difftime_works() {
        assert_eq!(difftime(100, 40), 60.0);
        assert_eq!(difftime(40, 100), -60.0);
    }

    #[test]
    fn strftime_formats() {
        let tm = gmtime_utc(1_700_000_000); // 2023-11-14 22:13:20 UTC (Tue)
        let mut buf = [0u8; 128];
        let n = strftime(&mut buf, b"%Y-%m-%d %H:%M:%S %a %b %Z %z", &tm);
        assert_eq!(&buf[..n], b"2023-11-14 22:13:20 Tue Nov UTC +0000");

        let n = strftime(&mut buf, b"%F %T %R %I:%M %p %j %u %w %%", &tm);
        assert_eq!(&buf[..n], b"2023-11-14 22:13:20 22:13 10:13 PM 318 2 2 %");

        let mut tiny = [0u8; 4];
        assert_eq!(strftime(&mut tiny, b"%Y-%m-%d", &tm), 0);
    }

    #[test]
    fn strptime_parses_common_specs() {
        let mut tm = Tm::new();
        let used = strptime(b"2023-11-14 10:13:20 PM", b"%F %I:%M:%S %p", &mut tm);
        assert_eq!(used, Some(22));
        assert_eq!(tm.tm_year, 123);
        assert_eq!(tm.tm_mon, 10);
        assert_eq!(tm.tm_mday, 14);
        assert_eq!(tm.tm_hour, 22);
        assert_eq!(tm.tm_min, 13);
        assert_eq!(tm.tm_sec, 20);

        assert_eq!(strptime(b"bad", b"%Y", &mut tm), None);
    }
}
