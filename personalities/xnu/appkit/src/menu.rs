//! `NSMenu` and `NSMenuItem` runtime implementations for AppKit.

use crate::{Entry, List, NSMENUITEM_CLASS, Shared, alloc_obj, objc_msgSend, sel_registerName};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};

unsafe extern "C" {
    fn objc_retain(obj: u64) -> u64;
    fn objc_release(obj: u64);
    fn CFArrayCreate(
        allocator: *const c_void,
        values: *const *const c_void,
        num_values: isize,
        callbacks: *const c_void,
    ) -> *const c_void;
    static kCFTypeArrayCallBacks: c_void;
    fn CFEqual(a: *const c_void, b: *const c_void) -> u8;
}

#[derive(Default)]
struct MenuData {
    title: u64,
    delegate: u64,
    supermenu: u64,
    items: Vec<u64>,
    autoenables: bool,
    shows_state_col: bool,
    allows_plugins: bool,
    min_width: f64,
    font: u64,
}

#[derive(Default)]
struct MenuItemData {
    title: u64,
    attr_title: u64,
    action: u64,
    target: u64,
    key_equiv: u64,
    key_mod_mask: u64,
    tag: i64,
    state: i64,
    indent: i64,
    submenu: u64,
    menu: u64,
    image: u64,
    rep_obj: u64,
    tooltip: u64,
    view: u64,
    enabled: bool,
    hidden: bool,
    alternate: bool,
    separator: bool,
    auto_loc: bool,
    auto_mirror: bool,
}

#[derive(Default)]
struct MenuStore {
    menus: BTreeMap<u64, MenuData>,
    items: BTreeMap<u64, MenuItemData>,
}

struct MenuCell {
    locked: AtomicBool,
    val: UnsafeCell<Option<MenuStore>>,
}
// SAFETY: guarded by `locked`.
unsafe impl Sync for MenuCell {}

static STORE: MenuCell = MenuCell { locked: AtomicBool::new(false), val: UnsafeCell::new(None) };

fn with_store<R>(f: impl FnOnce(&mut MenuStore) -> R) -> R {
    while STORE.locked.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: `STORE.locked` guarantees exclusive access.
    let s = unsafe { (&mut *STORE.val.get()).get_or_insert_with(MenuStore::default) };
    let r = f(s);
    STORE.locked.store(false, Ordering::Release);
    r
}

fn retain(obj: u64) -> u64 {
    if obj != 0 {
        // SAFETY: valid ObjC object.
        unsafe { objc_retain(obj) }
    } else {
        0
    }
}

fn release(obj: u64) {
    if obj != 0 {
        // SAFETY: valid ObjC object.
        unsafe { objc_release(obj) }
    }
}

fn cf_eq(a: u64, b: u64) -> bool {
    if a == b {
        return true;
    }
    if a == 0 || b == 0 {
        return false;
    }
    // SAFETY: valid CF/NS strings.
    unsafe { CFEqual(a as *const c_void, b as *const c_void) != 0 }
}

pub(crate) fn make_array(objs: &[u64]) -> u64 {
    let ptrs: Vec<*const c_void> = objs.iter().map(|&p| p as *const c_void).collect();
    // SAFETY: `CFArrayCreate` retains elements via `kCFTypeArrayCallBacks`.
    let arr = unsafe {
        CFArrayCreate(
            core::ptr::null(),
            if ptrs.is_empty() { core::ptr::null() } else { ptrs.as_ptr() },
            ptrs.len() as isize,
            &raw const kCFTypeArrayCallBacks,
        )
    } as u64;
    // Autorelease so caller gets standard ObjC non-owning convention.
    if arr != 0 {
        // SAFETY: `arr` is a valid toll-free-bridged `NSArray`.
        unsafe { objc_msgSend(arr, sel_registerName(c"autorelease".as_ptr().cast())) }
    } else {
        0
    }
}

// ---- NSMenu methods --------------------------------------------------------

extern "C" fn menu_init(this: u64, _cmd: u64) -> u64 {
    menu_init_with_title(this, _cmd, 0)
}

extern "C" fn menu_init_with_title(this: u64, _cmd: u64, title: u64) -> u64 {
    let t = retain(title);
    with_store(|s| {
        s.menus.insert(
            this,
            MenuData {
                title: t,
                autoenables: true,
                shows_state_col: true,
                allows_plugins: true,
                ..MenuData::default()
            },
        );
    });
    this
}

extern "C" fn menu_title(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.menus.get(&this).map_or(0, |m| m.title))
}

extern "C" fn menu_set_title(this: u64, _cmd: u64, title: u64) {
    let new_t = retain(title);
    let old = with_store(|s| {
        let m = s.menus.entry(this).or_default();
        core::mem::replace(&mut m.title, new_t)
    });
    release(old);
}

extern "C" fn menu_delegate(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.menus.get(&this).map_or(0, |m| m.delegate))
}

extern "C" fn menu_set_delegate(this: u64, _cmd: u64, del: u64) {
    with_store(|s| s.menus.entry(this).or_default().delegate = del);
}

extern "C" fn menu_autoenables(this: u64, _cmd: u64) -> i8 {
    with_store(|s| i8::from(s.menus.get(&this).is_none_or(|m| m.autoenables)))
}

extern "C" fn menu_set_autoenables(this: u64, _cmd: u64, v: i8) {
    with_store(|s| s.menus.entry(this).or_default().autoenables = v != 0);
}

extern "C" fn menu_add_item(this: u64, _cmd: u64, item: u64) {
    if item == 0 {
        return;
    }
    let r = retain(item);
    with_store(|s| {
        s.menus.entry(this).or_default().items.push(r);
        s.items.entry(item).or_default().menu = this;
    });
}

extern "C" fn menu_insert_item(this: u64, _cmd: u64, item: u64, idx: isize) {
    if item == 0 {
        return;
    }
    let r = retain(item);
    with_store(|s| {
        let items = &mut s.menus.entry(this).or_default().items;
        let pos = (idx.max(0) as usize).min(items.len());
        items.insert(pos, r);
        s.items.entry(item).or_default().menu = this;
    });
}

extern "C" fn menu_add_item_with(this: u64, _cmd: u64, title: u64, action: u64, key: u64) -> u64 {
    let item = alloc_obj(&NSMENUITEM_CLASS.0);
    item_init_with(item, 0, title, action, key);
    menu_add_item(this, 0, item);
    release(item);
    item
}

extern "C" fn menu_insert_item_with(this: u64, _cmd: u64, title: u64, action: u64, key: u64, idx: isize) -> u64 {
    let item = alloc_obj(&NSMENUITEM_CLASS.0);
    item_init_with(item, 0, title, action, key);
    menu_insert_item(this, 0, item, idx);
    release(item);
    item
}

extern "C" fn menu_remove_item(this: u64, _cmd: u64, item: u64) {
    let removed = with_store(|s| {
        if let Some(m) = s.menus.get_mut(&this)
            && let Some(pos) = m.items.iter().position(|&x| x == item)
        {
            let x = m.items.remove(pos);
            if let Some(it) = s.items.get_mut(&x) {
                it.menu = 0;
            }
            return Some(x);
        }
        None
    });
    if let Some(x) = removed {
        release(x);
    }
}

extern "C" fn menu_remove_item_at(this: u64, _cmd: u64, idx: isize) {
    let removed = with_store(|s| {
        if let Some(m) = s.menus.get_mut(&this)
            && idx >= 0
            && (idx as usize) < m.items.len()
        {
            let x = m.items.remove(idx as usize);
            if let Some(it) = s.items.get_mut(&x) {
                it.menu = 0;
            }
            return Some(x);
        }
        None
    });
    if let Some(x) = removed {
        release(x);
    }
}

extern "C" fn menu_remove_all(this: u64, _cmd: u64) {
    let old: Vec<u64> = with_store(|s| {
        if let Some(m) = s.menus.get_mut(&this) {
            let drained: Vec<u64> = m.items.drain(..).collect();
            for &x in &drained {
                if let Some(it) = s.items.get_mut(&x) {
                    it.menu = 0;
                }
            }
            drained
        } else {
            Vec::new()
        }
    });
    for x in old {
        release(x);
    }
}

extern "C" fn menu_number_of_items(this: u64, _cmd: u64) -> isize {
    with_store(|s| s.menus.get(&this).map_or(0, |m| m.items.len() as isize))
}

extern "C" fn menu_item_array(this: u64, _cmd: u64) -> u64 {
    let items = with_store(|s| s.menus.get(&this).map_or_else(Vec::new, |m| m.items.clone()));
    make_array(&items)
}

extern "C" fn menu_item_at(this: u64, _cmd: u64, idx: isize) -> u64 {
    with_store(|s| {
        if idx < 0 {
            return 0;
        }
        s.menus.get(&this).and_then(|m| m.items.get(idx as usize).copied()).unwrap_or(0)
    })
}

extern "C" fn menu_item_with_tag(this: u64, _cmd: u64, tag: i64) -> u64 {
    with_store(|s| {
        let Some(m) = s.menus.get(&this) else { return 0 };
        m.items.iter().copied().find(|id| s.items.get(id).is_some_and(|it| it.tag == tag)).unwrap_or(0)
    })
}

extern "C" fn menu_item_with_title(this: u64, _cmd: u64, title: u64) -> u64 {
    let pairs: Vec<(u64, u64)> = with_store(|s| {
        let Some(m) = s.menus.get(&this) else { return Vec::new() };
        m.items.iter().map(|&id| (id, s.items.get(&id).map_or(0, |it| it.title))).collect()
    });
    pairs.into_iter().find(|&(_, t)| cf_eq(t, title)).map_or(0, |(id, _)| id)
}

extern "C" fn menu_index_of_item(this: u64, _cmd: u64, item: u64) -> isize {
    with_store(|s| s.menus.get(&this).and_then(|m| m.items.iter().position(|&x| x == item)).map_or(-1, |i| i as isize))
}

extern "C" fn menu_index_of_tag(this: u64, _cmd: u64, tag: i64) -> isize {
    with_store(|s| {
        let Some(m) = s.menus.get(&this) else { return -1 };
        m.items.iter().position(|id| s.items.get(id).is_some_and(|it| it.tag == tag)).map_or(-1, |i| i as isize)
    })
}

extern "C" fn menu_index_of_submenu(this: u64, _cmd: u64, sub: u64) -> isize {
    with_store(|s| {
        let Some(m) = s.menus.get(&this) else { return -1 };
        m.items.iter().position(|id| s.items.get(id).is_some_and(|it| it.submenu == sub)).map_or(-1, |i| i as isize)
    })
}

extern "C" fn menu_index_of_title(this: u64, _cmd: u64, title: u64) -> isize {
    let titles: Vec<u64> = with_store(|s| {
        let Some(m) = s.menus.get(&this) else { return Vec::new() };
        m.items.iter().map(|id| s.items.get(id).map_or(0, |it| it.title)).collect()
    });
    titles.iter().position(|&t| cf_eq(t, title)).map_or(-1, |i| i as isize)
}

extern "C" fn menu_index_of_target_action(this: u64, _cmd: u64, target: u64, action: u64) -> isize {
    with_store(|s| {
        let Some(m) = s.menus.get(&this) else { return -1 };
        m.items
            .iter()
            .position(|id| s.items.get(id).is_some_and(|it| it.target == target && it.action == action))
            .map_or(-1, |i| i as isize)
    })
}

extern "C" fn menu_supermenu(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.menus.get(&this).map_or(0, |m| m.supermenu))
}

extern "C" fn menu_set_submenu_for_item(this: u64, _cmd: u64, sub: u64, item: u64) {
    let _ = this;
    item_set_submenu(item, 0, sub);
}

extern "C" fn menu_allows_plugins(this: u64, _cmd: u64) -> i8 {
    with_store(|s| i8::from(s.menus.get(&this).is_none_or(|m| m.allows_plugins)))
}

extern "C" fn menu_set_allows_plugins(this: u64, _cmd: u64, v: i8) {
    with_store(|s| s.menus.entry(this).or_default().allows_plugins = v != 0);
}

extern "C" fn menu_shows_state_col(this: u64, _cmd: u64) -> i8 {
    with_store(|s| i8::from(s.menus.get(&this).is_none_or(|m| m.shows_state_col)))
}

extern "C" fn menu_set_shows_state_col(this: u64, _cmd: u64, v: i8) {
    with_store(|s| s.menus.entry(this).or_default().shows_state_col = v != 0);
}

extern "C" fn menu_min_width(this: u64, _cmd: u64) -> f64 {
    with_store(|s| s.menus.get(&this).map_or(0.0, |m| m.min_width))
}

extern "C" fn menu_set_min_width(this: u64, _cmd: u64, w: f64) {
    with_store(|s| s.menus.entry(this).or_default().min_width = w);
}

extern "C" fn menu_font(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.menus.get(&this).map_or(0, |m| m.font))
}

extern "C" fn menu_set_font(this: u64, _cmd: u64, font: u64) {
    let new_f = retain(font);
    let old = with_store(|s| core::mem::replace(&mut s.menus.entry(this).or_default().font, new_f));
    release(old);
}

extern "C" fn menu_noop(_this: u64, _cmd: u64) {}
extern "C" fn menu_noop1(_this: u64, _cmd: u64, _a: u64) {}
extern "C" fn menu_cls_bar_visible(_cls: u64, _cmd: u64) -> i8 {
    1
}
extern "C" fn menu_cls_bar_height(_this: u64, _cmd: u64) -> f64 {
    24.0
}

// ---- NSMenuItem methods ----------------------------------------------------

extern "C" fn item_cls_separator(_cls: u64, _cmd: u64) -> u64 {
    let obj = alloc_obj(&NSMENUITEM_CLASS.0);
    with_store(|s| {
        s.items.insert(obj, MenuItemData { separator: true, enabled: false, ..MenuItemData::default() });
    });
    // SAFETY: autorelease freshly allocated separator item.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}

extern "C" fn item_cls_section_header(_cls: u64, _cmd: u64, title: u64) -> u64 {
    let obj = alloc_obj(&NSMENUITEM_CLASS.0);
    let t = retain(title);
    with_store(|s| {
        s.items.insert(obj, MenuItemData { title: t, enabled: false, ..MenuItemData::default() });
    });
    // SAFETY: autorelease freshly allocated section header item.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}

extern "C" fn item_cls_uses_user_keq(_cls: u64, _cmd: u64) -> i8 {
    1
}

extern "C" fn item_is_section_header(_this: u64, _cmd: u64) -> i8 {
    0
}

extern "C" fn item_ret_zero(_this: u64, _cmd: u64) -> u64 {
    0
}

extern "C" fn item_init(this: u64, _cmd: u64) -> u64 {
    item_init_with(this, _cmd, 0, 0, 0)
}

extern "C" fn item_init_with(this: u64, _cmd: u64, title: u64, action: u64, key: u64) -> u64 {
    let t = retain(title);
    let k = retain(key);
    with_store(|s| {
        s.items.insert(
            this,
            MenuItemData {
                title: t,
                action,
                key_equiv: k,
                key_mod_mask: 1 << 20, // NSEventModifierFlagCommand
                enabled: true,
                auto_loc: true,
                auto_mirror: true,
                ..MenuItemData::default()
            },
        );
    });
    this
}

extern "C" fn item_title(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.title))
}

extern "C" fn item_set_title(this: u64, _cmd: u64, v: u64) {
    let n = retain(v);
    let old = with_store(|s| core::mem::replace(&mut s.items.entry(this).or_default().title, n));
    release(old);
}

extern "C" fn item_attr_title(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.attr_title))
}

extern "C" fn item_set_attr_title(this: u64, _cmd: u64, v: u64) {
    let n = retain(v);
    let old = with_store(|s| core::mem::replace(&mut s.items.entry(this).or_default().attr_title, n));
    release(old);
}

extern "C" fn item_action(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.action))
}

extern "C" fn item_set_action(this: u64, _cmd: u64, v: u64) {
    with_store(|s| s.items.entry(this).or_default().action = v);
}

extern "C" fn item_target(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.target))
}

extern "C" fn item_set_target(this: u64, _cmd: u64, v: u64) {
    with_store(|s| s.items.entry(this).or_default().target = v);
}

extern "C" fn item_key_equiv(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.key_equiv))
}

extern "C" fn item_set_key_equiv(this: u64, _cmd: u64, v: u64) {
    let n = retain(v);
    let old = with_store(|s| core::mem::replace(&mut s.items.entry(this).or_default().key_equiv, n));
    release(old);
}

extern "C" fn item_key_mod_mask(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.key_mod_mask))
}

extern "C" fn item_set_key_mod_mask(this: u64, _cmd: u64, v: u64) {
    with_store(|s| s.items.entry(this).or_default().key_mod_mask = v);
}

extern "C" fn item_tag(this: u64, _cmd: u64) -> i64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.tag))
}

extern "C" fn item_set_tag(this: u64, _cmd: u64, v: i64) {
    with_store(|s| s.items.entry(this).or_default().tag = v);
}

extern "C" fn item_state(this: u64, _cmd: u64) -> i64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.state))
}

extern "C" fn item_set_state(this: u64, _cmd: u64, v: i64) {
    with_store(|s| s.items.entry(this).or_default().state = v);
}

extern "C" fn item_indent(this: u64, _cmd: u64) -> i64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.indent))
}

extern "C" fn item_set_indent(this: u64, _cmd: u64, v: i64) {
    with_store(|s| s.items.entry(this).or_default().indent = v);
}

extern "C" fn item_submenu(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.submenu))
}

extern "C" fn item_set_submenu(this: u64, _cmd: u64, sub: u64) {
    let n = retain(sub);
    let old = with_store(|s| {
        let parent_menu = s.items.get(&this).map_or(0, |i| i.menu);
        let old = core::mem::replace(&mut s.items.entry(this).or_default().submenu, n);
        if n != 0 {
            s.menus.entry(n).or_default().supermenu = parent_menu;
        }
        old
    });
    release(old);
}

extern "C" fn item_has_submenu(this: u64, _cmd: u64) -> i8 {
    with_store(|s| i8::from(s.items.get(&this).is_some_and(|i| i.submenu != 0)))
}

extern "C" fn item_menu(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.menu))
}

extern "C" fn item_enabled(this: u64, _cmd: u64) -> i8 {
    with_store(|s| i8::from(s.items.get(&this).is_none_or(|i| i.enabled)))
}

extern "C" fn item_set_enabled(this: u64, _cmd: u64, v: i8) {
    with_store(|s| s.items.entry(this).or_default().enabled = v != 0);
}

extern "C" fn item_hidden(this: u64, _cmd: u64) -> i8 {
    with_store(|s| i8::from(s.items.get(&this).is_some_and(|i| i.hidden)))
}

extern "C" fn item_set_hidden(this: u64, _cmd: u64, v: i8) {
    with_store(|s| s.items.entry(this).or_default().hidden = v != 0);
}

extern "C" fn item_alternate(this: u64, _cmd: u64) -> i8 {
    with_store(|s| i8::from(s.items.get(&this).is_some_and(|i| i.alternate)))
}

extern "C" fn item_set_alternate(this: u64, _cmd: u64, v: i8) {
    with_store(|s| s.items.entry(this).or_default().alternate = v != 0);
}

extern "C" fn item_is_separator(this: u64, _cmd: u64) -> i8 {
    with_store(|s| i8::from(s.items.get(&this).is_some_and(|i| i.separator)))
}

extern "C" fn item_image(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.image))
}

extern "C" fn item_set_image(this: u64, _cmd: u64, v: u64) {
    let n = retain(v);
    let old = with_store(|s| core::mem::replace(&mut s.items.entry(this).or_default().image, n));
    release(old);
}

extern "C" fn item_rep_obj(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.rep_obj))
}

extern "C" fn item_set_rep_obj(this: u64, _cmd: u64, v: u64) {
    let n = retain(v);
    let old = with_store(|s| core::mem::replace(&mut s.items.entry(this).or_default().rep_obj, n));
    release(old);
}

extern "C" fn item_tooltip(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.tooltip))
}

extern "C" fn item_set_tooltip(this: u64, _cmd: u64, v: u64) {
    let n = retain(v);
    let old = with_store(|s| core::mem::replace(&mut s.items.entry(this).or_default().tooltip, n));
    release(old);
}

extern "C" fn item_view(this: u64, _cmd: u64) -> u64 {
    with_store(|s| s.items.get(&this).map_or(0, |i| i.view))
}

extern "C" fn item_set_view(this: u64, _cmd: u64, v: u64) {
    let n = retain(v);
    let old = with_store(|s| core::mem::replace(&mut s.items.entry(this).or_default().view, n));
    release(old);
}

extern "C" fn item_auto_loc(this: u64, _cmd: u64) -> i8 {
    with_store(|s| i8::from(s.items.get(&this).is_none_or(|i| i.auto_loc)))
}

extern "C" fn item_set_auto_loc(this: u64, _cmd: u64, v: i8) {
    with_store(|s| s.items.entry(this).or_default().auto_loc = v != 0);
}

extern "C" fn item_auto_mirror(this: u64, _cmd: u64) -> i8 {
    with_store(|s| i8::from(s.items.get(&this).is_none_or(|i| i.auto_mirror)))
}

extern "C" fn item_set_auto_mirror(this: u64, _cmd: u64, v: i8) {
    with_store(|s| s.items.entry(this).or_default().auto_mirror = v != 0);
}

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

pub static NSMENU_CLS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        m!("menuBarVisible", "c16@0:8", menu_cls_bar_visible),
        m!("setMenuBarVisible:", "v20@0:8c16", menu_noop1),
    ],
});

pub static NSMENU_INST_METHODS: Shared<List<38>> = Shared(List {
    entsize: 24,
    count: 38,
    entries: [
        m!("init", "@16@0:8", menu_init),
        m!("initWithTitle:", "@24@0:8@16", menu_init_with_title),
        m!("title", "@16@0:8", menu_title),
        m!("setTitle:", "v24@0:8@16", menu_set_title),
        m!("delegate", "@16@0:8", menu_delegate),
        m!("setDelegate:", "v24@0:8@16", menu_set_delegate),
        m!("autoenablesItems", "c16@0:8", menu_autoenables),
        m!("setAutoenablesItems:", "v20@0:8c16", menu_set_autoenables),
        m!("addItem:", "v24@0:8@16", menu_add_item),
        m!("addItemWithTitle:action:keyEquivalent:", "@40@0:8@16:24@32", menu_add_item_with),
        m!("insertItem:atIndex:", "v32@0:8@16q24", menu_insert_item),
        m!("insertItemWithTitle:action:keyEquivalent:atIndex:", "@48@0:8@16:24@32q40", menu_insert_item_with),
        m!("removeItem:", "v24@0:8@16", menu_remove_item),
        m!("removeItemAtIndex:", "v24@0:8q16", menu_remove_item_at),
        m!("removeAllItems", "v16@0:8", menu_remove_all),
        m!("numberOfItems", "q16@0:8", menu_number_of_items),
        m!("itemArray", "@16@0:8", menu_item_array),
        m!("itemAtIndex:", "@24@0:8q16", menu_item_at),
        m!("itemWithTag:", "@24@0:8q16", menu_item_with_tag),
        m!("itemWithTitle:", "@24@0:8@16", menu_item_with_title),
        m!("indexOfItem:", "q24@0:8@16", menu_index_of_item),
        m!("indexOfItemWithTag:", "q24@0:8q16", menu_index_of_tag),
        m!("indexOfItemWithSubmenu:", "q24@0:8@16", menu_index_of_submenu),
        m!("indexOfItemWithTitle:", "q24@0:8@16", menu_index_of_title),
        m!("indexOfItemWithTarget:andAction:", "q32@0:8@16:24", menu_index_of_target_action),
        m!("supermenu", "@16@0:8", menu_supermenu),
        m!("setSubmenu:forItem:", "v32@0:8@16@24", menu_set_submenu_for_item),
        m!("allowsContextMenuPlugIns", "c16@0:8", menu_allows_plugins),
        m!("setAllowsContextMenuPlugIns:", "v20@0:8c16", menu_set_allows_plugins),
        m!("showsStateColumn", "c16@0:8", menu_shows_state_col),
        m!("setShowsStateColumn:", "v20@0:8c16", menu_set_shows_state_col),
        m!("minimumWidth", "d16@0:8", menu_min_width),
        m!("setMinimumWidth:", "v24@0:8d16", menu_set_min_width),
        m!("menuBarHeight", "d16@0:8", menu_cls_bar_height),
        m!("font", "@16@0:8", menu_font),
        m!("setFont:", "v24@0:8@16", menu_set_font),
        m!("update", "v16@0:8", menu_noop),
        m!("cancelTracking", "v16@0:8", menu_noop),
    ],
});

pub static NSMENUITEM_CLS_METHODS: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        m!("separatorItem", "@16@0:8", item_cls_separator),
        m!("sectionHeaderWithTitle:", "@24@0:8@16", item_cls_section_header),
        m!("usesUserKeyEquivalents", "c16@0:8", item_cls_uses_user_keq),
        m!("setUsesUserKeyEquivalents:", "v20@0:8c16", menu_noop1),
    ],
});

pub static NSMENUITEM_INST_METHODS: Shared<List<59>> = Shared(List {
    entsize: 24,
    count: 59,
    entries: [
        m!("init", "@16@0:8", item_init),
        m!("initWithTitle:action:keyEquivalent:", "@40@0:8@16:24@32", item_init_with),
        m!("title", "@16@0:8", item_title),
        m!("setTitle:", "v24@0:8@16", item_set_title),
        m!("subtitle", "@16@0:8", item_ret_zero),
        m!("setSubtitle:", "v24@0:8@16", menu_noop1),
        m!("attributedTitle", "@16@0:8", item_attr_title),
        m!("setAttributedTitle:", "v24@0:8@16", item_set_attr_title),
        m!("action", ":16@0:8", item_action),
        m!("setAction:", "v24@0:8:16", item_set_action),
        m!("target", "@16@0:8", item_target),
        m!("setTarget:", "v24@0:8@16", item_set_target),
        m!("keyEquivalent", "@16@0:8", item_key_equiv),
        m!("setKeyEquivalent:", "v24@0:8@16", item_set_key_equiv),
        m!("keyEquivalentModifierMask", "Q16@0:8", item_key_mod_mask),
        m!("setKeyEquivalentModifierMask:", "v24@0:8Q16", item_set_key_mod_mask),
        m!("tag", "q16@0:8", item_tag),
        m!("setTag:", "v24@0:8q16", item_set_tag),
        m!("state", "q16@0:8", item_state),
        m!("setState:", "v24@0:8q16", item_set_state),
        m!("indentationLevel", "q16@0:8", item_indent),
        m!("setIndentationLevel:", "v24@0:8q16", item_set_indent),
        m!("submenu", "@16@0:8", item_submenu),
        m!("setSubmenu:", "v24@0:8@16", item_set_submenu),
        m!("hasSubmenu", "c16@0:8", item_has_submenu),
        m!("menu", "@16@0:8", item_menu),
        m!("isEnabled", "c16@0:8", item_enabled),
        m!("setEnabled:", "v20@0:8c16", item_set_enabled),
        m!("isHidden", "c16@0:8", item_hidden),
        m!("setHidden:", "v20@0:8c16", item_set_hidden),
        m!("isHiddenOrHasHiddenAncestor", "c16@0:8", item_hidden),
        m!("isAlternate", "c16@0:8", item_alternate),
        m!("setAlternate:", "v20@0:8c16", item_set_alternate),
        m!("isSeparatorItem", "c16@0:8", item_is_separator),
        m!("isSectionHeader", "c16@0:8", item_is_section_header),
        m!("image", "@16@0:8", item_image),
        m!("setImage:", "v24@0:8@16", item_set_image),
        m!("onStateImage", "@16@0:8", item_ret_zero),
        m!("setOnStateImage:", "v24@0:8@16", menu_noop1),
        m!("offStateImage", "@16@0:8", item_ret_zero),
        m!("setOffStateImage:", "v24@0:8@16", menu_noop1),
        m!("mixedStateImage", "@16@0:8", item_ret_zero),
        m!("setMixedStateImage:", "v24@0:8@16", menu_noop1),
        m!("badge", "@16@0:8", item_ret_zero),
        m!("setBadge:", "v24@0:8@16", menu_noop1),
        m!("preferredImageVisibility", "q16@0:8", item_ret_zero),
        m!("setPreferredImageVisibility:", "v24@0:8q16", menu_noop1),
        m!("representedObject", "@16@0:8", item_rep_obj),
        m!("setRepresentedObject:", "v24@0:8@16", item_set_rep_obj),
        m!("toolTip", "@16@0:8", item_tooltip),
        m!("setToolTip:", "v24@0:8@16", item_set_tooltip),
        m!("view", "@16@0:8", item_view),
        m!("setView:", "v24@0:8@16", item_set_view),
        m!("allowsKeyEquivalentWhenHidden", "c16@0:8", item_is_section_header),
        m!("setAllowsKeyEquivalentWhenHidden:", "v20@0:8c16", menu_noop1),
        m!("allowsAutomaticKeyEquivalentLocalization", "c16@0:8", item_auto_loc),
        m!("setAllowsAutomaticKeyEquivalentLocalization:", "v20@0:8c16", item_set_auto_loc),
        m!("allowsAutomaticKeyEquivalentMirroring", "c16@0:8", item_auto_mirror),
        m!("setAllowsAutomaticKeyEquivalentMirroring:", "v20@0:8c16", item_set_auto_mirror),
    ],
});
