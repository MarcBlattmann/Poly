//! Real multi-user POSIX account database and cross-world user identity.
//!
//! Reads and writes `/etc/passwd`, `/etc/group`, and `/etc/shadow` (using the
//! pure-Rust SHA-512 `$6$` crypt hasher/verifier in [`crate::crypt`]), allocates
//! non-root UIDs (`1000+`), manages supplementary desktop groups (`video`,
//! `render`, `input`, `audio`, `plugdev`, `sudo`, ...), and projects one unified
//! user identity across all three Poly personalities:
//!
//! - Linux: `/home/<user>` and `/run/user/<uid>`
//! - Windows: `USERNAME=<user>`, `USERPROFILE=C:\Users\<user>`, deterministic SID
//! - macOS: `/Users/<user>`

use crate::config::UserSessionConfig;
use crate::crypt::{CryptError, sha512_crypt, verify_sha512_crypt};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

/// Standard path for `/etc/passwd`.
pub const PASSWD_PATH: &str = "/etc/passwd";
/// Standard path for `/etc/group`.
pub const GROUP_PATH: &str = "/etc/group";
/// Standard path for `/etc/shadow`.
pub const SHADOW_PATH: &str = "/etc/shadow";
/// Standard path for unified cross-world home mappings.
pub const HOMES_CONF_PATH: &str = "/etc/poly/homes.conf";
/// Default interactive login shell for newly created human accounts.
pub const DEFAULT_SHELL: &str = "/bin/bash";
/// First UID assigned to regular human accounts.
pub const FIRST_HUMAN_UID: u32 = 1000;
/// Last UID assigned to regular human accounts (65534 is `nobody`).
pub const LAST_HUMAN_UID: u32 = 65533;
/// Default shadow `lastchg` day when no RTC clock is supplied (2024-10-04).
pub const DEFAULT_SHADOW_DAY: u64 = 20_000;

/// Standard supplementary groups granted to interactive desktop users.
pub const DESKTOP_GROUPS: &[(&str, u32)] = &[
    ("adm", 4),
    ("wheel", 10),
    ("sudo", 27),
    ("audio", 29),
    ("video", 44),
    ("plugdev", 46),
    ("input", 104),
    ("render", 105),
    ("netdev", 110),
];

/// Usernames reserved for system accounts and rejected when creating human users.
pub const RESERVED_USERNAMES: &[&str] = &[
    "root",
    "daemon",
    "bin",
    "sys",
    "sync",
    "games",
    "man",
    "lp",
    "mail",
    "news",
    "uucp",
    "proxy",
    "www-data",
    "backup",
    "list",
    "irc",
    "gnats",
    "nobody",
    "sudo",
    "wheel",
    "admin",
    "messagebus",
    "polkitd",
    "sshd",
    "systemd-network",
    "systemd-resolve",
    "systemd-timesync",
];

/// Errors returned by [`UserDatabase`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountError {
    EmptyUsername,
    UsernameTooLong,
    InvalidUsernameChars,
    ReservedUsername,
    DuplicateUser,
    UserNotFound,
    InvalidFullName,
    InvalidShell,
    UidExhausted,
    CannotRemoveSystemAccount,
    Crypt(CryptError),
}

impl From<CryptError> for AccountError {
    fn from(err: CryptError) -> Self {
        AccountError::Crypt(err)
    }
}

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AccountError::EmptyUsername => f.write_str("Username must not be empty."),
            AccountError::UsernameTooLong => f.write_str("Username must be 32 characters or fewer."),
            AccountError::InvalidUsernameChars => {
                f.write_str("Username must start with a lowercase letter or '_' and use [a-z0-9_-].")
            }
            AccountError::ReservedUsername => f.write_str("Username is reserved for a system account."),
            AccountError::DuplicateUser => f.write_str("User already exists."),
            AccountError::UserNotFound => f.write_str("User not found."),
            AccountError::InvalidFullName => f.write_str("Full name cannot contain ':' or control characters."),
            AccountError::InvalidShell => f.write_str("Login shell must be an absolute path without ':' or newlines."),
            AccountError::UidExhausted => f.write_str("No unused human UID remains in 1000..=65533."),
            AccountError::CannotRemoveSystemAccount => f.write_str("Refusing to remove a system account (uid < 1000)."),
            AccountError::Crypt(e) => fmt::Display::fmt(e, f),
        }
    }
}

/// Validate a POSIX username according to Debian/POSIX conventions.
pub fn validate_username(name: &str) -> Result<(), AccountError> {
    let bytes = name.as_bytes();
    if bytes.is_empty() {
        return Err(AccountError::EmptyUsername);
    }
    if bytes.len() > 32 {
        return Err(AccountError::UsernameTooLong);
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first == b'_') {
        return Err(AccountError::InvalidUsernameChars);
    }
    if !bytes.iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-') {
        return Err(AccountError::InvalidUsernameChars);
    }
    if RESERVED_USERNAMES.contains(&name) {
        return Err(AccountError::ReservedUsername);
    }
    Ok(())
}

/// Derive a deterministic Windows domain-local SID for `uid` using `disk_guid`.
pub fn derive_windows_sid(disk_guid_bytes: [u8; 16], uid: u32) -> String {
    let a = u32::from_le_bytes(disk_guid_bytes[0..4].try_into().unwrap());
    let b = u32::from_le_bytes(disk_guid_bytes[4..8].try_into().unwrap());
    let c = u32::from_le_bytes(disk_guid_bytes[8..12].try_into().unwrap());
    format!("S-1-5-21-{a}-{b}-{c}-{uid}")
}

/// Check whether a login shell represents a disabled / non-interactive account.
pub fn is_nologin_shell(shell: &str) -> bool {
    matches!(shell, "/usr/sbin/nologin" | "/sbin/nologin" | "/bin/false" | "/usr/bin/false")
}

/// One parsed line of `/etc/passwd`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswdEntry {
    pub name: String,
    pub password_field: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
}

impl PasswdEntry {
    pub fn to_line(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}:{}",
            self.name, self.password_field, self.uid, self.gid, self.gecos, self.home, self.shell
        )
    }
}

/// One parsed line of `/etc/group`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupEntry {
    pub name: String,
    pub password_field: String,
    pub gid: u32,
    pub members: Vec<String>,
}

impl GroupEntry {
    pub fn to_line(&self) -> String {
        format!("{}:{}:{}:{}", self.name, self.password_field, self.gid, self.members.join(","))
    }
}

/// One parsed line of `/etc/shadow`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowRecord {
    pub user: String,
    pub password_hash: String,
    pub last_change_day: String,
    pub min_days: String,
    pub max_days: String,
    pub warn_days: String,
    pub inactive: String,
    pub expire: String,
    pub reserved: String,
}

impl ShadowRecord {
    /// Construct a standard shadow record with `0:99999:7:::` aging fields.
    pub fn new(user: impl Into<String>, password_hash: impl Into<String>, last_change_day: u64) -> Self {
        Self {
            user: user.into(),
            password_hash: password_hash.into(),
            last_change_day: format!("{last_change_day}"),
            min_days: String::from("0"),
            max_days: String::from("99999"),
            warn_days: String::from("7"),
            inactive: String::new(),
            expire: String::new(),
            reserved: String::new(),
        }
    }

    /// Whether the account is locked or has no usable password hash.
    pub fn is_locked(&self) -> bool {
        let h = self.password_hash.trim();
        h.is_empty() || h == "*" || h.starts_with('!') || h == "x"
    }

    /// Verify a plaintext password against this entry's stored SHA-512 `$6$` hash.
    pub fn verify_password(&self, password: &str) -> bool {
        if self.is_locked() || !self.password_hash.starts_with("$6$") {
            return false;
        }
        verify_sha512_crypt(password.as_bytes(), &self.password_hash)
    }

    pub fn to_line(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}:{}:{}:{}",
            self.user,
            self.password_hash,
            self.last_change_day,
            self.min_days,
            self.max_days,
            self.warn_days,
            self.inactive,
            self.expire,
            self.reserved
        )
    }
}

/// Complete resolved user account with supplementary groups and unified
/// cross-world profile paths (`Linux` ↔ `Windows` ↔ `macOS`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserAccount {
    pub username: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
    pub groups: Vec<String>,
    pub group_gids: Vec<u32>,
}

impl UserAccount {
    /// Whether this account runs unprivileged (never `root`).
    pub const fn is_non_root(&self) -> bool {
        self.uid != 0 && self.gid != 0
    }

    /// Whether this is a regular loginable human account (`1000..=65533` with valid shell).
    pub fn is_human_loginable(&self) -> bool {
        (FIRST_HUMAN_UID..=LAST_HUMAN_UID).contains(&self.uid)
            && !self.username.is_empty()
            && !is_nologin_shell(&self.shell)
    }

    /// Matching Linux runtime directory (`/run/user/<uid>`).
    pub fn runtime_dir(&self) -> String {
        format!("/run/user/{}", self.uid)
    }

    /// Matching Windows personality profile path (`C:\Users\<user>`).
    pub fn windows_profile(&self) -> String {
        format!("C:\\Users\\{}", self.username)
    }

    /// Matching macOS personality home path (`/Users/<user>`).
    pub fn macos_home(&self) -> String {
        format!("/Users/{}", self.username)
    }

    /// Build the non-root session environment bridging Linux, Windows, and macOS identities.
    pub fn session_env(&self) -> Vec<(String, String)> {
        vec![
            (String::from("USER"), self.username.clone()),
            (String::from("LOGNAME"), self.username.clone()),
            (String::from("HOME"), self.home.clone()),
            (String::from("SHELL"), self.shell.clone()),
            (String::from("XDG_RUNTIME_DIR"), self.runtime_dir()),
            (String::from("USERNAME"), self.username.clone()),
            (String::from("USERPROFILE"), self.windows_profile()),
            (String::from("MACOS_HOME"), self.macos_home()),
        ]
    }

    /// Convert into the lightweight chooser row type used by [`crate::ChooserState`].
    pub fn to_chooser_account(&self, prefs: UserSessionConfig) -> crate::chooser::UserAccount {
        crate::chooser::UserAccount {
            name: self.username.clone(),
            uid: self.uid,
            gid: self.gid,
            home: self.home.clone(),
            prefs,
        }
    }
}

/// In-memory model of `/etc/passwd`, `/etc/group`, and `/etc/shadow`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserDatabase {
    pub passwd: Vec<PasswdEntry>,
    pub groups: Vec<GroupEntry>,
    pub shadow: Vec<ShadowRecord>,
}

impl UserDatabase {
    /// Create a fresh database seeded with `root`, `nobody`, and standard desktop groups.
    pub fn new_with_system_defaults() -> Self {
        let mut db = Self {
            passwd: vec![
                PasswdEntry {
                    name: String::from("root"),
                    password_field: String::from("x"),
                    uid: 0,
                    gid: 0,
                    gecos: String::from("root"),
                    home: String::from("/root"),
                    shell: String::from("/bin/sh"),
                },
                PasswdEntry {
                    name: String::from("nobody"),
                    password_field: String::from("x"),
                    uid: 65534,
                    gid: 65534,
                    gecos: String::from("nobody"),
                    home: String::from("/nonexistent"),
                    shell: String::from("/usr/sbin/nologin"),
                },
            ],
            groups: vec![GroupEntry {
                name: String::from("root"),
                password_field: String::from("x"),
                gid: 0,
                members: Vec::new(),
            }],
            shadow: vec![
                ShadowRecord::new("root", "*", DEFAULT_SHADOW_DAY),
                ShadowRecord::new("nobody", "*", DEFAULT_SHADOW_DAY),
            ],
        };
        for &(name, gid) in DESKTOP_GROUPS {
            db.ensure_group(name, gid);
        }
        db
    }

    /// Parse `/etc/passwd`, `/etc/group`, and `/etc/shadow` text into a [`UserDatabase`].
    pub fn parse(passwd_text: &str, group_text: &str, shadow_text: &str) -> Self {
        Self { passwd: parse_passwd(passwd_text), groups: parse_group(group_text), shadow: parse_shadow(shadow_text) }
    }

    /// Serialize `/etc/passwd`.
    pub fn to_passwd_text(&self) -> String {
        let mut out = String::new();
        for e in &self.passwd {
            out.push_str(&e.to_line());
            out.push('\n');
        }
        out
    }

    /// Serialize `/etc/group`.
    pub fn to_group_text(&self) -> String {
        let mut out = String::new();
        for g in &self.groups {
            out.push_str(&g.to_line());
            out.push('\n');
        }
        out
    }

    /// Serialize `/etc/shadow`.
    pub fn to_shadow_text(&self) -> String {
        let mut out = String::new();
        for s in &self.shadow {
            out.push_str(&s.to_line());
            out.push('\n');
        }
        out
    }

    /// Allocate the lowest unused human UID (`1000..=65533`).
    pub fn next_uid(&self) -> Result<u32, AccountError> {
        let mut candidate = FIRST_HUMAN_UID;
        while candidate <= LAST_HUMAN_UID {
            let uid_taken = self.passwd.iter().any(|p| p.uid == candidate);
            let gid_taken = self.groups.iter().any(|g| g.gid == candidate);
            if !uid_taken && !gid_taken {
                return Ok(candidate);
            }
            candidate += 1;
        }
        Err(AccountError::UidExhausted)
    }

    /// Ensure a group with `name` and `gid` exists.
    pub fn ensure_group(&mut self, name: &str, gid: u32) {
        if !self.groups.iter().any(|g| g.name == name) {
            self.groups.push(GroupEntry {
                name: name.to_string(),
                password_field: String::from("x"),
                gid,
                members: Vec::new(),
            });
        }
    }

    /// Add `username` as a member of `group_name` (if the group exists and isn't already listed).
    pub fn add_user_to_group(&mut self, username: &str, group_name: &str) -> bool {
        let Some(group) = self.groups.iter_mut().find(|g| g.name == group_name) else {
            return false;
        };
        if !group.members.iter().any(|m| m == username) {
            group.members.push(username.to_string());
        }
        true
    }

    /// Create a new non-root user with a SHA-512 `$6$` password hash, private group,
    /// and membership in `supplementary_groups`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_user(
        &mut self,
        username: &str,
        full_name: &str,
        password: &str,
        salt: &str,
        shell: Option<&str>,
        shadow_day: u64,
        crypt_rounds: Option<u32>,
        supplementary_groups: &[&str],
    ) -> Result<UserAccount, AccountError> {
        validate_username(username)?;
        if self.passwd.iter().any(|p| p.name == username) {
            return Err(AccountError::DuplicateUser);
        }
        if full_name.chars().any(|c| c == ':' || c.is_control()) {
            return Err(AccountError::InvalidFullName);
        }
        let shell = shell.unwrap_or(DEFAULT_SHELL);
        if !shell.starts_with('/') || shell.contains(':') || shell.chars().any(char::is_control) {
            return Err(AccountError::InvalidShell);
        }
        let hash = sha512_crypt(password.as_bytes(), salt, crypt_rounds)?;
        let uid = self.next_uid()?;
        let gid = uid;
        let gecos = if full_name.trim().is_empty() { username.to_string() } else { full_name.trim().to_string() };
        let home = format!("/home/{username}");

        self.passwd.push(PasswdEntry {
            name: username.to_string(),
            password_field: String::from("x"),
            uid,
            gid,
            gecos,
            home,
            shell: shell.to_string(),
        });
        self.shadow.push(ShadowRecord::new(username, hash, shadow_day));
        for &gname in supplementary_groups {
            if let Some(&(_, default_gid)) = DESKTOP_GROUPS.iter().find(|&&(n, _)| n == gname) {
                self.ensure_group(gname, default_gid);
            }
            self.add_user_to_group(username, gname);
        }
        self.ensure_group(username, gid);

        Ok(self.get_user(username).expect("just inserted"))
    }

    /// Create a regular desktop user belonging to all standard [`DESKTOP_GROUPS`].
    pub fn create_desktop_user(
        &mut self,
        username: &str,
        full_name: &str,
        password: &str,
        salt: &str,
        shadow_day: u64,
        crypt_rounds: Option<u32>,
    ) -> Result<UserAccount, AccountError> {
        let groups: Vec<&str> = DESKTOP_GROUPS.iter().map(|&(n, _)| n).collect();
        self.create_user(username, full_name, password, salt, None, shadow_day, crypt_rounds, &groups)
    }

    /// Update an existing user's password hash in `/etc/shadow`.
    pub fn set_password(
        &mut self,
        username: &str,
        password: &str,
        salt: &str,
        shadow_day: u64,
        crypt_rounds: Option<u32>,
    ) -> Result<(), AccountError> {
        if !self.passwd.iter().any(|p| p.name == username) {
            return Err(AccountError::UserNotFound);
        }
        let hash = sha512_crypt(password.as_bytes(), salt, crypt_rounds)?;
        if let Some(rec) = self.shadow.iter_mut().find(|s| s.user == username) {
            rec.password_hash = hash;
            rec.last_change_day = format!("{shadow_day}");
        } else {
            self.shadow.push(ShadowRecord::new(username, hash, shadow_day));
        }
        Ok(())
    }

    /// Remove a non-system user from `/etc/passwd`, `/etc/shadow`, and `/etc/group`.
    pub fn remove_user(&mut self, username: &str) -> Result<(), AccountError> {
        let Some(pos) = self.passwd.iter().position(|p| p.name == username) else {
            return Err(AccountError::UserNotFound);
        };
        if self.passwd[pos].uid < FIRST_HUMAN_UID {
            return Err(AccountError::CannotRemoveSystemAccount);
        }
        let removed_gid = self.passwd[pos].gid;
        self.passwd.remove(pos);
        self.shadow.retain(|s| s.user != username);
        for g in &mut self.groups {
            g.members.retain(|m| m != username);
        }
        self.groups.retain(|g| !(g.name == username && g.gid == removed_gid && g.members.is_empty()));
        Ok(())
    }

    /// Verify `password` for `username` against `/etc/shadow`.
    pub fn verify_password(&self, username: &str, password: &str) -> bool {
        self.shadow.iter().find(|s| s.user == username).is_some_and(|s| s.verify_password(password))
    }

    /// Authenticate a non-root human user against `/etc/shadow` and return their full account.
    pub fn authenticate(&self, username: &str, password: &str) -> Option<UserAccount> {
        let account = self.get_user(username)?;
        if !account.is_non_root() || !account.is_human_loginable() {
            return None;
        }
        if self.verify_password(username, password) { Some(account) } else { None }
    }

    /// List supplementary group names for `username`.
    pub fn groups_for_user(&self, username: &str) -> Vec<String> {
        self.groups.iter().filter(|g| g.members.iter().any(|m| m == username)).map(|g| g.name.clone()).collect()
    }

    /// List supplementary group GIDs for `username`.
    pub fn group_gids_for_user(&self, username: &str) -> Vec<u32> {
        self.groups.iter().filter(|g| g.members.iter().any(|m| m == username)).map(|g| g.gid).collect()
    }

    /// Resolve a user account with its supplementary groups and GIDs.
    pub fn get_user(&self, username: &str) -> Option<UserAccount> {
        let p = self.passwd.iter().find(|p| p.name == username)?;
        Some(self.account_from_passwd(p))
    }

    /// List all loginable human accounts (`1000..=65533` with a non-disabled shell).
    pub fn human_users(&self) -> Vec<UserAccount> {
        self.passwd
            .iter()
            .filter(|p| {
                (FIRST_HUMAN_UID..=LAST_HUMAN_UID).contains(&p.uid) && !p.name.is_empty() && !is_nologin_shell(&p.shell)
            })
            .map(|p| self.account_from_passwd(p))
            .collect()
    }

    /// Render `/etc/poly/homes.conf` for `username` (unified Linux/Windows/macOS profile map).
    pub fn homes_conf(&self, username: &str, disk_guid_bytes: Option<[u8; 16]>) -> Option<String> {
        let acct = self.get_user(username)?;
        let mut out = format!(
            "# Unified cross-personality home directory mapping\n\
             username={}\n\
             uid={}\n\
             gid={}\n\
             linux-home={}\n\
             windows-profile={}\n",
            acct.username,
            acct.uid,
            acct.gid,
            acct.home,
            acct.windows_profile(),
        );
        if let Some(guid) = disk_guid_bytes {
            out.push_str(&format!("windows-sid={}\n", derive_windows_sid(guid, acct.uid)));
        }
        out.push_str(&format!("macos-home={}\n", acct.macos_home()));
        Some(out)
    }

    fn account_from_passwd(&self, p: &PasswdEntry) -> UserAccount {
        UserAccount {
            username: p.name.clone(),
            uid: p.uid,
            gid: p.gid,
            gecos: p.gecos.clone(),
            home: p.home.clone(),
            shell: p.shell.clone(),
            groups: self.groups_for_user(&p.name),
            group_gids: self.group_gids_for_user(&p.name),
        }
    }
}

/// Parse `/etc/passwd` entries.
pub fn parse_passwd(text: &str) -> Vec<PasswdEntry> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split(':');
        let (Some(name), Some(pw), Some(uid_s), Some(gid_s), Some(gecos), Some(home), shell) = (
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
        if name.is_empty() {
            continue;
        }
        entries.push(PasswdEntry {
            name: name.to_string(),
            password_field: pw.to_string(),
            uid,
            gid,
            gecos: gecos.to_string(),
            home: home.to_string(),
            shell: shell.to_string(),
        });
    }
    entries
}

/// Parse `/etc/group` entries.
pub fn parse_group(text: &str) -> Vec<GroupEntry> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split(':');
        let (Some(name), Some(pw), Some(gid_s), members_raw) =
            (fields.next(), fields.next(), fields.next(), fields.next().unwrap_or(""))
        else {
            continue;
        };
        let Ok(gid) = gid_s.parse::<u32>() else { continue };
        if name.is_empty() {
            continue;
        }
        let members =
            members_raw.split(',').map(str::trim).filter(|m| !m.is_empty()).map(ToString::to_string).collect();
        entries.push(GroupEntry { name: name.to_string(), password_field: pw.to_string(), gid, members });
    }
    entries
}

/// Parse `/etc/shadow` entries.
pub fn parse_shadow(text: &str) -> Vec<ShadowRecord> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split(':');
        let (Some(user), Some(hash)) = (fields.next(), fields.next()) else { continue };
        if user.is_empty() {
            continue;
        }
        entries.push(ShadowRecord {
            user: user.to_string(),
            password_hash: hash.to_string(),
            last_change_day: fields.next().unwrap_or("").to_string(),
            min_days: fields.next().unwrap_or("").to_string(),
            max_days: fields.next().unwrap_or("").to_string(),
            warn_days: fields.next().unwrap_or("").to_string(),
            inactive: fields.next().unwrap_or("").to_string(),
            expire: fields.next().unwrap_or("").to_string(),
            reserved: fields.next().unwrap_or("").to_string(),
        });
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_multi_user_accounts_with_sha512_groups_and_cross_world_profiles() {
        let mut db = UserDatabase::new_with_system_defaults();
        let alice =
            db.create_desktop_user("alice", "Alice Example", "AlicePass1!", "aliceslt", 20_500, Some(1_000)).unwrap();
        let bob = db
            .create_user(
                "bob",
                "Bob Builder",
                "BobSecret2!",
                "bobsalt1",
                Some("/bin/zsh"),
                20_501,
                Some(1_000),
                &["video", "audio"],
            )
            .unwrap();

        assert_eq!(alice.uid, 1000);
        assert_eq!(alice.gid, 1000);
        assert!(alice.is_non_root());
        assert_eq!(alice.home, "/home/alice");
        assert_eq!(alice.windows_profile(), "C:\\Users\\alice");
        assert_eq!(alice.macos_home(), "/Users/alice");
        assert_eq!(alice.runtime_dir(), "/run/user/1000");
        assert!(alice.groups.contains(&String::from("video")));
        assert!(alice.groups.contains(&String::from("render")));
        assert!(alice.groups.contains(&String::from("input")));
        assert!(alice.groups.contains(&String::from("audio")));
        assert!(alice.groups.contains(&String::from("plugdev")));
        assert!(alice.groups.contains(&String::from("sudo")));
        assert!(alice.group_gids.contains(&44));
        assert!(alice.group_gids.contains(&27));

        let env = alice.session_env();
        assert!(env.contains(&("USER".into(), "alice".into())));
        assert!(env.contains(&("LOGNAME".into(), "alice".into())));
        assert!(env.contains(&("HOME".into(), "/home/alice".into())));
        assert!(env.contains(&("XDG_RUNTIME_DIR".into(), "/run/user/1000".into())));
        assert!(env.contains(&("USERNAME".into(), "alice".into())));
        assert!(env.contains(&("USERPROFILE".into(), "C:\\Users\\alice".into())));
        assert!(env.contains(&("MACOS_HOME".into(), "/Users/alice".into())));

        assert_eq!(bob.uid, 1001);
        assert_eq!(bob.gid, 1001);
        assert_eq!(bob.groups, ["audio", "video"]);

        // Authentication refuses wrong password, root, and locked accounts.
        assert_eq!(db.authenticate("alice", "AlicePass1!").unwrap().uid, 1000);
        assert!(db.authenticate("alice", "wrong").is_none());
        assert!(db.authenticate("root", "").is_none());
        assert!(db.authenticate("nobody", "").is_none());

        // Round-trip serialization of /etc/passwd, /etc/group, /etc/shadow.
        let reparsed = UserDatabase::parse(&db.to_passwd_text(), &db.to_group_text(), &db.to_shadow_text());
        assert_eq!(reparsed, db);
        assert_eq!(reparsed.human_users().len(), 2);

        // Reserved, duplicate, and invalid usernames rejected.
        assert_eq!(validate_username("root"), Err(AccountError::ReservedUsername));
        assert_eq!(validate_username("Alice"), Err(AccountError::InvalidUsernameChars));
        assert_eq!(
            db.create_desktop_user("alice", "Dup", "ValidPass1!", "saltsalt", 20_502, Some(1_000)),
            Err(AccountError::DuplicateUser)
        );

        // Password update & removal guard.
        db.set_password("bob", "NewBobPass3!", "newsalt1", 20_505, Some(1_000)).unwrap();
        assert!(!db.verify_password("bob", "BobSecret2!"));
        assert!(db.verify_password("bob", "NewBobPass3!"));
        assert_eq!(db.remove_user("root"), Err(AccountError::CannotRemoveSystemAccount));
        db.remove_user("bob").unwrap();
        assert!(db.get_user("bob").is_none());
        assert_eq!(db.human_users().len(), 1);

        // Homes config matches unified cross-world profile.
        let homes = db.homes_conf("alice", Some([1; 16])).unwrap();
        assert!(homes.contains("linux-home=/home/alice\n"));
        assert!(homes.contains("windows-profile=C:\\Users\\alice\n"));
        assert!(homes.contains("macos-home=/Users/alice\n"));
        assert!(homes.contains("windows-sid=S-1-5-21-"));
    }
}
