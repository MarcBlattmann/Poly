//! `poly-os-installer`: Poly's native lean 6-step OS Installer window
//! (roadmap Phase 12), styled in the Alpine Shell look on `poly-app` and
//! powered by the pure `poly-installer` state machine and install engine.
//!
//! Works like Windows Setup, asking only six things (zero telemetry, account,
//! or ad pages):
//! 1. Language & keyboard
//! 2. Disk
//! 3. User & password
//! 4. Desktop (Poly Desktop default, GNOME, KDE Plasma)
//! 5. Default browser (Chromium preinstalled default, Firefox, Google Chrome)
//! 6. Finish (summary, progress log, reboot into first boot auto-login)

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod view;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use poly_installer::{
    BackendError, BlockDeviceInfo, DesktopChoice, InstallLogEntry, InstallPlan, InstallReport, TargetBackend,
};
use view::{Host, SetupWizardApp};

/// Default `/usr/share/wayland-sessions/poly.desktop` content written by the
/// OS installer so `poly-greeter` always discovers Poly Desktop as default.
pub const POLY_WAYLAND_SESSION_DESKTOP: &str = "\
[Desktop Entry]
Type=Application
Name=Poly Desktop
Comment=Poly's native desktop environment
Exec=/bin/poly-compositor --desktop
DesktopNames=Poly
";

/// Minimal `/usr/share/wayland-sessions/gnome.desktop` entry written when GNOME
/// is selected side-by-side during installation.
pub const GNOME_WAYLAND_SESSION_DESKTOP: &str = "\
[Desktop Entry]
Type=Application
Name=GNOME
Comment=Minimal GNOME Wayland session
Exec=/usr/bin/gnome-session
TryExec=/usr/bin/gnome-session
DesktopNames=GNOME
";

/// Minimal `/usr/share/wayland-sessions/plasma.desktop` entry written when KDE
/// Plasma is selected side-by-side during installation.
pub const PLASMA_WAYLAND_SESSION_DESKTOP: &str = "\
[Desktop Entry]
Type=Application
Name=KDE Plasma
Comment=Minimal KDE Plasma Wayland session
Exec=/usr/bin/startplasma-wayland
TryExec=/usr/bin/startplasma-wayland
DesktopNames=KDE
";

/// Ensure `/usr/share/wayland-sessions/` on the target root contains
/// `poly.desktop` and an entry for every desktop chosen in `plan`.
pub fn ensure_wayland_session_entries<B: TargetBackend>(
    plan: &InstallPlan,
    backend: &mut B,
) -> Result<(), BackendError> {
    backend.create_dir("/usr/share/wayland-sessions", 0, 0, 0o755)?;
    backend.write_file("/usr/share/wayland-sessions/poly.desktop", POLY_WAYLAND_SESSION_DESKTOP.as_bytes(), 0o644)?;
    for &desktop in &plan.summary.desktops {
        match desktop {
            DesktopChoice::Poly => {}
            DesktopChoice::Gnome => {
                backend.write_file(
                    "/usr/share/wayland-sessions/gnome.desktop",
                    GNOME_WAYLAND_SESSION_DESKTOP.as_bytes(),
                    0o644,
                )?;
            }
            DesktopChoice::Plasma => {
                backend.write_file(
                    "/usr/share/wayland-sessions/plasma.desktop",
                    PLASMA_WAYLAND_SESSION_DESKTOP.as_bytes(),
                    0o644,
                )?;
            }
        }
    }
    Ok(())
}

/// Default window dimensions (logical pixels).
pub const WINDOW_SIZE: (i32, i32) = view::SIZE;
pub const WINDOW_MIN_SIZE: (i32, i32) = view::MIN_SIZE;

/// Placeholder live-system host used when running the wizard binary directly
/// before Phase 11's NVMe/UEFI target hooks are wired in.
#[derive(Debug, Default)]
pub struct LiveHost {
    reboot_requested: bool,
}

impl LiveHost {
    pub fn reboot_requested(&self) -> bool {
        self.reboot_requested
    }
}

impl Host for LiveHost {
    fn enumerate_disks(&mut self) -> Vec<BlockDeviceInfo> {
        Vec::new()
    }

    fn execute_install(
        &mut self,
        _plan: &InstallPlan,
        _on_progress: &mut dyn FnMut(&InstallLogEntry),
    ) -> Result<InstallReport, String> {
        Err(String::from("Direct disk installation requires Phase 11 UEFI/block device backend."))
    }

    fn reboot(&mut self) {
        self.reboot_requested = true;
    }
}

/// Entry point for the native Poly OS installer program (`/bin/poly-os-installer`).
pub fn main() -> i32 {
    let host = Box::new(LiveHost::default());
    let mut app = SetupWizardApp::new(host);
    poly_app::run(&mut app, "Install Poly", "poly-os-installer", WINDOW_SIZE, WINDOW_MIN_SIZE)
}

#[cfg(test)]
mod tests;
