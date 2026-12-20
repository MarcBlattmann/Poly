//! Sysfs device-attribute synthesis for input, DRM/KMS, PCI, and virtual
//! character devices.
//!
//! Formats attributes per Linux's public sysfs ABI documentation so that
//! `systemd-udevd` (including `udev-builtin-input_id`), `libudev`, `libinput`,
//! `libdrm`, `wlroots`, `weston`, `KWin`, and `Mutter` discover and classify
//! Poly's devices unchanged.

use crate::uevent::UeventDevice;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use poly_input::codes::{abs, ev, key, rel};
use poly_input::hub::{Bits, DeviceInfo};
use poly_procfs::StaticFsBuilder;

/// `BTN_TOOL_FINGER` (`linux/input-event-codes.h`).
const BTN_TOOL_FINGER: u16 = 0x145;
/// `BTN_STYLUS` (`linux/input-event-codes.h`).
const BTN_STYLUS: u16 = 0x14b;

/// PCI device identity metadata for sysfs (`Documentation/ABI/testing/sysfs-bus-pci`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PciInfo {
    /// PCI slot name, e.g. `"0000:00:02.0"`.
    pub slot: String,
    pub vendor: u16,
    pub device: u16,
    pub subsystem_vendor: u16,
    pub subsystem_device: u16,
    pub revision: u8,
    /// 24-bit class code: `(class << 16) | (subclass << 8) | prog_if`.
    pub class: u32,
}

/// Parent device of an input device in `/sys/devices/...`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputParent {
    /// PS/2 i8042 serio port (`/sys/devices/platform/i8042/serio<n>`).
    PlatformSerio { serio: usize },
    /// Virtio-input or other PCI input function (`/sys/devices/pci0000:00/<slot>`).
    Pci(PciInfo),
}

/// Classification of an input device matching udev's `input_id` rules.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputClass {
    pub input: bool,
    pub keyboard: bool,
    pub key: bool,
    pub mouse: bool,
    pub tablet: bool,
    pub touchpad: bool,
}

/// Format an input capability bitmap in Linux's 64-bit sysfs format:
/// highest non-zero `u64` word as lowercase hex without leading zeros,
/// followed by each lower word as 16-digit zero-padded lowercase hex
/// separated by spaces (or `"0"` if all words are zero).
pub fn format_bitmap(words: &[u64]) -> String {
    let Some(top) = words.iter().rposition(|&w| w != 0) else {
        return String::from("0");
    };
    let mut out = format!("{:x}", words[top]);
    for &w in words[..top].iter().rev() {
        out.push_str(&format!(" {w:016x}"));
    }
    out
}

/// Format an input capability bitmap as a comma-separated list of uppercase
/// hex bit positions with trailing comma (used in `modalias`).
fn format_modalias_bits<const W: usize>(bits: &Bits<W>, max_bit: usize) -> String {
    let mut out = String::new();
    let limit = max_bit.min(W * 64);
    for bit in 0..limit {
        if bits.get(bit as u16) {
            out.push_str(&format!("{bit:X},"));
        }
    }
    out
}

/// Format a Linux `input:` modalias string from `info`.
pub fn format_modalias(info: &DeviceInfo) -> String {
    let id = info.id;
    let c = &info.caps;
    format!(
        "input:b{:04X}v{:04X}p{:04X}e{:04X}-e{}k{}r{}a{}m{}l{}s{}f{}w{}",
        id.bustype,
        id.vendor,
        id.product,
        id.version,
        format_modalias_bits(&c.ev, usize::from(ev::MAX) + 1),
        format_modalias_bits(&c.key, poly_input::codes::KEY_CNT),
        format_modalias_bits(&c.rel, usize::from(rel::MAX) + 1),
        format_modalias_bits(&c.abs, abs::CNT),
        format_modalias_bits(&c.msc, usize::from(poly_input::codes::msc::MAX) + 1),
        format_modalias_bits(&c.led, usize::from(poly_input::codes::led::MAX) + 1),
        format_modalias_bits(&c.snd, usize::from(poly_input::codes::other::SND_MAX) + 1),
        format_modalias_bits(&c.ff, usize::from(poly_input::codes::other::FF_MAX) + 1),
        format_modalias_bits(&c.sw, usize::from(poly_input::codes::other::SW_MAX) + 1),
    )
}

/// Classify an input device (`ID_INPUT*`) from its capability bitmaps.
pub fn classify_input(info: &DeviceInfo) -> InputClass {
    let c = &info.caps;
    let mut cls = InputClass { input: true, ..InputClass::default() };

    let has_ev_key = c.ev.get(ev::KEY);
    let has_ev_rel = c.ev.get(ev::REL);
    let has_ev_abs = c.ev.get(ev::ABS);

    let has_rel_xy = has_ev_rel && c.rel.get(rel::X) && c.rel.get(rel::Y);
    let has_abs_xy = has_ev_abs && c.abs.get(abs::X) && c.abs.get(abs::Y);
    let has_btn_left = has_ev_key && c.key.get(key::BTN_LEFT);
    let has_btn_touch = has_ev_key && c.key.get(key::BTN_TOUCH);
    let has_btn_stylus = has_ev_key && c.key.get(BTN_STYLUS);
    let has_btn_finger = has_ev_key && c.key.get(BTN_TOOL_FINGER);

    if has_rel_xy && has_btn_left {
        cls.mouse = true;
    }
    if has_abs_xy {
        if has_btn_finger && has_btn_touch && !has_btn_stylus {
            cls.touchpad = true;
        } else if has_btn_stylus || has_btn_touch {
            cls.tablet = true;
        } else if has_btn_left {
            // Virtio-tablet / QEMU absolute pointer: reports ABS_X/ABS_Y + BTN_LEFT.
            cls.mouse = true;
        }
    }

    if has_ev_key {
        let mut any_key = false;
        for code in 1..0x100u16 {
            if c.key.get(code) {
                any_key = true;
                break;
            }
        }
        cls.key = any_key;
        // Standard alphabetic/numeric keyboard check (udev's 1..=31 mask / Q..P).
        let mut alpha_mask = 0u32;
        for code in 1..32u16 {
            if c.key.get(code) {
                alpha_mask |= 1u32 << code;
            }
        }
        if info.has_letter_keys() || alpha_mask == 0xffff_fffe {
            cls.keyboard = true;
        }
    }

    cls
}

/// Return `ID_INPUT*` properties corresponding to `info`.
pub fn id_input_props(info: &DeviceInfo) -> Vec<(&'static str, &'static str)> {
    let cls = classify_input(info);
    let mut out = Vec::new();
    if cls.input {
        out.push(("ID_INPUT", "1"));
    }
    if cls.keyboard {
        out.push(("ID_INPUT_KEYBOARD", "1"));
    }
    if cls.key {
        out.push(("ID_INPUT_KEY", "1"));
    }
    if cls.mouse {
        out.push(("ID_INPUT_MOUSE", "1"));
    }
    if cls.tablet {
        out.push(("ID_INPUT_TABLET", "1"));
    }
    if cls.touchpad {
        out.push(("ID_INPUT_TOUCHPAD", "1"));
    }
    out
}

/// Uevent properties for `/sys/.../input/input<n>/uevent`.
pub fn input_device_props(info: &DeviceInfo) -> Vec<(String, String)> {
    let id = info.id;
    let c = &info.caps;
    let mut props = vec![
        ("PRODUCT".into(), format!("{:x}/{:x}/{:x}/{:x}", id.bustype, id.vendor, id.product, id.version)),
        ("NAME".into(), format!("\"{}\"", info.name)),
    ];
    if !info.phys.is_empty() {
        props.push(("PHYS".into(), format!("\"{}\"", info.phys)));
    }
    if !info.uniq.is_empty() {
        props.push(("UNIQ".into(), format!("\"{}\"", info.uniq)));
    }
    props.push(("PROP".into(), format_bitmap(&c.prop.0)));
    props.push(("EV".into(), format_bitmap(&c.ev.0)));
    if c.ev.get(ev::KEY) {
        props.push(("KEY".into(), format_bitmap(&c.key.0)));
    }
    if c.ev.get(ev::REL) {
        props.push(("REL".into(), format_bitmap(&c.rel.0)));
    }
    if c.ev.get(ev::ABS) {
        props.push(("ABS".into(), format_bitmap(&c.abs.0)));
    }
    if c.ev.get(ev::MSC) {
        props.push(("MSC".into(), format_bitmap(&c.msc.0)));
    }
    if c.ev.get(ev::LED) {
        props.push(("LED".into(), format_bitmap(&c.led.0)));
    }
    if c.ev.get(ev::SND) {
        props.push(("SND".into(), format_bitmap(&c.snd.0)));
    }
    if c.ev.get(ev::FF) {
        props.push(("FF".into(), format_bitmap(&c.ff.0)));
    }
    if c.ev.get(ev::SW) {
        props.push(("SW".into(), format_bitmap(&c.sw.0)));
    }
    props.push(("MODALIAS".into(), format_modalias(info)));
    props
}

/// Uevent properties for `/sys/.../input/input<n>/event<n>/uevent`.
pub fn event_device_props(index: usize, major: u32, minor: u32) -> Vec<(String, String)> {
    vec![
        ("MAJOR".into(), format!("{major}")),
        ("MINOR".into(), format!("{minor}")),
        ("DEVNAME".into(), format!("input/event{index}")),
    ]
}

/// Format a Linux `pci:` modalias string from [`PciInfo`].
pub fn pci_modalias(p: &PciInfo) -> String {
    let base = (p.class >> 16) & 0xff;
    let sub = (p.class >> 8) & 0xff;
    let prog = p.class & 0xff;
    format!(
        "pci:v{:08X}d{:08X}sv{:08X}sd{:08X}bc{:02X}sc{:02X}i{:02X}",
        p.vendor, p.device, p.subsystem_vendor, p.subsystem_device, base, sub, prog
    )
}

/// Uevent properties for `/sys/devices/pci0000:00/<slot>/uevent`.
pub fn pci_uevent_props(p: &PciInfo, driver: &str) -> Vec<(String, String)> {
    vec![
        ("DRIVER".into(), driver.to_string()),
        ("PCI_CLASS".into(), format!("{:X}", p.class)),
        ("PCI_ID".into(), format!("{:04X}:{:04X}", p.vendor, p.device)),
        ("PCI_SUBSYS_ID".into(), format!("{:04X}:{:04X}", p.subsystem_vendor, p.subsystem_device)),
        ("PCI_SLOT_NAME".into(), p.slot.clone()),
        ("MODALIAS".into(), pci_modalias(p)),
    ]
}

/// Uevent properties for `/sys/.../drm/<name>/uevent` (`card0`, `renderD128`).
pub fn drm_minor_props(name: &str, major: u32, minor: u32) -> Vec<(String, String)> {
    vec![
        ("MAJOR".into(), format!("{major}")),
        ("MINOR".into(), format!("{minor}")),
        ("DEVNAME".into(), format!("dri/{name}")),
        ("DEVTYPE".into(), "drm_minor".into()),
    ]
}

/// Register a writable `uevent` file on `b` at `path` backed by `dev` and
/// `trigger`.
fn add_uevent_file<F>(b: &mut StaticFsBuilder, path: &str, dev: UeventDevice, trigger: F)
where
    F: Fn(&UeventDevice, &[u8]) -> poly_vfs::Result<usize> + Send + Sync + 'static,
{
    let text = dev.uevent_file_text();
    b.rw_text(path, &text, move |buf| trigger(&dev, buf));
}

/// Populate a PCI device directory under `/sys/devices/pci0000:00/<slot>` and
/// its `/sys/bus/pci/devices/<slot>` link.
///
/// Returns the relative sysfs directory (`"devices/pci0000:00/<slot>"`).
pub fn populate_pci_device<F>(b: &mut StaticFsBuilder, p: &PciInfo, driver: &str, boot_vga: bool, trigger: F) -> String
where
    F: Fn(&UeventDevice, &[u8]) -> poly_vfs::Result<usize> + Send + Sync + 'static,
{
    let pci = format!("devices/pci0000:00/{}", p.slot);
    b.text(&format!("{pci}/vendor"), &format!("{:#06x}\n", p.vendor));
    b.text(&format!("{pci}/device"), &format!("{:#06x}\n", p.device));
    b.text(&format!("{pci}/subsystem_vendor"), &format!("{:#06x}\n", p.subsystem_vendor));
    b.text(&format!("{pci}/subsystem_device"), &format!("{:#06x}\n", p.subsystem_device));
    b.text(&format!("{pci}/revision"), &format!("{:#04x}\n", p.revision));
    b.text(&format!("{pci}/class"), &format!("{:#08x}\n", p.class));
    b.text(&format!("{pci}/modalias"), &format!("{}\n", pci_modalias(p)));
    if boot_vga {
        b.text(&format!("{pci}/boot_vga"), "1\n");
    }
    let dev = UeventDevice::new(&pci, "pci", pci_uevent_props(p, driver));
    add_uevent_file(b, &format!("{pci}/uevent"), dev, trigger);
    b.link(&format!("{pci}/subsystem"), "../../../bus/pci");
    b.link(&format!("bus/pci/devices/{}", p.slot), &format!("../../../{pci}"));
    pci
}

/// Populate the DRM PCI device and its `card0` / `renderD128` minors in sysfs.
pub fn populate_drm_pci<F>(
    b: &mut StaticFsBuilder,
    pci_info: &PciInfo,
    driver: &str,
    minors: &[(&str, u32, u32)],
    trigger: F,
) where
    F: Fn(&UeventDevice, &[u8]) -> poly_vfs::Result<usize> + Clone + Send + Sync + 'static,
{
    let pci = populate_pci_device(b, pci_info, driver, true, trigger.clone());
    for &(name, major, minor) in minors {
        let dir = format!("{pci}/drm/{name}");
        b.text(&format!("{dir}/dev"), &format!("{major}:{minor}\n"));
        let dev = UeventDevice::new(&dir, "drm", drm_minor_props(name, major, minor));
        add_uevent_file(b, &format!("{dir}/uevent"), dev, trigger.clone());
        b.link(&format!("{dir}/device"), "../..");
        b.link(&format!("{dir}/subsystem"), "../../../../../class/drm");
        b.link(&format!("dev/char/{major}:{minor}"), &format!("../../{dir}"));
        b.link(&format!("class/drm/{name}"), &format!("../../{dir}"));
    }
}

/// Populate an input device (`input<index>` and `event<index>`) in sysfs,
/// including `id/*`, `capabilities/*`, `name`, `phys`, `uniq`, `properties`,
/// `modalias`, `dev`, `device`, `subsystem`, `/sys/class/input/*`, and
/// `/sys/dev/char/<major>:<minor>`.
pub fn populate_input_device<F>(
    b: &mut StaticFsBuilder,
    index: usize,
    info: &DeviceInfo,
    parent: &InputParent,
    major: u32,
    minor: u32,
    trigger: F,
) where
    F: Fn(&UeventDevice, &[u8]) -> poly_vfs::Result<usize> + Clone + Send + Sync + 'static,
{
    let (parent_dir, input_subsys_rel, event_subsys_rel) = match parent {
        InputParent::PlatformSerio { serio } => {
            let pdir = format!("devices/platform/i8042/serio{serio}");
            b.dir(&pdir);
            let sdev = UeventDevice::new(&pdir, "serio", vec![("DRIVER".into(), "atkbd".into())]);
            add_uevent_file(b, &format!("{pdir}/uevent"), sdev, trigger.clone());
            b.link(&format!("{pdir}/subsystem"), "../../../../bus/serio");
            b.link(&format!("bus/serio/devices/serio{serio}"), &format!("../../../{pdir}"));
            // Depth of `<pdir>/input/input<n>`: 6 components -> 6 "../"
            (pdir, "../../../../../../class/input", "../../../../../../../class/input")
        }
        InputParent::Pci(pci_info) => {
            let pdir = populate_pci_device(b, pci_info, "virtio-pci", false, trigger.clone());
            // Depth of `devices/pci0000:00/<slot>/input/input<n>`: 5 components -> 5 "../"
            (pdir, "../../../../../class/input", "../../../../../../class/input")
        }
    };

    let input_dir = format!("{parent_dir}/input/input{index}");
    let event_dir = format!("{input_dir}/event{index}");
    let c = &info.caps;

    b.text(&format!("{input_dir}/name"), &format!("{}\n", info.name));
    b.text(&format!("{input_dir}/phys"), &format!("{}\n", info.phys));
    b.text(&format!("{input_dir}/uniq"), &format!("{}\n", info.uniq));
    b.text(&format!("{input_dir}/properties"), &format!("{}\n", format_bitmap(&c.prop.0)));
    b.text(&format!("{input_dir}/modalias"), &format!("{}\n", format_modalias(info)));

    b.text(&format!("{input_dir}/id/bustype"), &format!("{:04x}\n", info.id.bustype));
    b.text(&format!("{input_dir}/id/vendor"), &format!("{:04x}\n", info.id.vendor));
    b.text(&format!("{input_dir}/id/product"), &format!("{:04x}\n", info.id.product));
    b.text(&format!("{input_dir}/id/version"), &format!("{:04x}\n", info.id.version));

    b.text(&format!("{input_dir}/capabilities/ev"), &format!("{}\n", format_bitmap(&c.ev.0)));
    b.text(&format!("{input_dir}/capabilities/key"), &format!("{}\n", format_bitmap(&c.key.0)));
    b.text(&format!("{input_dir}/capabilities/rel"), &format!("{}\n", format_bitmap(&c.rel.0)));
    b.text(&format!("{input_dir}/capabilities/abs"), &format!("{}\n", format_bitmap(&c.abs.0)));
    b.text(&format!("{input_dir}/capabilities/msc"), &format!("{}\n", format_bitmap(&c.msc.0)));
    b.text(&format!("{input_dir}/capabilities/led"), &format!("{}\n", format_bitmap(&c.led.0)));
    b.text(&format!("{input_dir}/capabilities/snd"), &format!("{}\n", format_bitmap(&c.snd.0)));
    b.text(&format!("{input_dir}/capabilities/ff"), &format!("{}\n", format_bitmap(&c.ff.0)));
    b.text(&format!("{input_dir}/capabilities/sw"), &format!("{}\n", format_bitmap(&c.sw.0)));

    let input_dev = UeventDevice::new(&input_dir, "input", input_device_props(info));
    add_uevent_file(b, &format!("{input_dir}/uevent"), input_dev, trigger.clone());
    b.link(&format!("{input_dir}/device"), "../..");
    b.link(&format!("{input_dir}/subsystem"), input_subsys_rel);
    b.link(&format!("class/input/input{index}"), &format!("../../{input_dir}"));

    b.text(&format!("{event_dir}/dev"), &format!("{major}:{minor}\n"));
    let event_dev = UeventDevice::new(&event_dir, "input", event_device_props(index, major, minor));
    add_uevent_file(b, &format!("{event_dir}/uevent"), event_dev, trigger);
    b.link(&format!("{event_dir}/device"), "..");
    b.link(&format!("{event_dir}/subsystem"), event_subsys_rel);
    b.link(&format!("class/input/event{index}"), &format!("../../{event_dir}"));
    b.link(&format!("dev/char/{major}:{minor}"), &format!("../../{event_dir}"));
}

/// Populate a virtual character device (`devices/virtual/<class>/<name>`)
/// with `dev`, writable `uevent`, `subsystem`, `dev/char/<major>:<minor>`,
/// and `class/<class>/<name>`.
pub fn populate_virtual_char<F>(b: &mut StaticFsBuilder, class: &str, name: &str, major: u32, minor: u32, trigger: F)
where
    F: Fn(&UeventDevice, &[u8]) -> poly_vfs::Result<usize> + Send + Sync + 'static,
{
    let dir = format!("devices/virtual/{class}/{name}");
    b.text(&format!("{dir}/dev"), &format!("{major}:{minor}\n"));
    let dev = UeventDevice::new(
        &dir,
        class,
        vec![
            ("MAJOR".into(), format!("{major}")),
            ("MINOR".into(), format!("{minor}")),
            ("DEVNAME".into(), name.into()),
        ],
    );
    add_uevent_file(b, &format!("{dir}/uevent"), dev, trigger);
    b.link(&format!("{dir}/subsystem"), &format!("../../../../class/{class}"));
    b.link(&format!("dev/char/{major}:{minor}"), &format!("../../{dir}"));
    b.link(&format!("class/{class}/{name}"), &format!("../../{dir}"));
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use alloc::sync::Arc;
    use poly_input::codes::bus;
    use poly_input::hub::{Capabilities, InputId};
    use poly_vfs::{FileSystem, Timespec};
    use std::sync::Mutex;

    fn read_path(fs: &poly_procfs::StaticFs, path: &str) -> String {
        let mut ino = fs.root();
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            ino = fs.lookup(ino, seg.as_bytes()).unwrap_or_else(|e| panic!("lookup {path} ({seg}): {e:?}"));
        }
        let mut buf = [0u8; 4096];
        let n = fs.read(ino, 0, &mut buf).unwrap();
        String::from_utf8(buf[..n].to_vec()).unwrap()
    }

    fn readlink_path(fs: &poly_procfs::StaticFs, path: &str) -> String {
        let mut ino = fs.root();
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            ino = fs.lookup(ino, seg.as_bytes()).unwrap();
        }
        String::from_utf8(fs.readlink(ino).unwrap()).unwrap()
    }

    #[test]
    fn bitmap_formats_msb_first_with_64bit_padding() {
        assert_eq!(format_bitmap(&[0, 0, 0]), "0");
        assert_eq!(format_bitmap(&[0x13, 0, 0]), "13");
        assert_eq!(format_bitmap(&[0x5, 0, 0x10000]), "10000 0000000000000000 0000000000000005");
    }

    #[test]
    fn keyboard_and_mouse_classification_and_sysfs_tree() {
        let mut kb =
            DeviceInfo::keyboard("PS/2 Keyboard", InputId { bustype: bus::I8042, vendor: 0, product: 1, version: 0 });
        kb.phys = "i8042/serio0".into();
        let kb_cls = classify_input(&kb);
        assert!(kb_cls.input && kb_cls.keyboard && kb_cls.key && !kb_cls.mouse);
        assert!(id_input_props(&kb).contains(&("ID_INPUT_KEYBOARD", "1")));

        let mut mouse = DeviceInfo::mouse(
            "PS/2 Mouse",
            InputId { bustype: bus::I8042, vendor: 0, product: 2, version: 3 },
            &[key::BTN_LEFT, key::BTN_RIGHT, key::BTN_MIDDLE],
            true,
            false,
        );
        mouse.phys = "i8042/serio1".into();
        let m_cls = classify_input(&mouse);
        assert!(m_cls.input && m_cls.mouse && !m_cls.keyboard);
        assert!(id_input_props(&mouse).contains(&("ID_INPUT_MOUSE", "1")));

        // Virtio-tablet (ABS X/Y + BTN_LEFT) classifies as mouse/pointer.
        let mut tablet_caps = Capabilities::default();
        tablet_caps.ev.set(ev::SYN, true);
        tablet_caps.ev.set(ev::KEY, true);
        tablet_caps.ev.set(ev::ABS, true);
        tablet_caps.key.set(key::BTN_LEFT, true);
        tablet_caps.abs.set(abs::X, true);
        tablet_caps.abs.set(abs::Y, true);
        let mut tablet = DeviceInfo::new(
            "QEMU Virtio Tablet",
            InputId { bustype: bus::VIRTUAL, vendor: 0x1af4, product: 0x0001, version: 1 },
        );
        tablet.phys = "pci-00:05.0/virtio-input".into();
        tablet.caps = tablet_caps;
        assert!(classify_input(&tablet).mouse);

        // Wire sysfs uevent triggers directly into a UeventBus to simulate
        // `udevadm trigger` coldplug end-to-end.
        let bus = Arc::new(Mutex::new(crate::UeventBus::new()));
        let sub = bus.lock().unwrap().register(Arc::new(poly_vfs::WaitQueue::new()));
        bus.lock().unwrap().bind(sub, 0, crate::KERNEL_GROUP_MASK, 42).unwrap();

        let bus_cb = Arc::clone(&bus);
        let emit = move |dev: &UeventDevice, buf: &[u8]| {
            bus_cb.lock().unwrap().trigger(dev, buf).map(|(n, _)| n).map_err(|_| poly_vfs::Errno::EINVAL)
        };

        let mut b = StaticFsBuilder::new("sysfs", poly_vfs::SYSFS_MAGIC, Timespec::default());
        populate_input_device(&mut b, 0, &kb, &InputParent::PlatformSerio { serio: 0 }, 13, 64, emit.clone());
        let pci = PciInfo {
            slot: "0000:00:02.0".into(),
            vendor: 0x1af4,
            device: 0x1050,
            subsystem_vendor: 0x1af4,
            subsystem_device: 0x1100,
            revision: 1,
            class: 0x038000,
        };
        populate_drm_pci(&mut b, &pci, "virtio-pci", &[("card0", 226, 0), ("renderD128", 226, 128)], emit);
        let fs = b.build();

        assert_eq!(read_path(&fs, "devices/platform/i8042/serio0/input/input0/name"), "PS/2 Keyboard\n");
        assert_eq!(read_path(&fs, "devices/platform/i8042/serio0/input/input0/id/bustype"), "0011\n");
        assert_eq!(read_path(&fs, "devices/platform/i8042/serio0/input/input0/id/product"), "0001\n");
        assert_eq!(read_path(&fs, "devices/platform/i8042/serio0/input/input0/event0/dev"), "13:64\n");
        assert_eq!(
            read_path(&fs, "devices/platform/i8042/serio0/input/input0/event0/uevent"),
            "MAJOR=13\nMINOR=64\nDEVNAME=input/event0\n"
        );
        assert_eq!(readlink_path(&fs, "class/input/event0"), "../../devices/platform/i8042/serio0/input/input0/event0");
        assert_eq!(readlink_path(&fs, "dev/char/13:64"), "../../devices/platform/i8042/serio0/input/input0/event0");
        assert_eq!(read_path(&fs, "devices/pci0000:00/0000:00:02.0/boot_vga"), "1\n");
        assert_eq!(read_path(&fs, "devices/pci0000:00/0000:00:02.0/drm/card0/dev"), "226:0\n");
        assert_eq!(
            read_path(&fs, "devices/pci0000:00/0000:00:02.0/drm/card0/uevent"),
            "MAJOR=226\nMINOR=0\nDEVNAME=dri/card0\nDEVTYPE=drm_minor\n"
        );
        assert!(read_path(&fs, "devices/pci0000:00/0000:00:02.0/uevent").contains("MODALIAS=pci:"));

        // Trigger synthetic "add" on event0 and card0; verify both arrive on UeventBus.
        for path in [
            "devices/platform/i8042/serio0/input/input0/event0/uevent",
            "devices/pci0000:00/0000:00:02.0/drm/card0/uevent",
        ] {
            let mut ino = fs.root();
            for seg in path.split('/') {
                ino = fs.lookup(ino, seg.as_bytes()).unwrap();
            }
            assert!(fs.writable_file(ino));
            assert_eq!(fs.write(ino, 0, b"add\n"), Ok(4));
        }

        let mut buf = [0u8; 512];
        let p1 = bus.lock().unwrap().recv(sub, &mut buf, false).unwrap();
        assert!(buf[..p1.len].starts_with(b"add@/devices/platform/i8042/serio0/input/input0/event0\0"));
        assert!(buf[..p1.len].windows(14).any(|w| w == b"DEVNAME=input/"));
        let p2 = bus.lock().unwrap().recv(sub, &mut buf, false).unwrap();
        assert!(buf[..p2.len].starts_with(b"add@/devices/pci0000:00/0000:00:02.0/drm/card0\0"));
        assert!(buf[..p2.len].windows(16).any(|w| w == b"DEVNAME=dri/card"));
    }
}
