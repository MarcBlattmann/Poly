//! Persistent session preferences and one-time quick-switch tickets.
//!
//! Matches the paths documented in `docs/desktop-sessions-plan.md` §6.3 & §7.1:
//! - System default: `/etc/poly/session.conf` (`default-session=poly|gnome|plasma`)
//! - Per-user last choice: `/var/lib/poly/users/<name>.conf` (`last-session=<id>`)
//! - One-time quick-switch ticket: valid for [`DEFAULT_TICKET_TTL_NS`] (30 s),
//!   single-use, carrying `(user, target_session, token)`.

use crate::session::{POLY_SESSION_ID, SessionDescriptor, SessionRegistry};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// System-wide default desktop configuration path.
pub const SYSTEM_SESSION_CONF: &str = "/etc/poly/session.conf";
/// Directory holding per-user session preference files (`<name>.conf`).
pub const USER_SESSION_DIR: &str = "/var/lib/poly/users";
/// Default lifetime of a quick-switch ticket: 30 seconds.
pub const DEFAULT_TICKET_TTL_NS: u64 = 30 * 1_000_000_000;

/// System default session config (`/etc/poly/session.conf`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemSessionConfig {
    pub default_session: String,
    /// Unknown keys kept verbatim for forward compatibility.
    pub extra: Vec<(String, String)>,
}

impl Default for SystemSessionConfig {
    fn default() -> Self {
        SystemSessionConfig { default_session: String::from(POLY_SESSION_ID), extra: Vec::new() }
    }
}

impl SystemSessionConfig {
    /// Parse `key=value` text with `#` comments.
    pub fn parse(text: &str) -> SystemSessionConfig {
        let mut cfg = SystemSessionConfig::default();
        for (k, v) in kv_lines(text) {
            if k == "default-session" && !v.is_empty() {
                cfg.default_session = v.to_string();
            } else if k != "default-session" {
                cfg.extra.push((k.to_string(), v.to_string()));
            }
        }
        cfg
    }

    /// Serialize back to `key=value` text.
    pub fn to_text(&self) -> String {
        let mut out = format!("# Poly system default desktop session\ndefault-session={}\n", self.default_session);
        for (k, v) in &self.extra {
            out.push_str(&format!("{k}={v}\n"));
        }
        out
    }
}

/// Per-user session preference (`/var/lib/poly/users/<name>.conf`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserSessionConfig {
    pub last_session: Option<String>,
    /// Optional quick-switch target requested before logout.
    pub switch_target: Option<String>,
    /// Unknown keys kept verbatim.
    pub extra: Vec<(String, String)>,
}

impl UserSessionConfig {
    /// Parse `key=value` text with `#` comments.
    pub fn parse(text: &str) -> UserSessionConfig {
        let mut cfg = UserSessionConfig::default();
        for (k, v) in kv_lines(text) {
            match k {
                "last-session" if !v.is_empty() => cfg.last_session = Some(v.to_string()),
                "switch-target" if !v.is_empty() => cfg.switch_target = Some(v.to_string()),
                "last-session" | "switch-target" => {}
                _ => cfg.extra.push((k.to_string(), v.to_string())),
            }
        }
        cfg
    }

    /// Serialize back to `key=value` text.
    pub fn to_text(&self) -> String {
        let mut out = String::from("# Poly user session preferences\n");
        if let Some(last) = &self.last_session {
            out.push_str(&format!("last-session={last}\n"));
        }
        if let Some(target) = &self.switch_target {
            out.push_str(&format!("switch-target={target}\n"));
        }
        for (k, v) in &self.extra {
            out.push_str(&format!("{k}={v}\n"));
        }
        out
    }

    /// Record the chosen session as the user's last session and clear any
    /// pending quick-switch target.
    pub fn record_login(&mut self, session_id: &str) {
        self.last_session = Some(session_id.to_string());
        self.switch_target = None;
    }

    /// The path of this user's preference file.
    pub fn path_for(user: &str) -> String {
        format!("{USER_SESSION_DIR}/{user}.conf")
    }
}

/// Resolve the effective default session for a user:
/// 1. User's `last_session` if currently available.
/// 2. System's `default_session` if currently available.
/// 3. Built-in Poly Desktop.
pub fn effective_session<'a>(
    system: &SystemSessionConfig,
    user: Option<&UserSessionConfig>,
    registry: &'a SessionRegistry,
) -> &'a SessionDescriptor {
    if let Some(last) = user.and_then(|u| u.last_session.as_deref())
        && let Some(desc) = registry.get(last).filter(|s| s.available)
    {
        return desc;
    }
    registry.resolve(&system.default_session)
}

/// Why redeeming a [`SwitchTicket`] failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TicketError {
    AlreadyConsumed,
    Expired,
    InvalidToken,
    Malformed,
}

/// A one-time ticket allowing Settings → Desktop → *Switch now* to log out
/// and start another desktop for the same user without asking for a password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchTicket {
    pub user: String,
    pub target_session: String,
    pub issued_ns: u64,
    pub ttl_ns: u64,
    pub token: String,
    pub consumed: bool,
}

impl SwitchTicket {
    /// Issue a new single-use switch ticket valid for [`DEFAULT_TICKET_TTL_NS`].
    pub fn issue(user: &str, target_session: &str, issued_ns: u64, token: &str) -> SwitchTicket {
        SwitchTicket {
            user: user.to_string(),
            target_session: target_session.to_string(),
            issued_ns,
            ttl_ns: DEFAULT_TICKET_TTL_NS,
            token: token.to_string(),
            consumed: false,
        }
    }

    /// Whether the ticket is still within its validity window at `now_ns`.
    pub fn is_expired(&self, now_ns: u64) -> bool {
        now_ns.saturating_sub(self.issued_ns) > self.ttl_ns
    }

    /// Redeem the ticket once; returns `(user, target_session)` on success.
    pub fn redeem(&mut self, now_ns: u64, token: &str) -> Result<(&str, &str), TicketError> {
        if self.consumed {
            return Err(TicketError::AlreadyConsumed);
        }
        if self.token.is_empty() || !constant_time_eq(self.token.as_bytes(), token.as_bytes()) {
            return Err(TicketError::InvalidToken);
        }
        if self.is_expired(now_ns) {
            return Err(TicketError::Expired);
        }
        self.consumed = true;
        Ok((&self.user, &self.target_session))
    }

    /// Serialize to `key=value` text.
    pub fn to_text(&self) -> String {
        format!(
            "user={}\ntarget={}\nissued_ns={}\nttl_ns={}\ntoken={}\nconsumed={}\n",
            self.user, self.target_session, self.issued_ns, self.ttl_ns, self.token, self.consumed
        )
    }

    /// Parse a serialized ticket.
    pub fn parse(text: &str) -> Result<SwitchTicket, TicketError> {
        let (mut user, mut target, mut issued_ns, mut ttl_ns, mut token, mut consumed) =
            (None, None, None, DEFAULT_TICKET_TTL_NS, None, false);
        for (k, v) in kv_lines(text) {
            match k {
                "user" if !v.is_empty() => user = Some(v.to_string()),
                "target" if !v.is_empty() => target = Some(v.to_string()),
                "issued_ns" => issued_ns = v.parse().ok(),
                "ttl_ns" => ttl_ns = v.parse().map_err(|_| TicketError::Malformed)?,
                "token" if !v.is_empty() => token = Some(v.to_string()),
                "consumed" => consumed = v == "true",
                _ => {}
            }
        }
        Ok(SwitchTicket {
            user: user.ok_or(TicketError::Malformed)?,
            target_session: target.ok_or(TicketError::Malformed)?,
            issued_ns: issued_ns.ok_or(TicketError::Malformed)?,
            ttl_ns,
            token: token.ok_or(TicketError::Malformed)?,
            consumed,
        })
    }
}

fn kv_lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|line| {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        let (k, v) = line.split_once('=')?;
        Some((k.trim(), v.trim()))
    })
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionKind;

    #[test]
    fn system_and_user_config_round_trip_and_preserve_unknown() {
        let sys = SystemSessionConfig::parse("# hdr\ndefault-session=plasma\nfuture-key=42\n");
        assert_eq!(sys.default_session, "plasma");
        assert_eq!(sys.extra, [("future-key".into(), "42".into())]);
        assert_eq!(SystemSessionConfig::parse(&sys.to_text()), sys);

        let mut usr = UserSessionConfig::parse("last-session=gnome\nswitch-target=plasma\nkeep=yes\n");
        assert_eq!(usr.last_session.as_deref(), Some("gnome"));
        assert_eq!(usr.switch_target.as_deref(), Some("plasma"));
        assert_eq!(UserSessionConfig::parse(&usr.to_text()), usr);
        usr.record_login("plasma");
        assert_eq!(usr.last_session.as_deref(), Some("plasma"));
        assert_eq!(usr.switch_target, None);
        assert_eq!(UserSessionConfig::path_for("alice"), "/var/lib/poly/users/alice.conf");
    }

    #[test]
    fn effective_session_precedence_and_fallback() {
        let mut reg = SessionRegistry::with_builtins();
        reg.load_entries(
            SessionKind::Wayland,
            &[
                ("gnome.desktop", "[Desktop Entry]\nName=GNOME\nExec=gnome-session\n"),
                ("plasma.desktop", "[Desktop Entry]\nName=KDE Plasma\nExec=startplasma-wayland\n"),
            ],
        );
        let sys = SystemSessionConfig { default_session: "plasma".into(), extra: Vec::new() };
        let usr = UserSessionConfig { last_session: Some("gnome".into()), ..Default::default() };
        assert_eq!(effective_session(&sys, Some(&usr), &reg).id, "gnome");
        assert_eq!(effective_session(&sys, None, &reg).id, "plasma");

        reg.mark_uninstalled("gnome");
        assert_eq!(effective_session(&sys, Some(&usr), &reg).id, "plasma");
        reg.mark_uninstalled("plasma");
        assert_eq!(effective_session(&sys, Some(&usr), &reg).id, "poly");
    }

    #[test]
    fn switch_ticket_single_use_and_expiry() {
        let mut t = SwitchTicket::issue("poly", "plasma", 1_000, "secret-token");
        let parsed = SwitchTicket::parse(&t.to_text()).unwrap();
        assert_eq!(parsed, t);
        assert_eq!(t.redeem(1_500, "wrong"), Err(TicketError::InvalidToken));
        assert_eq!(t.redeem(1_000 + DEFAULT_TICKET_TTL_NS + 1, "secret-token"), Err(TicketError::Expired));
        assert_eq!(t.redeem(2_000, "secret-token"), Ok(("poly", "plasma")));
        assert_eq!(t.redeem(2_001, "secret-token"), Err(TicketError::AlreadyConsumed));
    }
}
