//! Thin shim for `OpenDirectory.framework` (9 Chrome x86_64 imports).

use crate::{cfstr_export, define_objc_class};
use poly_mac_extra::constants::*;

cfstr_export!(kODAttributeTypeAllAttributes, DATA_OD_ALL, OD_ATTR_ALL_ATTRIBUTES_Z);
cfstr_export!(
    kODAttributeTypeAltSecurityIdentities,
    DATA_OD_ALT_SEC,
    OD_ATTR_ALT_SECURITY_IDENTITIES_Z
);
cfstr_export!(kODAttributeTypeMetaRecordName, DATA_OD_META_NAME, OD_ATTR_META_RECORD_NAME_Z);
cfstr_export!(kODAttributeTypeRecordName, DATA_OD_RECORD_NAME, OD_ATTR_RECORD_NAME_Z);
cfstr_export!(kODRecordTypeUsers, DATA_OD_REC_USERS, OD_RECORD_TYPE_USERS_Z);

define_objc_class!(
    "ODNode",
    OBJC_CLASS_ODNODE,
    META_ODNODE,
    RO_ODNODE,
    MRO_ODNODE,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "ODQuery",
    OBJC_CLASS_ODQUERY,
    META_ODQUERY,
    RO_ODQUERY,
    MRO_ODQUERY,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "ODRecord",
    OBJC_CLASS_ODRECORD,
    META_ODRECORD,
    RO_ODRECORD,
    MRO_ODRECORD,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "ODSession",
    OBJC_CLASS_ODSESSION,
    META_ODSESSION,
    RO_ODSESSION,
    MRO_ODSESSION,
    core::ptr::null(),
    core::ptr::null()
);
