//! Basic Uniform Type Identifier (`UTType`) mapping helpers.

/// Maps a filename extension (with or without leading `.`) to a UTI.
#[must_use]
pub fn extension_to_uti(ext: &str) -> &'static str {
    let ext = ext.strip_prefix('.').unwrap_or(ext);
    if ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm") {
        "public.html"
    } else if ext.eq_ignore_ascii_case("txt") || ext.eq_ignore_ascii_case("text") {
        "public.plain-text"
    } else if ext.eq_ignore_ascii_case("png") {
        "public.png"
    } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
        "public.jpeg"
    } else if ext.eq_ignore_ascii_case("gif") {
        "com.compuserve.gif"
    } else if ext.eq_ignore_ascii_case("svg") {
        "public.svg-image"
    } else if ext.eq_ignore_ascii_case("json") {
        "public.json"
    } else if ext.eq_ignore_ascii_case("xml") {
        "public.xml"
    } else if ext.eq_ignore_ascii_case("pdf") {
        "com.adobe.pdf"
    } else if ext.eq_ignore_ascii_case("zip") {
        "public.zip-archive"
    } else if ext.eq_ignore_ascii_case("css") {
        "public.css"
    } else if ext.eq_ignore_ascii_case("js") || ext.eq_ignore_ascii_case("mjs") {
        "com.netscape.javascript-source"
    } else {
        "public.data"
    }
}

/// Maps a MIME type (ignoring parameters after `;`) to a UTI.
#[must_use]
pub fn mime_to_uti(mime: &str) -> &'static str {
    let base = mime.split(';').next().unwrap_or(mime).trim();
    if base.eq_ignore_ascii_case("text/html") {
        "public.html"
    } else if base.eq_ignore_ascii_case("text/plain") {
        "public.plain-text"
    } else if base.eq_ignore_ascii_case("text/css") {
        "public.css"
    } else if base.eq_ignore_ascii_case("text/javascript") || base.eq_ignore_ascii_case("application/javascript") {
        "com.netscape.javascript-source"
    } else if base.eq_ignore_ascii_case("image/png") {
        "public.png"
    } else if base.eq_ignore_ascii_case("image/jpeg") {
        "public.jpeg"
    } else if base.eq_ignore_ascii_case("image/gif") {
        "com.compuserve.gif"
    } else if base.eq_ignore_ascii_case("image/svg+xml") {
        "public.svg-image"
    } else if base.eq_ignore_ascii_case("application/json") {
        "public.json"
    } else if base.eq_ignore_ascii_case("application/xml") || base.eq_ignore_ascii_case("text/xml") {
        "public.xml"
    } else if base.eq_ignore_ascii_case("application/pdf") {
        "com.adobe.pdf"
    } else if base.eq_ignore_ascii_case("application/zip") {
        "public.zip-archive"
    } else {
        "public.data"
    }
}

/// Returns a preferred MIME type for known UTIs.
#[must_use]
pub fn uti_to_mime(uti: &str) -> Option<&'static str> {
    match uti {
        "public.html" => Some("text/html"),
        "public.plain-text" => Some("text/plain"),
        "public.css" => Some("text/css"),
        "com.netscape.javascript-source" => Some("text/javascript"),
        "public.png" => Some("image/png"),
        "public.jpeg" => Some("image/jpeg"),
        "com.compuserve.gif" => Some("image/gif"),
        "public.svg-image" => Some("image/svg+xml"),
        "public.json" => Some("application/json"),
        "public.xml" => Some("application/xml"),
        "com.adobe.pdf" => Some("application/pdf"),
        "public.zip-archive" => Some("application/zip"),
        "public.data" => Some("application/octet-stream"),
        _ => None,
    }
}

/// Returns `true` if `uti` conforms to `target_uti` in the basic UTI hierarchy.
#[must_use]
pub fn conforms_to(uti: &str, target_uti: &str) -> bool {
    if uti == target_uti {
        return true;
    }
    if target_uti == "public.item" {
        return true;
    }
    match uti {
        "public.html" | "public.plain-text" | "public.css" | "public.xml" | "com.netscape.javascript-source" => {
            matches!(target_uti, "public.text" | "public.data" | "public.content")
        }
        "public.json" => matches!(target_uti, "public.text" | "public.data" | "public.content"),
        "public.png" | "public.jpeg" | "com.compuserve.gif" | "public.svg-image" => {
            matches!(target_uti, "public.image" | "public.data" | "public.content")
        }
        "com.adobe.pdf" => matches!(target_uti, "public.data" | "public.content" | "public.composite-content"),
        "public.zip-archive" => matches!(target_uti, "public.archive" | "public.data"),
        "public.folder" => target_uti == "public.directory",
        "public.text" | "public.image" => matches!(target_uti, "public.data" | "public.content"),
        "public.data" => target_uti == "public.content",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_and_mime_mappings() {
        assert_eq!(extension_to_uti(".HTML"), "public.html");
        assert_eq!(extension_to_uti("png"), "public.png");
        assert_eq!(extension_to_uti("jpeg"), "public.jpeg");
        assert_eq!(extension_to_uti("json"), "public.json");
        assert_eq!(extension_to_uti("txt"), "public.plain-text");
        assert_eq!(extension_to_uti("unknown"), "public.data");

        assert_eq!(mime_to_uti("text/html; charset=utf-8"), "public.html");
        assert_eq!(mime_to_uti("application/json"), "public.json");
        assert_eq!(mime_to_uti("application/octet-stream"), "public.data");

        assert_eq!(uti_to_mime("public.png"), Some("image/png"));
        assert_eq!(uti_to_mime("custom.unknown"), None);
    }

    #[test]
    fn conformance_hierarchy() {
        assert!(conforms_to("public.html", "public.html"));
        assert!(conforms_to("public.html", "public.text"));
        assert!(conforms_to("public.html", "public.data"));
        assert!(conforms_to("public.png", "public.image"));
        assert!(!conforms_to("public.png", "public.text"));
        assert!(conforms_to("public.folder", "public.directory"));
        assert!(conforms_to("public.folder", "public.item"));
    }
}
