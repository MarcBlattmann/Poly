//! Security in the object manager (ADR 0171): access tokens and who holds
//! them, and the security descriptor of each object.
//!
//! - Every process has a primary token and a thread may have an
//!   impersonation token ([`ObjectSecurity::effective`] is the one a
//!   request is checked with: the thread's, else the process's).
//! - A token is an object of type `Token` whose cookie is the token's id;
//!   its contents ([`poly_security::token::Token`]) are kept here. A process
//!   or thread holds a pointer reference on its token's object, so the token
//!   lives as long as a handle, a process or a thread uses it.
//! - An object may have a security descriptor (self-relative bytes). Opening
//!   an object that has one is checked against the caller's effective token
//!   ([`poly_security::access::check`]); one without is not checked. A new
//!   named object gets a default descriptor from its creator's token, an
//!   explicit one from `OBJECT_ATTRIBUTES` is completed with the defaults.
//!   Kernel-mode callers are not checked (Learn: `ObOpenObjectByPointer`).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use poly_security::access::{self, GenericMapping as SecMapping};
use poly_security::acl;
use poly_security::inherit::Stored;
use poly_security::sd::{self, Parts};
use poly_security::sdops;
use poly_security::token::{POLY_TOKEN_LUID, SE_PRIVILEGE_ENABLED, Token};

use crate::access::{AccessMask, Mode, Privileges};
use crate::object::{ObjectId, ObjectType};
use crate::status::*;
use crate::wait::ThreadRef;
use crate::{Caller, NewObject, ObjectManager, ProcessId};

/// A token and its object.
#[derive(Clone, Debug)]
pub struct TokenEntry {
    pub token: Token,
    pub object: ObjectId,
}

/// Tokens and descriptors.
#[derive(Debug)]
pub struct ObjectSecurity {
    tokens: BTreeMap<u64, TokenEntry>,
    process: BTreeMap<ProcessId, u64>,
    thread: BTreeMap<ThreadRef, u64>,
    sds: BTreeMap<ObjectId, Vec<u8>>,
    next_luid: u64,
    /// The descriptors of [`DefaultSd`], built once.
    file_sd: Vec<u8>,
    key_sd: Vec<u8>,
    /// What was set on files and keys by path (`poly_security::inherit`), and
    /// the path of each object that has one.
    paths: BTreeMap<String, Stored>,
    object_path: BTreeMap<ObjectId, (String, bool)>,
}

/// The descriptor a file system or the registry gives what it makes
/// (ADR 0171; the real ones are inherited from the parent, which Poly's
/// file systems do not store, so this is the common NTFS / registry shape):
/// owner Administrators, group SYSTEM, SYSTEM and Administrators full,
/// Users and RESTRICTED read (and execute for files). Files also let
/// Authenticated Users modify (a folder under the user profile or the temp
/// folder) and Everyone read and execute (what `KnownDlls` gives a
/// restricted token on Windows: the system DLLs load for any token), and `ALL APPLICATION
/// PACKAGES` and `ALL RESTRICTED APPLICATION PACKAGES` read and execute (what `C:\Windows` gives
/// an AppContainer on Windows: its processes load the system DLLs, ADR 0196; Poly's volumes keep no
/// descriptors of their own, so a container reads what Everyone reads).
/// How [`ObjectManager::replace_security_as`] keeps the DACL set on a file or key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreMode {
    /// Exactly as given (`NtSetSecurityObject` without `SE_DACL_AUTO_INHERIT_REQ`).
    Verbatim,
    /// As explicit ACEs to which the parents' inheritable ones are added
    /// (`SE_DACL_AUTO_INHERIT_REQ`: `SetSecurityInfo`, `SetNamedSecurityInfoW`).
    Inherit,
    /// As the path kept it before.
    Keep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultSd {
    File,
    Key,
}

const FILE_SDDL: &str = "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1301bf;;;AU)(A;OICI;FRFX;;;BU)(A;OICI;FRFX;;;RC)(A;OICI;FRFX;;;WD)(A;OICI;FRFX;;;AC)(A;OICI;FRFX;;;S-1-15-2-2)";
const KEY_SDDL: &str =
    "O:BAG:SYD:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)(A;CI;KR;;;RC)(A;CI;KR;;;AC)(A;CI;KR;;;S-1-15-2-2)";

fn sddl(s: &str) -> Vec<u8> {
    let w: Vec<u16> = s.encode_utf16().collect();
    let rel = poly_security::sdstr::parse(&w).expect("the built-in descriptor is valid SDDL");
    // The group of what the administrator makes is the primary group "None".
    let mut parts = Parts::from_relative(&rel).expect("a descriptor we just parsed");
    parts.group = Some(poly_security::sid::domain_relative(poly_security::sid::rid::DOMAIN_GROUP_RID_USERS).to_bytes());
    parts.to_relative()
}

/// The key of a path in the store of descriptors set by path: `prefix`
/// (which volume or hive), then the components of `path` (a UTF-16 string
/// with backslashes) upper-cased, joined by backslashes.
pub fn path_key(prefix: &str, path: &[u16]) -> String {
    let mut out = String::with_capacity(prefix.len() + path.len() + 1);
    out.push_str(prefix);
    let mut i = 0;
    while i < path.len() {
        while i < path.len() && path[i] == b'\\' as u16 {
            i += 1;
        }
        if i >= path.len() {
            break;
        }
        out.push('\\');
        let start = i;
        while i < path.len() && path[i] != b'\\' as u16 {
            i += 1;
        }
        let comp = &path[start..i];
        if comp.iter().all(|&u| u < 0x80) {
            for &u in comp {
                out.push((u as u8).to_ascii_uppercase() as char);
            }
        } else {
            for ch in char::decode_utf16(comp.iter().copied()) {
                let c = ch.unwrap_or(char::REPLACEMENT_CHARACTER);
                for up in c.to_uppercase() {
                    out.push(up);
                }
            }
        }
    }
    out
}

impl Default for ObjectSecurity {
    fn default() -> Self {
        Self::new()
    }
}

impl ObjectSecurity {
    pub fn new() -> ObjectSecurity {
        ObjectSecurity {
            tokens: BTreeMap::new(),
            process: BTreeMap::new(),
            thread: BTreeMap::new(),
            sds: BTreeMap::new(),
            next_luid: POLY_TOKEN_LUID + 0x100,
            file_sd: sddl(FILE_SDDL),
            key_sd: sddl(KEY_SDDL),
            paths: BTreeMap::new(),
            object_path: BTreeMap::new(),
        }
    }

    /// A new locally unique id (for a token).
    pub fn new_luid(&mut self) -> u64 {
        self.next_luid += 1;
        self.next_luid
    }

    pub fn token(&self, id: u64) -> Option<&Token> {
        self.tokens.get(&id).map(|e| &e.token)
    }

    pub fn token_mut(&mut self, id: u64) -> Option<&mut Token> {
        self.tokens.get_mut(&id).map(|e| &mut e.token)
    }

    pub fn token_object(&self, id: u64) -> Option<ObjectId> {
        self.tokens.get(&id).map(|e| e.object)
    }

    /// The id of `pid`'s primary token.
    pub fn process_token(&self, pid: ProcessId) -> Option<u64> {
        self.process.get(&pid).copied()
    }

    /// The id of `thread`'s impersonation token.
    pub fn thread_token(&self, thread: ThreadRef) -> Option<u64> {
        self.thread.get(&thread).copied()
    }

    /// The token a request by `thread` of `process` is checked with.
    pub fn effective(&self, process: ProcessId, thread: ThreadRef) -> Option<u64> {
        self.thread_token(thread).or_else(|| self.process_token(process))
    }

    /// Whether the impersonation token of `thread` is only an identification token for the
    /// access checks of its requests: its integrity level is higher than the process token's and
    /// the process token holds no `SeImpersonatePrivilege` (Learn: "Impersonation Levels" and
    /// "Mandatory Integrity Control"; the `LoadLibraryExW` sheet: an Untrusted process whose
    /// main thread got a Low token ends with `STATUS_BAD_IMPERSONATION_LEVEL`). An impersonation
    /// token of the anonymous or identification level is one too (Learn, "Impersonation Levels":
    /// the server "cannot impersonate the client"; the ImpersonateNamedPipeClient sheet's `levels`:
    /// opening a file then fails with 1346). Opening anything under such a token fails with that
    /// status.
    pub fn impersonation_downgraded(&self, process: ProcessId, thread: ThreadRef) -> bool {
        let Some(t) = self.thread_token(thread).and_then(|t| self.token(t)) else { return false };
        if t.kind == poly_security::token::TOKEN_IMPERSONATION && t.level < poly_security::token::SECURITY_IMPERSONATION
        {
            return true;
        }
        let Some(p) = self.process_token(process).and_then(|p| self.token(p)) else { return false };
        const SE_IMPERSONATE_PRIVILEGE: u32 = 29;
        t.integrity_rid() > p.integrity_rid() && !p.privileges.iter().any(|&(l, _)| l == SE_IMPERSONATE_PRIVILEGE)
    }

    /// The stored descriptor of `object` (self-relative).
    pub fn sd(&self, object: ObjectId) -> Option<&[u8]> {
        self.sds.get(&object).map(Vec::as_slice)
    }

    pub fn has_sd(&self, object: ObjectId) -> bool {
        self.sds.contains_key(&object)
    }

    /// Tokens held.
    pub fn token_count(&self) -> usize {
        self.tokens.len()
    }

    /// Security descriptors held for live objects.
    pub fn sd_count(&self) -> usize {
        self.sds.len()
    }

    /// Object-to-path security entries held.
    pub fn object_path_count(&self) -> usize {
        self.object_path.len()
    }

    /// Process primary token bindings held.
    pub fn process_token_count(&self) -> usize {
        self.process.len()
    }

    /// Thread impersonation token bindings held.
    pub fn thread_token_count(&self) -> usize {
        self.thread.len()
    }

    pub(crate) fn on_object_deleted(&mut self, id: ObjectId, kind: ObjectType, cookie: u64) {
        self.sds.remove(&id);
        self.object_path.remove(&id);
        if kind == ObjectType::Token {
            self.tokens.remove(&cookie);
        }
    }
}

/// `GENERIC_MAPPING` of an object type, as the security crate's.
pub fn mapping_of(kind: ObjectType) -> SecMapping {
    let m = kind.generic_mapping();
    SecMapping { read: m.read, write: m.write, execute: m.execute, all: m.all }
}

impl ObjectManager {
    /// A new token object (one pointer reference for the caller) holding
    /// `token` under a new id; its descriptor is derived from the token
    /// (owner, group, the default DACL it was made from).
    pub fn new_token(&mut self, mut token: Token, thread: ThreadRef) -> Result<(u64, ObjectId)> {
        let id = self.security.new_luid();
        token.id = id;
        let object = self.new_object(
            NewObject::Opaque { kind: ObjectType::Token, cookie: id, signaled: None, parse: false },
            thread,
        )?;
        let sd = token.object_sd().to_relative();
        self.security.sds.insert(object, sd);
        self.security.tokens.insert(id, TokenEntry { token, object });
        Ok((id, object))
    }

    /// Make token `id` the primary token of `pid` (it holds a pointer
    /// reference on the token's object; the old token's is dropped).
    pub fn set_process_token(&mut self, pid: ProcessId, id: u64) -> Result<()> {
        let object = self.security.token_object(id).ok_or(STATUS_INVALID_PARAMETER)?;
        self.reference(object)?;
        if let Some(old) = self.security.process.insert(pid, id)
            && let Some(o) = self.security.token_object(old)
        {
            let _ = self.dereference(o);
        }
        Ok(())
    }

    /// Make token `id` (or none) the impersonation token of `thread`.
    pub fn set_thread_token(&mut self, thread: ThreadRef, id: Option<u64>) -> Result<()> {
        if let Some(id) = id {
            let object = self.security.token_object(id).ok_or(STATUS_INVALID_PARAMETER)?;
            self.reference(object)?;
        }
        let old = match id {
            Some(id) => self.security.thread.insert(thread, id),
            None => self.security.thread.remove(&thread),
        };
        if let Some(old) = old
            && let Some(o) = self.security.token_object(old)
        {
            let _ = self.dereference(o);
        }
        Ok(())
    }

    /// A process ended: it no longer holds its token.
    pub fn forget_process_token(&mut self, pid: ProcessId) {
        if let Some(id) = self.security.process.remove(&pid)
            && let Some(o) = self.security.token_object(id)
        {
            let _ = self.dereference(o);
        }
    }

    /// A thread ended: it no longer holds an impersonation token.
    pub fn forget_thread_token(&mut self, thread: ThreadRef) {
        let _ = self.set_thread_token(thread, None);
    }

    /// An opaque object was deleted: forget its descriptor, and its token
    /// if it was one.
    pub fn security_object_deleted(&mut self, d: &crate::manager::Deleted) {
        self.security.sds.remove(&d.id);
        self.security.object_path.remove(&d.id);
        if d.kind == ObjectType::Token {
            self.security.tokens.remove(&d.cookie);
        }
    }

    /// The privileges of `caller`'s effective token (or the ones the caller
    /// says it has, without a token).
    pub fn effective_privileges(&self, caller: &Caller) -> Privileges {
        let Some(t) = self.security.effective(caller.process, caller.thread).and_then(|i| self.security.token(i))
        else {
            return caller.privileges;
        };
        let enabled = |luid: u32| t.privileges.iter().any(|&(l, a)| l == luid && a & SE_PRIVILEGE_ENABLED != 0);
        Privileges { create_permanent: enabled(16), security: enabled(8) }
    }

    /// Whether `caller`'s effective token holds privilege `luid`, enabled or not (no token: no).
    pub fn holds_privilege(&self, caller: &Caller, luid: u32) -> bool {
        self.security
            .effective(caller.process, caller.thread)
            .and_then(|i| self.security.token(i))
            .is_some_and(|t| t.privileges.iter().any(|&(l, _)| l == luid))
    }

    /// What `desired` access to `id` the descriptor leaves `caller`:
    /// `None` when nothing is to be checked (no descriptor, no token, a
    /// kernel-mode caller), else the access granted or why not.
    pub(crate) fn dacl_grant(
        &self,
        caller: &Caller,
        id: ObjectId,
        desired: AccessMask,
        force: bool,
    ) -> Option<Result<AccessMask>> {
        if caller.mode == Mode::Kernel && !force {
            return None;
        }
        let sd = self.security.sds.get(&id)?;
        let tid = self.security.effective(caller.process, caller.thread)?;
        if self.security.impersonation_downgraded(caller.process, caller.thread) {
            return Some(Err(STATUS_BAD_IMPERSONATION_LEVEL));
        }
        let token = self.security.token(tid)?;
        let parts = Parts::from_relative(sd)?;
        let kind = self.obj(id).header.kind;
        let mapping = mapping_of(kind);
        let want = mapping.map(desired);
        Some(match access::check(&parts, &token.check_view(), want, &mapping) {
            access::Outcome { status: Ok(()), granted, .. } => Ok(granted & !access::MAXIMUM_ALLOWED),
            access::Outcome { status: Err(poly_security::err::SecErr::PrivilegeNotHeld), .. } => {
                Err(STATUS_PRIVILEGE_NOT_HELD)
            }
            _ => Err(STATUS_ACCESS_DENIED),
        })
    }

    /// Give `id` (of type `kind`) its security descriptor: `explicit`
    /// (self-relative) completed with the defaults of `creator`'s token, its
    /// generic rights mapped. No token, no descriptor.
    pub fn assign_security(&mut self, id: ObjectId, kind: ObjectType, creator: Option<u64>, explicit: Option<&[u8]>) {
        let Some(token) = creator.and_then(|t| self.security.token(t)) else { return };
        let mapping = mapping_of(kind);
        let map = |m: u32| mapping.map(m);
        let mut parts = sdops::default_descriptor(token, &map);
        if matches!(
            kind,
            ObjectType::Process
                | ObjectType::Thread
                | ObjectType::Token
                | ObjectType::Job
                | ObjectType::WindowStation
                | ObjectType::Desktop
        ) {
            // Processes, threads and tokens carry their creator's integrity
            // as a mandatory label (the sheets: `S:AI(ML;;NW;;;HI)`).
            // Tokens: no write up; processes and threads: no read up either
            // (the sheets: 0x1 on the token, 0x3 on the process). So do window stations and
            // desktops (no write up: the `CreateDesktopW` sheet, a Low token cannot start on
            // objects made with the creator's default security).
            let policy = if matches!(
                kind,
                ObjectType::Token | ObjectType::Job | ObjectType::WindowStation | ObjectType::Desktop
            ) {
                1
            } else {
                3
            };
            parts.sacl = Some(sdops::label_sacl(token.integrity_rid(), policy));
            parts.control |= sd::SE_SACL_PRESENT | sd::SE_SACL_AUTO_INHERITED;
        }
        if let Some(e) = explicit.and_then(Parts::from_relative) {
            if let Some(o) = e.owner {
                parts.owner = Some(o);
            }
            if let Some(g) = e.group {
                parts.group = Some(g);
            }
            if e.control & sd::SE_DACL_PRESENT != 0 {
                parts.dacl = e.dacl.map(|d| sdops::trimmed_acl(&map_acl(&d, &map)));
                parts.control |=
                    e.control & (sd::SE_DACL_PROTECTED | sd::SE_DACL_AUTO_INHERITED | sd::SE_DACL_AUTO_INHERIT_REQ);
            }
            if e.control & sd::SE_SACL_PRESENT != 0 {
                parts.sacl = e.sacl.map(|a| sdops::trimmed_acl(&a));
                parts.control |= sd::SE_SACL_PRESENT;
            }
        }
        self.security.sds.insert(id, parts.to_relative());
    }

    /// Give `id` (a file or key object the file system or the registry just
    /// made) its [`DefaultSd`], so opening it is checked against the
    /// caller's token.
    pub fn assign_default_security(&mut self, id: ObjectId, which: DefaultSd) {
        let bytes = match which {
            DefaultSd::File => self.security.file_sd.clone(),
            DefaultSd::Key => self.security.key_sd.clone(),
        };
        self.security.sds.insert(id, bytes);
    }

    /// Give a new object made by `create_object` its descriptor: an
    /// explicit one from `OBJECT_ATTRIBUTES`, or the default for the kinds
    /// that have one when they are named.
    pub(crate) fn assign_new_security(
        &mut self,
        caller: &Caller,
        id: ObjectId,
        kind: ObjectType,
        explicit: Option<&[u8]>,
        named: bool,
    ) {
        let default_kind = matches!(
            kind,
            ObjectType::Event | ObjectType::Mutant | ObjectType::Semaphore | ObjectType::Timer | ObjectType::Section
        );
        // A job object has its descriptor named or not (the sheets).
        let always = kind == ObjectType::Job;
        if explicit.is_none() && !always && !(named && default_kind) {
            return;
        }
        let creator = self.security.effective(caller.process, caller.thread);
        self.assign_security(id, kind, creator, explicit);
    }

    /// A file or key just made with the descriptor of its creator's `SECURITY_ATTRIBUTES` or
    /// `OBJECT_ATTRIBUTES`: what the descriptor names is kept for its path as if it had been
    /// set on it (`replace_security_as`), the rest stays what the parents pass down. A descriptor
    /// that does not parse is left out.
    pub fn set_creation_security(&mut self, id: ObjectId, kind: ObjectType, explicit: &[u8]) {
        if let Some(parts) = Parts::from_relative(explicit) {
            let mode = if parts.control & sd::SE_DACL_PRESENT != 0 { StoreMode::Inherit } else { StoreMode::Keep };
            self.replace_security_as(id, kind, parts, mode);
        }
    }

    /// Replace the stored descriptor of `id` (generic rights mapped).
    pub fn replace_security(&mut self, id: ObjectId, kind: ObjectType, parts: Parts) {
        self.replace_security_as(id, kind, parts, StoreMode::Keep);
    }

    /// [`Self::replace_security`] with how a file's or key's DACL is kept ([`StoreMode`]).
    pub fn replace_security_as(&mut self, id: ObjectId, kind: ObjectType, mut parts: Parts, mode: StoreMode) {
        let mapping = mapping_of(kind);
        let map = |m: u32| mapping.map(m);
        parts.dacl = parts.dacl.map(|d| map_acl(&d, &map));
        if let Some((key, container)) = self.security.object_path.get(&id).cloned() {
            parts.dacl = parts.dacl.map(|d| sdops::trimmed_acl(&d));
            parts.sacl = parts.sacl.map(|a| sdops::trimmed_acl(&a));
            let before = self.security.paths.get(&key).cloned();
            let sacl_ai = before.as_ref().is_some_and(|s| s.sacl_auto_inherited)
                && parts.sacl == before.as_ref().and_then(|s| s.sacl.clone());
            let st = match mode {
                StoreMode::Keep => Stored {
                    owner: parts.owner.clone(),
                    group: parts.group.clone(),
                    dacl: before.as_ref().and_then(|s| s.dacl.clone()),
                    protected: before.as_ref().is_some_and(|s| s.protected),
                    sacl: parts.sacl.clone(),
                    verbatim: before.as_ref().is_some_and(|s| s.verbatim),
                    auto_inherited: before.as_ref().and_then(|s| s.auto_inherited),
                    sacl_auto_inherited: sacl_ai,
                    snapshot: before.as_ref().is_some_and(|s| s.snapshot),
                },
                StoreMode::Verbatim => {
                    // `RegSetKeySecurity` on a key: a non-NULL DACL with no `INHERITED_ACE` is
                    // stored protected (`0x9004`); a NULL DACL or one that carries inherited ACEs
                    // is stored unprotected (`0x8004`) (`RegSetKeySecurity.yaml`).
                    let protected = if kind == ObjectType::Key {
                        parts.control & sd::SE_DACL_PRESENT != 0
                            && parts.dacl.as_deref().is_some_and(|d| {
                                !poly_security::acl::aces_in(d)
                                    .iter()
                                    .any(|a| a.flags & poly_security::inherit::INHERITED != 0)
                            })
                    } else {
                        parts.control & sd::SE_DACL_PROTECTED != 0
                    };
                    Stored {
                        owner: parts.owner.clone(),
                        group: parts.group.clone(),
                        dacl: (parts.control & sd::SE_DACL_PRESENT != 0).then(|| parts.dacl.clone()),
                        protected,
                        sacl: parts.sacl.clone(),
                        verbatim: true,
                        auto_inherited: None,
                        sacl_auto_inherited: sacl_ai,
                        snapshot: false,
                    }
                }
                StoreMode::Inherit => {
                    // Inheritance flags mean nothing on a file: they are dropped.
                    if !container && let Some(d) = parts.dacl.take() {
                        let aces: Vec<_> = poly_security::acl::aces_in(&d)
                            .into_iter()
                            .map(|mut a| {
                                a.flags &= !0x0F;
                                a.bytes[1] = a.flags;
                                a
                            })
                            .collect();
                        parts.dacl = Some(sdops::acl_of(d[0], &aces));
                    }
                    let protected = parts.control & sd::SE_DACL_PROTECTED != 0;
                    // Protecting a DACL via `SetSecurityInfo` / `SetNamedSecurityInfoW` turns any
                    // copied inherited ACEs in the input into explicit ACEs (`INHERITED_ACE`
                    // cleared); an unprotected set keeps only explicit ACEs and inherits from the
                    // parent (`SetSecurityInfo.RegistryKey.yaml` `protected`, `stored`).
                    let dacl = (parts.control & sd::SE_DACL_PRESENT != 0).then(|| {
                        parts.dacl.as_deref().map(if protected {
                            poly_security::inherit::unmark_inherited_acl
                        } else {
                            poly_security::inherit::explicit_acl
                        })
                    });
                    Stored {
                        owner: parts.owner.clone(),
                        group: parts.group.clone(),
                        dacl,
                        protected,
                        sacl: parts.sacl.clone(),
                        verbatim: false,
                        auto_inherited: None,
                        sacl_auto_inherited: sacl_ai,
                        snapshot: false,
                    }
                }
            };
            self.security.paths.insert(key.clone(), st);
            if mode == StoreMode::Inherit {
                // Propagating an ancestor's DACL clears non-propagating child snapshots below it so
                // they resume inheriting from the updated ancestor.
                for (p, entry) in self.security.paths.iter_mut() {
                    if p.len() > key.len()
                        && p.starts_with(&key)
                        && p.as_bytes().get(key.len()) == Some(&b'\\')
                        && entry.snapshot
                    {
                        entry.dacl = None;
                        entry.protected = false;
                        entry.verbatim = false;
                        entry.auto_inherited = None;
                        entry.snapshot = false;
                    }
                }
            }
            let which = if kind == ObjectType::Key { DefaultSd::Key } else { DefaultSd::File };
            let affected: Vec<(ObjectId, String, bool)> = self
                .security
                .object_path
                .iter()
                .filter(|(_, (p, _))| {
                    p == &key
                        || (p.len() > key.len() && p.starts_with(&key) && p.as_bytes().get(key.len()) == Some(&b'\\'))
                })
                .map(|(&oid, (p, c))| (oid, p.clone(), *c))
                .collect();
            for (oid, p, c) in affected {
                let eff = self.path_descriptor(which, &p, c);
                self.security.sds.insert(oid, eff.to_relative());
            }
            return;
        }
        self.security.sds.insert(id, parts.to_relative());
    }

    /// Freeze an existing child key's effective DACL before a non-propagating `RegSetKeySecurity`
    /// modifies its parent (`RegSetKeySecurity.yaml` `no_propagation`). No-op if the child
    /// already has its own stored DACL.
    pub fn snapshot_key_security(&mut self, child_key: &str) {
        if self.security.paths.get(child_key).is_some_and(|s| s.dacl.is_some()) {
            return;
        }
        let eff = self.path_descriptor(DefaultSd::Key, child_key, true);
        let prev = self.security.paths.get(child_key).cloned();
        let st = Stored {
            owner: prev.as_ref().and_then(|s| s.owner.clone()).or(eff.owner),
            group: prev.as_ref().and_then(|s| s.group.clone()).or(eff.group),
            dacl: Some(eff.dacl),
            protected: eff.control & sd::SE_DACL_PROTECTED != 0,
            sacl: prev.as_ref().and_then(|s| s.sacl.clone()),
            verbatim: true,
            auto_inherited: Some(eff.control & sd::SE_DACL_AUTO_INHERITED != 0),
            sacl_auto_inherited: prev.as_ref().is_some_and(|s| s.sacl_auto_inherited),
            snapshot: true,
        };
        self.security.paths.insert(child_key.into(), st);
    }

    /// Seed the descriptor of a built-in registry key at `key` (`path_key("K", ...)`).
    /// When `sddl_text` omits `D:`, only owner/group/SACL inheritance are recorded and the key
    /// inherits its DACL from its parent.
    pub fn seed_key_security(&mut self, key: &str, sddl_text: &str, verbatim: bool, sacl_auto_inherited: bool) -> bool {
        let w: Vec<u16> = sddl_text.encode_utf16().collect();
        let Ok(rel) = poly_security::sdstr::parse(&w) else { return false };
        let Some(parts) = Parts::from_relative(&rel) else { return false };
        let dacl = (parts.control & sd::SE_DACL_PRESENT != 0).then(|| {
            if verbatim { parts.dacl.clone() } else { parts.dacl.as_deref().map(poly_security::inherit::explicit_acl) }
        });
        let st = Stored {
            owner: parts.owner,
            group: parts.group,
            dacl,
            protected: parts.control & sd::SE_DACL_PROTECTED != 0,
            sacl: parts.sacl,
            verbatim,
            auto_inherited: None,
            sacl_auto_inherited,
            snapshot: false,
        };
        self.security.paths.insert(key.into(), st);
        true
    }

    /// Record the security descriptor of a newly created registry key (`NtCreateKey`,
    /// `Disposition::Created`): owner and primary group from the creator's token, inheriting its
    /// parent's DACL unless `explicit` supplies one (`GetSecurityInfo.RegistryKey.yaml` `new_key`).
    pub fn created_key_security(&mut self, caller: &Caller, key: &str, explicit: Option<&[u8]>) {
        if caller.mode == Mode::Kernel && explicit.is_none() {
            return;
        }
        let mut st = Stored::default();
        if let Some(token) = self.security.effective(caller.process, caller.thread).and_then(|t| self.security.token(t))
        {
            st.owner = Some(token.owner.to_bytes());
            st.group = Some(token.primary_group.to_bytes());
        }
        if let Some(e) = explicit.and_then(Parts::from_relative) {
            let mapping = mapping_of(ObjectType::Key);
            let map = |m: u32| mapping.map(m);
            if let Some(o) = e.owner {
                st.owner = Some(o);
            }
            if let Some(g) = e.group {
                st.group = Some(g);
            }
            if e.control & sd::SE_DACL_PRESENT != 0 {
                st.protected = e.control & sd::SE_DACL_PROTECTED != 0;
                st.dacl = Some(e.dacl.map(|d| {
                    let mapped = sdops::trimmed_acl(&map_acl(&d, &map));
                    if st.protected {
                        poly_security::inherit::unmark_inherited_acl(&mapped)
                    } else {
                        poly_security::inherit::explicit_acl(&mapped)
                    }
                }));
            }
            if e.control & sd::SE_SACL_PRESENT != 0 {
                st.sacl = e.sacl.map(|a| sdops::trimmed_acl(&a));
            }
        }
        self.security.paths.insert(key.into(), st);
    }

    /// Remove any stored security descriptor at `key` (called when a registry key is deleted).
    pub fn remove_path_security(&mut self, key: &str) {
        self.security.paths.remove(key);
    }

    /// The descriptor of the file or key at `key` (`volume`, `dir`, `name` joined by backslashes, the
    /// first component names the volume or hive): the default for its kind
    /// where nothing was set on it or above, else the stored parts with
    /// the inherited ACEs.
    fn path_descriptor(&self, which: DefaultSd, key: &str, container: bool) -> Parts {
        let base = match which {
            DefaultSd::File => &self.security.file_sd,
            DefaultSd::Key => &self.security.key_sd,
        };
        let default = Parts::from_relative(base).expect("the built-in descriptor parses");
        let comps: Vec<&str> = key.split('\\').collect();
        let mut chain: Vec<Option<&Stored>> = Vec::with_capacity(comps.len());
        let mut any = false;
        let mut prefix = String::new();
        for (i, c) in comps.iter().enumerate() {
            if i > 0 {
                prefix.push('\\');
            }
            prefix.push_str(c);
            let st = self.security.paths.get(&prefix);
            any |= st.is_some();
            chain.push(st);
        }
        if !any {
            return default;
        }
        let mut eff = poly_security::inherit::effective(&default, &chain, container);
        let kind = match which {
            DefaultSd::File => ObjectType::File,
            DefaultSd::Key => ObjectType::Key,
        };
        let mapping = mapping_of(kind);
        let map = |m: u32| mapping.map(m);
        if let Some(d) = eff.dacl {
            eff.dacl = Some(map_effective_acl(&d, &map));
        }
        eff
    }

    /// Set the security of the file or key at `key` (as [`path_key`] spells it) from SDDL, as if
    /// it had been set on it (`SetNamedSecurityInfoW`): what lies below inherits its inheritable
    /// ACEs. The system's own folders that belong to someone (the user's profile and hive, ADR
    /// 0222) are given so when the volume or the registry is made. False if `sddl` does not parse.
    pub fn seed_path_security(&mut self, key: &str, sddl: &str) -> bool {
        let w: Vec<u16> = sddl.encode_utf16().collect();
        let parses = poly_security::sdstr::parse(&w).ok().and_then(|rel| Parts::from_relative(&rel)).is_some();
        if parses {
            self.set_path_security(key, sddl);
        }
        parses
    }

    /// Give `id` (of type `kind`) the descriptor `sddl_text` (generic rights mapped): an object a
    /// parse procedure makes whose descriptor is fixed (the volume device of `\\.\C:`). A string
    /// that does not parse leaves the object without one.
    pub fn assign_sddl(&mut self, id: ObjectId, kind: ObjectType, sddl_text: &str) {
        let w: Vec<u16> = sddl_text.encode_utf16().collect();
        if let Ok(rel) = poly_security::sdstr::parse(&w)
            && let Some(parts) = Parts::from_relative(&rel)
        {
            self.replace_security(id, kind, parts);
        }
    }

    /// Keep `sddl` as the descriptor of the directory at `key` (a [`path_key`]), its DACL as it is
    /// (`Stored::verbatim`): the files already in it show the same DACL, and a new one gets its
    /// creator's default ([`Self::created_path_security`]). The directory Windows tests run in
    /// (`C:\PolyTests`, ADR 0185), like the scratch directory of the oracle's runner. A string
    /// that does not parse is left out.
    pub fn seed_verbatim_path(&mut self, key: &str, sddl_text: &str) {
        let w: Vec<u16> = sddl_text.encode_utf16().collect();
        let Ok(rel) = poly_security::sdstr::parse(&w) else { return };
        let Some(parts) = Parts::from_relative(&rel) else { return };
        let mapping = mapping_of(ObjectType::File);
        let map = |m: u32| mapping.map(m);
        let st = Stored {
            owner: parts.owner.clone(),
            group: parts.group.clone(),
            dacl: Some(parts.dacl.as_deref().map(|d| map_acl(d, &map))),
            protected: parts.control & sd::SE_DACL_PROTECTED != 0,
            sacl: None,
            verbatim: true,
            ..Stored::default()
        };
        self.security.paths.insert(key.into(), st);
    }

    /// Keep `sddl` as what was set on the file or directory at `key` (a [`path_key`]) before any
    /// object of it is opened: a directory of the layout whose descriptor is not the file
    /// system's default (`C:\Windows\SystemTemp`, `specs/windows/kernel32.dll/SystemTemp.yaml`).
    /// A string that does not parse is left out.
    pub fn set_path_security(&mut self, key: &str, sddl_text: &str) {
        let w: Vec<u16> = sddl_text.encode_utf16().collect();
        let Ok(rel) = poly_security::sdstr::parse(&w) else { return };
        let Some(parts) = Parts::from_relative(&rel) else { return };
        let st = Stored {
            owner: parts.owner.clone(),
            group: parts.group.clone(),
            dacl: (parts.control & sd::SE_DACL_PRESENT != 0)
                .then(|| parts.dacl.as_deref().map(poly_security::inherit::explicit_acl)),
            protected: parts.control & sd::SE_DACL_PROTECTED != 0,
            sacl: parts.sacl.clone(),
            verbatim: false,
            ..Stored::default()
        };
        self.security.paths.insert(key.into(), st);
    }

    /// Whether `caller` may have `desired` (file rights) on the file or directory at `key` (a
    /// [`path_key`]), by the descriptor that path has: what creating a name in a directory asks of
    /// the directory (`FILE_ADD_FILE`, `FILE_ADD_SUBDIRECTORY`; Learn: "File Security and Access
    /// Rights"). Only a path with a descriptor set on it or above (by path) is checked: Poly's
    /// volumes keep no descriptors of their own, and the flat default stands in for what NTFS
    /// would have. Kernel-mode callers and callers without a token are not checked.
    pub fn path_access(&self, caller: &Caller, key: &str, container: bool, desired: AccessMask) -> Result<()> {
        if caller.mode == Mode::Kernel {
            return Ok(());
        }
        let mut prefix = String::new();
        let mut any = false;
        for (i, c) in key.split('\\').enumerate() {
            if i > 0 {
                prefix.push('\\');
            }
            prefix.push_str(c);
            any |= self.security.paths.contains_key(&prefix);
        }
        if !any {
            return Ok(());
        }
        let Some(token) = self.security.effective(caller.process, caller.thread).and_then(|t| self.security.token(t))
        else {
            return Ok(());
        };
        let parts = self.path_descriptor(DefaultSd::File, key, container);
        let mapping = mapping_of(ObjectType::File);
        match access::check(&parts, &token.check_view(), mapping.map(desired), &mapping).status {
            Ok(()) => Ok(()),
            Err(_) => Err(STATUS_ACCESS_DENIED),
        }
    }

    /// Give a file or key object (made by the file system or the registry)
    /// the descriptor of its `path` (components joined by backslashes, the
    /// volume or hive first, case folded by the caller): inherited from what
    /// was set above, else the default.
    /// A file or directory `caller` has just made at `key` (a [`path_key`]) gets what Windows
    /// gives a new one: its owner and group are the creator token's defaults; when its directory
    /// passes no ACE down to it (Poly's volumes keep no descriptors of their own, or the
    /// directory has no inheritable ACE), its DACL is the token's default DACL, kept as it is
    /// (Learn, "Security Descriptors for New Objects"; specs/windows/advapi32.dll/
    /// GetFileSecurityW.yaml, `default_security`). Otherwise it keeps inheriting from its
    /// directory and only an owner other than the default is kept. Kernel-mode callers and
    /// callers without a token change nothing.
    pub fn created_path_security(&mut self, caller: &Caller, key: &str, container: bool) {
        if caller.mode == Mode::Kernel || self.security.paths.contains_key(key) {
            return;
        }
        let Some(token) = self.security.effective(caller.process, caller.thread).and_then(|t| self.security.token(t))
        else {
            return;
        };
        let mapping = mapping_of(ObjectType::File);
        let map = |m: u32| mapping.map(m);
        let own = sdops::default_descriptor(token, &map);
        // What a directory that passes nothing down gives a new file: SYSTEM, Administrators and
        // the creating user full access (specs/windows/advapi32.dll/GetFileSecurityW.yaml,
        // `default_security`: the same for the elevated and the standard token).
        let user = poly_security::sddl::to_string(&token.user);
        let text: Vec<u16> = alloc::format!("D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{user})").encode_utf16().collect();
        let fresh = poly_security::sdstr::parse(&text).ok().and_then(|r| Parts::from_relative(&r)).and_then(|p| p.dacl);
        let parent = key.rsplit_once('\\').map(|(p, _)| p);
        let set_above = {
            let mut prefix = String::new();
            let mut any = false;
            for (i, c) in parent.unwrap_or("").split('\\').enumerate() {
                if i > 0 {
                    prefix.push('\\');
                }
                prefix.push_str(c);
                any |= self.security.paths.contains_key(&prefix);
            }
            any
        };
        let passed = set_above
            && parent.is_some_and(|p| {
                let pd = self.path_descriptor(DefaultSd::File, p, true);
                !poly_security::inherit::inherited_aces(pd.dacl.as_deref(), container).is_empty()
            });
        let st = if passed {
            let shown = self.path_descriptor(DefaultSd::File, key, container);
            if shown.owner == own.owner {
                return;
            }
            Stored { owner: own.owner, group: own.group, ..Stored::default() }
        } else {
            Stored {
                owner: own.owner,
                group: own.group,
                dacl: Some(fresh.map(|d| map_acl(&d, &map)).or(own.dacl)),
                protected: false,
                sacl: None,
                verbatim: true,
                ..Stored::default()
            }
        };
        self.security.paths.insert(key.into(), st);
    }

    pub fn assign_path_security(&mut self, id: ObjectId, which: DefaultSd, path: &str, container: bool) {
        let eff = self.path_descriptor(which, path, container);
        self.security.sds.insert(id, eff.to_relative());
        self.security.object_path.insert(id, (path.into(), container));
    }
}

/// An ACL with the generic rights of each effective (non-`INHERIT_ONLY`) allow and deny ACE
/// mapped: when an `INHERIT_ONLY` parent ACE carrying `GENERIC_ALL` / `GENERIC_READ` (such as
/// `HKLM\SOFTWARE\Classes`) is inherited onto a child object and becomes effective, its generic
/// mask maps to the object type's specific rights.
fn map_effective_acl(acl_bytes: &[u8], map: &dyn Fn(u32) -> u32) -> Vec<u8> {
    let mut out = acl_bytes.to_vec();
    let mut at = acl::ACL_HEADER;
    let count = usize::from(u16::from_le_bytes([out[4], out[5]]));
    for _ in 0..count {
        if at + acl::ACE_FIXED > out.len() {
            break;
        }
        let kind = out[at];
        let flags = out[at + 1];
        let len = usize::from(u16::from_le_bytes([out[at + 2], out[at + 3]]));
        if len < acl::ACE_FIXED {
            break;
        }
        if (kind == acl::ACCESS_ALLOWED_ACE_TYPE || kind == acl::ACCESS_DENIED_ACE_TYPE)
            && flags & poly_security::inherit::INHERIT_ONLY == 0
        {
            let m = u32::from_le_bytes([out[at + 4], out[at + 5], out[at + 6], out[at + 7]]);
            out[at + 4..at + 8].copy_from_slice(&map(m).to_le_bytes());
        }
        at += len;
    }
    out
}

/// An ACL with the generic rights of each allow and deny ACE mapped.
fn map_acl(acl_bytes: &[u8], map: &dyn Fn(u32) -> u32) -> Vec<u8> {
    let mut out = acl_bytes.to_vec();
    let mut at = acl::ACL_HEADER;
    let count = usize::from(u16::from_le_bytes([out[4], out[5]]));
    for _ in 0..count {
        if at + acl::ACE_FIXED > out.len() {
            break;
        }
        let kind = out[at];
        let len = usize::from(u16::from_le_bytes([out[at + 2], out[at + 3]]));
        if len < acl::ACE_FIXED {
            break;
        }
        if kind == acl::ACCESS_ALLOWED_ACE_TYPE || kind == acl::ACCESS_DENIED_ACE_TYPE {
            let m = u32::from_le_bytes([out[at + 4], out[at + 5], out[at + 6], out[at + 7]]);
            out[at + 4..at + 8].copy_from_slice(&map(m).to_le_bytes());
        }
        at += len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poly_security::sid::mandatory;
    use poly_security::token::SE_GROUP_INTEGRITY;

    /// `Token::poly_user()` at integrity `rid`, with or without `SeImpersonatePrivilege`.
    fn token(rid: u32, impersonate: bool) -> Token {
        let mut t = Token::poly_user();
        for g in t.groups.iter_mut().filter(|g| g.1 & SE_GROUP_INTEGRITY != 0) {
            g.0 = mandatory(rid);
        }
        t.privileges.retain(|&(l, _)| impersonate || l != 29);
        t
    }

    /// A process (5) with token `process` and a thread (6) that impersonates `thread`.
    fn setup(process: Token, thread: Token) -> (ObjectManager, Caller) {
        let mut om = ObjectManager::new();
        let (p, _) = om.new_token(process, ThreadRef(1)).unwrap();
        let (t, _) = om.new_token(thread, ThreadRef(1)).unwrap();
        om.set_process_token(ProcessId(5), p).unwrap();
        om.set_thread_token(ThreadRef(6), Some(t)).unwrap();
        (om, Caller::user(ProcessId(5), ThreadRef(6)))
    }

    #[test]
    fn an_impersonation_token_above_the_process_token_is_only_an_identification_token() {
        // The `LoadLibraryExW` sheet: an Untrusted process whose thread carries a Low token.
        let (om, c) = setup(token(0, false), token(0x1000, false));
        assert!(om.security.impersonation_downgraded(c.process, c.thread));
        // At or below the process's level it is fine.
        let (om, c) = setup(token(0x1000, false), token(0, false));
        assert!(!om.security.impersonation_downgraded(c.process, c.thread));
        let (om, c) = setup(token(0x1000, false), token(0x1000, false));
        assert!(!om.security.impersonation_downgraded(c.process, c.thread));
        // A process that holds the impersonate privilege may impersonate a higher level.
        let (om, c) = setup(token(0, true), token(0x1000, false));
        assert!(!om.security.impersonation_downgraded(c.process, c.thread));
        // No thread token: nothing to downgrade.
        let (mut om, c) = setup(token(0, false), token(0x1000, false));
        om.set_thread_token(c.thread, None).unwrap();
        assert!(!om.security.impersonation_downgraded(c.process, c.thread));
        // Impersonation tokens of the anonymous and identification levels identify only.
        let level = |l: u32| {
            let t = token(0x1000, false).duplicate(poly_security::token::TOKEN_IMPERSONATION, l, 77);
            let (om, c) = setup(token(0x2000, false), t);
            om.security.impersonation_downgraded(c.process, c.thread)
        };
        assert!(level(poly_security::token::SECURITY_ANONYMOUS));
        assert!(level(poly_security::token::SECURITY_IDENTIFICATION));
        assert!(!level(poly_security::token::SECURITY_IMPERSONATION));
        assert!(!level(poly_security::token::SECURITY_DELEGATION));
    }

    #[test]
    fn opening_under_a_downgraded_token_gives_bad_impersonation_level() {
        let (mut om, c) = setup(token(0, false), token(0x1000, false));
        let id = om
            .new_object(
                NewObject::Opaque { kind: ObjectType::Desktop, cookie: 1, signaled: None, parse: false },
                c.thread,
            )
            .unwrap();
        om.assign_security(id, ObjectType::Desktop, om.security.process_token(c.process), None);
        assert_eq!(om.dacl_grant(&c, id, 1, false), Some(Err(STATUS_BAD_IMPERSONATION_LEVEL)));
        // Without the thread token the process's own decides.
        om.set_thread_token(c.thread, None).unwrap();
        assert!(matches!(om.dacl_grant(&c, id, 1, false), Some(Ok(_))));
    }

    /// A container's process token opens a file with the default descriptor for reading, as
    /// Chrome's sandboxed children open the random device (ADR 0196).
    #[test]
    fn a_container_reads_what_the_default_file_descriptor_gives_everyone() {
        let src = token(0x2000, false);
        let name: alloc::vec::Vec<u16> = "poly.test".encode_utf16().collect();
        let container = poly_security::appcontainer::package_sid(&name);
        let lowbox = src.lowbox(container, 1, Vec::new(), 77).unwrap();
        let mut om = ObjectManager::new();
        let (p, _) = om.new_token(lowbox, ThreadRef(1)).unwrap();
        om.set_process_token(ProcessId(5), p).unwrap();
        let c = Caller::user(ProcessId(5), ThreadRef(6));
        let id = om
            .new_object(NewObject::Opaque { kind: ObjectType::File, cookie: 1, signaled: None, parse: false }, c.thread)
            .unwrap();
        om.assign_default_security(id, DefaultSd::File);
        // FILE_READ_ATTRIBUTES | SYNCHRONIZE | GENERIC_READ, what `NtCreateFile` asked for.
        let got = om.dacl_grant(&c, id, 0x8010_0080, false);
        assert!(matches!(got, Some(Ok(_))), "{got:?}");
        // Writing is not given.
        assert!(matches!(om.dacl_grant(&c, id, 0x4000_0000, false), Some(Err(_))));
    }
    /// ADR 0222: what is seeded on a folder passes down to what lies below it; elsewhere the
    /// default stands. An administrator's filtered token may change the DACL (`WRITE_DAC`) of a
    /// file in its profile and not of one in the system's folders.
    #[test]
    fn a_seeded_folder_passes_its_owner_s_rights_down() {
        let mut filtered = Token::uac_filtered();
        filtered.clamp_privileges_to_integrity();
        // Poly's single user (ADR 0171).
        let user = "S-1-5-21-520193847-884726105-1936024571-1002";
        let mut om = ObjectManager::new();
        let (p, _) = om.new_token(filtered, ThreadRef(1)).unwrap();
        om.set_process_token(ProcessId(5), p).unwrap();
        let c = Caller::user(ProcessId(5), ThreadRef(6));
        let sddl = alloc::format!("O:{user}G:{user}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{user})");
        assert!(om.seed_path_security(r"F0\USERS\POLY", &sddl));
        assert!(!om.seed_path_security(r"F0\X", "not sddl"));
        let file = |om: &mut ObjectManager, path: &str| {
            let id = om
                .new_object(
                    NewObject::Opaque { kind: ObjectType::File, cookie: 1, signaled: None, parse: false },
                    c.thread,
                )
                .unwrap();
            om.assign_path_security(id, DefaultSd::File, path, false);
            id
        };
        const WRITE_DAC: u32 = 0x0004_0000;
        let mine = file(&mut om, r"F0\USERS\POLY\APPDATA\LOCAL\CHROME\X");
        assert!(matches!(om.dacl_grant(&c, mine, WRITE_DAC, false), Some(Ok(_))));
        let system = file(&mut om, r"F0\WINDOWS\X");
        assert!(matches!(om.dacl_grant(&c, system, WRITE_DAC, false), Some(Err(_))));
    }

    /// The administrator's filtered token: Administrators deny-only, no `SeDebugPrivilege`.
    fn filtered() -> Token {
        let mut t = token(0x2000, true);
        let ba = poly_security::sid::builtin(poly_security::sid::rid::DOMAIN_ALIAS_RID_ADMINS);
        for g in t.groups.iter_mut().filter(|g| g.0 == ba) {
            g.1 = poly_security::token::SE_GROUP_USE_FOR_DENY_ONLY;
        }
        t.privileges.retain(|&(l, _)| l != 20);
        t
    }

    #[test]
    fn a_directory_for_the_administrators_refuses_the_filtered_token() {
        // `C:\Windows\SystemTemp`'s descriptor (the sheet `SystemTemp`).
        let key = "F1\\WINDOWS\\SYSTEMTEMP";
        let sddl = "O:SYG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
        for (tok, allowed) in [(Token::poly_user(), true), (filtered(), false)] {
            let (mut om, c) = setup(tok.clone(), tok);
            // Nothing set: not checked.
            assert_eq!(om.path_access(&c, key, true, 2), Ok(()));
            om.set_path_security(key, sddl);
            let want = if allowed { Ok(()) } else { Err(STATUS_ACCESS_DENIED) };
            assert_eq!(om.path_access(&c, key, true, 2), want, "add file");
            assert_eq!(om.path_access(&c, key, true, 4), want, "add subdirectory");
            // A directory below inherits the entries.
            assert_eq!(om.path_access(&c, &alloc::format!("{key}\\SUB"), true, 2), want);
            // Elsewhere nothing changes.
            assert_eq!(om.path_access(&c, "F1\\WINDOWS", true, 2), Ok(()));
            assert_eq!(om.holds_privilege(&c, 20), allowed);
        }
    }

    #[test]
    fn registry_key_live_refresh_snapshot_and_delete() {
        let tok = Token::poly_user();
        let (mut om, c) = setup(tok.clone(), tok);
        let sw = r"K\REGISTRY\MACHINE\SOFTWARE";
        let base = r"K\REGISTRY\MACHINE\SOFTWARE\TESTKEY";
        let child = r"K\REGISTRY\MACHINE\SOFTWARE\TESTKEY\SUB";
        assert!(om.seed_key_security(
            sw,
            "O:BAG:SYD:PAI(A;CI;KR;;;BU)(A;CI;KA;;;BA)(A;CI;KA;;;SY)(A;CIIO;KA;;;CO)",
            false,
            false
        ));
        om.created_key_security(&c, base, None);
        om.created_key_security(&c, child, None);

        let make_key_obj = |om: &mut ObjectManager, p: &str| {
            let id = om
                .new_object(
                    NewObject::Opaque { kind: ObjectType::Key, cookie: 1, signaled: None, parse: true },
                    c.thread,
                )
                .unwrap();
            om.assign_path_security(id, DefaultSd::Key, p, true);
            id
        };
        let parent_h1 = make_key_obj(&mut om, base);
        let parent_h2 = make_key_obj(&mut om, base);
        let child_h = make_key_obj(&mut om, child);

        // Inheriting update propagates to all live handles (parent_h2 and child_h).
        let mut p = Parts::from_relative(om.security.sd(parent_h1).unwrap()).unwrap();
        let extra = Parts::from_relative(
            &poly_security::sdstr::parse(&"D:(A;CI;KR;;;AU)".encode_utf16().collect::<Vec<_>>()).unwrap(),
        )
        .unwrap()
        .dacl
        .unwrap();
        let mut aces = poly_security::acl::aces_in(p.dacl.as_ref().unwrap());
        aces.extend(poly_security::acl::aces_in(&extra));
        p.dacl = Some(sdops::acl_of(poly_security::acl::ACL_REVISION, &aces));
        om.replace_security_as(parent_h1, ObjectType::Key, p, StoreMode::Inherit);

        let p2 = Parts::from_relative(om.security.sd(parent_h2).unwrap()).unwrap();
        assert_eq!(poly_security::acl::aces_in(p2.dacl.as_ref().unwrap()).len(), 5);
        assert_eq!(poly_security::acl::aces_in(p2.dacl.as_ref().unwrap())[0].flags, 0x02);
        let ch = Parts::from_relative(om.security.sd(child_h).unwrap()).unwrap();
        assert_eq!(poly_security::acl::aces_in(ch.dacl.as_ref().unwrap()).len(), 5);
        assert_eq!(poly_security::acl::aces_in(ch.dacl.as_ref().unwrap())[0].flags, 0x12);

        // Non-propagating verbatim update (`RegSetKeySecurity`) with snapshot leaves child unchanged.
        om.snapshot_key_security(child);
        let mut one = Parts::from_relative(
            &poly_security::sdstr::parse(&"O:BAG:SYD:(A;;KR;;;SY)".encode_utf16().collect::<Vec<_>>()).unwrap(),
        )
        .unwrap();
        one.control = sd::SE_DACL_PRESENT;
        om.replace_security_as(parent_h1, ObjectType::Key, one, StoreMode::Verbatim);
        let p_after = Parts::from_relative(om.security.sd(parent_h2).unwrap()).unwrap();
        assert_eq!(p_after.control & sd::SE_DACL_PROTECTED, sd::SE_DACL_PROTECTED);
        assert_eq!(p_after.control & sd::SE_DACL_AUTO_INHERITED, 0);
        assert_eq!(poly_security::acl::aces_in(p_after.dacl.as_ref().unwrap()).len(), 1);
        let ch_after = Parts::from_relative(om.security.sd(child_h).unwrap()).unwrap();
        assert_eq!(ch_after.control & sd::SE_DACL_AUTO_INHERITED, sd::SE_DACL_AUTO_INHERITED);
        assert_eq!(poly_security::acl::aces_in(ch_after.dacl.as_ref().unwrap()).len(), 5);

        // Removing path security restores fresh inheritance on recreate.
        om.remove_path_security(base);
        om.created_key_security(&c, base, None);
        let fresh = om.path_descriptor(DefaultSd::Key, base, true);
        assert_eq!(poly_security::acl::aces_in(fresh.dacl.as_ref().unwrap()).len(), 4);
    }
}
