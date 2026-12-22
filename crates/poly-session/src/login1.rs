//! `org.freedesktop.login1` D-Bus object model and seat/session state machine.
//!
//! Built directly on [`poly_dbus`] from the public freedesktop.org `login1`
//! D-Bus API documentation (`CLEAN_ROOM.md`). Supports the Manager, Seat,
//! Session, and User objects that `KWin`, `Mutter`, and Poly's session
//! launcher use to coordinate VT ownership and DRM/evdev device handover:
//!
//! - `Manager`: `GetSession`, `GetSessionByPID`, `GetSeat`, `GetUser`,
//!   `ListSessions`, `ListSeats`, `ListUsers`, `ActivateSession`,
//!   `ActivateSessionOnSeat`, `TerminateSession`, `LockSession`,
//!   `UnlockSession`, `CreateSession`, `ReleaseSession`, `CanPowerOff`,
//!   `CanReboot`, `CanSuspend`, `CanHibernate`, `PowerOff`, `Reboot`, `Inhibit`.
//! - `Seat`: `SwitchTo`, `SwitchToNext`, `SwitchToPrevious`, `ActivateSession`,
//!   `Terminate`.
//! - `Session`: `Activate`, `Lock`, `Unlock`, `Terminate`, `Kill`,
//!   `TakeControl`, `ReleaseControl`, `TakeDevice`, `ReleaseDevice`,
//!   `PauseDeviceComplete`, `SetType`, `SetClass`, `SetDesktop`.
//! - `org.freedesktop.DBus.Properties` (`Get`, `GetAll`, `Set`),
//!   `org.freedesktop.DBus.Introspectable` (`Introspect`), and
//!   `org.freedesktop.DBus.Peer` (`Ping`).
//!
//! Side effects that need host OS I/O (switching VTs, opening/closing DRM or
//! evdev fds for `SCM_RIGHTS`, powering off) are returned as [`LoginAction`]s.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use poly_dbus::bus::{Bus, errors as dbus_errors};
use poly_dbus::{Message, Value};

pub const LOGIN1_NAME: &str = "org.freedesktop.login1";
pub const LOGIN1_PATH: &str = "/org/freedesktop/login1";
pub const LOGIN1_INTERFACE_MANAGER: &str = "org.freedesktop.login1.Manager";
pub const LOGIN1_INTERFACE_SEAT: &str = "org.freedesktop.login1.Seat";
pub const LOGIN1_INTERFACE_SESSION: &str = "org.freedesktop.login1.Session";
pub const LOGIN1_INTERFACE_USER: &str = "org.freedesktop.login1.User";

const PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";
const INTROSPECTABLE_IFACE: &str = "org.freedesktop.DBus.Introspectable";
const PEER_IFACE: &str = "org.freedesktop.DBus.Peer";

/// `org.freedesktop.login1` D-Bus error names.
pub mod errors {
    pub const NO_SUCH_SESSION: &str = "org.freedesktop.login1.NoSuchSession";
    pub const NO_SUCH_SEAT: &str = "org.freedesktop.login1.NoSuchSeat";
    pub const NO_SUCH_USER: &str = "org.freedesktop.login1.NoSuchUser";
    pub const NO_SESSION_FOR_PID: &str = "org.freedesktop.login1.NoSessionForPID";
    pub const DEVICE_TAKEN: &str = "org.freedesktop.login1.DeviceTaken";
    pub const NOT_YOUR_DEVICE: &str = "org.freedesktop.login1.NotYourDevice";
    pub const NOT_IN_CONTROL: &str = "org.freedesktop.login1.NotInControl";
    pub const ONLY_ROOT: &str = "org.freedesktop.DBus.Error.AccessDenied";
    pub const PROPERTY_READ_ONLY: &str = "org.freedesktop.DBus.Error.PropertyReadOnly";
    pub const UNKNOWN_PROPERTY: &str = "org.freedesktop.DBus.Error.UnknownProperty";
    pub const UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";
    pub const UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
}

/// Session class (`Class` property).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionClass {
    #[default]
    User,
    Greeter,
    LockScreen,
    Background,
}

impl SessionClass {
    pub const fn as_str(self) -> &'static str {
        match self {
            SessionClass::User => "user",
            SessionClass::Greeter => "greeter",
            SessionClass::LockScreen => "lock-screen",
            SessionClass::Background => "background",
        }
    }

    pub fn parse(s: &str) -> Option<SessionClass> {
        match s {
            "user" => Some(SessionClass::User),
            "greeter" => Some(SessionClass::Greeter),
            "lock-screen" => Some(SessionClass::LockScreen),
            "background" => Some(SessionClass::Background),
            _ => None,
        }
    }
}

/// Session type (`Type` property).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionType {
    #[default]
    Wayland,
    X11,
    Tty,
    Mir,
    Unspecified,
}

impl SessionType {
    pub const fn as_str(self) -> &'static str {
        match self {
            SessionType::Wayland => "wayland",
            SessionType::X11 => "x11",
            SessionType::Tty => "tty",
            SessionType::Mir => "mir",
            SessionType::Unspecified => "unspecified",
        }
    }

    pub fn parse(s: &str) -> Option<SessionType> {
        match s {
            "wayland" => Some(SessionType::Wayland),
            "x11" => Some(SessionType::X11),
            "tty" => Some(SessionType::Tty),
            "mir" => Some(SessionType::Mir),
            "unspecified" => Some(SessionType::Unspecified),
            _ => None,
        }
    }
}

/// Session lifecycle state (`State` property).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionState {
    #[default]
    Active,
    Online,
    Closing,
}

impl SessionState {
    pub const fn as_str(self) -> &'static str {
        match self {
            SessionState::Active => "active",
            SessionState::Online => "online",
            SessionState::Closing => "closing",
        }
    }
}

/// Errors returned by programmatic [`LoginManager`] helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginError {
    NoSuchSeat,
    NoSuchSession,
    InvalidArg,
    VtInUse,
}

/// Host-side action requested by `login1` while servicing a D-Bus call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginAction {
    /// Switch the active virtual terminal to `vtnr`.
    SwitchVt { seat: String, vtnr: u32 },
    /// Open `(major, minor)` and attach the fd to the reply to `reply_serial`.
    OpenDevice { session_id: String, major: u32, minor: u32, inactive: bool, destination: String, reply_serial: u32 },
    /// Close/drop the previously handed-out device `(major, minor)`.
    CloseDevice { session_id: String, major: u32, minor: u32 },
    /// Kill a session leader / scope.
    KillSession { session_id: String, who: String, signal: i32 },
    /// Terminate a session (tear down processes and remove scope).
    TerminateSession { session_id: String },
    /// Power off or reboot the machine.
    Power { reboot: bool },
}

/// State of one seat (default: `seat0`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatState {
    pub id: String,
    pub can_tty: bool,
    pub can_graphical: bool,
    pub can_multi_session: bool,
    pub active_session: Option<String>,
    /// Ordered list of session IDs attached to this seat.
    pub sessions: Vec<String>,
}

impl SeatState {
    pub fn new(id: &str) -> SeatState {
        SeatState {
            id: id.to_string(),
            can_tty: true,
            can_graphical: true,
            can_multi_session: true,
            active_session: None,
            sessions: Vec::new(),
        }
    }

    pub fn object_path(&self) -> String {
        format!("{LOGIN1_PATH}/seat/{}", self.id)
    }
}

/// One registered login session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginSession {
    pub id: String,
    pub uid: u32,
    pub user: String,
    pub seat: String,
    pub vtnr: u32,
    pub class: SessionClass,
    pub session_type: SessionType,
    pub desktop: String,
    pub active: bool,
    pub locked: bool,
    pub state: SessionState,
    pub leader_pid: u32,
    /// All PIDs associated with this session (used by `GetSessionByPID`).
    pub pids: BTreeSet<u32>,
    /// D-Bus unique name holding `TakeControl`.
    pub controller: Option<String>,
    /// Devices `(major, minor)` claimed through `TakeDevice`.
    pub held_devices: BTreeSet<(u32, u32)>,
    /// Devices paused during an in-flight VT switch waiting for `PauseDeviceComplete`.
    pub pending_pause: BTreeSet<(u32, u32)>,
    /// Unified cgroup v2 scope path (e.g. `"/user.slice/user-1000.slice/session-1.scope"`).
    pub cgroup_path: String,
}

impl LoginSession {
    pub fn object_path(&self) -> String {
        format!("{LOGIN1_PATH}/session/{}", self.id)
    }

    /// Standard cgroup v2 scope path for a session belonging to `uid`.
    pub fn default_cgroup_path(uid: u32, id: &str) -> String {
        format!("/user.slice/user-{uid}.slice/session-{id}.scope")
    }
}

/// In-flight VT switch waiting for the leaving session's compositor to
/// acknowledge `PauseDevice`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingSwitch {
    seat: String,
    from_session: String,
    to_session: String,
}

/// The `org.freedesktop.login1` manager state machine.
#[derive(Clone, Debug)]
pub struct LoginManager {
    seats: BTreeMap<String, SeatState>,
    sessions: BTreeMap<String, LoginSession>,
    next_session: u32,
    pending_switches: BTreeMap<String, PendingSwitch>,
    inhibitors: Vec<(String, String, String, String)>,
}

impl Default for LoginManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LoginManager {
    /// Create a manager initialized with the default graphical seat `seat0`.
    pub fn new() -> LoginManager {
        let mut seats = BTreeMap::new();
        seats.insert(String::from("seat0"), SeatState::new("seat0"));
        LoginManager {
            seats,
            sessions: BTreeMap::new(),
            next_session: 1,
            pending_switches: BTreeMap::new(),
            inhibitors: Vec::new(),
        }
    }

    pub fn seat(&self, id: &str) -> Option<&SeatState> {
        self.seats.get(id)
    }

    pub fn session(&self, id: &str) -> Option<&LoginSession> {
        self.sessions.get(id)
    }

    /// Create a new session on `seat`, returning its session ID and any emitted
    /// signals (`SessionNew`, plus `PropertiesChanged` if it became active).
    #[allow(clippy::too_many_arguments)]
    pub fn create_session(
        &mut self,
        uid: u32,
        user: &str,
        seat_id: &str,
        vtnr: u32,
        class: SessionClass,
        session_type: SessionType,
        desktop: &str,
        leader_pid: u32,
        activate: bool,
    ) -> Result<(String, Vec<Message>), LoginError> {
        if !self.seats.contains_key(seat_id) {
            return Err(LoginError::NoSuchSeat);
        }
        if vtnr != 0 && self.sessions.values().any(|s| s.seat == seat_id && s.vtnr == vtnr) {
            return Err(LoginError::VtInUse);
        }
        let id = format!("{}", self.next_session);
        self.next_session += 1;
        let cgroup_path = LoginSession::default_cgroup_path(uid, &id);
        let mut pids = BTreeSet::new();
        if leader_pid != 0 {
            pids.insert(leader_pid);
        }
        let session = LoginSession {
            id: id.clone(),
            uid,
            user: user.to_string(),
            seat: seat_id.to_string(),
            vtnr,
            class,
            session_type,
            desktop: desktop.to_string(),
            active: false,
            locked: false,
            state: SessionState::Online,
            leader_pid,
            pids,
            controller: None,
            held_devices: BTreeSet::new(),
            pending_pause: BTreeSet::new(),
            cgroup_path,
        };
        let path = session.object_path();
        self.sessions.insert(id.clone(), session);
        if let Some(seat) = self.seats.get_mut(seat_id) {
            seat.sessions.push(id.clone());
        }
        let mut signals = vec![Message::signal(
            LOGIN1_PATH,
            LOGIN1_INTERFACE_MANAGER,
            "SessionNew",
            vec![Value::str(&id), Value::Path(path)],
        )];
        if activate || self.seats.get(seat_id).is_some_and(|s| s.active_session.is_none()) {
            let (mut s, _) = self.activate_session_immediate(&id);
            signals.append(&mut s);
        }
        Ok((id, signals))
    }

    /// Track an additional PID inside an existing session.
    pub fn add_session_pid(&mut self, session_id: &str, pid: u32) -> Result<(), LoginError> {
        let s = self.sessions.get_mut(session_id).ok_or(LoginError::NoSuchSession)?;
        s.pids.insert(pid);
        Ok(())
    }

    /// Remove a session and emit `SessionRemoved` + device close actions.
    pub fn remove_session(&mut self, session_id: &str) -> Result<(Vec<Message>, Vec<LoginAction>), LoginError> {
        let session = self.sessions.remove(session_id).ok_or(LoginError::NoSuchSession)?;
        let mut actions = Vec::new();
        for &(major, minor) in &session.held_devices {
            actions.push(LoginAction::CloseDevice { session_id: session.id.clone(), major, minor });
        }
        let mut signals = Vec::new();
        let next_active = if let Some(seat) = self.seats.get_mut(&session.seat) {
            seat.sessions.retain(|s| s != session_id);
            if seat.active_session.as_deref() == Some(session_id) {
                seat.active_session = None;
                seat.sessions.first().cloned()
            } else {
                None
            }
        } else {
            None
        };
        if self
            .pending_switches
            .get(&session.seat)
            .is_some_and(|p| p.from_session == session_id || p.to_session == session_id)
        {
            self.pending_switches.remove(&session.seat);
        }
        signals.push(Message::signal(
            LOGIN1_PATH,
            LOGIN1_INTERFACE_MANAGER,
            "SessionRemoved",
            vec![Value::str(&session.id), Value::Path(session.object_path())],
        ));
        if let Some(next_id) = next_active {
            let (mut s, mut a) = self.activate_session_immediate(&next_id);
            signals.append(&mut s);
            actions.append(&mut a);
        } else {
            signals.push(self.seat_active_changed(&session.seat));
        }
        Ok((signals, actions))
    }

    /// Release controller ownership and held devices if a D-Bus client disconnects.
    pub fn on_sender_disconnected(&mut self, sender: &str) -> (Vec<Message>, Vec<LoginAction>) {
        let ids: Vec<String> =
            self.sessions.values().filter(|s| s.controller.as_deref() == Some(sender)).map(|s| s.id.clone()).collect();
        let mut signals = Vec::new();
        let mut actions = Vec::new();
        for id in ids {
            let (s, a) = self.release_control_inner(&id);
            signals.extend(s);
            actions.extend(a);
        }
        (signals, actions)
    }

    /// Drain incoming calls for `org.freedesktop.login1` from a [`Bus`], handle
    /// them, send replies and signals back onto `bus`, and return any host
    /// [`LoginAction`]s that need OS I/O.
    pub fn dispatch_bus(&mut self, bus: &mut Bus, uid_of: impl Fn(&str) -> Option<u32>) -> Vec<LoginAction> {
        let calls = bus.take_local();
        let mut all_actions = Vec::new();
        for call in calls {
            let uid = call.sender.as_deref().and_then(&uid_of).unwrap_or(0);
            let (reply, signals, actions) = self.handle_call(&call, uid);
            if call.wants_reply() {
                bus.send_local(reply);
            }
            for sig in signals {
                bus.send_local(sig);
            }
            all_actions.extend(actions);
        }
        all_actions
    }

    /// Handle one D-Bus method call addressed to `org.freedesktop.login1`.
    /// Returns `(reply, signals, host_actions)`.
    pub fn handle_call(&mut self, call: &Message, caller_uid: u32) -> (Message, Vec<Message>, Vec<LoginAction>) {
        let path = call.path.as_deref().unwrap_or("");
        let iface = call.interface.as_deref().unwrap_or("");
        let member = call.member.as_deref().unwrap_or("");
        let sender = call.sender.as_deref().unwrap_or("");

        if iface == PEER_IFACE && member == "Ping" {
            return (Message::method_return(call, vec![]), vec![], vec![]);
        }
        if iface == INTROSPECTABLE_IFACE && member == "Introspect" {
            return (Message::method_return(call, vec![Value::str(introspect_xml(path))]), vec![], vec![]);
        }

        if path == LOGIN1_PATH {
            return match iface {
                LOGIN1_INTERFACE_MANAGER | "" => self.handle_manager(call, member, caller_uid),
                PROPERTIES_IFACE => self.handle_manager_props(call, member),
                _ => (err(call, errors::UNKNOWN_INTERFACE, "unknown interface on Manager"), vec![], vec![]),
            };
        }
        if let Some(seat_id) = path.strip_prefix("/org/freedesktop/login1/seat/") {
            if !self.seats.contains_key(seat_id) {
                return (err(call, errors::NO_SUCH_SEAT, "no such seat"), vec![], vec![]);
            }
            return match iface {
                LOGIN1_INTERFACE_SEAT | "" => self.handle_seat(call, seat_id, member),
                PROPERTIES_IFACE => self.handle_seat_props(call, seat_id, member),
                _ => (err(call, errors::UNKNOWN_INTERFACE, "unknown interface on Seat"), vec![], vec![]),
            };
        }
        if let Some(session_id) = path.strip_prefix("/org/freedesktop/login1/session/") {
            if !self.sessions.contains_key(session_id) {
                return (err(call, errors::NO_SUCH_SESSION, "no such session"), vec![], vec![]);
            }
            return match iface {
                LOGIN1_INTERFACE_SESSION | "" => self.handle_session(call, session_id, member, sender, caller_uid),
                PROPERTIES_IFACE => self.handle_session_props(call, session_id, member),
                _ => (err(call, errors::UNKNOWN_INTERFACE, "unknown interface on Session"), vec![], vec![]),
            };
        }
        if let Some(uid_str) = path.strip_prefix("/org/freedesktop/login1/user/") {
            let Ok(uid) = uid_str.parse::<u32>() else {
                return (err(call, errors::NO_SUCH_USER, "invalid user path"), vec![], vec![]);
            };
            if !self.sessions.values().any(|s| s.uid == uid) {
                return (err(call, errors::NO_SUCH_USER, "no such active user"), vec![], vec![]);
            }
            return match iface {
                PROPERTIES_IFACE => self.handle_user_props(call, uid, member),
                LOGIN1_INTERFACE_USER => {
                    (err(call, dbus_errors::UNKNOWN_METHOD, "unknown User method"), vec![], vec![])
                }
                _ => (err(call, errors::UNKNOWN_INTERFACE, "unknown interface on User"), vec![], vec![]),
            };
        }
        (err(call, errors::UNKNOWN_OBJECT, "unknown login1 object path"), vec![], vec![])
    }

    fn handle_manager(
        &mut self,
        call: &Message,
        member: &str,
        caller_uid: u32,
    ) -> (Message, Vec<Message>, Vec<LoginAction>) {
        let arg_str = |i: usize| call.body.get(i).and_then(Value::as_str);
        match member {
            "GetSession" => {
                let Some(id) = arg_str(0) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "GetSession takes (s)"), vec![], vec![]);
                };
                let found = if id == "auto" || id.is_empty() {
                    self.seats
                        .get("seat0")
                        .and_then(|s| s.active_session.as_deref())
                        .and_then(|sid| self.sessions.get(sid))
                        .or_else(|| self.sessions.values().next())
                } else {
                    self.sessions.get(id)
                };
                match found {
                    Some(s) => (Message::method_return(call, vec![Value::Path(s.object_path())]), vec![], vec![]),
                    None => (err(call, errors::NO_SUCH_SESSION, "no such session"), vec![], vec![]),
                }
            }
            "GetSessionByPID" => {
                let Some(pid) = call.body.first().and_then(Value::as_u32) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "GetSessionByPID takes (u)"), vec![], vec![]);
                };
                let found =
                    self.sessions.values().find(|s| s.pids.contains(&pid) || s.leader_pid == pid).or_else(|| {
                        self.seats
                            .get("seat0")
                            .and_then(|s| s.active_session.as_deref())
                            .and_then(|sid| self.sessions.get(sid))
                    });
                match found {
                    Some(s) => (Message::method_return(call, vec![Value::Path(s.object_path())]), vec![], vec![]),
                    None => (err(call, errors::NO_SESSION_FOR_PID, "no session for PID"), vec![], vec![]),
                }
            }
            "GetSeat" => {
                let Some(id) = arg_str(0) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "GetSeat takes (s)"), vec![], vec![]);
                };
                let key = if id == "auto" || id.is_empty() { "seat0" } else { id };
                match self.seats.get(key) {
                    Some(s) => (Message::method_return(call, vec![Value::Path(s.object_path())]), vec![], vec![]),
                    None => (err(call, errors::NO_SUCH_SEAT, "no such seat"), vec![], vec![]),
                }
            }
            "GetUser" => {
                let Some(uid) = call.body.first().and_then(Value::as_u32) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "GetUser takes (u)"), vec![], vec![]);
                };
                if self.sessions.values().any(|s| s.uid == uid) {
                    let p = format!("{LOGIN1_PATH}/user/{uid}");
                    (Message::method_return(call, vec![Value::Path(p)]), vec![], vec![])
                } else {
                    (err(call, errors::NO_SUCH_USER, "no such user"), vec![], vec![])
                }
            }
            "ListSessions" => {
                let items: Vec<Value> = self
                    .sessions
                    .values()
                    .map(|s| {
                        Value::Struct(vec![
                            Value::str(&s.id),
                            Value::Uint32(s.uid),
                            Value::str(&s.user),
                            Value::str(&s.seat),
                            Value::Path(s.object_path()),
                        ])
                    })
                    .collect();
                (Message::method_return(call, vec![Value::Array("(susso)".into(), items)]), vec![], vec![])
            }
            "ListSeats" => {
                let items: Vec<Value> = self
                    .seats
                    .values()
                    .map(|s| Value::Struct(vec![Value::str(&s.id), Value::Path(s.object_path())]))
                    .collect();
                (Message::method_return(call, vec![Value::Array("(so)".into(), items)]), vec![], vec![])
            }
            "ListUsers" => {
                let mut seen: BTreeMap<u32, String> = BTreeMap::new();
                for s in self.sessions.values() {
                    seen.entry(s.uid).or_insert_with(|| s.user.clone());
                }
                let items: Vec<Value> = seen
                    .into_iter()
                    .map(|(uid, name)| {
                        Value::Struct(vec![
                            Value::Uint32(uid),
                            Value::str(&name),
                            Value::Path(format!("{LOGIN1_PATH}/user/{uid}")),
                        ])
                    })
                    .collect();
                (Message::method_return(call, vec![Value::Array("(uso)".into(), items)]), vec![], vec![])
            }
            "ActivateSession" => {
                let Some(id) = arg_str(0).map(str::to_string) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "ActivateSession takes (s)"), vec![], vec![]);
                };
                if !self.sessions.contains_key(&id) {
                    return (err(call, errors::NO_SUCH_SESSION, "no such session"), vec![], vec![]);
                }
                let (signals, actions) = self.request_activate(&id);
                (Message::method_return(call, vec![]), signals, actions)
            }
            "ActivateSessionOnSeat" => {
                let (Some(id), Some(seat_id)) = (arg_str(0).map(str::to_string), arg_str(1)) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "ActivateSessionOnSeat takes (ss)"), vec![], vec![]);
                };
                if !self.sessions.get(&id).is_some_and(|s| s.seat == seat_id) {
                    return (err(call, errors::NO_SUCH_SESSION, "session not on seat"), vec![], vec![]);
                }
                let (signals, actions) = self.request_activate(&id);
                (Message::method_return(call, vec![]), signals, actions)
            }
            "TerminateSession" => {
                let Some(id) = arg_str(0).map(str::to_string) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "TerminateSession takes (s)"), vec![], vec![]);
                };
                match self.remove_session(&id) {
                    Ok((signals, mut actions)) => {
                        actions.push(LoginAction::TerminateSession { session_id: id });
                        (Message::method_return(call, vec![]), signals, actions)
                    }
                    Err(_) => (err(call, errors::NO_SUCH_SESSION, "no such session"), vec![], vec![]),
                }
            }
            "LockSession" => self.set_locked(call, arg_str(0).map(str::to_string), true),
            "UnlockSession" => self.set_locked(call, arg_str(0).map(str::to_string), false),
            "CanPowerOff" | "CanReboot" => (Message::method_return(call, vec![Value::str("yes")]), vec![], vec![]),
            "CanSuspend" | "CanHibernate" => (Message::method_return(call, vec![Value::str("no")]), vec![], vec![]),
            "PowerOff" | "Reboot" => {
                let reboot = member == "Reboot";
                let sig = Message::signal(
                    LOGIN1_PATH,
                    LOGIN1_INTERFACE_MANAGER,
                    "PrepareForShutdown",
                    vec![Value::Bool(true)],
                );
                (Message::method_return(call, vec![]), vec![sig], vec![LoginAction::Power { reboot }])
            }
            "Inhibit" => {
                let (Some(what), Some(who), Some(why), Some(mode)) = (arg_str(0), arg_str(1), arg_str(2), arg_str(3))
                else {
                    return (err(call, dbus_errors::INVALID_ARGS, "Inhibit takes (ssss)"), vec![], vec![]);
                };
                self.inhibitors.push((what.into(), who.into(), why.into(), mode.into()));
                (Message::method_return(call, vec![Value::Fd(0)]), vec![], vec![])
            }
            "CreateSession" => {
                if caller_uid != 0 {
                    return (err(call, errors::ONLY_ROOT, "CreateSession requires root"), vec![], vec![]);
                }
                let (Some(uid), Some(pid), Some(seat), Some(vtnr), Some(ty), Some(class), Some(desktop)) = (
                    call.body.first().and_then(Value::as_u32),
                    call.body.get(1).and_then(Value::as_u32),
                    arg_str(2),
                    call.body.get(3).and_then(Value::as_u32),
                    arg_str(4),
                    arg_str(5),
                    arg_str(6),
                ) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "CreateSession takes (uususss)"), vec![], vec![]);
                };
                let user = format!("uid{uid}");
                let s_type = SessionType::parse(ty).unwrap_or(SessionType::Wayland);
                let s_class = SessionClass::parse(class).unwrap_or(SessionClass::User);
                match self.create_session(uid, &user, seat, vtnr, s_class, s_type, desktop, pid, true) {
                    Ok((id, signals)) => {
                        let s = self.sessions.get(&id).expect("just created");
                        let reply = Message::method_return(
                            call,
                            vec![Value::str(&id), Value::Path(s.object_path()), Value::str(&s.cgroup_path)],
                        );
                        (reply, signals, vec![])
                    }
                    Err(_) => (err(call, errors::NO_SUCH_SEAT, "cannot create session"), vec![], vec![]),
                }
            }
            "ReleaseSession" => {
                let Some(id) = arg_str(0).map(str::to_string) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "ReleaseSession takes (s)"), vec![], vec![]);
                };
                match self.remove_session(&id) {
                    Ok((signals, actions)) => (Message::method_return(call, vec![]), signals, actions),
                    Err(_) => (err(call, errors::NO_SUCH_SESSION, "no such session"), vec![], vec![]),
                }
            }
            _ => (err(call, dbus_errors::UNKNOWN_METHOD, "unknown Manager method"), vec![], vec![]),
        }
    }

    fn handle_seat(
        &mut self,
        call: &Message,
        seat_id: &str,
        member: &str,
    ) -> (Message, Vec<Message>, Vec<LoginAction>) {
        match member {
            "SwitchTo" => {
                let Some(vtnr) = call.body.first().and_then(Value::as_u32) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "SwitchTo takes (u)"), vec![], vec![]);
                };
                if vtnr == 0 {
                    return (err(call, dbus_errors::INVALID_ARGS, "VT number must be >= 1"), vec![], vec![]);
                }
                if let Some(target_id) =
                    self.sessions.values().find(|s| s.seat == seat_id && s.vtnr == vtnr).map(|s| s.id.clone())
                {
                    let (signals, actions) = self.request_activate(&target_id);
                    (Message::method_return(call, vec![]), signals, actions)
                } else {
                    let action = LoginAction::SwitchVt { seat: seat_id.to_string(), vtnr };
                    (Message::method_return(call, vec![]), vec![], vec![action])
                }
            }
            "SwitchToNext" | "SwitchToPrevious" => {
                let Some(seat) = self.seats.get(seat_id) else {
                    return (err(call, errors::NO_SUCH_SEAT, "no such seat"), vec![], vec![]);
                };
                if seat.sessions.is_empty() {
                    return (Message::method_return(call, vec![]), vec![], vec![]);
                }
                let cur_idx =
                    seat.active_session.as_deref().and_then(|a| seat.sessions.iter().position(|s| s == a)).unwrap_or(0);
                let len = seat.sessions.len();
                let next_idx = if member == "SwitchToNext" { (cur_idx + 1) % len } else { (cur_idx + len - 1) % len };
                let target_id = seat.sessions[next_idx].clone();
                let (signals, actions) = self.request_activate(&target_id);
                (Message::method_return(call, vec![]), signals, actions)
            }
            "ActivateSession" => {
                let Some(id) = call.body.first().and_then(Value::as_str).map(str::to_string) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "ActivateSession takes (s)"), vec![], vec![]);
                };
                if !self.sessions.get(&id).is_some_and(|s| s.seat == seat_id) {
                    return (err(call, errors::NO_SUCH_SESSION, "session not on seat"), vec![], vec![]);
                }
                let (signals, actions) = self.request_activate(&id);
                (Message::method_return(call, vec![]), signals, actions)
            }
            "Terminate" => {
                let ids: Vec<String> = self.seats.get(seat_id).map(|s| s.sessions.clone()).unwrap_or_default();
                let mut signals = Vec::new();
                let mut actions = Vec::new();
                for id in ids {
                    if let Ok((s, mut a)) = self.remove_session(&id) {
                        signals.extend(s);
                        actions.append(&mut a);
                        actions.push(LoginAction::TerminateSession { session_id: id });
                    }
                }
                (Message::method_return(call, vec![]), signals, actions)
            }
            _ => (err(call, dbus_errors::UNKNOWN_METHOD, "unknown Seat method"), vec![], vec![]),
        }
    }

    fn handle_session(
        &mut self,
        call: &Message,
        session_id: &str,
        member: &str,
        sender: &str,
        caller_uid: u32,
    ) -> (Message, Vec<Message>, Vec<LoginAction>) {
        match member {
            "Activate" => {
                let (signals, actions) = self.request_activate(session_id);
                (Message::method_return(call, vec![]), signals, actions)
            }
            "Lock" => self.set_locked(call, Some(session_id.to_string()), true),
            "Unlock" => self.set_locked(call, Some(session_id.to_string()), false),
            "Terminate" => match self.remove_session(session_id) {
                Ok((signals, mut actions)) => {
                    actions.push(LoginAction::TerminateSession { session_id: session_id.to_string() });
                    (Message::method_return(call, vec![]), signals, actions)
                }
                Err(_) => (err(call, errors::NO_SUCH_SESSION, "no such session"), vec![], vec![]),
            },
            "Kill" => {
                let (Some(who), Some(signal)) =
                    (call.body.first().and_then(Value::as_str), call.body.get(1).and_then(Value::as_i32))
                else {
                    return (err(call, dbus_errors::INVALID_ARGS, "Kill takes (si)"), vec![], vec![]);
                };
                let action =
                    LoginAction::KillSession { session_id: session_id.to_string(), who: who.to_string(), signal };
                (Message::method_return(call, vec![]), vec![], vec![action])
            }
            "TakeControl" => {
                let Some(Value::Bool(force)) = call.body.first() else {
                    return (err(call, dbus_errors::INVALID_ARGS, "TakeControl takes (b)"), vec![], vec![]);
                };
                let s = self.sessions.get_mut(session_id).expect("checked");
                if let Some(owner) = s.controller.as_deref()
                    && owner != sender
                    && !(*force && caller_uid == 0)
                {
                    return (err(call, errors::DEVICE_TAKEN, "session already has a controller"), vec![], vec![]);
                }
                s.controller = Some(sender.to_string());
                (Message::method_return(call, vec![]), vec![], vec![])
            }
            "ReleaseControl" => {
                let is_owner = self.sessions.get(session_id).is_some_and(|s| s.controller.as_deref() == Some(sender));
                if !is_owner {
                    return (err(call, errors::NOT_IN_CONTROL, "caller does not control this session"), vec![], vec![]);
                }
                let (signals, actions) = self.release_control_inner(session_id);
                (Message::method_return(call, vec![]), signals, actions)
            }
            "TakeDevice" => {
                let (Some(major), Some(minor)) =
                    (call.body.first().and_then(Value::as_u32), call.body.get(1).and_then(Value::as_u32))
                else {
                    return (err(call, dbus_errors::INVALID_ARGS, "TakeDevice takes (uu)"), vec![], vec![]);
                };
                let s = self.sessions.get_mut(session_id).expect("checked");
                if s.controller.as_deref() != Some(sender) {
                    return (
                        err(call, errors::NOT_IN_CONTROL, "TakeDevice requires TakeControl first"),
                        vec![],
                        vec![],
                    );
                }
                s.held_devices.insert((major, minor));
                let inactive = !s.active;
                let action = LoginAction::OpenDevice {
                    session_id: session_id.to_string(),
                    major,
                    minor,
                    inactive,
                    destination: sender.to_string(),
                    reply_serial: call.serial,
                };
                let reply = Message::method_return(call, vec![Value::Fd(0), Value::Bool(inactive)]);
                (reply, vec![], vec![action])
            }
            "ReleaseDevice" => {
                let (Some(major), Some(minor)) =
                    (call.body.first().and_then(Value::as_u32), call.body.get(1).and_then(Value::as_u32))
                else {
                    return (err(call, dbus_errors::INVALID_ARGS, "ReleaseDevice takes (uu)"), vec![], vec![]);
                };
                let s = self.sessions.get_mut(session_id).expect("checked");
                if s.controller.as_deref() != Some(sender) {
                    return (err(call, errors::NOT_IN_CONTROL, "caller does not control this session"), vec![], vec![]);
                }
                if !s.held_devices.remove(&(major, minor)) {
                    return (err(call, errors::NOT_YOUR_DEVICE, "device not held by this session"), vec![], vec![]);
                }
                s.pending_pause.remove(&(major, minor));
                let action = LoginAction::CloseDevice { session_id: session_id.to_string(), major, minor };
                let (mut signals, mut more_actions) = self.maybe_complete_switch(session_id);
                let mut actions = vec![action];
                actions.append(&mut more_actions);
                signals.shrink_to_fit();
                (Message::method_return(call, vec![]), signals, actions)
            }
            "PauseDeviceComplete" => {
                let (Some(major), Some(minor)) =
                    (call.body.first().and_then(Value::as_u32), call.body.get(1).and_then(Value::as_u32))
                else {
                    return (err(call, dbus_errors::INVALID_ARGS, "PauseDeviceComplete takes (uu)"), vec![], vec![]);
                };
                let s = self.sessions.get_mut(session_id).expect("checked");
                if s.controller.as_deref() != Some(sender) {
                    return (err(call, errors::NOT_IN_CONTROL, "caller does not control this session"), vec![], vec![]);
                }
                s.pending_pause.remove(&(major, minor));
                let (signals, actions) = self.maybe_complete_switch(session_id);
                (Message::method_return(call, vec![]), signals, actions)
            }
            "SetType" => {
                let Some(ty) = call.body.first().and_then(Value::as_str).and_then(SessionType::parse) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "invalid session type"), vec![], vec![]);
                };
                if let Some(s) = self.sessions.get_mut(session_id) {
                    s.session_type = ty;
                }
                (Message::method_return(call, vec![]), vec![], vec![])
            }
            "SetClass" => {
                let Some(cl) = call.body.first().and_then(Value::as_str).and_then(SessionClass::parse) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "invalid session class"), vec![], vec![]);
                };
                if let Some(s) = self.sessions.get_mut(session_id) {
                    s.class = cl;
                }
                (Message::method_return(call, vec![]), vec![], vec![])
            }
            "SetDesktop" => {
                let Some(d) = call.body.first().and_then(Value::as_str) else {
                    return (err(call, dbus_errors::INVALID_ARGS, "SetDesktop takes (s)"), vec![], vec![]);
                };
                if let Some(s) = self.sessions.get_mut(session_id) {
                    s.desktop = d.to_string();
                }
                (Message::method_return(call, vec![]), vec![], vec![])
            }
            _ => (err(call, dbus_errors::UNKNOWN_METHOD, "unknown Session method"), vec![], vec![]),
        }
    }

    fn release_control_inner(&mut self, session_id: &str) -> (Vec<Message>, Vec<LoginAction>) {
        let mut actions = Vec::new();
        if let Some(s) = self.sessions.get_mut(session_id) {
            s.controller = None;
            let devices: Vec<(u32, u32)> = s.held_devices.iter().copied().collect();
            s.held_devices.clear();
            s.pending_pause.clear();
            for (major, minor) in devices {
                actions.push(LoginAction::CloseDevice { session_id: session_id.to_string(), major, minor });
            }
        }
        let (signals, mut more_actions) = self.maybe_complete_switch(session_id);
        actions.append(&mut more_actions);
        (signals, actions)
    }

    /// Request activation of `target_id`. If the leaving session on the same
    /// seat holds devices via `TakeControl`/`TakeDevice`, emit `PauseDevice`
    /// and wait for `PauseDeviceComplete` before finishing the switch.
    fn request_activate(&mut self, target_id: &str) -> (Vec<Message>, Vec<LoginAction>) {
        let Some(target) = self.sessions.get(target_id) else { return (vec![], vec![]) };
        let seat_id = target.seat.clone();
        let current_id = self.seats.get(&seat_id).and_then(|s| s.active_session.clone());
        if current_id.as_deref() == Some(target_id) {
            return (vec![], vec![]);
        }
        if let Some(from_id) = current_id
            && let Some(from) = self.sessions.get_mut(&from_id)
            && !from.held_devices.is_empty()
            && from.controller.is_some()
        {
            let devs: Vec<(u32, u32)> = from.held_devices.iter().copied().collect();
            from.pending_pause = from.held_devices.clone();
            let path = from.object_path();
            let dest = from.controller.clone();
            self.pending_switches.insert(
                seat_id.clone(),
                PendingSwitch { seat: seat_id, from_session: from_id, to_session: target_id.to_string() },
            );
            let signals = devs
                .into_iter()
                .map(|(major, minor)| {
                    let mut sig = Message::signal(
                        &path,
                        LOGIN1_INTERFACE_SESSION,
                        "PauseDevice",
                        vec![Value::Uint32(major), Value::Uint32(minor), Value::str("pause")],
                    );
                    sig.destination = dest.clone();
                    sig
                })
                .collect();
            return (signals, vec![]);
        }
        self.activate_session_immediate(target_id)
    }

    fn maybe_complete_switch(&mut self, from_id: &str) -> (Vec<Message>, Vec<LoginAction>) {
        let seat_id = self.pending_switches.iter().find(|(_, p)| p.from_session == from_id).map(|(k, _)| k.clone());
        let Some(seat_id) = seat_id else { return (vec![], vec![]) };
        let ready = self.sessions.get(from_id).is_none_or(|s| s.pending_pause.is_empty());
        if !ready {
            return (vec![], vec![]);
        }
        let Some(sw) = self.pending_switches.remove(&seat_id) else { return (vec![], vec![]) };
        self.activate_session_immediate(&sw.to_session)
    }

    fn activate_session_immediate(&mut self, target_id: &str) -> (Vec<Message>, Vec<LoginAction>) {
        let Some(target) = self.sessions.get(target_id) else { return (vec![], vec![]) };
        let seat_id = target.seat.clone();
        let target_vt = target.vtnr;
        let old_id = self.seats.get(&seat_id).and_then(|s| s.active_session.clone());
        let mut signals = Vec::new();
        if let Some(old) = old_id.as_deref()
            && old != target_id
            && let Some(s) = self.sessions.get_mut(old)
        {
            s.active = false;
            s.state = SessionState::Online;
            signals.push(session_active_changed(s));
        }
        if let Some(seat) = self.seats.get_mut(&seat_id) {
            seat.active_session = Some(target_id.to_string());
        }
        let mut resume_signals = Vec::new();
        if let Some(s) = self.sessions.get_mut(target_id) {
            s.active = true;
            s.state = SessionState::Active;
            signals.push(session_active_changed(s));
            if let Some(dest) = s.controller.clone() {
                let path = s.object_path();
                for &(major, minor) in &s.held_devices {
                    let mut sig = Message::signal(
                        &path,
                        LOGIN1_INTERFACE_SESSION,
                        "ResumeDevice",
                        vec![Value::Uint32(major), Value::Uint32(minor), Value::Fd(0)],
                    );
                    sig.destination = Some(dest.clone());
                    resume_signals.push(sig);
                }
            }
        }
        signals.push(self.seat_active_changed(&seat_id));
        signals.append(&mut resume_signals);
        let actions =
            if target_vt != 0 { vec![LoginAction::SwitchVt { seat: seat_id, vtnr: target_vt }] } else { vec![] };
        (signals, actions)
    }

    fn set_locked(
        &mut self,
        call: &Message,
        id: Option<String>,
        locked: bool,
    ) -> (Message, Vec<Message>, Vec<LoginAction>) {
        let Some(id) = id else {
            return (err(call, dbus_errors::INVALID_ARGS, "session id required"), vec![], vec![]);
        };
        let Some(s) = self.sessions.get_mut(&id) else {
            return (err(call, errors::NO_SUCH_SESSION, "no such session"), vec![], vec![]);
        };
        s.locked = locked;
        let member = if locked { "Lock" } else { "Unlock" };
        let sig = Message::signal(&s.object_path(), LOGIN1_INTERFACE_SESSION, member, vec![]);
        (Message::method_return(call, vec![]), vec![sig], vec![])
    }

    fn seat_active_changed(&self, seat_id: &str) -> Message {
        let seat = self.seats.get(seat_id).expect("seat exists");
        let val = self.seat_active_value(seat);
        properties_changed(&seat.object_path(), LOGIN1_INTERFACE_SEAT, vec![("ActiveSession", val)])
    }

    fn seat_active_value(&self, seat: &SeatState) -> Value {
        match seat.active_session.as_deref().and_then(|id| self.sessions.get(id)) {
            Some(s) => Value::Struct(vec![Value::str(&s.id), Value::Path(s.object_path())]),
            None => Value::Struct(vec![Value::str(""), Value::Path(String::from("/"))]),
        }
    }

    fn handle_manager_props(&self, call: &Message, member: &str) -> (Message, Vec<Message>, Vec<LoginAction>) {
        let props = vec![
            ("PreparingForShutdown", Value::Bool(false)),
            ("PreparingForSleep", Value::Bool(false)),
            ("NCurrentSessions", Value::Uint64(self.sessions.len() as u64)),
        ];
        reply_props(call, member, LOGIN1_INTERFACE_MANAGER, props)
    }

    fn handle_seat_props(
        &self,
        call: &Message,
        seat_id: &str,
        member: &str,
    ) -> (Message, Vec<Message>, Vec<LoginAction>) {
        let seat = self.seats.get(seat_id).expect("checked");
        let sessions: Vec<Value> = seat
            .sessions
            .iter()
            .filter_map(|id| self.sessions.get(id))
            .map(|s| Value::Struct(vec![Value::str(&s.id), Value::Path(s.object_path())]))
            .collect();
        let props = vec![
            ("Id", Value::str(&seat.id)),
            ("ActiveSession", self.seat_active_value(seat)),
            ("CanTTY", Value::Bool(seat.can_tty)),
            ("CanGraphical", Value::Bool(seat.can_graphical)),
            ("CanMultiSession", Value::Bool(seat.can_multi_session)),
            ("Sessions", Value::Array("(so)".into(), sessions)),
        ];
        reply_props(call, member, LOGIN1_INTERFACE_SEAT, props)
    }

    fn handle_session_props(
        &self,
        call: &Message,
        session_id: &str,
        member: &str,
    ) -> (Message, Vec<Message>, Vec<LoginAction>) {
        let s = self.sessions.get(session_id).expect("checked");
        let seat_path = self.seats.get(&s.seat).map_or_else(|| String::from("/"), SeatState::object_path);
        let props = vec![
            ("Id", Value::str(&s.id)),
            ("User", Value::Struct(vec![Value::Uint32(s.uid), Value::Path(format!("{LOGIN1_PATH}/user/{}", s.uid))])),
            ("Name", Value::str(&s.user)),
            ("Seat", Value::Struct(vec![Value::str(&s.seat), Value::Path(seat_path)])),
            ("VTNr", Value::Uint32(s.vtnr)),
            ("Class", Value::str(s.class.as_str())),
            ("Type", Value::str(s.session_type.as_str())),
            ("Desktop", Value::str(&s.desktop)),
            ("Active", Value::Bool(s.active)),
            ("LockedHint", Value::Bool(s.locked)),
            ("State", Value::str(s.state.as_str())),
            ("Leader", Value::Uint32(s.leader_pid)),
            ("Scope", Value::str(&s.cgroup_path)),
            ("Remote", Value::Bool(false)),
            ("Service", Value::str("poly-login")),
        ];
        reply_props(call, member, LOGIN1_INTERFACE_SESSION, props)
    }

    fn handle_user_props(&self, call: &Message, uid: u32, member: &str) -> (Message, Vec<Message>, Vec<LoginAction>) {
        let name = self.sessions.values().find(|s| s.uid == uid).map(|s| s.user.clone()).unwrap_or_default();
        let display = self
            .sessions
            .values()
            .find(|s| s.uid == uid && s.active)
            .or_else(|| self.sessions.values().find(|s| s.uid == uid))
            .map(|s| Value::Struct(vec![Value::str(&s.id), Value::Path(s.object_path())]))
            .unwrap_or_else(|| Value::Struct(vec![Value::str(""), Value::Path(String::from("/"))]));
        let props = vec![
            ("UID", Value::Uint32(uid)),
            ("GID", Value::Uint32(uid)),
            ("Name", Value::str(&name)),
            ("RuntimePath", Value::str(&format!("/run/user/{uid}"))),
            ("State", Value::str("active")),
            ("Display", display),
        ];
        reply_props(call, member, LOGIN1_INTERFACE_USER, props)
    }
}

fn reply_props(
    call: &Message,
    member: &str,
    expected_iface: &str,
    props: Vec<(&str, Value)>,
) -> (Message, Vec<Message>, Vec<LoginAction>) {
    match member {
        "Get" => {
            let (Some(iface), Some(name)) =
                (call.body.first().and_then(Value::as_str), call.body.get(1).and_then(Value::as_str))
            else {
                return (err(call, dbus_errors::INVALID_ARGS, "Get takes (ss)"), vec![], vec![]);
            };
            if !iface.is_empty() && iface != expected_iface {
                return (err(call, errors::UNKNOWN_INTERFACE, "unknown interface"), vec![], vec![]);
            }
            match props.into_iter().find(|(k, _)| *k == name) {
                Some((_, v)) => (Message::method_return(call, vec![Value::Variant(Box::new(v))]), vec![], vec![]),
                None => (err(call, errors::UNKNOWN_PROPERTY, "unknown property"), vec![], vec![]),
            }
        }
        "GetAll" => {
            let iface = call.body.first().and_then(Value::as_str).unwrap_or("");
            if !iface.is_empty() && iface != expected_iface {
                return (err(call, errors::UNKNOWN_INTERFACE, "unknown interface"), vec![], vec![]);
            }
            let entries: Vec<Value> = props
                .into_iter()
                .map(|(k, v)| Value::DictEntry(Box::new(Value::str(k)), Box::new(Value::Variant(Box::new(v)))))
                .collect();
            (Message::method_return(call, vec![Value::Array("{sv}".into(), entries)]), vec![], vec![])
        }
        "Set" => (err(call, errors::PROPERTY_READ_ONLY, "login1 properties are read-only"), vec![], vec![]),
        _ => (err(call, dbus_errors::UNKNOWN_METHOD, "unknown Properties method"), vec![], vec![]),
    }
}

fn properties_changed(path: &str, iface: &str, changed: Vec<(&str, Value)>) -> Message {
    let entries: Vec<Value> = changed
        .into_iter()
        .map(|(k, v)| Value::DictEntry(Box::new(Value::str(k)), Box::new(Value::Variant(Box::new(v)))))
        .collect();
    Message::signal(
        path,
        PROPERTIES_IFACE,
        "PropertiesChanged",
        vec![Value::str(iface), Value::Array("{sv}".into(), entries), Value::strings(&[])],
    )
}

fn session_active_changed(s: &LoginSession) -> Message {
    properties_changed(
        &s.object_path(),
        LOGIN1_INTERFACE_SESSION,
        vec![("Active", Value::Bool(s.active)), ("State", Value::str(s.state.as_str()))],
    )
}

fn err(call: &Message, name: &str, text: &str) -> Message {
    Message::error(call, name, text)
}

fn introspect_xml(path: &str) -> &'static str {
    if path == LOGIN1_PATH {
        "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\"\n\
         \"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n\
         <node><interface name=\"org.freedesktop.login1.Manager\"/></node>\n"
    } else if path.starts_with("/org/freedesktop/login1/seat/") {
        "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\"\n\
         \"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n\
         <node><interface name=\"org.freedesktop.login1.Seat\"/></node>\n"
    } else if path.starts_with("/org/freedesktop/login1/session/") {
        "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\"\n\
         \"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n\
         <node><interface name=\"org.freedesktop.login1.Session\"/></node>\n"
    } else {
        "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\"\n\
         \"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n\
         <node><interface name=\"org.freedesktop.login1.User\"/></node>\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poly_dbus::auth::client_lines;
    use poly_dbus::bus::{DRIVER, DRIVER_PATH};
    use poly_dbus::message::{MessageType, Stream};

    const GUID: &str = "00112233445566778899aabbccddeeff";

    struct Client {
        id: poly_dbus::bus::ConnId,
        serial: u32,
        stream: Stream,
    }

    impl Client {
        fn new(bus: &mut Bus, uid: u32) -> Client {
            let id = bus.connect(Some(uid));
            let (auth, begin) = client_lines(uid);
            bus.receive(id, &auth);
            let _ = bus.take_output(id);
            bus.receive(id, &begin);
            let mut c = Client { id, serial: 0, stream: Stream::default() };
            c.call(bus, Message::method_call(Some(DRIVER), DRIVER_PATH, Some(DRIVER), "Hello", vec![]));
            let _ = c.read(bus);
            c
        }

        fn call(&mut self, bus: &mut Bus, m: Message) -> u32 {
            self.serial += 1;
            bus.receive(self.id, &m.encode(self.serial));
            self.serial
        }

        fn read(&mut self, bus: &mut Bus) -> Vec<Message> {
            self.stream.push(&bus.take_output(self.id));
            let mut out = Vec::new();
            while let Some(m) = self.stream.next_message() {
                out.push(m.unwrap());
            }
            out
        }
    }

    #[test]
    fn take_control_take_device_and_vt_switch_over_dbus() {
        let mut bus = Bus::new(GUID);
        assert!(bus.request_local_name(LOGIN1_NAME));
        let mut mgr = LoginManager::new();
        let (s1, _) = mgr
            .create_session(1000, "poly", "seat0", 1, SessionClass::User, SessionType::Wayland, "poly", 100, true)
            .unwrap();
        let (s2, _) = mgr
            .create_session(1000, "poly", "seat0", 2, SessionClass::User, SessionType::Wayland, "plasma", 200, false)
            .unwrap();
        let s1_path = format!("{LOGIN1_PATH}/session/{s1}");
        let s2_path = format!("{LOGIN1_PATH}/session/{s2}");

        let mut c1 = Client::new(&mut bus, 1000);
        let mut c2 = Client::new(&mut bus, 1000);

        // Subscribe c1 to PauseDevice and c2 to ResumeDevice.
        c1.call(
            &mut bus,
            Message::method_call(
                Some(DRIVER),
                DRIVER_PATH,
                Some(DRIVER),
                "AddMatch",
                vec![Value::str("type='signal',interface='org.freedesktop.login1.Session'")],
            ),
        );
        c2.call(
            &mut bus,
            Message::method_call(
                Some(DRIVER),
                DRIVER_PATH,
                Some(DRIVER),
                "AddMatch",
                vec![Value::str("type='signal',interface='org.freedesktop.login1.Session'")],
            ),
        );
        let _ = c1.read(&mut bus);
        let _ = c2.read(&mut bus);

        // Query session by PID and TakeControl + TakeDevice (DRM card0 = 226:0).
        c1.call(
            &mut bus,
            Message::method_call(
                Some(LOGIN1_NAME),
                LOGIN1_PATH,
                Some(LOGIN1_INTERFACE_MANAGER),
                "GetSessionByPID",
                vec![Value::Uint32(100)],
            ),
        );
        mgr.dispatch_bus(&mut bus, |_| Some(1000));
        let r = c1.read(&mut bus);
        assert_eq!(r[0].body, [Value::Path(s1_path.clone())]);

        // TakeDevice before TakeControl fails.
        c1.call(
            &mut bus,
            Message::method_call(
                Some(LOGIN1_NAME),
                &s1_path,
                Some(LOGIN1_INTERFACE_SESSION),
                "TakeDevice",
                vec![Value::Uint32(226), Value::Uint32(0)],
            ),
        );
        mgr.dispatch_bus(&mut bus, |_| Some(1000));
        assert_eq!(c1.read(&mut bus)[0].error_name.as_deref(), Some(errors::NOT_IN_CONTROL));

        // TakeControl then TakeDevice succeeds and emits OpenDevice action.
        c1.call(
            &mut bus,
            Message::method_call(
                Some(LOGIN1_NAME),
                &s1_path,
                Some(LOGIN1_INTERFACE_SESSION),
                "TakeControl",
                vec![Value::Bool(false)],
            ),
        );
        c1.call(
            &mut bus,
            Message::method_call(
                Some(LOGIN1_NAME),
                &s1_path,
                Some(LOGIN1_INTERFACE_SESSION),
                "TakeDevice",
                vec![Value::Uint32(226), Value::Uint32(0)],
            ),
        );
        let actions = mgr.dispatch_bus(&mut bus, |_| Some(1000));
        let r = c1.read(&mut bus);
        assert_eq!(r[0].kind, MessageType::MethodReturn);
        assert_eq!(r[1].body, [Value::Fd(0), Value::Bool(false)]);
        assert!(
            actions.iter().any(|a| matches!(a, LoginAction::OpenDevice { major: 226, minor: 0, inactive: false, .. }))
        );

        // SwitchTo(2) pauses s1's device before activating s2.
        c2.call(
            &mut bus,
            Message::method_call(
                Some(LOGIN1_NAME),
                &format!("{LOGIN1_PATH}/seat/seat0"),
                Some(LOGIN1_INTERFACE_SEAT),
                "SwitchTo",
                vec![Value::Uint32(2)],
            ),
        );
        let actions = mgr.dispatch_bus(&mut bus, |_| Some(1000));
        assert!(actions.is_empty(), "waiting for PauseDeviceComplete");
        assert!(mgr.session(&s1).unwrap().active);
        let msgs = c1.read(&mut bus);
        assert_eq!(msgs[0].member.as_deref(), Some("PauseDevice"));
        assert_eq!(msgs[0].body, [Value::Uint32(226), Value::Uint32(0), Value::str("pause")]);

        // Acknowledge PauseDeviceComplete -> s2 becomes active and VT switches.
        c1.call(
            &mut bus,
            Message::method_call(
                Some(LOGIN1_NAME),
                &s1_path,
                Some(LOGIN1_INTERFACE_SESSION),
                "PauseDeviceComplete",
                vec![Value::Uint32(226), Value::Uint32(0)],
            ),
        );
        let actions = mgr.dispatch_bus(&mut bus, |_| Some(1000));
        assert_eq!(actions, [LoginAction::SwitchVt { seat: "seat0".into(), vtnr: 2 }]);
        assert!(!mgr.session(&s1).unwrap().active);
        assert!(mgr.session(&s2).unwrap().active);
        assert_eq!(mgr.seat("seat0").unwrap().active_session.as_deref(), Some(s2.as_str()));

        // ReleaseDevice drops device claim and requests CloseDevice.
        c1.call(
            &mut bus,
            Message::method_call(
                Some(LOGIN1_NAME),
                &s1_path,
                Some(LOGIN1_INTERFACE_SESSION),
                "ReleaseDevice",
                vec![Value::Uint32(226), Value::Uint32(0)],
            ),
        );
        let actions = mgr.dispatch_bus(&mut bus, |_| Some(1000));
        assert!(actions.contains(&LoginAction::CloseDevice { session_id: s1.clone(), major: 226, minor: 0 }));

        // Disconnect cleanup for a second controller.
        let s2_call = Message::method_call(
            Some(LOGIN1_NAME),
            &s2_path,
            Some(LOGIN1_INTERFACE_SESSION),
            "TakeControl",
            vec![Value::Bool(false)],
        );
        let mut s2_with_sender = s2_call;
        s2_with_sender.sender = Some(":1.2".into());
        let (rep, _, _) = mgr.handle_call(&s2_with_sender, 1000);
        assert_eq!(rep.kind, MessageType::MethodReturn);
        let mut td = Message::method_call(
            Some(LOGIN1_NAME),
            &s2_path,
            Some(LOGIN1_INTERFACE_SESSION),
            "TakeDevice",
            vec![Value::Uint32(13), Value::Uint32(64)],
        );
        td.sender = Some(":1.2".into());
        let _ = mgr.handle_call(&td, 1000);
        let (_, dc_actions) = mgr.on_sender_disconnected(":1.2");
        assert!(dc_actions.contains(&LoginAction::CloseDevice { session_id: s2.clone(), major: 13, minor: 64 }));
        assert!(mgr.session(&s2).unwrap().controller.is_none());
    }

    #[test]
    fn properties_get_and_get_all_and_activate_session() {
        let mut mgr = LoginManager::new();
        let (s1, _) = mgr
            .create_session(1000, "poly", "seat0", 1, SessionClass::User, SessionType::Wayland, "poly", 10, true)
            .unwrap();
        let s1_path = format!("{LOGIN1_PATH}/session/{s1}");
        let mut call = Message::method_call(
            Some(LOGIN1_NAME),
            &s1_path,
            Some(PROPERTIES_IFACE),
            "Get",
            vec![Value::str(LOGIN1_INTERFACE_SESSION), Value::str("Desktop")],
        );
        call.sender = Some(":1.5".into());
        let (rep, _, _) = mgr.handle_call(&call, 1000);
        assert_eq!(rep.body, [Value::Variant(Box::new(Value::str("poly")))]);

        let mut get_all = Message::method_call(
            Some(LOGIN1_NAME),
            &format!("{LOGIN1_PATH}/seat/seat0"),
            Some(PROPERTIES_IFACE),
            "GetAll",
            vec![Value::str(LOGIN1_INTERFACE_SEAT)],
        );
        get_all.sender = Some(":1.5".into());
        let (rep, _, _) = mgr.handle_call(&get_all, 1000);
        assert!(rep.body[0].as_array().unwrap().len() >= 5);

        let mut set_call = Message::method_call(
            Some(LOGIN1_NAME),
            &s1_path,
            Some(PROPERTIES_IFACE),
            "Set",
            vec![
                Value::str(LOGIN1_INTERFACE_SESSION),
                Value::str("Desktop"),
                Value::Variant(Box::new(Value::str("x"))),
            ],
        );
        set_call.sender = Some(":1.5".into());
        let (rep, _, _) = mgr.handle_call(&set_call, 1000);
        assert_eq!(rep.error_name.as_deref(), Some(errors::PROPERTY_READ_ONLY));
    }
}
