//! Clean-room `libsandbox.1.dylib` (`<sandbox.h>` / Seatbelt SBPL API):
//! parameter dictionary, SBPL syntax validation compiler, and graceful apply.

use alloc::collections::BTreeMap;
use alloc::string::String;

/// Seatbelt parameter bag (`sandbox_create_params` / `sandbox_set_param` / `sandbox_free_params`).
#[derive(Debug, Clone, Default)]
pub struct SandboxParams {
    entries: BTreeMap<String, String>,
}

impl SandboxParams {
    pub fn new() -> Self {
        Self { entries: BTreeMap::new() }
    }

    /// Set a key/value parameter. Returns `0` on success, `-1` if key is empty.
    pub fn set(&mut self, key: &str, value: &str) -> i32 {
        if key.is_empty() {
            return -1;
        }
        self.entries.insert(String::from(key), String::from(value));
        0
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Compiled Seatbelt profile (`sandbox_compile_string` / `sandbox_free_profile`).
#[derive(Debug, Clone)]
pub struct SandboxProfile {
    pub version: u32,
    pub source: String,
    pub param_count: usize,
    pub default_allow: bool,
}

/// Compile an SBPL profile string with basic structural validation (non-empty,
/// balanced parentheses ignoring `;` line comments and double-quoted strings,
/// and optional `(version N)` header).
pub fn compile_string(profile: &str, params: Option<&SandboxParams>) -> Result<SandboxProfile, String> {
    if profile.trim().is_empty() {
        return Err(String::from("empty sandbox profile"));
    }
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut in_comment = false;
    for ch in profile.chars() {
        if in_comment {
            if ch == '\n' {
                in_comment = false;
            }
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            ';' => in_comment = true,
            '"' => in_string = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return Err(String::from("unmatched closing parenthesis in sandbox profile"));
                }
            }
            _ => {}
        }
    }
    if in_string {
        return Err(String::from("unterminated string literal in sandbox profile"));
    }
    if depth != 0 {
        return Err(String::from("unbalanced parentheses in sandbox profile"));
    }
    let version = if profile.contains("(version 1)") {
        1
    } else if profile.contains("(version 2)") {
        2
    } else if profile.contains("(version 3)") {
        3
    } else {
        1
    };
    let default_allow = profile.contains("(allow default)");
    Ok(SandboxProfile {
        version,
        source: String::from(profile),
        param_count: params.map_or(0, SandboxParams::len),
        default_allow,
    })
}

/// Apply a compiled profile. Poly currently runs single-policy userland with
/// graceful success (`0`) so `--no-sandbox` and sandboxed helpers proceed.
pub fn apply_profile(_profile: &SandboxProfile) -> i32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_and_sbpl_compile_roundtrip() {
        let mut p = SandboxParams::new();
        assert_eq!(p.set("HOME", "/Users/poly"), 0);
        assert_eq!(p.set("", "bad"), -1);
        assert_eq!(p.get("HOME"), Some("/Users/poly"));

        let sbpl = "(version 1)\n; comment with )\n(deny default)\n(allow file-read* (subpath \"(paren)\"))\n";
        let compiled = compile_string(sbpl, Some(&p)).unwrap();
        assert_eq!(compiled.version, 1);
        assert_eq!(compiled.param_count, 1);
        assert!(!compiled.default_allow);
        assert_eq!(apply_profile(&compiled), 0);
    }

    #[test]
    fn rejects_invalid_sbpl() {
        assert!(compile_string("", None).is_err());
        assert!(compile_string("(version 1", None).is_err());
        assert!(compile_string("(version 1))", None).is_err());
        assert!(compile_string("(allow \"unterminated)", None).is_err());
    }
}
