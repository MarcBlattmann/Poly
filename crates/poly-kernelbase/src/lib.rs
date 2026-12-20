//! The logic of our `kernelbase.dll` and `kernel32.dll` (ADR 0079), as
//! host-tested code.
//!
//! The DLLs themselves (`personalities/nt/win32`) are thin: each export
//! checks its arguments and converts them with this crate, makes the
//! `Nt*` / `Rtl*` calls of our `ntdll`, and converts the result back. What
//! can be decided without a running process is here:
//!
//! - [`error`]: the Win32 error codes (`winerror.h`) and the `NTSTATUS` →
//!   Win32 mapping (`RtlNtStatusToDosError`, [`poly_rtl::status`]), plus
//!   the few places where a function documents a different code.
//! - [`path`]: DOS paths: their kinds, `GetFullPathNameW`'s normalisation,
//!   `RtlDosPathNameToNtPathName_U`'s `\??\` form, `FindFirstFileW`'s split
//!   into a directory and a pattern, `GetTempPathW`'s choice.
//! - [`env`]: the environment block (`GetEnvironmentVariableW`,
//!   `SetEnvironmentVariableW`, `ExpandEnvironmentStringsW`).
//! - [`file`]: `CreateFileW`'s dispositions, access and flags, the file
//!   pointer, `WIN32_FIND_DATAW` from `FILE_BOTH_DIR_INFORMATION`.
//! - [`sync`]: wait timeouts and results, object names, the SRW lock.
//! - [`memory`]: `VirtualAlloc`/`VirtualFree`, `LocalAlloc`/`GlobalAlloc`
//!   flag checks.
//! - [`message`]: `FormatMessageW`/`FormatMessageA`: system and module
//!   messages and their inserts; [`sysmsg`] is the system message table,
//!   generated from Learn by `cargo xtask system-messages` (ADR 0101).
//! - [`version`]: `GetVersion`/`GetVersionExW` and the manifest rule,
//!   `SYSTEM_INFO`.
//! - [`exports`]: which functions `kernel32` forwards to `kernelbase`, by
//!   which API-set contract.
//! - [`text`]: the "copy to a caller's buffer or report the size" rule many
//!   functions share, and ANSI (code page 1252) conversions.
//! - [`registry`]: the registry API's predefined keys, buffer rules, type
//!   restrictions and conversions (ADR 0083).
//! - [`advapi`]: which functions `advapi32` forwards to `kernelbase`, by
//!   which API-set contract (ADR 0083).
//! - [`process`]: `CreateProcessW`'s module search, environment blocks and
//!   the process parameters `NtCreateUserProcess` takes.
//! - [`tls`]: TLS and FLS indices and the TEB's TLS slots.
//! - [`nls`]: code pages 1252, 437 and UTF-8, `MultiByteToWideChar`,
//!   `WideCharToMultiByte`, `GetCPInfo`, ordinal comparison.
//! - [`mapping`]: `CreateFileMappingW` / `MapViewOfFile` arguments as the
//!   section services take them.
//! - [`time`]: `FILETIME` and `SYSTEMTIME`.
//! - [`namedpipe`]: named pipes and overlapped I/O (ADR 0169).
//! - [`netfw`]: the Windows Firewall rules of `hnetcfg.dll` (a table that enforces nothing).
//! - [`pipe`]: `CreatePipe`'s anonymous pipes on Poly's pipe device (ADR
//!   0093).
//!
//! What 7-Zip's command line needs (ADR 0087) added [`cpu`]
//! (`IsProcessorFeaturePresent`), [`slist`] (interlocked lists),
//! [`system`] (memory status, drives, disk space, affinity), [`oleaut`]
//! (`BSTR`s and `VARIANT`s of our `oleaut32`, and `user32`'s two string
//! functions) and the MS-DOS dates in [`time`].
//!
//! The second slice (ADR 0079, "Second slice") added the last five, plus
//! condition variables and one-time initialisation in [`sync`] and
//! `GetFileInformationByHandle` in [`file`].
//!
//! Sources (clean room, CLEAN_ROOM.md): Microsoft Learn's reference pages
//! for each function, "Naming Files, Paths, and Namespaces", "File path
//! formats on Windows systems", "System Error Codes", "Environment
//! Variables", "Kernel object namespaces", "Targeting your application for
//! Windows", the PE format specification, and the layouts and constants of
//! the public SDK headers (`winerror.h`, `winbase.h`, `winnt.h`,
//! `minwinbase.h`, `fileapi.h`, `sysinfoapi.h`, `ntifs.h`, `winternl.h`).
//! Where they leave a behaviour open the code says what it picks ("to be
//! confirmed by the spec agent", ADR 0079).

#![no_std]

extern crate alloc;

pub mod advapi;
pub mod apps;
pub mod assoc;
pub mod atoms;
pub mod cpu;
pub mod defenv;
pub mod drivetype;
pub mod elevation;
pub mod env;
pub mod errmode;
pub mod error;
pub mod eventlog;
pub mod exports;
pub mod file;
pub mod fileex;
pub mod fileinfo;
pub mod knownfolder;
pub mod kuser;
pub mod locale;
pub mod mapping;
pub mod memory;
pub mod message;
pub mod mitigation;
pub mod namedpipe;
pub mod netfw;
pub mod nls;
pub mod nlsfmt;
pub mod oleaut;
pub mod oleauto;
pub mod path;
pub mod pipe;
pub mod policy;
pub mod power;
pub mod priority;
pub mod process;
pub mod procinfo;
pub mod propstore;
pub mod registry;
pub mod resource;
pub mod safearray;
pub mod session;
pub mod shell;
pub mod shellitem;
pub mod shellops;
pub mod shlwapi;
pub mod shortname;
pub mod slist;
pub mod sync;
pub mod sysex;
pub mod sysmsg;
pub mod system;
pub mod text;
pub mod threadpool;
pub mod time;
pub mod tls;
pub mod toolhelp;
pub mod tz;
pub mod uilang;
pub mod verinfo;
pub mod version;
pub mod volume;
pub mod waitreg;
pub mod wasapi;
pub mod waveout;
pub mod winmm;
pub mod winpath;
pub mod withtoken;
pub mod workingset;
pub mod wow64;
pub mod wsprintf;
pub mod wtsenum;

pub use poly_ntobj::NtStatus;

/// A UTF-16 string from a `&str` (for tables and tests).
pub fn wide(s: &str) -> alloc::vec::Vec<u16> {
    s.encode_utf16().collect()
}
