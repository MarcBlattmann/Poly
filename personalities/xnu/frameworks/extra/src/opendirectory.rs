//! Thin shim for `OpenDirectory.framework` (9 Chrome x86_64 imports).

use crate::objc::{List, ret_nil, ret_nil_3};
use crate::{Shared, cfstr_export, define_objc_class, objc_method};
use poly_mac_extra::constants::*;

cfstr_export!(kODAttributeTypeAllAttributes, DATA_OD_ALL, OD_ATTR_ALL_ATTRIBUTES_Z);
cfstr_export!(kODAttributeTypeAltSecurityIdentities, DATA_OD_ALT_SEC, OD_ATTR_ALT_SECURITY_IDENTITIES_Z);
cfstr_export!(kODAttributeTypeMetaRecordName, DATA_OD_META_NAME, OD_ATTR_META_RECORD_NAME_Z);
cfstr_export!(kODAttributeTypeRecordName, DATA_OD_RECORD_NAME, OD_ATTR_RECORD_NAME_Z);
cfstr_export!(kODRecordTypeUsers, DATA_OD_REC_USERS, OD_RECORD_TYPE_USERS_Z);

static ODNODE_CLS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        objc_method!("nodeWithSession:name:error:", "@40@0:8@16@24^@32", ret_nil_3),
        objc_method!("nodeWithSession:type:error:", "@36@0:8@16I24^@28", ret_nil_3),
    ],
});

static ODQUERY_CLS_METHODS: Shared<List<1>> = Shared(List {
    entsize: 24,
    count: 1,
    entries: [objc_method!(
        "queryWithNode:forRecordTypes:attribute:matchType:queryValues:returnAttributes:maximumResults:error:",
        "@76@0:8@16@24@32I40@44@52q60^@68",
        ret_nil
    )],
});

static ODSESSION_CLS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        objc_method!("defaultSession", "@16@0:8", ret_nil),
        objc_method!("sessionWithOptions:error:", "@32@0:8@16^@24", ret_nil_3),
    ],
});

define_objc_class!(
    "ODNode",
    OBJC_CLASS_ODNODE,
    META_ODNODE,
    RO_ODNODE,
    MRO_ODNODE,
    core::ptr::null(),
    (&raw const ODNODE_CLS_METHODS.0).cast()
);
define_objc_class!(
    "ODQuery",
    OBJC_CLASS_ODQUERY,
    META_ODQUERY,
    RO_ODQUERY,
    MRO_ODQUERY,
    core::ptr::null(),
    (&raw const ODQUERY_CLS_METHODS.0).cast()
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
    (&raw const ODSESSION_CLS_METHODS.0).cast()
);
