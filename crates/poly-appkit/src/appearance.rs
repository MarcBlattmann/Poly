//! `NSAppearance` model (spec sheet `objc:NSAppearance+appearanceNamed:`).

use alloc::string::String;
use alloc::vec::Vec;

pub const APPEARANCE_NAME_AQUA: &str = "NSAppearanceNameAqua";
pub const APPEARANCE_NAME_DARK_AQUA: &str = "NSAppearanceNameDarkAqua";
pub const APPEARANCE_NAME_VIBRANT_LIGHT: &str = "NSAppearanceNameVibrantLight";
pub const APPEARANCE_NAME_VIBRANT_DARK: &str = "NSAppearanceNameVibrantDark";
pub const APPEARANCE_NAME_ACCESSIBILITY_AQUA: &str = "NSAppearanceNameAccessibilityAqua";
pub const APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_AQUA: &str = "NSAppearanceNameAccessibilityHighContrastAqua";
pub const APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_DARK_AQUA: &str =
    "NSAppearanceNameAccessibilityHighContrastDarkAqua";

/// Unique identifier for an appearance instance. Known appearances share a
/// fixed singleton id; unknown names get a fresh unique id on every lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AppearanceId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appearance {
    pub id: AppearanceId,
    pub name: String,
    pub is_known: bool,
}

impl Appearance {
    /// True if this appearance is a dark variant.
    pub fn is_dark(&self) -> bool {
        matches!(
            self.name.as_str(),
            APPEARANCE_NAME_DARK_AQUA
                | APPEARANCE_NAME_VIBRANT_DARK
                | APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_DARK_AQUA
        )
    }

    /// `-[NSAppearance bestMatchFromAppearancesWithNames:]`.
    ///
    /// Matches dark against dark names and light against light names; returns
    /// `None` if no candidate matches (e.g. light among `[darkAqua]`).
    pub fn best_match<'a>(&self, names: &[&'a str]) -> Option<&'a str> {
        if let Some(exact) = names.iter().copied().find(|n| *n == self.name.as_str()) {
            return Some(exact);
        }
        if !self.is_known {
            return None;
        }
        if self.is_dark() {
            names.iter().copied().find(|n| {
                matches!(
                    *n,
                    APPEARANCE_NAME_DARK_AQUA
                        | APPEARANCE_NAME_VIBRANT_DARK
                        | APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_DARK_AQUA
                )
            })
        } else {
            names.iter().copied().find(|n| {
                matches!(
                    *n,
                    APPEARANCE_NAME_AQUA
                        | APPEARANCE_NAME_VIBRANT_LIGHT
                        | APPEARANCE_NAME_ACCESSIBILITY_AQUA
                        | APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_AQUA
                )
            })
        }
    }
}

/// Manages singleton appearances, unknown instances, the system default, and
/// the nested `performAsCurrentDrawingAppearance:` stack.
#[derive(Debug)]
pub struct AppearanceStore {
    system_default: AppearanceId,
    next_unknown_id: u64,
    drawing_stack: Vec<AppearanceId>,
    entries: Vec<Appearance>,
}

impl Default for AppearanceStore {
    fn default() -> Self {
        Self::new()
    }
}

impl AppearanceStore {
    pub const AQUA_ID: AppearanceId = AppearanceId(1);
    pub const DARK_AQUA_ID: AppearanceId = AppearanceId(2);
    pub const VIBRANT_LIGHT_ID: AppearanceId = AppearanceId(3);
    pub const VIBRANT_DARK_ID: AppearanceId = AppearanceId(4);
    pub const ACCESSIBILITY_AQUA_ID: AppearanceId = AppearanceId(5);
    pub const HIGH_CONTRAST_AQUA_ID: AppearanceId = AppearanceId(6);
    pub const HIGH_CONTRAST_DARK_AQUA_ID: AppearanceId = AppearanceId(7);

    pub fn new() -> Self {
        let entries = alloc::vec![
            Appearance { id: Self::AQUA_ID, name: String::from(APPEARANCE_NAME_AQUA), is_known: true },
            Appearance { id: Self::DARK_AQUA_ID, name: String::from(APPEARANCE_NAME_DARK_AQUA), is_known: true },
            Appearance {
                id: Self::VIBRANT_LIGHT_ID,
                name: String::from(APPEARANCE_NAME_VIBRANT_LIGHT),
                is_known: true
            },
            Appearance { id: Self::VIBRANT_DARK_ID, name: String::from(APPEARANCE_NAME_VIBRANT_DARK), is_known: true },
            Appearance {
                id: Self::ACCESSIBILITY_AQUA_ID,
                name: String::from(APPEARANCE_NAME_ACCESSIBILITY_AQUA),
                is_known: true
            },
            Appearance {
                id: Self::HIGH_CONTRAST_AQUA_ID,
                name: String::from(APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_AQUA),
                is_known: true,
            },
            Appearance {
                id: Self::HIGH_CONTRAST_DARK_AQUA_ID,
                name: String::from(APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_DARK_AQUA),
                is_known: true,
            },
        ];
        Self { system_default: Self::DARK_AQUA_ID, next_unknown_id: 100, drawing_stack: Vec::new(), entries }
    }

    /// `+[NSAppearance appearanceNamed:]`.
    /// Known names return the same singleton `AppearanceId` every time.
    /// Unknown names allocate a new instance with the given text every time.
    pub fn appearance_named(&mut self, name: &str) -> AppearanceId {
        if let Some(existing) = self.entries.iter().find(|a| a.is_known && a.name == name) {
            return existing.id;
        }
        let id = AppearanceId(self.next_unknown_id);
        self.next_unknown_id += 1;
        self.entries.push(Appearance { id, name: String::from(name), is_known: false });
        id
    }

    pub fn get(&self, id: AppearanceId) -> Option<&Appearance> {
        self.entries.iter().find(|a| a.id == id)
    }

    pub fn system_appearance(&self) -> AppearanceId {
        self.system_default
    }

    pub fn set_system_appearance(&mut self, id: AppearanceId) {
        self.system_default = id;
    }

    /// Current drawing appearance (`currentDrawingAppearance`), falling back
    /// to the system appearance when no `performAsCurrentDrawingAppearance:`
    /// scope is active.
    pub fn current_drawing_appearance(&self) -> AppearanceId {
        self.drawing_stack.last().copied().unwrap_or(self.system_default)
    }

    /// Runs `f` with `currentDrawingAppearance` set to `id`, restoring the
    /// previous one on return (supports nesting).
    pub fn perform_as_current_drawing_appearance<R>(&mut self, id: AppearanceId, f: impl FnOnce(&mut Self) -> R) -> R {
        self.drawing_stack.push(id);
        let result = f(self);
        self.drawing_stack.pop();
        result
    }

    /// Effective appearance inheritance: view -> window -> application -> system.
    pub fn resolve_effective(
        &self,
        view_override: Option<AppearanceId>,
        window_override: Option<AppearanceId>,
        app_override: Option<AppearanceId>,
    ) -> AppearanceId {
        view_override.or(window_override).or(app_override).unwrap_or(self.system_default)
    }
}
