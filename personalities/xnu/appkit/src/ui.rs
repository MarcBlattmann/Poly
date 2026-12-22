//! AppKit UI helpers: `NSScroller`, `NSEvent`, `NSResponder`, `NSGraphicsContext`,
//! and extended `NSScreen` / `NSWindow` / `NSView` methods for macOS desktop apps.

use crate::{
    Entry, List, NSEVENT_CLASS, NSGRAPHICSCONTEXT_CLASS, Shared, alloc_obj, appearance_current, lock, menu,
    objc_getClass, objc_msgSend, objc_release, objc_retain, screen_main, sel_registerName,
};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use poly_appkit::geometry::{Point, Rect, Size};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct EdgeInsets {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

struct UiState {
    win_content_views: BTreeMap<u64, u64>,
    win_delegates: BTreeMap<u64, u64>,
    win_titles: BTreeMap<u64, u64>,
    win_bg_colors: BTreeMap<u64, u64>,
    win_levels: BTreeMap<u64, i64>,
    win_appearances: BTreeMap<u64, u64>,
    win_first_responders: BTreeMap<u64, u64>,
    win_controllers: BTreeMap<u64, u64>,
    win_collection_behaviors: BTreeMap<u64, u64>,
    view_superviews: BTreeMap<u64, u64>,
    view_subviews: BTreeMap<u64, Vec<u64>>,
    view_windows: BTreeMap<u64, u64>,
    view_layers: BTreeMap<u64, u64>,
    view_appearances: BTreeMap<u64, u64>,
    view_autoresizing: BTreeMap<u64, u64>,
    next_responders: BTreeMap<u64, u64>,
    gfx_cg_contexts: BTreeMap<u64, usize>,
    gfx_flipped: BTreeMap<u64, bool>,
}

impl UiState {
    const fn new() -> Self {
        Self {
            win_content_views: BTreeMap::new(),
            win_delegates: BTreeMap::new(),
            win_titles: BTreeMap::new(),
            win_bg_colors: BTreeMap::new(),
            win_levels: BTreeMap::new(),
            win_appearances: BTreeMap::new(),
            win_first_responders: BTreeMap::new(),
            win_controllers: BTreeMap::new(),
            win_collection_behaviors: BTreeMap::new(),
            view_superviews: BTreeMap::new(),
            view_subviews: BTreeMap::new(),
            view_windows: BTreeMap::new(),
            view_layers: BTreeMap::new(),
            view_appearances: BTreeMap::new(),
            view_autoresizing: BTreeMap::new(),
            next_responders: BTreeMap::new(),
            gfx_cg_contexts: BTreeMap::new(),
            gfx_flipped: BTreeMap::new(),
        }
    }
}

struct UiCell(core::cell::UnsafeCell<Option<UiState>>);
// SAFETY: all accesses are serialized by `UI_LOCK`.
unsafe impl Sync for UiCell {}

static UI_LOCK: AtomicBool = AtomicBool::new(false);
static UI_STATE: UiCell = UiCell(core::cell::UnsafeCell::new(None));

struct UiGuard;
impl Drop for UiGuard {
    fn drop(&mut self) {
        UI_LOCK.store(false, Ordering::Release);
    }
}
impl core::ops::Deref for UiGuard {
    type Target = UiState;
    fn deref(&self) -> &Self::Target {
        // SAFETY: guarded by `UI_LOCK`.
        unsafe { (*UI_STATE.0.get()).as_ref().unwrap_unchecked() }
    }
}
impl core::ops::DerefMut for UiGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: guarded by `UI_LOCK`.
        unsafe { (*UI_STATE.0.get()).as_mut().unwrap_unchecked() }
    }
}

fn ui_lock() -> UiGuard {
    while UI_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: exclusive access under `UI_LOCK`.
    unsafe {
        let slot = &mut *UI_STATE.0.get();
        if slot.is_none() {
            *slot = Some(UiState::new());
        }
    }
    UiGuard
}

fn swap_retained(slot: &mut BTreeMap<u64, u64>, key: u64, val: u64) {
    let old = if val != 0 {
        // SAFETY: retain new strong property value.
        unsafe { objc_retain(val) };
        slot.insert(key, val)
    } else {
        slot.remove(&key)
    };
    if let Some(prev) = old
        && prev != 0
    {
        // SAFETY: release previously retained value.
        unsafe { objc_release(prev) };
    }
}

// ---- Generic helpers -------------------------------------------------------

pub extern "C" fn ret_nil(_this: u64, _cmd: u64) -> u64 {
    0
}
pub extern "C" fn ret_nil1(_this: u64, _cmd: u64, _a: u64) -> u64 {
    0
}
pub extern "C" fn ret_nil2(_this: u64, _cmd: u64, _a: u64, _b: u64) -> u64 {
    0
}
pub extern "C" fn ret_yes(_this: u64, _cmd: u64) -> i8 {
    1
}
pub extern "C" fn ret_no(_this: u64, _cmd: u64) -> i8 {
    0
}
pub extern "C" fn ret_no1(_this: u64, _cmd: u64, _a: u64) -> i8 {
    0
}
pub extern "C" fn ret_zero_i64(_this: u64, _cmd: u64) -> i64 {
    0
}
pub extern "C" fn ret_zero_f64(_this: u64, _cmd: u64) -> f64 {
    0.0
}
pub extern "C" fn ret_one_f64(_this: u64, _cmd: u64) -> f64 {
    1.0
}
pub extern "C" fn ret_empty_array(_this: u64, _cmd: u64) -> u64 {
    menu::make_array(&[])
}
pub extern "C" fn ret_empty_array1(_this: u64, _cmd: u64, _a: u64) -> u64 {
    menu::make_array(&[])
}
pub extern "C" fn ret_self_1(this: u64, _cmd: u64, _a: u64) -> u64 {
    this
}
pub extern "C" fn ret_self_2(this: u64, _cmd: u64, _a: u64, _b: u64) -> u64 {
    this
}
pub extern "C" fn noop0(_this: u64, _cmd: u64) {}
pub extern "C" fn noop1(_this: u64, _cmd: u64, _a: u64) {}
pub extern "C" fn noop2(_this: u64, _cmd: u64, _a: u64, _b: u64) {}
pub extern "C" fn noop_f64(_this: u64, _cmd: u64, _v: f64) {}
pub extern "C" fn noop_f64_u64(_this: u64, _cmd: u64, _v: f64, _a: u64) {}
pub extern "C" fn noop_f32_i64(_this: u64, _cmd: u64, _v: f32, _a: i64) {}
pub extern "C" fn noop_point(_this: u64, _cmd: u64, _p: Point) {}
pub extern "C" fn noop_rect(_this: u64, _cmd: u64, _r: Rect) {}
pub extern "C" fn noop_rect1(_this: u64, _cmd: u64, _r: Rect, _a: u64) {}
pub extern "C" fn noop_size(_this: u64, _cmd: u64, _s: Size) {}
pub extern "C" fn id_point(_this: u64, _cmd: u64, p: Point, _v: u64) -> Point {
    p
}
pub extern "C" fn id_rect(_this: u64, _cmd: u64, r: Rect, _v: u64) -> Rect {
    r
}
pub extern "C" fn id_size(_this: u64, _cmd: u64, s: Size, _v: u64) -> Size {
    s
}
pub extern "C" fn id_rect_1(_this: u64, _cmd: u64, r: Rect) -> Rect {
    r
}
pub extern "C" fn id_point_1(_this: u64, _cmd: u64, p: Point) -> Point {
    p
}
pub extern "C" fn zero_point(_this: u64, _cmd: u64) -> Point {
    Point::ZERO
}
pub extern "C" fn zero_rect(_this: u64, _cmd: u64) -> Rect {
    Rect::ZERO
}
pub extern "C" fn zero_size(_this: u64, _cmd: u64) -> Size {
    Size::ZERO
}
pub extern "C" fn zero_insets(_this: u64, _cmd: u64) -> EdgeInsets {
    EdgeInsets { top: 0.0, left: 0.0, bottom: 0.0, right: 0.0 }
}

// ---- NSScreen extras -------------------------------------------------------

pub extern "C" fn screen_device_description(_this: u64, _cmd: u64) -> u64 {
    // Returns `{ @"NSScreenNumber": @(1) }` so CGDisplayID queries succeed.
    let key = crate::ax::rust_to_cfstring("NSScreenNumber") as u64;
    // SAFETY: construct NSNumber @(1) and NSDictionary via ObjC runtime.
    unsafe {
        let num_cls = objc_getClass(c"NSNumber".as_ptr().cast());
        let sel_u32 = sel_registerName(c"numberWithUnsignedInt:".as_ptr().cast());
        let f_num: extern "C" fn(u64, u64, u32) -> u64 = core::mem::transmute(objc_msgSend as *const ());
        let num = if num_cls != 0 { f_num(num_cls, sel_u32, 1) } else { 0 };

        let dict_cls = objc_getClass(c"NSDictionary".as_ptr().cast());
        let sel_dict = sel_registerName(c"dictionaryWithObject:forKey:".as_ptr().cast());
        let f_dict: extern "C" fn(u64, u64, u64, u64) -> u64 = core::mem::transmute(objc_msgSend as *const ());
        if dict_cls != 0 && num != 0 && key != 0 { f_dict(dict_cls, sel_dict, num, key) } else { 0 }
    }
}
pub extern "C" fn screen_color_space(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: invoke `+[NSColorSpace sRGBColorSpace]`.
    unsafe {
        let cls = (&raw const crate::NSCOLORSPACE_CLASS.0) as u64;
        objc_msgSend(cls, sel_registerName(c"sRGBColorSpace".as_ptr().cast()))
    }
}
pub extern "C" fn screen_depth(_this: u64, _cmd: u64) -> i32 {
    520 // NSWindowDepth 24-bit RGB
}
pub extern "C" fn screen_localized_name(_this: u64, _cmd: u64) -> u64 {
    crate::ax::rust_to_cfstring("Built-in Display") as u64
}
pub extern "C" fn screen_refresh_interval(_this: u64, _cmd: u64) -> f64 {
    1.0 / 60.0
}
pub extern "C" fn screen_can_gamut(_this: u64, _cmd: u64, _gamut: i64) -> i8 {
    1
}

// ---- NSWindow extras -------------------------------------------------------

fn notify_subtree_will_move_to_window(view: u64, win: u64, depth: usize) {
    if view == 0 || depth >= 32 {
        return;
    }
    // SAFETY: notify NSView subclass of upcoming window attachment/detachment.
    unsafe {
        let sel = sel_registerName(c"viewWillMoveToWindow:".as_ptr().cast());
        let f: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
        f(view, sel, win);
    }
    for sub in view_subviews_vec(view) {
        notify_subtree_will_move_to_window(sub, win, depth + 1);
    }
}

fn notify_subtree_did_move_to_window(view: u64, depth: usize) {
    if view == 0 || depth >= 32 {
        return;
    }
    // SAFETY: notify NSView subclass after window attachment/detachment.
    unsafe {
        objc_msgSend(view, sel_registerName(c"viewDidMoveToWindow".as_ptr().cast()));
    }
    for sub in view_subviews_vec(view) {
        notify_subtree_did_move_to_window(sub, depth + 1);
    }
}

pub extern "C" fn win_content_view(this: u64, _cmd: u64) -> u64 {
    let ui = ui_lock();
    if let Some(&v) = ui.win_content_views.get(&this) {
        return v;
    }
    drop(ui);
    let cb = crate::window_content_bounds(this);
    let v = alloc_obj(&crate::NSVIEW_CLASS.0);
    // SAFETY: call `-[NSView initWithFrame:]` on default contentView sized to window content rect.
    let v = unsafe {
        let sel = sel_registerName(c"initWithFrame:".as_ptr().cast());
        let f: extern "C" fn(u64, u64, Rect) -> u64 = core::mem::transmute(objc_msgSend as *const ());
        f(v, sel, cb)
    };
    let mut ui = ui_lock();
    ui.win_content_views.insert(this, v);
    ui.view_windows.insert(v, this);
    v
}
pub extern "C" fn win_set_content_view(this: u64, _cmd: u64, view: u64) {
    let old = ui_lock().win_content_views.get(&this).copied().unwrap_or(0);
    if old == view {
        return;
    }
    if old != 0 {
        // SAFETY: keep `old` alive across `swap_retained` until `viewDidMoveToWindow` completes.
        unsafe { objc_retain(old) };
        notify_subtree_will_move_to_window(old, 0, 0);
        ui_lock().view_windows.remove(&old);
    }
    if view != 0 {
        notify_subtree_will_move_to_window(view, this, 0);
    }
    {
        let mut ui = ui_lock();
        swap_retained(&mut ui.win_content_views, this, view);
        if view != 0 {
            ui.view_windows.insert(view, this);
        }
    }
    if old != 0 {
        notify_subtree_did_move_to_window(old, 0);
        // SAFETY: balance temporary retain acquired above.
        unsafe { objc_release(old) };
    }
    if view != 0 {
        let cb = crate::window_content_bounds(this);
        if cb.size.width > 0.0 || cb.size.height > 0.0 {
            // SAFETY: size the newly installed contentView to the window's content bounds.
            unsafe {
                let sel = sel_registerName(c"setFrame:".as_ptr().cast());
                let f: extern "C" fn(u64, u64, Rect) = core::mem::transmute(objc_msgSend as *const ());
                f(view, sel, cb);
            }
        }
        notify_subtree_did_move_to_window(view, 0);
    }
}
pub extern "C" fn win_delegate(this: u64, _cmd: u64) -> u64 {
    ui_lock().win_delegates.get(&this).copied().unwrap_or(0)
}
pub extern "C" fn win_set_delegate(this: u64, _cmd: u64, d: u64) {
    ui_lock().win_delegates.insert(this, d);
}
pub extern "C" fn win_title(this: u64, _cmd: u64) -> u64 {
    ui_lock().win_titles.get(&this).copied().unwrap_or_else(|| crate::ax::rust_to_cfstring("") as u64)
}
pub extern "C" fn win_set_title(this: u64, _cmd: u64, t: u64) {
    swap_retained(&mut ui_lock().win_titles, this, t);
    crate::on_window_title_changed(this, t);
}
pub extern "C" fn win_screen(_this: u64, _cmd: u64) -> u64 {
    screen_main(0, 0)
}
pub extern "C" fn win_level(this: u64, _cmd: u64) -> i64 {
    ui_lock().win_levels.get(&this).copied().unwrap_or(0)
}
pub extern "C" fn win_set_level(this: u64, _cmd: u64, lvl: i64) {
    ui_lock().win_levels.insert(this, lvl);
}
pub extern "C" fn win_appearance(this: u64, _cmd: u64) -> u64 {
    ui_lock().win_appearances.get(&this).copied().unwrap_or(0)
}
pub extern "C" fn win_set_appearance(this: u64, _cmd: u64, app: u64) {
    swap_retained(&mut ui_lock().win_appearances, this, app);
}
pub extern "C" fn win_effective_appearance(this: u64, _cmd: u64) -> u64 {
    ui_lock().win_appearances.get(&this).copied().unwrap_or_else(|| appearance_current(0, 0))
}
pub extern "C" fn win_first_responder(this: u64, _cmd: u64) -> u64 {
    let r = ui_lock().win_first_responders.get(&this).copied().unwrap_or(0);
    if r != 0 { r } else { this }
}
pub extern "C" fn win_make_first_responder(this: u64, _cmd: u64, r: u64) -> i8 {
    let mut ui = ui_lock();
    if r == 0 || r == this {
        ui.win_first_responders.remove(&this);
    } else {
        ui.win_first_responders.insert(this, r);
    }
    1
}
pub extern "C" fn win_controller(this: u64, _cmd: u64) -> u64 {
    ui_lock().win_controllers.get(&this).copied().unwrap_or(0)
}
pub extern "C" fn win_set_controller(this: u64, _cmd: u64, c: u64) {
    ui_lock().win_controllers.insert(this, c);
}
pub extern "C" fn win_collection_behavior(this: u64, _cmd: u64) -> u64 {
    ui_lock().win_collection_behaviors.get(&this).copied().unwrap_or(0)
}
pub extern "C" fn win_set_collection_behavior(this: u64, _cmd: u64, b: u64) {
    ui_lock().win_collection_behaviors.insert(this, b);
}
pub extern "C" fn win_occlusion_state(_this: u64, _cmd: u64) -> u64 {
    2 // NSWindowOcclusionStateVisible
}
pub extern "C" fn win_bg_color(this: u64, _cmd: u64) -> u64 {
    if let Some(&c) = ui_lock().win_bg_colors.get(&this)
        && c != 0
    {
        return c;
    }
    // SAFETY: invoke `+[NSColor windowBackgroundColor]`.
    unsafe {
        objc_msgSend(
            (&raw const crate::NSCOLOR_CLASS.0) as u64,
            sel_registerName(c"windowBackgroundColor".as_ptr().cast()),
        )
    }
}
pub extern "C" fn win_set_bg_color(this: u64, _cmd: u64, color: u64) {
    swap_retained(&mut ui_lock().win_bg_colors, this, color);
}
pub(crate) fn window_bg_color_obj(win: u64) -> Option<u64> {
    ui_lock().win_bg_colors.get(&win).copied().filter(|&c| c != 0)
}
pub(crate) fn window_content_view_opt(win: u64) -> u64 {
    ui_lock().win_content_views.get(&win).copied().unwrap_or(0)
}
pub(crate) fn view_subviews_vec(view: u64) -> Vec<u64> {
    ui_lock().view_subviews.get(&view).cloned().unwrap_or_default()
}
pub(crate) fn view_layer_opt(view: u64) -> u64 {
    ui_lock().view_layers.get(&view).copied().unwrap_or(0)
}
pub extern "C" fn win_backing_aligned(_this: u64, _cmd: u64, r: Rect, _opts: u64) -> Rect {
    r
}
pub extern "C" fn win_set_style_mask(this: u64, _cmd: u64, mask: u64) {
    let mut st = lock();
    if let Some(&id) = st.obj_to_window.get(&this)
        && let Some(w) = st.windows.get_mut(&id)
    {
        w.style_mask = poly_appkit::window::WindowStyleMask::new(mask);
    }
}

// ---- NSView extras ---------------------------------------------------------

pub extern "C" fn view_superview(this: u64, _cmd: u64) -> u64 {
    ui_lock().view_superviews.get(&this).copied().unwrap_or(0)
}
pub extern "C" fn view_subviews(this: u64, _cmd: u64) -> u64 {
    let subs = ui_lock().view_subviews.get(&this).cloned().unwrap_or_default();
    menu::make_array(&subs)
}
pub extern "C" fn view_window(this: u64, _cmd: u64) -> u64 {
    let ui = ui_lock();
    let mut cur = this;
    for _ in 0..32 {
        if let Some(&w) = ui.view_windows.get(&cur)
            && w != 0
        {
            return w;
        }
        match ui.view_superviews.get(&cur).copied() {
            Some(p) if p != 0 && p != cur => cur = p,
            _ => break,
        }
    }
    0
}
pub extern "C" fn view_is_descendant_of(this: u64, _cmd: u64, ancestor: u64) -> i8 {
    if this == 0 || ancestor == 0 {
        return 0;
    }
    let ui = ui_lock();
    let mut cur = this;
    for _ in 0..32 {
        if cur == ancestor {
            return 1;
        }
        match ui.view_superviews.get(&cur).copied() {
            Some(p) if p != 0 && p != cur => cur = p,
            _ => break,
        }
    }
    0
}

pub extern "C" fn view_add_subview(this: u64, _cmd: u64, sub: u64) {
    view_add_subview_pos(this, _cmd, sub, 1, 0);
}
pub extern "C" fn view_add_subview_pos(this: u64, _cmd: u64, sub: u64, pos: i64, other: u64) {
    if sub == 0 || sub == this {
        return;
    }
    let old_sup = ui_lock().view_superviews.get(&sub).copied().unwrap_or(0);
    let old_win = view_window(sub, 0);
    let new_win = view_window(this, 0);
    // SAFETY: invoke `viewWillMoveToSuperview:` before hierarchy mutation.
    unsafe {
        let sel = sel_registerName(c"viewWillMoveToSuperview:".as_ptr().cast());
        let f: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
        f(sub, sel, this);
    }
    if old_win != new_win {
        notify_subtree_will_move_to_window(sub, new_win, 0);
    }
    let need_retain = {
        let mut ui = ui_lock();
        if old_sup != 0
            && old_sup != this
            && let Some(old_list) = ui.view_subviews.get_mut(&old_sup)
        {
            old_list.retain(|&x| x != sub);
        }
        let list = ui.view_subviews.entry(this).or_default();
        let existed = list.iter().position(|&x| x == sub);
        if let Some(idx) = existed {
            list.remove(idx);
        }
        if other != 0
            && let Some(rel_idx) = list.iter().position(|&x| x == other)
        {
            let insert_at = if pos < 0 { rel_idx } else { (rel_idx + 1).min(list.len()) };
            list.insert(insert_at, sub);
        } else if pos < 0 {
            list.insert(0, sub);
        } else {
            list.push(sub);
        }
        ui.view_superviews.insert(sub, this);
        existed.is_none() && old_sup == 0
    };
    if need_retain {
        // SAFETY: retain subview owned by superview.
        unsafe { objc_retain(sub) };
    }
    // SAFETY: invoke `viewDidMoveToSuperview` after hierarchy mutation.
    unsafe {
        objc_msgSend(sub, sel_registerName(c"viewDidMoveToSuperview".as_ptr().cast()));
    }
    if old_win != new_win {
        notify_subtree_did_move_to_window(sub, 0);
    }
}
pub extern "C" fn view_remove_from_superview(this: u64, _cmd: u64) {
    let old_win = view_window(this, 0);
    // SAFETY: notify view before detaching from superview/window.
    unsafe {
        let sel = sel_registerName(c"viewWillMoveToSuperview:".as_ptr().cast());
        let f: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
        f(this, sel, 0);
    }
    if old_win != 0 {
        notify_subtree_will_move_to_window(this, 0, 0);
    }
    let removed = {
        let mut ui = ui_lock();
        // Clear any window's firstResponder if it is `this` or a descendant of `this`.
        let to_clear: alloc::vec::Vec<u64> = ui
            .win_first_responders
            .iter()
            .filter_map(|(&win, &fr)| {
                let mut cur = fr;
                for _ in 0..32 {
                    if cur == this {
                        return Some(win);
                    }
                    match ui.view_superviews.get(&cur).copied() {
                        Some(p) if p != 0 && p != cur => cur = p,
                        _ => break,
                    }
                }
                None
            })
            .collect();
        for win in to_clear {
            ui.win_first_responders.remove(&win);
        }
        if let Some(parent) = ui.view_superviews.remove(&this)
            && let Some(list) = ui.view_subviews.get_mut(&parent)
            && let Some(pos) = list.iter().position(|&x| x == this)
        {
            list.remove(pos);
            true
        } else {
            false
        }
    };
    // SAFETY: notify view after detaching from superview/window.
    unsafe {
        objc_msgSend(this, sel_registerName(c"viewDidMoveToSuperview".as_ptr().cast()));
    }
    if old_win != 0 {
        notify_subtree_did_move_to_window(this, 0);
    }
    if removed {
        // SAFETY: release superview's retained reference.
        unsafe { objc_release(this) };
    }
}
pub extern "C" fn view_autoresizing(this: u64, _cmd: u64) -> u64 {
    ui_lock().view_autoresizing.get(&this).copied().unwrap_or(0)
}
pub extern "C" fn view_set_autoresizing(this: u64, _cmd: u64, mask: u64) {
    ui_lock().view_autoresizing.insert(this, mask);
}
pub extern "C" fn view_layer(this: u64, _cmd: u64) -> u64 {
    if let Some(&l) = ui_lock().view_layers.get(&this)
        && l != 0
    {
        return l;
    }
    let wants = {
        let st = lock();
        st.obj_to_view.get(&this).and_then(|id| st.views.get(*id)).is_some_and(|v| v.wants_layer)
    };
    if wants {
        // SAFETY: lazily materialize a backing CALayer when `wantsLayer` is true.
        unsafe {
            let layer = objc_msgSend(this, sel_registerName(c"makeBackingLayer".as_ptr().cast()));
            if layer != 0 {
                swap_retained(&mut ui_lock().view_layers, this, layer);
                return layer;
            }
        }
    }
    0
}
pub extern "C" fn view_set_layer(this: u64, _cmd: u64, layer: u64) {
    swap_retained(&mut ui_lock().view_layers, this, layer);
    if layer != 0 {
        let f = crate::view_frame(this, 0);
        if f.size.width > 0.0 || f.size.height > 0.0 {
            let r = Rect::new(0.0, 0.0, f.size.width, f.size.height);
            // SAFETY: sync newly attached layer frame with view size.
            unsafe {
                let sel_frame = sel_registerName(c"setFrame:".as_ptr().cast());
                let f_frame: extern "C" fn(u64, u64, Rect) = core::mem::transmute(objc_msgSend as *const ());
                f_frame(layer, sel_frame, r);
            }
        }
    }
}
pub extern "C" fn view_make_backing_layer(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: instantiate a `CALayer` if QuartzCore is loaded.
    unsafe {
        let cls = objc_getClass(c"CALayer".as_ptr().cast());
        if cls != 0 { objc_msgSend(cls, sel_registerName(c"layer".as_ptr().cast())) } else { 0 }
    }
}
pub extern "C" fn view_appearance(this: u64, _cmd: u64) -> u64 {
    ui_lock().view_appearances.get(&this).copied().unwrap_or(0)
}
pub extern "C" fn view_set_appearance(this: u64, _cmd: u64, app: u64) {
    swap_retained(&mut ui_lock().view_appearances, this, app);
}
pub extern "C" fn view_effective_appearance(this: u64, _cmd: u64) -> u64 {
    ui_lock().view_appearances.get(&this).copied().unwrap_or_else(|| appearance_current(0, 0))
}

// ---- NSResponder -----------------------------------------------------------

extern "C" fn resp_next(this: u64, _cmd: u64) -> u64 {
    ui_lock().next_responders.get(&this).copied().unwrap_or(0)
}
extern "C" fn resp_set_next(this: u64, _cmd: u64, next: u64) {
    ui_lock().next_responders.insert(this, next);
}

// ---- NSScroller ------------------------------------------------------------

extern "C" fn scroller_preferred_style(_cls: u64, _cmd: u64) -> i64 {
    0 // NSScrollerStyleLegacy
}
extern "C" fn scroller_width(_cls: u64, _cmd: u64, _ctrl_size: u64, _style: i64) -> f64 {
    15.0
}

// ---- NSEvent ---------------------------------------------------------------

extern "C" fn ev_double_click(_cls: u64, _cmd: u64) -> f64 {
    0.5
}
extern "C" fn ev_key_delay(_cls: u64, _cmd: u64) -> f64 {
    0.5
}
extern "C" fn ev_key_interval(_cls: u64, _cmd: u64) -> f64 {
    0.05
}
extern "C" fn ev_other_event(
    _cls: u64,
    _cmd: u64,
    _ty: u64,
    _loc: Point,
    _flags: u64,
    _ts: f64,
    _win: i64,
    _ctx: u64,
    _sub: i16,
    _d1: i64,
    _d2: i64,
) -> u64 {
    let obj = alloc_obj(&NSEVENT_CLASS.0);
    // SAFETY: autorelease allocated NSEvent.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}
extern "C" fn ev_add_monitor(_cls: u64, _cmd: u64, _mask: u64, _handler: u64) -> u64 {
    let obj = alloc_obj(&NSEVENT_CLASS.0);
    // SAFETY: autorelease monitor token.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}
extern "C" fn ev_chars(_this: u64, _cmd: u64) -> u64 {
    crate::ax::rust_to_cfstring("") as u64
}

// ---- NSGraphicsContext -----------------------------------------------------

static CURRENT_GFX_CTX: AtomicU64 = AtomicU64::new(0);

pub(crate) fn current_cg_context() -> *const c_void {
    let cur = CURRENT_GFX_CTX.load(Ordering::Acquire);
    if cur == 0 {
        return core::ptr::null();
    }
    ui_lock().gfx_cg_contexts.get(&cur).copied().unwrap_or(0) as *const c_void
}

pub(crate) fn push_cg_context(cg: *const c_void, flipped: bool) -> (u64, u64) {
    let obj = alloc_obj(&NSGRAPHICSCONTEXT_CLASS.0);
    if obj != 0 {
        let mut ui = ui_lock();
        ui.gfx_cg_contexts.insert(obj, cg as usize);
        ui.gfx_flipped.insert(obj, flipped);
    }
    let prev = CURRENT_GFX_CTX.swap(obj, Ordering::AcqRel);
    (obj, prev)
}

pub(crate) fn pop_cg_context(obj: u64, prev: u64) {
    CURRENT_GFX_CTX.store(prev, Ordering::Release);
    if obj != 0 {
        let mut ui = ui_lock();
        ui.gfx_cg_contexts.remove(&obj);
        ui.gfx_flipped.remove(&obj);
        drop(ui);
        // SAFETY: release our internal NSGraphicsContext wrapper.
        unsafe { objc_release(obj) };
    }
}

extern "C" fn gfx_current(_cls: u64, _cmd: u64) -> u64 {
    CURRENT_GFX_CTX.load(Ordering::Acquire)
}
extern "C" fn gfx_set_current(_cls: u64, _cmd: u64, ctx: u64) {
    CURRENT_GFX_CTX.store(ctx, Ordering::Release);
}
extern "C" fn gfx_with_cg(_cls: u64, _cmd: u64, cg: *const c_void, flipped: i8) -> u64 {
    let obj = alloc_obj(&NSGRAPHICSCONTEXT_CLASS.0);
    if obj != 0 {
        let mut ui = ui_lock();
        ui.gfx_cg_contexts.insert(obj, cg as usize);
        ui.gfx_flipped.insert(obj, flipped != 0);
    }
    // SAFETY: autorelease NSGraphicsContext.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}
extern "C" fn gfx_cg_context(this: u64, _cmd: u64) -> *const c_void {
    ui_lock().gfx_cg_contexts.get(&this).copied().unwrap_or(0) as *const c_void
}
extern "C" fn gfx_is_flipped(this: u64, _cmd: u64) -> i8 {
    i8::from(ui_lock().gfx_flipped.get(&this).copied().unwrap_or(false))
}

// ---- NSBitmapImageRep / NSAnimationContext / NSTrackingArea / Controllers --

extern "C" fn ret_self1(this: u64, _cmd: u64, _a: u64) -> u64 {
    this
}
extern "C" fn ret_self_many(this: u64, _cmd: u64) -> u64 {
    this
}
extern "C" fn rep_size(_this: u64, _cmd: u64) -> Size {
    Size { width: 16.0, height: 16.0 }
}
extern "C" fn rep_16(_this: u64, _cmd: u64) -> i64 {
    16
}
extern "C" fn rep_8(_this: u64, _cmd: u64) -> i64 {
    8
}
extern "C" fn rep_4(_this: u64, _cmd: u64) -> i64 {
    4
}
extern "C" fn rep_64(_this: u64, _cmd: u64) -> i64 {
    64
}
extern "C" fn rep_32(_this: u64, _cmd: u64) -> i64 {
    32
}
static DUMMY_BITMAP_PIXELS: [u8; 16 * 16 * 4] = [0u8; 16 * 16 * 4];
static DUMMY_CGIMAGE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub(crate) extern "C" fn dummy_cgimage(_this: u64, _cmd: u64) -> u64 {
    use core::ffi::c_void;
    use core::sync::atomic::Ordering;
    let cached = DUMMY_CGIMAGE.load(Ordering::Acquire);
    if cached != 0 {
        return cached;
    }
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const u8) -> *mut c_void;
    }
    const RTLD_DEFAULT: *mut c_void = (-2isize) as *mut c_void;
    // SAFETY: resolve CoreGraphics C constructors from the loaded image set.
    let img = unsafe {
        let cs_fn = dlsym(RTLD_DEFAULT, c"CGColorSpaceCreateDeviceRGB".as_ptr().cast());
        let ctx_fn = dlsym(RTLD_DEFAULT, c"CGBitmapContextCreate".as_ptr().cast());
        let img_fn = dlsym(RTLD_DEFAULT, c"CGBitmapContextCreateImage".as_ptr().cast());
        if cs_fn.is_null() || ctx_fn.is_null() || img_fn.is_null() {
            return 0;
        }
        let mk_cs: extern "C" fn() -> *mut c_void = core::mem::transmute(cs_fn);
        let mk_ctx: extern "C" fn(*mut c_void, usize, usize, usize, usize, *mut c_void, u32) -> *mut c_void =
            core::mem::transmute(ctx_fn);
        let mk_img: extern "C" fn(*mut c_void) -> *mut c_void = core::mem::transmute(img_fn);
        let cs = mk_cs();
        let ctx = mk_ctx(core::ptr::null_mut(), 16, 16, 8, 64, cs, 1 /* kCGImageAlphaPremultipliedLast */);
        if ctx.is_null() { 0 } else { mk_img(ctx) as u64 }
    };
    if img != 0 {
        DUMMY_CGIMAGE.store(img, Ordering::Release);
    }
    img
}

extern "C" fn rep_bitmap_data(_this: u64, _cmd: u64) -> *const u8 {
    DUMMY_BITMAP_PIXELS.as_ptr()
}
extern "C" fn rep_with_data(_cls: u64, _cmd: u64, data: u64) -> u64 {
    if data == 0 {
        return 0;
    }
    let obj = alloc_obj(&crate::NSBITMAPIMAGEREP_CLASS.0);
    // SAFETY: autorelease newly allocated NSBitmapImageRep.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}
extern "C" fn reps_with_data(cls: u64, cmd: u64, data: u64) -> u64 {
    let rep = rep_with_data(cls, cmd, data);
    if rep == 0 {
        return ret_empty_array(0, 0);
    }
    // SAFETY: build single-element NSArray containing `rep`.
    unsafe {
        let arr_cls = objc_getClass(c"NSArray".as_ptr().cast());
        if arr_cls == 0 {
            return 0;
        }
        let f: unsafe extern "C" fn(u64, u64, u64) -> u64 = core::mem::transmute(objc_msgSend as *const ());
        f(arr_cls, sel_registerName(c"arrayWithObject:".as_ptr().cast()), rep)
    }
}
extern "C" fn rep_cs_name(_this: u64, _cmd: u64) -> u64 {
    (&raw const crate::DATA_CS_CAL_RGB) as u64
}
extern "C" fn anim_current(_cls: u64, _cmd: u64) -> u64 {
    let obj = alloc_obj(&crate::NSANIMATIONCONTEXT_CLASS.0);
    // SAFETY: autorelease NSAnimationContext.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}
extern "C" fn anim_run_group(cls: u64, _cmd: u64, changes: u64) {
    let ctx = anim_current(cls, 0);
    if changes != 0 {
        // SAFETY: Clang block layout has `invoke` function pointer at offset 16.
        let invoke = unsafe { *((changes + 16) as *const usize) };
        if invoke != 0 {
            // SAFETY: block invoke signature `void (*)(void *block, NSAnimationContext *ctx)`.
            let f: extern "C" fn(u64, u64) = unsafe { core::mem::transmute(invoke) };
            f(changes, ctx);
        }
    }
}
extern "C" fn anim_run_group_comp(cls: u64, cmd: u64, changes: u64, comp: u64) {
    anim_run_group(cls, cmd, changes);
    if comp != 0 {
        // SAFETY: Clang block layout has `invoke` function pointer at offset 16.
        let invoke = unsafe { *((comp + 16) as *const usize) };
        if invoke != 0 {
            // SAFETY: block invoke signature `void (*)(void *block)`.
            let f: extern "C" fn(u64) = unsafe { core::mem::transmute(invoke) };
            f(comp);
        }
    }
}
extern "C" fn wc_window(this: u64, _cmd: u64) -> u64 {
    ui_lock().win_controllers.get(&this).copied().unwrap_or(0)
}
extern "C" fn wc_set_window(this: u64, _cmd: u64, w: u64) {
    swap_retained(&mut ui_lock().win_controllers, this, w);
}
extern "C" fn wc_init_window(this: u64, _cmd: u64, w: u64) -> u64 {
    if this != 0 {
        swap_retained(&mut ui_lock().win_controllers, this, w);
    }
    this
}

// ---- Method tables ---------------------------------------------------------

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

pub static NSRESPONDER_INST_METHODS: Shared<List<22>> = Shared(List {
    entsize: 24,
    count: 22,
    entries: [
        m!("nextResponder", "@16@0:8", resp_next),
        m!("setNextResponder:", "v24@0:8@16", resp_set_next),
        m!("acceptsFirstResponder", "c16@0:8", ret_yes),
        m!("becomeFirstResponder", "c16@0:8", ret_yes),
        m!("resignFirstResponder", "c16@0:8", ret_yes),
        m!("tryToPerform:with:", "c32@0:8:16@24", ret_no),
        m!("doCommandBySelector:", "v24@0:8:16", noop1),
        m!("mouseDown:", "v24@0:8@16", noop1),
        m!("mouseUp:", "v24@0:8@16", noop1),
        m!("mouseMoved:", "v24@0:8@16", noop1),
        m!("mouseDragged:", "v24@0:8@16", noop1),
        m!("rightMouseDown:", "v24@0:8@16", noop1),
        m!("rightMouseUp:", "v24@0:8@16", noop1),
        m!("scrollWheel:", "v24@0:8@16", noop1),
        m!("keyDown:", "v24@0:8@16", noop1),
        m!("keyUp:", "v24@0:8@16", noop1),
        m!("flagsChanged:", "v24@0:8@16", noop1),
        m!("interpretKeyEvents:", "v24@0:8@16", noop1),
        m!("touchBar", "@16@0:8", ret_nil),
        m!("setTouchBar:", "v24@0:8@16", noop1),
        m!("invalidateRestorableState", "v16@0:8", noop0),
        m!("supplementalTargetForAction:sender:", "@32@0:8:16@24", ret_nil2),
    ],
});

pub static NSSCROLLER_CLS_METHODS: Shared<List<3>> = Shared(List {
    entsize: 24,
    count: 3,
    entries: [
        m!("preferredScrollerStyle", "q16@0:8", scroller_preferred_style),
        m!("scrollerWidthForControlSize:scrollerStyle:", "d32@0:8Q16q24", scroller_width),
        m!("isCompatibleWithOverlayScrollers", "c16@0:8", ret_yes),
    ],
});

pub static NSSCROLLER_INST_METHODS: Shared<List<6>> = Shared(List {
    entsize: 24,
    count: 6,
    entries: [
        m!("scrollerStyle", "q16@0:8", ret_zero_i64),
        m!("setScrollerStyle:", "v24@0:8q16", noop1),
        m!("knobProportion", "d16@0:8", ret_one_f64),
        m!("setKnobProportion:", "v24@0:8d16", noop_f64),
        m!("doubleValue", "d16@0:8", ret_zero_f64),
        m!("setDoubleValue:", "v24@0:8d16", noop_f64),
    ],
});

pub static NSEVENT_CLS_METHODS: Shared<List<12>> = Shared(List {
    entsize: 24,
    count: 12,
    entries: [
        m!("modifierFlags", "Q16@0:8", ret_zero_i64),
        m!("pressedMouseButtons", "Q16@0:8", ret_zero_i64),
        m!("mouseLocation", "{CGPoint=dd}16@0:8", zero_point),
        m!("doubleClickInterval", "d16@0:8", ev_double_click),
        m!("keyRepeatDelay", "d16@0:8", ev_key_delay),
        m!("keyRepeatInterval", "d16@0:8", ev_key_interval),
        m!(
            "otherEventWithType:location:modifierFlags:timestamp:windowNumber:context:subtype:data1:data2:",
            "@84@0:8Q16{CGPoint=dd}24Q40d48q56@64s72q76q84",
            ev_other_event
        ),
        m!("addLocalMonitorForEventsMatchingMask:handler:", "@32@0:8Q16@?24", ev_add_monitor),
        m!("addGlobalMonitorForEventsMatchingMask:handler:", "@32@0:8Q16@?24", ev_add_monitor),
        m!("removeMonitor:", "v24@0:8@16", noop1),
        m!("isMouseCoalescingEnabled", "c16@0:8", ret_yes),
        m!("setMouseCoalescingEnabled:", "v20@0:8c16", noop1),
    ],
});

pub static NSEVENT_INST_METHODS: Shared<List<20>> = Shared(List {
    entsize: 24,
    count: 20,
    entries: [
        m!("type", "Q16@0:8", ret_zero_i64),
        m!("modifierFlags", "Q16@0:8", ret_zero_i64),
        m!("timestamp", "d16@0:8", ret_zero_f64),
        m!("window", "@16@0:8", ret_nil),
        m!("windowNumber", "q16@0:8", ret_zero_i64),
        m!("locationInWindow", "{CGPoint=dd}16@0:8", zero_point),
        m!("characters", "@16@0:8", ev_chars),
        m!("charactersIgnoringModifiers", "@16@0:8", ev_chars),
        m!("keyCode", "S16@0:8", ret_zero_i64),
        m!("buttonNumber", "q16@0:8", ret_zero_i64),
        m!("clickCount", "q16@0:8", ret_zero_i64),
        m!("deltaX", "d16@0:8", ret_zero_f64),
        m!("deltaY", "d16@0:8", ret_zero_f64),
        m!("scrollingDeltaX", "d16@0:8", ret_zero_f64),
        m!("scrollingDeltaY", "d16@0:8", ret_zero_f64),
        m!("hasPreciseScrollingDeltas", "c16@0:8", ret_no),
        m!("phase", "Q16@0:8", ret_zero_i64),
        m!("momentumPhase", "Q16@0:8", ret_zero_i64),
        m!("subtype", "s16@0:8", ret_zero_i64),
        m!("CGEvent", "^{__CGEvent=}16@0:8", ret_nil),
    ],
});

pub static NSGFXCTX_CLS_METHODS: Shared<List<5>> = Shared(List {
    entsize: 24,
    count: 5,
    entries: [
        m!("currentContext", "@16@0:8", gfx_current),
        m!("setCurrentContext:", "v24@0:8@16", gfx_set_current),
        m!("graphicsContextWithCGContext:flipped:", "@28@0:8^{CGContext=}16c24", gfx_with_cg),
        m!("saveGraphicsState", "v16@0:8", noop0),
        m!("restoreGraphicsState", "v16@0:8", noop0),
    ],
});

pub static NSGFXCTX_INST_METHODS: Shared<List<8>> = Shared(List {
    entsize: 24,
    count: 8,
    entries: [
        m!("CGContext", "^{CGContext=}16@0:8", gfx_cg_context),
        m!("graphicsPort", "^v16@0:8", gfx_cg_context),
        m!("isFlipped", "c16@0:8", gfx_is_flipped),
        m!("saveGraphicsState", "v16@0:8", noop0),
        m!("restoreGraphicsState", "v16@0:8", noop0),
        m!("flushGraphics", "v16@0:8", noop0),
        m!("imageInterpolation", "Q16@0:8", ret_zero_i64),
        m!("setImageInterpolation:", "v24@0:8Q16", noop1),
    ],
});

pub static NSBITMAPREP_CLS_METHODS: Shared<List<6>> = Shared(List {
    entsize: 24,
    count: 6,
    entries: [
        m!("imageRepWithData:", "@24@0:8@16", rep_with_data),
        m!("imageRepsWithData:", "@24@0:8@16", reps_with_data),
        m!("imageRepWithContentsOfFile:", "@24@0:8@16", rep_with_data),
        m!("imageRepWithContentsOfURL:", "@24@0:8@16", rep_with_data),
        m!("imageRepWithPasteboard:", "@24@0:8@16", rep_with_data),
        m!("representationOfImageRepsInArray:usingType:properties:", "@40@0:8@16Q24@32", ret_nil),
    ],
});

pub static NSBITMAPREP_INST_METHODS: Shared<List<19>> = Shared(List {
    entsize: 24,
    count: 19,
    entries: [
        m!("initWithCGImage:", "@24@0:8^{CGImage=}16", ret_self1),
        m!("initWithData:", "@24@0:8@16", ret_self1),
        m!(
            "initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bitmapFormat:bytesPerRow:bitsPerPixel:",
            "@96@0:8^^C16q24q32q40q48c56c60@64Q72q80q88",
            ret_self_many
        ),
        m!(
            "initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bytesPerRow:bitsPerPixel:",
            "@88@0:8^^C16q24q32q40q48c56c60@64q72q80",
            ret_self_many
        ),
        m!("bitmapData", "*16@0:8", rep_bitmap_data),
        m!("bitmapFormat", "Q16@0:8", ret_zero_i64),
        m!("size", "{CGSize=dd}16@0:8", rep_size),
        m!("setSize:", "v32@0:8{CGSize=dd}16", noop_size),
        m!("pixelsWide", "q16@0:8", rep_16),
        m!("pixelsHigh", "q16@0:8", rep_16),
        m!("bitsPerSample", "q16@0:8", rep_8),
        m!("samplesPerPixel", "q16@0:8", rep_4),
        m!("hasAlpha", "c16@0:8", ret_yes),
        m!("isPlanar", "c16@0:8", ret_no),
        m!("bytesPerRow", "q16@0:8", rep_64),
        m!("bitsPerPixel", "q16@0:8", rep_32),
        m!("CGImage", "^{CGImage=}16@0:8", dummy_cgimage),
        m!("colorSpaceName", "@16@0:8", rep_cs_name),
        m!("representationUsingType:properties:", "@32@0:8Q16@24", ret_nil),
    ],
});

pub static NSANIMCTX_CLS_METHODS: Shared<List<5>> = Shared(List {
    entsize: 24,
    count: 5,
    entries: [
        m!("currentContext", "@16@0:8", anim_current),
        m!("beginGrouping", "v16@0:8", noop0),
        m!("endGrouping", "v16@0:8", noop0),
        m!("runAnimationGroup:", "v24@0:8@?16", anim_run_group),
        m!("runAnimationGroup:completionHandler:", "v32@0:8@?16@?24", anim_run_group_comp),
    ],
});

pub static NSANIMCTX_INST_METHODS: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        m!("duration", "d16@0:8", ret_zero_f64),
        m!("setDuration:", "v24@0:8d16", noop_f64),
        m!("allowsImplicitAnimation", "c16@0:8", ret_no),
        m!("setAllowsImplicitAnimation:", "v20@0:8c16", noop1),
    ],
});

pub static NSTRACKINGAREA_INST_METHODS: Shared<List<5>> = Shared(List {
    entsize: 24,
    count: 5,
    entries: [
        m!("initWithRect:options:owner:userInfo:", "@72@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16Q48@56@64", ret_self_many),
        m!("rect", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", zero_rect),
        m!("options", "Q16@0:8", ret_zero_i64),
        m!("owner", "@16@0:8", ret_nil),
        m!("userInfo", "@16@0:8", ret_nil),
    ],
});

pub static NSWINCTRL_INST_METHODS: Shared<List<5>> = Shared(List {
    entsize: 24,
    count: 5,
    entries: [
        m!("initWithWindow:", "@24@0:8@16", wc_init_window),
        m!("window", "@16@0:8", wc_window),
        m!("setWindow:", "v24@0:8@16", wc_set_window),
        m!("showWindow:", "v24@0:8@16", noop1),
        m!("close", "v16@0:8", noop0),
    ],
});

pub static NSVIEWCTRL_INST_METHODS: Shared<List<10>> = Shared(List {
    entsize: 24,
    count: 10,
    entries: [
        m!("initWithNibName:bundle:", "@32@0:8@16@24", ret_self_2),
        m!("view", "@16@0:8", wc_window),
        m!("setView:", "v24@0:8@16", wc_set_window),
        m!("loadView", "v16@0:8", noop0),
        m!("viewDidLoad", "v16@0:8", noop0),
        m!("title", "@16@0:8", ret_nil),
        m!("setTitle:", "v24@0:8@16", noop1),
        m!("parentViewController", "@16@0:8", ret_nil),
        m!("childViewControllers", "@16@0:8", ret_empty_array),
        m!("removeFromParentViewController", "v16@0:8", noop0),
    ],
});

pub static NSTOOLBAR_INST_METHODS: Shared<List<12>> = Shared(List {
    entsize: 24,
    count: 12,
    entries: [
        m!("initWithIdentifier:", "@24@0:8@16", ret_self_1),
        m!("delegate", "@16@0:8", ret_nil),
        m!("setDelegate:", "v24@0:8@16", noop1),
        m!("displayMode", "Q16@0:8", ret_zero_i64),
        m!("setDisplayMode:", "v24@0:8Q16", noop1),
        m!("sizeMode", "Q16@0:8", ret_zero_i64),
        m!("setSizeMode:", "v24@0:8Q16", noop1),
        m!("isVisible", "c16@0:8", ret_no),
        m!("setVisible:", "v20@0:8c16", noop1),
        m!("setAllowsUserCustomization:", "v20@0:8c16", noop1),
        m!("setAutosavesConfiguration:", "v20@0:8c16", noop1),
        m!("setShowsBaselineSeparator:", "v20@0:8c16", noop1),
    ],
});
