//! Remote macOS test oracle via ephemeral Limrun cloud macOS VMs.
//!
//! ```text
//!   local repo: tests/macos/*.c, specs/macos/*/*.tests/*.c, tests/macos/include/*, fonts
//!     │ 1. pack bundle.tar (sources + headers + fonts + tiny C runner) + run.sh
//!     │ 2. lim macos create --no-daemon --json --no-open
//!     │      --inactivity-timeout 5m --hard-timeout 15m
//!     │      --snapshot-restore-keys <snapshot>
//!     │    (wrapped immediately in InstanceGuard so any error/panic deletes the VM)
//!     │ 3. lim macos push-file --no-daemon --id <id> bundle.tar, run.sh
//!     │ 4. lim macos run --no-daemon --id <id> -- /bin/sh /tmp/poly-mac-<tag>/run.sh
//!     │      - builds every test for x86_64 and arm64 with mac::CFLAGS + Imports flags
//!     │      - runs each executable --runs times in a fresh scratch dir (x86_64 via Rosetta 2)
//!     │      - archives binaries + raw observations + system metadata into out.tar
//!     │ 5. lim macos pull --no-daemon --id <id> out.tar
//!     │ 6. lim macos delete --no-daemon <id>  (immediate, verified)
//!     ▼
//!   local host (Windows or Linux):
//!     - verifies every Mach-O executable with mac::check_executable (poly-macho)
//!     - writes target/pipeline/macos/bin/<arch>/<test> + manifest.json (poly-macbuild/1)
//!     - writes target/pipeline/macos/results/macos-<time>.json (poly-macrun/1)
//!     - with --record: merges into <dir>/macos.json via mac::merge_recording
//! ```

use crate::mac::{self, BuildManifest, BuiltTest, Imports, Observation, RunFile, Source, System, TestResult};
use crate::sha256;
use crate::util::{self, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Default Limrun disk snapshot with Xcode CLI tools and Rosetta 2 pre-installed.
pub const DEFAULT_SNAPSHOT: &str = "poly-macos-oracle";
/// Server-side safety net if the client disappears unexpectedly.
pub const DEFAULT_INACTIVITY_TIMEOUT: &str = "5m";
/// Hard upper bound on any ephemeral oracle VM lifetime.
pub const DEFAULT_HARD_TIMEOUT: &str = "15m";
/// Human-friendly display name attached to ephemeral oracle VMs.
pub const DISPLAY_NAME: &str = "poly-macos-oracle";

/// The Limrun CLI binary name for this host (`lim.cmd` on Windows, `lim` on Unix).
pub fn lim_program() -> &'static str {
    if cfg!(windows) { "lim.cmd" } else { "lim" }
}

/// Validate a Limrun snapshot key name (`poly-macos-oracle`, `prefix/name`).
pub fn valid_snapshot_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '/'])
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
        && name.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// Validate a Limrun jurisdiction flag (`us` or `eu`).
pub fn valid_jurisdiction(j: &str) -> bool {
    matches!(j, "us" | "eu")
}

/// Validate a Limrun instance ID returned by `lim macos create --json`.
pub fn valid_instance_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

// ---------------------------------------------------------------------------
// Limrun CLI argument builders and JSON parsing.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateOpts {
    pub snapshot: String,
    pub jurisdiction: Option<String>,
}

/// Arguments for `lim macos create`. Never passes `--snapshot-key` so normal
/// oracle runs never spend time publishing a modified snapshot on delete.
pub fn create_args(opts: &CreateOpts) -> Vec<String> {
    let mut args = vec![
        "macos".into(),
        "create".into(),
        "--no-daemon".into(),
        "--json".into(),
        "--no-open".into(),
        "--inactivity-timeout".into(),
        DEFAULT_INACTIVITY_TIMEOUT.into(),
        "--hard-timeout".into(),
        DEFAULT_HARD_TIMEOUT.into(),
        "--snapshot-restore-keys".into(),
        opts.snapshot.clone(),
        "--display-name".into(),
        DISPLAY_NAME.into(),
    ];
    if let Some(j) = &opts.jurisdiction {
        args.push("--jurisdiction".into());
        args.push(j.clone());
    }
    args
}

/// Arguments for `lim macos push-file`. Always targets an explicit `--id`.
pub fn push_file_args(id: &str, local: &Path, remote: &str) -> Vec<String> {
    vec![
        "macos".into(),
        "push-file".into(),
        "--no-daemon".into(),
        "--id".into(),
        id.into(),
        local.display().to_string(),
        remote.into(),
    ]
}

/// Arguments for `lim macos run`. Always invokes `/bin/sh <script>` rather than
/// raw multi-command strings (which `.cmd` quoting mangles on Windows).
pub fn run_script_args(id: &str, remote_script: &str, timeout_secs: u64) -> Vec<String> {
    vec![
        "macos".into(),
        "run".into(),
        "--no-daemon".into(),
        "--id".into(),
        id.into(),
        "--timeout".into(),
        timeout_secs.to_string(),
        "--".into(),
        "/bin/sh".into(),
        remote_script.into(),
    ]
}

/// Arguments for `lim macos pull`. Always targets an explicit `--id`.
pub fn pull_file_args(id: &str, remote: &str, local: &Path) -> Vec<String> {
    vec![
        "macos".into(),
        "pull".into(),
        "--no-daemon".into(),
        "--id".into(),
        id.into(),
        remote.into(),
        local.display().to_string(),
    ]
}

/// Arguments for `lim macos delete`.
pub fn delete_args(id: &str) -> Vec<String> {
    vec!["macos".into(), "delete".into(), "--no-daemon".into(), id.into()]
}

/// Overall `lim macos run --timeout` bound in seconds, matching the 15m hard timeout.
pub fn remote_run_timeout(test_count: usize, runs: u32, per_test_secs: u64) -> u64 {
    per_test_secs
        .saturating_mul(u64::from(runs))
        .saturating_mul((test_count as u64).max(1))
        .saturating_mul(2)
        .saturating_add(120)
        .clamp(120, 900)
}

fn id_from_value(v: &serde_json::Value) -> Option<&str> {
    v.get("id")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("metadata").and_then(|m| m.get("id")).and_then(|x| x.as_str()))
        .or_else(|| v.get("instance").and_then(|m| m.get("id")).and_then(|x| x.as_str()))
}

/// Extract the Limrun macOS instance ID from `lim macos create --json` stdout
/// (single JSON object or newline-delimited JSON stream).
pub fn parse_instance_id(stdout: &[u8]) -> Result<String> {
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(stdout)
        && let Some(id) = id_from_value(&v)
    {
        if !valid_instance_id(id) {
            return Err(format!("lim macos create returned invalid instance id {id:?}"));
        }
        return Ok(id.to_string());
    }
    let text = String::from_utf8_lossy(stdout);
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed)
            && let Some(id) = id_from_value(&v)
        {
            if !valid_instance_id(id) {
                return Err(format!("lim macos create returned invalid instance id {id:?}"));
            }
            return Ok(id.to_string());
        }
    }
    Err(format!("could not parse instance id from `lim macos create --json` output: {}", text.trim()))
}

fn extract_lim_error(stdout: &[u8], stderr: &[u8]) -> String {
    for bytes in [stdout, stderr] {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes)
            && let Some(msg) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str())
        {
            return msg.to_string();
        }
    }
    let err = String::from_utf8_lossy(stderr).trim().to_string();
    let out = String::from_utf8_lossy(stdout).trim().to_string();
    match (err.is_empty(), out.is_empty()) {
        (false, true) => err,
        (true, false) => out,
        (false, false) => format!("{err}\n{out}"),
        (true, true) => "no output".into(),
    }
}

// ---------------------------------------------------------------------------
// Limrun client abstraction and guaranteed Drop-guard cleanup.

/// Abstract Limrun CLI operations so lifecycle and Drop-guard cleanup are
/// host-tested without launching a real VM.
pub trait LimClient {
    fn create(&self, opts: &CreateOpts) -> Result<String>;
    fn push_file(&self, id: &str, local: &Path, remote: &str) -> Result;
    fn run_script(&self, id: &str, remote_script: &str, timeout_secs: u64) -> Result<String>;
    fn pull_file(&self, id: &str, remote: &str, local: &Path) -> Result;
    fn delete(&self, id: &str) -> Result;
}

/// Real Limrun CLI client (`lim.cmd` on Windows, `lim` on Unix).
pub struct CliLimClient;

impl CliLimClient {
    fn run_lim(args: &[String]) -> Result<std::process::Output> {
        let prog = lim_program();
        Command::new(prog)
            .args(args)
            .output()
            .map_err(|e| format!("{prog}: {e} (is the Limrun CLI installed on PATH?)"))
    }
}

impl LimClient for CliLimClient {
    fn create(&self, opts: &CreateOpts) -> Result<String> {
        let out = Self::run_lim(&create_args(opts))?;
        if !out.status.success() {
            return Err(format!("lim macos create failed: {}", extract_lim_error(&out.stdout, &out.stderr)));
        }
        parse_instance_id(&out.stdout)
    }

    fn push_file(&self, id: &str, local: &Path, remote: &str) -> Result {
        let out = Self::run_lim(&push_file_args(id, local, remote))?;
        if !out.status.success() {
            return Err(format!(
                "lim macos push-file ({}) failed: {}",
                remote,
                extract_lim_error(&out.stdout, &out.stderr)
            ));
        }
        Ok(())
    }

    fn run_script(&self, id: &str, remote_script: &str, timeout_secs: u64) -> Result<String> {
        let out = Self::run_lim(&run_script_args(id, remote_script, timeout_secs))?;
        if !out.status.success() {
            return Err(format!("remote macOS build/run failed:\n{}", extract_lim_error(&out.stdout, &out.stderr)));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn pull_file(&self, id: &str, remote: &str, local: &Path) -> Result {
        let out = Self::run_lim(&pull_file_args(id, remote, local))?;
        if !out.status.success() {
            return Err(format!("lim macos pull ({}) failed: {}", remote, extract_lim_error(&out.stdout, &out.stderr)));
        }
        Ok(())
    }

    fn delete(&self, id: &str) -> Result {
        let out = Self::run_lim(&delete_args(id))?;
        if !out.status.success() {
            return Err(format!("lim macos delete {id} failed: {}", extract_lim_error(&out.stdout, &out.stderr)));
        }
        Ok(())
    }
}

/// Owns a live Limrun macOS instance and guarantees deletion on both normal exit
/// (`delete_now`) and any error or panic (`Drop`), retrying once on transient
/// failure so zero VM minutes leak.
pub struct InstanceGuard<'a, C: LimClient + ?Sized> {
    client: &'a C,
    id: Option<String>,
}

impl<'a, C: LimClient + ?Sized> InstanceGuard<'a, C> {
    pub fn new(client: &'a C, id: String) -> Self {
        Self { client, id: Some(id) }
    }

    pub fn id(&self) -> &str {
        self.id.as_deref().unwrap_or_default()
    }

    /// Delete the instance now and return any error to the caller.
    pub fn delete_now(mut self) -> Result {
        let Some(id) = self.id.take() else { return Ok(()) };
        Self::delete_with_retry(self.client, &id)
    }

    fn delete_with_retry(client: &C, id: &str) -> Result {
        match client.delete(id) {
            Ok(()) => Ok(()),
            Err(first_err) => client.delete(id).map_err(|e| format!("{first_err}; retry: {e}")),
        }
    }
}

impl<C: LimClient + ?Sized> Drop for InstanceGuard<'_, C> {
    fn drop(&mut self) {
        if let Some(id) = self.id.take()
            && let Err(e) = Self::delete_with_retry(self.client, &id)
        {
            eprintln!(
                "WARNING: failed to delete Limrun macOS instance {id}: {e}\n  run manually: {} macos delete \
                 --no-daemon {id}",
                lim_program()
            );
        }
    }
}

/// Removes a local temporary staging directory on drop.
struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust POSIX ustar tar writer and reader (zero external dependencies).

/// Minimal deterministic POSIX `ustar` tar archive writer.
#[derive(Default)]
pub struct TarWriter {
    buf: Vec<u8>,
}

impl TarWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a regular file at `path` (POSIX `/` separators, relative).
    pub fn add_file(&mut self, path: &str, mode: u32, data: &[u8]) -> Result {
        if path.is_empty() || path.starts_with('/') || path.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
            return Err(format!("tar: invalid relative path {path:?}"));
        }
        let (prefix, name) = split_ustar_path(path)?;
        let mut hdr = [0u8; 512];
        hdr[0..name.len()].copy_from_slice(name.as_bytes());
        write_octal(&mut hdr[100..108], u64::from(mode & 0o7777));
        write_octal(&mut hdr[108..116], 0);
        write_octal(&mut hdr[116..124], 0);
        write_octal(&mut hdr[124..136], data.len() as u64);
        write_octal(&mut hdr[136..148], 0);
        hdr[148..156].fill(b' ');
        hdr[156] = b'0';
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        if !prefix.is_empty() {
            hdr[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
        }
        let cksum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
        let cksum_str = format!("{cksum:06o}\0 ");
        hdr[148..156].copy_from_slice(cksum_str.as_bytes());

        self.buf.extend_from_slice(&hdr);
        self.buf.extend_from_slice(data);
        let rem = data.len() % 512;
        if rem != 0 {
            self.buf.resize(self.buf.len() + (512 - rem), 0);
        }
        Ok(())
    }

    /// Finalize the archive with two 512-byte zero blocks.
    pub fn finish(mut self) -> Vec<u8> {
        self.buf.resize(self.buf.len() + 1024, 0);
        self.buf
    }
}

fn split_ustar_path(path: &str) -> Result<(&str, &str)> {
    if path.len() <= 100 {
        return Ok(("", path));
    }
    for (idx, ch) in path.char_indices() {
        if ch == '/' {
            let prefix = &path[..idx];
            let name = &path[idx + 1..];
            if prefix.len() <= 155 && !name.is_empty() && name.len() <= 100 {
                return Ok((prefix, name));
            }
        }
    }
    Err(format!("tar: path too long for ustar header: {path}"))
}

fn write_octal(slot: &mut [u8], value: u64) {
    let width = slot.len() - 1;
    let s = format!("{value:0width$o}");
    let bytes = s.as_bytes();
    let start = bytes.len().saturating_sub(width);
    slot[..width].copy_from_slice(&bytes[start..]);
    slot[width] = 0;
}

fn cstr_field(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn parse_octal(bytes: &[u8]) -> Result<u64> {
    let s = cstr_field(bytes);
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(trimmed, 8).map_err(|_| format!("tar: invalid octal number {trimmed:?}"))
}

fn parse_pax_path(data: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(data).ok()?;
    let mut rest = text;
    while !rest.is_empty() {
        let (len_str, _) = rest.split_once(' ')?;
        let len: usize = len_str.parse().ok()?;
        if len == 0 || len > rest.len() {
            break;
        }
        let rec = &rest[..len];
        rest = &rest[len..];
        if let Some((_, kv)) = rec.split_once(' ')
            && let Some(val) = kv.strip_prefix("path=")
        {
            return Some(val.trim_end_matches('\n').to_string());
        }
    }
    None
}

/// Unpack regular files from a POSIX `ustar` (or PAX) tar archive in memory.
pub fn read_tar(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut pos = 0usize;
    let mut pax_path: Option<String> = None;
    while pos + 512 <= bytes.len() {
        let hdr = &bytes[pos..pos + 512];
        pos += 512;
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        let expected = parse_octal(&hdr[148..156])?;
        let actual: u64 = hdr
            .iter()
            .enumerate()
            .map(|(i, &b)| if (148..156).contains(&i) { u64::from(b' ') } else { u64::from(b) })
            .sum();
        if actual != expected {
            return Err(format!("tar: header checksum mismatch (got {actual:o}, header says {expected:o})"));
        }
        let size = usize::try_from(parse_octal(&hdr[124..136])?).map_err(|_| "tar: entry size overflow".to_string())?;
        let padded = size.div_ceil(512) * 512;
        if pos.checked_add(padded).is_none_or(|end| end > bytes.len()) {
            return Err("tar: truncated archive".into());
        }
        let data = &bytes[pos..pos + size];
        pos += padded;

        let typeflag = hdr[156];
        if typeflag == b'x' {
            pax_path = parse_pax_path(data);
            continue;
        }
        if typeflag == b'g' {
            continue;
        }
        let raw_path = match pax_path.take() {
            Some(p) => p,
            None => {
                let name = cstr_field(&hdr[0..100]);
                let prefix = cstr_field(&hdr[345..500]);
                if prefix.is_empty() { name } else { format!("{prefix}/{name}") }
            }
        };
        if typeflag != b'0' && typeflag != 0 {
            continue;
        }
        let mut clean = raw_path.as_str();
        while let Some(stripped) = clean.strip_prefix("./") {
            clean = stripped;
        }
        if clean.is_empty() || clean == "." {
            continue;
        }
        if clean.starts_with('/') || clean.split('/').any(|p| p == ".." || p.is_empty()) {
            return Err(format!("tar: unsafe path {raw_path:?}"));
        }
        // Skip AppleDouble resource-fork files if macOS ever emitted any.
        if clean.rsplit('/').next().is_some_and(|base| base.starts_with("._")) {
            continue;
        }
        out.insert(clean.to_string(), data.to_vec());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Remote C runner helper (compiled once on the macOS guest with Apple clang).

/// Tiny POSIX/Darwin runner compiled once on the macOS VM.
///
/// Mirrors [`mac::run_once_with`]: fresh scratch `cwd`, empty `envp`, stdin at
/// `/dev/null`, raw byte capture of stdout and stderr, monotonic timeout with
/// process-group `SIGKILL`, `EBADARCH` (Rosetta 2 absent) detection, and exact
/// `WIFEXITED` / `WIFSIGNALED` distinction.
pub const POLY_MAC_RUNNER_C: &str = r#"#define _DARWIN_C_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#ifndef EBADARCH
#define EBADARCH 86
#endif

static uint64_t now_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static void write_all(int fd, const unsigned char *buf, size_t len) {
    size_t off = 0;
    while (off < len) {
        ssize_t n = write(fd, buf + off, len - off);
        if (n < 0) {
            if (errno == EINTR) continue;
            break;
        }
        off += (size_t)n;
    }
}

static void set_nonblock(int fd) {
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags >= 0) {
        (void)fcntl(fd, F_SETFL, flags | O_NONBLOCK);
    }
}

static void set_cloexec(int fd) {
    int flags = fcntl(fd, F_GETFD, 0);
    if (flags >= 0) {
        (void)fcntl(fd, F_SETFD, flags | FD_CLOEXEC);
    }
}

int main(int argc, char **argv) {
    if (argc != 5) {
        fprintf(stderr, "usage: runner <exe> <scratch> <timeout_secs> <out_dir>\n");
        return 2;
    }
    const char *exe = argv[1];
    const char *scratch = argv[2];
    unsigned long long timeout_secs = strtoull(argv[3], NULL, 10);
    const char *out_dir = argv[4];

    char out_path[1024];
    char err_path[1024];
    char st_path[1024];
    if (snprintf(out_path, sizeof(out_path), "%s/stdout.bin", out_dir) >= (int)sizeof(out_path) ||
        snprintf(err_path, sizeof(err_path), "%s/stderr.bin", out_dir) >= (int)sizeof(err_path) ||
        snprintf(st_path, sizeof(st_path), "%s/status.txt", out_dir) >= (int)sizeof(st_path)) {
        fprintf(stderr, "runner: output path too long\n");
        return 2;
    }

    int stdout_fd = open(out_path, O_CREAT | O_WRONLY | O_TRUNC, 0644);
    int stderr_fd = open(err_path, O_CREAT | O_WRONLY | O_TRUNC, 0644);
    if (stdout_fd < 0 || stderr_fd < 0) {
        perror("runner: open output files");
        return 2;
    }

    int out_p[2], err_p[2], exec_p[2];
    if (pipe(out_p) != 0 || pipe(err_p) != 0 || pipe(exec_p) != 0) {
        perror("runner: pipe");
        return 2;
    }
    set_cloexec(exec_p[0]);
    set_cloexec(exec_p[1]);

    pid_t pid = fork();
    if (pid < 0) {
        int e = errno;
        FILE *f = fopen(st_path, "wb");
        if (f) {
            fprintf(f, "status=error\nreason=could not fork: %s (os error %d)\n", strerror(e), e);
            fclose(f);
        }
        return 0;
    }
    if (pid == 0) {
        (void)setpgid(0, 0);
        if (chdir(scratch) != 0) {
            int e = errno;
            (void)write(exec_p[1], &e, sizeof(e));
            _exit(127);
        }
        int devnull = open("/dev/null", O_RDONLY);
        if (devnull >= 0) {
            (void)dup2(devnull, 0);
            if (devnull > 2) close(devnull);
        }
        (void)dup2(out_p[1], 1);
        (void)dup2(err_p[1], 2);
        close(out_p[0]);
        close(out_p[1]);
        close(err_p[0]);
        close(err_p[1]);
        close(exec_p[0]);
        close(stdout_fd);
        close(stderr_fd);
        char *child_argv[2] = { (char *)exe, NULL };
        char *child_envp[1] = { NULL };
        execve(exe, child_argv, child_envp);
        int e = errno;
        (void)write(exec_p[1], &e, sizeof(e));
        _exit(127);
    }

    close(out_p[1]);
    close(err_p[1]);
    close(exec_p[1]);
    set_nonblock(out_p[0]);
    set_nonblock(err_p[0]);

    uint64_t deadline = now_ns() + (uint64_t)timeout_secs * 1000000000ULL;
    int out_open = 1;
    int err_open = 1;
    int child_done = 0;
    int timed_out = 0;
    int wstatus = 0;
    unsigned char buf[8192];

    while (!child_done || out_open || err_open) {
        struct pollfd pfds[2];
        int nfds = 0;
        int out_idx = -1;
        int err_idx = -1;
        if (out_open) {
            out_idx = nfds;
            pfds[nfds].fd = out_p[0];
            pfds[nfds].events = POLLIN;
            pfds[nfds].revents = 0;
            nfds++;
        }
        if (err_open) {
            err_idx = nfds;
            pfds[nfds].fd = err_p[0];
            pfds[nfds].events = POLLIN;
            pfds[nfds].revents = 0;
            nfds++;
        }
        if (nfds > 0) {
            int pr = poll(pfds, (nfds_t)nfds, 10);
            if (pr > 0) {
                if (out_idx >= 0 && (pfds[out_idx].revents & (POLLIN | POLLHUP | POLLERR))) {
                    for (;;) {
                        ssize_t n = read(out_p[0], buf, sizeof(buf));
                        if (n > 0) {
                            write_all(stdout_fd, buf, (size_t)n);
                        } else if (n == 0) {
                            close(out_p[0]);
                            out_open = 0;
                            break;
                        } else if (errno == EINTR) {
                            continue;
                        } else if (errno == EAGAIN) {
                            break;
                        } else {
                            close(out_p[0]);
                            out_open = 0;
                            break;
                        }
                    }
                }
                if (err_idx >= 0 && (pfds[err_idx].revents & (POLLIN | POLLHUP | POLLERR))) {
                    for (;;) {
                        ssize_t n = read(err_p[0], buf, sizeof(buf));
                        if (n > 0) {
                            write_all(stderr_fd, buf, (size_t)n);
                        } else if (n == 0) {
                            close(err_p[0]);
                            err_open = 0;
                            break;
                        } else if (errno == EINTR) {
                            continue;
                        } else if (errno == EAGAIN) {
                            break;
                        } else {
                            close(err_p[0]);
                            err_open = 0;
                            break;
                        }
                    }
                }
            }
        } else {
            struct timespec ts = { 0, 5000000L };
            nanosleep(&ts, NULL);
        }

        if (!child_done) {
            pid_t w = waitpid(pid, &wstatus, WNOHANG);
            if (w == pid) {
                child_done = 1;
            } else if (now_ns() > deadline) {
                timed_out = 1;
                (void)kill(-pid, SIGKILL);
                (void)kill(pid, SIGKILL);
                while (waitpid(pid, &wstatus, 0) < 0 && errno == EINTR) {}
                child_done = 1;
                break;
            }
        } else if ((out_open || err_open) && now_ns() > deadline) {
            (void)kill(-pid, SIGKILL);
            break;
        }
    }

    if (out_open) close(out_p[0]);
    if (err_open) close(err_p[0]);
    close(stdout_fd);
    close(stderr_fd);

    int exec_err = 0;
    ssize_t en = read(exec_p[0], &exec_err, sizeof(exec_err));
    close(exec_p[0]);

    FILE *f = fopen(st_path, "wb");
    if (!f) {
        perror("runner: fopen status.txt");
        return 2;
    }
    if (en == (ssize_t)sizeof(exec_err)) {
        if (exec_err == EBADARCH) {
            fprintf(f, "status=unavailable\nreason=%s (os error %d); is Rosetta 2 installed?\n", strerror(exec_err), exec_err);
        } else {
            fprintf(f, "status=error\nreason=could not start: %s (os error %d)\n", strerror(exec_err), exec_err);
        }
    } else if (timed_out) {
        fprintf(f, "status=timeout\nreason=killed after %llu s\n", timeout_secs);
    } else if (WIFEXITED(wstatus)) {
        fprintf(f, "status=ran\nexit_code=%d\n", WEXITSTATUS(wstatus));
    } else if (WIFSIGNALED(wstatus)) {
        fprintf(f, "status=ran\nsignal=%d\n", WTERMSIG(wstatus));
    } else {
        fprintf(f, "status=error\nreason=unexpected wait status %d\n", wstatus);
    }
    fclose(f);
    return 0;
}
"#;

// ---------------------------------------------------------------------------
// Bundle construction, remote shell script generation, and output parsing.

/// Prepared metadata for one macOS test to build and run remotely.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestSpec {
    pub name: String,
    pub source_display: String,
    pub source_sha256: String,
    pub imports: Imports,
    pub no_arc: bool,
    pub fonts: Vec<String>,
}

/// Pack `sources`, `tests/macos/include/*`, required fonts, and `runner.c` into
/// one POSIX `ustar` archive for upload to the Limrun macOS VM.
pub fn build_bundle(repo: &Path, sources: &[Source]) -> Result<(Vec<TestSpec>, Vec<u8>)> {
    if sources.is_empty() {
        return Err("no macOS tests to build".into());
    }
    let mut tar = TarWriter::new();
    tar.add_file("runner.c", 0o644, POLY_MAC_RUNNER_C.as_bytes())?;

    let include_dir = repo.join(mac::INCLUDE_DIR);
    if !include_dir.is_dir() {
        return Err(format!("{}: macOS include directory not found", include_dir.display()));
    }
    for rel in util::files_under(&include_dir)? {
        let bytes = mac::normalize_lf(&util::read(&include_dir.join(&rel))?);
        let tar_path = format!("src/include/{}", util::slashed(&rel).display());
        tar.add_file(&tar_path, 0o644, &bytes)?;
    }

    let mut specs = Vec::with_capacity(sources.len());
    let mut needed_fonts = BTreeSet::new();
    for s in sources {
        let raw = util::read(&s.path)?;
        let lf = mac::normalize_lf(&raw);
        let text = String::from_utf8_lossy(&lf);
        let imports = Imports::of_source(&text);
        let no_arc = mac::uses_no_arc(&text);
        let fonts = mac::font_files(&text);
        for f in &fonts {
            needed_fonts.insert(f.clone());
        }
        tar.add_file(&format!("src/t/{}.c", s.name), 0o644, &lf)?;
        specs.push(TestSpec {
            name: s.name.clone(),
            source_display: mac::display_path(repo, &s.path),
            source_sha256: sha256::hex(&lf),
            imports,
            no_arc,
            fonts,
        });
    }

    if !needed_fonts.is_empty() {
        let dir = mac::font_dir(repo).ok_or_else(|| {
            let list: Vec<&str> = needed_fonts.iter().map(String::as_str).collect();
            format!(
                "tests need font files ({}) but none were found: run `cargo xtask fonts fetch` or set POLY_FONT_DIR",
                list.join(", ")
            )
        })?;
        for f in &needed_fonts {
            let p = dir.join(f);
            if !p.is_file() {
                return Err(format!("font file {f} not found in {}", dir.display()));
            }
            // Binary font bytes: never alter line endings.
            tar.add_file(&format!("fonts/{f}"), 0o644, &util::read(&p)?)?;
        }
    }

    Ok((specs, tar.finish()))
}

/// Generate the self-contained POSIX `/bin/sh` script executed inside the
/// Limrun macOS VM (`lim macos run --no-daemon -- /bin/sh <script>`).
pub fn remote_script(remote_work: &str, specs: &[TestSpec], runs: u32, timeout_secs: u64) -> String {
    let base_cflags = mac::CFLAGS.join(" ");
    let mut s = format!(
        "#!/bin/sh\n\
         set -eu\n\
         WORK='{remote_work}'\n\
         cd \"$WORK\"\n\
         mkdir -p \"$WORK/out/bin/x86_64\" \"$WORK/out/bin/arm64\" \"$WORK/out/obs\" \"$WORK/scratch\"\n\
         tar -xf \"$WORK/bundle.tar\" -C \"$WORK\"\n\
         CLANG=\"$(xcrun --sdk macosx --find clang)\"\n\
         SDK_PATH=\"$(xcrun --sdk macosx --show-sdk-path)\"\n\
         SDK_VER=\"$(xcrun --sdk macosx --show-sdk-version)\"\n\
         COMPILER=\"$(\"$CLANG\" --version | head -n 1)\"\n\
         {{\n\
           printf 'product_version=%s\\n' \"$(sw_vers -productVersion)\"\n\
           printf 'build=%s\\n' \"$(sw_vers -buildVersion)\"\n\
           printf 'kernel_release=%s\\n' \"$(uname -r)\"\n\
           printf 'kernel_version=%s\\n' \"$(uname -v)\"\n\
           printf 'machine=%s\\n' \"$(uname -m)\"\n\
           printf 'compiler=%s\\n' \"$COMPILER\"\n\
           printf 'sdk=macOS SDK %s\\n' \"$SDK_VER\"\n\
         }} > \"$WORK/out/meta.txt\"\n\
         \"$CLANG\" -isysroot \"$SDK_PATH\" -O1 -std=c11 -Wall -Wextra -Werror \"$WORK/runner.c\" -o \"$WORK/runner\"\n\
         if ! arch -x86_64 /usr/bin/true >/dev/null 2>&1; then\n\
           /usr/sbin/softwareupdate --install-rosetta --agree-to-license >/dev/null 2>&1 || true\n\
         fi\n\
         build_one() {{\n\
           name=\"$1\"; arch=\"$2\"; shift 2\n\
           if ! ZERO_AR_DATE=1 \"$CLANG\" -arch \"$arch\" -isysroot \"$SDK_PATH\" {base_cflags} \"$@\" \
             \"-ffile-prefix-map=$WORK/src=.\" -I \"$WORK/src/include\" \
             \"$WORK/src/t/$name.c\" -o \"$WORK/out/bin/$arch/$name\"; then\n\
             printf '%s (%s) does not build\\n' \"$name\" \"$arch\" >&2\n\
             exit 1\n\
           fi\n\
         }}\n\
         run_one() {{\n\
           name=\"$1\"; arch=\"$2\"; shift 2\n\
           i=0\n\
           while [ \"$i\" -lt '{runs}' ]; do\n\
             sc=\"$WORK/scratch/${{name}}-${{arch}}-${{i}}\"\n\
             obs=\"$WORK/out/obs/${{name}}/${{arch}}/${{i}}\"\n\
             rm -rf \"$sc\"\n\
             mkdir -p \"$sc\" \"$obs\"\n\
             for f in \"$@\"; do\n\
               cp \"$WORK/fonts/$f\" \"$sc/$f\"\n\
             done\n\
             \"$WORK/runner\" \"$WORK/out/bin/${{arch}}/${{name}}\" \"$sc\" '{timeout_secs}' \"$obs\"\n\
             rm -rf \"$sc\"\n\
             if grep -q '^status=unavailable$' \"$obs/status.txt\"; then\n\
               break\n\
             fi\n\
             i=$((i + 1))\n\
           done\n\
         }}\n"
    );

    for spec in specs {
        let extra = mac::compile_extra_flags(spec.imports, spec.no_arc);
        let extra_args: String = extra.iter().map(|f| format!(" '{f}'")).collect();
        let font_args: String = spec.fonts.iter().map(|f| format!(" '{f}'")).collect();
        for arch in mac::ARCHES {
            s.push_str(&format!("build_one '{}' '{}'{extra_args}\n", spec.name, arch));
        }
        for arch in mac::ARCHES {
            s.push_str(&format!("run_one '{}' '{}'{font_args}\n", spec.name, arch));
        }
    }

    s.push_str("COPYFILE_DISABLE=1 tar --format ustar -cf \"$WORK/out.tar\" -C \"$WORK/out\" .\n");
    s
}

/// System and toolchain metadata captured on the remote macOS VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteMeta {
    pub system: System,
    pub compiler: String,
    pub sdk: String,
}

/// Parse `meta.txt` produced by the remote script.
pub fn parse_meta(text: &str) -> Result<RemoteMeta> {
    let mut map: BTreeMap<&str, &str> = BTreeMap::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim(), v.trim());
        }
    }
    let need = |key: &str| -> Result<String> {
        map.get(key)
            .filter(|v| !v.is_empty())
            .map(|v| (*v).to_string())
            .ok_or_else(|| format!("remote meta.txt missing {key}"))
    };
    Ok(RemoteMeta {
        system: System {
            name: "macos".into(),
            product_version: need("product_version")?,
            build: need("build")?,
            kernel_release: need("kernel_release")?,
            kernel_version: need("kernel_version")?,
            machine: need("machine")?,
        },
        compiler: need("compiler")?,
        sdk: need("sdk")?,
    })
}

/// Parse one run's `status.txt`, `stdout.bin`, and `stderr.bin` into a
/// [`mac::Observation`].
pub fn parse_observation(status_text: &str, stdout: Vec<u8>, stderr: Vec<u8>) -> Result<Observation> {
    let mut status: Option<String> = None;
    let mut exit_code: Option<i32> = None;
    let mut signal: Option<i32> = None;
    let mut reason: Option<String> = None;
    for line in status_text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "status" => status = Some(v.trim().to_string()),
            "exit_code" => {
                exit_code =
                    Some(v.trim().parse::<i32>().map_err(|_| format!("invalid exit_code in status.txt: {v:?}"))?);
            }
            "signal" => {
                signal = Some(v.trim().parse::<i32>().map_err(|_| format!("invalid signal in status.txt: {v:?}"))?);
            }
            "reason" => reason = Some(v.trim().to_string()),
            _ => {}
        }
    }
    let status = status.ok_or_else(|| format!("status.txt missing status field: {status_text:?}"))?;
    Ok(Observation { status, exit_code, signal, stdout, stderr, reason })
}

/// Unpack `out.tar`, verify every Mach-O executable locally with `poly-macho`
/// ([`mac::check_executable`]), write `bin_dir/<arch>/<test>` and
/// `bin_dir/manifest.json`, and fold raw observations into a `poly-macrun/1`
/// [`RunFile`].
pub fn finalize_output(
    bin_dir: &Path,
    specs: &[TestSpec],
    out_tar: &[u8],
    runs: u32,
) -> Result<(BuildManifest, RunFile)> {
    let files = read_tar(out_tar)?;
    let meta_bytes = files.get("meta.txt").ok_or("remote output archive missing meta.txt")?;
    let meta = parse_meta(&String::from_utf8_lossy(meta_bytes))?;

    let mut built_tests = Vec::with_capacity(specs.len());
    let mut run_tests = Vec::with_capacity(specs.len());

    for spec in specs {
        let mut executables = BTreeMap::new();
        let mut results = BTreeMap::new();
        for arch in mac::ARCHES {
            let bin_key = format!("bin/{arch}/{}", spec.name);
            let bytes = files
                .get(&bin_key)
                .ok_or_else(|| format!("remote output archive missing built executable {bin_key}"))?;
            mac::check_executable(bytes, arch, spec.imports)
                .map_err(|e| format!("{} ({arch}): {e}", spec.source_display))?;
            let exe_sha = sha256::hex(bytes);

            let exe_path = bin_dir.join(arch).join(&spec.name);
            util::write(&exe_path, bytes)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&exe_path, std::fs::Permissions::from_mode(0o755));
            }
            executables.insert(arch.to_string(), exe_sha.clone());

            let mut observations = Vec::new();
            for i in 0..runs {
                let prefix = format!("obs/{}/{arch}/{i}", spec.name);
                let st_key = format!("{prefix}/status.txt");
                let st_bytes =
                    files.get(&st_key).ok_or_else(|| format!("remote output archive missing observation {st_key}"))?;
                let stdout = files.get(&format!("{prefix}/stdout.bin")).cloned().unwrap_or_default();
                let stderr = files.get(&format!("{prefix}/stderr.bin")).cloned().unwrap_or_default();
                let obs = parse_observation(&String::from_utf8_lossy(st_bytes), stdout, stderr)?;
                let unavailable = obs.status == "unavailable";
                observations.push(obs);
                if unavailable {
                    break;
                }
            }
            results.insert(arch.to_string(), mac::summarize(&observations, Some(exe_sha)));
        }
        built_tests.push(BuiltTest {
            name: spec.name.clone(),
            source: spec.source_display.clone(),
            source_sha256: spec.source_sha256.clone(),
            executables,
            fonts: spec.fonts.clone(),
        });
        run_tests.push(TestResult { name: spec.name.clone(), source_sha256: spec.source_sha256.clone(), results });
    }

    let manifest = BuildManifest {
        format: mac::BUILD_FORMAT.into(),
        compiler: meta.compiler.clone(),
        sdk: meta.sdk.clone(),
        flags: mac::CFLAGS.iter().map(|f| f.to_string()).collect(),
        tests: built_tests,
    };
    util::write_json(&bin_dir.join("manifest.json"), &manifest)?;

    let run_file = RunFile {
        format: mac::RUN_FORMAT.into(),
        system: meta.system,
        compiler: meta.compiler,
        sdk: meta.sdk,
        started: util::now_utc(),
        tests: run_tests,
    };
    Ok((manifest, run_file))
}

// ---------------------------------------------------------------------------
// End-to-end orchestration.

#[derive(Clone, Debug)]
pub struct RemoteOpts {
    pub snapshot: String,
    pub jurisdiction: Option<String>,
    pub runs: u32,
    pub timeout_secs: u64,
}

/// Build, run, pull, delete the VM immediately, and locally verify a batch of
/// macOS tests using `client`.
pub fn run_remote_with<C: LimClient>(
    client: &C,
    repo: &Path,
    bin_dir: &Path,
    sources: &[Source],
    opts: &RemoteOpts,
) -> Result<(BuildManifest, RunFile)> {
    if opts.runs == 0 {
        return Err("--runs must be at least 1".into());
    }
    if !valid_snapshot_name(&opts.snapshot) {
        return Err(format!("--snapshot {}: invalid snapshot name", opts.snapshot));
    }
    if let Some(j) = &opts.jurisdiction
        && !valid_jurisdiction(j)
    {
        return Err(format!("--jurisdiction {j}: expected us or eu"));
    }

    // Prepare everything locally first so bad sources or missing fonts fail
    // before spending a single second on a cloud VM.
    let (specs, bundle_tar) = build_bundle(repo, sources)?;
    let tag = format!("{}-{}", util::now_stamp(), std::process::id());
    let remote_work = format!("/tmp/poly-mac-{tag}");
    let script = remote_script(&remote_work, &specs, opts.runs, opts.timeout_secs);

    let stage_dir = repo.join(mac::MAC_DIR).join(format!("remote-stage-{tag}"));
    util::create_dir(&stage_dir)?;
    let _stage_guard = TempDirGuard(stage_dir.clone());

    let local_bundle = stage_dir.join("bundle.tar");
    let local_script = stage_dir.join("run.sh");
    let local_out = stage_dir.join("out.tar");
    util::write(&local_bundle, &bundle_tar)?;
    util::write(&local_script, script.as_bytes())?;

    let create_opts = CreateOpts { snapshot: opts.snapshot.clone(), jurisdiction: opts.jurisdiction.clone() };
    let t_start = std::time::Instant::now();
    eprintln!("mac remote: creating ephemeral Limrun macOS VM (snapshot {})...", opts.snapshot);
    let instance_id = client.create(&create_opts)?;
    let guard = InstanceGuard::new(client, instance_id);
    let t_vm = std::time::Instant::now();
    eprintln!(
        "mac remote: VM {} ready in {:.1}s; uploading {} test(s) ({} bytes)...",
        guard.id(),
        t_start.elapsed().as_secs_f64(),
        specs.len(),
        bundle_tar.len()
    );

    let remote_bundle = format!("{remote_work}/bundle.tar");
    let remote_script_path = format!("{remote_work}/run.sh");
    let remote_out = format!("{remote_work}/out.tar");

    client.push_file(guard.id(), &local_bundle, &remote_bundle)?;
    client.push_file(guard.id(), &local_script, &remote_script_path)?;

    let overall_timeout = remote_run_timeout(specs.len(), opts.runs, opts.timeout_secs);
    eprintln!("mac remote: building and running x86_64 + arm64 ({} run(s) each)...", opts.runs);
    let _ = client.run_script(guard.id(), &remote_script_path, overall_timeout)?;

    eprintln!("mac remote: pulling binaries and observations...");
    client.pull_file(guard.id(), &remote_out, &local_out)?;

    // Delete the VM immediately before doing any local verification or disk I/O.
    let deleted_id = guard.id().to_string();
    guard.delete_now()?;
    eprintln!(
        "mac remote: deleted VM {deleted_id} (VM active {:.1}s, total {:.1}s)",
        t_vm.elapsed().as_secs_f64(),
        t_start.elapsed().as_secs_f64()
    );

    let out_bytes = util::read(&local_out)?;
    finalize_output(bin_dir, &specs, &out_bytes, opts.runs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn validates_snapshot_jurisdiction_and_instance_id() {
        assert!(valid_snapshot_name("poly-macos-oracle"));
        assert!(valid_snapshot_name("team/poly_macos-27.2"));
        for bad in ["", "-bad", "/abs", "a/../b", "a//b", "a b", "a;b", "a'b"] {
            assert!(!valid_snapshot_name(bad), "{bad}");
        }
        assert!(valid_jurisdiction("eu") && valid_jurisdiction("us"));
        assert!(!valid_jurisdiction("ap") && !valid_jurisdiction(""));
        assert!(valid_instance_id("macos_euca_01ma9za6hpf8map75jnpht642k"));
        for bad in ["", "-id", "a b", "a/b", "a;b"] {
            assert!(!valid_instance_id(bad), "{bad}");
        }
    }

    #[test]
    fn builds_limrun_cli_commands_with_required_flags() {
        let create = create_args(&CreateOpts { snapshot: "poly-macos-oracle".into(), jurisdiction: None });
        assert!(create.contains(&"--no-daemon".into()));
        assert!(create.contains(&"--json".into()));
        assert!(create.contains(&"--no-open".into()));
        assert!(create.windows(2).any(|w| w == ["--inactivity-timeout", "5m"]));
        assert!(create.windows(2).any(|w| w == ["--hard-timeout", "15m"]));
        assert!(create.windows(2).any(|w| w == ["--snapshot-restore-keys", "poly-macos-oracle"]));
        assert!(!create.iter().any(|a| a == "--snapshot-key"), "normal runs must never upload a snapshot");

        let create_eu = create_args(&CreateOpts { snapshot: "s".into(), jurisdiction: Some("eu".into()) });
        assert!(create_eu.windows(2).any(|w| w == ["--jurisdiction", "eu"]));

        let push = push_file_args("vm_1", Path::new("bundle.tar"), "/tmp/w/bundle.tar");
        assert_eq!(push, ["macos", "push-file", "--no-daemon", "--id", "vm_1", "bundle.tar", "/tmp/w/bundle.tar"]);

        let run = run_script_args("vm_1", "/tmp/w/run.sh", 300);
        assert_eq!(
            run,
            ["macos", "run", "--no-daemon", "--id", "vm_1", "--timeout", "300", "--", "/bin/sh", "/tmp/w/run.sh"]
        );

        let pull = pull_file_args("vm_1", "/tmp/w/out.tar", Path::new("out.tar"));
        assert_eq!(pull, ["macos", "pull", "--no-daemon", "--id", "vm_1", "/tmp/w/out.tar", "out.tar"]);

        let del = delete_args("vm_1");
        assert_eq!(del, ["macos", "delete", "--no-daemon", "vm_1"]);

        if cfg!(windows) {
            assert_eq!(lim_program(), "lim.cmd");
        } else {
            assert_eq!(lim_program(), "lim");
        }
    }

    #[test]
    fn parses_instance_id_from_json_and_ndjson() {
        assert_eq!(parse_instance_id(br#"{"id":"macos_euca_123","state":"ready"}"#).unwrap(), "macos_euca_123");
        assert_eq!(parse_instance_id(br#"{"metadata":{"id":"macos_meta_456"}}"#).unwrap(), "macos_meta_456");
        let ndjson = b"{\"phase\":\"creating\"}\n{\"id\":\"macos_stream_789\",\"state\":\"ready\"}\n";
        assert_eq!(parse_instance_id(ndjson).unwrap(), "macos_stream_789");
        assert!(parse_instance_id(br#"{"id":"bad id;rm"}"#).is_err());
        assert!(parse_instance_id(b"not json").is_err());
    }

    #[test]
    fn tar_writer_and_reader_round_trip() {
        let mut tw = TarWriter::new();
        tw.add_file("meta.txt", 0o644, b"product_version=27.2.1\n").unwrap();
        tw.add_file("bin/arm64/hello", 0o755, &[0xcf, 0xfa, 0xed, 0xfe, 0, 1, 2]).unwrap();
        let long_path = format!("{}/file.c", "a".repeat(80));
        tw.add_file(&long_path, 0o644, b"int x;\n").unwrap();
        let archive = tw.finish();
        let files = read_tar(&archive).unwrap();
        assert_eq!(files["meta.txt"], b"product_version=27.2.1\n");
        assert_eq!(files["bin/arm64/hello"], [0xcf, 0xfa, 0xed, 0xfe, 0, 1, 2]);
        assert_eq!(files[&long_path], b"int x;\n");
    }

    #[test]
    fn tar_reader_rejects_unsafe_paths_and_bad_checksums() {
        let mut tw = TarWriter::new();
        tw.add_file("ok.txt", 0o644, b"hi").unwrap();
        let mut archive = tw.finish();
        archive[0] = b'X';
        assert!(read_tar(&archive).unwrap_err().contains("checksum"));
        assert!(TarWriter::new().add_file("../escape", 0o644, b"x").is_err());
        assert!(TarWriter::new().add_file("/abs", 0o644, b"x").is_err());
    }

    #[test]
    fn generates_remote_script_with_exact_flags_and_fonts() {
        let specs = vec![
            TestSpec {
                name: "hello".into(),
                source_display: "tests/macos/hello.c".into(),
                source_sha256: "aa".into(),
                imports: Imports::Raw,
                no_arc: false,
                fonts: Vec::new(),
            },
            TestSpec {
                name: "ct_test".into(),
                source_display: "specs/macos/CoreText/t.tests/ct_test.c".into(),
                source_sha256: "bb".into(),
                imports: Imports::CoreText,
                no_arc: false,
                fonts: vec!["DejaVuSans.ttf".into()],
            },
            TestSpec {
                name: "fn_noarc".into(),
                source_display: "specs/macos/Foundation/t.tests/fn_noarc.c".into(),
                source_sha256: "cc".into(),
                imports: Imports::Foundation,
                no_arc: true,
                fonts: Vec::new(),
            },
        ];
        let script = remote_script("/tmp/poly-mac-1", &specs, 3, 10);
        assert!(script.starts_with("#!/bin/sh\nset -eu\n"));
        assert!(!script.contains('\r'), "script must use LF line endings");
        for flag in mac::CFLAGS {
            assert!(script.contains(flag), "missing flag {flag}");
        }
        assert!(script.contains("build_one 'hello' 'x86_64'\n"));
        assert!(script.contains("build_one 'hello' 'arm64'\n"));
        assert!(script.contains(
            "build_one 'ct_test' 'x86_64' '-framework' 'CoreText' '-framework' 'CoreGraphics' '-framework' 'CoreFoundation'\n"
        ));
        assert!(script.contains("run_one 'ct_test' 'arm64' 'DejaVuSans.ttf'\n"));
        assert!(
            script.contains(
                "build_one 'fn_noarc' 'arm64' '-x' 'objective-c' '-fno-objc-arc' '-framework' 'Foundation'\n"
            )
        );
        assert!(script.contains("softwareupdate --install-rosetta --agree-to-license"));
        assert!(script.contains("COPYFILE_DISABLE=1 tar --format ustar -cf \"$WORK/out.tar\" -C \"$WORK/out\" ."));
    }

    #[test]
    fn parses_meta_and_observations() {
        let meta = parse_meta(
            "product_version=27.2.1\n\
             build=26B131\n\
             kernel_release=27.2.0\n\
             kernel_version=Darwin Kernel Version 27.2.0: RELEASE_ARM64_VMAPPLE\n\
             machine=arm64\n\
             compiler=Apple clang version 21.0.0\n\
             sdk=macOS SDK 27.2\n",
        )
        .unwrap();
        assert_eq!(meta.system.name, "macos");
        assert_eq!(meta.system.product_version, "27.2.1");
        assert_eq!(meta.system.build, "26B131");
        assert_eq!(meta.sdk, "macOS SDK 27.2");
        assert!(parse_meta("product_version=27.2.1\n").is_err());

        let ran = parse_observation("status=ran\nexit_code=0\n", b"ok\n".to_vec(), Vec::new()).unwrap();
        assert_eq!((ran.status.as_str(), ran.exit_code, ran.signal), ("ran", Some(0), None));

        let sig = parse_observation("status=ran\nsignal=11\n", Vec::new(), Vec::new()).unwrap();
        assert_eq!((sig.status.as_str(), sig.exit_code, sig.signal), ("ran", None, Some(11)));

        let to = parse_observation("status=timeout\nreason=killed after 10 s\n", Vec::new(), Vec::new()).unwrap();
        assert_eq!(to.status, "timeout");
        assert_eq!(to.reason.as_deref(), Some("killed after 10 s"));

        let unavail = parse_observation(
            "status=unavailable\nreason=Bad CPU type in executable (os error 86); is Rosetta 2 installed?\n",
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        assert_eq!(unavail.status, "unavailable");
    }

    #[derive(Default)]
    struct MockLim {
        calls: RefCell<Vec<String>>,
        fail_on: Option<&'static str>,
        fail_first_delete: RefCell<bool>,
    }

    impl LimClient for MockLim {
        fn create(&self, opts: &CreateOpts) -> Result<String> {
            self.calls.borrow_mut().push(format!("create:{}", opts.snapshot));
            if self.fail_on == Some("create") {
                return Err("boom create".into());
            }
            Ok("macos_mock_1".into())
        }

        fn push_file(&self, id: &str, _local: &Path, remote: &str) -> Result {
            self.calls.borrow_mut().push(format!("push:{id}:{remote}"));
            if self.fail_on == Some("push") {
                return Err("boom push".into());
            }
            Ok(())
        }

        fn run_script(&self, id: &str, remote_script: &str, _timeout: u64) -> Result<String> {
            self.calls.borrow_mut().push(format!("run:{id}:{remote_script}"));
            if self.fail_on == Some("run") {
                return Err("boom run".into());
            }
            Ok(String::new())
        }

        fn pull_file(&self, id: &str, remote: &str, _local: &Path) -> Result {
            self.calls.borrow_mut().push(format!("pull:{id}:{remote}"));
            if self.fail_on == Some("pull") {
                return Err("boom pull".into());
            }
            Ok(())
        }

        fn delete(&self, id: &str) -> Result {
            self.calls.borrow_mut().push(format!("delete:{id}"));
            let mut first = self.fail_first_delete.borrow_mut();
            if *first {
                *first = false;
                return Err("transient delete error".into());
            }
            Ok(())
        }
    }

    #[test]
    fn instance_guard_deletes_on_normal_exit_error_panic_and_retries() {
        // Happy path: delete_now deletes once, drop does not double-delete.
        let mock = MockLim::default();
        let g = InstanceGuard::new(&mock, "vm_ok".into());
        g.delete_now().unwrap();
        assert_eq!(*mock.calls.borrow(), ["delete:vm_ok"]);

        // Retry path: first delete fails transiently, retry succeeds.
        let mock = MockLim { fail_first_delete: RefCell::new(true), ..Default::default() };
        let g = InstanceGuard::new(&mock, "vm_retry".into());
        g.delete_now().unwrap();
        assert_eq!(*mock.calls.borrow(), ["delete:vm_retry", "delete:vm_retry"]);

        // Error path: early return triggers Drop which deletes the VM.
        let mock = MockLim { fail_on: Some("run"), ..Default::default() };
        let res = (|| -> Result {
            let id = mock.create(&CreateOpts { snapshot: "s".into(), jurisdiction: None })?;
            let g = InstanceGuard::new(&mock, id);
            mock.push_file(g.id(), Path::new("a"), "/tmp/a")?;
            mock.run_script(g.id(), "/tmp/a", 60)?;
            g.delete_now()
        })();
        assert!(res.is_err());
        assert_eq!(mock.calls.borrow().last().map(String::as_str), Some("delete:macos_mock_1"));

        // Panic path: unwinding still triggers Drop and deletes the VM.
        let mock = MockLim::default();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = InstanceGuard::new(&mock, "vm_panic".into());
            panic!("simulated failure");
        }));
        assert!(caught.is_err());
        assert_eq!(*mock.calls.borrow(), ["delete:vm_panic"]);
    }

    #[test]
    fn run_remote_deletes_vm_when_remote_run_fails() {
        let mock = MockLim { fail_on: Some("run"), ..Default::default() };
        let repo = crate::repo_root();
        let sources = mac::collect(&[repo.join(mac::CORPUS_DIR)], &["hello".into()]).unwrap();
        let bin_dir = std::env::temp_dir().join(format!("poly-mac-remote-test-{}", std::process::id()));
        let opts = RemoteOpts { snapshot: DEFAULT_SNAPSHOT.into(), jurisdiction: None, runs: 2, timeout_secs: 10 };
        let err = run_remote_with(&mock, &repo, &bin_dir, &sources, &opts).unwrap_err();
        assert!(err.contains("boom run"), "{err}");
        let calls = mock.calls.borrow();
        assert!(calls.iter().any(|c| c == "create:poly-macos-oracle"));
        assert_eq!(calls.last().map(String::as_str), Some("delete:macos_mock_1"));
        let _ = std::fs::remove_dir_all(&bin_dir);
    }

    #[test]
    fn bundle_normalizes_crlf_so_hello_hash_matches_recorded_macos_json() {
        let repo = crate::repo_root();
        let sources = mac::collect(&[repo.join(mac::CORPUS_DIR)], &["hello".into()]).unwrap();
        let (specs, tar_bytes) = build_bundle(&repo, &sources).unwrap();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].name, "hello");
        assert_eq!(specs[0].source_display, "tests/macos/hello.c");
        // Recorded in tests/macos/macos.json on macOS (LF).
        let recorded = mac::RunFile::load(&repo.join("tests/macos/macos.json")).unwrap();
        let recorded_hello = recorded.test("hello").unwrap();
        assert_eq!(specs[0].source_sha256, recorded_hello.source_sha256);

        let files = read_tar(&tar_bytes).unwrap();
        assert!(files.contains_key("runner.c"));
        assert!(files.contains_key("src/include/poly_mtest.h"));
        assert!(files.contains_key("src/t/hello.c"));
        assert!(!files["src/t/hello.c"].windows(2).any(|w| w == b"\r\n"));
    }

    fn minimal_macho(cputype: i32) -> Vec<u8> {
        let mut buf = Vec::with_capacity(32);
        buf.extend_from_slice(&poly_macho::MH_MAGIC_64.to_le_bytes());
        buf.extend_from_slice(&cputype.to_le_bytes());
        buf.extend_from_slice(&0i32.to_le_bytes()); // cpusubtype
        buf.extend_from_slice(&poly_macho::MH_EXECUTE.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // ncmds
        buf.extend_from_slice(&0u32.to_le_bytes()); // sizeofcmds
        buf.extend_from_slice(&0u32.to_le_bytes()); // flags
        buf.extend_from_slice(&0u32.to_le_bytes()); // reserved
        buf
    }

    fn fake_out_tar(x86_bin: &[u8], arm_bin: &[u8]) -> Vec<u8> {
        let mut tw = TarWriter::new();
        tw.add_file(
            "meta.txt",
            0o644,
            b"product_version=27.2.1\n\
              build=26B131\n\
              kernel_release=27.2.0\n\
              kernel_version=Darwin Kernel Version 27.2.0: RELEASE_ARM64_VMAPPLE\n\
              machine=arm64\n\
              compiler=Apple clang version 21.0.0\n\
              sdk=macOS SDK 27.2\n",
        )
        .unwrap();
        tw.add_file("bin/x86_64/hello", 0o755, x86_bin).unwrap();
        tw.add_file("bin/arm64/hello", 0o755, arm_bin).unwrap();
        for arch in mac::ARCHES {
            for i in 0..2 {
                tw.add_file(&format!("obs/hello/{arch}/{i}/status.txt"), 0o644, b"status=ran\nexit_code=0\n").unwrap();
                tw.add_file(
                    &format!("obs/hello/{arch}/{i}/stdout.bin"),
                    0o644,
                    b"hello from a macOS test\nsummary 1 passed, 0 failed\n",
                )
                .unwrap();
                tw.add_file(&format!("obs/hello/{arch}/{i}/stderr.bin"), 0o644, b"").unwrap();
            }
        }
        tw.finish()
    }

    #[test]
    fn finalize_output_verifies_macho_and_builds_manifest_and_run_file() {
        let bin_dir = std::env::temp_dir().join(format!("poly-mac-remote-finalize-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bin_dir);
        let specs = vec![TestSpec {
            name: "hello".into(),
            source_display: "tests/macos/hello.c".into(),
            source_sha256: "abc".into(),
            imports: Imports::Raw,
            no_arc: false,
            fonts: Vec::new(),
        }];
        let x86 = minimal_macho(poly_macho::CPU_TYPE_X86_64);
        let arm = minimal_macho(poly_macho::CPU_TYPE_ARM64);
        let out_tar = fake_out_tar(&x86, &arm);

        let (manifest, run_file) = finalize_output(&bin_dir, &specs, &out_tar, 2).unwrap();
        assert_eq!(manifest.format, mac::BUILD_FORMAT);
        assert_eq!(manifest.sdk, "macOS SDK 27.2");
        assert_eq!(manifest.tests.len(), 1);
        assert_eq!(manifest.tests[0].executables["x86_64"], sha256::hex(&x86));
        assert_eq!(manifest.tests[0].executables["arm64"], sha256::hex(&arm));
        assert!(bin_dir.join("manifest.json").is_file());
        assert!(bin_dir.join("x86_64/hello").is_file());
        assert!(bin_dir.join("arm64/hello").is_file());

        assert_eq!(run_file.format, mac::RUN_FORMAT);
        assert_eq!(run_file.system.build, "26B131");
        let hello = run_file.test("hello").unwrap();
        assert!(hello.results["x86_64"].recordable());
        assert!(hello.results["arm64"].recordable());
        assert_eq!(hello.results["x86_64"].runs, 2);

        // Wrong architecture in the x86_64 slot must be refused by poly-macho.
        let bad_tar = fake_out_tar(&arm, &arm);
        let err = finalize_output(&bin_dir, &specs, &bad_tar, 2).unwrap_err();
        assert!(err.contains("not x86_64"), "{err}");

        let _ = std::fs::remove_dir_all(&bin_dir);
    }

    #[test]
    fn implementer_role_refuses_mac_remote() {
        let err = crate::check_oracle_role(Some("implementer"), "mac remote").unwrap_err();
        assert!(err.contains("mac remote") && err.contains("implementer"), "{err}");
        assert!(crate::check_oracle_role(Some("spec"), "mac remote").is_ok());
        assert!(crate::check_oracle_role(None, "mac remote").is_ok());
    }
}
