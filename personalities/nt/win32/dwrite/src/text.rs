//! DirectWrite text objects (`IDWriteTypography`, `IDWriteTextFormat`,
//! `IDWriteTextLayout`, `IDWriteInlineObject`) and `ComputeGlyphOrigins`:
//! thin COM glue over `poly_dwrite::layout`.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ffi::c_void;

use poly_dwrite::face::{Cmap, FaceInfo, advance};
use poly_dwrite::layout::{
    self, CharMeasurement, ClusterMetrics, FontFeature, GlyphProvider, HitTestMetrics, LayoutResult, LineMetrics,
    OverhangMetrics, TextFormatData, TextMetrics, TextRange, Trimming, Typography,
};
use poly_dwrite::model;
use poly_dwrite::sfnt::Sfnt;
use poly_win32_gui::SpinLock;

use crate::abi::*;
use crate::coll::{CollData, collection_of, new_collection};
use crate::com::*;
use crate::strings::wstr;

unsafe extern "system" fn qi(this: *mut c_void, riid: *mut c_void, out: *mut c_void) -> HRESULT {
    // SAFETY: forwarded unchanged.
    unsafe { query_interface(this, riid, out) }
}

fn unpack_range(bits: u64) -> TextRange {
    TextRange { start_position: bits as u32, length: (bits >> 32) as u32 }
}

unsafe fn copy_wstr_out(src: &[u16], buf: *mut c_void, cap: u32) -> HRESULT {
    let out = buf as *mut u16;
    if out.is_null() || cap == 0 {
        return E_INSUFFICIENT_BUFFER;
    }
    let n = src.len().min(cap as usize - 1);
    // SAFETY: caller provides `cap` UTF-16 code units.
    unsafe {
        for (i, &c) in src[..n].iter().enumerate() {
            *out.add(i) = c;
        }
        *out.add(n) = 0;
    }
    if src.len() < cap as usize { S_OK } else { E_INSUFFICIENT_BUFFER }
}

// ----- IDWriteTypography

#[repr(C)]
struct TypographyObj {
    head: Head,
    data: SpinLock<Typography>,
}

static TYPO_IIDS: [GUID; 1] = [IID_IDWriteTypography];

static TYPO_VTBL: IDWriteTypographyVtbl = IDWriteTypographyVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    AddFontFeature: typo_add_feature,
    GetFontFeatureCount: typo_count,
    GetFontFeature: typo_get_feature,
};

unsafe extern "system" fn typo_add_feature(this: *mut c_void, feature_bits: u64) -> HRESULT {
    // SAFETY: our typography object.
    unsafe {
        let f = FontFeature { name_tag: feature_bits as u32, parameter: (feature_bits >> 32) as u32 };
        (*(this as *const TypographyObj)).data.with(|t| t.add_feature(f));
    }
    S_OK
}

unsafe extern "system" fn typo_count(this: *mut c_void) -> u32 {
    // SAFETY: our typography object.
    unsafe { (*(this as *const TypographyObj)).data.with(|t| t.feature_count()) }
}

unsafe extern "system" fn typo_get_feature(this: *mut c_void, index: u32, out: *mut c_void) -> HRESULT {
    // SAFETY: our typography object; output writable.
    unsafe {
        if out.is_null() {
            return E_INVALIDARG;
        }
        match (*(this as *const TypographyObj)).data.with(|t| t.feature(index)) {
            Some(f) => {
                put_val(out, f);
                S_OK
            }
            None => E_INVALIDARG,
        }
    }
}

pub unsafe extern "system" fn create_typography(_this: *mut c_void, out: *mut c_void) -> HRESULT {
    // SAFETY: output writable.
    unsafe {
        put::<c_void>(out, core::ptr::null_mut());
        if out.is_null() {
            return E_INVALIDARG;
        }
        put(
            out,
            into_raw(TypographyObj {
                head: Head::new(&TYPO_VTBL as *const _ as *const c_void, drop_box::<TypographyObj>, &TYPO_IIDS),
                data: SpinLock::new(Typography::new()),
            }),
        );
    }
    S_OK
}

// ----- IDWriteInlineObject (ellipsis trimming sign)

#[repr(C)]
struct InlineEllipsisObj {
    head: Head,
    em_size: f32,
}

static INLINE_IIDS: [GUID; 1] = [IID_IDWriteInlineObject];

static INLINE_VTBL: IDWriteInlineObjectVtbl = IDWriteInlineObjectVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    Draw: inline_draw,
    GetMetrics: inline_metrics,
    GetOverhangMetrics: inline_overhangs,
    GetBreakConditions: inline_break,
};

unsafe extern "system" fn inline_draw(
    _this: *mut c_void,
    _ctx: *mut c_void,
    _renderer: *mut c_void,
    _ox: f32,
    _oy: f32,
    _sideways: i32,
    _rtl: i32,
    _effect: *mut c_void,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn inline_metrics(this: *mut c_void, out: *mut c_void) -> HRESULT {
    // SAFETY: our inline object; output is `DWRITE_INLINE_OBJECT_METRICS` (16 bytes).
    unsafe {
        if out.is_null() {
            return E_INVALIDARG;
        }
        let em = (*(this as *const InlineEllipsisObj)).em_size;
        let p = out as *mut f32;
        *p = em * 0.9; // width
        *p.add(1) = em * 1.1; // height
        *p.add(2) = em * 0.85; // baseline
        *(p.add(3) as *mut i32) = 0; // supportsSideways
    }
    S_OK
}

unsafe extern "system" fn inline_overhangs(_this: *mut c_void, out: *mut c_void) -> HRESULT {
    // SAFETY: output is `DWRITE_OVERHANG_METRICS` (16 bytes).
    unsafe {
        if out.is_null() {
            return E_INVALIDARG;
        }
        put_val(out, OverhangMetrics::default());
    }
    S_OK
}

unsafe extern "system" fn inline_break(_this: *mut c_void, before: *mut c_void, after: *mut c_void) -> HRESULT {
    // SAFETY: outputs are `DWRITE_BREAK_CONDITION` (u32).
    unsafe {
        put_val(before, 0u32); // NEUTRAL
        put_val(after, 0u32);
    }
    S_OK
}

pub unsafe extern "system" fn create_ellipsis_trimming_sign(
    _this: *mut c_void,
    format: *mut c_void,
    out: *mut c_void,
) -> HRESULT {
    // SAFETY: output writable; `format` is an `IDWriteTextFormat`.
    unsafe {
        put::<c_void>(out, core::ptr::null_mut());
        if out.is_null() || format.is_null() {
            return E_INVALIDARG;
        }
        let fv = vtbl::<IDWriteTextFormatVtbl>(format);
        let em = (fv.GetFontSize)(format);
        put(
            out,
            into_raw(InlineEllipsisObj {
                head: Head::new(&INLINE_VTBL as *const _ as *const c_void, drop_box::<InlineEllipsisObj>, &INLINE_IIDS),
                em_size: if em > 0.0 { em } else { 12.0 },
            }),
        );
    }
    S_OK
}

// ----- Shared format state

struct FormatState {
    fmt: TextFormatData,
    collection: *mut c_void,
    trimming_sign: *mut c_void,
}

// SAFETY: `collection` and `trimming_sign` are refcounted COM objects.
unsafe impl Send for FormatState {}

impl Drop for FormatState {
    fn drop(&mut self) {
        // SAFETY: releasing our owned COM references.
        unsafe {
            com_release(self.collection);
            com_release(self.trimming_sign);
        }
    }
}

#[repr(C)]
struct TextFormatObj {
    head: Head,
    factory: *mut c_void,
    state: SpinLock<FormatState>,
}

static FORMAT_IIDS: [GUID; 1] = [IID_IDWriteTextFormat];

static FORMAT_VTBL: IDWriteTextFormatVtbl = IDWriteTextFormatVtbl {
    QueryInterface: qi,
    AddRef: add_ref,
    Release: release,
    SetTextAlignment: fmt_set_text_align,
    SetParagraphAlignment: fmt_set_para_align,
    SetWordWrapping: fmt_set_wrap,
    SetReadingDirection: fmt_set_reading,
    SetFlowDirection: fmt_set_flow,
    SetIncrementalTabStop: fmt_set_tab,
    SetTrimming: fmt_set_trimming,
    SetLineSpacing: fmt_set_line_spacing,
    GetTextAlignment: fmt_get_text_align,
    GetParagraphAlignment: fmt_get_para_align,
    GetWordWrapping: fmt_get_wrap,
    GetReadingDirection: fmt_get_reading,
    GetFlowDirection: fmt_get_flow,
    GetIncrementalTabStop: fmt_get_tab,
    GetTrimming: fmt_get_trimming,
    GetLineSpacing: fmt_get_line_spacing,
    GetFontCollection: fmt_get_coll,
    GetFontFamilyNameLength: fmt_get_family_len,
    GetFontFamilyName: fmt_get_family_name,
    GetFontWeight: fmt_get_weight,
    GetFontStyle: fmt_get_style,
    GetFontStretch: fmt_get_stretch,
    GetFontSize: fmt_get_size,
    GetLocaleNameLength: fmt_get_locale_len,
    GetLocaleName: fmt_get_locale_name,
};

unsafe fn fmt_dtor(h: *mut Head) {
    // SAFETY: last reference to `TextFormatObj`.
    unsafe {
        let f = &*(h as *const TextFormatObj);
        com_release(f.factory);
        drop_box::<TextFormatObj>(h);
    }
}

unsafe fn with_fmt_state<R>(this: *mut c_void, f: impl FnOnce(&mut FormatState) -> R) -> R {
    // SAFETY: first word distinguishes our `TextFormatObj` from `TextLayoutObj`.
    unsafe {
        let vt = *(this as *const *const c_void);
        if vt == &LAYOUT_VTBL as *const _ as *const c_void {
            let l = &*(this as *const TextLayoutObj);
            l.state.with(|s| {
                let r = f(&mut s.base);
                s.cached = None;
                r
            })
        } else {
            (*(this as *const TextFormatObj)).state.with(f)
        }
    }
}

unsafe fn read_fmt_state<R>(this: *mut c_void, f: impl FnOnce(&FormatState) -> R) -> R {
    // SAFETY: same as `with_fmt_state`.
    unsafe {
        let vt = *(this as *const *const c_void);
        if vt == &LAYOUT_VTBL as *const _ as *const c_void {
            (*(this as *const TextLayoutObj)).state.with(|s| f(&s.base))
        } else {
            (*(this as *const TextFormatObj)).state.with(|s| f(s))
        }
    }
}

unsafe extern "system" fn fmt_set_text_align(this: *mut c_void, v: u32) -> HRESULT {
    // SAFETY: our format or layout object.
    if unsafe { with_fmt_state(this, |s| s.fmt.set_text_alignment(v)) } { S_OK } else { E_INVALIDARG }
}
unsafe extern "system" fn fmt_set_para_align(this: *mut c_void, v: u32) -> HRESULT {
    // SAFETY: our format or layout object.
    if unsafe { with_fmt_state(this, |s| s.fmt.set_paragraph_alignment(v)) } { S_OK } else { E_INVALIDARG }
}
unsafe extern "system" fn fmt_set_wrap(this: *mut c_void, v: u32) -> HRESULT {
    // SAFETY: our format or layout object.
    if unsafe { with_fmt_state(this, |s| s.fmt.set_word_wrapping(v)) } { S_OK } else { E_INVALIDARG }
}
unsafe extern "system" fn fmt_set_reading(this: *mut c_void, v: u32) -> HRESULT {
    // SAFETY: our format or layout object.
    if unsafe { with_fmt_state(this, |s| s.fmt.set_reading_direction(v)) } { S_OK } else { E_INVALIDARG }
}
unsafe extern "system" fn fmt_set_flow(this: *mut c_void, v: u32) -> HRESULT {
    // SAFETY: our format or layout object.
    if unsafe { with_fmt_state(this, |s| s.fmt.set_flow_direction(v)) } { S_OK } else { E_INVALIDARG }
}
unsafe extern "system" fn fmt_set_tab(this: *mut c_void, v: f32) -> HRESULT {
    // SAFETY: our format or layout object.
    if unsafe { with_fmt_state(this, |s| s.fmt.set_incremental_tab_stop(v)) } { S_OK } else { E_INVALIDARG }
}
unsafe extern "system" fn fmt_set_trimming(this: *mut c_void, opts: *const c_void, sign: *mut c_void) -> HRESULT {
    // SAFETY: our format or layout object; `opts` is `DWRITE_TRIMMING`.
    unsafe {
        if opts.is_null() {
            return E_INVALIDARG;
        }
        let t = *(opts as *const Trimming);
        let ok = with_fmt_state(this, |s| {
            if !s.fmt.set_trimming(t) {
                return false;
            }
            com_add_ref(sign);
            let old = core::mem::replace(&mut s.trimming_sign, sign);
            com_release(old);
            true
        });
        if ok { S_OK } else { E_INVALIDARG }
    }
}
unsafe extern "system" fn fmt_set_line_spacing(this: *mut c_void, method: u32, spacing: f32, base: f32) -> HRESULT {
    // SAFETY: our format or layout object.
    if unsafe { with_fmt_state(this, |s| s.fmt.set_line_spacing(method, spacing, base)) } { S_OK } else { E_INVALIDARG }
}
unsafe extern "system" fn fmt_get_text_align(this: *mut c_void) -> u32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.text_alignment) }
}
unsafe extern "system" fn fmt_get_para_align(this: *mut c_void) -> u32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.paragraph_alignment) }
}
unsafe extern "system" fn fmt_get_wrap(this: *mut c_void) -> u32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.word_wrapping) }
}
unsafe extern "system" fn fmt_get_reading(this: *mut c_void) -> u32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.reading_direction) }
}
unsafe extern "system" fn fmt_get_flow(this: *mut c_void) -> u32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.flow_direction) }
}
unsafe extern "system" fn fmt_get_tab(this: *mut c_void) -> f32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.incremental_tab_stop) }
}
unsafe extern "system" fn fmt_get_trimming(this: *mut c_void, opts: *mut c_void, sign: *mut c_void) -> HRESULT {
    // SAFETY: our format or layout object; outputs writable.
    unsafe {
        read_fmt_state(this, |s| {
            put_val(opts, s.fmt.trimming);
            if !sign.is_null() {
                com_add_ref(s.trimming_sign);
                put(sign, s.trimming_sign);
            }
        });
    }
    S_OK
}
unsafe extern "system" fn fmt_get_line_spacing(
    this: *mut c_void,
    method: *mut c_void,
    spacing: *mut c_void,
    base: *mut c_void,
) -> HRESULT {
    // SAFETY: our format or layout object; outputs writable.
    unsafe {
        read_fmt_state(this, |s| {
            put_val(method, s.fmt.line_spacing_method);
            put_val(spacing, s.fmt.line_spacing);
            put_val(base, s.fmt.baseline);
        });
    }
    S_OK
}
unsafe extern "system" fn fmt_get_coll(this: *mut c_void, out: *mut c_void) -> HRESULT {
    // SAFETY: our format or layout object; output writable.
    unsafe {
        put::<c_void>(out, core::ptr::null_mut());
        let c = read_fmt_state(this, |s| {
            com_add_ref(s.collection);
            s.collection
        });
        put(out, c);
    }
    S_OK
}
unsafe extern "system" fn fmt_get_family_len(this: *mut c_void) -> u32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.font_family.len() as u32) }
}
unsafe extern "system" fn fmt_get_family_name(this: *mut c_void, buf: *mut c_void, cap: u32) -> HRESULT {
    // SAFETY: our format or layout object; output writable.
    unsafe {
        let name = read_fmt_state(this, |s| s.fmt.font_family.clone());
        copy_wstr_out(&name, buf, cap)
    }
}
unsafe extern "system" fn fmt_get_weight(this: *mut c_void) -> u32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.font_weight) }
}
unsafe extern "system" fn fmt_get_style(this: *mut c_void) -> u32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.font_style) }
}
unsafe extern "system" fn fmt_get_stretch(this: *mut c_void) -> u32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.font_stretch) }
}
unsafe extern "system" fn fmt_get_size(this: *mut c_void) -> f32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.font_size) }
}
unsafe extern "system" fn fmt_get_locale_len(this: *mut c_void) -> u32 {
    // SAFETY: our format or layout object.
    unsafe { read_fmt_state(this, |s| s.fmt.locale_name.len() as u32) }
}
unsafe extern "system" fn fmt_get_locale_name(this: *mut c_void, buf: *mut c_void, cap: u32) -> HRESULT {
    // SAFETY: our format or layout object; output writable.
    unsafe {
        let loc = read_fmt_state(this, |s| s.fmt.locale_name.clone());
        copy_wstr_out(&loc, buf, cap)
    }
}

#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn create_text_format(
    this: *mut c_void,
    family: *mut c_void,
    collection: *mut c_void,
    weight: u32,
    style: u32,
    stretch: u32,
    size: f32,
    locale: *mut c_void,
    out: *mut c_void,
) -> HRESULT {
    // SAFETY: caller's NUL-terminated strings and output pointer.
    unsafe {
        put::<c_void>(out, core::ptr::null_mut());
        if out.is_null() || family.is_null() || locale.is_null() {
            return E_INVALIDARG;
        }
        let fam = wstr(family as *const u16).to_vec();
        let loc = wstr(locale as *const u16).to_vec();
        let Some(fmt) = TextFormatData::new(fam, weight, style, stretch, size, loc) else {
            return E_INVALIDARG;
        };
        let coll = if collection.is_null() {
            new_collection(this, crate::system::system_data())
        } else {
            com_add_ref(collection);
            collection
        };
        com_add_ref(this);
        put(
            out,
            into_raw(TextFormatObj {
                head: Head::new(&FORMAT_VTBL as *const _ as *const c_void, fmt_dtor, &FORMAT_IIDS),
                factory: this,
                state: SpinLock::new(FormatState { fmt, collection: coll, trimming_sign: core::ptr::null_mut() }),
            }),
        );
    }
    S_OK
}

// ----- IDWriteTextLayout

#[derive(Clone)]
enum RangeAttr {
    Collection(*mut c_void),
    Family(Vec<u16>),
    Weight(u32),
    Style(u32),
    Stretch(u32),
    Size(f32),
    Underline(bool),
    Strikethrough(bool),
    Effect(*mut c_void),
    Inline(*mut c_void),
    Typography(*mut c_void),
    Locale(Vec<u16>),
}

// SAFETY: embedded COM pointers are refcounted and kept alive until replaced/dropped.
unsafe impl Send for RangeAttr {}

struct RangeEntry {
    range: TextRange,
    attr: RangeAttr,
}

impl Drop for RangeEntry {
    fn drop(&mut self) {
        // SAFETY: releasing owned COM references.
        unsafe {
            match self.attr {
                RangeAttr::Collection(p) | RangeAttr::Effect(p) | RangeAttr::Inline(p) | RangeAttr::Typography(p) => {
                    com_release(p);
                }
                _ => {}
            }
        }
    }
}

/// Resolved font face kept for the lifetime of a layout pass.
#[derive(Clone)]
struct ResolvedFace {
    data: Arc<CollData>,
    entry_idx: usize,
    sims: u32,
    bytes: Arc<Vec<u8>>,
    info: Arc<FaceInfo>,
    em_size: f32,
    underline: bool,
    strikethrough: bool,
    effect: *mut c_void,
}

// SAFETY: `effect` is a refcounted COM pointer read only during Draw.
unsafe impl Send for ResolvedFace {}

struct LayoutState {
    base: FormatState,
    text: Vec<u16>,
    max_width: f32,
    max_height: f32,
    ranges: Vec<RangeEntry>,
    cached: Option<(LayoutResult, Vec<ResolvedFace>)>,
}

struct ResolvedProps {
    family: Vec<u16>,
    coll: *mut c_void,
    weight: u32,
    style: u32,
    stretch: u32,
    size: f32,
    underline: bool,
    strike: bool,
    effect: *mut c_void,
    locale: Vec<u16>,
}

impl LayoutState {
    fn resolve_props_at(&self, pos: u32) -> ResolvedProps {
        let mut family = self.base.fmt.font_family.clone();
        let mut coll = self.base.collection;
        let mut weight = self.base.fmt.font_weight;
        let mut style = self.base.fmt.font_style;
        let mut stretch = self.base.fmt.font_stretch;
        let mut size = self.base.fmt.font_size;
        let mut underline = false;
        let mut strike = false;
        let mut effect = core::ptr::null_mut();
        let mut locale = self.base.fmt.locale_name.clone();
        for e in &self.ranges {
            if e.range.contains(pos) {
                match &e.attr {
                    RangeAttr::Collection(p) => coll = *p,
                    RangeAttr::Family(v) => family = v.clone(),
                    RangeAttr::Weight(w) => weight = *w,
                    RangeAttr::Style(s) => style = *s,
                    RangeAttr::Stretch(st) => stretch = *st,
                    RangeAttr::Size(sz) => size = *sz,
                    RangeAttr::Underline(u) => underline = *u,
                    RangeAttr::Strikethrough(st) => strike = *st,
                    RangeAttr::Effect(p) => effect = *p,
                    RangeAttr::Locale(v) => locale = v.clone(),
                    RangeAttr::Inline(_) | RangeAttr::Typography(_) => {}
                }
            }
        }
        ResolvedProps { family, coll, weight, style, stretch, size, underline, strike, effect, locale }
    }

    fn resolve_face(&self, pos: u32) -> (Option<ResolvedFace>, f32, bool, bool, *mut c_void) {
        let p = self.resolve_props_at(pos);
        // SAFETY: `p.coll` is either null or a live collection.
        let data = unsafe { collection_of(p.coll).map(|c| c.data.clone()).unwrap_or_else(crate::system::system_data) };
        let fi = model::find_family(&data.families, &p.family)
            .or_else(|| if data.families.is_empty() { None } else { Some(0) });
        let Some(fi) = fi else {
            return (None, p.size, p.underline, p.strike, p.effect);
        };
        let Some(desc) = model::first_matching(&data.entries, &data.families[fi], p.weight, p.stretch, p.style) else {
            return (None, p.size, p.underline, p.strike, p.effect);
        };
        let info = data.entries[desc.entry].info.clone();
        let Ok(bytes) = data.srcs[desc.entry].bytes() else {
            return (None, p.size, p.underline, p.strike, p.effect);
        };
        (
            Some(ResolvedFace {
                data,
                entry_idx: desc.entry,
                sims: desc.simulations,
                bytes,
                info,
                em_size: p.size,
                underline: p.underline,
                strikethrough: p.strike,
                effect: p.effect,
            }),
            p.size,
            p.underline,
            p.strike,
            p.effect,
        )
    }

    fn ensure_layout(&mut self) -> (&LayoutResult, &[ResolvedFace]) {
        if self.cached.is_none() {
            let mut styles: Vec<ResolvedFace> = Vec::new();
            struct DynamicProvider<'a> {
                state: &'a LayoutState,
                styles: core::cell::RefCell<&'a mut Vec<ResolvedFace>>,
            }
            impl GlyphProvider for DynamicProvider<'_> {
                fn measure_char(&self, text_pos: u32, code_point: u32) -> CharMeasurement {
                    let (rf, em, ul, st, _eff) = self.state.resolve_face(text_pos);
                    if let Some(rf) = rf {
                        let idx = {
                            let mut sv = self.styles.borrow_mut();
                            if let Some(i) = sv.iter().position(|x| {
                                x.entry_idx == rf.entry_idx
                                    && x.sims == rf.sims
                                    && (x.em_size - rf.em_size).abs() < 1e-4
                                    && x.underline == rf.underline
                                    && x.strikethrough == rf.strikethrough
                                    && x.effect == rf.effect
                            }) {
                                i
                            } else {
                                let i = sv.len();
                                sv.push(rf.clone());
                                i
                            }
                        };
                        let upem = f32::from(rf.info.metrics.design_units_per_em.max(1));
                        let scale = em / upem;
                        let entry = &rf.data.entries[rf.entry_idx];
                        let (gid, adv) = match Sfnt::parse(&rf.bytes, entry.index) {
                            Some(sf) => {
                                let g = Cmap::of(&sf).glyph(code_point);
                                let a = if code_point == 0x0D || code_point == 0x0A {
                                    0.0
                                } else {
                                    f32::from(advance(&sf, g)) * scale
                                };
                                (g, a)
                            }
                            None => (0, if code_point == 0x0D || code_point == 0x0A { 0.0 } else { em * 0.6 }),
                        };
                        CharMeasurement {
                            style_id: idx,
                            glyph_id: gid,
                            advance: adv,
                            em_size: em,
                            ascent: f32::from(rf.info.metrics.ascent) * scale,
                            descent: f32::from(rf.info.metrics.descent) * scale,
                            line_gap: f32::from(rf.info.metrics.line_gap) * scale,
                            underline: ul,
                            strikethrough: st,
                        }
                    } else {
                        let fb = layout::FallbackProvider { em_size: em };
                        let mut m = fb.measure_char(text_pos, code_point);
                        m.style_id = usize::MAX;
                        m.underline = ul;
                        m.strikethrough = st;
                        m
                    }
                }
            }
            let prov = DynamicProvider { state: self, styles: core::cell::RefCell::new(&mut styles) };
            let res = layout::layout_text(&self.text, &self.base.fmt, self.max_width, self.max_height, &prov);
            self.cached = Some((res, styles));
        }
        let (r, s) = self.cached.as_ref().unwrap();
        (r, s)
    }
}

#[repr(C)]
struct TextLayoutObj {
    head: Head,
    factory: *mut c_void,
    state: SpinLock<LayoutState>,
}

static LAYOUT_IIDS: [GUID; 2] = [IID_IDWriteTextLayout, IID_IDWriteTextFormat];

static LAYOUT_VTBL: IDWriteTextLayoutVtbl = IDWriteTextLayoutVtbl {
    base: FORMAT_VTBL,
    SetMaxWidth: lay_set_max_width,
    SetMaxHeight: lay_set_max_height,
    SetFontCollection: lay_set_coll,
    SetFontFamilyName: lay_set_family,
    SetFontWeight: lay_set_weight,
    SetFontStyle: lay_set_style,
    SetFontStretch: lay_set_stretch,
    SetFontSize: lay_set_size,
    SetUnderline: lay_set_underline,
    SetStrikethrough: lay_set_strike,
    SetDrawingEffect: lay_set_effect,
    SetInlineObject: lay_set_inline,
    SetTypography: lay_set_typo,
    SetLocaleName: lay_set_locale,
    GetMaxWidth: lay_get_max_width,
    GetMaxHeight: lay_get_max_height,
    GetFontCollection: lay_get_coll,
    GetFontFamilyNameLength: lay_get_family_len,
    GetFontFamilyName: lay_get_family_name,
    GetFontWeight: lay_get_weight,
    GetFontStyle: lay_get_style,
    GetFontStretch: lay_get_stretch,
    GetFontSize: lay_get_size,
    GetUnderline: lay_get_underline,
    GetStrikethrough: lay_get_strike,
    GetDrawingEffect: lay_get_effect,
    GetInlineObject: lay_get_inline,
    GetTypography: lay_get_typo,
    GetLocaleNameLength: lay_get_locale_len,
    GetLocaleName: lay_get_locale_name,
    Draw: lay_draw,
    GetLineMetrics: lay_get_line_metrics,
    GetMetrics: lay_get_metrics,
    GetOverhangMetrics: lay_get_overhang_metrics,
    GetClusterMetrics: lay_get_cluster_metrics,
    DetermineMinWidth: lay_determine_min_width,
    HitTestPoint: lay_hit_test_point,
    HitTestTextPosition: lay_hit_test_pos,
    HitTestTextRange: lay_hit_test_range,
};

unsafe fn layout_dtor(h: *mut Head) {
    // SAFETY: last reference to `TextLayoutObj`.
    unsafe {
        let l = &*(h as *const TextLayoutObj);
        com_release(l.factory);
        drop_box::<TextLayoutObj>(h);
    }
}

unsafe fn lay<'a>(this: *mut c_void) -> &'a TextLayoutObj {
    // SAFETY: our layout object.
    unsafe { &*(this as *const TextLayoutObj) }
}

unsafe fn push_range(this: *mut c_void, range_bits: u64, attr: RangeAttr) {
    // SAFETY: our layout object.
    unsafe {
        let r = unpack_range(range_bits);
        lay(this).state.with(|s| {
            s.ranges.push(RangeEntry { range: r, attr });
            s.cached = None;
        });
    }
}

unsafe extern "system" fn lay_set_max_width(this: *mut c_void, w: f32) -> HRESULT {
    if w.is_nan() || w < 0.0 {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object.
    unsafe {
        lay(this).state.with(|s| {
            s.max_width = w;
            s.cached = None;
        });
    }
    S_OK
}
unsafe extern "system" fn lay_set_max_height(this: *mut c_void, h: f32) -> HRESULT {
    if h.is_nan() || h < 0.0 {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object.
    unsafe {
        lay(this).state.with(|s| {
            s.max_height = h;
            s.cached = None;
        });
    }
    S_OK
}
unsafe extern "system" fn lay_set_coll(this: *mut c_void, coll: *mut c_void, range: u64) -> HRESULT {
    // SAFETY: refcount owned by `RangeEntry`.
    unsafe {
        com_add_ref(coll);
        push_range(this, range, RangeAttr::Collection(coll));
    }
    S_OK
}
unsafe extern "system" fn lay_set_family(this: *mut c_void, name: *const u16, range: u64) -> HRESULT {
    if name.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller passes NUL-terminated UTF-16 string.
    unsafe { push_range(this, range, RangeAttr::Family(wstr(name).to_vec())) };
    S_OK
}
unsafe extern "system" fn lay_set_weight(this: *mut c_void, w: u32, range: u64) -> HRESULT {
    if !(1..=999).contains(&w) {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object.
    unsafe { push_range(this, range, RangeAttr::Weight(w)) };
    S_OK
}
unsafe extern "system" fn lay_set_style(this: *mut c_void, st: u32, range: u64) -> HRESULT {
    if st > 2 {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object.
    unsafe { push_range(this, range, RangeAttr::Style(st)) };
    S_OK
}
unsafe extern "system" fn lay_set_stretch(this: *mut c_void, st: u32, range: u64) -> HRESULT {
    if !(1..=9).contains(&st) {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object.
    unsafe { push_range(this, range, RangeAttr::Stretch(st)) };
    S_OK
}
unsafe extern "system" fn lay_set_size(this: *mut c_void, sz: f32, range: u64) -> HRESULT {
    if sz.is_nan() || sz <= 0.0 {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object.
    unsafe { push_range(this, range, RangeAttr::Size(sz)) };
    S_OK
}
unsafe extern "system" fn lay_set_underline(this: *mut c_void, u: i32, range: u64) -> HRESULT {
    // SAFETY: our layout object.
    unsafe { push_range(this, range, RangeAttr::Underline(u != 0)) };
    S_OK
}
unsafe extern "system" fn lay_set_strike(this: *mut c_void, st: i32, range: u64) -> HRESULT {
    // SAFETY: our layout object.
    unsafe { push_range(this, range, RangeAttr::Strikethrough(st != 0)) };
    S_OK
}
unsafe extern "system" fn lay_set_effect(this: *mut c_void, eff: *mut c_void, range: u64) -> HRESULT {
    // SAFETY: refcount owned by `RangeEntry`.
    unsafe {
        com_add_ref(eff);
        push_range(this, range, RangeAttr::Effect(eff));
    }
    S_OK
}
unsafe extern "system" fn lay_set_inline(this: *mut c_void, obj: *mut c_void, range: u64) -> HRESULT {
    // SAFETY: refcount owned by `RangeEntry`.
    unsafe {
        com_add_ref(obj);
        push_range(this, range, RangeAttr::Inline(obj));
    }
    S_OK
}
unsafe extern "system" fn lay_set_typo(this: *mut c_void, typo: *mut c_void, range: u64) -> HRESULT {
    // SAFETY: refcount owned by `RangeEntry`.
    unsafe {
        com_add_ref(typo);
        push_range(this, range, RangeAttr::Typography(typo));
    }
    S_OK
}
unsafe extern "system" fn lay_set_locale(this: *mut c_void, loc: *const u16, range: u64) -> HRESULT {
    if loc.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller passes NUL-terminated UTF-16 string.
    unsafe { push_range(this, range, RangeAttr::Locale(wstr(loc).to_vec())) };
    S_OK
}

unsafe extern "system" fn lay_get_max_width(this: *mut c_void) -> f32 {
    // SAFETY: our layout object.
    unsafe { lay(this).state.with(|s| s.max_width) }
}
unsafe extern "system" fn lay_get_max_height(this: *mut c_void) -> f32 {
    // SAFETY: our layout object.
    unsafe { lay(this).state.with(|s| s.max_height) }
}

unsafe fn write_full_range(out: *mut c_void, text_len: usize, pos: u32) {
    if !out.is_null() {
        let len = (text_len as u32).saturating_sub(pos);
        // SAFETY: caller passes a `DWRITE_TEXT_RANGE`.
        unsafe { put_val(out, TextRange { start_position: pos, length: len.max(1) }) };
    }
}

unsafe extern "system" fn lay_get_coll(this: *mut c_void, pos: u32, out: *mut c_void, range: *mut c_void) -> HRESULT {
    // SAFETY: our layout object; outputs writable.
    unsafe {
        put::<c_void>(out, core::ptr::null_mut());
        let (c, len) = lay(this).state.with(|s| {
            let p = s.resolve_props_at(pos);
            com_add_ref(p.coll);
            (p.coll, s.text.len())
        });
        put(out, c);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_family_len(
    this: *mut c_void,
    pos: u32,
    out: *mut c_void,
    range: *mut c_void,
) -> HRESULT {
    // SAFETY: our layout object; outputs writable.
    unsafe {
        let (n, len) = lay(this).state.with(|s| (s.resolve_props_at(pos).family.len() as u32, s.text.len()));
        put_val(out, n);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_family_name(
    this: *mut c_void,
    pos: u32,
    buf: *mut c_void,
    cap: u32,
    range: *mut c_void,
) -> HRESULT {
    // SAFETY: our layout object; outputs writable.
    unsafe {
        let (name, len) = lay(this).state.with(|s| (s.resolve_props_at(pos).family, s.text.len()));
        write_full_range(range, len, pos);
        copy_wstr_out(&name, buf, cap)
    }
}
unsafe extern "system" fn lay_get_weight(this: *mut c_void, pos: u32, out: *mut c_void, range: *mut c_void) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        let (v, len) = lay(this).state.with(|s| (s.resolve_props_at(pos).weight, s.text.len()));
        put_val(out, v);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_style(this: *mut c_void, pos: u32, out: *mut c_void, range: *mut c_void) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        let (v, len) = lay(this).state.with(|s| (s.resolve_props_at(pos).style, s.text.len()));
        put_val(out, v);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_stretch(
    this: *mut c_void,
    pos: u32,
    out: *mut c_void,
    range: *mut c_void,
) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        let (v, len) = lay(this).state.with(|s| (s.resolve_props_at(pos).stretch, s.text.len()));
        put_val(out, v);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_size(this: *mut c_void, pos: u32, out: *mut c_void, range: *mut c_void) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        let (v, len) = lay(this).state.with(|s| (s.resolve_props_at(pos).size, s.text.len()));
        put_val(out, v);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_underline(
    this: *mut c_void,
    pos: u32,
    out: *mut c_void,
    range: *mut c_void,
) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        let (v, len) = lay(this).state.with(|s| (i32::from(s.resolve_props_at(pos).underline), s.text.len()));
        put_val(out, v);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_strike(this: *mut c_void, pos: u32, out: *mut c_void, range: *mut c_void) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        let (v, len) = lay(this).state.with(|s| (i32::from(s.resolve_props_at(pos).strike), s.text.len()));
        put_val(out, v);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_effect(this: *mut c_void, pos: u32, out: *mut c_void, range: *mut c_void) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        put::<c_void>(out, core::ptr::null_mut());
        let (p, len) = lay(this).state.with(|s| {
            let e = s.resolve_props_at(pos).effect;
            com_add_ref(e);
            (e, s.text.len())
        });
        put(out, p);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_inline(this: *mut c_void, pos: u32, out: *mut c_void, range: *mut c_void) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        put::<c_void>(out, core::ptr::null_mut());
        let (p, len) = lay(this).state.with(|s| {
            let mut found = core::ptr::null_mut();
            for e in &s.ranges {
                if e.range.contains(pos)
                    && let RangeAttr::Inline(obj) = e.attr
                {
                    found = obj;
                }
            }
            com_add_ref(found);
            (found, s.text.len())
        });
        put(out, p);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_typo(this: *mut c_void, pos: u32, out: *mut c_void, range: *mut c_void) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        put::<c_void>(out, core::ptr::null_mut());
        let (p, len) = lay(this).state.with(|s| {
            let mut found = core::ptr::null_mut();
            for e in &s.ranges {
                if e.range.contains(pos)
                    && let RangeAttr::Typography(obj) = e.attr
                {
                    found = obj;
                }
            }
            com_add_ref(found);
            (found, s.text.len())
        });
        put(out, p);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_locale_len(
    this: *mut c_void,
    pos: u32,
    out: *mut c_void,
    range: *mut c_void,
) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        let (n, len) = lay(this).state.with(|s| (s.resolve_props_at(pos).locale.len() as u32, s.text.len()));
        put_val(out, n);
        write_full_range(range, len, pos);
    }
    S_OK
}
unsafe extern "system" fn lay_get_locale_name(
    this: *mut c_void,
    pos: u32,
    buf: *mut c_void,
    cap: u32,
    range: *mut c_void,
) -> HRESULT {
    // SAFETY: our layout object.
    unsafe {
        let (loc, len) = lay(this).state.with(|s| (s.resolve_props_at(pos).locale, s.text.len()));
        write_full_range(range, len, pos);
        copy_wstr_out(&loc, buf, cap)
    }
}

/// `DWRITE_GLYPH_RUN` (`dwrite.h`).
#[repr(C)]
struct DrawGlyphRunArgs {
    font_face: *mut c_void,
    font_em_size: f32,
    glyph_count: u32,
    glyph_indices: *const u16,
    glyph_advances: *const f32,
    glyph_offsets: *const f32,
    is_sideways: i32,
    bidi_level: u32,
}

/// `DWRITE_GLYPH_RUN_DESCRIPTION` (`dwrite.h`).
#[repr(C)]
struct DrawGlyphRunDesc {
    locale_name: *const u16,
    string: *const u16,
    string_length: u32,
    cluster_map: *const u16,
    text_position: u32,
}

/// `DWRITE_UNDERLINE` (`dwrite.h`).
#[repr(C)]
struct DrawUnderline {
    width: f32,
    thickness: f32,
    offset: f32,
    run_height: f32,
    reading_direction: u32,
    flow_direction: u32,
    locale_name: *const u16,
    measuring_mode: u32,
}

/// `DWRITE_STRIKETHROUGH` (`dwrite.h`).
#[repr(C)]
struct DrawStrikethrough {
    width: f32,
    thickness: f32,
    offset: f32,
    reading_direction: u32,
    flow_direction: u32,
    locale_name: *const u16,
    measuring_mode: u32,
}

unsafe extern "system" fn lay_draw(
    this: *mut c_void,
    ctx: *mut c_void,
    renderer: *mut c_void,
    origin_x: f32,
    origin_y: f32,
) -> HRESULT {
    if renderer.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object; `renderer` is caller's `IDWriteTextRenderer`.
    unsafe {
        let l = lay(this);
        let (runs, styles, text, locale, reading, flow) = l.state.with(|s| {
            let (runs, styles) = {
                let (res, st) = s.ensure_layout();
                (res.runs.clone(), st.to_vec())
            };
            let mut loc = s.base.fmt.locale_name.clone();
            loc.push(0);
            (runs, styles, s.text.clone(), loc, s.base.fmt.reading_direction, s.base.fmt.flow_direction)
        });
        let rv = vtbl::<IDWriteTextRendererVtbl>(renderer);
        for run in &runs {
            if run.glyph_indices.is_empty() {
                continue;
            }
            let Some(style) = styles.get(run.style_id) else { continue };
            let entry = &style.data.entries[style.entry_idx];
            let Ok(face) = crate::face::get_face(l.factory, &style.data.srcs[style.entry_idx], entry, style.sims)
            else {
                continue;
            };
            let offsets_flat: Vec<f32> = run.glyph_offsets.iter().flat_map(|&(a, b)| [a, b]).collect();
            let gr = DrawGlyphRunArgs {
                font_face: face,
                font_em_size: run.em_size,
                glyph_count: run.glyph_indices.len() as u32,
                glyph_indices: run.glyph_indices.as_ptr(),
                glyph_advances: run.glyph_advances.as_ptr(),
                glyph_offsets: offsets_flat.as_ptr(),
                is_sideways: 0,
                bidi_level: 0,
            };
            let start = (run.text_position as usize).min(text.len());
            let end = (start + run.text_length as usize).min(text.len());
            let desc = DrawGlyphRunDesc {
                locale_name: locale.as_ptr(),
                string: text[start..end].as_ptr(),
                string_length: (end - start) as u32,
                cluster_map: core::ptr::null(),
                text_position: run.text_position,
            };
            let hr = (rv.DrawGlyphRun)(
                renderer,
                ctx,
                origin_x + run.baseline_x,
                origin_y + run.baseline_y,
                0, // DWRITE_MEASURING_MODE_NATURAL
                &gr as *const _ as *const c_void,
                &desc as *const _ as *const c_void,
                style.effect,
            );
            if run.underline && hr >= 0 {
                let upem = f32::from(style.info.metrics.design_units_per_em.max(1));
                let scale = run.em_size / upem;
                let ul = DrawUnderline {
                    width: run.width,
                    thickness: (f32::from(style.info.metrics.underline_thickness) * scale).max(1.0),
                    offset: -f32::from(style.info.metrics.underline_position) * scale,
                    run_height: run.line_height,
                    reading_direction: reading,
                    flow_direction: flow,
                    locale_name: locale.as_ptr(),
                    measuring_mode: 0,
                };
                let _ = (rv.DrawUnderline)(
                    renderer,
                    ctx,
                    origin_x + run.baseline_x,
                    origin_y + run.baseline_y,
                    &ul as *const _ as *const c_void,
                    style.effect,
                );
            }
            if run.strikethrough && hr >= 0 {
                let upem = f32::from(style.info.metrics.design_units_per_em.max(1));
                let scale = run.em_size / upem;
                let st = DrawStrikethrough {
                    width: run.width,
                    thickness: (f32::from(style.info.metrics.strikethrough_thickness) * scale).max(1.0),
                    offset: -f32::from(style.info.metrics.strikethrough_position) * scale,
                    reading_direction: reading,
                    flow_direction: flow,
                    locale_name: locale.as_ptr(),
                    measuring_mode: 0,
                };
                let _ = (rv.DrawStrikethrough)(
                    renderer,
                    ctx,
                    origin_x + run.baseline_x,
                    origin_y + run.baseline_y,
                    &st as *const _ as *const c_void,
                    style.effect,
                );
            }
            com_release(face);
            if hr < 0 {
                return hr;
            }
        }
    }
    S_OK
}

unsafe extern "system" fn lay_get_line_metrics(
    this: *mut c_void,
    buf: *mut c_void,
    max_count: u32,
    actual: *mut c_void,
) -> HRESULT {
    // SAFETY: our layout object; outputs writable.
    unsafe {
        let lines = lay(this).state.with(|s| s.ensure_layout().0.lines.clone());
        put_val(actual, lines.len() as u32);
        if buf.is_null() || (max_count as usize) < lines.len() {
            return E_INSUFFICIENT_BUFFER;
        }
        let dst = buf as *mut LineMetrics;
        for (i, lm) in lines.iter().enumerate() {
            *dst.add(i) = *lm;
        }
    }
    S_OK
}

unsafe extern "system" fn lay_get_metrics(this: *mut c_void, out: *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object; output writable.
    unsafe {
        let m: TextMetrics = lay(this).state.with(|s| s.ensure_layout().0.metrics);
        put_val(out, m);
    }
    S_OK
}

unsafe extern "system" fn lay_get_overhang_metrics(this: *mut c_void, out: *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object; output writable.
    unsafe {
        let o: OverhangMetrics = lay(this).state.with(|s| s.ensure_layout().0.overhangs);
        put_val(out, o);
    }
    S_OK
}

unsafe extern "system" fn lay_get_cluster_metrics(
    this: *mut c_void,
    buf: *mut c_void,
    max_count: u32,
    actual: *mut c_void,
) -> HRESULT {
    // SAFETY: our layout object; outputs writable.
    unsafe {
        let clusters = lay(this).state.with(|s| s.ensure_layout().0.clusters.clone());
        put_val(actual, clusters.len() as u32);
        if buf.is_null() || (max_count as usize) < clusters.len() {
            return E_INSUFFICIENT_BUFFER;
        }
        let dst = buf as *mut ClusterMetrics;
        for (i, cm) in clusters.iter().enumerate() {
            *dst.add(i) = *cm;
        }
    }
    S_OK
}

unsafe extern "system" fn lay_determine_min_width(this: *mut c_void, out: *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object; output writable.
    unsafe {
        let mw = lay(this).state.with(|s| s.ensure_layout().0.min_width());
        put_val(out, mw);
    }
    S_OK
}

unsafe extern "system" fn lay_hit_test_point(
    this: *mut c_void,
    px: f32,
    py: f32,
    is_trailing: *mut c_void,
    is_inside: *mut c_void,
    out: *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object; outputs writable.
    unsafe {
        let (tr, ins, m): (bool, bool, HitTestMetrics) =
            lay(this).state.with(|s| s.ensure_layout().0.hit_test_point(px, py));
        put_val(is_trailing, i32::from(tr));
        put_val(is_inside, i32::from(ins));
        put_val(out, m);
    }
    S_OK
}

unsafe extern "system" fn lay_hit_test_pos(
    this: *mut c_void,
    pos: u32,
    is_trailing: i32,
    px: *mut c_void,
    py: *mut c_void,
    out: *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: our layout object; outputs writable.
    unsafe {
        let (x, y, m) = lay(this).state.with(|s| s.ensure_layout().0.hit_test_text_position(pos, is_trailing != 0));
        put_val(px, x);
        put_val(py, y);
        put_val(out, m);
    }
    S_OK
}

unsafe extern "system" fn lay_hit_test_range(
    this: *mut c_void,
    start: u32,
    length: u32,
    origin_x: f32,
    origin_y: f32,
    buf: *mut c_void,
    max_count: u32,
    actual: *mut c_void,
) -> HRESULT {
    // SAFETY: our layout object; outputs writable.
    unsafe {
        let rects =
            lay(this).state.with(|s| s.ensure_layout().0.hit_test_text_range(start, length, origin_x, origin_y));
        put_val(actual, rects.len() as u32);
        if buf.is_null() || (max_count as usize) < rects.len() {
            return E_INSUFFICIENT_BUFFER;
        }
        let dst = buf as *mut HitTestMetrics;
        for (i, r) in rects.iter().enumerate() {
            *dst.add(i) = *r;
        }
    }
    S_OK
}

pub unsafe extern "system" fn create_text_layout(
    this: *mut c_void,
    string: *mut c_void,
    string_len: u32,
    format: *mut c_void,
    max_width: f32,
    max_height: f32,
    out: *mut c_void,
) -> HRESULT {
    // SAFETY: caller's UTF-16 string, format, and output pointer.
    unsafe {
        put::<c_void>(out, core::ptr::null_mut());
        if out.is_null() || format.is_null() || (string.is_null() && string_len > 0) {
            return E_INVALIDARG;
        }
        let text: Vec<u16> = slice::<u16>(string, string_len).to_vec();
        let (fmt, coll, sign) = read_fmt_state(format, |s| {
            com_add_ref(s.collection);
            com_add_ref(s.trimming_sign);
            (s.fmt.clone(), s.collection, s.trimming_sign)
        });
        com_add_ref(this);
        put(
            out,
            into_raw(TextLayoutObj {
                head: Head::new(&LAYOUT_VTBL as *const _ as *const c_void, layout_dtor, &LAYOUT_IIDS),
                factory: this,
                state: SpinLock::new(LayoutState {
                    base: FormatState { fmt, collection: coll, trimming_sign: sign },
                    text,
                    max_width,
                    max_height,
                    ranges: Vec::new(),
                    cached: None,
                }),
            }),
        );
    }
    S_OK
}

#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn create_gdi_compatible_text_layout(
    this: *mut c_void,
    string: *mut c_void,
    string_len: u32,
    format: *mut c_void,
    max_width: f32,
    max_height: f32,
    _ppd: f32,
    _transform: *mut c_void,
    _natural: i32,
    out: *mut c_void,
) -> HRESULT {
    // SAFETY: forwarded to `create_text_layout`.
    unsafe { create_text_layout(this, string, string_len, format, max_width, max_height, out) }
}

// ----- ComputeGlyphOrigins (IDWriteFactory4)

/// `DWRITE_GLYPH_RUN` (`dwrite.h`) for reading advances/offsets/count.
#[repr(C)]
struct RunHead {
    _face: *mut c_void,
    _em: f32,
    count: u32,
    _indices: *const u16,
    advances: *const f32,
    offsets: *const f32,
    _sideways: i32,
    bidi: u32,
}

pub unsafe extern "system" fn compute_glyph_origins_ov2(
    _this: *mut c_void,
    glyph_run: *mut c_void,
    origin_bits: u64,
    out_origins: *mut c_void,
) -> HRESULT {
    if glyph_run.is_null() || out_origins.is_null() {
        return E_INVALIDARG;
    }
    let ox = f32::from_bits(origin_bits as u32);
    let oy = f32::from_bits((origin_bits >> 32) as u32);
    // SAFETY: caller passes a `DWRITE_GLYPH_RUN` and array of `count` `D2D1_POINT_2F`.
    unsafe {
        let r = &*(glyph_run as *const RunHead);
        let adv = if r.advances.is_null() { None } else { Some(slice::<f32>(r.advances as *const c_void, r.count)) };
        let offs: Option<Vec<(f32, f32)>> = if r.offsets.is_null() {
            None
        } else {
            Some(slice::<f32>(r.offsets as *const c_void, r.count * 2).chunks_exact(2).map(|c| (c[0], c[1])).collect())
        };
        let pts = layout::compute_glyph_origins((ox, oy), adv, offs.as_deref(), r.count as usize, r.bidi & 1 != 0);
        let dst = out_origins as *mut f32;
        for (i, (x, y)) in pts.iter().enumerate() {
            *dst.add(i * 2) = *x;
            *dst.add(i * 2 + 1) = *y;
        }
    }
    S_OK
}

pub unsafe extern "system" fn compute_glyph_origins(
    this: *mut c_void,
    glyph_run: *mut c_void,
    _measuring: u32,
    origin_bits: u64,
    _transform: *mut c_void,
    out_origins: *mut c_void,
) -> HRESULT {
    // SAFETY: forwarded to `compute_glyph_origins_ov2`.
    unsafe { compute_glyph_origins_ov2(this, glyph_run, origin_bits, out_origins) }
}
