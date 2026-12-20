//! `NSBundle`: wraps CoreFoundation's `CFBundle` (keeping exact pointer
//! identity for `bundleIdentifier` and `infoDictionary`, caching by path,
//! and supporting `allBundles` and resource lookup).

use crate::SpinCell;
use crate::collections;
use crate::number;
use crate::objc_class::{self, ClassObj, define_class, m};
use crate::string;
use crate::sys::{self, CFIndex, Ref};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

#[repr(C)]
struct BundleObj {
    isa: *const ClassObj,
    cf: Ref,
}

struct BundleCache {
    main: u64,
    by_cf: BTreeMap<usize, u64>,
    all: Vec<u64>,
}

static CACHE: SpinCell<BundleCache> = SpinCell::new(BundleCache { main: 0, by_cf: BTreeMap::new(), all: Vec::new() });

fn wrap_cf_bundle(cf: Ref) -> u64 {
    if cf.is_null() {
        return 0;
    }
    CACHE.with(|c| {
        if let Some(&existing) = c.by_cf.get(&(cf as usize)) {
            return existing;
        }
        // SAFETY: retain the backing CFBundle and allocate our `NSBundle` wrapper.
        unsafe { sys::CFRetain(cf) };
        // SAFETY: allocate `NSBundle` instance (size 16).
        let obj = unsafe { sys::class_createInstance(class_ptr() as u64, 0) };
        // SAFETY: valid `BundleObj`.
        unsafe { (*(obj as *mut BundleObj)).cf = cf };
        c.by_cf.insert(cf as usize, obj);
        c.all.push(obj);
        obj
    })
}

fn cf_of(this: u64) -> Ref {
    if this == 0 {
        return core::ptr::null();
    }
    // SAFETY: valid `BundleObj`.
    unsafe { (*(this as *const BundleObj)).cf }
}

extern "C" fn c_main_bundle(_cls: u64, _cmd: u64) -> u64 {
    let existing = CACHE.with(|c| c.main);
    if existing != 0 {
        return existing;
    }
    // SAFETY: `CFBundleGetMainBundle` returns the process's main bundle.
    let cf = unsafe { sys::CFBundleGetMainBundle() };
    let b = wrap_cf_bundle(cf);
    CACHE.with(|c| c.main = b);
    b
}

extern "C" fn c_bundle_with_path(_cls: u64, _cmd: u64, path: u64) -> u64 {
    if path == 0 {
        return 0;
    }
    let raw = string::to_rust_string(path);
    if raw.is_empty() {
        return 0;
    }
    let abs = if poly_foundation::path::is_absolute_path(&raw) {
        poly_foundation::path::string_by_standardizing_path(&raw, &crate::functions::home_dir_string())
    } else {
        let joined = poly_foundation::path::string_by_appending_path_component(&sys::cwd(), &raw);
        poly_foundation::path::string_by_standardizing_path(&joined, &crate::functions::home_dir_string())
    };
    let url = number::file_url_owned(&abs, true);
    // SAFETY: `CFBundleCreate` returns NULL if the directory does not exist.
    let cf = unsafe { sys::CFBundleCreate(core::ptr::null(), url as Ref) };
    objc_class::release(url);
    if cf.is_null() {
        return 0;
    }
    let b = wrap_cf_bundle(cf);
    // SAFETY: balance `CFBundleCreate` (+1); cache retains its own reference.
    unsafe { sys::CFRelease(cf) };
    b
}

extern "C" fn c_bundle_with_url(_cls: u64, _cmd: u64, url: u64) -> u64 {
    if url == 0 {
        return 0;
    }
    // SAFETY: `CFBundleCreate` returns NULL if the directory does not exist.
    let cf = unsafe { sys::CFBundleCreate(core::ptr::null(), url as Ref) };
    if cf.is_null() {
        return 0;
    }
    let b = wrap_cf_bundle(cf);
    // SAFETY: balance `CFBundleCreate` (+1); cache retains its own reference.
    unsafe { sys::CFRelease(cf) };
    b
}

extern "C" fn c_bundle_for_class(_cls: u64, _cmd: u64, _a_class: u64) -> u64 {
    c_main_bundle(_cls, _cmd)
}

extern "C" fn c_bundle_with_identifier(_cls: u64, _cmd: u64, ident: u64) -> u64 {
    if ident == 0 {
        return 0;
    }
    let _ = c_main_bundle(_cls, _cmd);
    // SAFETY: `CFBundleGetBundleWithIdentifier` performs exact case-sensitive lookup.
    let cf = unsafe { sys::CFBundleGetBundleWithIdentifier(ident as Ref) };
    wrap_cf_bundle(cf)
}

extern "C" fn c_all_bundles(_cls: u64, _cmd: u64) -> u64 {
    let _ = c_main_bundle(_cls, _cmd);
    let items: Vec<u64> = CACHE.with(|c| c.all.clone());
    collections::array_from_slice(&items)
}

extern "C" fn i_init_with_url(this: u64, _cmd: u64, url: u64) -> u64 {
    let b = c_bundle_with_url(0, 0, url);
    objc_class::release(this);
    if b != 0 {
        objc_class::retain(b);
    }
    b
}

extern "C" fn i_init_with_path(this: u64, _cmd: u64, path: u64) -> u64 {
    let b = c_bundle_with_path(0, 0, path);
    objc_class::release(this);
    if b != 0 {
        objc_class::retain(b);
    }
    b
}

fn url_to_path_autoreleased(url: Ref) -> u64 {
    if url.is_null() {
        return 0;
    }
    // SAFETY: valid CFURL.
    let p = unsafe { sys::CFURLCopyFileSystemPath(url, sys::K_CF_URL_POSIX_PATH_STYLE) };
    // SAFETY: release owned CFURL.
    unsafe { sys::CFRelease(url) };
    if p.is_null() {
        return 0;
    }
    let s = string::to_rust_string(p as u64);
    // SAFETY: release owned CFString.
    unsafe { sys::CFRelease(p) };
    let trimmed = if s.len() > 1 { s.trim_end_matches('/') } else { s.as_str() };
    string::from_rust_str(trimmed)
}

extern "C" fn i_bundle_url(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let u = unsafe { sys::CFBundleCopyBundleURL(cf_of(this)) };
    objc_class::autorelease(u as u64)
}

extern "C" fn i_bundle_path(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let u = unsafe { sys::CFBundleCopyBundleURL(cf_of(this)) };
    url_to_path_autoreleased(u)
}

extern "C" fn i_executable_url(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let u = unsafe { sys::CFBundleCopyExecutableURL(cf_of(this)) };
    objc_class::autorelease(u as u64)
}

extern "C" fn i_executable_path(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let u = unsafe { sys::CFBundleCopyExecutableURL(cf_of(this)) };
    url_to_path_autoreleased(u)
}

extern "C" fn i_resource_url(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let u = unsafe { sys::CFBundleCopyResourcesDirectoryURL(cf_of(this)) };
    objc_class::autorelease(u as u64)
}

extern "C" fn i_resource_path(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let u = unsafe { sys::CFBundleCopyResourcesDirectoryURL(cf_of(this)) };
    url_to_path_autoreleased(u)
}

fn bundle_subpath(this: u64, rel: &str) -> alloc::string::String {
    let bp = i_bundle_path(this, 0);
    let base = string::to_rust_string(bp);
    poly_foundation::path::string_by_appending_path_component(&base, rel)
}

extern "C" fn i_private_frameworks_path(this: u64, _cmd: u64) -> u64 {
    string::from_rust_str(&bundle_subpath(this, "Contents/Frameworks"))
}

extern "C" fn i_private_frameworks_url(this: u64, _cmd: u64) -> u64 {
    objc_class::autorelease(number::file_url_owned(&bundle_subpath(this, "Contents/Frameworks"), true))
}

extern "C" fn i_shared_frameworks_path(this: u64, _cmd: u64) -> u64 {
    string::from_rust_str(&bundle_subpath(this, "Contents/SharedFrameworks"))
}

extern "C" fn i_shared_frameworks_url(this: u64, _cmd: u64) -> u64 {
    objc_class::autorelease(number::file_url_owned(&bundle_subpath(this, "Contents/SharedFrameworks"), true))
}

extern "C" fn i_plugins_path(this: u64, _cmd: u64) -> u64 {
    string::from_rust_str(&bundle_subpath(this, "Contents/PlugIns"))
}

extern "C" fn i_plugins_url(this: u64, _cmd: u64) -> u64 {
    objc_class::autorelease(number::file_url_owned(&bundle_subpath(this, "Contents/PlugIns"), true))
}

extern "C" fn i_bundle_identifier(this: u64, _cmd: u64) -> u64 {
    // Spec: exact same pointer as `CFBundleGetIdentifier`.
    // SAFETY: valid CFBundle.
    unsafe { sys::CFBundleGetIdentifier(cf_of(this)) as u64 }
}

extern "C" fn i_info_dictionary(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFBundle.
    unsafe { sys::CFBundleGetInfoDictionary(cf_of(this)) as u64 }
}

extern "C" fn i_localized_string(_this: u64, _cmd: u64, key: u64, value: u64, _table: u64) -> u64 {
    if value != 0 && !string::to_rust_string(value).is_empty() {
        return value;
    }
    if key != 0 { key } else { string::from_rust_str("") }
}

extern "C" fn i_localizations(_this: u64, _cmd: u64) -> u64 {
    let en = string::from_rust_str("en");
    collections::array_from_slice(&[en])
}

extern "C" fn i_yes(_this: u64, _cmd: u64) -> i8 {
    1
}

extern "C" fn i_load_error(_this: u64, _cmd: u64, _err: u64) -> i8 {
    1
}

extern "C" fn i_principal_class(_this: u64, _cmd: u64) -> u64 {
    0
}

extern "C" fn i_class_named(_this: u64, _cmd: u64, name: u64) -> u64 {
    if name == 0 {
        return 0;
    }
    let s = string::to_rust_string(name);
    let mut buf = s.into_bytes();
    buf.push(0);
    // SAFETY: NUL-terminated class name.
    unsafe { sys::objc_getClass(buf.as_ptr().cast()) }
}

extern "C" fn i_object_for_info_key(this: u64, _cmd: u64, key: u64) -> u64 {
    if key == 0 {
        return 0;
    }
    // SAFETY: valid CFBundle and CFString key.
    unsafe { sys::CFBundleGetValueForInfoDictionaryKey(cf_of(this), key as Ref) as u64 }
}

extern "C" fn i_url_for_resource(this: u64, _cmd: u64, name: u64, ext: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let u = unsafe { sys::CFBundleCopyResourceURL(cf_of(this), name as Ref, ext as Ref, core::ptr::null()) };
    objc_class::autorelease(u as u64)
}

extern "C" fn i_path_for_resource(this: u64, _cmd: u64, name: u64, ext: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let u = unsafe { sys::CFBundleCopyResourceURL(cf_of(this), name as Ref, ext as Ref, core::ptr::null()) };
    url_to_path_autoreleased(u)
}

extern "C" fn i_path_for_resource_in_dir(this: u64, _cmd: u64, name: u64, ext: u64, subdir: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let u = unsafe { sys::CFBundleCopyResourceURL(cf_of(this), name as Ref, ext as Ref, subdir as Ref) };
    url_to_path_autoreleased(u)
}

extern "C" fn i_paths_for_resources(this: u64, _cmd: u64, ext: u64, subdir: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let urls = unsafe { sys::CFBundleCopyResourceURLsOfType(cf_of(this), ext as Ref, subdir as Ref) };
    if urls.is_null() {
        return collections::array_from_slice(&[]);
    }
    // SAFETY: valid CFArray of CFURLs.
    let count = unsafe { sys::CFArrayGetCount(urls).max(0) as usize };
    let mut paths: Vec<u64> = Vec::with_capacity(count);
    for i in 0..count {
        // SAFETY: `i < count`.
        let u = unsafe { sys::CFArrayGetValueAtIndex(urls, i as CFIndex) };
        // SAFETY: valid CFURL.
        let p = unsafe { sys::CFURLCopyFileSystemPath(u, sys::K_CF_URL_POSIX_PATH_STYLE) };
        if !p.is_null() {
            paths.push(p as u64);
        }
    }
    // SAFETY: release owned CFArray.
    unsafe { sys::CFRelease(urls) };
    let arr = collections::array_from_slice(&paths);
    for p in paths {
        objc_class::release(p);
    }
    arr
}

extern "C" fn i_url_for_resource_in_dir(this: u64, _cmd: u64, name: u64, ext: u64, subdir: u64) -> u64 {
    // SAFETY: valid CFBundle.
    let u = unsafe { sys::CFBundleCopyResourceURL(cf_of(this), name as Ref, ext as Ref, subdir as Ref) };
    objc_class::autorelease(u as u64)
}

extern "C" fn i_url_for_resource_loc(this: u64, _cmd: u64, name: u64, ext: u64, subdir: u64, _loc: u64) -> u64 {
    i_url_for_resource_in_dir(this, _cmd, name, ext, subdir)
}

extern "C" fn i_path_for_resource_loc(this: u64, _cmd: u64, name: u64, ext: u64, subdir: u64, _loc: u64) -> u64 {
    i_path_for_resource_in_dir(this, _cmd, name, ext, subdir)
}

define_class! {
    name: "NSBundle",
    class_sym: "OBJC_CLASS_$_NSBundle",
    meta_sym: "OBJC_METACLASS_$_NSBundle",
    class_ident: CLASS,
    meta_ident: META,
    super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
    super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
    instance_size: 16,
    instance_methods: [
        m!("initWithURL:", "@24@0:8@16", i_init_with_url),
        m!("initWithPath:", "@24@0:8@16", i_init_with_path),
        m!("bundleURL", "@16@0:8", i_bundle_url),
        m!("bundlePath", "@16@0:8", i_bundle_path),
        m!("executableURL", "@16@0:8", i_executable_url),
        m!("executablePath", "@16@0:8", i_executable_path),
        m!("resourceURL", "@16@0:8", i_resource_url),
        m!("resourcePath", "@16@0:8", i_resource_path),
        m!("privateFrameworksPath", "@16@0:8", i_private_frameworks_path),
        m!("privateFrameworksURL", "@16@0:8", i_private_frameworks_url),
        m!("sharedFrameworksPath", "@16@0:8", i_shared_frameworks_path),
        m!("sharedFrameworksURL", "@16@0:8", i_shared_frameworks_url),
        m!("builtInPlugInsPath", "@16@0:8", i_plugins_path),
        m!("builtInPlugInsURL", "@16@0:8", i_plugins_url),
        m!("bundleIdentifier", "@16@0:8", i_bundle_identifier),
        m!("infoDictionary", "@16@0:8", i_info_dictionary),
        m!("localizedInfoDictionary", "@16@0:8", i_info_dictionary),
        m!("objectForInfoDictionaryKey:", "@24@0:8@16", i_object_for_info_key),
        m!("localizedStringForKey:value:table:", "@40@0:8@16@24@32", i_localized_string),
        m!("URLForResource:withExtension:", "@32@0:8@16@24", i_url_for_resource),
        m!("URLForResource:withExtension:subdirectory:", "@40@0:8@16@24@32", i_url_for_resource_in_dir),
        m!("URLForResource:withExtension:subdirectory:localization:", "@48@0:8@16@24@32@40", i_url_for_resource_loc),
        m!("pathForResource:ofType:", "@32@0:8@16@24", i_path_for_resource),
        m!("pathForResource:ofType:inDirectory:", "@40@0:8@16@24@32", i_path_for_resource_in_dir),
        m!("pathForResource:ofType:inDirectory:forLocalization:", "@48@0:8@16@24@32@40", i_path_for_resource_loc),
        m!("pathsForResourcesOfType:inDirectory:", "@32@0:8@16@24", i_paths_for_resources),
        m!("localizations", "@16@0:8", i_localizations),
        m!("preferredLocalizations", "@16@0:8", i_localizations),
        m!("isLoaded", "c16@0:8", i_yes),
        m!("load", "c16@0:8", i_yes),
        m!("loadAndReturnError:", "c24@0:8^@16", i_load_error),
        m!("principalClass", "#16@0:8", i_principal_class),
        m!("classNamed:", "#24@0:8@16", i_class_named),
    ],
    class_methods: [
        m!("mainBundle", "@16@0:8", c_main_bundle),
        m!("bundleWithPath:", "@24@0:8@16", c_bundle_with_path),
        m!("bundleWithURL:", "@24@0:8@16", c_bundle_with_url),
        m!("bundleForClass:", "@24@0:8#16", c_bundle_for_class),
        m!("bundleWithIdentifier:", "@24@0:8@16", c_bundle_with_identifier),
        m!("allBundles", "@16@0:8", c_all_bundles),
        m!("allFrameworks", "@16@0:8", c_all_bundles),
    ]
}

pub fn class_ptr() -> *const ClassObj {
    &raw const CLASS.0
}
