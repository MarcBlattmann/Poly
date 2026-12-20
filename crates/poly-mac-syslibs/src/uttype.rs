//! Clean-room `UniformTypeIdentifiers.framework` (`<UniformTypeIdentifiers/UTType.h>`).

use alloc::string::String;

// Public SDK constants (`<UniformTypeIdentifiers/UTCoreTypes.h>`, `<UTTagClass.h>`).
pub const UT_TAG_CLASS_FILENAME_EXTENSION: &str = "public.filename-extension";
pub const UT_TAG_CLASS_MIME_TYPE: &str = "public.mime-type";

pub const UT_TYPE_CONTENT: &str = "public.content";
pub const UT_TYPE_HTML: &str = "public.html";
pub const UT_TYPE_IMAGE: &str = "public.image";
pub const UT_TYPE_INTERNET_LOCATION: &str = "com.apple.internet-location";
pub const UT_TYPE_INTERNET_SHORTCUT: &str = "public.internet-shortcut";
pub const UT_TYPE_PNG: &str = "public.png";
pub const UT_TYPE_SVG: &str = "public.svg-image";
pub const UT_TYPE_UTF8_PLAIN_TEXT: &str = "public.utf8-plain-text";

/// Metadata record for a Uniform Type Identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeRecord {
    pub identifier: &'static str,
    pub preferred_extension: Option<&'static str>,
    pub preferred_mime: Option<&'static str>,
    pub supertypes: &'static [&'static str],
}

pub const KNOWN_TYPES: &[TypeRecord] = &[
    TypeRecord { identifier: "public.item", preferred_extension: None, preferred_mime: None, supertypes: &[] },
    TypeRecord {
        identifier: "public.data",
        preferred_extension: None,
        preferred_mime: Some("application/octet-stream"),
        supertypes: &["public.item"],
    },
    TypeRecord {
        identifier: UT_TYPE_CONTENT,
        preferred_extension: None,
        preferred_mime: None,
        supertypes: &["public.item"],
    },
    TypeRecord {
        identifier: "public.text",
        preferred_extension: Some("txt"),
        preferred_mime: Some("text/plain"),
        supertypes: &["public.data", UT_TYPE_CONTENT],
    },
    TypeRecord {
        identifier: "public.plain-text",
        preferred_extension: Some("txt"),
        preferred_mime: Some("text/plain"),
        supertypes: &["public.text"],
    },
    TypeRecord {
        identifier: UT_TYPE_UTF8_PLAIN_TEXT,
        preferred_extension: Some("txt"),
        preferred_mime: Some("text/plain"),
        supertypes: &["public.plain-text"],
    },
    TypeRecord {
        identifier: UT_TYPE_HTML,
        preferred_extension: Some("html"),
        preferred_mime: Some("text/html"),
        supertypes: &["public.text"],
    },
    TypeRecord {
        identifier: UT_TYPE_IMAGE,
        preferred_extension: None,
        preferred_mime: None,
        supertypes: &["public.data", UT_TYPE_CONTENT],
    },
    TypeRecord {
        identifier: UT_TYPE_PNG,
        preferred_extension: Some("png"),
        preferred_mime: Some("image/png"),
        supertypes: &[UT_TYPE_IMAGE],
    },
    TypeRecord {
        identifier: "public.jpeg",
        preferred_extension: Some("jpg"),
        preferred_mime: Some("image/jpeg"),
        supertypes: &[UT_TYPE_IMAGE],
    },
    TypeRecord {
        identifier: UT_TYPE_SVG,
        preferred_extension: Some("svg"),
        preferred_mime: Some("image/svg+xml"),
        supertypes: &[UT_TYPE_IMAGE, "public.xml"],
    },
    TypeRecord {
        identifier: "public.xml",
        preferred_extension: Some("xml"),
        preferred_mime: Some("application/xml"),
        supertypes: &["public.text"],
    },
    TypeRecord {
        identifier: "com.adobe.pdf",
        preferred_extension: Some("pdf"),
        preferred_mime: Some("application/pdf"),
        supertypes: &["public.data", UT_TYPE_CONTENT],
    },
    TypeRecord {
        identifier: UT_TYPE_INTERNET_LOCATION,
        preferred_extension: Some("webloc"),
        preferred_mime: None,
        supertypes: &["public.data"],
    },
    TypeRecord {
        identifier: UT_TYPE_INTERNET_SHORTCUT,
        preferred_extension: Some("url"),
        preferred_mime: None,
        supertypes: &["public.data"],
    },
];

pub fn lookup_by_identifier(id: &str) -> Option<&'static TypeRecord> {
    KNOWN_TYPES.iter().find(|t| t.identifier.eq_ignore_ascii_case(id))
}

pub fn lookup_by_extension(ext: &str) -> Option<&'static TypeRecord> {
    let e = ext.strip_prefix('.').unwrap_or(ext);
    if e.eq_ignore_ascii_case("htm") {
        return lookup_by_identifier(UT_TYPE_HTML);
    }
    if e.eq_ignore_ascii_case("jpeg") {
        return lookup_by_identifier("public.jpeg");
    }
    KNOWN_TYPES.iter().find(|t| t.preferred_extension.is_some_and(|pe| pe.eq_ignore_ascii_case(e)))
}

pub fn lookup_by_mime(mime: &str) -> Option<&'static TypeRecord> {
    let base = mime.split(';').next().unwrap_or(mime).trim();
    KNOWN_TYPES.iter().find(|t| t.preferred_mime.is_some_and(|pm| pm.eq_ignore_ascii_case(base)))
}

/// Check whether `id` conforms to `target` (reflexive and transitive).
pub fn conforms_to(id: &str, target: &str) -> bool {
    if id.eq_ignore_ascii_case(target) {
        return true;
    }
    let Some(rec) = lookup_by_identifier(id) else {
        return false;
    };
    rec.supertypes.iter().any(|&sup| conforms_to(sup, target))
}

/// Canonicalize an identifier into a `String` for dynamic `UTType` objects.
pub fn normalize_identifier(id: &str) -> String {
    if let Some(rec) = lookup_by_identifier(id) { String::from(rec.identifier) } else { id.to_ascii_lowercase() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conformance_and_tag_lookups() {
        assert!(conforms_to(UT_TYPE_PNG, UT_TYPE_IMAGE));
        assert!(conforms_to(UT_TYPE_PNG, UT_TYPE_CONTENT));
        assert!(conforms_to(UT_TYPE_PNG, "public.data"));
        assert!(!conforms_to(UT_TYPE_PNG, UT_TYPE_HTML));
        assert!(conforms_to(UT_TYPE_UTF8_PLAIN_TEXT, "public.text"));
        assert_eq!(lookup_by_extension("htm").unwrap().identifier, UT_TYPE_HTML);
        assert_eq!(lookup_by_extension(".png").unwrap().identifier, UT_TYPE_PNG);
        assert_eq!(lookup_by_mime("image/svg+xml; charset=utf-8").unwrap().identifier, UT_TYPE_SVG);
    }
}
