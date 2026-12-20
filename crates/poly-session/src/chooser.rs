//! Login screen & desktop-environment chooser state machine.
//!
//! Produces a [`LoginPlan`] containing the resolved session, clean environment
//! variables, target VT number, and cgroup v2 scope path — ready for Poly's
//! native greeter UI and Settings → Desktop → *Switch now*.

use crate::config::{SwitchTicket, SystemSessionConfig, TicketError, UserSessionConfig, effective_session};
use crate::login1::LoginSession;
use crate::session::{SessionDescriptor, SessionRegistry};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// A user account shown on the login screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserAccount {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: String,
    pub prefs: UserSessionConfig,
}

/// Everything the launcher needs to start a user's chosen desktop session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginPlan {
    pub user: String,
    pub uid: u32,
    pub gid: u32,
    pub session: SessionDescriptor,
    pub env: Vec<(String, String)>,
    pub cgroup_path: String,
    pub vtnr: u32,
}

/// State of the desktop login / session chooser screen.
#[derive(Clone, Debug)]
pub struct ChooserState {
    pub registry: SessionRegistry,
    pub system_config: SystemSessionConfig,
    pub users: Vec<UserAccount>,
    pub selected_user: usize,
    pub selected_session_id: String,
    pub error: Option<String>,
}

impl ChooserState {
    /// Initialize the chooser from discovered sessions, system config, and users.
    pub fn new(registry: SessionRegistry, system_config: SystemSessionConfig, users: Vec<UserAccount>) -> ChooserState {
        let initial_session = {
            let prefs = users.first().map(|u| &u.prefs);
            effective_session(&system_config, prefs, &registry).id.clone()
        };
        ChooserState {
            registry,
            system_config,
            users,
            selected_user: 0,
            selected_session_id: initial_session,
            error: None,
        }
    }

    /// Select a user by index and update the highlighted session to that
    /// user's remembered choice (or the system default / Poly Desktop).
    pub fn select_user(&mut self, index: usize) -> bool {
        if index >= self.users.len() {
            return false;
        }
        self.selected_user = index;
        let prefs = Some(&self.users[index].prefs);
        self.selected_session_id = effective_session(&self.system_config, prefs, &self.registry).id.clone();
        self.error = None;
        true
    }

    /// Cycle to the next user.
    pub fn next_user(&mut self) {
        if !self.users.is_empty() {
            let next = (self.selected_user + 1) % self.users.len();
            self.select_user(next);
        }
    }

    /// Choose a session by ID (must be currently installed/available).
    pub fn select_session(&mut self, id: &str) -> bool {
        if self.registry.get(id).is_some_and(|s| s.available) {
            self.selected_session_id = id.to_string();
            self.error = None;
            true
        } else {
            self.error = Some(String::from("Selected desktop session is not installed"));
            false
        }
    }

    /// Cycle through currently installed sessions (Poly Desktop, GNOME, KDE Plasma, ...).
    pub fn cycle_session(&mut self) {
        let avail = self.registry.available();
        if avail.is_empty() {
            return;
        }
        let cur = avail.iter().position(|s| s.id == self.selected_session_id).unwrap_or(0);
        self.selected_session_id = avail[(cur + 1) % avail.len()].id.clone();
        self.error = None;
    }

    /// Build the [`LoginPlan`] for the currently selected user and session,
    /// persisting `last_session` in the user's preferences.
    pub fn submit_login(&mut self, login_session_id: &str, vtnr: u32) -> Option<LoginPlan> {
        let user = self.users.get_mut(self.selected_user)?;
        let desc = self.registry.resolve(&self.selected_session_id).clone();
        user.prefs.record_login(&desc.id);
        let mut env = desc.session_env();
        env.push((String::from("USER"), user.name.clone()));
        env.push((String::from("LOGNAME"), user.name.clone()));
        env.push((String::from("HOME"), user.home.clone()));
        env.push((String::from("XDG_RUNTIME_DIR"), alloc::format!("/run/user/{}", user.uid)));
        env.push((String::from("XDG_SESSION_ID"), login_session_id.to_string()));
        env.push((String::from("XDG_VTNR"), alloc::format!("{vtnr}")));
        Some(LoginPlan {
            user: user.name.clone(),
            uid: user.uid,
            gid: user.gid,
            session: desc,
            env,
            cgroup_path: LoginSession::default_cgroup_path(user.uid, login_session_id),
            vtnr,
        })
    }

    /// Redeem a one-time quick-switch ticket and immediately produce a
    /// [`LoginPlan`] without prompting for a password.
    pub fn redeem_switch(
        &mut self,
        ticket: &mut SwitchTicket,
        now_ns: u64,
        token: &str,
        login_session_id: &str,
        vtnr: u32,
    ) -> Result<LoginPlan, TicketError> {
        let (user_name, target_id) = ticket.redeem(now_ns, token)?;
        let user_name = user_name.to_string();
        let target_id = target_id.to_string();
        let idx = self.users.iter().position(|u| u.name == user_name).ok_or(TicketError::Malformed)?;
        self.select_user(idx);
        let resolved = self.registry.resolve(&target_id).id.clone();
        self.selected_session_id = resolved;
        self.submit_login(login_session_id, vtnr).ok_or(TicketError::Malformed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionKind;

    fn sample_chooser() -> ChooserState {
        let mut reg = SessionRegistry::with_builtins();
        reg.load_entries(
            SessionKind::Wayland,
            &[
                ("gnome.desktop", "[Desktop Entry]\nName=GNOME\nExec=gnome-session\nDesktopNames=GNOME\n"),
                ("plasma.desktop", "[Desktop Entry]\nName=KDE Plasma\nExec=startplasma-wayland\nDesktopNames=KDE\n"),
            ],
        );
        let users = alloc::vec![
            UserAccount {
                name: "poly".into(),
                uid: 1000,
                gid: 1000,
                home: "/home/poly".into(),
                prefs: UserSessionConfig::default(),
            },
            UserAccount {
                name: "alice".into(),
                uid: 1001,
                gid: 1001,
                home: "/home/alice".into(),
                prefs: UserSessionConfig { last_session: Some("plasma".into()), ..Default::default() },
            },
        ];
        ChooserState::new(reg, SystemSessionConfig::default(), users)
    }

    #[test]
    fn chooser_tracks_per_user_defaults_and_cycles_sessions() {
        let mut c = sample_chooser();
        assert_eq!(c.selected_session_id, "poly");
        c.select_user(1);
        assert_eq!(c.selected_session_id, "plasma");
        c.select_user(0);
        assert_eq!(c.selected_session_id, "poly");
        c.cycle_session();
        assert_eq!(c.selected_session_id, "gnome");
        assert!(!c.select_session("missing"));
        assert!(c.error.is_some());
        assert!(c.select_session("plasma"));
        assert!(c.error.is_none());

        let plan = c.submit_login("3", 2).unwrap();
        assert_eq!(plan.user, "poly");
        assert_eq!(plan.session.id, "plasma");
        assert_eq!(plan.cgroup_path, "/user.slice/user-1000.slice/session-3.scope");
        assert_eq!(c.users[0].prefs.last_session.as_deref(), Some("plasma"));
        assert!(plan.env.contains(&("XDG_CURRENT_DESKTOP".into(), "KDE".into())));
    }

    #[test]
    fn quick_switch_ticket_redeems_into_login_plan() {
        let mut c = sample_chooser();
        let mut ticket = SwitchTicket::issue("poly", "gnome", 10_000, "tok-1");
        let plan = c.redeem_switch(&mut ticket, 20_000, "tok-1", "4", 1).unwrap();
        assert_eq!(plan.user, "poly");
        assert_eq!(plan.session.id, "gnome");
        assert_eq!(c.users[0].prefs.last_session.as_deref(), Some("gnome"));
        assert_eq!(c.redeem_switch(&mut ticket, 20_001, "tok-1", "5", 1), Err(TicketError::AlreadyConsumed));
    }
}
