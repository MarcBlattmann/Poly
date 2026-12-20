//! Kernel uevent messaging (`NETLINK_KOBJECT_UEVENT`), synthetic uevent
//! triggers, and sysfs attribute synthesis for input, DRM/KMS, PCI, and
//! virtual character devices.
//!
//! This crate is `#![no_std]` and unit-tested on the host. The kernel wires
//! [`UeventBus`] into `AF_NETLINK` / `NETLINK_KOBJECT_UEVENT` sockets and
//! calls the [`sysfs`] builders when populating `/sys`.

#![no_std]

extern crate alloc;

pub mod bus;
pub mod sysfs;
pub mod uevent;

pub use bus::{
    BindError, KERNEL_GROUP_MASK, RecvPacket, SendError, SubId, TriggerError, UDEV_GROUP_MASK, Ucred, UeventBus,
};
pub use sysfs::{
    InputClass, InputParent, PciInfo, classify_input, drm_minor_props, event_device_props, format_bitmap,
    format_modalias, id_input_props, input_device_props, pci_modalias, pci_uevent_props, populate_drm_pci,
    populate_input_device, populate_pci_device, populate_virtual_char,
};
pub use uevent::{Action, SynthTrigger, Uevent, UeventDevice, format_uevent_file};
