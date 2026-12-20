//! The logic of our `shell32.dll` (ADR 0155): `CommandLineToArgvW` and the folder table of
//! `SHGetFolderPathW`, the two shell functions Chrome's processes call before anything else
//! (its crash handler reads its arguments with the first and finds the user's local
//! application data with the second).
//!
//! Sources: Learn, "CommandLineToArgvW function (shellapi.h)" (the backslash and quotation
//! mark rules, the empty command line, the single block freed with `LocalFree`); Learn,
//! "Parsing C++ command-line arguments" (the program name is taken as it stands); Learn,
//! "SHGetFolderPathW function (shlobj_core.h)" and "CSIDL" (the folder ids and their typical
//! paths); the constants are `shlobj_core.h`'s and `winerror.h`'s.

use alloc::vec::Vec;

const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;

fn is_space(c: u16) -> bool {
    c == u16::from(b' ') || c == u16::from(b'\t')
}

/// Split a command line into its arguments the way `CommandLineToArgvW` does (the sheet
/// `shell32.dll/CommandLineToArgvW.yaml`; Learn documents the backslash rules).
///
/// * The first argument is the program name. If it starts with a quotation mark it ends at the
///   next one (no escapes; an unterminated mark takes the rest) and the next argument starts
///   right behind that mark, white space or not; otherwise it ends at the first space or tab
///   and quotation marks and backslashes in it are plain characters. A command line that
///   starts with white space so has an empty program name.
/// * The other arguments are separated by runs of spaces and tabs. A quotation mark starts or
///   ends a quoted part, in which white space belongs to the argument, and is itself dropped;
///   in a quoted part two marks in a row give one literal mark and end the quoted part.
/// * 2n backslashes followed by a quotation mark give n backslashes and the mark acts as
///   above; 2n+1 backslashes followed by a quotation mark give n backslashes and a literal
///   mark; backslashes not followed by a quotation mark stand for themselves.
///
/// `cmd` has no terminating NUL. An empty command line gives no arguments here; the caller
/// then returns the executable's path, as Learn says.
pub fn command_line_to_argv(cmd: &[u16]) -> Vec<Vec<u16>> {
    let mut args = Vec::new();
    if cmd.is_empty() {
        return args;
    }
    // The program name.
    let mut i = 0;
    let mut name = Vec::new();
    if cmd[0] == QUOTE {
        i = 1;
        while i < cmd.len() && cmd[i] != QUOTE {
            name.push(cmd[i]);
            i += 1;
        }
        // Skip the closing mark (if any): the next argument starts behind it.
        i += 1;
    } else {
        while i < cmd.len() && !is_space(cmd[i]) {
            name.push(cmd[i]);
            i += 1;
        }
    }
    args.push(name);
    // The arguments.
    loop {
        while i < cmd.len() && is_space(cmd[i]) {
            i += 1;
        }
        if i >= cmd.len() {
            break;
        }
        let mut arg = Vec::new();
        let mut quoted = false;
        while i < cmd.len() {
            let c = cmd[i];
            if c == BACKSLASH {
                let start = i;
                while i < cmd.len() && cmd[i] == BACKSLASH {
                    i += 1;
                }
                let n = i - start;
                if i < cmd.len() && cmd[i] == QUOTE {
                    arg.extend(core::iter::repeat_n(BACKSLASH, n / 2));
                    if n % 2 == 1 {
                        arg.push(QUOTE);
                        i += 1;
                    }
                    // An even run: the mark is handled as a mark in the next round.
                } else {
                    arg.extend(core::iter::repeat_n(BACKSLASH, n));
                }
            } else if c == QUOTE {
                if quoted && cmd.get(i + 1) == Some(&QUOTE) {
                    arg.push(QUOTE);
                    quoted = false;
                    i += 2;
                } else {
                    quoted = !quoted;
                    i += 1;
                }
            } else if is_space(c) && !quoted {
                break;
            } else {
                arg.push(c);
                i += 1;
            }
        }
        args.push(arg);
    }
    args
}

/// The size in bytes of the block `CommandLineToArgvW` returns for these arguments: the
/// pointers (`pointer` bytes each: 8 in a 64-bit process, 4 in a 32-bit one; one per argument
/// and a null one after them), then the NUL-terminated strings.
pub fn argv_block_size(args: &[Vec<u16>], pointer: usize) -> usize {
    (args.len() + 1) * pointer + args.iter().map(|a| (a.len() + 1) * 2).sum::<usize>()
}

/// Fill the block (of [`argv_block_size`] bytes, at address `base` in the caller's memory):
/// "a contiguous block of memory for pointers to the argument strings, and for the argument
/// strings themselves" (Learn), so one `LocalFree` releases everything.
pub fn write_argv_block(args: &[Vec<u16>], base: u64, pointer: usize, block: &mut [u8]) {
    let mut at = (args.len() + 1) * pointer;
    for (n, a) in args.iter().enumerate() {
        let address = (base + at as u64).to_le_bytes();
        block[n * pointer..(n + 1) * pointer].copy_from_slice(&address[..pointer]);
        for c in a.iter().chain(core::iter::once(&0)) {
            block[at..at + 2].copy_from_slice(&c.to_le_bytes());
            at += 2;
        }
    }
    block[args.len() * pointer..(args.len() + 1) * pointer].fill(0);
}

/// `CSIDL_FLAG_MASK` (`shlobj_core.h`): the bits of `nFolder` that are flags.
pub const CSIDL_FLAG_MASK: u32 = 0xFF00;
/// `CSIDL_FLAG_CREATE` (`shlobj_core.h`): create the folder if it does not exist.
pub const CSIDL_FLAG_CREATE: u32 = 0x8000;
/// Standard `CSIDL_*` folder identifiers (`shlobj_core.h`).
pub const CSIDL_DESKTOP: u32 = 0x0000;
pub const CSIDL_INTERNET: u32 = 0x0001;
pub const CSIDL_PROGRAMS: u32 = 0x0002;
pub const CSIDL_CONTROLS: u32 = 0x0003;
pub const CSIDL_PRINTERS: u32 = 0x0004;
pub const CSIDL_PERSONAL: u32 = 0x0005;
pub const CSIDL_MYDOCUMENTS: u32 = CSIDL_PERSONAL;
pub const CSIDL_FAVORITES: u32 = 0x0006;
pub const CSIDL_STARTUP: u32 = 0x0007;
pub const CSIDL_RECENT: u32 = 0x0008;
pub const CSIDL_SENDTO: u32 = 0x0009;
pub const CSIDL_BITBUCKET: u32 = 0x000A;
pub const CSIDL_STARTMENU: u32 = 0x000B;
pub const CSIDL_MYMUSIC: u32 = 0x000D;
pub const CSIDL_MYVIDEO: u32 = 0x000E;
pub const CSIDL_DESKTOPDIRECTORY: u32 = 0x0010;
pub const CSIDL_NETHOOD: u32 = 0x0013;
pub const CSIDL_FONTS: u32 = 0x0014;
pub const CSIDL_TEMPLATES: u32 = 0x0015;
pub const CSIDL_COMMON_STARTMENU: u32 = 0x0016;
pub const CSIDL_COMMON_PROGRAMS: u32 = 0x0017;
pub const CSIDL_COMMON_STARTUP: u32 = 0x0018;
pub const CSIDL_COMMON_DESKTOPDIRECTORY: u32 = 0x0019;
pub const CSIDL_APPDATA: u32 = 0x001A;
pub const CSIDL_PRINTHOOD: u32 = 0x001B;
pub const CSIDL_LOCAL_APPDATA: u32 = 0x001C;
pub const CSIDL_COMMON_FAVORITES: u32 = 0x001F;
pub const CSIDL_INTERNET_CACHE: u32 = 0x0020;
pub const CSIDL_COOKIES: u32 = 0x0021;
pub const CSIDL_HISTORY: u32 = 0x0022;
pub const CSIDL_COMMON_APPDATA: u32 = 0x0023;
pub const CSIDL_WINDOWS: u32 = 0x0024;
pub const CSIDL_SYSTEM: u32 = 0x0025;
pub const CSIDL_PROGRAM_FILES: u32 = 0x0026;
pub const CSIDL_MYPICTURES: u32 = 0x0027;
pub const CSIDL_PROFILE: u32 = 0x0028;
pub const CSIDL_SYSTEMX86: u32 = 0x0029;
pub const CSIDL_PROGRAM_FILESX86: u32 = 0x002A;
pub const CSIDL_PROGRAM_FILES_COMMON: u32 = 0x002B;
pub const CSIDL_PROGRAM_FILES_COMMONX86: u32 = 0x002C;
pub const CSIDL_COMMON_TEMPLATES: u32 = 0x002D;
pub const CSIDL_COMMON_DOCUMENTS: u32 = 0x002E;
pub const CSIDL_COMMON_ADMINTOOLS: u32 = 0x002F;
pub const CSIDL_ADMINTOOLS: u32 = 0x0030;
pub const CSIDL_COMMON_MUSIC: u32 = 0x0035;
pub const CSIDL_COMMON_PICTURES: u32 = 0x0036;
pub const CSIDL_COMMON_VIDEO: u32 = 0x0037;
pub const CSIDL_RESOURCES: u32 = 0x0038;
pub const CSIDL_CDBURN_AREA: u32 = 0x003B;
/// The highest folder id `shlobj_core.h` defines (`CSIDL_COMPUTERSNEARME`).
pub const CSIDL_LAST: u32 = 0x003D;

/// `S_OK` (`winerror.h`).
pub const S_OK: u32 = 0;
/// `E_FAIL` (`winerror.h`).
pub const E_FAIL: u32 = 0x8000_4005;
/// `E_INVALIDARG` (`winerror.h`).
pub const E_INVALIDARG: u32 = 0x8007_0057;

/// Where a folder is: the environment variable that holds its path (the session manager
/// sets them from the user's profile, ADR 0073) and what follows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Folder {
    pub variable: &'static str,
    pub suffix: &'static str,
}

/// The folder of a `nFolder` value (flags allowed), as Learn's CSIDL page gives its typical
/// path: `Err(E_INVALIDARG)` for a value that is no CSIDL, `Err(E_FAIL)` for a virtual folder
/// or one Poly does not have.
pub fn folder(n_folder: u32) -> Result<Folder, u32> {
    let f = |variable, suffix| Ok(Folder { variable, suffix });
    match n_folder & !CSIDL_FLAG_MASK {
        CSIDL_DESKTOP | CSIDL_DESKTOPDIRECTORY => f("USERPROFILE", "\\Desktop"),
        CSIDL_PERSONAL => f("USERPROFILE", "\\Documents"),
        CSIDL_FAVORITES | CSIDL_COMMON_FAVORITES => f("USERPROFILE", "\\Favorites"),
        CSIDL_MYMUSIC => f("USERPROFILE", "\\Music"),
        CSIDL_MYPICTURES => f("USERPROFILE", "\\Pictures"),
        CSIDL_MYVIDEO => f("USERPROFILE", "\\Videos"),
        CSIDL_PROFILE => f("USERPROFILE", ""),
        CSIDL_APPDATA => f("APPDATA", ""),
        CSIDL_PROGRAMS => f("APPDATA", "\\Microsoft\\Windows\\Start Menu\\Programs"),
        CSIDL_STARTUP => f("APPDATA", "\\Microsoft\\Windows\\Start Menu\\Programs\\Startup"),
        CSIDL_STARTMENU => f("APPDATA", "\\Microsoft\\Windows\\Start Menu"),
        CSIDL_RECENT => f("APPDATA", "\\Microsoft\\Windows\\Recent"),
        CSIDL_SENDTO => f("APPDATA", "\\Microsoft\\Windows\\SendTo"),
        CSIDL_NETHOOD => f("APPDATA", "\\Microsoft\\Windows\\Network Shortcuts"),
        CSIDL_PRINTHOOD => f("APPDATA", "\\Microsoft\\Windows\\Printer Shortcuts"),
        CSIDL_TEMPLATES => f("APPDATA", "\\Microsoft\\Windows\\Templates"),
        CSIDL_ADMINTOOLS => f("APPDATA", "\\Microsoft\\Windows\\Start Menu\\Programs\\Administrative Tools"),
        CSIDL_LOCAL_APPDATA => f("LOCALAPPDATA", ""),
        CSIDL_INTERNET_CACHE => f("LOCALAPPDATA", "\\Microsoft\\Windows\\INetCache"),
        CSIDL_COOKIES => f("LOCALAPPDATA", "\\Microsoft\\Windows\\INetCookies"),
        CSIDL_HISTORY => f("LOCALAPPDATA", "\\Microsoft\\Windows\\History"),
        CSIDL_CDBURN_AREA => f("LOCALAPPDATA", "\\Microsoft\\Windows\\Burn\\Burn"),
        CSIDL_COMMON_APPDATA => f("ProgramData", ""),
        CSIDL_COMMON_STARTMENU => f("ProgramData", "\\Microsoft\\Windows\\Start Menu"),
        CSIDL_COMMON_PROGRAMS => f("ProgramData", "\\Microsoft\\Windows\\Start Menu\\Programs"),
        CSIDL_COMMON_STARTUP => f("ProgramData", "\\Microsoft\\Windows\\Start Menu\\Programs\\Startup"),
        CSIDL_COMMON_TEMPLATES => f("ProgramData", "\\Microsoft\\Windows\\Templates"),
        CSIDL_COMMON_ADMINTOOLS => f("ProgramData", "\\Microsoft\\Windows\\Start Menu\\Programs\\Administrative Tools"),
        CSIDL_COMMON_DESKTOPDIRECTORY => f("PUBLIC", "\\Desktop"),
        CSIDL_COMMON_DOCUMENTS => f("PUBLIC", "\\Documents"),
        CSIDL_COMMON_MUSIC => f("PUBLIC", "\\Music"),
        CSIDL_COMMON_PICTURES => f("PUBLIC", "\\Pictures"),
        CSIDL_COMMON_VIDEO => f("PUBLIC", "\\Videos"),
        CSIDL_WINDOWS => f("SystemRoot", ""),
        CSIDL_SYSTEM => f("SystemRoot", "\\System32"),
        CSIDL_SYSTEMX86 => f("SystemRoot", "\\SysWOW64"),
        CSIDL_FONTS => f("SystemRoot", "\\Fonts"),
        CSIDL_RESOURCES => f("SystemRoot", "\\resources"),
        CSIDL_PROGRAM_FILES => f("ProgramFiles", ""),
        CSIDL_PROGRAM_FILESX86 => f("ProgramFiles(x86)", ""),
        CSIDL_PROGRAM_FILES_COMMON => f("CommonProgramFiles", ""),
        CSIDL_PROGRAM_FILES_COMMONX86 => f("CommonProgramFiles(x86)", ""),
        CSIDL_INTERNET | CSIDL_CONTROLS | CSIDL_PRINTERS | CSIDL_BITBUCKET => Err(E_FAIL),
        n if n <= CSIDL_LAST => Err(E_FAIL),
        _ => Err(E_INVALIDARG),
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;

    fn split(s: &str) -> Vec<String> {
        let w: Vec<u16> = s.encode_utf16().collect();
        command_line_to_argv(&w).iter().map(|a| String::from_utf16(a).unwrap()).collect()
    }

    #[test]
    fn arguments_are_separated_by_spaces_and_tabs() {
        assert_eq!(split("a.exe b c"), ["a.exe", "b", "c"]);
        assert_eq!(split("a.exe \t b\t\tc  "), ["a.exe", "b", "c"]);
        assert_eq!(split("a.exe"), ["a.exe"]);
        assert!(split("").is_empty());
    }

    #[test]
    fn the_program_name_is_taken_as_it_stands() {
        assert_eq!(
            split("\"C:\\Program Files\\Chrome\\chrome.exe\" --x"),
            ["C:\\Program Files\\Chrome\\chrome.exe", "--x"]
        );
        // Backslashes before the closing mark are plain characters in the name.
        assert_eq!(split("\"C:\\dir\\\" b"), ["C:\\dir\\", "b"]);
        assert_eq!(split("C:\\a\\b.exe c"), ["C:\\a\\b.exe", "c"]);
    }

    #[test]
    fn quotation_marks_keep_white_space_in_an_argument() {
        assert_eq!(split("x \"a b\" c"), ["x", "a b", "c"]);
        assert_eq!(
            split("x \"--user-data-dir=C:\\my profile\" /prefetch:4"),
            ["x", "--user-data-dir=C:\\my profile", "/prefetch:4"]
        );
        assert_eq!(split("x d\"e f\"g h"), ["x", "de fg", "h"]);
        assert_eq!(split("x \"\" y"), ["x", "", "y"]);
    }

    /// Learn's three rules, with n = 1 and n = 2.
    #[test]
    fn backslashes_before_a_quotation_mark() {
        // 2n backslashes + mark: n backslashes, the mark starts or ends a quoted part.
        assert_eq!(split("x \"a b\\\\\" c"), ["x", "a b\\", "c"]);
        assert_eq!(split("x \\\\\\\\\"a b\""), ["x", "\\\\a b"]);
        // 2n+1 backslashes + mark: n backslashes and a literal mark.
        assert_eq!(split("x \\\"a\\\" b"), ["x", "\"a\"", "b"]);
        assert_eq!(split("x \"a\\\\\\\"b\" c"), ["x", "a\\\"b", "c"]);
        // Backslashes not followed by a mark stand for themselves.
        assert_eq!(split("x a\\\\\\b C:\\dir\\"), ["x", "a\\\\\\b", "C:\\dir\\"]);
    }

    /// The sheet's examples (`CommandLineToArgvW.yaml`), quotation marks and the program name.
    #[test]
    fn the_sheets_examples() {
        let cases: &[(&str, &[&str])] = &[
            (r#"p "a""b" c"#, &["p", r#"a"b c"#]),
            (r#"p """a" c"#, &["p", r#""a c"#]),
            (r#"p a"" b"#, &["p", "a", "b"]),
            (r#"p "" """#, &["p", "", ""]),
            (r#"p "abc def"#, &["p", "abc def"]),
            (r#"p "abc\"#, &["p", r"abc\"]),
            (r#"p a\\"b c" d"#, &["p", r"a\b c", "d"]),
            (r#"p a\\\"b c"#, &["p", r#"a\"b"#, "c"]),
            (r#"p "a\\\\" b"#, &["p", r"a\\", "b"]),
            (r#"p "C:\a b\" c"#, &["p", r#"C:\a b" c"#]),
            (r"p \\a \b", &["p", r"\\a", r"\b"]),
            (r#""a b"x y"#, &["a b", "x", "y"]),
            (r#""C:\a\" b" x"#, &[r"C:\a\", "b x"]),
            (r#"C:\a\"b c d"#, &[r#"C:\a\"b"#, "c", "d"]),
            (r#"C:\a"b c".exe x"#, &[r#"C:\a"b"#, "c.exe x"]),
            (r#""a b"#, &["a b"]),
            (r#""" x"#, &["", "x"]),
            (r#""""x y"#, &["", "x y"]),
            (" ", &[""]),
            ("   a b", &["", "a", "b"]),
            ("\t", &[""]),
            (r#"  "a b" c"#, &["", "a b", "c"]),
        ];
        for (line, want) in cases {
            assert_eq!(split(line), *want, "{line}");
        }
    }

    #[test]
    fn the_block_is_the_pointers_then_the_strings() {
        let args = command_line_to_argv(&"p.exe ab c".encode_utf16().collect::<Vec<u16>>());
        let size = argv_block_size(&args, 8);
        assert_eq!(size, 4 * 8 + (6 + 3 + 2) * 2);
        let mut block = std::vec![0xAAu8; size];
        write_argv_block(&args, 0x1000, 8, &mut block);
        let ptr = |n: usize| u64::from_le_bytes(block[n * 8..n * 8 + 8].try_into().unwrap());
        assert_eq!((ptr(0), ptr(1), ptr(2), ptr(3)), (0x1020, 0x102C, 0x1032, 0));
        let text = |at: u64| {
            let mut o = (at - 0x1000) as usize;
            let mut s = Vec::new();
            loop {
                let c = u16::from_le_bytes([block[o], block[o + 1]]);
                if c == 0 {
                    return String::from_utf16(&s).unwrap();
                }
                s.push(c);
                o += 2;
            }
        };
        assert_eq!((text(ptr(0)), text(ptr(1)), text(ptr(2))), ("p.exe".into(), "ab".into(), "c".into()));
        // No arguments: just the null pointer.
        assert_eq!(argv_block_size(&[], 8), 8);
    }

    /// A 32-bit process gets 4-byte pointers (ADR 0186).
    #[test]
    fn the_block_of_a_32_bit_process_has_4_byte_pointers() {
        let args = command_line_to_argv(&"p.exe ab c".encode_utf16().collect::<Vec<u16>>());
        let size = argv_block_size(&args, 4);
        assert_eq!(size, 4 * 4 + (6 + 3 + 2) * 2);
        let mut block = std::vec![0xAAu8; size];
        write_argv_block(&args, 0x1000, 4, &mut block);
        let ptr = |n: usize| u32::from_le_bytes(block[n * 4..n * 4 + 4].try_into().unwrap());
        assert_eq!((ptr(0), ptr(1), ptr(2), ptr(3)), (0x1010, 0x101C, 0x1022, 0));
        assert_eq!(argv_block_size(&[], 4), 4);
    }

    #[test]
    fn folders_come_from_the_profile_variables() {
        assert_eq!(folder(0x1C), Ok(Folder { variable: "LOCALAPPDATA", suffix: "" }));
        assert_eq!(folder(0x1A), Ok(Folder { variable: "APPDATA", suffix: "" }));
        assert_eq!(folder(0x28), Ok(Folder { variable: "USERPROFILE", suffix: "" }));
        assert_eq!(folder(0x25), Ok(Folder { variable: "SystemRoot", suffix: "\\System32" }));
        // The flags do not change the folder.
        assert_eq!(folder(0x1C | CSIDL_FLAG_CREATE), folder(0x1C));
        // Standard folders for Notepad++, 7-Zip GUI, Electron and Paint.NET.
        assert_eq!(folder(CSIDL_DESKTOP), Ok(Folder { variable: "USERPROFILE", suffix: "\\Desktop" }));
        assert_eq!(folder(CSIDL_DESKTOPDIRECTORY), Ok(Folder { variable: "USERPROFILE", suffix: "\\Desktop" }));
        assert_eq!(folder(CSIDL_PERSONAL), Ok(Folder { variable: "USERPROFILE", suffix: "\\Documents" }));
        assert_eq!(folder(CSIDL_MYDOCUMENTS), folder(CSIDL_PERSONAL));
        assert_eq!(folder(CSIDL_FAVORITES), Ok(Folder { variable: "USERPROFILE", suffix: "\\Favorites" }));
        assert_eq!(folder(CSIDL_FONTS), Ok(Folder { variable: "SystemRoot", suffix: "\\Fonts" }));
        assert_eq!(folder(CSIDL_SYSTEMX86), Ok(Folder { variable: "SystemRoot", suffix: "\\SysWOW64" }));
        assert_eq!(folder(CSIDL_COMMON_DOCUMENTS), Ok(Folder { variable: "PUBLIC", suffix: "\\Documents" }));
        assert_eq!(folder(CSIDL_PROGRAM_FILES_COMMON), Ok(Folder { variable: "CommonProgramFiles", suffix: "" }));
        assert_eq!(
            folder(CSIDL_PROGRAM_FILES_COMMONX86),
            Ok(Folder { variable: "CommonProgramFiles(x86)", suffix: "" })
        );
        // Virtual CSIDL and a value that is not a CSIDL.
        assert_eq!(folder(CSIDL_CONTROLS), Err(E_FAIL));
        assert_eq!(folder(0x7F), Err(E_INVALIDARG));
        assert_eq!((S_OK, E_FAIL, E_INVALIDARG), (0, 0x8000_4005, 0x8007_0057));
    }

    /// The shortcut folders an installer writes into (`KnownFolders.Common.yaml`).
    #[test]
    fn the_start_menu_and_desktop_folders() {
        let start = "\\Microsoft\\Windows\\Start Menu";
        assert_eq!(folder(0x19), Ok(Folder { variable: "PUBLIC", suffix: "\\Desktop" }));
        assert_eq!(folder(0x16), Ok(Folder { variable: "ProgramData", suffix: start }));
        let programs = "\\Microsoft\\Windows\\Start Menu\\Programs";
        assert_eq!(folder(0x17), Ok(Folder { variable: "ProgramData", suffix: programs }));
        assert_eq!(folder(0x02 | CSIDL_FLAG_CREATE), Ok(Folder { variable: "APPDATA", suffix: programs }));
        let startup = "\\Microsoft\\Windows\\Start Menu\\Programs\\Startup";
        assert_eq!(folder(0x18), Ok(Folder { variable: "ProgramData", suffix: startup }));
        assert_eq!(folder(0x07), Ok(Folder { variable: "APPDATA", suffix: startup }));
        assert_eq!(folder(0x2A), Ok(Folder { variable: "ProgramFiles(x86)", suffix: "" }));
    }

    #[test]
    fn command_line_edge_cases() {
        // Trailing unclosed quote, unicode characters, mixed quotes and escaped backslashes.
        assert_eq!(
            split("\"C:\\Program Files\\Notepad++\\notepad++.exe\" \"café.txt\""),
            ["C:\\Program Files\\Notepad++\\notepad++.exe", "café.txt",]
        );
        assert_eq!(split("7zFM.exe \"a b\\\\\\\"c\" d"), ["7zFM.exe", "a b\\\"c", "d"]);
        assert_eq!(split("app.exe \"trailing\\"), ["app.exe", "trailing\\"]);
    }
}
