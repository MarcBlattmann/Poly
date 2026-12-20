//! Cross-desktop shared user preferences translator.
//!
//! Each desktop keeps its own theme, panel, wallpaper, and shortcut settings
//! untouched. Only the four canonical settings from `docs/desktop-sessions-plan.md`
//! §7.1 follow the user one-way across switches:
//!
//! - **Language / locale** (`LANG`, `plasma-localerc`, GNOME `locale` + `locale.conf`)
//! - **Keyboard layout** (XKB layout/variant in `shell.conf`, GNOME `dconf`, KDE `kxkbrc`)
//! - **Time zone** (`timezone` in `shell.conf`, `TZ` environment override)
//! - **Display scale** (`scale` in `shell.conf`, GNOME `dconf` interface/mutter, KDE `kwinrc`)

use crate::session::{GNOME_SESSION_ID, PLASMA_SESSION_ID, POLY_SESSION_ID};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Relative path under `$HOME` for Poly Shell settings.
pub const POLY_SHELL_CONF_REL: &str = ".config/poly/shell.conf";
/// Relative path under `$HOME` for GNOME dconf keyfile overrides.
pub const GNOME_DCONF_KEYFILE_REL: &str = ".config/dconf/poly-shared.ini";
/// Relative path under `$HOME` for per-user `locale.conf`.
pub const USER_LOCALE_CONF_REL: &str = ".config/locale.conf";
/// Relative path under `$HOME` for KDE keyboard settings.
pub const KDE_KXKBRC_REL: &str = ".config/kxkbrc";
/// Relative path under `$HOME` for KDE locale settings.
pub const KDE_PLASMA_LOCALERC_REL: &str = ".config/plasma-localerc";
/// Relative path under `$HOME` for KWin configuration.
pub const KDE_KWINRC_REL: &str = ".config/kwinrc";

/// Canonical user settings that follow the user across desktops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedUserPrefs {
    /// POSIX locale string (e.g. `"en_US.UTF-8"`, `"de_CH.UTF-8"`).
    pub locale: String,
    /// Poly keyboard name (e.g. `"us"`, `"de-ch"`, `"de"`) or XKB spec (`"ch(fr)"`).
    pub keyboard_layout: String,
    /// IANA time zone (e.g. `"UTC"`, `"Europe/Zurich"`).
    pub time_zone: String,
    /// Output scale percentage (`100`, `125`, `150`, `175`, `200`).
    pub scale_percent: u32,
}

impl Default for SharedUserPrefs {
    fn default() -> Self {
        SharedUserPrefs {
            locale: String::from("en_US.UTF-8"),
            keyboard_layout: String::from("us"),
            time_zone: String::from("UTC"),
            scale_percent: 100,
        }
    }
}

impl SharedUserPrefs {
    /// Map the canonical keyboard name to an XKB `(layout, variant)` pair.
    pub fn xkb_layout_variant(&self) -> (&str, &str) {
        if let Some((layout, rest)) = self.keyboard_layout.split_once('(')
            && let Some(variant) = rest.strip_suffix(')')
        {
            return (layout, variant);
        }
        match self.keyboard_layout.as_str() {
            "us" => ("us", ""),
            "de-ch" | "ch" => ("ch", ""),
            "fr-ch" => ("ch", "fr"),
            "de" => ("de", ""),
            "fr" => ("fr", ""),
            "gb" | "uk" => ("gb", ""),
            other => (other, ""),
        }
    }

    /// Format the XKB input source list for GNOME's `org/gnome/desktop/input-sources`.
    pub fn gnome_xkb_sources(&self) -> String {
        let (layout, variant) = self.xkb_layout_variant();
        if variant.is_empty() { format!("[('xkb', '{layout}')]") } else { format!("[('xkb', '{layout}+{variant}')]") }
    }

    /// Format `scale_percent` as a decimal factor (e.g. `150` -> `"1.5"`).
    pub fn scale_factor_string(&self) -> String {
        let p = self.scale_percent.clamp(50, 400);
        let whole = p / 100;
        let frac = p % 100;
        if frac == 0 {
            format!("{whole}.0")
        } else if frac.is_multiple_of(10) {
            format!("{whole}.{}", frac / 10)
        } else {
            format!("{whole}.{frac:02}")
        }
    }

    /// Extract shared preferences from Poly's `shell.conf` text.
    pub fn from_poly_shell_conf(text: &str) -> SharedUserPrefs {
        let mut prefs = SharedUserPrefs::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "locale" | "lang" if !v.is_empty() => prefs.locale = v.to_string(),
                "keyboard" if !v.is_empty() => prefs.keyboard_layout = v.to_string(),
                "timezone" if !v.is_empty() => prefs.time_zone = v.to_string(),
                "scale" => {
                    if let Ok(n) = v.parse::<u32>() {
                        prefs.scale_percent = match n {
                            1..=3 => n * 100,
                            50..=400 => n,
                            _ => prefs.scale_percent,
                        };
                    }
                }
                _ => {}
            }
        }
        prefs
    }
}

/// One config file write produced by [`build_sync_plan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigFile {
    pub path: String,
    pub content: String,
}

/// Complete preferences sync plan for one desktop target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncPlan {
    pub target: String,
    pub files: Vec<ConfigFile>,
    pub env_overrides: Vec<(String, String)>,
}

/// Build the full config-file write plan for `desktop_id` under `home`.
pub fn build_sync_plan(
    desktop_id: &str,
    home: &str,
    prefs: &SharedUserPrefs,
    existing_files: &[(String, String)],
) -> SyncPlan {
    let existing = |path: &str| existing_files.iter().find(|(p, _)| p == path).map_or("", |(_, c)| c.as_str());
    let join = |rel: &str| format!("{}/{rel}", home.trim_end_matches('/'));
    let env_overrides =
        vec![(String::from("LANG"), prefs.locale.clone()), (String::from("TZ"), prefs.time_zone.clone())];

    match desktop_id {
        GNOME_SESSION_ID => {
            let dconf_path = join(GNOME_DCONF_KEYFILE_REL);
            let locale_path = join(USER_LOCALE_CONF_REL);
            SyncPlan {
                target: String::from(GNOME_SESSION_ID),
                files: vec![
                    ConfigFile { content: sync_gnome_dconf_keyfile(existing(&dconf_path), prefs), path: dconf_path },
                    ConfigFile { content: sync_locale_conf(existing(&locale_path), prefs), path: locale_path },
                ],
                env_overrides,
            }
        }
        PLASMA_SESSION_ID => {
            let kxkb_path = join(KDE_KXKBRC_REL);
            let localerc_path = join(KDE_PLASMA_LOCALERC_REL);
            let kwinrc_path = join(KDE_KWINRC_REL);
            SyncPlan {
                target: String::from(PLASMA_SESSION_ID),
                files: vec![
                    ConfigFile { content: sync_kde_kxkbrc(existing(&kxkb_path), prefs), path: kxkb_path },
                    ConfigFile { content: sync_kde_localerc(existing(&localerc_path), prefs), path: localerc_path },
                    ConfigFile { content: sync_kde_kwinrc(existing(&kwinrc_path), prefs), path: kwinrc_path },
                ],
                env_overrides,
            }
        }
        _ => {
            let shell_path = join(POLY_SHELL_CONF_REL);
            SyncPlan {
                target: String::from(POLY_SESSION_ID),
                files: vec![ConfigFile {
                    content: sync_poly_shell_conf(existing(&shell_path), prefs),
                    path: shell_path,
                }],
                env_overrides,
            }
        }
    }
}

/// Update shared keys (`locale`, `keyboard`, `timezone`, `scale`) in Poly's
/// `shell.conf` while keeping theme, wallpaper, volume, tiling, and shortcuts intact.
pub fn sync_poly_shell_conf(existing: &str, prefs: &SharedUserPrefs) -> String {
    let scale = prefs.scale_percent.clamp(50, 400).to_string();
    update_flat_kv(
        existing,
        &[
            ("locale", &prefs.locale),
            ("keyboard", &prefs.keyboard_layout),
            ("timezone", &prefs.time_zone),
            ("scale", &scale),
        ],
    )
}

/// Update shared keys in a GNOME dconf keyfile override without touching theme,
/// panel, extension, or wallpaper sections.
pub fn sync_gnome_dconf_keyfile(existing: &str, prefs: &SharedUserPrefs) -> String {
    let sources = prefs.gnome_xkb_sources();
    let region = format!("'{}'", prefs.locale);
    let p = prefs.scale_percent.clamp(50, 400);
    let int_scale = if p >= 200 { 2 } else { 1 };
    let scaling_factor = format!("uint32 {int_scale}");
    let text_factor = if p.is_multiple_of(100) { String::from("1.0") } else { prefs.scale_factor_string() };

    let mut out = update_ini_section(existing, "org/gnome/desktop/input-sources", &[("sources", &sources)]);
    out = update_ini_section(&out, "org/gnome/system/locale", &[("region", &region)]);
    out = update_ini_section(
        &out,
        "org/gnome/desktop/interface",
        &[("scaling-factor", &scaling_factor), ("text-scaling-factor", &text_factor)],
    );
    if !p.is_multiple_of(100) {
        out =
            update_ini_section(&out, "org/gnome/mutter", &[("experimental-features", "['scale-monitor-framebuffer']")]);
    }
    out
}

/// Parse shared settings back from a GNOME dconf keyfile override.
pub fn parse_gnome_dconf_keyfile(text: &str) -> SharedUserPrefs {
    let mut prefs = SharedUserPrefs::default();
    if let Some(sources) = get_ini_value(text, "org/gnome/desktop/input-sources", "sources")
        && let Some(layout) = parse_gnome_xkb_source(&sources)
    {
        prefs.keyboard_layout = layout;
    }
    if let Some(region) = get_ini_value(text, "org/gnome/system/locale", "region") {
        prefs.locale = region.trim_matches('\'').to_string();
    }
    let int_scale = get_ini_value(text, "org/gnome/desktop/interface", "scaling-factor")
        .and_then(|v| v.strip_prefix("uint32 ").unwrap_or(&v).trim().parse::<u32>().ok())
        .unwrap_or(1);
    let text_scale = get_ini_value(text, "org/gnome/desktop/interface", "text-scaling-factor")
        .and_then(|v| parse_decimal_percent(&v))
        .unwrap_or(100);
    prefs.scale_percent = if text_scale != 100 { text_scale } else { int_scale * 100 };
    prefs
}

/// Update `LANG` in a freedesktop/systemd `locale.conf` file, keeping other `LC_*` keys.
pub fn sync_locale_conf(existing: &str, prefs: &SharedUserPrefs) -> String {
    update_flat_kv(existing, &[("LANG", &prefs.locale)])
}

/// Parse `LANG` from a `locale.conf` file.
pub fn parse_locale_conf(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=')
            && k.trim() == "LANG"
        {
            return Some(v.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// Update KDE Plasma's `kxkbrc` `[Layout]` section while preserving unrelated keys.
pub fn sync_kde_kxkbrc(existing: &str, prefs: &SharedUserPrefs) -> String {
    let (layout, variant) = prefs.xkb_layout_variant();
    update_ini_section(existing, "Layout", &[("LayoutList", layout), ("VariantList", variant), ("Use", "true")])
}

/// Parse `(layout, variant)` back from KDE's `kxkbrc`.
pub fn parse_kde_kxkbrc(text: &str) -> Option<(String, String)> {
    let layout = get_ini_value(text, "Layout", "LayoutList")?;
    let variant = get_ini_value(text, "Layout", "VariantList").unwrap_or_default();
    Some((layout, variant))
}

/// Update KDE Plasma's `plasma-localerc` `[Formats]` and `[Translations]` sections.
pub fn sync_kde_localerc(existing: &str, prefs: &SharedUserPrefs) -> String {
    let lang_short = prefs.locale.split('.').next().unwrap_or(&prefs.locale);
    let mut out = update_ini_section(existing, "Formats", &[("LANG", &prefs.locale)]);
    out = update_ini_section(&out, "Translations", &[("LANGUAGE", lang_short)]);
    out
}

/// Parse `LANG` back from KDE's `plasma-localerc`.
pub fn parse_kde_localerc(text: &str) -> Option<String> {
    get_ini_value(text, "Formats", "LANG")
}

/// Update KWin's `[Xwayland]` `Scale=` entry without touching plugins, themes,
/// window rules, or desktop layout sections.
pub fn sync_kde_kwinrc(existing: &str, prefs: &SharedUserPrefs) -> String {
    let scale = prefs.scale_factor_string();
    update_ini_section(existing, "Xwayland", &[("Scale", &scale)])
}

/// Parse KWin's scale percentage from `[Xwayland]` `Scale=`.
pub fn parse_kde_kwinrc_scale(text: &str) -> Option<u32> {
    get_ini_value(text, "Xwayland", "Scale").and_then(|v| parse_decimal_percent(&v))
}

fn parse_gnome_xkb_source(value: &str) -> Option<String> {
    let (_, rest) = value.split_once("'xkb'")?;
    let (_, rest) = rest.split_once('\'')?;
    let (spec, _) = rest.split_once('\'')?;
    Some(match spec {
        "ch" => String::from("de-ch"),
        other => match other.split_once('+') {
            Some(("ch", "fr")) => String::from("fr-ch"),
            Some((l, v)) => format!("{l}({v})"),
            None => other.to_string(),
        },
    })
}

fn parse_decimal_percent(value: &str) -> Option<u32> {
    let value = value.trim();
    if let Some((whole, frac)) = value.split_once('.') {
        let w: u32 = whole.parse().ok()?;
        let frac_bytes = frac.as_bytes();
        let f = match frac_bytes.len() {
            0 => 0,
            1 => (frac_bytes[0] as char).to_digit(10)? * 10,
            _ => {
                let d1 = (frac_bytes[0] as char).to_digit(10)?;
                let d2 = (frac_bytes[1] as char).to_digit(10)?;
                d1 * 10 + d2
            }
        };
        Some(w * 100 + f)
    } else {
        value.parse::<u32>().ok().map(|w| w * 100)
    }
}

fn update_flat_kv(existing: &str, updates: &[(&str, &str)]) -> String {
    let mut seen = vec![false; updates.len()];
    let mut out = String::new();
    for line in existing.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && let Some((k, _)) = trimmed.split_once('=')
        {
            let key = k.trim();
            if let Some(idx) = updates.iter().position(|(uk, _)| *uk == key) {
                out.push_str(&format!("{}={}\n", updates[idx].0, updates[idx].1));
                seen[idx] = true;
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    for (idx, (k, v)) in updates.iter().enumerate() {
        if !seen[idx] {
            out.push_str(&format!("{k}={v}\n"));
        }
    }
    out
}

fn update_ini_section(existing: &str, target_section: &str, updates: &[(&str, &str)]) -> String {
    let header = format!("[{target_section}]");
    let mut seen = vec![false; updates.len()];
    let mut found_section = false;
    let mut in_target = false;
    let mut out = String::new();

    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_target {
                for (idx, (k, v)) in updates.iter().enumerate() {
                    if !seen[idx] {
                        out.push_str(&format!("{k}={v}\n"));
                        seen[idx] = true;
                    }
                }
            }
            in_target = trimmed == header;
            if in_target {
                found_section = true;
            }
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_target
            && !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && let Some((k, _)) = trimmed.split_once('=')
        {
            let key = k.trim();
            if let Some(idx) = updates.iter().position(|(uk, _)| *uk == key) {
                out.push_str(&format!("{}={}\n", updates[idx].0, updates[idx].1));
                seen[idx] = true;
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }

    if in_target {
        for (idx, (k, v)) in updates.iter().enumerate() {
            if !seen[idx] {
                out.push_str(&format!("{k}={v}\n"));
            }
        }
    } else if !found_section {
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str(&header);
        out.push('\n');
        for (k, v) in updates {
            out.push_str(&format!("{k}={v}\n"));
        }
    }
    out
}

fn get_ini_value(text: &str, target_section: &str, target_key: &str) -> Option<String> {
    let header = format!("[{target_section}]");
    let mut in_target = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_target = trimmed == header;
            continue;
        }
        if in_target
            && !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && let Some((k, v)) = trimmed.split_once('=')
            && k.trim() == target_key
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_prefs() -> SharedUserPrefs {
        SharedUserPrefs {
            locale: "de_CH.UTF-8".into(),
            keyboard_layout: "de-ch".into(),
            time_zone: "Europe/Zurich".into(),
            scale_percent: 150,
        }
    }

    #[test]
    fn poly_shell_conf_round_trips_and_preserves_theme_and_wallpaper() {
        let existing = "\
# user shell config
theme=light
wallpaper=forest
volume=42
keyboard=us
timezone=UTC
scale=100
shortcut.launcher=Ctrl+Alt+K
";
        let prefs = sample_prefs();
        let synced = sync_poly_shell_conf(existing, &prefs);
        assert!(synced.contains("theme=light\n"));
        assert!(synced.contains("wallpaper=forest\n"));
        assert!(synced.contains("volume=42\n"));
        assert!(synced.contains("shortcut.launcher=Ctrl+Alt+K\n"));
        assert_eq!(SharedUserPrefs::from_poly_shell_conf(&synced), prefs);
    }

    #[test]
    fn gnome_sync_updates_shared_keys_and_preserves_theme_and_wallpaper() {
        let existing = "\
[org/gnome/desktop/background]
picture-uri='file:///home/poly/wall.jpg'

[org/gnome/desktop/interface]
color-scheme='prefer-dark'
gtk-theme='Adwaita-dark'
scaling-factor=uint32 1
";
        let prefs = sample_prefs();
        let synced = sync_gnome_dconf_keyfile(existing, &prefs);
        assert!(synced.contains("picture-uri='file:///home/poly/wall.jpg'\n"));
        assert!(synced.contains("color-scheme='prefer-dark'\n"));
        assert!(synced.contains("gtk-theme='Adwaita-dark'\n"));
        assert!(synced.contains("experimental-features=['scale-monitor-framebuffer']\n"));
        let parsed = parse_gnome_dconf_keyfile(&synced);
        assert_eq!(parsed.keyboard_layout, "de-ch");
        assert_eq!(parsed.locale, "de_CH.UTF-8");
        assert_eq!(parsed.scale_percent, 150);

        let locale = sync_locale_conf("LC_PAPER=de_CH.UTF-8\nLANG=en_US.UTF-8\n", &prefs);
        assert!(locale.contains("LC_PAPER=de_CH.UTF-8\n"));
        assert_eq!(parse_locale_conf(&locale).as_deref(), Some("de_CH.UTF-8"));
    }

    #[test]
    fn kde_sync_round_trips_and_preserves_unrelated_sections() {
        let prefs = sample_prefs();
        let kxkb = sync_kde_kxkbrc("[Layout]\nModel=pc105\nLayoutList=us\n", &prefs);
        assert!(kxkb.contains("Model=pc105\n"));
        assert_eq!(parse_kde_kxkbrc(&kxkb), Some(("ch".into(), "".into())));

        let localerc = sync_kde_localerc("[Formats]\nLC_NUMERIC=C\nLANG=en_US.UTF-8\n", &prefs);
        assert!(localerc.contains("LC_NUMERIC=C\n"));
        assert_eq!(parse_kde_localerc(&localerc).as_deref(), Some("de_CH.UTF-8"));
        assert!(localerc.contains("LANGUAGE=de_CH\n"));

        let kwinrc = sync_kde_kwinrc("[Plugins]\nblurEnabled=true\n\n[Windows]\nFocusPolicy=ClickToFocus\n", &prefs);
        assert!(kwinrc.contains("blurEnabled=true\n"));
        assert!(kwinrc.contains("FocusPolicy=ClickToFocus\n"));
        assert_eq!(parse_kde_kwinrc_scale(&kwinrc), Some(150));
    }

    #[test]
    fn build_sync_plan_targets_each_desktop_cleanly() {
        let prefs = SharedUserPrefs {
            locale: "fr_CH.UTF-8".into(),
            keyboard_layout: "fr-ch".into(),
            time_zone: "Europe/Zurich".into(),
            scale_percent: 200,
        };
        let gnome_plan = build_sync_plan("gnome", "/home/alice", &prefs, &[]);
        assert_eq!(gnome_plan.files.len(), 2);
        assert_eq!(gnome_plan.files[0].path, "/home/alice/.config/dconf/poly-shared.ini");
        assert!(gnome_plan.files[0].content.contains("[('xkb', 'ch+fr')]"));
        assert!(gnome_plan.files[0].content.contains("scaling-factor=uint32 2"));
        assert!(gnome_plan.env_overrides.contains(&("TZ".into(), "Europe/Zurich".into())));

        let kde_plan = build_sync_plan("plasma", "/home/alice", &prefs, &[]);
        assert_eq!(kde_plan.files.len(), 3);
        assert_eq!(parse_kde_kxkbrc(&kde_plan.files[0].content), Some(("ch".into(), "fr".into())));
        assert_eq!(parse_kde_kwinrc_scale(&kde_plan.files[2].content), Some(200));

        let poly_plan = build_sync_plan("poly", "/home/alice", &prefs, &[]);
        assert_eq!(poly_plan.files.len(), 1);
        assert_eq!(poly_plan.files[0].path, "/home/alice/.config/poly/shell.conf");
    }
}
