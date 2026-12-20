//! Alpine Shell-styled 6-step OS Installer window built on `poly-app`.
//!
//! Layout follows Poly's Settings window (`poly_app::ui`):
//! - 40 px header bar (title + step progress pill)
//! - 224 px sidebar listing strictly the 6 steps (no telemetry, account, or ad pages)
//! - Surface-1 page card with step title, subtitle, focused controls, inline
//!   validation feedback, and footer navigation (Back / Next or Install / Reboot)
//!
//! All system interaction goes through [`Host`], so the full 6-step wizard UI
//! is tested on the host against a fake host and `MemoryFramebuffer`.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use poly_app::ui::{CARD_RADIUS, DENSE, DENSE_MEDIUM, FIELD_RADIUS, HEADER, SIDEBAR, SMALL, TITLE};
use poly_app::{App, AppEvent, BTN_LEFT, Cx, Ui};
use poly_input::key::Key;
use poly_installer::{
    BlockDeviceInfo, BrowserChoice, DesktopChoice, InstallLogEntry, InstallPlan, InstallReport, InstallerStep,
    InstallerWizard, KEYBOARDS, LOCALES, PasswordStrength,
};
use poly_shell::icons::{Icon, lucide};
use poly_shell::theme::pal;
use poly_wayland::compose::{Framebuffer, Rect};

/// Default and minimum logical window sizes.
pub const SIZE: (i32, i32) = (860, 560);
pub const MIN_SIZE: (i32, i32) = (720, 480);

const PAGE_PAD: i32 = 28;
const FOOTER_H: i32 = 60;
const BUTTON_H: i32 = 34;
const BUTTON_W: i32 = 116;
const ROW_H: i32 = 36;
const CARD_H: i32 = 54;

/// System backend hooks consumed by [`SetupWizardApp`].
pub trait Host {
    /// Enumerate available block devices for step 2.
    fn enumerate_disks(&mut self) -> Vec<BlockDeviceInfo>;
    /// Execute a validated installation plan and stream progress events.
    fn execute_install(
        &mut self,
        plan: &InstallPlan,
        on_progress: &mut dyn FnMut(&InstallLogEntry),
    ) -> Result<InstallReport, String>;
    /// Reboot into the freshly installed system.
    fn reboot(&mut self);
}

/// Active installation execution state on step 6.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallState {
    Review,
    Running,
    Done { reboot_ready: bool },
    Failed(String),
}

/// Text input field that currently holds keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextField {
    KeyboardTest,
    Timezone,
    Username,
    FullName,
    Password,
    PasswordConfirm,
    Hostname,
}

#[derive(Clone, Debug)]
enum Action {
    JumpStep(InstallerStep),
    Back,
    NextOrInstall,
    Reboot,
    SelectLocale(&'static str),
    SelectKeyboard(&'static str),
    SelectDisk(usize),
    ToggleWipeConfirm,
    FocusField(TextField),
    ToggleDesktop(DesktopChoice),
    SetPrimaryDesktop(DesktopChoice),
    SelectBrowser(BrowserChoice),
}

#[derive(Clone, Debug)]
struct Hit {
    rect: Rect,
    action: Action,
}

/// Interactive 6-step OS Installer window.
pub struct SetupWizardApp {
    pub wizard: InstallerWizard,
    pub state: InstallState,
    pub error: Option<String>,
    pub log: Vec<InstallLogEntry>,
    pub progress_pct: u8,
    pub focused: Option<TextField>,
    host: Box<dyn Host>,
    width: i32,
    height: i32,
    hover: Option<(i32, i32)>,
    hits: Vec<Hit>,
}

impl core::fmt::Debug for SetupWizardApp {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SetupWizardApp")
            .field("step", &self.wizard.step)
            .field("state", &self.state)
            .field("progress_pct", &self.progress_pct)
            .finish_non_exhaustive()
    }
}

impl SetupWizardApp {
    /// Create the wizard app and populate disks from `host`.
    pub fn new(mut host: Box<dyn Host>) -> Self {
        let disks = host.enumerate_disks();
        let wizard = InstallerWizard::with_devices(disks);
        SetupWizardApp {
            wizard,
            state: InstallState::Review,
            error: None,
            log: Vec::new(),
            progress_pct: 0,
            focused: Some(TextField::KeyboardTest),
            host,
            width: SIZE.0,
            height: SIZE.1,
            hover: None,
            hits: Vec::new(),
        }
    }

    /// Run installation synchronously via [`Host::execute_install`].
    pub fn start_install(&mut self) {
        if let Err(err) = self.wizard.validate_all() {
            self.error = Some(err.to_string());
            self.state = InstallState::Failed(err.to_string());
            return;
        }
        let salt = "PolyInstallSalt1";
        let plan = match InstallPlan::from_wizard_default(&self.wizard, salt) {
            Ok(p) => p,
            Err(err) => {
                self.error = Some(err.to_string());
                self.state = InstallState::Failed(err.to_string());
                return;
            }
        };
        self.error = None;
        self.log.clear();
        self.progress_pct = 0;
        self.state = InstallState::Running;
        let mut captured = Vec::new();
        let result = {
            let mut cb = |entry: &InstallLogEntry| {
                captured.push(entry.clone());
            };
            self.host.execute_install(&plan, &mut cb)
        };
        if let Some(last) = captured.last() {
            self.progress_pct = last.progress_pct;
        }
        self.log = captured;
        match result {
            Ok(report) => {
                self.progress_pct = 100;
                self.state = InstallState::Done { reboot_ready: report.reboot_ready };
            }
            Err(why) => {
                self.error = Some(why.clone());
                self.state = InstallState::Failed(why);
            }
        }
    }

    /// Click helper invoking the registered hit target at `(x, y)`.
    pub fn click_at(&mut self, x: i32, y: i32) {
        let Some(action) = self.hits.iter().rev().find(|h| h.rect.contains(x, y)).map(|h| h.action.clone()) else {
            return;
        };
        self.apply(action);
    }

    fn apply(&mut self, action: Action) {
        if matches!(self.state, InstallState::Running) {
            return;
        }
        match action {
            Action::JumpStep(step) => match self.wizard.jump_to(step) {
                Ok(_) => {
                    self.error = None;
                    self.reset_focus_for_step();
                }
                Err(e) => self.error = Some(e.to_string()),
            },
            Action::Back => {
                self.wizard.back();
                self.error = None;
                self.reset_focus_for_step();
            }
            Action::NextOrInstall => {
                if self.wizard.step == InstallerStep::Finish {
                    self.start_install();
                } else {
                    match self.wizard.next() {
                        Ok(_) => {
                            self.error = None;
                            self.reset_focus_for_step();
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
            }
            Action::Reboot => {
                if matches!(self.state, InstallState::Done { reboot_ready: true }) {
                    self.host.reboot();
                }
            }
            Action::SelectLocale(code) => {
                if let Err(e) = self.wizard.set_locale(code) {
                    self.error = Some(e.to_string());
                } else {
                    self.error = None;
                }
            }
            Action::SelectKeyboard(name) => {
                if let Err(e) = self.wizard.set_keyboard(name) {
                    self.error = Some(e.to_string());
                } else {
                    self.error = None;
                }
            }
            Action::SelectDisk(idx) => {
                if let Err(e) = self.wizard.select_disk(idx) {
                    self.error = Some(e.to_string());
                } else {
                    self.error = None;
                }
            }
            Action::ToggleWipeConfirm => {
                self.wizard.wipe_confirmed = !self.wizard.wipe_confirmed;
                self.error = None;
            }
            Action::FocusField(field) => {
                self.focused = Some(field);
            }
            Action::ToggleDesktop(desktop) => {
                self.wizard.toggle_desktop(desktop);
                self.error = None;
            }
            Action::SetPrimaryDesktop(desktop) => {
                self.wizard.set_primary_desktop(desktop);
                self.error = None;
            }
            Action::SelectBrowser(browser) => {
                self.wizard.browser = browser;
                self.error = None;
            }
        }
    }

    fn reset_focus_for_step(&mut self) {
        self.focused = match self.wizard.step {
            InstallerStep::LanguageKeyboard => Some(TextField::KeyboardTest),
            InstallerStep::UserAccount => Some(TextField::Username),
            _ => None,
        };
    }

    fn active_field_mut(&mut self) -> Option<&mut String> {
        let field = self.focused?;
        match field {
            TextField::KeyboardTest => Some(&mut self.wizard.keyboard_test_text),
            TextField::Timezone => Some(&mut self.wizard.timezone),
            TextField::Username => Some(&mut self.wizard.user.username),
            TextField::FullName => Some(&mut self.wizard.user.full_name),
            TextField::Password => Some(&mut self.wizard.user.password),
            TextField::PasswordConfirm => Some(&mut self.wizard.user.password_confirm),
            TextField::Hostname => Some(&mut self.wizard.user.hostname),
        }
    }

    fn cycle_focus(&mut self) {
        self.focused = match self.wizard.step {
            InstallerStep::LanguageKeyboard => match self.focused {
                Some(TextField::KeyboardTest) => Some(TextField::Timezone),
                _ => Some(TextField::KeyboardTest),
            },
            InstallerStep::UserAccount => match self.focused {
                Some(TextField::Username) => Some(TextField::FullName),
                Some(TextField::FullName) => Some(TextField::Password),
                Some(TextField::Password) => Some(TextField::PasswordConfirm),
                Some(TextField::PasswordConfirm) => Some(TextField::Hostname),
                _ => Some(TextField::Username),
            },
            _ => None,
        };
    }

    fn step_icon(step: InstallerStep) -> Icon {
        match step {
            InstallerStep::LanguageKeyboard => lucide::KEYBOARD,
            InstallerStep::Disk => lucide::HARD_DRIVE,
            InstallerStep::UserAccount => lucide::HOUSE,
            InstallerStep::Desktop => lucide::MONITOR,
            InstallerStep::Browser => lucide::APP_WINDOW,
            InstallerStep::Finish => lucide::CHECK,
        }
    }

    fn draw_header(&self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect) {
        ui.text(fb, clip, 20, 0, HEADER, self.width - 180, "Install Poly", DENSE_MEDIUM, pal().ink_primary);
        let badge = format!("Step {} of 6", self.wizard.step.number());
        let bw = ui.measure(&badge, SMALL) + 20;
        let br = Rect::new(self.width - bw - 16, 8, bw, HEADER - 16);
        ui.round(fb, clip, br, br.height / 2, pal().s2, 255);
        ui.border(fb, clip, br, br.height / 2, pal().line, 255);
        ui.text(fb, clip, br.x + 10, br.y, br.height, br.right(), &badge, SMALL, pal().quiet);
    }

    fn draw_sidebar(&mut self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect) {
        ui.eyebrow(fb, clip, 20, HEADER + 18, "SETUP");
        let mut y = HEADER + 44;
        for step in InstallerStep::ALL {
            let r = Rect::new(12, y, SIDEBAR - 24, ROW_H);
            let active = self.wizard.step == step;
            let hovered = self.hover.is_some_and(|(hx, hy)| r.contains(hx, hy));
            let reachable = step <= self.wizard.max_reached_step();
            ui.nav_row(fb, clip, r, Self::step_icon(step), step.title(), active, hovered && reachable);
            if reachable && !active {
                self.hits.push(Hit { rect: r, action: Action::JumpStep(step) });
            }
            y += ROW_H + 4;
        }
        // Honest no-telemetry note anchored at bottom of sidebar.
        ui.text(
            fb,
            clip,
            20,
            self.height - 44,
            24,
            SIDEBAR - 16,
            "No telemetry, ads, or accounts.",
            SMALL,
            pal().faint,
        );
    }

    fn draw_step_body(&mut self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect, page: Rect) {
        let x = page.x + PAGE_PAD;
        let w = page.width - PAGE_PAD * 2;
        let mut y = page.y + PAGE_PAD;

        ui.text(fb, clip, x, y, 28, x + w, self.wizard.step.title(), TITLE, pal().ink_primary);
        y += 30;
        ui.text(fb, clip, x, y, 20, x + w, self.wizard.step.subtitle(), DENSE, pal().quiet);
        y += 32;

        match self.wizard.step {
            InstallerStep::LanguageKeyboard => self.draw_language_keyboard(fb, ui, clip, x, y, w),
            InstallerStep::Disk => self.draw_disk(fb, ui, clip, x, y, w),
            InstallerStep::UserAccount => self.draw_user_account(fb, ui, clip, x, y, w),
            InstallerStep::Desktop => self.draw_desktop(fb, ui, clip, x, y, w),
            InstallerStep::Browser => self.draw_browser(fb, ui, clip, x, y, w),
            InstallerStep::Finish => self.draw_finish(fb, ui, clip, x, y, w),
        }

        if let Some(err) = &self.error {
            let ey = page.bottom() - FOOTER_H - 34;
            ui.text(fb, clip, x, ey, 22, x + w, err, SMALL, 0xFF6B6B);
        }
    }

    fn draw_language_keyboard(&mut self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect, x: i32, mut y: i32, w: i32) {
        let half = (w - 16) / 2;
        ui.text(fb, clip, x, y, 18, x + half, "Language & locale", SMALL, pal().faint);
        ui.text(fb, clip, x + half + 16, y, 18, x + w, "Keyboard layout", SMALL, pal().faint);
        y += 22;

        for (i, loc) in LOCALES.iter().take(5).enumerate() {
            let r = Rect::new(x, y + i as i32 * 34, half, 30);
            let selected = self.wizard.locale == loc.code;
            self.draw_option_pill(fb, ui, clip, r, loc.label, selected);
            self.hits.push(Hit { rect: r, action: Action::SelectLocale(loc.code) });
        }
        for (i, kb) in KEYBOARDS.iter().take(5).enumerate() {
            let r = Rect::new(x + half + 16, y + i as i32 * 34, half, 30);
            let selected = self.wizard.keyboard == kb.poly_name;
            self.draw_option_pill(fb, ui, clip, r, kb.label, selected);
            self.hits.push(Hit { rect: r, action: Action::SelectKeyboard(kb.poly_name) });
        }

        y += 5 * 34 + 14;
        self.draw_text_input(fb, ui, clip, Rect::new(x, y, half, 34), "Time zone", false, TextField::Timezone);
        self.draw_text_input(
            fb,
            ui,
            clip,
            Rect::new(x + half + 16, y, half, 34),
            "Test keyboard",
            false,
            TextField::KeyboardTest,
        );
    }

    fn draw_disk(&mut self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect, x: i32, mut y: i32, w: i32) {
        for (i, dev) in self.wizard.devices.iter().enumerate() {
            let r = Rect::new(x, y, w, CARD_H);
            let selected = self.wizard.selected_disk == Some(i);
            ui.round(fb, clip, r, FIELD_RADIUS, if selected { pal().s3 } else { pal().s2 }, 255);
            ui.border(fb, clip, r, FIELD_RADIUS, if selected { pal().ink_primary } else { pal().line }, 255);
            let status = if dev.is_install_medium {
                "Install medium (locked)"
            } else if !dev.eligible() {
                "Too small (min 8 GiB)"
            } else {
                "GPT: 512 MiB EFI + ext4 root"
            };
            let title = format!("{} — {} ({})", dev.path, dev.model, dev.size_gib_string());
            ui.text(fb, clip, r.x + 14, r.y + 8, 20, r.right() - 14, &title, DENSE_MEDIUM, pal().ink_primary);
            ui.text(fb, clip, r.x + 14, r.y + 28, 18, r.right() - 14, status, SMALL, pal().quiet);
            if dev.eligible() {
                self.hits.push(Hit { rect: r, action: Action::SelectDisk(i) });
            }
            y += CARD_H + 10;
        }
        if self.wizard.devices.is_empty() {
            ui.text(fb, clip, x, y, 22, x + w, "No disks detected.", DENSE, pal().quiet);
            return;
        }
        y += 8;
        let check = Rect::new(x, y, w, 32);
        let mark = if self.wizard.wipe_confirmed { "[x]" } else { "[ ]" };
        let label = format!("{mark} I confirm all data on the selected disk will be erased.");
        ui.round(fb, clip, check, FIELD_RADIUS, pal().s2, 255);
        ui.border(fb, clip, check, FIELD_RADIUS, pal().line, 255);
        ui.text(fb, clip, check.x + 12, check.y, check.height, check.right() - 12, &label, DENSE, pal().ink_primary);
        self.hits.push(Hit { rect: check, action: Action::ToggleWipeConfirm });
    }

    fn draw_user_account(&mut self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect, x: i32, mut y: i32, w: i32) {
        let half = (w - 16) / 2;
        self.draw_text_input(
            fb,
            ui,
            clip,
            Rect::new(x, y, half, 34),
            "Username (non-root)",
            false,
            TextField::Username,
        );
        self.draw_text_input(
            fb,
            ui,
            clip,
            Rect::new(x + half + 16, y, half, 34),
            "Full name",
            false,
            TextField::FullName,
        );
        y += 62;
        self.draw_text_input(
            fb,
            ui,
            clip,
            Rect::new(x, y, half, 34),
            "Password (min 8 chars)",
            true,
            TextField::Password,
        );
        self.draw_text_input(
            fb,
            ui,
            clip,
            Rect::new(x + half + 16, y, half, 34),
            "Confirm password",
            true,
            TextField::PasswordConfirm,
        );
        y += 62;
        self.draw_text_input(
            fb,
            ui,
            clip,
            Rect::new(x, y, half, 34),
            "Computer name (hostname)",
            false,
            TextField::Hostname,
        );
        let strength = match self.wizard.user.password_strength() {
            PasswordStrength::TooShort => "Too short",
            PasswordStrength::Weak => "Weak",
            PasswordStrength::Fair => "Fair",
            PasswordStrength::Strong => "Strong",
        };
        let home_hint = if self.wizard.user.username.is_empty() {
            format!("Password strength: {strength}")
        } else {
            format!(
                "Homes: {} | {} | {} ({strength})",
                self.wizard.user.linux_home(),
                self.wizard.user.windows_profile(),
                self.wizard.user.macos_home(),
            )
        };
        ui.text(fb, clip, x, y + 48, 20, x + w, &home_hint, SMALL, pal().quiet);
    }

    fn draw_desktop(&mut self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect, x: i32, mut y: i32, w: i32) {
        for desktop in DesktopChoice::ALL {
            let r = Rect::new(x, y, w, CARD_H + 8);
            let installed = self.wizard.selected_desktops.contains(&desktop);
            let primary = self.wizard.primary_desktop == desktop;
            ui.round(fb, clip, r, FIELD_RADIUS, if primary { pal().s3 } else { pal().s2 }, 255);
            ui.border(fb, clip, r, FIELD_RADIUS, if primary { pal().ink_primary } else { pal().line }, 255);
            let badge = if primary {
                "Default"
            } else if installed {
                "Installed"
            } else {
                "Add"
            };
            ui.text(
                fb,
                clip,
                r.x + 14,
                r.y + 9,
                20,
                r.right() - 190,
                desktop.display_name(),
                DENSE_MEDIUM,
                pal().ink_primary,
            );
            ui.text(fb, clip, r.x + 14, r.y + 31, 18, r.right() - 190, desktop.description(), SMALL, pal().quiet);
            let def_btn = Rect::new(r.right() - 170, r.y + 15, 76, 30);
            let tog_btn = Rect::new(r.right() - 86, r.y + 15, 72, 30);
            self.draw_option_pill(fb, ui, clip, def_btn, if primary { "Default" } else { "Set def." }, primary);
            self.draw_option_pill(fb, ui, clip, tog_btn, badge, installed);
            self.hits.push(Hit { rect: def_btn, action: Action::SetPrimaryDesktop(desktop) });
            self.hits.push(Hit { rect: tog_btn, action: Action::ToggleDesktop(desktop) });
            y += CARD_H + 20;
        }
        let est = format!(
            "Estimated extra download: {} MiB  |  Total disk footprint: {} MiB",
            self.wizard.extra_download_mib(),
            self.wizard.total_installed_mib()
        );
        ui.text(fb, clip, x, y + 4, 20, x + w, &est, SMALL, pal().quiet);
    }

    fn draw_browser(&mut self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect, x: i32, mut y: i32, w: i32) {
        for browser in BrowserChoice::ALL {
            let r = Rect::new(x, y, w, CARD_H + 6);
            let selected = self.wizard.browser == browser;
            ui.round(fb, clip, r, FIELD_RADIUS, if selected { pal().s3 } else { pal().s2 }, 255);
            ui.border(fb, clip, r, FIELD_RADIUS, if selected { pal().ink_primary } else { pal().line }, 255);
            ui.text(
                fb,
                clip,
                r.x + 14,
                r.y + 9,
                20,
                r.right() - 100,
                browser.display_name(),
                DENSE_MEDIUM,
                pal().ink_primary,
            );
            ui.text(fb, clip, r.x + 14, r.y + 30, 18, r.right() - 100, browser.description(), SMALL, pal().quiet);
            if selected {
                ui.text(fb, clip, r.right() - 80, r.y, r.height, r.right() - 14, "Selected", SMALL, pal().ink_primary);
            }
            self.hits.push(Hit { rect: r, action: Action::SelectBrowser(browser) });
            y += CARD_H + 18;
        }
    }

    fn draw_finish(&mut self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect, x: i32, mut y: i32, w: i32) {
        if let Ok(summary) = self.wizard.build_summary() {
            let desktops: Vec<&str> = summary.desktops.iter().map(|d| d.display_name()).collect();
            let rows = [
                (
                    "Language & keyboard",
                    format!("{} / {} ({})", summary.locale.code, summary.keyboard.label, summary.timezone),
                ),
                (
                    "Target disk",
                    format!(
                        "{} ({}) — GPT: 512 MiB EFI + ext4 root",
                        summary.disk.path,
                        summary.disk.size_gib_string()
                    ),
                ),
                ("User account", format!("{} ({}) — {}", summary.username, summary.full_name, summary.windows_profile)),
                ("Desktops", format!("{} (default: {})", desktops.join(", "), summary.primary_desktop.display_name())),
                ("Default browser", summary.browser.display_name().to_string()),
            ];
            for (k, v) in rows {
                ui.text(fb, clip, x, y, 22, x + 150, k, SMALL, pal().faint);
                ui.text(fb, clip, x + 156, y, 22, x + w, &v, DENSE, pal().ink_primary);
                y += 26;
            }
            y += 12;
        }

        // Progress bar.
        let bar = Rect::new(x, y, w, 10);
        ui.round(fb, clip, bar, 5, pal().s2, 255);
        let fill_w = (w as u64 * self.progress_pct as u64 / 100) as i32;
        if fill_w > 0 {
            ui.round(fb, clip, Rect::new(x, y, fill_w.max(6), 10), 5, pal().ink_primary, 255);
        }
        y += 20;

        // Tail of progress log.
        for entry in self.log.iter().rev().take(5).rev() {
            let line = format!("[{:>3}%] {}", entry.progress_pct, entry.message);
            ui.text(fb, clip, x, y, 18, x + w, &line, SMALL, pal().quiet);
            y += 20;
        }
    }

    fn draw_footer(&mut self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect, page: Rect) {
        let fy = page.bottom() - FOOTER_H;
        ui.fill(fb, clip, Rect::new(page.x + 1, fy, page.width - 1, 1), pal().line, 255);

        let back_r = Rect::new(page.x + PAGE_PAD, fy + (FOOTER_H - BUTTON_H) / 2, BUTTON_W, BUTTON_H);
        let can_back = self.wizard.step.prev().is_some() && !matches!(self.state, InstallState::Running);
        self.draw_button(fb, ui, clip, back_r, "Back", false, can_back);
        if can_back {
            self.hits.push(Hit { rect: back_r, action: Action::Back });
        }

        let next_r = Rect::new(page.right() - PAGE_PAD - BUTTON_W, fy + (FOOTER_H - BUTTON_H) / 2, BUTTON_W, BUTTON_H);
        match &self.state {
            InstallState::Done { reboot_ready: true } if self.wizard.step == InstallerStep::Finish => {
                self.draw_button(fb, ui, clip, next_r, "Reboot", true, true);
                self.hits.push(Hit { rect: next_r, action: Action::Reboot });
            }
            InstallState::Running => {
                self.draw_button(fb, ui, clip, next_r, "Installing...", true, false);
            }
            _ => {
                let label = if self.wizard.step == InstallerStep::Finish { "Install Poly" } else { "Next" };
                self.draw_button(fb, ui, clip, next_r, label, true, true);
                self.hits.push(Hit { rect: next_r, action: Action::NextOrInstall });
            }
        }
    }

    fn draw_option_pill(&self, fb: &mut dyn Framebuffer, ui: &Ui, clip: Rect, r: Rect, label: &str, selected: bool) {
        ui.round(fb, clip, r, FIELD_RADIUS, if selected { pal().s3 } else { pal().s2 }, 255);
        ui.border(fb, clip, r, FIELD_RADIUS, if selected { pal().ink_primary } else { pal().line }, 255);
        let text = ui.fit(label, SMALL, r.width - 16);
        ui.text(fb, clip, r.x + 10, r.y, r.height, r.right() - 8, &text, SMALL, pal().ink_primary);
    }

    fn field_value(&self, field: TextField) -> &str {
        match field {
            TextField::KeyboardTest => &self.wizard.keyboard_test_text,
            TextField::Timezone => &self.wizard.timezone,
            TextField::Username => &self.wizard.user.username,
            TextField::FullName => &self.wizard.user.full_name,
            TextField::Password => &self.wizard.user.password,
            TextField::PasswordConfirm => &self.wizard.user.password_confirm,
            TextField::Hostname => &self.wizard.user.hostname,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_input(
        &mut self,
        fb: &mut dyn Framebuffer,
        ui: &Ui,
        clip: Rect,
        r: Rect,
        label: &str,
        masked: bool,
        field: TextField,
    ) {
        ui.text(fb, clip, r.x, r.y - 20, 18, r.right(), label, SMALL, pal().faint);
        let focused = self.focused == Some(field);
        ui.field(fb, clip, r, focused);
        let value = self.field_value(field);
        let shown: String = if masked { value.chars().map(|_| '*').collect() } else { value.to_string() };
        let display = ui.fit(&shown, DENSE, r.width - 18);
        ui.text(fb, clip, r.x + 10, r.y, r.height, r.right() - 8, &display, DENSE, pal().ink_primary);
        self.hits.push(Hit { rect: r, action: Action::FocusField(field) });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_button(
        &self,
        fb: &mut dyn Framebuffer,
        ui: &Ui,
        clip: Rect,
        r: Rect,
        label: &str,
        primary: bool,
        enabled: bool,
    ) {
        let (bg, fg) = if primary && enabled {
            (pal().ink_primary, pal().on_solid)
        } else if enabled {
            (pal().s2, pal().ink_primary)
        } else {
            (pal().s2, pal().faint)
        };
        ui.round(fb, clip, r, CARD_RADIUS, bg, 255);
        if !primary {
            ui.border(fb, clip, r, CARD_RADIUS, pal().line, 255);
        }
        let tw = ui.measure(label, DENSE_MEDIUM);
        let tx = r.x + (r.width - tw) / 2;
        ui.text(fb, clip, tx, r.y, r.height, r.right(), label, DENSE_MEDIUM, fg);
    }
}

impl App for SetupWizardApp {
    fn event(&mut self, ev: AppEvent, cx: &mut Cx) {
        match ev {
            AppEvent::Resized { width, height, .. } => {
                self.width = width;
                self.height = height;
                cx.redraw();
            }
            AppEvent::Motion { x, y } => {
                self.hover = Some((x, y));
                cx.redraw();
            }
            AppEvent::Leave => {
                self.hover = None;
                cx.redraw();
            }
            AppEvent::Button { button: BTN_LEFT, pressed: true, x, y, .. } => {
                self.click_at(x, y);
                cx.redraw();
            }
            AppEvent::Key(k) if k.pressed => {
                match k.key {
                    Some(Key::Tab) => self.cycle_focus(),
                    Some(Key::Enter) => self.apply(Action::NextOrInstall),
                    Some(Key::Backspace) => {
                        if let Some(buf) = self.active_field_mut() {
                            buf.pop();
                        }
                    }
                    Some(Key::Escape) => {
                        self.apply(Action::Back);
                    }
                    _ => {
                        if let Some(ch) = k.ch
                            && !ch.is_control()
                            && let Some(buf) = self.active_field_mut()
                        {
                            buf.push(ch);
                        }
                    }
                }
                cx.redraw();
            }
            AppEvent::Theme => cx.redraw(),
            _ => {}
        }
    }

    fn draw(&mut self, fb: &mut dyn Framebuffer, ui: &Ui, _full: bool) -> Option<Vec<Rect>> {
        self.hits.clear();
        let page = Rect::new(SIDEBAR, HEADER, (self.width - SIDEBAR).max(100), (self.height - HEADER).max(100));
        let full_px = Rect::new(0, 0, fb.width() as i32, fb.height() as i32);
        ui.ground(fb, full_px, self.width, self.height, page);
        self.draw_header(fb, ui, full_px);
        self.draw_sidebar(fb, ui, full_px);
        self.draw_step_body(fb, ui, full_px, page);
        self.draw_footer(fb, ui, full_px, page);
        None
    }
}
