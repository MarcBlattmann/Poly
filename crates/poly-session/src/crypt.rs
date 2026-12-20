//! Pure-Rust SHA-512 `$6$` Unix crypt (per the public SHA-crypt specification).
//!
//! Shared between `poly-session`, `poly-installer`, and `poly-greeter` using
//! `poly_crypto::sha512::Sha512` and `poly_crypto::ct_eq` — zero third-party
//! crates and fully `no_std`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use poly_crypto::ct_eq;
use poly_crypto::sha512::Sha512;

/// Default SHA-512 crypt iteration count specified by the SHA-crypt standard.
pub const DEFAULT_ROUNDS: u32 = 5_000;
/// Minimum permitted SHA-512 crypt iteration count.
pub const MIN_ROUNDS: u32 = 1_000;
/// Maximum permitted SHA-512 crypt iteration count.
pub const MAX_ROUNDS: u32 = 999_999_999;
/// Maximum salt length used by SHA-512 crypt.
pub const MAX_SALT_LEN: usize = 16;

/// Crypt base64 alphabet (LSB-first 6-bit groups).
const B64_ALPHABET: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Error returned when hashing a password with [`sha512_crypt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptError {
    EmptySalt,
    InvalidSaltChar,
    PasswordContainsNul,
}

impl fmt::Display for CryptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CryptError::EmptySalt => f.write_str("Salt must not be empty."),
            CryptError::InvalidSaltChar => f.write_str("Salt must use only [./0-9A-Za-z]."),
            CryptError::PasswordContainsNul => f.write_str("Password must not contain NUL bytes."),
        }
    }
}

/// Compute a POSIX `/etc/shadow`-compatible SHA-512 `$6$` password hash.
///
/// - `salt` is validated to contain only `[./0-9A-Za-z]` and truncated to 16 bytes.
/// - `rounds`: `None` uses [`DEFAULT_ROUNDS`] without emitting `rounds=...$`;
///   `Some(r)` clamps `r` to `[MIN_ROUNDS, MAX_ROUNDS]` and emits `rounds=<r>$`.
pub fn sha512_crypt(password: &[u8], salt: &str, rounds: Option<u32>) -> Result<String, CryptError> {
    if password.contains(&0) {
        return Err(CryptError::PasswordContainsNul);
    }
    if salt.is_empty() {
        return Err(CryptError::EmptySalt);
    }
    if !salt.bytes().all(|b| B64_ALPHABET.contains(&b)) {
        return Err(CryptError::InvalidSaltChar);
    }
    let salt_bytes = &salt.as_bytes()[..salt.len().min(MAX_SALT_LEN)];
    let effective_rounds = rounds.unwrap_or(DEFAULT_ROUNDS).clamp(MIN_ROUNDS, MAX_ROUNDS);

    let key_len = password.len();
    let salt_len = salt_bytes.len();

    // Steps 1-8: Alternate digest B = SHA-512(password || salt || password).
    let mut alt_ctx = Sha512::new();
    alt_ctx.update(password);
    alt_ctx.update(salt_bytes);
    alt_ctx.update(password);
    let alt_result = alt_ctx.finish();

    // Steps 1-12: Digest A.
    let mut ctx = Sha512::new();
    ctx.update(password);
    ctx.update(salt_bytes);

    // Step 9: Add key_len bytes of alt_result.
    let mut cnt = key_len;
    while cnt > 64 {
        ctx.update(&alt_result);
        cnt -= 64;
    }
    ctx.update(&alt_result[..cnt]);

    // Step 11: Bit pattern of key_len.
    let mut bits = key_len;
    while bits > 0 {
        if bits & 1 != 0 {
            ctx.update(&alt_result);
        } else {
            ctx.update(password);
        }
        bits >>= 1;
    }
    let mut digest_a = ctx.finish();

    // Steps 13-16: Byte sequence P (password hash extended to key_len).
    let mut dp_ctx = Sha512::new();
    for _ in 0..key_len {
        dp_ctx.update(password);
    }
    let dp_digest = dp_ctx.finish();
    let p_bytes = repeat_digest(&dp_digest, key_len);

    // Steps 17-20: Byte sequence S (salt hash extended to salt_len).
    let mut ds_ctx = Sha512::new();
    for _ in 0..(16 + digest_a[0] as usize) {
        ds_ctx.update(salt_bytes);
    }
    let ds_digest = ds_ctx.finish();
    let s_bytes = repeat_digest(&ds_digest, salt_len);

    // Step 21: Round loop.
    for i in 0..effective_rounds {
        let mut r_ctx = Sha512::new();
        if i & 1 != 0 {
            r_ctx.update(&p_bytes);
        } else {
            r_ctx.update(&digest_a);
        }
        if !i.is_multiple_of(3) {
            r_ctx.update(&s_bytes);
        }
        if !i.is_multiple_of(7) {
            r_ctx.update(&p_bytes);
        }
        if i & 1 != 0 {
            r_ctx.update(&digest_a);
        } else {
            r_ctx.update(&p_bytes);
        }
        digest_a = r_ctx.finish();
    }

    // Step 22: Base64 encode the permuted 64-byte digest.
    let encoded = encode_sha512_digest(&digest_a);
    let salt_str = core::str::from_utf8(salt_bytes).unwrap_or("");
    if rounds.is_some() {
        Ok(format!("$6$rounds={effective_rounds}${salt_str}${encoded}"))
    } else {
        Ok(format!("$6${salt_str}${encoded}"))
    }
}

/// Verify `password` against a `$6$[rounds=<N>$]<salt>$<hash>` string in constant time.
pub fn verify_sha512_crypt(password: &[u8], stored_hash: &str) -> bool {
    let Some(rest) = stored_hash.strip_prefix("$6$") else {
        return false;
    };
    let (rounds, rest) = if let Some(after_rounds) = rest.strip_prefix("rounds=") {
        let Some((num_str, tail)) = after_rounds.split_once('$') else {
            return false;
        };
        let Ok(parsed) = num_str.parse::<u32>() else {
            return false;
        };
        (Some(parsed), tail)
    } else {
        (None, rest)
    };
    let Some((salt, _hash)) = rest.split_once('$') else {
        return false;
    };
    let Ok(computed) = sha512_crypt(password, salt, rounds) else {
        return false;
    };
    ct_eq(computed.as_bytes(), stored_hash.as_bytes())
}

fn repeat_digest(digest: &[u8; 64], target_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(target_len);
    let mut remaining = target_len;
    while remaining > 64 {
        out.extend_from_slice(digest);
        remaining -= 64;
    }
    out.extend_from_slice(&digest[..remaining]);
    out
}

fn b64_from_24bit(out: &mut String, b2: u8, b1: u8, b0: u8, mut n: usize) {
    let mut w = ((b2 as u32) << 16) | ((b1 as u32) << 8) | (b0 as u32);
    while n > 0 {
        out.push(B64_ALPHABET[(w & 0x3F) as usize] as char);
        w >>= 6;
        n -= 1;
    }
}

fn encode_sha512_digest(a: &[u8; 64]) -> String {
    let mut out = String::with_capacity(86);
    b64_from_24bit(&mut out, a[0], a[21], a[42], 4);
    b64_from_24bit(&mut out, a[22], a[43], a[1], 4);
    b64_from_24bit(&mut out, a[44], a[2], a[23], 4);
    b64_from_24bit(&mut out, a[3], a[24], a[45], 4);
    b64_from_24bit(&mut out, a[25], a[46], a[4], 4);
    b64_from_24bit(&mut out, a[47], a[5], a[26], 4);
    b64_from_24bit(&mut out, a[6], a[27], a[48], 4);
    b64_from_24bit(&mut out, a[28], a[49], a[7], 4);
    b64_from_24bit(&mut out, a[50], a[8], a[29], 4);
    b64_from_24bit(&mut out, a[9], a[30], a[51], 4);
    b64_from_24bit(&mut out, a[31], a[52], a[10], 4);
    b64_from_24bit(&mut out, a[53], a[11], a[32], 4);
    b64_from_24bit(&mut out, a[12], a[33], a[54], 4);
    b64_from_24bit(&mut out, a[34], a[55], a[13], 4);
    b64_from_24bit(&mut out, a[56], a[14], a[35], 4);
    b64_from_24bit(&mut out, a[15], a[36], a[57], 4);
    b64_from_24bit(&mut out, a[37], a[58], a[16], 4);
    b64_from_24bit(&mut out, a[59], a[17], a[38], 4);
    b64_from_24bit(&mut out, a[18], a[39], a[60], 4);
    b64_from_24bit(&mut out, a[40], a[61], a[19], 4);
    b64_from_24bit(&mut out, a[62], a[20], a[41], 4);
    b64_from_24bit(&mut out, 0, 0, a[63], 2);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha512_crypt_round_trip_and_errors() {
        let h = sha512_crypt(b"Hello world!", "saltstring", None).unwrap();
        assert_eq!(
            h,
            "$6$saltstring$svn8UoSVapNtMuq1ukKS4tPQd8iKwSMHWjl/O817G3uBnIFNjnQJuesI68u4OTLiBFdcbYEdFCoEOfaS35inz1"
        );
        assert!(verify_sha512_crypt(b"Hello world!", &h));
        assert!(!verify_sha512_crypt(b"wrong", &h));
        assert_eq!(sha512_crypt(b"pw", "", None), Err(CryptError::EmptySalt));
        assert_eq!(sha512_crypt(b"pw", "bad$salt", None), Err(CryptError::InvalidSaltChar));
        assert_eq!(sha512_crypt(b"a\0b", "salt", None), Err(CryptError::PasswordContainsNul));
    }
}
