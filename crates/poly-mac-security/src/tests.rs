use crate::cert::{SecCert, unix_to_filetime};
use crate::code::{Authorization, SecCode, SecRequirement, SecStaticCode, SecTask};
use crate::error::*;
use crate::key::{KeyAlgorithm, KeyClass, KeyMaterial, SecKey};
use crate::keychain::{Attributes, ItemClass, Keychain, MatchLimit, Query};
use crate::rng::SecRng;
use crate::trust::{Policy, Trust, TrustResult};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use poly_crypto::ec::{self, Curve};
use poly_crypto::hash::{HashAlg, digest};
use poly_x509::der::Reader;
use poly_x509::text::pem_decode;
use poly_x509::time;

const ROOT_PEM: &str = include_str!("../../poly-x509/src/testdata/root.pem");
const INT_PEM: &str = include_str!("../../poly-x509/src/testdata/int.pem");
const LEAF_PEM: &str = include_str!("../../poly-x509/src/testdata/leaf.pem");
const EXPIRED_PEM: &str = include_str!("../../poly-x509/src/testdata/old.pem");
const SELF_SIGNED_PEM: &str = include_str!("../../poly-x509/src/testdata/self.pem");

fn load_cert(pem: &str) -> SecCert {
    let der = pem_decode(pem.as_bytes(), Some("CERTIFICATE")).unwrap();
    SecCert::parse(&der).unwrap()
}

fn filetime_to_unix(ft: u64) -> i64 {
    ((i128::from(ft) - i128::from(crate::cert::UNIX_EPOCH_FILETIME)) / i128::from(time::TICKS_PER_SECOND)) as i64
}

fn now_unix() -> i64 {
    filetime_to_unix(time::filetime(2026, 10, 30, 12, 0, 0).unwrap())
}

#[test]
fn error_codes_and_messages() {
    assert_eq!(ERR_SEC_SUCCESS, 0);
    assert_eq!(ERR_SEC_UNIMPLEMENTED, -4);
    assert_eq!(ERR_SEC_PARAM, -50);
    assert_eq!(ERR_SEC_ALLOCATE, -108);
    assert_eq!(ERR_SEC_NOT_AVAILABLE, -25291);
    assert_eq!(ERR_SEC_AUTH_FAILED, -25293);
    assert_eq!(ERR_SEC_DUPLICATE_ITEM, -25299);
    assert_eq!(ERR_SEC_ITEM_NOT_FOUND, -25300);
    assert_eq!(ERR_SEC_INTERACTION_NOT_ALLOWED, -25308);
    assert_eq!(ERR_SEC_CREATE_CHAIN_FAILED, -25318);
    assert_eq!(ERR_SEC_DECODE, -26275);
    assert_eq!(ERR_SEC_CERTIFICATE_EXPIRED, -67818);
    assert_eq!(ERR_SEC_CS_UNSIGNED, -67062);
    assert_eq!(ERR_SEC_CS_REQ_FAILED, -67050);
    assert_eq!(ERR_AUTHORIZATION_SUCCESS, 0);
    assert_eq!(ERR_AUTHORIZATION_DENIED, -60005);

    assert!(error_message(ERR_SEC_SUCCESS).is_some());
    assert!(error_message(ERR_SEC_ITEM_NOT_FOUND).is_some());
    assert!(error_message(ERR_SEC_DUPLICATE_ITEM).is_some());
    assert!(error_message(ERR_AUTHORIZATION_DENIED).is_some());
    assert_eq!(error_message(0x1234_5678), None);
}

#[test]
fn rng_determinism_and_entropy_mixing() {
    let seed = [0x42u8; 32];
    let mut r1 = SecRng::from_seed(&seed);
    let mut r2 = SecRng::from_seed(&seed);
    assert!(r1.ready());

    let mut b1 = [0u8; 64];
    let mut b2 = [0u8; 64];
    r1.fill_bytes(&mut b1);
    r2.fill_bytes(&mut b2);
    assert_eq!(b1, b2);
    assert_ne!(b1, [0u8; 64]);

    let mut r3 = SecRng::from_seed(&seed);
    r3.mix(b"extra-entropy");
    let mut b3 = [0u8; 64];
    r3.fill_bytes(&mut b3);
    assert_ne!(b1, b3);
}

#[test]
fn keychain_crud_duplicates_and_filtering() {
    let mut kc = Keychain::new();
    assert!(kc.is_empty());

    let id1 = kc
        .add(
            ItemClass::GenericPassword,
            Attributes {
                service: Some(String::from("com.example.app")),
                account: Some(String::from("alice")),
                label: Some(String::from("Alice Login")),
                value_data: Some(b"secret1".to_vec()),
                ..Attributes::default()
            },
        )
        .unwrap();
    assert_eq!(kc.len(), 1);

    // Duplicate generic password on (service, account) collides.
    let dup = kc.add(
        ItemClass::GenericPassword,
        Attributes {
            service: Some(String::from("com.example.app")),
            account: Some(String::from("alice")),
            value_data: Some(b"other".to_vec()),
            ..Attributes::default()
        },
    );
    assert_eq!(dup, Err(ERR_SEC_DUPLICATE_ITEM));

    // Different account succeeds.
    let id2 =
        kc.create_from_content(ItemClass::GenericPassword, Some("com.example.app"), Some("bob"), b"secret2").unwrap();
    assert_ne!(id1, id2);
    assert_eq!(kc.len(), 2);

    // Filter one vs all.
    let q_all = Query {
        class: Some(ItemClass::GenericPassword),
        service: Some(String::from("com.example.app")),
        limit: Some(MatchLimit::All),
        ..Query::default()
    };
    assert_eq!(kc.copy_matching(&q_all).unwrap().len(), 2);

    let q_one = Query { limit: Some(MatchLimit::One), ..q_all.clone() };
    assert_eq!(kc.copy_matching(&q_one).unwrap().len(), 1);

    // Generic password helper.
    let found = kc.find_generic_password("com.example.app", "bob").unwrap();
    assert_eq!(found.attrs.value_data.as_deref(), Some(b"secret2".as_slice()));

    // Update.
    let q_alice = Query {
        class: Some(ItemClass::GenericPassword),
        service: Some(String::from("com.example.app")),
        account: Some(String::from("alice")),
        ..Query::default()
    };
    assert_eq!(
        kc.update(&q_alice, &Attributes { value_data: Some(b"updated".to_vec()), ..Attributes::default() }).unwrap(),
        1
    );
    assert_eq!(
        kc.find_generic_password("com.example.app", "alice").unwrap().attrs.value_data.as_deref(),
        Some(b"updated".as_slice())
    );

    // Delete by ID and query.
    kc.delete_item(id2).unwrap();
    assert_eq!(kc.len(), 1);
    assert_eq!(kc.delete_item(id2), Err(ERR_SEC_ITEM_NOT_FOUND));
    assert_eq!(kc.delete(&q_alice).unwrap(), 1);
    assert!(kc.is_empty());
    assert_eq!(kc.copy_matching(&q_alice), Err(ERR_SEC_ITEM_NOT_FOUND));
}

#[test]
fn cert_parsing_and_helpers() {
    let leaf = load_cert(LEAF_PEM);
    assert_eq!(leaf.common_name().as_deref(), Some("www.example.test"));
    assert!(leaf.subject_string().contains("www.example.test"));
    assert!(leaf.issuer_string().contains("Poly Test Intermediate CA"));
    assert!(!leaf.is_self_issued());
    assert!(leaf.is_time_valid(now_unix()));
    assert!(leaf.public_key().is_some());

    let der_copy = leaf.copy_data();
    assert_eq!(der_copy, leaf.der());
    assert_eq!(SecCert::parse(&[0x30, 0x00]), Err(ERR_SEC_DECODE));
    assert_eq!(unix_to_filetime(0), 116_444_736_000_000_000);
}

#[test]
fn trust_evaluation_valid_untrusted_expired_and_hostname() {
    let root = load_cert(ROOT_PEM);
    let int = load_cert(INT_PEM);
    let leaf = load_cert(LEAF_PEM);
    let expired = load_cert(EXPIRED_PEM);
    let ss = load_cert(SELF_SIGNED_PEM);

    // 1. Valid chain with trusted root and matching hostname.
    let mut trust = Trust::new(
        vec![leaf.clone(), int.clone()],
        vec![Policy::Ssl { hostname: Some(String::from("www.example.test")), server: true }],
    );
    trust.set_anchors(vec![root.clone()]);
    let ev = trust.evaluate(now_unix());
    assert_eq!(ev.status, ERR_SEC_SUCCESS);
    assert_eq!(ev.result, TrustResult::Unspecified);
    assert!(ev.hostname_matched);

    // 2. Hostname mismatch.
    let mut bad_host = Trust::new(
        vec![leaf.clone(), int.clone()],
        vec![Policy::Ssl { hostname: Some(String::from("wrong.example.test")), server: true }],
    );
    bad_host.set_anchors(vec![root.clone()]);
    let ev = bad_host.evaluate(now_unix());
    assert_eq!(ev.status, ERR_SEC_HOSTNAME_MISMATCH);
    assert!(!ev.hostname_matched);

    // 3. Untrusted (empty anchors).
    let untrusted = Trust::new(vec![leaf, int], vec![Policy::BasicX509]);
    let ev = untrusted.evaluate(now_unix());
    assert_eq!(ev.status, ERR_SEC_NOT_TRUSTED);
    assert_eq!(ev.result, TrustResult::RecoverableTrustFailure);

    // 4. Expired cert.
    let mut exp_trust = Trust::new(vec![expired], vec![Policy::BasicX509]);
    exp_trust.set_anchors(vec![root]);
    let ev = exp_trust.evaluate(now_unix());
    assert_eq!(ev.status, ERR_SEC_CERTIFICATE_EXPIRED);

    // 5. Self-signed cert trusted directly as an anchor.
    let mut ss_trust = Trust::new(vec![ss.clone()], vec![Policy::BasicX509]);
    ss_trust.set_anchors(vec![ss]);
    let ev = ss_trust.evaluate(now_unix());
    assert_eq!(ev.status, ERR_SEC_SUCCESS);
}

fn parse_der_ecdsa_sig(der: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut outer = Reader::new(der);
    let mut seq = outer.sequence().unwrap();
    let r = seq.unsigned_integer().unwrap().to_vec();
    let s = seq.unsigned_integer().unwrap().to_vec();
    seq.finish().unwrap();
    outer.finish().unwrap();
    (r, s)
}

#[test]
fn ec_keygen_external_rep_and_ecdsa_round_trip() {
    let mut rng = SecRng::from_seed(&[0x5a; 32]);
    let message = b"hello security framework";
    let hash256 = digest(HashAlg::Sha256, message);

    for curve in [Curve::P256, Curve::P384] {
        let fl = curve.field_len();
        let priv_key = SecKey::generate_ec(curve, &mut rng).unwrap();
        assert_eq!(priv_key.key_class, KeyClass::Private);
        assert_eq!(priv_key.bits, (fl * 8) as u32);
        assert!(priv_key.is_algorithm_supported(KeyAlgorithm::EcdsaDigestX962Sha256));
        assert!(priv_key.is_algorithm_supported(KeyAlgorithm::EcdsaMessageX962Sha256));
        assert!(!priv_key.is_algorithm_supported(KeyAlgorithm::RsaDigestPkcs1v15Sha256));

        let pub_key = priv_key.public_key().unwrap();
        assert_eq!(pub_key.key_class, KeyClass::Public);
        assert!(!pub_key.is_algorithm_supported(KeyAlgorithm::EcdsaDigestX962Sha256));

        let priv_rep = priv_key.external_representation().unwrap();
        let pub_rep = pub_key.external_representation().unwrap();
        assert_eq!(priv_rep.len(), 1 + 3 * fl);
        assert_eq!(pub_rep.len(), 1 + 2 * fl);
        assert_eq!(priv_rep[0], 0x04);
        assert_eq!(pub_rep[0], 0x04);
        assert_eq!(&priv_rep[..1 + 2 * fl], pub_rep.as_slice());

        let (x, y) = match &pub_key.material {
            KeyMaterial::EcPublic { x, y, .. } => (x.clone(), y.clone()),
            _ => panic!("expected EC public key"),
        };

        // Sign digest and verify with poly_crypto.
        let sig_der = priv_key.sign(KeyAlgorithm::EcdsaDigestX962Sha256, &hash256).unwrap();
        let (r, s) = parse_der_ecdsa_sig(&sig_der);
        assert!(ec::ecdsa_verify(curve, &x, &y, &hash256, &r, &s));

        // Sign message and verify with poly_crypto.
        let sig_msg_der = priv_key.sign(KeyAlgorithm::EcdsaMessageX962Sha256, message).unwrap();
        let (r2, s2) = parse_der_ecdsa_sig(&sig_msg_der);
        assert!(ec::ecdsa_verify(curve, &x, &y, &hash256, &r2, &s2));
    }
}

#[test]
fn code_and_authorization_models() {
    let task = SecTask::from_self();
    assert!(task.signing_identifier.is_none());
    assert!(task.entitlement("com.apple.security.app-sandbox").is_none());

    let code = SecCode::copy_self();
    assert_eq!(code.check_validity(), ERR_SEC_CS_UNSIGNED);

    let sc = SecStaticCode::with_path("/Applications/Example.app");
    assert_eq!(sc.check_validity(), ERR_SEC_CS_UNSIGNED);

    let req = SecRequirement::new("identifier \"com.example.app\"");
    assert_eq!(req.as_str(), "identifier \"com.example.app\"");

    let mut auth = Authorization::new();
    assert_eq!(auth.set_right("system.privilege.admin", b"allow".to_vec()), ERR_AUTHORIZATION_SUCCESS);
    assert_eq!(auth.get_right("system.privilege.admin"), Some(b"allow".as_slice()));
}

#[test]
fn generic_password_add_find_modify_and_collision_guards() {
    let mut kc = Keychain::new();

    // Chrome OSCrypt-style flow: add -> find -> duplicate -> modify -> delete.
    let id = kc.add_generic_password("Chrome Safe Storage", "Chrome", b"master-key-bytes").unwrap();
    assert!(id > 0);
    assert_eq!(kc.add_generic_password("Chrome Safe Storage", "Chrome", b"other"), Err(ERR_SEC_DUPLICATE_ITEM));
    let found = kc.find_generic_password("Chrome Safe Storage", "Chrome").unwrap();
    assert_eq!(found.attrs.value_data.as_deref(), Some(b"master-key-bytes".as_slice()));

    kc.modify_generic_password("Chrome Safe Storage", "Chrome", b"rotated-key").unwrap();
    let updated = kc.find_generic_password("Chrome Safe Storage", "Chrome").unwrap();
    assert_eq!(updated.attrs.value_data.as_deref(), Some(b"rotated-key".as_slice()));

    // Updating a second item's account to collide with the first returns ERR_SEC_DUPLICATE_ITEM.
    let _id2 = kc.add_generic_password("Chrome Safe Storage", "Chromium", b"second").unwrap();
    let q_chromium = Query {
        class: Some(ItemClass::GenericPassword),
        service: Some(String::from("Chrome Safe Storage")),
        account: Some(String::from("Chromium")),
        ..Query::default()
    };
    let collide =
        kc.update(&q_chromium, &Attributes { account: Some(String::from("Chrome")), ..Attributes::default() });
    assert_eq!(collide, Err(ERR_SEC_DUPLICATE_ITEM));

    // Delete missing returns ERR_SEC_ITEM_NOT_FOUND.
    let q_missing = Query {
        class: Some(ItemClass::GenericPassword),
        service: Some(String::from("NoSuchService")),
        ..Query::default()
    };
    assert_eq!(kc.delete(&q_missing), Err(ERR_SEC_ITEM_NOT_FOUND));
    assert_eq!(kc.update(&q_missing, &Attributes::default()), Err(ERR_SEC_ITEM_NOT_FOUND));
}

#[test]
fn keychain_filtering_for_keys_certs_and_identities() {
    let mut kc = Keychain::new();
    let k_attrs = Attributes {
        label: Some(String::from("Signing Key")),
        application_label: Some(vec![1, 2, 3]),
        application_tag: Some(b"com.example.tag".to_vec()),
        access_group: Some(String::from("TEAM.com.example")),
        key_type: Some(String::from("73")),
        token_id: Some(String::from("com.apple.setoken")),
        ..Attributes::default()
    };
    let _kid = kc.add(ItemClass::Key, k_attrs.clone()).unwrap();
    assert_eq!(kc.add(ItemClass::Key, k_attrs), Err(ERR_SEC_DUPLICATE_ITEM));

    let q_key = Query {
        class: Some(ItemClass::Key),
        application_label: Some(vec![1, 2, 3]),
        application_tag: Some(b"com.example.tag".to_vec()),
        access_group: Some(String::from("TEAM.com.example")),
        key_type: Some(String::from("73")),
        token_id: Some(String::from("com.apple.setoken")),
        limit: Some(MatchLimit::All),
        ..Query::default()
    };
    assert_eq!(kc.copy_matching(&q_key).unwrap().len(), 1);

    let cert_attrs = Attributes { value_data: Some(vec![0x30, 0x82, 0x01]), ..Attributes::default() };
    let _cid = kc.add(ItemClass::Certificate, cert_attrs.clone()).unwrap();
    assert_eq!(kc.add(ItemClass::Certificate, cert_attrs), Err(ERR_SEC_DUPLICATE_ITEM));
}

#[test]
fn rng_large_buffer_and_task_entitlements() {
    let mut rng = SecRng::from_seed(&[0xAB; 32]);
    let mut big = vec![0u8; 512];
    rng.fill_bytes(&mut big);
    assert!(big.iter().any(|&b| b != 0));
    assert_ne!(&big[..256], &big[256..]);

    let mut task = SecTask::from_self();
    task.signing_identifier = Some(String::from("com.google.Chrome"));
    task.entitlements.push((String::from("com.apple.security.cs.allow-jit"), String::from("true")));
    assert_eq!(task.signing_identifier.as_deref(), Some("com.google.Chrome"));
    assert_eq!(task.entitlement("com.apple.security.cs.allow-jit"), Some("true"));
    assert_eq!(task.entitlement("missing"), None);

    let empty_trust = Trust::new(Vec::new(), vec![Policy::BasicX509]);
    assert_eq!(empty_trust.evaluate(now_unix()).status, ERR_SEC_CREATE_CHAIN_FAILED);
    assert_eq!(empty_trust.evaluate(now_unix()).result, TrustResult::Invalid);
}
