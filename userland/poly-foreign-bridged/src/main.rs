//! Thin cross-platform entry point for `poly-foreign-bridged`.
//!
//! All daemon state, event dispatching, launcher syncing, and live
//! desktop-switch reconnect orchestration live in `lib.rs` so the crate builds
//! and tests cleanly on both Windows and Linux hosts.

use poly_dbus::message::Message;
use poly_foreign_bridge::dbus_bridge::{NotificationCallback, TrayEvent};
use poly_foreign_bridge::launcher_sync::DEFAULT_INSTALLER_BIN;
use poly_foreign_bridge::wayland_bridge::{ForeignInputEvent, WaylandCommand};
use poly_foreign_bridged::{APPLICATIONS_DIR_REL, BridgeDaemon, BridgeDaemonConfig, BridgeHost, DaemonEvent};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

struct StdBridgeHost {
    dry_run: bool,
}

impl StdBridgeHost {
    fn resolve(home: &str, rel_path: &str) -> PathBuf {
        PathBuf::from(home).join(rel_path)
    }
}

impl BridgeHost for StdBridgeHost {
    fn list_desktop_files(&self, home: &str) -> Vec<String> {
        let dir = Self::resolve(home, APPLICATIONS_DIR_REL);
        let Ok(read_dir) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("desktop")
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
            {
                names.push(name.to_string());
            }
        }
        names.sort();
        names
    }

    fn read_home_file(&self, home: &str, rel_path: &str) -> Option<String> {
        fs::read_to_string(Self::resolve(home, rel_path)).ok()
    }

    fn write_home_file(&mut self, home: &str, rel_path: &str, contents: &str) -> Result<(), String> {
        let target = Self::resolve(home, rel_path);
        if self.dry_run {
            println!("  [dry-run] write {} ({} bytes)", target.display(), contents.len());
            return Ok(());
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create_dir_all {}: {e}", parent.display()))?;
        }
        fs::write(&target, contents).map_err(|e| format!("write {}: {e}", target.display()))
    }

    fn remove_desktop_file(&mut self, home: &str, filename: &str) -> Result<(), String> {
        let target = Self::resolve(home, APPLICATIONS_DIR_REL).join(filename);
        if self.dry_run {
            println!("  [dry-run] remove {}", target.display());
            return Ok(());
        }
        if target.exists() {
            fs::remove_file(&target).map_err(|e| format!("remove {}: {e}", target.display()))?;
        }
        Ok(())
    }

    fn emit_wayland_commands(&mut self, cmds: &[WaylandCommand]) {
        if self.dry_run {
            println!("  [dry-run] emitted {} Wayland commands", cmds.len());
        }
    }

    fn emit_dbus_messages(&mut self, msgs: &[Message]) {
        if self.dry_run {
            println!("  [dry-run] emitted {} D-Bus messages", msgs.len());
        }
    }

    fn deliver_input_event(&mut self, _event: &ForeignInputEvent) {}
    fn deliver_notification_callback(&mut self, _cb: &NotificationCallback) {}
    fn deliver_tray_event(&mut self, _event: &TrayEvent) {}
}

struct CliArgs {
    home: String,
    desktop: String,
    scale_percent: u32,
    installer_bin: String,
    dry_run: bool,
}

fn parse_args() -> Result<CliArgs, String> {
    let default_home = env::var("HOME").or_else(|_| env::var("USERPROFILE")).unwrap_or_else(|_| String::from("."));
    let mut home = default_home;
    let mut desktop = String::from("poly");
    let mut scale_percent = 100u32;
    let mut installer_bin = String::from(DEFAULT_INSTALLER_BIN);
    let mut dry_run = false;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--home" => home = args.next().ok_or_else(|| String::from("--home requires a path"))?,
            "--desktop" => desktop = args.next().ok_or_else(|| String::from("--desktop requires an id"))?,
            "--scale" => {
                let raw = args.next().ok_or_else(|| String::from("--scale requires a percentage"))?;
                scale_percent = raw.parse::<u32>().map_err(|_| format!("invalid scale percentage: {raw}"))?;
            }
            "--installer-bin" => {
                installer_bin = args.next().ok_or_else(|| String::from("--installer-bin requires a path"))?;
            }
            "--dry-run" => dry_run = true,
            "--help" | "-h" => {
                println!(
                    "poly-foreign-bridged — Poly foreign-desktop Wayland/D-Bus/XDG bridge daemon\n\
                     Usage: poly-foreign-bridged [--home DIR] [--desktop poly|gnome|plasma]\n\
                                                 [--scale PCT] [--installer-bin PATH] [--dry-run]"
                );
                return Err(String::new());
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(CliArgs { home, desktop, scale_percent, installer_bin, dry_run })
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(msg) if msg.is_empty() => return ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("poly-foreign-bridged: {msg}");
            return ExitCode::FAILURE;
        }
    };

    let mut config = BridgeDaemonConfig::new(args.home, args.desktop);
    config.initial_scale_percent = args.scale_percent;
    config.installer_bin = args.installer_bin;

    let mut host = StdBridgeHost { dry_run: args.dry_run };
    let mut daemon = BridgeDaemon::new(config);
    let processed = daemon.run_loop([DaemonEvent::Shutdown], &mut host);

    println!(
        "poly-foreign-bridged: active_desktop={} compositor={} scale={} events={processed}",
        daemon.active_desktop(),
        daemon.wayland.compositor().label(),
        daemon.wayland.scale(),
    );
    ExitCode::SUCCESS
}
