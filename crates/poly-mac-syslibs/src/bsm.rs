//! Clean-room `libbsm.0.dylib` (`<bsm/libbsm.h>`, `<mach/message.h>`).
//!
//! `audit_token_t` is an 8-word (`[u32; 8]`) Mach audit trailer where:
//! - `val[0]` = audit user ID (`auid`)
//! - `val[1]` = effective user ID (`euid`)
//! - `val[2]` = effective group ID (`egid`)
//! - `val[3]` = real user ID (`ruid`)
//! - `val[4]` = real group ID (`rgid`)
//! - `val[5]` = process ID (`pid`)
//! - `val[6]` = audit session ID (`asid`)
//! - `val[7]` = process ID version (`pidversion`)

/// Darwin `audit_token_t` (32 bytes, `<mach/message.h>`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AuditToken {
    pub val: [u32; 8],
}

impl AuditToken {
    pub const fn from_pid(pid: i32) -> Self {
        Self { val: [0, 0, 0, 0, 0, pid as u32, 0, 1] }
    }
}

/// Extract the process ID (`pid_t`) from `audit_token_t.val[5]`.
#[inline]
pub const fn audit_token_to_pid(atoken: AuditToken) -> i32 {
    atoken.val[5] as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_pid_from_slot_5() {
        assert_eq!(core::mem::size_of::<AuditToken>(), 32);
        let tok = AuditToken { val: [501, 501, 20, 501, 20, 4242, 100010, 99] };
        assert_eq!(audit_token_to_pid(tok), 4242);
        assert_eq!(audit_token_to_pid(AuditToken::from_pid(1)), 1);
        assert_eq!(audit_token_to_pid(AuditToken::default()), 0);
    }
}
