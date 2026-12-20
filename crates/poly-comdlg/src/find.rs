//! Rules and templates for `FindTextW` / `ReplaceTextW` (`commdlg.h`, `cderr.h`, `dlgs.h`;
//! Learn, "FINDREPLACEW structure", "FindTextW function", "ReplaceTextW function").

use crate::cderr;
use crate::template::{Class, Dialog, Item, style::*};
use alloc::vec;
use alloc::vec::Vec;

/// `sizeof(FINDREPLACEW)` / `sizeof(FINDREPLACEA)` on x64 (`commdlg.h`).
pub const FINDREPLACE_SIZE: u32 = 80;

/// The registered window message name (`commdlg.h`: `FINDMSGSTRING`).
pub const FINDMSGSTRING: &str = "commdlg_FindReplace";

/// `FR_*` flags (`commdlg.h`).
pub mod fr {
    pub const DOWN: u32 = 0x0000_0001;
    pub const WHOLEWORD: u32 = 0x0000_0002;
    pub const MATCHCASE: u32 = 0x0000_0004;
    pub const FINDNEXT: u32 = 0x0000_0008;
    pub const REPLACE: u32 = 0x0000_0010;
    pub const REPLACEALL: u32 = 0x0000_0020;
    pub const DIALOGTERM: u32 = 0x0000_0040;
    pub const SHOWHELP: u32 = 0x0000_0080;
    pub const ENABLEHOOK: u32 = 0x0000_0100;
    pub const ENABLETEMPLATE: u32 = 0x0000_0200;
    pub const NOUPDOWN: u32 = 0x0000_0400;
    pub const NOMATCHCASE: u32 = 0x0000_0800;
    pub const NOWHOLEWORD: u32 = 0x0000_1000;
    pub const ENABLETEMPLATEHANDLE: u32 = 0x0000_2000;
    pub const HIDEUPDOWN: u32 = 0x0000_4000;
    pub const HIDEMATCHCASE: u32 = 0x0000_8000;
    pub const HIDEWHOLEWORD: u32 = 0x0001_0000;
    pub const RAW: u32 = 0x0002_0000;
    pub const SHOWWRAPAROUND: u32 = 0x0004_0000;
    pub const NOWRAPAROUND: u32 = 0x0008_0000;
    pub const WRAPAROUND: u32 = 0x0010_0000;
}

/// Control IDs (`dlgs.h`).
pub mod id {
    pub const IDOK: u16 = 1;
    pub const IDCANCEL: u16 = 2;
    pub const PSH_REPLACE: u16 = 1024;
    pub const PSH_REPLACEALL: u16 = 1025;
    pub const PSH_HELP: u16 = 1038;
    pub const CHX_WHOLEWORD: u16 = 1040;
    pub const CHX_MATCHCASE: u16 = 1041;
    pub const RAD_UP: u16 = 1056;
    pub const RAD_DOWN: u16 = 1057;
    pub const GRP_DIRECTION: u16 = 1072;
    pub const STC_FIND: u16 = 1088;
    pub const STC_REPLACE: u16 = 1089;
    pub const EDT_FIND: u16 = 1152;
    pub const EDT_REPLACE: u16 = 1153;
}

/// Facts extracted from a `FINDREPLACEW` / `FINDREPLACEA` struct before creating the dialog.
#[derive(Clone, Copy, Debug, Default)]
pub struct FindFacts {
    pub struct_size: u32,
    pub flags: u32,
    pub has_owner: bool,
    pub has_find_what: bool,
    pub find_what_len: u16,
    pub has_replace_with: bool,
    pub replace_with_len: u16,
    pub has_hook: bool,
    pub has_template_name: bool,
    pub has_instance: bool,
}

/// Validate a `FINDREPLACEW` / `FINDREPLACEA` structure for `FindText` (`replace = false`)
/// or `ReplaceText` (`replace = true`).
pub fn validate(f: &FindFacts, replace: bool) -> Result<(), u32> {
    if f.struct_size != FINDREPLACE_SIZE {
        return Err(cderr::STRUCTSIZE);
    }
    if !f.has_owner {
        return Err(cderr::DIALOGFAILURE);
    }
    if f.flags & fr::ENABLEHOOK != 0 && !f.has_hook {
        return Err(cderr::NOHOOK);
    }
    if f.flags & fr::ENABLETEMPLATE != 0 && !f.has_template_name {
        return Err(cderr::FINDRESFAILURE);
    }
    if f.flags & fr::ENABLETEMPLATEHANDLE != 0 && !f.has_instance {
        return Err(cderr::LOCKRESFAILURE);
    }
    if !f.has_find_what || f.find_what_len == 0 {
        return Err(cderr::FRERR_BUFFERLENGTHZERO);
    }
    if replace && (!f.has_replace_with || f.replace_with_len == 0) {
        return Err(cderr::FRERR_BUFFERLENGTHZERO);
    }
    Ok(())
}

/// Build the in-memory `DLGTEMPLATE` for `FindTextW` (`replace = false`) or `ReplaceTextW` (`replace = true`).
pub fn build_template(flags: u32, replace: bool) -> Vec<u8> {
    let mut items = vec![
        Item {
            class: Class::Static,
            text: "Fi&nd what:",
            id: id::STC_FIND,
            style: WS_CHILD | WS_VISIBLE | SS_LEFT,
            ex_style: 0,
            x: 6,
            y: 10,
            cx: 48,
            cy: 9,
        },
        Item {
            class: Class::Edit,
            text: "",
            id: id::EDT_FIND,
            style: WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL,
            ex_style: 0,
            x: 56,
            y: 8,
            cx: 120,
            cy: 12,
        },
    ];

    let y_opts = if replace {
        items.push(Item {
            class: Class::Static,
            text: "Re&place with:",
            id: id::STC_REPLACE,
            style: WS_CHILD | WS_VISIBLE | SS_LEFT,
            ex_style: 0,
            x: 6,
            y: 28,
            cx: 48,
            cy: 9,
        });
        items.push(Item {
            class: Class::Edit,
            text: "",
            id: id::EDT_REPLACE,
            style: WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL,
            ex_style: 0,
            x: 56,
            y: 26,
            cx: 120,
            cy: 12,
        });
        46
    } else {
        28
    };

    if flags & fr::HIDEWHOLEWORD == 0 {
        let disabled = if flags & fr::NOWHOLEWORD != 0 { WS_DISABLED } else { 0 };
        items.push(Item {
            class: Class::Button,
            text: "Match &whole word only",
            id: id::CHX_WHOLEWORD,
            style: WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX | disabled,
            ex_style: 0,
            x: 6,
            y: y_opts,
            cx: 100,
            cy: 10,
        });
    }

    if flags & fr::HIDEMATCHCASE == 0 {
        let disabled = if flags & fr::NOMATCHCASE != 0 { WS_DISABLED } else { 0 };
        items.push(Item {
            class: Class::Button,
            text: "Match &case",
            id: id::CHX_MATCHCASE,
            style: WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX | disabled,
            ex_style: 0,
            x: 6,
            y: y_opts + 14,
            cx: 100,
            cy: 10,
        });
    }

    if !replace && flags & fr::HIDEUPDOWN == 0 {
        let disabled = if flags & fr::NOUPDOWN != 0 { WS_DISABLED } else { 0 };
        items.push(Item {
            class: Class::Button,
            text: "Direction",
            id: id::GRP_DIRECTION,
            style: WS_CHILD | WS_VISIBLE | BS_GROUPBOX | disabled,
            ex_style: 0,
            x: 112,
            y: y_opts - 4,
            cx: 64,
            cy: 30,
        });
        items.push(Item {
            class: Class::Button,
            text: "&Up",
            id: id::RAD_UP,
            style: WS_CHILD | WS_VISIBLE | WS_GROUP | WS_TABSTOP | BS_AUTORADIOBUTTON | disabled,
            ex_style: 0,
            x: 118,
            y: y_opts + 6,
            cx: 26,
            cy: 10,
        });
        items.push(Item {
            class: Class::Button,
            text: "&Down",
            id: id::RAD_DOWN,
            style: WS_CHILD | WS_VISIBLE | BS_AUTORADIOBUTTON | disabled,
            ex_style: 0,
            x: 146,
            y: y_opts + 6,
            cx: 28,
            cy: 10,
        });
    }

    items.push(Item {
        class: Class::Button,
        text: "&Find Next",
        id: id::IDOK,
        style: WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON,
        ex_style: 0,
        x: 184,
        y: 6,
        cx: 56,
        cy: 14,
    });

    let mut y_btn = 24;
    if replace {
        items.push(Item {
            class: Class::Button,
            text: "&Replace",
            id: id::PSH_REPLACE,
            style: WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
            ex_style: 0,
            x: 184,
            y: y_btn,
            cx: 56,
            cy: 14,
        });
        y_btn += 18;
        items.push(Item {
            class: Class::Button,
            text: "Replace &All",
            id: id::PSH_REPLACEALL,
            style: WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
            ex_style: 0,
            x: 184,
            y: y_btn,
            cx: 56,
            cy: 14,
        });
        y_btn += 18;
    }

    items.push(Item {
        class: Class::Button,
        text: "Cancel",
        id: id::IDCANCEL,
        style: WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
        ex_style: 0,
        x: 184,
        y: y_btn,
        cx: 56,
        cy: 14,
    });

    if flags & fr::SHOWHELP != 0 {
        items.push(Item {
            class: Class::Button,
            text: "&Help",
            id: id::PSH_HELP,
            style: WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
            ex_style: 0,
            x: 184,
            y: y_btn + 18,
            cx: 56,
            cy: 14,
        });
    }

    let cy = if replace { 92 } else { 66 };
    Dialog {
        style: WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME | DS_3DLOOK,
        ex_style: 0,
        x: 0,
        y: 0,
        cx: 248,
        cy,
        title: if replace { "Replace" } else { "Find" },
        font: Some((8, "MS Shell Dlg")),
        items,
    }
    .build()
}

/// Update `Flags` for a command button click (`FR_FINDNEXT`, `FR_REPLACE`, `FR_REPLACEALL`,
/// `FR_DIALOGTERM`), preserving option flags and clearing transient action flags.
pub fn flags_for_action(current: u32, action: u32) -> u32 {
    const ACTION_MASK: u32 = fr::FINDNEXT | fr::REPLACE | fr::REPLACEALL | fr::DIALOGTERM;
    (current & !ACTION_MASK) | (action & ACTION_MASK)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> FindFacts {
        FindFacts {
            struct_size: FINDREPLACE_SIZE,
            flags: fr::DOWN,
            has_owner: true,
            has_find_what: true,
            find_what_len: 64,
            has_replace_with: true,
            replace_with_len: 64,
            has_hook: false,
            has_template_name: false,
            has_instance: false,
        }
    }

    #[test]
    fn validation_codes() {
        assert_eq!(validate(&valid(), false), Ok(()));
        assert_eq!(validate(&valid(), true), Ok(()));

        let mut f = valid();
        f.struct_size = 40;
        assert_eq!(validate(&f, false), Err(cderr::STRUCTSIZE));

        let mut f = valid();
        f.has_owner = false;
        assert_eq!(validate(&f, false), Err(cderr::DIALOGFAILURE));

        let mut f = valid();
        f.flags |= fr::ENABLEHOOK;
        assert_eq!(validate(&f, false), Err(cderr::NOHOOK));
        f.has_hook = true;
        assert_eq!(validate(&f, false), Ok(()));

        let mut f = valid();
        f.flags |= fr::ENABLETEMPLATE;
        assert_eq!(validate(&f, false), Err(cderr::FINDRESFAILURE));
        f.has_template_name = true;
        assert_eq!(validate(&f, false), Ok(()));

        let mut f = valid();
        f.flags |= fr::ENABLETEMPLATEHANDLE;
        assert_eq!(validate(&f, false), Err(cderr::LOCKRESFAILURE));
        f.has_instance = true;
        assert_eq!(validate(&f, false), Ok(()));

        let mut f = valid();
        f.find_what_len = 0;
        assert_eq!(validate(&f, false), Err(cderr::FRERR_BUFFERLENGTHZERO));

        let mut f = valid();
        f.has_find_what = false;
        assert_eq!(validate(&f, false), Err(cderr::FRERR_BUFFERLENGTHZERO));

        let mut f = valid();
        f.replace_with_len = 0;
        assert_eq!(validate(&f, false), Ok(()));
        assert_eq!(validate(&f, true), Err(cderr::FRERR_BUFFERLENGTHZERO));
    }

    #[test]
    fn template_builds_for_find_and_replace() {
        let find_t = build_template(fr::DOWN, false);
        assert!(find_t.len() > 22);
        assert_eq!(find_t.len() % 2, 0);

        let replace_t = build_template(fr::DOWN | fr::SHOWHELP, true);
        assert!(replace_t.len() > find_t.len());
        assert_eq!(replace_t.len() % 2, 0);

        let hidden_t = build_template(fr::HIDEUPDOWN | fr::HIDEMATCHCASE | fr::HIDEWHOLEWORD, false);
        assert!(hidden_t.len() < find_t.len());
    }

    #[test]
    fn action_flag_updates() {
        let f = fr::DOWN | fr::MATCHCASE | fr::FINDNEXT;
        assert_eq!(flags_for_action(f, fr::REPLACE), fr::DOWN | fr::MATCHCASE | fr::REPLACE);
        assert_eq!(flags_for_action(f, fr::REPLACEALL), fr::DOWN | fr::MATCHCASE | fr::REPLACEALL);
        assert_eq!(flags_for_action(f, fr::DIALOGTERM), fr::DOWN | fr::MATCHCASE | fr::DIALOGTERM);
    }
}
