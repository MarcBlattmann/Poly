//! IOKit and Mach return codes, port constants, and registry iteration flags.

/// IOKit return status (`IOReturn`).
pub type IOReturn = i32;
/// Mach kernel return status (`kern_return_t`).
pub type KernReturn = i32;
/// IOKit object handle (`io_object_t`).
pub type IoObject = u32;
/// IOKit registry entry handle (`io_registry_entry_t`).
pub type IoRegistryEntry = u32;
/// IOKit service handle (`io_service_t`).
pub type IoService = u32;
/// IOKit iterator handle (`io_iterator_t`).
pub type IoIterator = u32;
/// IOKit user-client connection handle (`io_connect_t`).
pub type IoConnect = u32;
/// Mach port name (`mach_port_t`).
pub type MachPort = u32;
/// IOKit option bitmask (`IOOptionBits`).
pub type IoOptionBits = u32;

/// `IO_OBJECT_NULL`.
pub const IO_OBJECT_NULL: IoObject = 0;

/// Maximum byte length of an `io_name_t` buffer (including trailing NUL).
pub const IO_NAME_MAX: usize = 128;

/// `kIOMainPortDefault`.
pub const kIOMainPortDefault: MachPort = 0;

/// `kIOReturnSuccess` (`0`).
pub const kIOReturnSuccess: IOReturn = 0;
/// `kIOReturnError` (`0xe00002bc`).
pub const kIOReturnError: IOReturn = 0xe000_02bc_u32 as i32;
/// `kIOReturnNoMemory` (`0xe00002bd`).
pub const kIOReturnNoMemory: IOReturn = 0xe000_02bd_u32 as i32;
/// `kIOReturnInvalid` (`0xe00002c0`).
pub const kIOReturnInvalid: IOReturn = 0xe000_02c0_u32 as i32;
/// `kIOReturnBadArgument` (`0xe00002c2`).
pub const kIOReturnBadArgument: IOReturn = 0xe000_02c2_u32 as i32;
/// `kIOReturnUnsupported` (`0xe00002c7`).
pub const kIOReturnUnsupported: IOReturn = 0xe000_02c7_u32 as i32;
/// `kIOReturnNotFound` (`0xe00002f0`).
pub const kIOReturnNotFound: IOReturn = 0xe000_02f0_u32 as i32;

/// `MACH_SEND_INVALID_DEST` (`0x10000003`).
pub const MACH_SEND_INVALID_DEST: KernReturn = 0x1000_0003_u32 as i32;
/// `KERN_INVALID_NAME` (`15`).
pub const KERN_INVALID_NAME: KernReturn = 15;

/// `kIORegistryIterateRecursively`.
pub const kIORegistryIterateRecursively: IoOptionBits = 0x0000_0001;
/// `kIORegistryIterateParents`.
pub const kIORegistryIterateParents: IoOptionBits = 0x0000_0002;

/// Standard I/O Registry plane names.
pub const kIOServicePlane: &str = "IOService";
pub const kIODeviceTreePlane: &str = "IODeviceTree";
pub const kIOPowerPlane: &str = "IOPower";
pub const kIOUSBPlane: &str = "IOUSB";
