//! Clean-room MSVC C++ symbol name undecorator (`UnDecorateSymbolName` /
//! `UnDecorateSymbolNameW`, `dbghelp.h`).
//!
//! Handles common decorated names (`?name@scope@@...`, constructors `??0`,
//! destructors `??1`, calling conventions, access specifiers, primitive types,
//! pointers/references, struct/class tags, and identifier backreferences).
//! Unrecognized or deeply complex encodings fall back cleanly to the original
//! symbol name without panicking.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// `UNDNAME_*` flags (`dbghelp.h`).
pub mod flags {
    pub const COMPLETE: u32 = 0x0000;
    pub const NO_LEADING_UNDERSCORES: u32 = 0x0001;
    pub const NO_MS_KEYWORDS: u32 = 0x0002;
    pub const NO_FUNCTION_RETURNS: u32 = 0x0004;
    pub const NO_ACCESS_SPECIFIERS: u32 = 0x0080;
    pub const NAME_ONLY: u32 = 0x1000;
}

/// Undecorate an MSVC C++ decorated symbol name.
///
/// Always returns a valid, non-empty string if `name` is non-empty (falling
/// back to `name` verbatim when not a recognized `?`-decorated symbol).
pub fn undecorate(name: &str, opts: u32) -> String {
    if !name.starts_with('?') {
        return name.to_string();
    }
    let mut p = Parser::new(name.as_bytes());
    p.parse(opts).unwrap_or_else(|| name.to_string())
}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
    names: Vec<String>,
    types: Vec<String>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a [u8]) -> Self {
        Self { src, pos: 0, names: Vec::new(), types: Vec::new() }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn read_ident(&mut self) -> Option<String> {
        // Backreference: single digit '0'..='9'.
        if let Some(d @ b'0'..=b'9') = self.peek() {
            self.pos += 1;
            let idx = (d - b'0') as usize;
            return self.names.get(idx).cloned();
        }
        let start = self.pos;
        while let Some(b) = self.next() {
            if b == b'@' {
                let s = core::str::from_utf8(&self.src[start..self.pos - 1]).ok()?.to_string();
                if s.is_empty() {
                    return None;
                }
                if self.names.len() < 10 {
                    self.names.push(s.clone());
                }
                return Some(s);
            }
        }
        None
    }

    fn parse_special_name(&mut self) -> Option<Special> {
        let code = self.next()?;
        match code {
            b'0' => Some(Special::Ctor),
            b'1' => Some(Special::Dtor),
            b'2' => Some(Special::Named("operator new")),
            b'3' => Some(Special::Named("operator delete")),
            b'4' => Some(Special::Named("operator=")),
            b'5' => Some(Special::Named("operator>>")),
            b'6' => Some(Special::Named("operator<<")),
            b'7' => Some(Special::Named("operator!")),
            b'8' => Some(Special::Named("operator==")),
            b'9' => Some(Special::Named("operator!=")),
            b'A' => Some(Special::Named("operator[]")),
            b'C' => Some(Special::Named("operator->")),
            b'D' => Some(Special::Named("operator*")),
            b'E' => Some(Special::Named("operator++")),
            b'F' => Some(Special::Named("operator--")),
            b'G' => Some(Special::Named("operator-")),
            b'H' => Some(Special::Named("operator+")),
            b'I' => Some(Special::Named("operator&")),
            b'R' => Some(Special::Named("operator()")),
            _ => None,
        }
    }

    fn parse(&mut self, opts: u32) -> Option<String> {
        if !self.eat(b'?') {
            return None;
        }
        let mut special = None;
        let first_name = if self.eat(b'?') {
            special = Some(self.parse_special_name()?);
            None
        } else {
            Some(self.read_ident()?)
        };

        let mut scopes = Vec::new();
        while let Some(b) = self.peek() {
            if b == b'@' {
                self.pos += 1;
                break;
            }
            scopes.push(self.read_ident()?);
        }

        // Build qualified name: scopes in reverse order (innermost first in mangling).
        scopes.reverse();
        let leaf = match (special, first_name) {
            (Some(Special::Ctor), None) => scopes.last().cloned()?,
            (Some(Special::Dtor), None) => format!("~{}", scopes.last()?),
            (Some(Special::Named(op)), None) => op.to_string(),
            (None, Some(n)) => n,
            _ => return None,
        };
        let mut qualified = String::new();
        for s in &scopes {
            qualified.push_str(s);
            qualified.push_str("::");
        }
        qualified.push_str(&leaf);

        if opts & flags::NAME_ONLY != 0 {
            return Some(qualified);
        }

        // Decode function type info if present.
        let (access, is_static, is_method, has_this_cv) = match self.next()? {
            // Free functions: Y = global/near.
            b'Y' => (None, false, false, false),
            // Member functions.
            b'A' | b'B' => (Some("private:"), false, true, true),
            b'C' | b'D' => (Some("private:"), true, false, false),
            b'E' | b'F' => (Some("private: virtual"), false, true, true),
            b'I' | b'J' => (Some("protected:"), false, true, true),
            b'K' | b'L' => (Some("protected:"), true, false, false),
            b'M' | b'N' => (Some("protected: virtual"), false, true, true),
            b'Q' | b'R' => (Some("public:"), false, true, true),
            b'S' | b'T' => (Some("public:"), true, false, false),
            b'U' | b'V' => (Some("public: virtual"), false, true, true),
            // Simple data symbol (`?x@@3HA`).
            b'3' => {
                let ty = self.parse_type()?;
                return Some(format!("{ty} {qualified}"));
            }
            _ => return None,
        };

        // Optional x64 pointer modifier 'E' (e.g. QEAAX...) before this-cv.
        let mut this_cv = "";
        if has_this_cv {
            let _ = self.eat(b'E'); // __ptr64
            this_cv = match self.next()? {
                b'A' => "",
                b'B' => " const",
                b'C' => " volatile",
                b'D' => " const volatile",
                _ => return None,
            };
        }

        let cc = match self.next()? {
            b'A' | b'B' | b'C' | b'D' => "__cdecl",
            b'E' | b'F' => "__thiscall",
            b'G' | b'H' => "__stdcall",
            b'I' | b'J' => "__fastcall",
            b'M' | b'N' => "__clrcall",
            b'Q' | b'R' => "__vectorcall",
            _ => return None,
        };

        // Return type ('@' means constructor/destructor has no return type).
        let ret = if self.eat(b'@') { None } else { Some(self.parse_type()?) };

        // Parameter list terminated by 'Z' (or '@' then 'Z').
        let mut params = Vec::new();
        if self.eat(b'X') {
            params.push("void".to_string());
        } else {
            loop {
                match self.peek() {
                    Some(b'@') => {
                        self.pos += 1;
                        break;
                    }
                    Some(b'Z') => break,
                    None => break,
                    _ => params.push(self.parse_type()?),
                }
            }
        }
        let _ = is_method;

        let mut out = String::new();
        if opts & flags::NO_ACCESS_SPECIFIERS == 0 {
            if let Some(a) = access {
                out.push_str(a);
                out.push(' ');
            }
            if is_static {
                out.push_str("static ");
            }
        }
        if opts & flags::NO_FUNCTION_RETURNS == 0
            && let Some(r) = ret
        {
            out.push_str(&r);
            out.push(' ');
        }
        if opts & flags::NO_MS_KEYWORDS == 0 {
            let kw = if opts & flags::NO_LEADING_UNDERSCORES != 0 { cc.trim_start_matches('_') } else { cc };
            out.push_str(kw);
            out.push(' ');
        }
        out.push_str(&qualified);
        out.push('(');
        for (i, p) in params.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(p);
        }
        out.push(')');
        out.push_str(this_cv);
        Some(out)
    }

    fn parse_type(&mut self) -> Option<String> {
        let b = self.next()?;
        let ty = match b {
            b'X' => "void".to_string(),
            b'C' => "signed char".to_string(),
            b'D' => "char".to_string(),
            b'E' => "unsigned char".to_string(),
            b'F' => "short".to_string(),
            b'G' => "unsigned short".to_string(),
            b'H' => "int".to_string(),
            b'I' => "unsigned int".to_string(),
            b'J' => "long".to_string(),
            b'K' => "unsigned long".to_string(),
            b'M' => "float".to_string(),
            b'N' => "double".to_string(),
            b'O' => "long double".to_string(),
            b'_' => match self.next()? {
                b'J' => "__int64".to_string(),
                b'K' => "unsigned __int64".to_string(),
                b'N' => "bool".to_string(),
                b'W' => "wchar_t".to_string(),
                _ => return None,
            },
            b'0'..=b'9' => {
                let idx = (b - b'0') as usize;
                return self.types.get(idx).cloned();
            }
            b'P' | b'Q' | b'A' => {
                let is_ref = b == b'A';
                let is_const_ptr = b == b'Q';
                // Skip optional x64 __ptr64 ('E').
                let _ = self.eat(b'E');
                let cv = match self.next()? {
                    b'A' => "",
                    b'B' => " const",
                    b'C' => " volatile",
                    b'D' => " const volatile",
                    _ => return None,
                };
                let inner = self.parse_type()?;
                let s = if is_ref {
                    format!("{inner}{cv} &")
                } else if is_const_ptr {
                    format!("{inner}{cv} * const")
                } else {
                    format!("{inner}{cv} *")
                };
                if self.types.len() < 10 {
                    self.types.push(s.clone());
                }
                return Some(s);
            }
            b'U' | b'V' => {
                let prefix = if b == b'U' { "struct " } else { "class " };
                let mut parts = Vec::new();
                while let Some(c) = self.peek() {
                    if c == b'@' {
                        self.pos += 1;
                        break;
                    }
                    parts.push(self.read_ident()?);
                }
                if parts.is_empty() {
                    return None;
                }
                parts.reverse();
                let mut s = String::from(prefix);
                for (i, part) in parts.iter().enumerate() {
                    if i > 0 {
                        s.push_str("::");
                    }
                    s.push_str(part);
                }
                if self.types.len() < 10 {
                    self.types.push(s.clone());
                }
                return Some(s);
            }
            _ => return None,
        };
        Some(ty)
    }
}

enum Special {
    Ctor,
    Dtor,
    Named(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undecorates_common_symbols() {
        assert_eq!(undecorate("plain_c_symbol", flags::COMPLETE), "plain_c_symbol");
        assert_eq!(undecorate("?foo@@YAXH@Z", flags::COMPLETE), "void __cdecl foo(int)");
        assert_eq!(undecorate("?foo@@YAXH@Z", flags::NAME_ONLY), "foo");
        assert_eq!(undecorate("?bar@Foo@ns@@QEAAXH@Z", flags::COMPLETE), "public: void __cdecl ns::Foo::bar(int)");
        assert_eq!(undecorate("?bar@Foo@ns@@QEAAXH@Z", flags::NAME_ONLY), "ns::Foo::bar");
        assert_eq!(undecorate("??0Widget@@QEAA@XZ", flags::COMPLETE), "public: __cdecl Widget::Widget(void)");
        assert_eq!(undecorate("??1Widget@@QEAA@XZ", flags::COMPLETE), "public: __cdecl Widget::~Widget(void)");
        assert_eq!(
            undecorate("?get@Box@@QEBAPEBDXZ", flags::COMPLETE),
            "public: char const * __cdecl Box::get(void) const"
        );
        assert_eq!(undecorate("?sum@@YAHH_N@Z", flags::NO_MS_KEYWORDS), "int sum(int, bool)");
        assert_eq!(undecorate("?val@@3HA", flags::COMPLETE), "int val");
    }

    #[test]
    fn falls_back_gracefully_on_unknown_encoding() {
        let exotic = "?$weird@encoding!@#";
        assert_eq!(undecorate(exotic, flags::COMPLETE), exotic);
    }

    #[test]
    fn respects_flags_and_backreferences() {
        assert_eq!(
            undecorate("?dup@@YAHPEBD0@Z", flags::NO_FUNCTION_RETURNS | flags::NO_MS_KEYWORDS),
            "dup(char const *, char const *)"
        );
        assert_eq!(undecorate("?x@Foo@@QEAAXXZ", flags::NO_ACCESS_SPECIFIERS), "void __cdecl Foo::x(void)");
        assert_eq!(undecorate("?x@Foo@@QEAAXXZ", flags::NO_LEADING_UNDERSCORES), "public: void cdecl Foo::x(void)");
    }
}
