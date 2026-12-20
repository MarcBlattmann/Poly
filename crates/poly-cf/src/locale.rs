//! Minimal `CFLocale` identifier parsing (`<CoreFoundation/CFLocale.h>`,
//! BCP 47 / Unicode CLDR locale identifier syntax).

use alloc::string::String;

/// Components extracted from a locale identifier such as `en_US`, `zh-Hans_CN`,
/// or `de_CH_POSIX`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocaleParts {
    pub identifier: String,
    pub language: String,
    pub script: Option<String>,
    pub country: Option<String>,
    pub variant: Option<String>,
}

/// Parse a locale identifier into canonicalized components.
pub fn parse_identifier(raw: &str) -> LocaleParts {
    let base = raw.split('@').next().unwrap_or(raw).trim();
    let norm = base.replace('-', "_");
    let parts: alloc::vec::Vec<&str> = norm.split('_').filter(|s| !s.is_empty()).collect();

    let mut out = LocaleParts { identifier: String::from(base), ..LocaleParts::default() };
    let Some(&lang) = parts.first() else {
        return out;
    };
    out.language = lang.to_ascii_lowercase();

    let mut idx = 1;
    if let Some(&p) = parts.get(idx)
        && p.len() == 4
        && p.bytes().all(|b| b.is_ascii_alphabetic())
    {
        let mut sc = String::with_capacity(4);
        for (i, ch) in p.chars().enumerate() {
            sc.push(if i == 0 { ch.to_ascii_uppercase() } else { ch.to_ascii_lowercase() });
        }
        out.script = Some(sc);
        idx += 1;
    }

    if let Some(&p) = parts.get(idx)
        && ((p.len() == 2 && p.bytes().all(|b| b.is_ascii_alphabetic()))
            || (p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit())))
    {
        out.country = Some(p.to_ascii_uppercase());
        idx += 1;
    }

    if idx < parts.len() {
        out.variant = Some(parts[idx..].join("_"));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_identifiers() {
        let en = parse_identifier("en_US");
        assert_eq!(en.language, "en");
        assert_eq!(en.country.as_deref(), Some("US"));
        assert_eq!(en.script, None);

        let zh = parse_identifier("zh-hans-cn");
        assert_eq!(zh.language, "zh");
        assert_eq!(zh.script.as_deref(), Some("Hans"));
        assert_eq!(zh.country.as_deref(), Some("CN"));

        let de = parse_identifier("de_CH_POSIX");
        assert_eq!(de.language, "de");
        assert_eq!(de.country.as_deref(), Some("CH"));
        assert_eq!(de.variant.as_deref(), Some("POSIX"));
    }
}
