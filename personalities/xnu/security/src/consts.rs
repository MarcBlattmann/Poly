//! Exported `kSec*` CFString constants (pointers to immutable `ConstStr`
//! structs referencing CoreFoundation's `__CFConstantStringClassReference`).

use crate::cf::{ConstStr, Shared, sec_cfstr};

macro_rules! sec_const {
    ($static_name:ident, $sym:ident = $text:expr;) => {
        static $static_name: ConstStr = sec_cfstr!($text);
        #[unsafe(no_mangle)]
        pub static $sym: Shared<ConstStr> = Shared(&$static_name);
    };
}

sec_const!(ATTR_ACCESS_CONTROL, kSecAttrAccessControl = "accc";);
sec_const!(ATTR_ACCESS_GROUP, kSecAttrAccessGroup = "agrp";);
sec_const!(ATTR_ACCESSIBLE, kSecAttrAccessible = "pdmn";);
sec_const!(ATTR_ACCESSIBLE_AFTER_FIRST_UNLOCK, kSecAttrAccessibleAfterFirstUnlock = "ck";);
sec_const!(
    ATTR_ACCESSIBLE_AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
    kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly = "cku";
);
sec_const!(ATTR_ACCESSIBLE_WHEN_UNLOCKED, kSecAttrAccessibleWhenUnlocked = "ak";);
sec_const!(
    ATTR_ACCESSIBLE_WHEN_UNLOCKED_THIS_DEVICE_ONLY,
    kSecAttrAccessibleWhenUnlockedThisDeviceOnly = "aku";
);
sec_const!(ATTR_ACCOUNT, kSecAttrAccount = "acct";);
sec_const!(ATTR_APPLICATION_LABEL, kSecAttrApplicationLabel = "klbl";);
sec_const!(ATTR_APPLICATION_TAG, kSecAttrApplicationTag = "atag";);
sec_const!(ATTR_CAN_SIGN, kSecAttrCanSign = "sign";);
sec_const!(ATTR_CREATION_DATE, kSecAttrCreationDate = "cdat";);
sec_const!(ATTR_IS_PERMANENT, kSecAttrIsPermanent = "perm";);
sec_const!(ATTR_KEY_SIZE_IN_BITS, kSecAttrKeySizeInBits = "bsiz";);
sec_const!(ATTR_KEY_TYPE, kSecAttrKeyType = "type";);
sec_const!(ATTR_KEY_TYPE_EC_SEC_PRIME_RANDOM, kSecAttrKeyTypeECSECPrimeRandom = "73";);
sec_const!(ATTR_LABEL, kSecAttrLabel = "labl";);
sec_const!(ATTR_MODIFICATION_DATE, kSecAttrModificationDate = "mdat";);
sec_const!(ATTR_SERVICE, kSecAttrService = "svce";);
sec_const!(ATTR_SYNCHRONIZABLE, kSecAttrSynchronizable = "sync";);
sec_const!(ATTR_TOKEN_ID, kSecAttrTokenID = "tkid";);
sec_const!(ATTR_TOKEN_ID_SECURE_ENCLAVE, kSecAttrTokenIDSecureEnclave = "com.apple.setoken";);
sec_const!(ATTR_TYPE, kSecAttrType = "type";);

sec_const!(CF_ERROR_RESOURCE_ALTERED, kSecCFErrorResourceAltered = "alter";);
sec_const!(CF_ERROR_RESOURCE_MISSING, kSecCFErrorResourceMissing = "missing";);

sec_const!(CLASS, kSecClass = "class";);
sec_const!(CLASS_CERTIFICATE, kSecClassCertificate = "cert";);
sec_const!(CLASS_GENERIC_PASSWORD, kSecClassGenericPassword = "genp";);
sec_const!(CLASS_IDENTITY, kSecClassIdentity = "idnt";);
sec_const!(CLASS_KEY, kSecClassKey = "keys";);

sec_const!(CODE_INFO_CERTIFICATES, kSecCodeInfoCertificates = "certificates";);
sec_const!(CODE_INFO_FLAGS, kSecCodeInfoFlags = "flags";);
sec_const!(CODE_INFO_MAIN_EXECUTABLE, kSecCodeInfoMainExecutable = "main-executable";);
sec_const!(CODE_INFO_PLIST, kSecCodeInfoPList = "info-plist";);
sec_const!(CODE_INFO_UNIQUE, kSecCodeInfoUnique = "unique";);

sec_const!(CODE_SIGNER_ENTITLEMENTS, kSecCodeSignerEntitlements = "entitlements";);
sec_const!(CODE_SIGNER_FLAGS, kSecCodeSignerFlags = "flags";);
sec_const!(CODE_SIGNER_IDENTITY, kSecCodeSignerIdentity = "signer";);

sec_const!(GUEST_ATTRIBUTE_AUDIT, kSecGuestAttributeAudit = "audit";);
sec_const!(GUEST_ATTRIBUTE_DYNAMIC_CODE, kSecGuestAttributeDynamicCode = "dynamiccode";);
sec_const!(GUEST_ATTRIBUTE_DYNAMIC_CODE_INFO_PLIST, kSecGuestAttributeDynamicCodeInfoPlist = "dynamiccodeinfo";);
sec_const!(GUEST_ATTRIBUTE_PID, kSecGuestAttributePid = "pid";);

sec_const!(
    KEY_ALG_ECDSA_DIGEST_SHA1,
    kSecKeyAlgorithmECDSASignatureDigestX962SHA1 = "algid:sign:ECDSA:digest-X962:SHA1";
);
sec_const!(
    KEY_ALG_ECDSA_DIGEST_SHA256,
    kSecKeyAlgorithmECDSASignatureDigestX962SHA256 = "algid:sign:ECDSA:digest-X962:SHA256";
);
sec_const!(
    KEY_ALG_ECDSA_DIGEST_SHA384,
    kSecKeyAlgorithmECDSASignatureDigestX962SHA384 = "algid:sign:ECDSA:digest-X962:SHA384";
);
sec_const!(
    KEY_ALG_ECDSA_DIGEST_SHA512,
    kSecKeyAlgorithmECDSASignatureDigestX962SHA512 = "algid:sign:ECDSA:digest-X962:SHA512";
);
sec_const!(
    KEY_ALG_ECDSA_MESSAGE_SHA256,
    kSecKeyAlgorithmECDSASignatureMessageX962SHA256 = "algid:sign:ECDSA:message-X962:SHA256";
);
sec_const!(
    KEY_ALG_RSA_DIGEST_PKCS1V15_SHA1,
    kSecKeyAlgorithmRSASignatureDigestPKCS1v15SHA1 = "algid:sign:RSA:digest-PKCS1v15:SHA1";
);
sec_const!(
    KEY_ALG_RSA_DIGEST_PKCS1V15_SHA256,
    kSecKeyAlgorithmRSASignatureDigestPKCS1v15SHA256 = "algid:sign:RSA:digest-PKCS1v15:SHA256";
);
sec_const!(
    KEY_ALG_RSA_DIGEST_PKCS1V15_SHA384,
    kSecKeyAlgorithmRSASignatureDigestPKCS1v15SHA384 = "algid:sign:RSA:digest-PKCS1v15:SHA384";
);
sec_const!(
    KEY_ALG_RSA_DIGEST_PKCS1V15_SHA512,
    kSecKeyAlgorithmRSASignatureDigestPKCS1v15SHA512 = "algid:sign:RSA:digest-PKCS1v15:SHA512";
);
sec_const!(
    KEY_ALG_RSA_DIGEST_PSS_SHA256,
    kSecKeyAlgorithmRSASignatureDigestPSSSHA256 = "algid:sign:RSA:digest-PSS:SHA256";
);
sec_const!(
    KEY_ALG_RSA_DIGEST_PSS_SHA384,
    kSecKeyAlgorithmRSASignatureDigestPSSSHA384 = "algid:sign:RSA:digest-PSS:SHA384";
);
sec_const!(
    KEY_ALG_RSA_DIGEST_PSS_SHA512,
    kSecKeyAlgorithmRSASignatureDigestPSSSHA512 = "algid:sign:RSA:digest-PSS:SHA512";
);
sec_const!(KEY_ALG_RSA_RAW, kSecKeyAlgorithmRSASignatureRaw = "algid:sign:RSA:raw";);

sec_const!(MATCH_LIMIT, kSecMatchLimit = "m_Limit";);
sec_const!(MATCH_LIMIT_ALL, kSecMatchLimitAll = "m_LimitAll";);
sec_const!(MATCH_LIMIT_ONE, kSecMatchLimitOne = "m_LimitOne";);

sec_const!(POLICY_APPLE_SSL, kSecPolicyAppleSSL = "1.2.840.113635.100.1.3";);
sec_const!(POLICY_OID, kSecPolicyOid = "SecPolicyOid";);

sec_const!(PRIVATE_KEY_ATTRS, kSecPrivateKeyAttrs = "private";);
sec_const!(RETURN_ATTRIBUTES, kSecReturnAttributes = "r_Attributes";);
sec_const!(RETURN_DATA, kSecReturnData = "r_Data";);
sec_const!(RETURN_REF, kSecReturnRef = "r_Ref";);

sec_const!(USE_AUTHENTICATION_CONTEXT, kSecUseAuthenticationContext = "u_AuthCtx";);
sec_const!(USE_DATA_PROTECTION_KEYCHAIN, kSecUseDataProtectionKeychain = "u_DataProtectionKeychain";);
sec_const!(VALUE_DATA, kSecValueData = "v_Data";);
sec_const!(VALUE_REF, kSecValueRef = "v_Ref";);
