use poly_iokit::error::{
    IO_OBJECT_NULL, KERN_INVALID_NAME, MACH_SEND_INVALID_DEST, kIOMainPortDefault, kIORegistryIterateParents,
    kIORegistryIterateRecursively, kIOReturnInvalid, kIOReturnNotFound, kIOReturnSuccess, kIOServicePlane,
};
use poly_iokit::power::{CpuPowerStatus, PowerSourceDesc};
use poly_iokit::{IoKitState, PropertyValue, Registry};

#[test]
fn platform_expert_properties_match_spec_shapes() {
    let reg = Registry::default_vm();
    let ids = reg.match_class("IOPlatformExpertDevice");
    assert_eq!(ids.len(), 1);
    let pe = reg.entry(ids[0]).unwrap();

    // >10 properties per IORegistryEntryCreateCFProperty.yaml
    assert!(pe.properties.len() > 10);
    assert!(pe.conforms_to("IOPlatformExpertDevice"));
    assert!(pe.conforms_to("IOService"));
    assert!(pe.conforms_to("IORegistryEntry"));
    assert!(!pe.conforms_to("NonExistentClass"));
    assert!(!pe.conforms_to(""));

    // IOPlatformUUID: 36 chars, uppercase hex, dashes at 8, 13, 18, 23
    let Some(PropertyValue::String(uuid)) = pe.properties.get("IOPlatformUUID") else {
        panic!("missing IOPlatformUUID string");
    };
    assert_eq!(uuid.len(), 36);
    for (i, ch) in uuid.chars().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            assert_eq!(ch, '-');
        } else {
            assert!(ch.is_ascii_digit() || ('A'..='F').contains(&ch), "unexpected char {ch} at {i}");
        }
    }

    // IOPlatformSerialNumber: 8..=14 uppercase alnum
    let Some(PropertyValue::String(serial)) = pe.properties.get("IOPlatformSerialNumber") else {
        panic!("missing IOPlatformSerialNumber string");
    };
    assert!((8..=14).contains(&serial.len()));
    assert!(serial.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()));

    // model and manufacturer end in NUL byte
    let Some(PropertyValue::Bytes(model)) = pe.properties.get("model") else {
        panic!("missing model bytes");
    };
    assert_eq!(model.last(), Some(&0));
    assert!(model.len() > 1);

    let Some(PropertyValue::Bytes(mfg)) = pe.properties.get("manufacturer") else {
        panic!("missing manufacturer bytes");
    };
    assert_eq!(mfg.last(), Some(&0));
    assert!(mfg.len() > 1);

    // Name formatting fits in io_name_t (128 bytes)
    let name_buf = Registry::format_io_name(&pe.name);
    let nul = name_buf.iter().position(|&b| b == 0).unwrap();
    assert!(nul > 0 && nul < 128);
}

#[test]
fn gpu_and_core_services_match() {
    let reg = Registry::default_vm();

    assert_eq!(reg.match_class("IOSurfaceRoot").len(), 1);
    assert!(reg.match_class("IOService").len() >= 10);
    assert!(reg.match_class("NoSuchClass").is_empty());
    assert!(reg.match_class("").is_empty());

    let gpus = reg.match_class("IOAccelerator");
    assert!(!gpus.is_empty());
    let gpu = reg.entry(gpus[0]).unwrap();
    assert!(gpu.conforms_to("IOAccelerator"));
    assert!(matches!(
        gpu.properties.get("model"),
        Some(PropertyValue::String(s)) if !s.is_empty()
    ));
    assert!(matches!(
        gpu.properties.get("gpu-core-count"),
        Some(PropertyValue::Integer(n)) if *n >= 1
    ));
    assert!(matches!(
        gpu.properties.get("vendor-id"),
        Some(PropertyValue::Bytes(b)) if b.len() == 4
    ));
    assert!(matches!(
        gpu.properties.get("device-id"),
        Some(PropertyValue::Bytes(b)) if b.len() == 4
    ));
    assert!(matches!(
        gpu.properties.get("IOClass"),
        Some(PropertyValue::String(s)) if s == "IOAccelerator"
    ));
    assert!(matches!(gpu.properties.get("IOProviderClass"), Some(PropertyValue::String(_))));
}

#[test]
fn bsd_name_and_entry_id_matching() {
    let reg = Registry::default_vm();
    assert_eq!(reg.match_bsd_name("en0").len(), 1);
    assert_eq!(reg.match_bsd_name("disk0").len(), 1);
    assert!(reg.match_bsd_name("nope9").is_empty());

    let pe_id = reg.match_class("IOPlatformExpertDevice")[0];
    assert_eq!(reg.match_entry_id(pe_id), vec![pe_id]);
    assert!(reg.match_entry_id(999_999).is_empty());
}

#[test]
fn parent_child_traversal_and_invalid_plane() {
    let reg = Registry::default_vm();
    let pe_id = reg.match_class("IOPlatformExpertDevice")[0];
    let gpu_id = reg.match_class("IOAccelerator")[0];

    // Valid plane
    assert_eq!(reg.parent_entry(pe_id, kIOServicePlane), Ok(1));
    assert_eq!(reg.parent_entry(1, kIOServicePlane), Err(kIOReturnNotFound));
    let direct_children = reg.child_entries(pe_id, kIOServicePlane, false).unwrap();
    let recursive_children = reg.child_entries(pe_id, kIOServicePlane, true).unwrap();
    assert!(!direct_children.is_empty());
    assert!(recursive_children.len() > direct_children.len());

    let whole = reg.root_entries(kIOServicePlane, true).unwrap();
    assert!(whole.len() >= recursive_children.len());

    // Invalid plane returns kIOReturnInvalid (0xe00002c0)
    assert_eq!(reg.parent_entry(pe_id, "NoSuchPlane"), Err(kIOReturnInvalid));
    assert_eq!(reg.child_entries(pe_id, "NoSuchPlane", false), Err(kIOReturnInvalid));
    assert_eq!(reg.search_property(gpu_id, "NoSuchPlane", "model", 0), Err(kIOReturnInvalid));

    // Search property: self and parent walk
    assert!(matches!(
        reg.search_property(gpu_id, kIOServicePlane, "model", kIORegistryIterateRecursively),
        Ok(Some(PropertyValue::String(_)))
    ));
    assert!(matches!(
        reg.search_property(
            gpu_id,
            kIOServicePlane,
            "IOPlatformUUID",
            kIORegistryIterateRecursively | kIORegistryIterateParents
        ),
        Ok(Some(PropertyValue::String(_)))
    ));
}

#[test]
fn handles_refcount_identity_and_reuse() {
    let mut state = IoKitState::new();
    let pe_id = state.registry.match_class("IOPlatformExpertDevice")[0];
    let gpu_id = state.registry.match_class("IOAccelerator")[0];

    // release(0) returns 0
    assert_eq!(state.handles.release(IO_OBJECT_NULL), kIOReturnSuccess);

    // Searching twice for the same entry gives the same handle name
    let h1 = state.handles.acquire_entry(pe_id);
    let h2 = state.handles.acquire_entry(pe_id);
    assert_eq!(h1, h2);
    assert_ne!(h1, IO_OBJECT_NULL);
    assert!(state.handles.is_equal(h1, h2));

    let hg = state.handles.acquire_entry(gpu_id);
    assert_ne!(h1, hg);
    assert!(!state.handles.is_equal(h1, hg));
    assert_eq!(state.handles.release(hg), kIOReturnSuccess);

    // Retain once, release 3 times (2 already from acquire_entry + 1 retain)
    assert_eq!(state.handles.retain(h1), kIOReturnSuccess);
    assert_eq!(state.handles.release(h1), kIOReturnSuccess);
    assert_eq!(state.handles.release(h1), kIOReturnSuccess);
    assert_eq!(state.handles.release(h1), kIOReturnSuccess);
    // Subsequent release returns KERN_INVALID_NAME (15)
    assert_eq!(state.handles.release(h1), KERN_INVALID_NAME);
    assert_eq!(state.handles.retain(h1), MACH_SEND_INVALID_DEST);

    // Main port validation
    assert!(state.handles.is_valid_main_port(kIOMainPortDefault));
    assert!(!state.handles.is_valid_main_port(0x1234));
    let port = state.handles.create_main_port();
    assert!(state.handles.is_valid_main_port(port));
    assert_eq!(state.handles.release(port), kIOReturnSuccess);
    assert!(!state.handles.is_valid_main_port(port));

    // 1000 searches each released reuse names without leaking
    for _ in 0..1000 {
        let h = state.handles.acquire_entry(pe_id);
        assert_ne!(h, IO_OBJECT_NULL);
        assert_eq!(state.handles.release(h), kIOReturnSuccess);
    }
    assert_eq!(state.handles.live_count(), 0);

    // 1000 iterators each drained and released reuse names without leaking
    let all = state.registry.match_class("IOService");
    for _ in 0..1000 {
        let it = state.handles.create_iterator(all.clone());
        assert!(state.handles.iterator_is_valid(it));
        let mut count = 0usize;
        loop {
            let obj = state.handles.iterator_next(it);
            if obj == IO_OBJECT_NULL {
                break;
            }
            count += 1;
            assert_eq!(state.handles.release(obj), kIOReturnSuccess);
        }
        assert_eq!(count, all.len());
        assert_eq!(state.handles.iterator_next(it), IO_OBJECT_NULL);
        state.handles.iterator_reset(it);
        let first = state.handles.iterator_next(it);
        assert_ne!(first, IO_OBJECT_NULL);
        assert_eq!(state.handles.release(first), kIOReturnSuccess);
        assert_eq!(state.handles.release(it), kIOReturnSuccess);
    }
    assert_eq!(state.handles.live_count(), 0);
}

#[test]
fn power_hid_and_dynstore_models() {
    let mut state = IoKitState::new();
    let (rc, id) = state.power.create_assertion("PreventUserIdleDisplaySleep", "poly-test");
    assert_eq!(rc, kIOReturnSuccess);
    assert_eq!(state.power.active_count(), 1);
    assert_eq!(state.power.release_assertion(id), kIOReturnSuccess);
    assert_eq!(state.power.release_assertion(id), kIOReturnNotFound);

    let cpu = CpuPowerStatus::nominal();
    assert_eq!(cpu.processor_speed_limit, 100);
    let ps = PowerSourceDesc::default_ac();
    assert!(ps.is_present);
    assert_eq!(ps.current_capacity, 100);

    assert_eq!(poly_iokit::hid::check_access(), 0);
    assert_eq!(state.dynstore.last_error, 0);
}

#[test]
fn platform_planes_power_assertions_and_connect_lifecycle() {
    use poly_iokit::error::{kIODeviceTreePlane, kIOPowerPlane, kIOUSBPlane};
    use poly_iokit::hid::{HidDeviceState, HidElementState, HidManagerState, HidValueState};

    let mut state = IoKitState::new();
    let pe_id = state.registry.match_class("IOPlatformExpertDevice")[0];
    assert!(matches!(
        state.registry.property(pe_id, "product-name"),
        Some(PropertyValue::String(s)) if s == "PolyMac1,1"
    ));
    assert!(matches!(state.registry.property(pe_id, "board-id"), Some(PropertyValue::Bytes(_))));
    assert!(matches!(state.registry.property(pe_id, "system-type"), Some(PropertyValue::Bytes(b)) if b.len() == 4));
    assert!(state.registry.search_property(pe_id, kIODeviceTreePlane, "IOPlatformUUID", 0).unwrap().is_some());
    assert!(state.registry.search_property(pe_id, kIOPowerPlane, "IOPlatformSerialNumber", 0).unwrap().is_some());
    assert!(state.registry.search_property(pe_id, kIOUSBPlane, "IOClass", 0).unwrap().is_some());

    // Multiple power assertions tracked independently and releasable in any order.
    let (r1, a1) = state.power.create_assertion("PreventUserIdleDisplaySleep", "video-playback");
    let (r2, a2) = state.power.create_assertion("PreventUserIdleSystemSleep", "download");
    assert_eq!((r1, r2), (kIOReturnSuccess, kIOReturnSuccess));
    assert_ne!(a1, a2);
    assert_eq!(state.power.active_count(), 2);
    assert_eq!(state.power.assertion_info(a1), Some(("PreventUserIdleDisplaySleep", "video-playback")));
    assert_eq!(state.power.assertion_info(a2), Some(("PreventUserIdleSystemSleep", "download")));
    assert_eq!(state.power.release_assertion(a1), kIOReturnSuccess);
    assert_eq!(state.power.assertion_info(a1), None);
    assert_eq!(state.power.active_count(), 1);
    assert_eq!(state.power.release_assertion(a2), kIOReturnSuccess);
    assert_eq!(state.power.active_count(), 0);

    // Connect handle lifecycle.
    let conn = state.handles.create_connect(pe_id, 1);
    assert_eq!(state.handles.connect_service(conn), Some(pe_id));
    assert_eq!(state.handles.close_connect(conn), kIOReturnSuccess);
    assert_eq!(state.handles.connect_service(conn), None);
    assert_eq!(state.handles.close_connect(conn), MACH_SEND_INVALID_DEST);

    // HID state defaults.
    let mgr = HidManagerState::default();
    assert!(!mgr.opened && !mgr.scheduled);
    let pe_handle = state.handles.acquire_entry(pe_id);
    let dev = HidDeviceState::new(pe_handle);
    assert_eq!(dev.service, pe_handle);
    assert_eq!(state.handles.release(pe_handle), kIOReturnSuccess);
    let elem = HidElementState::default();
    assert_eq!(elem.element_type, 0);
    let val = HidValueState::default();
    assert_eq!(val.length, 0);
}
