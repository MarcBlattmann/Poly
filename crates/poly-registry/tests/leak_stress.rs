use poly_registry::consts::{REG_DWORD, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME};
use poly_registry::hive::{HiveFile, KeyImage};
use poly_registry::{CreateOptions, Registry, Value};

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn registry_open_create_delete_notify_close_churn_has_zero_leaks() {
    let mut reg = Registry::new();
    let baseline_keys = reg.key_count();
    assert_eq!(reg.open_count(), 0);
    assert_eq!(reg.fired_count(), 0);
    assert_eq!(reg.total_pending_requests(), 0);

    let machine = reg.machine();

    for cycle in 0u32..250 {
        let name = utf16(&format!("StressKey_{cycle}"));
        let opts = CreateOptions { class: &[], volatile: true, link: false };
        let (key, _disp) = reg.create_key(machine, &name, opts, u64::from(cycle)).unwrap();
        let open1 = reg.open(key).unwrap();
        let open2 = reg.open(key).unwrap();

        // Register watches on both handles; mutate value to fire one, leave another pending on close.
        reg.notify(open1, REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_NAME, true, u64::from(cycle) * 2).unwrap();
        reg.notify(open2, REG_NOTIFY_CHANGE_NAME, false, u64::from(cycle) * 2 + 1).unwrap();

        reg.set_value(key, &utf16("Val"), REG_DWORD, &cycle.to_le_bytes(), u64::from(cycle)).unwrap();

        // Delete key while still open (tests deferred key deletion until last handle closes).
        reg.delete_key(key, u64::from(cycle)).unwrap();

        // Close handles abruptly in reverse order.
        reg.close(open2);
        reg.close(open1);

        while reg.pop_fired().is_some() {}

        assert_eq!(reg.open_count(), 0, "open handle leak on cycle {cycle}");
        assert_eq!(reg.key_count(), baseline_keys, "key leak on cycle {cycle}");
        assert_eq!(reg.fired_count(), 0, "fired queue leak on cycle {cycle}");
        assert_eq!(reg.total_pending_requests(), 0, "pending watch leak on cycle {cycle}");
    }
}

#[test]
fn registry_external_hive_mount_unmount_reclaims_keys_and_clears_file() {
    let mut reg = Registry::new();
    let baseline_keys = reg.key_count();
    let machine = reg.machine();

    for cycle in 0u32..100 {
        let img = KeyImage {
            name: utf16(&format!("Ext_{cycle}")),
            class: Vec::new(),
            last_write: 0,
            link: false,
            values: vec![Value { name: utf16("K"), kind: REG_DWORD, data: vec![1, 2, 3, 4] }],
            subkeys: vec![KeyImage {
                name: utf16("Child"),
                class: Vec::new(),
                last_write: 0,
                link: false,
                values: Vec::new(),
                subkeys: Vec::new(),
            }],
        };
        let hive_file = HiveFile { sequence: 1, root: img };
        let hive = reg
            .mount_external(machine, &utf16(&format!("Ext_{cycle}")), "C:\\temp\\stress.dat", &hive_file, 0)
            .unwrap();
        let _saved = reg.unmount_hive(hive, 1).unwrap();
        assert!(reg.hive(hive).unloaded);
        assert!(reg.hive(hive).file.is_empty(), "unmounted hive must release file path buffer");
        assert_eq!(reg.key_count(), baseline_keys);
    }
}
