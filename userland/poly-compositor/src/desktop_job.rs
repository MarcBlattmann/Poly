//! Async `apt-get` desktop install/remove job tracking and output parser.
//!
//! Used by `desk.rs` so installing or removing a desktop package set never
//! blocks the compositor main loop: stdout/stderr are read from a non-blocking
//! pipe polled inside `Desktop::poll_fds()`, parsed into progress percentages
//! and stage strings, and reflected immediately in `Settings -> Desktop`.

use crate::os::{self, RawFd};
use crate::prelude::*;
use poly_session::catalog::{DesktopState, PackagePlan};

/// Path to Debian's `apt-get` binary.
pub const APT_GET: &str = "/usr/bin/apt-get";

/// Kind of desktop package operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Install,
    Remove,
}

/// Parsed progress update from one line of `apt-get` / `dpkg` output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AptProgress {
    pub percent: Option<u8>,
    pub stage: Option<String>,
    pub error: Option<String>,
}

/// An in-flight `apt-get` child process with its non-blocking output pipe.
#[derive(Debug)]
pub struct DesktopJob {
    pub desktop_id: String,
    pub desktop_name: String,
    pub kind: JobKind,
    pub fallback_state: DesktopState,
    pub pid: os::Pid,
    pub pipe_fd: RawFd,
    pub buf: Vec<u8>,
    pub percent: u8,
    pub stage: String,
    pub last_error: Option<String>,
    pub cancelled: bool,
    pub pipe_eof: bool,
}

impl Drop for DesktopJob {
    fn drop(&mut self) {
        if self.pipe_fd >= 0 {
            os::close(self.pipe_fd);
            self.pipe_fd = -1;
        }
    }
}

/// Environment passed to `apt-get` and `dpkg` so no interactive prompt hangs.
pub fn apt_env() -> Vec<String> {
    vec![
        String::from("DEBIAN_FRONTEND=noninteractive"),
        String::from("LC_ALL=C.UTF-8"),
        String::from("PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"),
        String::from("HOME=/root"),
        String::from("TERM=dumb"),
    ]
}

/// Build the argv to execute `plan`.
///
/// For online installs, runs `apt-get update && apt-get install ...` via
/// `/bin/sh -c` so a fresh disk fetches package lists automatically. For
/// offline-cached installs and removals, executes `/usr/bin/apt-get` directly.
pub fn build_apt_command(plan: &PackagePlan, kind: JobKind) -> Vec<String> {
    let mut apt_args: Vec<String> = Vec::with_capacity(plan.apt_args.len() + 4);
    if plan.apt_args.first().map(String::as_str) == Some("apt-get") {
        apt_args.push(String::from(APT_GET));
        apt_args.extend(plan.apt_args.iter().skip(1).cloned());
    } else {
        apt_args.extend(plan.apt_args.iter().cloned());
    }
    // Never hang on dpkg conffile prompts or concurrent apt lock transients.
    if apt_args.len() >= 2 {
        let extra = [
            String::from("-o"),
            String::from("DPkg::Lock::Timeout=30"),
            String::from("-o"),
            String::from("Dpkg::Options::=--force-confdef"),
            String::from("-o"),
            String::from("Dpkg::Options::=--force-confold"),
        ];
        for (i, arg) in extra.into_iter().enumerate() {
            apt_args.insert(1 + i, arg);
        }
    }
    match kind {
        JobKind::Install if !plan.offline_ready => {
            let quoted = apt_args.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" ");
            let cmd = format!("{APT_GET} update && {quoted}");
            vec![String::from("/bin/sh"), String::from("-c"), cmd]
        }
        _ => apt_args,
    }
}

fn shell_quote(arg: &str) -> String {
    if arg.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b'=' | b'+')) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('\'');
    for ch in arg.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Extract all complete lines (split on `\n` or `\r`) from `buf`.
pub fn take_lines(buf: &mut Vec<u8>) -> Vec<String> {
    let mut out = Vec::new();
    while let Some(end) = buf.iter().position(|&b| b == b'\n' || b == b'\r') {
        let line: Vec<u8> = buf.drain(..=end).collect();
        let text = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Parse one trimmed line of `apt-get` / `dpkg` output into progress and/or an error.
pub fn parse_apt_line(line: &str, kind: JobKind, prev_percent: u8) -> Option<AptProgress> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }

    // Machine-readable APT::Status-Fd lines if ever present.
    if let Some(rest) = line.strip_prefix("pmstatus:") {
        let mut parts = rest.splitn(3, ':');
        let _pkg = parts.next();
        let pct = parts.next().and_then(|s| s.parse::<f32>().ok()).map(|v| v.clamp(0.0, 100.0) as u8);
        let stage = parts.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        return Some(AptProgress { percent: pct.map(|p| p.max(prev_percent)), stage, error: None });
    }
    if let Some(rest) = line.strip_prefix("dlstatus:") {
        let mut parts = rest.splitn(3, ':');
        let _n = parts.next();
        let pct = parts.next().and_then(|s| s.parse::<f32>().ok()).map(|v| (v.clamp(0.0, 100.0) * 0.5) as u8);
        let stage = Some(String::from("Downloading…"));
        return Some(AptProgress { percent: pct.map(|p| p.max(prev_percent)), stage, error: None });
    }

    // Error lines take priority so we preserve the exact cause.
    if let Some(err) = line.strip_prefix("E: ") {
        return Some(AptProgress { percent: None, stage: None, error: Some(err.trim().to_string()) });
    }
    if line.starts_with("dpkg: error") || line.starts_with("Err:") || line.contains("No space left on device") {
        return Some(AptProgress { percent: None, stage: None, error: Some(line.to_string()) });
    }

    if line.starts_with("Reading package lists") {
        return Some(AptProgress {
            percent: Some(prev_percent.max(5)),
            stage: Some(String::from("Reading package lists…")),
            error: None,
        });
    }
    if line.starts_with("Hit:") || line.starts_with("Ign:") {
        return Some(AptProgress {
            percent: Some(prev_percent.clamp(8, 12)),
            stage: Some(String::from("Updating package lists…")),
            error: None,
        });
    }
    if line.starts_with("Get:") {
        let next = if prev_percent < 12 { 14 } else { (prev_percent + 4).min(50) };
        let pct = parse_trailing_percent(line).map(|p| 10 + p * 40 / 100).unwrap_or(next);
        return Some(AptProgress {
            percent: Some(pct.max(prev_percent).min(52)),
            stage: Some(String::from("Downloading…")),
            error: None,
        });
    }
    if line.starts_with("Fetched ") {
        return Some(AptProgress {
            percent: Some(prev_percent.max(55)),
            stage: Some(String::from("Download complete")),
            error: None,
        });
    }
    if line.starts_with("Building dependency tree") || line.starts_with("Reading state information") {
        let pct = if kind == JobKind::Install { 12 } else { 15 };
        return Some(AptProgress {
            percent: Some(prev_percent.max(pct)),
            stage: Some(String::from("Resolving dependencies…")),
            error: None,
        });
    }
    if line.starts_with("Need to get ") || line.starts_with("The following NEW packages will be installed") {
        return Some(AptProgress {
            percent: Some(prev_percent.max(15)),
            stage: Some(String::from("Preparing download…")),
            error: None,
        });
    }
    if let Some(rest) = line.strip_prefix("Unpacking ") {
        let pkg = rest.split_whitespace().next().unwrap_or("packages");
        let next = if prev_percent < 58 { 58 } else { (prev_percent + 3).min(82) };
        return Some(AptProgress { percent: Some(next), stage: Some(format!("Unpacking {pkg}…")), error: None });
    }
    if let Some(rest) = line.strip_prefix("Setting up ") {
        let pkg = rest.split_whitespace().next().unwrap_or("packages");
        let next = if prev_percent < 84 { 84 } else { (prev_percent + 2).min(98) };
        return Some(AptProgress { percent: Some(next), stage: Some(format!("Configuring {pkg}…")), error: None });
    }
    if let Some(rest) = line.strip_prefix("Removing ") {
        let pkg = rest.split_whitespace().next().unwrap_or("packages");
        let next = if prev_percent < 20 { 20 } else { (prev_percent + 4).min(80) };
        return Some(AptProgress { percent: Some(next), stage: Some(format!("Removing {pkg}…")), error: None });
    }
    if line.starts_with("Purging configuration files") {
        return Some(AptProgress {
            percent: Some(prev_percent.max(85)),
            stage: Some(String::from("Cleaning up…")),
            error: None,
        });
    }
    if line.starts_with("Processing triggers for ") {
        return Some(AptProgress {
            percent: Some(prev_percent.max(96)),
            stage: Some(String::from("Finalizing…")),
            error: None,
        });
    }

    None
}

fn parse_trailing_percent(line: &str) -> Option<u8> {
    let pct_pos = line.rfind('%')?;
    let before = &line[..pct_pos];
    let digits_start = before.rfind(|c: char| !c.is_ascii_digit()).map_or(0, |i| i + 1);
    let val = before[digits_start..].parse::<u8>().ok()?;
    (val <= 100).then_some(val)
}

/// Convert a raw apt exit code and error line into an actionable message for the UI.
pub fn classify_apt_error(exit_code: i32, last_error: Option<&str>, kind: JobKind) -> String {
    let raw = last_error.unwrap_or("").trim();
    let lower = raw.to_ascii_lowercase();
    if lower.contains("no space left on device") || lower.contains("enough free space") {
        return String::from("Disk full — free space and retry");
    }
    if lower.contains("temporary failure resolving")
        || lower.contains("could not resolve")
        || lower.contains("failed to fetch")
        || lower.contains("network is unreachable")
        || lower.contains("unable to connect")
    {
        return String::from("Network offline — check connection and retry");
    }
    if lower.contains("could not get lock") || lower.contains("is locked by another process") {
        return String::from("Package manager busy — retry in a moment");
    }
    if lower.contains("unable to locate package") {
        return String::from("Package not found in apt sources — check network and retry");
    }
    if lower.contains("apt-get: not found") {
        return String::from("apt-get not available on this system image");
    }
    if !raw.is_empty() {
        return raw.to_string();
    }
    let verb = if kind == JobKind::Install { "Install" } else { "Removal" };
    format!("{verb} failed (exit code {exit_code})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use poly_session::catalog::{plan_install_with_media, plan_remove};

    #[test]
    fn parses_apt_download_unpack_configure_remove_and_error_lines() {
        let p = parse_apt_line("Hit:1 http://deb.debian.org/debian trixie InRelease", JobKind::Install, 0).unwrap();
        assert_eq!(p.percent, Some(8));
        assert_eq!(p.stage.as_deref(), Some("Updating package lists…"));

        let p = parse_apt_line("Reading package lists... Done", JobKind::Install, 0).unwrap();
        assert_eq!(p.percent, Some(5));
        assert_eq!(p.stage.as_deref(), Some("Reading package lists…"));

        let p = parse_apt_line(
            "Get:1 http://deb.debian.org/debian trixie/main amd64 weston 14.0.0 [1500 kB]",
            JobKind::Install,
            8,
        )
        .unwrap();
        assert!(p.percent.unwrap() >= 14 && p.percent.unwrap() <= 50);
        assert_eq!(p.stage.as_deref(), Some("Downloading…"));

        let p = parse_apt_line("Fetched 15.2 MB in 4s (3800 kB/s)", JobKind::Install, 40).unwrap();
        assert_eq!(p.percent, Some(55));
        assert_eq!(p.stage.as_deref(), Some("Download complete"));

        let p = parse_apt_line("Unpacking weston (14.0.0-1) ...", JobKind::Install, 55).unwrap();
        assert_eq!(p.percent, Some(58));
        assert_eq!(p.stage.as_deref(), Some("Unpacking weston…"));

        let p = parse_apt_line("Setting up weston (14.0.0-1) ...", JobKind::Install, 58).unwrap();
        assert_eq!(p.percent, Some(84));
        assert_eq!(p.stage.as_deref(), Some("Configuring weston…"));

        let p = parse_apt_line("Processing triggers for man-db (2.13.0-1) ...", JobKind::Install, 84).unwrap();
        assert_eq!(p.percent, Some(96));
        assert_eq!(p.stage.as_deref(), Some("Finalizing…"));

        let p = parse_apt_line("Removing weston (14.0.0-1) ...", JobKind::Remove, 15).unwrap();
        assert_eq!(p.percent, Some(20));
        assert_eq!(p.stage.as_deref(), Some("Removing weston…"));

        let err = parse_apt_line("E: Unable to locate package weston", JobKind::Install, 12).unwrap();
        assert_eq!(err.error.as_deref(), Some("Unable to locate package weston"));

        let err = parse_apt_line("Err:1 http://deb.debian.org/debian trixie InRelease", JobKind::Install, 8).unwrap();
        assert!(err.error.is_some());

        // Ignores blank/noise lines.
        assert!(parse_apt_line("   ", JobKind::Install, 0).is_none());
        assert!(parse_apt_line("Summary: 0 upgraded, 1 newly installed", JobKind::Install, 0).is_none());
    }

    #[test]
    fn classifies_common_apt_errors_actionably() {
        assert_eq!(
            classify_apt_error(100, Some("Temporary failure resolving 'snapshot.debian.org'"), JobKind::Install),
            "Network offline — check connection and retry"
        );
        assert_eq!(
            classify_apt_error(
                100,
                Some("You don't have enough free space in /var/cache/apt/archives/."),
                JobKind::Install
            ),
            "Disk full — free space and retry"
        );
        assert_eq!(
            classify_apt_error(100, Some("Could not get lock /var/lib/dpkg/lock-frontend"), JobKind::Install),
            "Package manager busy — retry in a moment"
        );
        assert_eq!(
            classify_apt_error(100, Some("Unable to locate package weston"), JobKind::Install),
            "Package not found in apt sources — check network and retry"
        );
        assert_eq!(classify_apt_error(2, None, JobKind::Remove), "Removal failed (exit code 2)");
    }

    #[test]
    fn builds_online_offline_and_remove_apt_commands() {
        let online = plan_install_with_media("weston", DesktopState::NotInstalled, &[]).unwrap();
        let argv = build_apt_command(&online, JobKind::Install);
        assert_eq!(argv[0], "/bin/sh");
        assert_eq!(argv[1], "-c");
        assert!(argv[2].contains("/usr/bin/apt-get update && /usr/bin/apt-get"));
        assert!(argv[2].contains("DPkg::Lock::Timeout=30"));
        assert!(argv[2].contains("weston"));

        let offline = plan_install_with_media("weston", DesktopState::NotInstalled, &["weston"]).unwrap();
        let argv = build_apt_command(&offline, JobKind::Install);
        assert_eq!(argv[0], "/usr/bin/apt-get");
        assert!(argv.contains(&String::from("--no-download")));

        let remove = plan_remove("weston", DesktopState::Installed).unwrap();
        let argv = build_apt_command(&remove, JobKind::Remove);
        assert_eq!(argv[0], "/usr/bin/apt-get");
        assert!(argv.contains(&String::from("remove")));
        assert!(argv.contains(&String::from("--auto-remove")));
    }

    #[test]
    fn take_lines_splits_on_lf_and_cr() {
        let mut buf = b"Get:1 foo\rGet:2 bar\nUnpacking".to_vec();
        let lines = take_lines(&mut buf);
        assert_eq!(lines, ["Get:1 foo", "Get:2 bar"]);
        assert_eq!(buf, b"Unpacking");
    }
}
