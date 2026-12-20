//! Kobject uevent formatting and synthetic uevent trigger parsing.
//!
//! Follows Linux's public kobject uevent wire format and `sysfs` `uevent`
//! file trigger ABI (`Documentation/ABI/testing/sysfs-uevent`).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Kobject uevent actions accepted by `/sys/.../uevent` and sent over
/// `NETLINK_KOBJECT_UEVENT`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Add,
    Remove,
    Change,
    Move,
    Online,
    Offline,
    Bind,
    Unbind,
}

impl Action {
    /// Lowercase wire name of this action.
    pub const fn as_str(self) -> &'static str {
        match self {
            Action::Add => "add",
            Action::Remove => "remove",
            Action::Change => "change",
            Action::Move => "move",
            Action::Online => "online",
            Action::Offline => "offline",
            Action::Bind => "bind",
            Action::Unbind => "unbind",
        }
    }

    /// Parse an action token (trimmed).
    pub fn parse(s: &str) -> Option<Action> {
        match s {
            "add" => Some(Action::Add),
            "remove" => Some(Action::Remove),
            "change" => Some(Action::Change),
            "move" => Some(Action::Move),
            "online" => Some(Action::Online),
            "offline" => Some(Action::Offline),
            "bind" => Some(Action::Bind),
            "unbind" => Some(Action::Unbind),
            _ => None,
        }
    }
}

/// Parsed synthetic uevent written to a `/sys/.../uevent` attribute file.
///
/// Format (`Documentation/ABI/testing/sysfs-uevent`):
/// `ACTION [UUID [KEY=VALUE ...]]` with optional trailing whitespace/newline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SynthTrigger {
    pub action: Action,
    pub uuid: Option<String>,
    pub args: Vec<(String, String)>,
}

impl SynthTrigger {
    /// Parse raw bytes written to `/sys/.../uevent`.
    pub fn parse(bytes: &[u8]) -> Option<SynthTrigger> {
        let s = core::str::from_utf8(bytes).ok()?;
        let trimmed = s.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0');
        let mut parts = trimmed.split_ascii_whitespace();
        let action = Action::parse(parts.next()?)?;
        let uuid = parts.next().map(ToString::to_string);
        let mut args = Vec::new();
        for tok in parts {
            let (k, v) = tok.split_once('=')?;
            if k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return None;
            }
            args.push((k.to_string(), v.to_string()));
        }
        Some(SynthTrigger { action, uuid, args })
    }
}

/// A sysfs device's static uevent metadata, shared between reading its
/// `uevent` file and synthesizing a kobject uevent on write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UeventDevice {
    /// Device path relative to `/sys`, always starting with `/` (e.g.
    /// `"/devices/platform/i8042/serio0/input/input0/event0"`).
    pub devpath: String,
    /// Subsystem name (e.g. `"input"`, `"drm"`, `"pci"`, `"tty"`).
    pub subsystem: String,
    /// Device-specific `KEY=VALUE` properties.
    pub props: Vec<(String, String)>,
}

impl UeventDevice {
    /// Create a new device descriptor, normalizing `devpath` to have a leading `/`.
    pub fn new(devpath: &str, subsystem: &str, props: Vec<(String, String)>) -> Self {
        let devpath = if devpath.starts_with('/') { devpath.to_string() } else { format!("/{devpath}") };
        Self { devpath, subsystem: subsystem.to_string(), props }
    }

    /// Format the contents of `/sys/.../uevent` when read.
    pub fn uevent_file_text(&self) -> String {
        format_uevent_file(&self.props)
    }

    /// Build a [`Uevent`] for `action` (with `seqnum = 0`, assigned by the bus).
    pub fn to_uevent(&self, action: Action) -> Uevent {
        Uevent {
            action,
            devpath: self.devpath.clone(),
            subsystem: self.subsystem.clone(),
            seqnum: 0,
            props: self.props.clone(),
        }
    }

    /// Build a [`Uevent`] from a parsed [`SynthTrigger`], appending
    /// `SYNTH_UUID` and `SYNTH_ARG_<KEY>` when provided.
    pub fn to_synth_uevent(&self, trigger: &SynthTrigger) -> Uevent {
        let mut u = self.to_uevent(trigger.action);
        if let Some(uuid) = &trigger.uuid {
            u.props.push(("SYNTH_UUID".to_string(), uuid.clone()));
            for (k, v) in &trigger.args {
                u.props.push((format!("SYNTH_ARG_{k}"), v.clone()));
            }
        }
        u
    }
}

/// A kernel kobject uevent message ready for `NETLINK_KOBJECT_UEVENT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uevent {
    pub action: Action,
    pub devpath: String,
    pub subsystem: String,
    pub seqnum: u64,
    pub props: Vec<(String, String)>,
}

impl Uevent {
    /// Encode in Linux's NUL-delimited kobject uevent wire format:
    /// `<action>@<devpath>\0ACTION=<action>\0DEVPATH=<devpath>\0SUBSYSTEM=<subsystem>\0...SEQNUM=<seqnum>\0`.
    pub fn format_kobject(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(256);
        let act = self.action.as_str();
        out.extend_from_slice(act.as_bytes());
        out.push(b'@');
        out.extend_from_slice(self.devpath.as_bytes());
        out.push(0);

        push_kv(&mut out, "ACTION", act);
        push_kv(&mut out, "DEVPATH", &self.devpath);
        push_kv(&mut out, "SUBSYSTEM", &self.subsystem);
        for (k, v) in &self.props {
            push_kv(&mut out, k, v);
        }
        push_kv(&mut out, "SEQNUM", &format!("{}", self.seqnum));
        out
    }
}

fn push_kv(out: &mut Vec<u8>, k: &str, v: &str) {
    out.extend_from_slice(k.as_bytes());
    out.push(b'=');
    out.extend_from_slice(v.as_bytes());
    out.push(0);
}

/// Format `KEY=VALUE\n` lines as read from `/sys/.../uevent`.
pub fn format_uevent_file(props: &[(String, String)]) -> String {
    let mut out = String::new();
    for (k, v) in props {
        out.push_str(k);
        out.push('=');
        out.push_str(v);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn kobject_wire_format_has_header_and_nul_terminated_env() {
        let dev = UeventDevice::new(
            "devices/pci0000:00/0000:00:02.0/drm/card0",
            "drm",
            vec![
                ("MAJOR".into(), "226".into()),
                ("MINOR".into(), "0".into()),
                ("DEVNAME".into(), "dri/card0".into()),
                ("DEVTYPE".into(), "drm_minor".into()),
            ],
        );
        let mut ev = dev.to_uevent(Action::Add);
        ev.seqnum = 42;
        let wire = ev.format_kobject();
        let fields: Vec<&[u8]> = wire.split(|&b| b == 0).collect();
        assert_eq!(
            fields,
            vec![
                &b"add@/devices/pci0000:00/0000:00:02.0/drm/card0"[..],
                &b"ACTION=add"[..],
                &b"DEVPATH=/devices/pci0000:00/0000:00:02.0/drm/card0"[..],
                &b"SUBSYSTEM=drm"[..],
                &b"MAJOR=226"[..],
                &b"MINOR=0"[..],
                &b"DEVNAME=dri/card0"[..],
                &b"DEVTYPE=drm_minor"[..],
                &b"SEQNUM=42"[..],
                &b""[..],
            ]
        );
    }

    #[test]
    fn synth_trigger_parses_action_uuid_and_args() {
        let t = SynthTrigger::parse(b"add\n").unwrap();
        assert_eq!(t.action, Action::Add);
        assert_eq!(t.uuid, None);
        assert!(t.args.is_empty());

        let t2 = SynthTrigger::parse(b"change 1234-5678 FOO=bar BAZ=1\n").unwrap();
        assert_eq!(t2.action, Action::Change);
        assert_eq!(t2.uuid.as_deref(), Some("1234-5678"));
        assert_eq!(t2.args, vec![("FOO".into(), "bar".into()), ("BAZ".into(), "1".into())]);

        assert!(SynthTrigger::parse(b"bogus\n").is_none());
        assert!(SynthTrigger::parse(b"").is_none());
        assert!(SynthTrigger::parse(b"add uuid BAD-KEY=1").is_none());
    }
}
