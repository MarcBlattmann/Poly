//! End-to-end tests for the Windows sandbox security model in `poly-security`:
//! SIDs/SDDL, ACLs/SDs, Mandatory Integrity Control, restricted tokens
//! (`CreateRestrictedToken`), token queries/updates, and Job Object sandbox
//! policy enforcement.

use poly_security::access::{
    self, DELETE, GenericMapping, MAXIMUM_ALLOWED, READ_CONTROL, SYNCHRONIZE, WRITE_DAC, WRITE_OWNER,
};
use poly_security::acl::{
    self, ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, ACL_REVISION, ACL_REVISION_DS,
    SYSTEM_MANDATORY_LABEL_ACE_TYPE, SYSTEM_MANDATORY_LABEL_NO_EXECUTE_UP, SYSTEM_MANDATORY_LABEL_NO_READ_UP,
    SYSTEM_MANDATORY_LABEL_NO_WRITE_UP,
};
use poly_security::appcontainer;
use poly_security::err::SecErr;
use poly_security::job_policy::{
    BasicUiRestrictions, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_SECURITY_NO_ADMIN, JOB_OBJECT_SECURITY_RESTRICTED_TOKEN, JOB_OBJECT_UILIMIT_ALL_CORE, JobPolicy,
    JobViolation, UiAction,
};
use poly_security::sd::{self, OutBuf, Parts, SE_DACL_PRESENT, SE_SACL_PRESENT, SdPtr};
use poly_security::sddl;
use poly_security::sid::{self, Sid, rid};
use poly_security::token::{
    self, DISABLE_MAX_PRIVILEGE, LUA_TOKEN, SANDBOX_INERT, SE_GROUP_ENABLED, SE_GROUP_USE_FOR_DENY_ONLY,
    SE_PRIVILEGE_ENABLED, SE_PRIVILEGE_REMOVED, SECURITY_IDENTIFICATION, SECURITY_IMPERSONATION, SetData,
    TOKEN_IMPERSONATION, TOKEN_PRIMARY, Token, WRITE_RESTRICTED, class,
};

const FILE_MAPPING: GenericMapping =
    GenericMapping { read: 0x0012_0089, write: 0x0012_0116, execute: 0x0012_00A0, all: 0x001F_01FF };

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn make_sd(owner: &Sid, group: &Sid, dacl: Option<Vec<u8>>, sacl: Option<Vec<u8>>) -> Parts {
    let mut control = SE_DACL_PRESENT;
    if sacl.is_some() {
        control |= SE_SACL_PRESENT;
    }
    Parts {
        revision: sd::SECURITY_DESCRIPTOR_REVISION,
        sbz1: 0,
        control,
        owner: Some(owner.to_bytes()),
        group: Some(group.to_bytes()),
        sacl,
        dacl,
    }
}

fn label_sacl(level_rid: u32, policy: u32) -> Vec<u8> {
    acl::build(ACL_REVISION_DS, &[(SYSTEM_MANDATORY_LABEL_ACE_TYPE, 0, policy, &sid::mandatory(level_rid))])
}

fn u32_le(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

#[test]
fn well_known_sids_and_sddl_round_trip() {
    let cases = [
        (sid::world(), "S-1-1-0", "WD"),
        (sid::local_system(), "S-1-5-18", "SY"),
        (sid::builtin(rid::DOMAIN_ALIAS_RID_ADMINS), "S-1-5-32-544", "BA"),
        (sid::builtin(rid::DOMAIN_ALIAS_RID_USERS), "S-1-5-32-545", "BU"),
        (sid::mandatory(rid::SECURITY_MANDATORY_UNTRUSTED_RID), "S-1-16-0", ""),
        (sid::mandatory(rid::SECURITY_MANDATORY_LOW_RID), "S-1-16-4096", "LW"),
        (sid::mandatory(rid::SECURITY_MANDATORY_MEDIUM_RID), "S-1-16-8192", "ME"),
        (sid::mandatory(rid::SECURITY_MANDATORY_HIGH_RID), "S-1-16-12288", "HI"),
        (sid::mandatory(rid::SECURITY_MANDATORY_SYSTEM_RID), "S-1-16-16384", "SI"),
        (appcontainer::all_application_packages(), "S-1-15-2-1", "AC"),
    ];
    for (s, text, alias) in cases {
        let bytes = s.to_bytes();
        assert!(sid::is_valid(&bytes), "{text}");
        assert_eq!(Sid::from_bytes(&bytes), Some(s.clone()), "{text}");
        assert_eq!(sddl::to_string(&s), text);
        assert_eq!(sddl::parse(&wide(text)), Some(s.clone()), "{text}");
        if !alias.is_empty() {
            assert_eq!(sddl::parse(&wide(alias)), Some(s.clone()), "{alias}");
        }
    }
    let pkg = appcontainer::package_sid(&wide("chrome.sandbox.renderer"));
    assert!(appcontainer::is_package_sid(&pkg));
    let pkg_text = sddl::to_string(&pkg);
    assert!(pkg_text.starts_with("S-1-15-2-"));
    assert_eq!(sddl::parse(&wide(&pkg_text)), Some(pkg));
}

#[test]
fn security_descriptor_self_relative_and_absolute_round_trip() {
    let owner = sid::builtin(rid::DOMAIN_ALIAS_RID_ADMINS);
    let group = sid::local_system();
    let dacl = acl::build(
        ACL_REVISION,
        &[
            (ACCESS_DENIED_ACE_TYPE, 0, FILE_MAPPING.write, &sid::builtin(rid::DOMAIN_ALIAS_RID_USERS)),
            (ACCESS_ALLOWED_ACE_TYPE, 0, FILE_MAPPING.all, &sid::world()),
        ],
    );
    let sacl = label_sacl(rid::SECURITY_MANDATORY_HIGH_RID, SYSTEM_MANDATORY_LABEL_NO_WRITE_UP);
    let parts = make_sd(&owner, &group, Some(dacl.clone()), Some(sacl.clone()));

    let rel = parts.to_relative();
    assert_eq!(rel.len(), parts.relative_length());
    let parsed = Parts::from_relative(&rel).unwrap();
    assert_eq!(parsed, parts);

    let mut rel_mut = rel.clone();
    let (mut abs, mut d_buf, mut s_buf, mut o_buf, mut g_buf) =
        (vec![0u8; 64], vec![0u8; 128], vec![0u8; 128], vec![0u8; 64], vec![0u8; 64]);
    let (mut sa, mut sd_len, mut ss, mut so, mut sg) = (64u32, 128u32, 128u32, 64u32, 64u32);
    // SAFETY: all local buffers are sized to their length variables.
    unsafe {
        sd::make_absolute(
            SdPtr(rel_mut.as_mut_ptr()),
            OutBuf { ptr: abs.as_mut_ptr(), size: &mut sa },
            OutBuf { ptr: d_buf.as_mut_ptr(), size: &mut sd_len },
            OutBuf { ptr: s_buf.as_mut_ptr(), size: &mut ss },
            OutBuf { ptr: o_buf.as_mut_ptr(), size: &mut so },
            OutBuf { ptr: g_buf.as_mut_ptr(), size: &mut sg },
        )
        .unwrap();
        let back = Parts::read(SdPtr(abs.as_mut_ptr()));
        assert_eq!(back, parts);
    }
}

#[test]
fn chrome_sandbox_restricted_token_and_integrity_drop() {
    let admins = sid::builtin(rid::DOMAIN_ALIAS_RID_ADMINS);
    let users = sid::builtin(rid::DOMAIN_ALIAS_RID_USERS);
    let everyone = sid::world();
    let restricted_code = sid::nt(rid::SECURITY_RESTRICTED_CODE_RID);

    let base = Token::poly_user();
    assert!(base.admin_enabled());
    assert_eq!(base.integrity_rid(), rid::SECURITY_MANDATORY_HIGH_RID);

    // SANDBOX_INERT alone is accepted and leaves TokenSandBoxInert reading 0 (Windows 11 25H2 spec).
    let inert = base.filter(SANDBOX_INERT, &[], &[], &[], 42).unwrap();
    assert_eq!(u32_le(&inert.query(class::TOKEN_SANDBOX_INERT, 0).unwrap(), 0), 0);

    // Full Chrome-style lockdown token: strip privileges, disable Admins & Users, attach S-1-5-12.
    let mut lockdown = base
        .filter(
            DISABLE_MAX_PRIVILEGE | SANDBOX_INERT | WRITE_RESTRICTED,
            &[admins.clone(), users.clone()],
            &[17, 18],
            &[(restricted_code.clone(), 0)],
            100,
        )
        .unwrap();
    assert_eq!(lockdown.privileges, [(23, 3)]); // SeChangeNotifyPrivilege only
    assert!(!lockdown.admin_enabled());
    assert!(lockdown.is_restricted());
    assert!(lockdown.has_restrictions());
    assert!(lockdown.write_restricted());
    assert_eq!(u32_le(&lockdown.query(class::TOKEN_IS_RESTRICTED, 0).unwrap(), 0), 1);

    // Cannot attach more restricting SIDs to an already restricted token.
    assert_eq!(lockdown.filter(0, &[], &[], &[(everyone.clone(), 0)], 101), Err(SecErr::InvalidParameter));

    // Lower integrity High -> Low succeeds; raising Low -> Medium fails.
    lockdown
        .set_information(
            class::TOKEN_INTEGRITY_LEVEL,
            &SetData::Sid(Some(sid::mandatory(rid::SECURITY_MANDATORY_LOW_RID))),
        )
        .unwrap();
    assert_eq!(lockdown.integrity_rid(), rid::SECURITY_MANDATORY_LOW_RID);
    assert_eq!(
        lockdown.set_information(
            class::TOKEN_INTEGRITY_LEVEL,
            &SetData::Sid(Some(sid::mandatory(rid::SECURITY_MANDATORY_MEDIUM_RID))),
        ),
        Err(SecErr::PrivilegeNotHeld.nt())
    );

    // DuplicateTokenEx preserves restrictions and low integrity across primary & impersonation copies.
    let imp = lockdown.duplicate(TOKEN_IMPERSONATION, SECURITY_IMPERSONATION, 200);
    assert_eq!((imp.kind, imp.level), (TOKEN_IMPERSONATION, SECURITY_IMPERSONATION));
    assert!(imp.is_restricted());
    assert_eq!(imp.integrity_rid(), rid::SECURITY_MANDATORY_LOW_RID);
    let prim = imp.duplicate(TOKEN_PRIMARY, SECURITY_IDENTIFICATION, 201);
    assert_eq!(prim.kind, TOKEN_PRIMARY);
    assert_eq!(prim.level, SECURITY_IMPERSONATION);

    // AccessCheck: write-restricted token against a file allowing Users read+write (no S-1-5-12):
    // reads allowed (wait: Users is deny-only, so Everyone must allow read!).
    let user_file = make_sd(
        &admins,
        &sid::local_system(),
        Some(acl::build(
            ACL_REVISION,
            &[
                (ACCESS_ALLOWED_ACE_TYPE, 0, FILE_MAPPING.read | FILE_MAPPING.execute, &everyone),
                (ACCESS_ALLOWED_ACE_TYPE, 0, FILE_MAPPING.write, &users),
                (ACCESS_ALLOWED_ACE_TYPE, 0, FILE_MAPPING.all, &admins),
            ],
        )),
        Some(label_sacl(rid::SECURITY_MANDATORY_LOW_RID, SYSTEM_MANDATORY_LABEL_NO_WRITE_UP)),
    );
    let view = imp.check_view();
    assert!(access::check(&user_file, &view, FILE_MAPPING.read, &FILE_MAPPING).status.is_ok());
    assert_eq!(access::check(&user_file, &view, FILE_MAPPING.write, &FILE_MAPPING).status, Err(SecErr::AccessDenied));
    assert_eq!(access::check(&user_file, &view, FILE_MAPPING.all, &FILE_MAPPING).status, Err(SecErr::AccessDenied));

    // Even if S-1-5-12 is granted full write on a Medium object, Low integrity NO_WRITE_UP blocks writes.
    let medium_obj = make_sd(
        &admins,
        &sid::local_system(),
        Some(acl::build(
            ACL_REVISION,
            &[
                (ACCESS_ALLOWED_ACE_TYPE, 0, FILE_MAPPING.all, &everyone),
                (ACCESS_ALLOWED_ACE_TYPE, 0, FILE_MAPPING.all, &restricted_code),
            ],
        )),
        Some(label_sacl(rid::SECURITY_MANDATORY_MEDIUM_RID, SYSTEM_MANDATORY_LABEL_NO_WRITE_UP)),
    );
    let max = access::check(&medium_obj, &view, MAXIMUM_ALLOWED, &FILE_MAPPING);
    assert_eq!(max.status, Ok(()));
    assert_eq!(max.granted, FILE_MAPPING.read | FILE_MAPPING.execute | READ_CONTROL | SYNCHRONIZE);
    assert_eq!(max.granted & (DELETE | WRITE_DAC | WRITE_OWNER | 0x0002), 0);

    // High integrity NO_READ_UP | NO_EXECUTE_UP | NO_WRITE_UP blocks everything for Low token.
    let secret_obj = make_sd(
        &admins,
        &sid::local_system(),
        Some(acl::build(
            ACL_REVISION,
            &[
                (ACCESS_ALLOWED_ACE_TYPE, 0, FILE_MAPPING.all, &everyone),
                (ACCESS_ALLOWED_ACE_TYPE, 0, FILE_MAPPING.all, &restricted_code),
            ],
        )),
        Some(label_sacl(
            rid::SECURITY_MANDATORY_HIGH_RID,
            SYSTEM_MANDATORY_LABEL_NO_WRITE_UP
                | SYSTEM_MANDATORY_LABEL_NO_READ_UP
                | SYSTEM_MANDATORY_LABEL_NO_EXECUTE_UP,
        )),
    );
    assert_eq!(access::check(&secret_obj, &view, MAXIMUM_ALLOWED, &FILE_MAPPING).status, Err(SecErr::AccessDenied));

    // Check JobPolicy security token check matches the lockdown token.
    let job = JobPolicy::chrome_renderer_preset();
    assert_eq!(
        job.check_security_token(base.admin_enabled(), base.has_restrictions()),
        Err(JobViolation::SecurityPolicyDenied(JOB_OBJECT_SECURITY_NO_ADMIN))
    );
    assert_eq!(job.check_security_token(lockdown.admin_enabled(), lockdown.has_restrictions()), Ok(()));
    assert_eq!(
        job.limits.basic.limit_flags & (JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE),
        JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    );
    assert_eq!(job.ui, BasicUiRestrictions::new(JOB_OBJECT_UILIMIT_ALL_CORE));
    assert_eq!(job.security_flags, JOB_OBJECT_SECURITY_NO_ADMIN | JOB_OBJECT_SECURITY_RESTRICTED_TOKEN);
    assert_eq!(job.check_ui_action(UiAction::Desktop), Err(JobViolation::UiRestricted(UiAction::Desktop)));
    assert_eq!(job.check_ui_action(UiAction::ReadClipboard), Err(JobViolation::UiRestricted(UiAction::ReadClipboard)));
    assert_eq!(
        job.check_ui_action(UiAction::WriteClipboard),
        Err(JobViolation::UiRestricted(UiAction::WriteClipboard))
    );
    assert_eq!(job.check_ui_action(UiAction::ExitWindows), Err(JobViolation::UiRestricted(UiAction::ExitWindows)));
    assert_eq!(job.check_child_creation(true), Err(JobViolation::BreakawayDenied));
    assert_eq!(job.can_assign_process(0), Err(JobViolation::ActiveProcessLimit { limit: 0, active: 0 }));
}

#[test]
fn lua_token_deny_only_and_adjust_privileges() {
    let base = Token::poly_user();
    let admins = sid::builtin(rid::DOMAIN_ALIAS_RID_ADMINS);
    let lua = base.filter(LUA_TOKEN, &[], &[], &[], 300).unwrap();
    assert_eq!(lua.privileges.len(), 5);
    assert!(!lua.admin_enabled());
    let admin_entry = lua.groups.iter().find(|(s, _)| *s == admins).unwrap();
    assert_eq!(admin_entry.1, SE_GROUP_USE_FOR_DENY_ONLY);

    // AdjustTokenPrivileges: disable, remove, and report missing privilege.
    let adj = token::adjust_privileges(
        &lua.privileges,
        false,
        &[(23, 0), (19, SE_PRIVILEGE_REMOVED), (7, SE_PRIVILEGE_ENABLED)],
    );
    assert!(!adj.all_assigned);
    assert!(adj.privileges.iter().any(|&(l, a)| l == 23 && a & SE_PRIVILEGE_ENABLED == 0));
    assert!(!adj.privileges.iter().any(|&(l, _)| l == 19));
    assert_eq!(adj.previous.len(), 2);

    // Deny-only Administrators still triggers deny ACEs.
    let sd_obj = make_sd(
        &sid::local_system(),
        &sid::local_system(),
        Some(acl::build(
            ACL_REVISION,
            &[
                (ACCESS_DENIED_ACE_TYPE, 0, FILE_MAPPING.write, &admins),
                (ACCESS_ALLOWED_ACE_TYPE, 0, FILE_MAPPING.all, &sid::world()),
            ],
        )),
        None,
    );
    let o = access::check(&sd_obj, &lua.check_view(), FILE_MAPPING.write, &FILE_MAPPING);
    assert_eq!(o.status, Err(SecErr::AccessDenied));
    assert!(lua.groups.iter().any(|(s, a)| *s == sid::world() && a & SE_GROUP_ENABLED != 0));
}
