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

/// One user row exposed by [`GreeterViewModel`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GreeterUserItem {
    pub name: String,
    pub uid: u32,
    pub home: String,
    pub remembered_session: String,
    pub selected: bool,
}

/// One installed desktop session row exposed by [`GreeterViewModel`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GreeterSessionItem {
    pub id: String,
    pub name: String,
    pub comment: String,
    pub is_default: bool,
    pub selected: bool,
}

/// Snapshot view model for Poly's native login / session chooser screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GreeterViewModel {
    pub users: Vec<GreeterUserItem>,
    pub sessions: Vec<GreeterSessionItem>,
    pub selected_user_name: Option<String>,
    pub selected_session_id: String,
    pub error: Option<String>,
    pub can_submit: bool,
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
        env.push((String::from("USERNAME"), user.name.clone()));
        env.push((String::from("USERPROFILE"), alloc::format!("C:\\Users\\{}", user.name)));
        env.push((String::from("MACOS_HOME"), alloc::format!("/Users/{}", user.name)));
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

    /// Parse real loginable human accounts from `/etc/passwd` text.
    ///
    /// Keeps accounts with `1000 <= uid < 65534` and a login shell that is not
    /// `nologin`/`false`, attaching any remembered per-user session preferences.
    pub fn parse_passwd_users(passwd_text: &str, prefs: &[(String, UserSessionConfig)]) -> Vec<UserAccount> {
        let mut users = Vec::new();
        for line in passwd_text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split(':');
            let (Some(name), Some(_pw), Some(uid_s), Some(gid_s), Some(_gecos), Some(home), shell) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next().unwrap_or(""),
            ) else {
                continue;
            };
            let (Ok(uid), Ok(gid)) = (uid_s.parse::<u32>(), gid_s.parse::<u32>()) else { continue };
            if !(1000..65534).contains(&uid) || name.is_empty() {
                continue;
            }
            if matches!(shell, "/usr/sbin/nologin" | "/sbin/nologin" | "/bin/false" | "/usr/bin/false") {
                continue;
            }
            let user_prefs = prefs.iter().find(|(u, _)| u == name).map(|(_, p)| p.clone()).unwrap_or_default();
            users.push(UserAccount { name: name.to_string(), uid, gid, home: home.to_string(), prefs: user_prefs });
        }
        users
    }

    /// Produce a pure snapshot view model listing real users and installed
    /// Wayland desktop sessions for the login/greeter screen.
    pub fn view_model(&self) -> GreeterViewModel {
        let users: Vec<GreeterUserItem> = self
            .users
            .iter()
            .enumerate()
            .map(|(i, u)| GreeterUserItem {
                name: u.name.clone(),
                uid: u.uid,
                home: u.home.clone(),
                remembered_session: effective_session(&self.system_config, Some(&u.prefs), &self.registry).id.clone(),
                selected: i == self.selected_user,
            })
            .collect();
        let sessions: Vec<GreeterSessionItem> = self
            .registry
            .available()
            .into_iter()
            .filter(|s| s.kind == crate::session::SessionKind::Wayland)
            .map(|s| GreeterSessionItem {
                id: s.id.clone(),
                name: s.name.clone(),
                comment: s.comment.clone(),
                is_default: s.id == self.system_config.default_session,
                selected: s.id == self.selected_session_id,
            })
            .collect();
        let selected_user_name = self.users.get(self.selected_user).map(|u| u.name.clone());
        let can_submit = selected_user_name.is_some() && !sessions.is_empty();
        GreeterViewModel {
            users,
            sessions,
            selected_user_name,
            selected_session_id: self.selected_session_id.clone(),
            error: self.error.clone(),
            can_submit,
        }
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

    #[test]
    fn parses_real_passwd_users_and_builds_greeter_view_model() {
        let passwd = "\
root:x:0:0:root:/root:/bin/bash
daemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin
nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin
poly:x:1000:1000:Poly User:/home/poly:/bin/bash
svc:x:1002:1002:Service:/var/lib/svc:/bin/false
alice:x:1001:1001:Alice:/home/alice:/bin/zsh
";
        let prefs = alloc::vec![(
            "alice".into(),
            UserSessionConfig { last_session: Some("plasma".into()), ..Default::default() },
        )];
        let users = ChooserState::parse_passwd_users(passwd, &prefs);
        assert_eq!(users.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["poly", "alice"]);

        let mut reg = SessionRegistry::with_builtins();
        reg.load_entries(
            SessionKind::Wayland,
            &[
                ("gnome.desktop", "[Desktop Entry]\nName=GNOME\nExec=gnome-session\nDesktopNames=GNOME\n"),
                ("plasma.desktop", "[Desktop Entry]\nName=KDE Plasma\nExec=startplasma-wayland\nDesktopNames=KDE\n"),
            ],
        );
        reg.load_entries(SessionKind::X11, &[("openbox.desktop", "[Desktop Entry]\nName=Openbox\nExec=openbox\n")]);
        let mut chooser = ChooserState::new(reg, SystemSessionConfig::default(), users);
        chooser.select_user(1);
        let vm = chooser.view_model();
        assert!(vm.can_submit);
        assert_eq!(vm.selected_user_name.as_deref(), Some("alice"));
        assert_eq!(vm.selected_session_id, "plasma");
        // Only Wayland sessions appear in the greeter session list.
        assert_eq!(vm.sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["poly", "gnome", "plasma"]);
        assert!(vm.sessions[0].is_default);
        assert!(vm.sessions[2].selected);
        assert_eq!(vm.users[1].remembered_session, "plasma");
    }
}
