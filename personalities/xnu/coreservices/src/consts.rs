//! Exported `CoreServices` `CFStringRef` constants matching
//! `personalities/xnu/corefoundation/src/bundle.rs`.

use crate::cf::{ConstStr, Shared, cfstr};

static LS_OPEN_OPTION_BACKGROUND_LAUNCH_KEY: ConstStr = cfstr!("LSOpenOptionBackgroundLaunchKey");
static LS_QUARANTINE_DATA_URL_KEY: ConstStr = cfstr!("LSQuarantineDataURL");
static LS_QUARANTINE_ORIGIN_URL_KEY: ConstStr = cfstr!("LSQuarantineOriginURL");
static LS_QUARANTINE_TYPE_KEY: ConstStr = cfstr!("LSQuarantineType");
static LS_QUARANTINE_TYPE_OTHER_DOWNLOAD: ConstStr = cfstr!("LSQuarantineTypeOtherDownload");
static LS_QUARANTINE_TYPE_WEB_DOWNLOAD: ConstStr = cfstr!("LSQuarantineTypeWebDownload");
static LS_SHARED_FILE_LIST_ITEM_LAST: ConstStr = cfstr!("kLSSharedFileListItemLast");
static LS_SHARED_FILE_LIST_LOGIN_ITEM_HIDDEN: ConstStr = cfstr!("com.apple.loginitem.HideOnLaunch");
static LS_SHARED_FILE_LIST_SESSION_LOGIN_ITEMS: ConstStr = cfstr!("com.apple.LSSharedFileList.SessionLoginItems");
static MD_ITEM_WHERE_FROMS: ConstStr = cfstr!("kMDItemWhereFroms");

#[unsafe(no_mangle)]
pub static _kLSOpenOptionBackgroundLaunchKey: Shared<ConstStr> = Shared(&LS_OPEN_OPTION_BACKGROUND_LAUNCH_KEY);
#[unsafe(no_mangle)]
pub static kLSQuarantineDataURLKey: Shared<ConstStr> = Shared(&LS_QUARANTINE_DATA_URL_KEY);
#[unsafe(no_mangle)]
pub static kLSQuarantineOriginURLKey: Shared<ConstStr> = Shared(&LS_QUARANTINE_ORIGIN_URL_KEY);
#[unsafe(no_mangle)]
pub static kLSQuarantineTypeKey: Shared<ConstStr> = Shared(&LS_QUARANTINE_TYPE_KEY);
#[unsafe(no_mangle)]
pub static kLSQuarantineTypeOtherDownload: Shared<ConstStr> = Shared(&LS_QUARANTINE_TYPE_OTHER_DOWNLOAD);
#[unsafe(no_mangle)]
pub static kLSQuarantineTypeWebDownload: Shared<ConstStr> = Shared(&LS_QUARANTINE_TYPE_WEB_DOWNLOAD);
#[unsafe(no_mangle)]
pub static kLSSharedFileListItemLast: Shared<ConstStr> = Shared(&LS_SHARED_FILE_LIST_ITEM_LAST);
#[unsafe(no_mangle)]
pub static kLSSharedFileListLoginItemHidden: Shared<ConstStr> = Shared(&LS_SHARED_FILE_LIST_LOGIN_ITEM_HIDDEN);
#[unsafe(no_mangle)]
pub static kLSSharedFileListSessionLoginItems: Shared<ConstStr> = Shared(&LS_SHARED_FILE_LIST_SESSION_LOGIN_ITEMS);
#[unsafe(no_mangle)]
pub static kMDItemWhereFroms: Shared<ConstStr> = Shared(&MD_ITEM_WHERE_FROMS);
