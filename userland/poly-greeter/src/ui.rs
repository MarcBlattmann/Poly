//! Alpine-Shell-style login & desktop session chooser UI model.
//!
//! Keeps layout tokens, focus state, dropdown state, and user actions purely
//! data-driven and host-testable without requiring a Wayland compositor.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use poly_session::chooser::{ChooserState, GreeterSessionItem, GreeterUserItem};

/// Alpine Shell design tokens used by the greeter view (matches `poly-shell::theme`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlpineGreeterTheme {
    /// Ridge top bar background (`rgb(32, 32, 32)`).
    pub ridge_bg: u32,
    /// Ridge height in logical pixels.
    pub ridge_height: i32,
    /// Primary foreground text color (`0xFFFFFF`).
    pub text_primary: u32,
    /// Dim text alpha (`text-white/50`).
    pub text_dim_alpha: u8,
    /// Selected row/pill fill alpha (`bg-white/10`).
    pub selected_alpha: u8,
    /// Corner radius for hanging surfaces/cards.
    pub surface_radius: i32,
    /// Display title font family.
    pub display_font: &'static str,
    /// UI body font family.
    pub ui_font: &'static str,
    /// Key-hint monospace font family.
    pub mono_font: &'static str,
}

impl Default for AlpineGreeterTheme {
    fn default() -> Self {
        Self {
            ridge_bg: 0x20_20_20,
            ridge_height: 24,
            text_primary: 0xFF_FF_FF,
            text_dim_alpha: 128,
            selected_alpha: 26,
            surface_radius: 14,
            display_font: "Averia Serif Libre",
            ui_font: "Geist",
            mono_font: "Geist Mono",
        }
    }
}

/// Which control currently owns keyboard focus on the greeter card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FocusField {
    UserPicker,
    #[default]
    PasswordInput,
    SessionDropdown,
    SignInButton,
}

/// User actions produced by keyboard/pointer input in the greeter UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GreeterAction {
    SelectUser(usize),
    NextUser,
    ToggleSessionMenu,
    CloseSessionMenu,
    SelectSession(String),
    CycleSession,
    Focus(FocusField),
    FocusNext,
    TypeChar(char),
    Backspace,
    ClearPassword,
    Submit,
}

/// Snapshot view model rendered by Poly's Alpine-Shell-style login screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GreeterUiModel {
    pub theme: AlpineGreeterTheme,
    pub users: Vec<GreeterUserItem>,
    pub sessions: Vec<GreeterSessionItem>,
    pub selected_user_name: Option<String>,
    pub selected_session_id: String,
    pub selected_session_name: String,
    pub session_menu_open: bool,
    pub focus: FocusField,
    /// Masked password display string (one bullet per entered character).
    pub masked_password: String,
    pub password_len: usize,
    pub error: Option<String>,
    pub status_message: Option<String>,
    pub can_submit: bool,
}

/// Interactive state wrapper combining [`ChooserState`] with login form controls.
#[derive(Clone, Debug)]
pub struct GreeterForm {
    pub chooser: ChooserState,
    pub theme: AlpineGreeterTheme,
    pub focus: FocusField,
    pub session_menu_open: bool,
    password_bytes: Vec<u8>,
    pub status_message: Option<String>,
}

impl GreeterForm {
    /// Create a new greeter form from an initialized [`ChooserState`].
    pub fn new(chooser: ChooserState) -> Self {
        Self {
            chooser,
            theme: AlpineGreeterTheme::default(),
            focus: FocusField::PasswordInput,
            session_menu_open: false,
            password_bytes: Vec::new(),
            status_message: None,
        }
    }

    /// Borrow the currently entered password buffer (for verification only).
    pub fn password(&self) -> &str {
        core::str::from_utf8(&self.password_bytes).unwrap_or("")
    }

    /// Overwrite the password buffer (convenient for tests and programmatic login).
    pub fn set_password(&mut self, password: impl AsRef<str>) {
        self.clear_password();
        self.password_bytes.extend_from_slice(password.as_ref().as_bytes());
    }

    /// Zero and clear the in-memory password buffer without `unsafe`.
    pub fn clear_password(&mut self) {
        self.password_bytes.fill(0);
        self.password_bytes.clear();
    }

    /// Apply a UI action. Returns `true` when the caller should submit login
    /// credentials to [`crate::supervisor::GreeterSupervisor`].
    pub fn apply(&mut self, action: GreeterAction) -> bool {
        match action {
            GreeterAction::SelectUser(idx) => {
                if self.chooser.select_user(idx) {
                    self.clear_password();
                    self.status_message = None;
                }
                false
            }
            GreeterAction::NextUser => {
                self.chooser.next_user();
                self.clear_password();
                self.status_message = None;
                false
            }
            GreeterAction::ToggleSessionMenu => {
                self.session_menu_open = !self.session_menu_open;
                self.focus = FocusField::SessionDropdown;
                false
            }
            GreeterAction::CloseSessionMenu => {
                self.session_menu_open = false;
                false
            }
            GreeterAction::SelectSession(id) => {
                if self.chooser.select_session(&id) {
                    self.session_menu_open = false;
                    self.status_message = None;
                }
                false
            }
            GreeterAction::CycleSession => {
                self.chooser.cycle_session();
                self.status_message = None;
                false
            }
            GreeterAction::Focus(field) => {
                self.focus = field;
                false
            }
            GreeterAction::FocusNext => {
                self.focus = match self.focus {
                    FocusField::UserPicker => FocusField::PasswordInput,
                    FocusField::PasswordInput => FocusField::SessionDropdown,
                    FocusField::SessionDropdown => FocusField::SignInButton,
                    FocusField::SignInButton => FocusField::UserPicker,
                };
                false
            }
            GreeterAction::TypeChar(ch) => {
                if self.focus == FocusField::PasswordInput && !ch.is_control() {
                    let mut buf = [0u8; 4];
                    self.password_bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                    self.chooser.error = None;
                }
                false
            }
            GreeterAction::Backspace => {
                if self.focus == FocusField::PasswordInput {
                    while let Some(b) = self.password_bytes.pop() {
                        // Stop after removing the leading byte of the last UTF-8 scalar.
                        if (b & 0b1100_0000) != 0b1000_0000 {
                            break;
                        }
                    }
                }
                false
            }
            GreeterAction::ClearPassword => {
                self.clear_password();
                false
            }
            GreeterAction::Submit => true,
        }
    }

    /// Build a pure snapshot view model suitable for rendering or testing.
    pub fn view_model(&self) -> GreeterUiModel {
        let vm = self.chooser.view_model();
        let selected_session_name = vm
            .sessions
            .iter()
            .find(|s| s.id == vm.selected_session_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "Poly Desktop".to_string());
        let password_len = self.password().chars().count();
        let masked_password = core::iter::repeat_n('\u{2022}', password_len).collect();
        GreeterUiModel {
            theme: self.theme,
            users: vm.users,
            sessions: vm.sessions,
            selected_user_name: vm.selected_user_name,
            selected_session_id: vm.selected_session_id,
            selected_session_name,
            session_menu_open: self.session_menu_open,
            focus: self.focus,
            masked_password,
            password_len,
            error: vm.error,
            status_message: self.status_message.clone(),
            can_submit: vm.can_submit,
        }
    }

    /// Format a compact text preview of the login chooser (used by CLI/TTY fallback).
    pub fn render_text_summary(&self) -> String {
        let vm = self.view_model();
        let user = vm.selected_user_name.as_deref().unwrap_or("<none>");
        let mut out = format!(
            "Poly Login Screen\n  User: {user}\n  Session: {} ({})\n  Sessions:\n",
            vm.selected_session_name, vm.selected_session_id
        );
        for s in &vm.sessions {
            let mark = if s.selected { "*" } else { " " };
            let def = if s.is_default { " [default]" } else { "" };
            out.push_str(&format!("    [{mark}] {} ({}){def}\n", s.name, s.id));
        }
        if let Some(err) = &vm.error {
            out.push_str(&format!("  Error: {err}\n"));
        }
        if let Some(status) = &vm.status_message {
            out.push_str(&format!("  Status: {status}\n"));
        }
        out
    }
}
