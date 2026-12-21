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

/// Stateful tracker for a single `apt-get` install/remove run.
///
/// Captures the planned package count from apt's summary line
/// (`"0 upgraded, N newly installed, M to remove..."`) so progress smoothly
/// ticks across download (`10..55%`), unpack (`55..80%`), configure (`80..98%`),
/// or removal (`10..92%`) with live `N/Total · <package>` labels instead of
/// stalling at a fixed cap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AptProgressTracker {
    pub kind: JobKind,
    pub percent: u8,
    pub total_packages: Option<u32>,
    pub downloaded: u32,
    pub unpacked: u32,
    pub configured: u32,
    pub removed: u32,
    pub download_size: Option<String>,
}

impl AptProgressTracker {
    pub fn new(kind: JobKind) -> Self {
        Self {
            kind,
            percent: 0,
            total_packages: None,
            downloaded: 0,
            unpacked: 0,
            configured: 0,
            removed: 0,
            download_size: None,
        }
    }

    /// Feed one trimmed line of `apt-get` / `dpkg` output and return any
    /// progress or error update.
    pub fn feed(&mut self, line: &str) -> Option<AptProgress> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }

        // Parse package count summary, e.g.:
        // "0 upgraded, 287 newly installed, 0 to remove and 0 not upgraded."
        if let Some(total) = parse_package_summary_count(line, self.kind) {
            self.total_packages = Some(total);
            let stage = match self.kind {
                JobKind::Install => format!("Installing {total} packages…"),
                JobKind::Remove => format!("Removing {total} packages…"),
            };
            self.percent = self.percent.max(12);
            return Some(AptProgress { percent: Some(self.percent), stage: Some(stage), error: None });
        }

        // Parse "Need to get 184 MB of archives." / "Need to get 0 B/184 MB of archives."
        if let Some(size) = parse_need_to_get_size(line) {
            self.download_size = Some(size.clone());
            self.percent = self.percent.max(12);
            let stage = match self.total_packages {
                Some(total) => format!("Downloading {total} packages ({size})…"),
                None => format!("Downloading {size}…"),
            };
            return Some(AptProgress { percent: Some(self.percent), stage: Some(stage), error: None });
        }

        // Machine-readable APT::Status-Fd lines if ever present.
        if let Some(rest) = line.strip_prefix("pmstatus:") {
            let mut parts = rest.splitn(3, ':');
            let _pkg = parts.next();
            let pct = parts.next().and_then(|s| s.parse::<f32>().ok()).map(|v| v.clamp(0.0, 100.0) as u8);
            let stage = parts.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            if let Some(p) = pct {
                self.percent = self.percent.max(p);
            }
            return Some(AptProgress { percent: pct.map(|_| self.percent), stage, error: None });
        }
        if let Some(rest) = line.strip_prefix("dlstatus:") {
            let mut parts = rest.splitn(3, ':');
            let _n = parts.next();
            let pct = parts.next().and_then(|s| s.parse::<f32>().ok()).map(|v| (v.clamp(0.0, 100.0) * 0.55) as u8);
            if let Some(p) = pct {
                self.percent = self.percent.max(p);
            }
            return Some(AptProgress {
                percent: pct.map(|_| self.percent),
                stage: Some(String::from("Downloading…")),
                error: None,
            });
        }

        // Error lines take priority so we preserve the exact cause.
        if let Some(err) = line.strip_prefix("E: ") {
            return Some(AptProgress { percent: None, stage: None, error: Some(err.trim().to_string()) });
        }
        if line.starts_with("dpkg: error") || line.starts_with("Err:") || line.contains("No space left on device") {
            return Some(AptProgress { percent: None, stage: None, error: Some(line.to_string()) });
        }

        if line.starts_with("Reading package lists") {
            self.percent = self.percent.max(5);
            return Some(AptProgress {
                percent: Some(self.percent),
                stage: Some(String::from("Reading package lists…")),
                error: None,
            });
        }
        if line.starts_with("Hit:") || line.starts_with("Ign:") {
            self.percent = self.percent.clamp(8, 12);
            return Some(AptProgress {
                percent: Some(self.percent),
                stage: Some(String::from("Updating package lists…")),
                error: None,
            });
        }
        if line.starts_with("Get:") {
            // Ignore `apt-get update` metadata fetches (InRelease, Packages, etc.) for package counts.
            if is_apt_index_fetch(line) {
                self.percent = self.percent.clamp(8, 12);
                return Some(AptProgress {
                    percent: Some(self.percent),
                    stage: Some(String::from("Updating package lists…")),
                    error: None,
                });
            }
            if let Some((idx, pkg)) = parse_get_line(line) {
                self.downloaded = self.downloaded.max(idx);
                let pct = if let Some(p) = parse_trailing_percent(line) {
                    10 + (p as u32 * 45 / 100) as u8
                } else if let Some(total) = self.total_packages.filter(|&t| t > 0) {
                    let done = self.downloaded.min(total);
                    (10 + (done * 44) / total) as u8
                } else {
                    // Smooth asymptotic curve in 12..54% when total isn't known yet.
                    (12 + (self.downloaded * 42) / (self.downloaded + 45)) as u8
                };
                self.percent = self.percent.max(pct).min(54);
                let stage = match (self.total_packages, pkg) {
                    (Some(total), Some(name)) => format!("Downloading {}/{total} · {name}", self.downloaded.min(total)),
                    (Some(total), None) => format!("Downloading {}/{total}…", self.downloaded.min(total)),
                    (None, Some(name)) => format!("Downloading #{} · {name}", self.downloaded),
                    (None, None) => format!("Downloading #{}…", self.downloaded),
                };
                return Some(AptProgress { percent: Some(self.percent), stage: Some(stage), error: None });
            }
            let next = if self.percent < 12 { 14 } else { (self.percent + 2).min(54) };
            self.percent = self.percent.max(next);
            return Some(AptProgress {
                percent: Some(self.percent),
                stage: Some(String::from("Downloading…")),
                error: None,
            });
        }
        if line.starts_with("Fetched ") {
            if self.downloaded == 0 && self.total_packages.is_none() {
                // End of `apt-get update` index fetch.
                self.percent = self.percent.max(10);
                return Some(AptProgress {
                    percent: Some(self.percent),
                    stage: Some(String::from("Package lists updated")),
                    error: None,
                });
            }
            self.percent = self.percent.max(55);
            return Some(AptProgress {
                percent: Some(self.percent),
                stage: Some(String::from("Download complete · unpacking…")),
                error: None,
            });
        }
        if line.starts_with("Building dependency tree") || line.starts_with("Reading state information") {
            let pct = if self.kind == JobKind::Install { 11 } else { 12 };
            self.percent = self.percent.max(pct);
            return Some(AptProgress {
                percent: Some(self.percent),
                stage: Some(String::from("Resolving dependencies…")),
                error: None,
            });
        }
        if line.starts_with("The following NEW packages will be installed") {
            self.percent = self.percent.max(12);
            return Some(AptProgress {
                percent: Some(self.percent),
                stage: Some(String::from("Preparing download…")),
                error: None,
            });
        }
        if let Some(rest) = line.strip_prefix("Unpacking ") {
            let pkg = clean_pkg_name(rest.split_whitespace().next().unwrap_or("packages"));
            self.unpacked = self.unpacked.saturating_add(1);
            let pct = if let Some(total) = self.total_packages.filter(|&t| t > 0) {
                (55 + (self.unpacked.min(total) * 25) / total) as u8
            } else if self.percent < 58 {
                58
            } else {
                (self.percent + 1).min(80)
            };
            self.percent = self.percent.max(pct).min(80);
            let stage = match self.total_packages {
                Some(total) => format!("Unpacking {}/{total} · {pkg}", self.unpacked.min(total)),
                None => format!("Unpacking {pkg}…"),
            };
            return Some(AptProgress { percent: Some(self.percent), stage: Some(stage), error: None });
        }
        if let Some(rest) = line.strip_prefix("Setting up ") {
            let pkg = clean_pkg_name(rest.split_whitespace().next().unwrap_or("packages"));
            self.configured = self.configured.saturating_add(1);
            let pct = if let Some(total) = self.total_packages.filter(|&t| t > 0) {
                (80 + (self.configured.min(total) * 18) / total) as u8
            } else if self.percent < 84 {
                84
            } else {
                (self.percent + 1).min(98)
            };
            self.percent = self.percent.max(pct).min(98);
            let stage = match self.total_packages {
                Some(total) => format!("Configuring {}/{total} · {pkg}", self.configured.min(total)),
                None => format!("Configuring {pkg}…"),
            };
            return Some(AptProgress { percent: Some(self.percent), stage: Some(stage), error: None });
        }
        if let Some(rest) = line.strip_prefix("Removing ") {
            let pkg = clean_pkg_name(rest.split_whitespace().next().unwrap_or("packages"));
            self.removed = self.removed.saturating_add(1);
            let pct = if let Some(total) = self.total_packages.filter(|&t| t > 0) {
                (12 + (self.removed.min(total) * 80) / total) as u8
            } else if self.percent < 20 {
                20
            } else {
                (self.percent + 2).min(88)
            };
            self.percent = self.percent.max(pct).min(92);
            let stage = match self.total_packages {
                Some(total) => format!("Removing {}/{total} · {pkg}", self.removed.min(total)),
                None => format!("Removing {pkg}…"),
            };
            return Some(AptProgress { percent: Some(self.percent), stage: Some(stage), error: None });
        }
        if line.starts_with("Purging configuration files") {
            self.percent = self.percent.max(92);
            return Some(AptProgress {
                percent: Some(self.percent),
                stage: Some(String::from("Cleaning up…")),
                error: None,
            });
        }
        if let Some(rest) = line.strip_prefix("Processing triggers for ") {
            let pkg = clean_pkg_name(rest.split_whitespace().next().unwrap_or("system"));
            self.percent = self.percent.max(98);
            return Some(AptProgress {
                percent: Some(self.percent),
                stage: Some(format!("Finalizing · {pkg}")),
                error: None,
            });
        }

        None
    }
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
    pub tracker: AptProgressTracker,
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
#[cfg(test)]
pub fn parse_apt_line(line: &str, kind: JobKind, prev_percent: u8) -> Option<AptProgress> {
    let mut tracker = AptProgressTracker::new(kind);
    tracker.percent = prev_percent;
    if line.trim_start().starts_with("Fetched ") {
        // Single-line helper assumes package downloads occurred before `Fetched`.
        tracker.downloaded = 1;
    }
    tracker.feed(line)
}

fn parse_trailing_percent(line: &str) -> Option<u8> {
    let pct_pos = line.rfind('%')?;
    let before = &line[..pct_pos];
    let digits_start = before.rfind(|c: char| !c.is_ascii_digit()).map_or(0, |i| i + 1);
    let val = before[digits_start..].parse::<u8>().ok()?;
    (val <= 100).then_some(val)
}

/// Strip `:amd64` / `:all` architecture suffix from a dpkg package token.
fn clean_pkg_name(raw: &str) -> &str {
    raw.split(':').next().unwrap_or(raw)
}

/// Parse `"0 upgraded, 287 newly installed, 0 to remove and 0 not upgraded."`
/// (ignoring lines that start with `"Summary:"`).
fn parse_package_summary_count(line: &str, kind: JobKind) -> Option<u32> {
    if line.starts_with("Summary:") {
        return None;
    }
    let key = match kind {
        JobKind::Install => " newly installed",
        JobKind::Remove => " to remove",
    };
    let pos = line.find(key)?;
    let before = line[..pos].trim_end();
    let num_str = before.rsplit(|c: char| !c.is_ascii_digit()).next()?;
    let n = num_str.parse::<u32>().ok()?;
    (n > 0).then_some(n)
}

/// Parse `"Need to get 184 MB of archives."` or `"Need to get 12.4 MB/184 MB of archives."`.
fn parse_need_to_get_size(line: &str) -> Option<String> {
    let rest = line.strip_prefix("Need to get ")?;
    let end = rest.find(" of archives")?;
    let raw = rest[..end].trim();
    if raw.is_empty() {
        return None;
    }
    let size = raw.rsplit('/').next().unwrap_or(raw).trim();
    (!size.is_empty()).then(|| size.to_string())
}

/// True when a `Get:` line is fetching apt repository metadata (`InRelease`,
/// `Packages`, `Translation-*`, etc.) rather than a `.deb` package.
fn is_apt_index_fetch(line: &str) -> bool {
    line.contains(" InRelease")
        || line.contains(" Release")
        || line.contains(" Packages")
        || line.contains(" Translation-")
        || line.contains(" Contents-")
}

/// Parse `"Get:124 https://... trixie/main amd64 libkf6breezeicons6 amd64 6.13.0-3 [2924 kB]"`
/// into `(124, Some("libkf6breezeicons6"))`.
fn parse_get_line(line: &str) -> Option<(u32, Option<&str>)> {
    let rest = line.strip_prefix("Get:")?;
    let mut tokens = rest.split_whitespace();
    let idx = tokens.next()?.parse::<u32>().ok()?;
    let _url = tokens.next()?;
    let _suite = tokens.next();
    let fourth = tokens.next();
    let fifth = tokens.next();
    // Standard Debian apt format:
    //   Get:124 <url> <suite/comp> <arch> <pkg> <arch2> <ver> [size]
    // Older/minimal format without leading arch:
    //   Get:124 <url> <suite/comp> <pkg> <ver> [size]
    let pkg = match (fourth, fifth) {
        (Some("amd64" | "arm64" | "all" | "i386"), Some(p)) => Some(clean_pkg_name(p)),
        (Some(p), _) if !p.starts_with('[') => Some(clean_pkg_name(p)),
        _ => None,
    };
    Some((idx, pkg))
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
        assert!(p.percent.unwrap() >= 12 && p.percent.unwrap() <= 54);
        assert_eq!(p.stage.as_deref(), Some("Downloading #1 · weston"));

        let p = parse_apt_line("Fetched 15.2 MB in 4s (3800 kB/s)", JobKind::Install, 40).unwrap();
        assert_eq!(p.percent, Some(55));
        assert_eq!(p.stage.as_deref(), Some("Download complete · unpacking…"));

        let p = parse_apt_line("Unpacking weston (14.0.0-1) ...", JobKind::Install, 55).unwrap();
        assert_eq!(p.percent, Some(58));
        assert_eq!(p.stage.as_deref(), Some("Unpacking weston…"));

        let p = parse_apt_line("Setting up weston (14.0.0-1) ...", JobKind::Install, 58).unwrap();
        assert_eq!(p.percent, Some(84));
        assert_eq!(p.stage.as_deref(), Some("Configuring weston…"));

        let p = parse_apt_line("Processing triggers for man-db (2.13.0-1) ...", JobKind::Install, 84).unwrap();
        assert_eq!(p.percent, Some(98));
        assert_eq!(p.stage.as_deref(), Some("Finalizing · man-db"));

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
    fn tracker_reports_smooth_package_counts_and_names_without_stalling() {
        let mut t = AptProgressTracker::new(JobKind::Install);
        // apt-get update metadata should stay in 8..12% and not trip download completion.
        let p = t.feed("Get:1 https://snapshot.debian.org/archive/debian trixie InRelease [140 kB]").unwrap();
        assert!(p.percent.unwrap() <= 12);
        let p = t.feed("Fetched 140 kB in 1s (140 kB/s)").unwrap();
        assert_eq!(p.percent, Some(10));

        // apt-get install summary announces 200 packages and total archive size.
        let p = t.feed("0 upgraded, 200 newly installed, 0 to remove and 0 not upgraded.").unwrap();
        assert_eq!(t.total_packages, Some(200));
        assert_eq!(p.stage.as_deref(), Some("Installing 200 packages…"));

        let p = t.feed("Need to get 184 MB of archives.").unwrap();
        assert_eq!(p.stage.as_deref(), Some("Downloading 200 packages (184 MB)…"));

        // Package downloads climb smoothly across 10..54% with live package name & index.
        let p1 = t
            .feed(
                "Get:50 https://snapshot.debian.org/archive/debian trixie/main amd64 libqt6gui6 amd64 6.8.2 [3151 kB]",
            )
            .unwrap();
        assert_eq!(p1.stage.as_deref(), Some("Downloading 50/200 · libqt6gui6"));
        let p2 = t
            .feed(
                "Get:124 https://snapshot.debian.org/archive/debian trixie/main amd64 libkf6breezeicons6 amd64 6.13.0-3 [2924 kB]",
            )
            .unwrap();
        assert_eq!(p2.stage.as_deref(), Some("Downloading 124/200 · libkf6breezeicons6"));
        let p3 = t
            .feed("Get:200 https://snapshot.debian.org/archive/debian trixie/main amd64 plasma-desktop amd64 6.3.4 [10 MB]")
            .unwrap();
        assert_eq!(p3.stage.as_deref(), Some("Downloading 200/200 · plasma-desktop"));
        assert!(p1.percent.unwrap() < p2.percent.unwrap() && p2.percent.unwrap() < p3.percent.unwrap());
        assert_eq!(p3.percent, Some(54));

        // Fetched moves to 55%, unpacking climbs 55..80%, configuring climbs 80..98%.
        let pf = t.feed("Fetched 184 MB in 42s (4380 kB/s)").unwrap();
        assert_eq!(pf.percent, Some(55));

        let pu = t.feed("Unpacking libqt6gui6:amd64 (6.8.2) ...").unwrap();
        assert_eq!(pu.stage.as_deref(), Some("Unpacking 1/200 · libqt6gui6"));
        assert!(pu.percent.unwrap() >= 55 && pu.percent.unwrap() <= 80);

        let ps = t.feed("Setting up plasma-desktop (6.3.4) ...").unwrap();
        assert_eq!(ps.stage.as_deref(), Some("Configuring 1/200 · plasma-desktop"));
        assert!(ps.percent.unwrap() >= 80 && ps.percent.unwrap() <= 98);

        let pt = t.feed("Processing triggers for man-db (2.13.0-1) ...").unwrap();
        assert_eq!(pt.percent, Some(98));
        assert_eq!(pt.stage.as_deref(), Some("Finalizing · man-db"));
    }

    #[test]
    fn take_lines_splits_on_lf_and_cr() {
        let mut buf = b"Get:1 foo\rGet:2 bar\nUnpacking".to_vec();
        let lines = take_lines(&mut buf);
        assert_eq!(lines, ["Get:1 foo", "Get:2 bar"]);
        assert_eq!(buf, b"Unpacking");
    }
}
