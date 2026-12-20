//! Win32 Job Object sandbox policy (`winnt.h`, `jobapi2.h`).
//!
//! Clean-room model of the structures, flags, validation rules, and
//! enforcement checks used by Chromium's Windows sandbox and NT job objects:
//!
//! - [`BasicLimitInfo`] (`JOBOBJECT_BASIC_LIMIT_INFORMATION`, 64 bytes on x64)
//! - [`ExtendedLimitInfo`] (`JOBOBJECT_EXTENDED_LIMIT_INFORMATION`, 144 bytes on x64)
//! - [`BasicUiRestrictions`] (`JOBOBJECT_BASIC_UI_RESTRICTIONS`, 4 bytes)
//! - [`JobPolicy`]: combined limits, UI restrictions, security flags, nested
//!   job composition, and enforcement predicates.
//!
//! Sources (clean room, `CLEAN_ROOM.md`): Microsoft Learn pages for
//! "Job Objects", `JOBOBJECT_BASIC_LIMIT_INFORMATION`,
//! `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`, `JOBOBJECT_BASIC_UI_RESTRICTIONS`,
//! `JOBOBJECT_SECURITY_LIMIT_INFORMATION`, and public SDK constants from
//! `winnt.h`.

use crate::err::{SecErr, SecResult};

/// `JOBOBJECTINFOCLASS` values (`winnt.h`).
pub mod class {
    pub const BASIC_ACCOUNTING_INFORMATION: u32 = 1;
    pub const BASIC_LIMIT_INFORMATION: u32 = 2;
    pub const BASIC_PROCESS_ID_LIST: u32 = 3;
    pub const BASIC_UI_RESTRICTIONS: u32 = 4;
    pub const SECURITY_LIMIT_INFORMATION: u32 = 5;
    pub const END_OF_JOB_TIME_INFORMATION: u32 = 6;
    pub const ASSOCIATE_COMPLETION_PORT: u32 = 7;
    pub const BASIC_AND_IO_ACCOUNTING_INFORMATION: u32 = 8;
    pub const EXTENDED_LIMIT_INFORMATION: u32 = 9;
}

/// `JOB_OBJECT_LIMIT_*` flags (`winnt.h`).
pub const JOB_OBJECT_LIMIT_WORKINGSET: u32 = 0x0000_0001;
pub const JOB_OBJECT_LIMIT_PROCESS_TIME: u32 = 0x0000_0002;
pub const JOB_OBJECT_LIMIT_JOB_TIME: u32 = 0x0000_0004;
pub const JOB_OBJECT_LIMIT_ACTIVE_PROCESS: u32 = 0x0000_0008;
pub const JOB_OBJECT_LIMIT_AFFINITY: u32 = 0x0000_0010;
pub const JOB_OBJECT_LIMIT_PRIORITY_CLASS: u32 = 0x0000_0020;
pub const JOB_OBJECT_LIMIT_PRESERVE_JOB_TIME: u32 = 0x0000_0040;
pub const JOB_OBJECT_LIMIT_SCHEDULING_CLASS: u32 = 0x0000_0080;
pub const JOB_OBJECT_LIMIT_PROCESS_MEMORY: u32 = 0x0000_0100;
pub const JOB_OBJECT_LIMIT_JOB_MEMORY: u32 = 0x0000_0200;
pub const JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION: u32 = 0x0000_0400;
pub const JOB_OBJECT_LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
pub const JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK: u32 = 0x0000_1000;
pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
pub const JOB_OBJECT_LIMIT_SUBSET_AFFINITY: u32 = 0x0000_4000;

/// Valid flags for `JOBOBJECT_BASIC_LIMIT_INFORMATION`.
pub const JOB_OBJECT_BASIC_LIMIT_VALID_FLAGS: u32 = 0x0000_00FF;
/// Valid flags for `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` (without `SUBSET_AFFINITY`,
/// which requires `AFFINITY`).
pub const JOB_OBJECT_EXTENDED_LIMIT_VALID_FLAGS: u32 = 0x0000_3FFF;

/// Default scheduling class reported by a job without `SCHEDULING_CLASS`.
pub const DEFAULT_SCHEDULING_CLASS: u32 = 5;

/// `JOB_OBJECT_UILIMIT_*` flags (`winnt.h`).
pub const JOB_OBJECT_UILIMIT_NONE: u32 = 0x0000_0000;
pub const JOB_OBJECT_UILIMIT_HANDLES: u32 = 0x0000_0001;
pub const JOB_OBJECT_UILIMIT_READCLIPBOARD: u32 = 0x0000_0002;
pub const JOB_OBJECT_UILIMIT_WRITECLIPBOARD: u32 = 0x0000_0004;
pub const JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS: u32 = 0x0000_0008;
pub const JOB_OBJECT_UILIMIT_DISPLAYSETTINGS: u32 = 0x0000_0010;
pub const JOB_OBJECT_UILIMIT_GLOBALATOMS: u32 = 0x0000_0020;
pub const JOB_OBJECT_UILIMIT_DESKTOP: u32 = 0x0000_0040;
pub const JOB_OBJECT_UILIMIT_EXITWINDOWS: u32 = 0x0000_0080;
pub const JOB_OBJECT_UILIMIT_IME: u32 = 0x0000_0100;

/// All 8 classic UI restrictions (`HANDLES` through `EXITWINDOWS`).
pub const JOB_OBJECT_UILIMIT_ALL_CORE: u32 = JOB_OBJECT_UILIMIT_HANDLES
    | JOB_OBJECT_UILIMIT_READCLIPBOARD
    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
    | JOB_OBJECT_UILIMIT_GLOBALATOMS
    | JOB_OBJECT_UILIMIT_DESKTOP
    | JOB_OBJECT_UILIMIT_EXITWINDOWS;

/// All valid `JOB_OBJECT_UILIMIT_*` bits (`HANDLES` through `IME`).
pub const JOB_OBJECT_UILIMIT_ALL: u32 = JOB_OBJECT_UILIMIT_ALL_CORE | JOB_OBJECT_UILIMIT_IME;

/// `JOB_OBJECT_SECURITY_*` flags (`winnt.h`).
pub const JOB_OBJECT_SECURITY_NO_ADMIN: u32 = 0x0000_0001;
pub const JOB_OBJECT_SECURITY_RESTRICTED_TOKEN: u32 = 0x0000_0002;
pub const JOB_OBJECT_SECURITY_ONLY_TOKEN: u32 = 0x0000_0004;
pub const JOB_OBJECT_SECURITY_FILTER_TOKENS: u32 = 0x0000_0008;
pub const JOB_OBJECT_SECURITY_VALID_FLAGS: u32 = 0x0000_000F;

/// `JOB_OBJECT_MSG_*` completion port notifications (`winnt.h`).
pub const JOB_OBJECT_MSG_END_OF_JOB_TIME: u32 = 1;
pub const JOB_OBJECT_MSG_END_OF_PROCESS_TIME: u32 = 2;
pub const JOB_OBJECT_MSG_ACTIVE_PROCESS_LIMIT: u32 = 3;
pub const JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO: u32 = 4;
pub const JOB_OBJECT_MSG_NEW_PROCESS: u32 = 6;
pub const JOB_OBJECT_MSG_EXIT_PROCESS: u32 = 7;
pub const JOB_OBJECT_MSG_ABNORMAL_EXIT_PROCESS: u32 = 8;
pub const JOB_OBJECT_MSG_PROCESS_MEMORY_LIMIT: u32 = 9;
pub const JOB_OBJECT_MSG_JOB_MEMORY_LIMIT: u32 = 10;

/// Serialized size of `JOBOBJECT_BASIC_LIMIT_INFORMATION` on x64.
pub const BASIC_LIMIT_SIZE: usize = 64;
/// Serialized size of `IO_COUNTERS` (6 × `u64`).
pub const IO_COUNTERS_SIZE: usize = 48;
/// Serialized size of `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` on x64.
pub const EXTENDED_LIMIT_SIZE: usize = 144;
/// Serialized size of `JOBOBJECT_BASIC_UI_RESTRICTIONS`.
pub const UI_RESTRICTIONS_SIZE: usize = 4;

/// A UI operation governed by `JOBOBJECT_BASIC_UI_RESTRICTIONS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiAction {
    /// Accessing USER handles owned by processes outside the job.
    Handles,
    /// Reading the system clipboard.
    ReadClipboard,
    /// Writing to the system clipboard.
    WriteClipboard,
    /// Changing system parameters (`SystemParametersInfo`).
    SystemParameters,
    /// Changing display settings (`ChangeDisplaySettings`).
    DisplaySettings,
    /// Accessing global atoms created outside the job.
    GlobalAtoms,
    /// Creating or switching desktops (`CreateDesktop`, `SwitchDesktop`).
    Desktop,
    /// Logging off or shutting down (`ExitWindowsEx`).
    ExitWindows,
    /// Accessing IMEs or changing IME state.
    Ime,
}

impl UiAction {
    /// All 9 actions modeled by `JOB_OBJECT_UILIMIT_*`.
    pub const ALL: [UiAction; 9] = [
        UiAction::Handles,
        UiAction::ReadClipboard,
        UiAction::WriteClipboard,
        UiAction::SystemParameters,
        UiAction::DisplaySettings,
        UiAction::GlobalAtoms,
        UiAction::Desktop,
        UiAction::ExitWindows,
        UiAction::Ime,
    ];

    /// The corresponding `JOB_OBJECT_UILIMIT_*` bit.
    pub const fn flag(self) -> u32 {
        match self {
            UiAction::Handles => JOB_OBJECT_UILIMIT_HANDLES,
            UiAction::ReadClipboard => JOB_OBJECT_UILIMIT_READCLIPBOARD,
            UiAction::WriteClipboard => JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
            UiAction::SystemParameters => JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
            UiAction::DisplaySettings => JOB_OBJECT_UILIMIT_DISPLAYSETTINGS,
            UiAction::GlobalAtoms => JOB_OBJECT_UILIMIT_GLOBALATOMS,
            UiAction::Desktop => JOB_OBJECT_UILIMIT_DESKTOP,
            UiAction::ExitWindows => JOB_OBJECT_UILIMIT_EXITWINDOWS,
            UiAction::Ime => JOB_OBJECT_UILIMIT_IME,
        }
    }
}

/// Reason a [`JobPolicy`] enforcement check refused an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobViolation {
    /// `active >= limit` under `JOB_OBJECT_LIMIT_ACTIVE_PROCESS`.
    ActiveProcessLimit { limit: u32, active: u32 },
    /// Per-process committed memory exceeds `ProcessMemoryLimit`.
    ProcessMemoryLimit { limit: u64, requested: u64 },
    /// Job-wide committed memory exceeds `JobMemoryLimit`.
    JobMemoryLimit { limit: u64, requested: u64 },
    /// Process CPU time exceeds `PerProcessUserTimeLimit`.
    ProcessTimeLimit { limit: u64, elapsed: u64 },
    /// Job CPU time exceeds `PerJobUserTimeLimit`.
    JobTimeLimit { limit: u64, elapsed: u64 },
    /// Working set bounds violate `MinimumWorkingSetSize` / `MaximumWorkingSetSize`.
    WorkingSetLimit { min: u64, max: u64, size: u64 },
    /// Blocked by `JOBOBJECT_BASIC_UI_RESTRICTIONS`.
    UiRestricted(UiAction),
    /// `CREATE_BREAKAWAY_FROM_JOB` requested without `JOB_OBJECT_LIMIT_BREAKAWAY_OK`.
    BreakawayDenied,
    /// Process token violates `JOBOBJECT_SECURITY_LIMIT_INFORMATION` flags.
    SecurityPolicyDenied(u32),
}

impl JobViolation {
    /// The `JOB_OBJECT_MSG_*` notification code associated with this violation, if any.
    pub const fn notification_msg(self) -> Option<u32> {
        match self {
            JobViolation::ActiveProcessLimit { .. } => Some(JOB_OBJECT_MSG_ACTIVE_PROCESS_LIMIT),
            JobViolation::ProcessMemoryLimit { .. } => Some(JOB_OBJECT_MSG_PROCESS_MEMORY_LIMIT),
            JobViolation::JobMemoryLimit { .. } => Some(JOB_OBJECT_MSG_JOB_MEMORY_LIMIT),
            JobViolation::ProcessTimeLimit { .. } => Some(JOB_OBJECT_MSG_END_OF_PROCESS_TIME),
            JobViolation::JobTimeLimit { .. } => Some(JOB_OBJECT_MSG_END_OF_JOB_TIME),
            _ => None,
        }
    }
}

/// `IO_COUNTERS` (`winnt.h`, 48 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct IoCounters {
    pub read_operation_count: u64,
    pub write_operation_count: u64,
    pub other_operation_count: u64,
    pub read_transfer_count: u64,
    pub write_transfer_count: u64,
    pub other_transfer_count: u64,
}

impl IoCounters {
    /// Encode to 48 little-endian bytes.
    pub fn to_bytes(&self) -> [u8; IO_COUNTERS_SIZE] {
        let mut out = [0u8; IO_COUNTERS_SIZE];
        let vals = [
            self.read_operation_count,
            self.write_operation_count,
            self.other_operation_count,
            self.read_transfer_count,
            self.write_transfer_count,
            self.other_transfer_count,
        ];
        for (i, v) in vals.into_iter().enumerate() {
            out[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        out
    }

    /// Decode from 48 little-endian bytes.
    pub fn from_bytes(bytes: &[u8]) -> SecResult<Self> {
        if bytes.len() < IO_COUNTERS_SIZE {
            return Err(SecErr::BufferTooSmall);
        }
        let u64_at = |o: usize| {
            u64::from_le_bytes([
                bytes[o],
                bytes[o + 1],
                bytes[o + 2],
                bytes[o + 3],
                bytes[o + 4],
                bytes[o + 5],
                bytes[o + 6],
                bytes[o + 7],
            ])
        };
        Ok(Self {
            read_operation_count: u64_at(0),
            write_operation_count: u64_at(8),
            other_operation_count: u64_at(16),
            read_transfer_count: u64_at(24),
            write_transfer_count: u64_at(32),
            other_transfer_count: u64_at(40),
        })
    }
}

/// `JOBOBJECT_BASIC_LIMIT_INFORMATION` (`winnt.h`, 64 bytes on x64).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BasicLimitInfo {
    /// `PerProcessUserTimeLimit` in 100-ns units.
    pub per_process_user_time_limit: u64,
    /// `PerJobUserTimeLimit` in 100-ns units.
    pub per_job_user_time_limit: u64,
    /// Bitmask of `JOB_OBJECT_LIMIT_*`.
    pub limit_flags: u32,
    /// `MinimumWorkingSetSize` in bytes (page-aligned when active).
    pub minimum_working_set_size: u64,
    /// `MaximumWorkingSetSize` in bytes (page-aligned when active).
    pub maximum_working_set_size: u64,
    /// `ActiveProcessLimit`.
    pub active_process_limit: u32,
    /// `Affinity` bitmask.
    pub affinity: u64,
    /// `PriorityClass` (NT priority class 0..=6).
    pub priority_class: u32,
    /// `SchedulingClass` (0..=9, defaults to 5).
    pub scheduling_class: u32,
}

impl Default for BasicLimitInfo {
    fn default() -> Self {
        Self {
            per_process_user_time_limit: 0,
            per_job_user_time_limit: 0,
            limit_flags: 0,
            minimum_working_set_size: 0,
            maximum_working_set_size: 0,
            active_process_limit: 0,
            affinity: 0,
            priority_class: 0,
            scheduling_class: DEFAULT_SCHEDULING_CLASS,
        }
    }
}

impl BasicLimitInfo {
    /// Validate flags and field constraints (matching NT `NtSetInformationJobObject`).
    /// When `extended` is true, extended limit flags are permitted.
    pub fn validate(&self, extended: bool) -> SecResult<()> {
        let flags = self.limit_flags;
        let valid = if extended {
            JOB_OBJECT_EXTENDED_LIMIT_VALID_FLAGS
                | if flags & JOB_OBJECT_LIMIT_AFFINITY != 0 { JOB_OBJECT_LIMIT_SUBSET_AFFINITY } else { 0 }
        } else {
            JOB_OBJECT_BASIC_LIMIT_VALID_FLAGS
        };
        if flags & !valid != 0 {
            return Err(SecErr::InvalidParameter);
        }
        if flags & JOB_OBJECT_LIMIT_PROCESS_TIME != 0 && self.per_process_user_time_limit == 0 {
            return Err(SecErr::InvalidParameter);
        }
        if flags & JOB_OBJECT_LIMIT_WORKINGSET != 0 {
            let min = self.minimum_working_set_size;
            let max = self.maximum_working_set_size;
            if max == 0 || min > max || !min.is_multiple_of(4096) || !max.is_multiple_of(4096) {
                return Err(SecErr::InvalidParameter);
            }
        }
        if flags & JOB_OBJECT_LIMIT_AFFINITY != 0 && (self.affinity == 0 || self.affinity >> 32 != 0) {
            return Err(SecErr::InvalidParameter);
        }
        if flags & JOB_OBJECT_LIMIT_PRIORITY_CLASS != 0 && self.priority_class > 6 {
            return Err(SecErr::InvalidParameter);
        }
        if flags & JOB_OBJECT_LIMIT_SCHEDULING_CLASS != 0 && self.scheduling_class > 9 {
            return Err(SecErr::InvalidParameter);
        }
        Ok(())
    }

    /// Normalize the structure to keep only the fields selected by `limit_flags`.
    pub fn normalized(&self) -> Self {
        let f = self.limit_flags;
        Self {
            per_process_user_time_limit: if f & JOB_OBJECT_LIMIT_PROCESS_TIME != 0 {
                self.per_process_user_time_limit
            } else {
                0
            },
            per_job_user_time_limit: if f & JOB_OBJECT_LIMIT_JOB_TIME != 0 { self.per_job_user_time_limit } else { 0 },
            limit_flags: f & !JOB_OBJECT_LIMIT_PRESERVE_JOB_TIME,
            minimum_working_set_size: if f & JOB_OBJECT_LIMIT_WORKINGSET != 0 {
                self.minimum_working_set_size
            } else {
                0
            },
            maximum_working_set_size: if f & JOB_OBJECT_LIMIT_WORKINGSET != 0 {
                self.maximum_working_set_size
            } else {
                0
            },
            active_process_limit: if f & JOB_OBJECT_LIMIT_ACTIVE_PROCESS != 0 { self.active_process_limit } else { 0 },
            affinity: if f & JOB_OBJECT_LIMIT_AFFINITY != 0 { self.affinity } else { 0 },
            priority_class: if f & JOB_OBJECT_LIMIT_PRIORITY_CLASS != 0 { self.priority_class } else { 0 },
            scheduling_class: if f & JOB_OBJECT_LIMIT_SCHEDULING_CLASS != 0 {
                self.scheduling_class
            } else {
                DEFAULT_SCHEDULING_CLASS
            },
        }
    }

    /// Encode to 64 little-endian bytes (`JOBOBJECT_BASIC_LIMIT_INFORMATION` on x64).
    pub fn to_bytes(&self) -> [u8; BASIC_LIMIT_SIZE] {
        let mut b = [0u8; BASIC_LIMIT_SIZE];
        b[0..8].copy_from_slice(&self.per_process_user_time_limit.to_le_bytes());
        b[8..16].copy_from_slice(&self.per_job_user_time_limit.to_le_bytes());
        b[16..20].copy_from_slice(&self.limit_flags.to_le_bytes());
        // Bytes 20..24 are alignment padding before MinimumWorkingSetSize.
        b[24..32].copy_from_slice(&self.minimum_working_set_size.to_le_bytes());
        b[32..40].copy_from_slice(&self.maximum_working_set_size.to_le_bytes());
        b[40..44].copy_from_slice(&self.active_process_limit.to_le_bytes());
        // Bytes 44..48 are alignment padding before Affinity.
        b[48..56].copy_from_slice(&self.affinity.to_le_bytes());
        b[56..60].copy_from_slice(&self.priority_class.to_le_bytes());
        b[60..64].copy_from_slice(&self.scheduling_class.to_le_bytes());
        b
    }

    /// Decode from 64 little-endian bytes (`JOBOBJECT_BASIC_LIMIT_INFORMATION` on x64).
    pub fn from_bytes(bytes: &[u8]) -> SecResult<Self> {
        if bytes.len() < BASIC_LIMIT_SIZE {
            return Err(SecErr::BufferTooSmall);
        }
        let u32_at = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
        let u64_at = |o: usize| {
            u64::from_le_bytes([
                bytes[o],
                bytes[o + 1],
                bytes[o + 2],
                bytes[o + 3],
                bytes[o + 4],
                bytes[o + 5],
                bytes[o + 6],
                bytes[o + 7],
            ])
        };
        Ok(Self {
            per_process_user_time_limit: u64_at(0),
            per_job_user_time_limit: u64_at(8),
            limit_flags: u32_at(16),
            minimum_working_set_size: u64_at(24),
            maximum_working_set_size: u64_at(32),
            active_process_limit: u32_at(40),
            affinity: u64_at(48),
            priority_class: u32_at(56),
            scheduling_class: u32_at(60),
        })
    }
}

/// `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` (`winnt.h`, 144 bytes on x64).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExtendedLimitInfo {
    pub basic: BasicLimitInfo,
    pub io_info: IoCounters,
    pub process_memory_limit: u64,
    pub job_memory_limit: u64,
    pub peak_process_memory_used: u64,
    pub peak_job_memory_used: u64,
}

impl ExtendedLimitInfo {
    /// Validate extended limit flags and memory limits.
    pub fn validate(&self) -> SecResult<()> {
        self.basic.validate(true)?;
        if self.basic.limit_flags & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0 && self.process_memory_limit == 0 {
            return Err(SecErr::InvalidParameter);
        }
        Ok(())
    }

    /// Normalize the structure to keep only fields enabled by `limit_flags`.
    pub fn normalized(&self) -> Self {
        let f = self.basic.limit_flags;
        Self {
            basic: self.basic.normalized(),
            io_info: IoCounters::default(),
            process_memory_limit: if f & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0 { self.process_memory_limit } else { 0 },
            job_memory_limit: if f & JOB_OBJECT_LIMIT_JOB_MEMORY != 0 { self.job_memory_limit } else { 0 },
            peak_process_memory_used: self.peak_process_memory_used,
            peak_job_memory_used: self.peak_job_memory_used,
        }
    }

    /// Encode to 144 little-endian bytes (`JOBOBJECT_EXTENDED_LIMIT_INFORMATION` on x64).
    pub fn to_bytes(&self) -> [u8; EXTENDED_LIMIT_SIZE] {
        let mut b = [0u8; EXTENDED_LIMIT_SIZE];
        b[0..64].copy_from_slice(&self.basic.to_bytes());
        b[64..112].copy_from_slice(&self.io_info.to_bytes());
        b[112..120].copy_from_slice(&self.process_memory_limit.to_le_bytes());
        b[120..128].copy_from_slice(&self.job_memory_limit.to_le_bytes());
        b[128..136].copy_from_slice(&self.peak_process_memory_used.to_le_bytes());
        b[136..144].copy_from_slice(&self.peak_job_memory_used.to_le_bytes());
        b
    }

    /// Decode from 144 little-endian bytes (`JOBOBJECT_EXTENDED_LIMIT_INFORMATION` on x64).
    pub fn from_bytes(bytes: &[u8]) -> SecResult<Self> {
        if bytes.len() < EXTENDED_LIMIT_SIZE {
            return Err(SecErr::BufferTooSmall);
        }
        let u64_at = |o: usize| {
            u64::from_le_bytes([
                bytes[o],
                bytes[o + 1],
                bytes[o + 2],
                bytes[o + 3],
                bytes[o + 4],
                bytes[o + 5],
                bytes[o + 6],
                bytes[o + 7],
            ])
        };
        Ok(Self {
            basic: BasicLimitInfo::from_bytes(&bytes[0..64])?,
            io_info: IoCounters::from_bytes(&bytes[64..112])?,
            process_memory_limit: u64_at(112),
            job_memory_limit: u64_at(120),
            peak_process_memory_used: u64_at(128),
            peak_job_memory_used: u64_at(136),
        })
    }
}

/// `JOBOBJECT_BASIC_UI_RESTRICTIONS` (`winnt.h`, 4 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BasicUiRestrictions {
    pub ui_restrictions_class: u32,
}

impl BasicUiRestrictions {
    pub const fn new(flags: u32) -> Self {
        Self { ui_restrictions_class: flags }
    }

    /// Validate that only known `JOB_OBJECT_UILIMIT_*` bits are set.
    pub fn validate(&self) -> SecResult<()> {
        if self.ui_restrictions_class & !JOB_OBJECT_UILIMIT_ALL != 0 {
            return Err(SecErr::InvalidParameter);
        }
        Ok(())
    }

    /// Whether `action` is restricted (blocked).
    pub const fn is_restricted(&self, action: UiAction) -> bool {
        self.ui_restrictions_class & action.flag() != 0
    }

    /// Encode to 4 little-endian bytes.
    pub const fn to_bytes(&self) -> [u8; UI_RESTRICTIONS_SIZE] {
        self.ui_restrictions_class.to_le_bytes()
    }

    /// Decode and validate from 4 little-endian bytes.
    pub fn from_bytes(bytes: &[u8]) -> SecResult<Self> {
        if bytes.len() < UI_RESTRICTIONS_SIZE {
            return Err(SecErr::BufferTooSmall);
        }
        let v = Self { ui_restrictions_class: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) };
        v.validate()?;
        Ok(v)
    }
}

/// Combined sandbox policy for a Windows job object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JobPolicy {
    pub limits: ExtendedLimitInfo,
    pub ui: BasicUiRestrictions,
    /// `JOB_OBJECT_SECURITY_*` flags (`NO_ADMIN`, `RESTRICTED_TOKEN`, ...).
    pub security_flags: u32,
}

impl JobPolicy {
    /// An unrestricted job policy.
    pub fn new() -> Self {
        Self::default()
    }

    /// Chromium's classic renderer sandbox job policy:
    /// - `ACTIVE_PROCESS_LIMIT = 0` (no child processes may be spawned)
    /// - `KILL_ON_JOB_CLOSE`
    /// - `DIE_ON_UNHANDLED_EXCEPTION`
    /// - All 8 core `JOB_OBJECT_UILIMIT_*` flags enabled
    /// - `JOB_OBJECT_SECURITY_NO_ADMIN | JOB_OBJECT_SECURITY_RESTRICTED_TOKEN`
    pub fn chrome_renderer_preset() -> Self {
        Self {
            limits: ExtendedLimitInfo {
                basic: BasicLimitInfo {
                    limit_flags: JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                        | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
                    active_process_limit: 0,
                    ..BasicLimitInfo::default()
                },
                ..ExtendedLimitInfo::default()
            },
            ui: BasicUiRestrictions::new(JOB_OBJECT_UILIMIT_ALL_CORE),
            security_flags: JOB_OBJECT_SECURITY_NO_ADMIN | JOB_OBJECT_SECURITY_RESTRICTED_TOKEN,
        }
    }

    /// Apply and validate `JOBOBJECT_BASIC_LIMIT_INFORMATION`.
    pub fn set_basic_limits(&mut self, info: BasicLimitInfo) -> SecResult<()> {
        info.validate(false)?;
        self.limits.basic = info.normalized();
        Ok(())
    }

    /// Apply and validate `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`.
    pub fn set_extended_limits(&mut self, info: ExtendedLimitInfo) -> SecResult<()> {
        info.validate()?;
        self.limits = info.normalized();
        Ok(())
    }

    /// Apply and validate `JOBOBJECT_BASIC_UI_RESTRICTIONS`.
    pub fn set_ui_restrictions(&mut self, ui: BasicUiRestrictions) -> SecResult<()> {
        ui.validate()?;
        self.ui = ui;
        Ok(())
    }

    /// Apply and validate `JOB_OBJECT_SECURITY_*` flags.
    pub fn set_security_flags(&mut self, flags: u32) -> SecResult<()> {
        if flags & !JOB_OBJECT_SECURITY_VALID_FLAGS != 0 {
            return Err(SecErr::InvalidParameter);
        }
        self.security_flags = flags;
        Ok(())
    }

    /// Whether `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` is active.
    pub const fn kill_on_close(&self) -> bool {
        self.limits.basic.limit_flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0
    }

    /// Whether `JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION` is active.
    pub const fn die_on_unhandled_exception(&self) -> bool {
        self.limits.basic.limit_flags & JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION != 0
    }

    /// Check whether a process may be assigned when `active_count` processes
    /// are currently active in the job.
    pub const fn can_assign_process(&self, active_count: u32) -> Result<(), JobViolation> {
        let f = self.limits.basic.limit_flags;
        let limit = self.limits.basic.active_process_limit;
        if f & JOB_OBJECT_LIMIT_ACTIVE_PROCESS != 0 && active_count >= limit {
            return Err(JobViolation::ActiveProcessLimit { limit, active: active_count });
        }
        Ok(())
    }

    /// Decide whether a newly created child process joins this job:
    /// - If `requested_breakaway` is true (`CREATE_BREAKAWAY_FROM_JOB`),
    ///   succeeds with `Ok(false)` (child breaks away) only if `BREAKAWAY_OK` is set;
    ///   otherwise returns `Err(JobViolation::BreakawayDenied)`.
    /// - Otherwise returns `Ok(false)` if `SILENT_BREAKAWAY_OK` is set, else `Ok(true)`.
    pub const fn check_child_creation(&self, requested_breakaway: bool) -> Result<bool, JobViolation> {
        let f = self.limits.basic.limit_flags;
        if requested_breakaway {
            if f & JOB_OBJECT_LIMIT_BREAKAWAY_OK != 0 { Ok(false) } else { Err(JobViolation::BreakawayDenied) }
        } else {
            Ok(f & JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK == 0)
        }
    }

    /// Enforce `ProcessMemoryLimit` for a process requesting `bytes` of private commit.
    pub const fn check_process_memory(&self, bytes: u64) -> Result<(), JobViolation> {
        let f = self.limits.basic.limit_flags;
        let limit = self.limits.process_memory_limit;
        if f & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0 && bytes > limit {
            return Err(JobViolation::ProcessMemoryLimit { limit, requested: bytes });
        }
        Ok(())
    }

    /// Enforce `JobMemoryLimit` for total committed memory across the job.
    pub const fn check_job_memory(&self, total_bytes: u64) -> Result<(), JobViolation> {
        let f = self.limits.basic.limit_flags;
        let limit = self.limits.job_memory_limit;
        if f & JOB_OBJECT_LIMIT_JOB_MEMORY != 0 && total_bytes > limit {
            return Err(JobViolation::JobMemoryLimit { limit, requested: total_bytes });
        }
        Ok(())
    }

    /// Enforce working set bounds for a process working set of `size` bytes.
    pub const fn check_working_set(&self, size: u64) -> Result<(), JobViolation> {
        let b = &self.limits.basic;
        if b.limit_flags & JOB_OBJECT_LIMIT_WORKINGSET != 0
            && (size < b.minimum_working_set_size || size > b.maximum_working_set_size)
        {
            return Err(JobViolation::WorkingSetLimit {
                min: b.minimum_working_set_size,
                max: b.maximum_working_set_size,
                size,
            });
        }
        Ok(())
    }

    /// Enforce `PerProcessUserTimeLimit` (in 100-ns ticks).
    pub const fn check_process_time(&self, elapsed_100ns: u64) -> Result<(), JobViolation> {
        let b = &self.limits.basic;
        if b.limit_flags & JOB_OBJECT_LIMIT_PROCESS_TIME != 0 && elapsed_100ns > b.per_process_user_time_limit {
            return Err(JobViolation::ProcessTimeLimit {
                limit: b.per_process_user_time_limit,
                elapsed: elapsed_100ns,
            });
        }
        Ok(())
    }

    /// Enforce `PerJobUserTimeLimit` (in 100-ns ticks).
    pub const fn check_job_time(&self, elapsed_100ns: u64) -> Result<(), JobViolation> {
        let b = &self.limits.basic;
        if b.limit_flags & JOB_OBJECT_LIMIT_JOB_TIME != 0 && elapsed_100ns > b.per_job_user_time_limit {
            return Err(JobViolation::JobTimeLimit { limit: b.per_job_user_time_limit, elapsed: elapsed_100ns });
        }
        Ok(())
    }

    /// Check whether `action` is permitted by `JOBOBJECT_BASIC_UI_RESTRICTIONS`.
    pub const fn check_ui_action(&self, action: UiAction) -> Result<(), JobViolation> {
        if self.ui.is_restricted(action) { Err(JobViolation::UiRestricted(action)) } else { Ok(()) }
    }

    /// Whether `action` is permitted by `JOBOBJECT_BASIC_UI_RESTRICTIONS`.
    pub const fn ui_allows(&self, action: UiAction) -> bool {
        !self.ui.is_restricted(action)
    }

    /// Check a process token's attributes against `JOBOBJECT_SECURITY_LIMIT_INFORMATION`.
    pub const fn check_security_token(&self, admin_enabled: bool, has_restrictions: bool) -> Result<(), JobViolation> {
        if self.security_flags & JOB_OBJECT_SECURITY_NO_ADMIN != 0 && admin_enabled {
            return Err(JobViolation::SecurityPolicyDenied(JOB_OBJECT_SECURITY_NO_ADMIN));
        }
        if self.security_flags & JOB_OBJECT_SECURITY_RESTRICTED_TOKEN != 0 && !has_restrictions {
            return Err(JobViolation::SecurityPolicyDenied(JOB_OBJECT_SECURITY_RESTRICTED_TOKEN));
        }
        Ok(())
    }

    /// Compute the effective policy of a nested child job under `parent`:
    /// UI restrictions, security flags, `KILL_ON_JOB_CLOSE`, and
    /// `DIE_ON_UNHANDLED_EXCEPTION` union; numeric limits take the tighter bound.
    pub fn combine_with_parent(&self, parent: &JobPolicy) -> JobPolicy {
        let min_opt = |fa: bool, a: u64, fb: bool, b: u64| -> (bool, u64) {
            match (fa, fb) {
                (true, true) => (true, a.min(b)),
                (true, false) => (true, a),
                (false, true) => (true, b),
                (false, false) => (false, 0),
            }
        };
        let min_opt32 = |fa: bool, a: u32, fb: bool, b: u32| -> (bool, u32) {
            let (has, v) = min_opt(fa, u64::from(a), fb, u64::from(b));
            (has, v as u32)
        };
        let sf = self.limits.basic.limit_flags;
        let pf = parent.limits.basic.limit_flags;
        let sb = &self.limits.basic;
        let pb = &parent.limits.basic;

        let mut flags = 0u32;
        if (sf | pf) & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0 {
            flags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        }
        if (sf | pf) & JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION != 0 {
            flags |= JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        }
        // Breakaway is governed by the innermost job's explicit permission unless disallowed.
        if (sf & pf) & JOB_OBJECT_LIMIT_BREAKAWAY_OK != 0 {
            flags |= JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        }
        if (sf & pf) & JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK != 0 {
            flags |= JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        }

        let (has_active, active) = min_opt32(
            sf & JOB_OBJECT_LIMIT_ACTIVE_PROCESS != 0,
            sb.active_process_limit,
            pf & JOB_OBJECT_LIMIT_ACTIVE_PROCESS != 0,
            pb.active_process_limit,
        );
        if has_active {
            flags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        }

        let (has_pmem, pmem) = min_opt(
            sf & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0,
            self.limits.process_memory_limit,
            pf & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0,
            parent.limits.process_memory_limit,
        );
        if has_pmem {
            flags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        }

        let (has_jmem, jmem) = min_opt(
            sf & JOB_OBJECT_LIMIT_JOB_MEMORY != 0,
            self.limits.job_memory_limit,
            pf & JOB_OBJECT_LIMIT_JOB_MEMORY != 0,
            parent.limits.job_memory_limit,
        );
        if has_jmem {
            flags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
        }

        let (has_ptime, ptime) = min_opt(
            sf & JOB_OBJECT_LIMIT_PROCESS_TIME != 0,
            sb.per_process_user_time_limit,
            pf & JOB_OBJECT_LIMIT_PROCESS_TIME != 0,
            pb.per_process_user_time_limit,
        );
        if has_ptime {
            flags |= JOB_OBJECT_LIMIT_PROCESS_TIME;
        }

        let (has_jtime, jtime) = min_opt(
            sf & JOB_OBJECT_LIMIT_JOB_TIME != 0,
            sb.per_job_user_time_limit,
            pf & JOB_OBJECT_LIMIT_JOB_TIME != 0,
            pb.per_job_user_time_limit,
        );
        if has_jtime {
            flags |= JOB_OBJECT_LIMIT_JOB_TIME;
        }

        let (has_aff, affinity) = match (sf & JOB_OBJECT_LIMIT_AFFINITY != 0, pf & JOB_OBJECT_LIMIT_AFFINITY != 0) {
            (true, true) => (true, sb.affinity & pb.affinity),
            (true, false) => (true, sb.affinity),
            (false, true) => (true, pb.affinity),
            (false, false) => (false, 0),
        };
        if has_aff {
            flags |= JOB_OBJECT_LIMIT_AFFINITY;
        }

        let (has_ws, min_ws, max_ws) =
            match (sf & JOB_OBJECT_LIMIT_WORKINGSET != 0, pf & JOB_OBJECT_LIMIT_WORKINGSET != 0) {
                (true, true) => (
                    true,
                    sb.minimum_working_set_size.max(pb.minimum_working_set_size),
                    sb.maximum_working_set_size.min(pb.maximum_working_set_size),
                ),
                (true, false) => (true, sb.minimum_working_set_size, sb.maximum_working_set_size),
                (false, true) => (true, pb.minimum_working_set_size, pb.maximum_working_set_size),
                (false, false) => (false, 0, 0),
            };
        if has_ws {
            flags |= JOB_OBJECT_LIMIT_WORKINGSET;
        }

        let (has_prio, prio) = min_opt32(
            sf & JOB_OBJECT_LIMIT_PRIORITY_CLASS != 0,
            sb.priority_class,
            pf & JOB_OBJECT_LIMIT_PRIORITY_CLASS != 0,
            pb.priority_class,
        );
        if has_prio {
            flags |= JOB_OBJECT_LIMIT_PRIORITY_CLASS;
        }

        let (has_sched, sched) = min_opt32(
            sf & JOB_OBJECT_LIMIT_SCHEDULING_CLASS != 0,
            sb.scheduling_class,
            pf & JOB_OBJECT_LIMIT_SCHEDULING_CLASS != 0,
            pb.scheduling_class,
        );
        if has_sched {
            flags |= JOB_OBJECT_LIMIT_SCHEDULING_CLASS;
        }

        JobPolicy {
            limits: ExtendedLimitInfo {
                basic: BasicLimitInfo {
                    per_process_user_time_limit: ptime,
                    per_job_user_time_limit: jtime,
                    limit_flags: flags,
                    minimum_working_set_size: min_ws,
                    maximum_working_set_size: max_ws,
                    active_process_limit: active,
                    affinity,
                    priority_class: prio,
                    scheduling_class: if has_sched { sched } else { DEFAULT_SCHEDULING_CLASS },
                },
                io_info: IoCounters::default(),
                process_memory_limit: pmem,
                job_memory_limit: jmem,
                peak_process_memory_used: self.limits.peak_process_memory_used,
                peak_job_memory_used: self.limits.peak_job_memory_used,
            },
            ui: BasicUiRestrictions::new(self.ui.ui_restrictions_class | parent.ui.ui_restrictions_class),
            security_flags: self.security_flags | parent.security_flags,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_and_extended_round_trip() {
        let ext = ExtendedLimitInfo {
            basic: BasicLimitInfo {
                per_process_user_time_limit: 10_000_000,
                per_job_user_time_limit: 50_000_000,
                limit_flags: JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                    | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                    | JOB_OBJECT_LIMIT_PROCESS_MEMORY
                    | JOB_OBJECT_LIMIT_JOB_MEMORY
                    | JOB_OBJECT_LIMIT_WORKINGSET
                    | JOB_OBJECT_LIMIT_PROCESS_TIME
                    | JOB_OBJECT_LIMIT_JOB_TIME
                    | JOB_OBJECT_LIMIT_AFFINITY
                    | JOB_OBJECT_LIMIT_PRIORITY_CLASS
                    | JOB_OBJECT_LIMIT_SCHEDULING_CLASS,
                minimum_working_set_size: 4096 * 16,
                maximum_working_set_size: 4096 * 256,
                active_process_limit: 4,
                affinity: 0x0F,
                priority_class: 2,
                scheduling_class: 3,
            },
            io_info: IoCounters {
                read_operation_count: 1,
                write_operation_count: 2,
                other_operation_count: 3,
                read_transfer_count: 4096,
                write_transfer_count: 8192,
                other_transfer_count: 16,
            },
            process_memory_limit: 128 * 1024 * 1024,
            job_memory_limit: 512 * 1024 * 1024,
            peak_process_memory_used: 32 * 1024 * 1024,
            peak_job_memory_used: 64 * 1024 * 1024,
        };
        ext.validate().unwrap();
        let bytes = ext.to_bytes();
        assert_eq!(bytes.len(), 144);
        assert_eq!(ExtendedLimitInfo::from_bytes(&bytes).unwrap(), ext);

        let basic_bytes = ext.basic.to_bytes();
        assert_eq!(basic_bytes.len(), 64);
        assert_eq!(BasicLimitInfo::from_bytes(&basic_bytes).unwrap(), ext.basic);

        assert_eq!(BasicLimitInfo::from_bytes(&basic_bytes[..63]), Err(SecErr::BufferTooSmall));
        assert_eq!(ExtendedLimitInfo::from_bytes(&bytes[..100]), Err(SecErr::BufferTooSmall));
        assert_eq!(IoCounters::from_bytes(&[0u8; 47]), Err(SecErr::BufferTooSmall));
    }

    #[test]
    fn validation_rejects_bad_flags_and_fields() {
        let mut b = BasicLimitInfo { limit_flags: 0x8000_0000, ..BasicLimitInfo::default() };
        assert_eq!(b.validate(false), Err(SecErr::InvalidParameter));
        assert_eq!(b.validate(true), Err(SecErr::InvalidParameter));

        // Extended flags rejected on basic validation.
        b.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        assert_eq!(b.validate(false), Err(SecErr::InvalidParameter));
        assert_eq!(b.validate(true), Ok(()));

        // SUBSET_AFFINITY requires AFFINITY.
        b.limit_flags = JOB_OBJECT_LIMIT_SUBSET_AFFINITY;
        assert_eq!(b.validate(true), Err(SecErr::InvalidParameter));
        b.limit_flags = JOB_OBJECT_LIMIT_SUBSET_AFFINITY | JOB_OBJECT_LIMIT_AFFINITY;
        b.affinity = 0x3;
        assert_eq!(b.validate(true), Ok(()));

        // Bad working set alignment / ordering.
        let mut ws = BasicLimitInfo {
            limit_flags: JOB_OBJECT_LIMIT_WORKINGSET,
            minimum_working_set_size: 4096,
            maximum_working_set_size: 4097,
            ..BasicLimitInfo::default()
        };
        assert_eq!(ws.validate(false), Err(SecErr::InvalidParameter));
        ws.maximum_working_set_size = 8192;
        assert_eq!(ws.validate(false), Ok(()));
        ws.minimum_working_set_size = 16384;
        assert_eq!(ws.validate(false), Err(SecErr::InvalidParameter));

        // Process time limit cannot be 0.
        let pt = BasicLimitInfo {
            limit_flags: JOB_OBJECT_LIMIT_PROCESS_TIME,
            per_process_user_time_limit: 0,
            ..BasicLimitInfo::default()
        };
        assert_eq!(pt.validate(false), Err(SecErr::InvalidParameter));

        // Priority / scheduling bounds.
        let pr = BasicLimitInfo {
            limit_flags: JOB_OBJECT_LIMIT_PRIORITY_CLASS,
            priority_class: 7,
            ..BasicLimitInfo::default()
        };
        assert_eq!(pr.validate(false), Err(SecErr::InvalidParameter));
        let sc = BasicLimitInfo {
            limit_flags: JOB_OBJECT_LIMIT_SCHEDULING_CLASS,
            scheduling_class: 10,
            ..BasicLimitInfo::default()
        };
        assert_eq!(sc.validate(false), Err(SecErr::InvalidParameter));

        // Process memory limit cannot be 0 when enabled.
        let pm = ExtendedLimitInfo {
            basic: BasicLimitInfo { limit_flags: JOB_OBJECT_LIMIT_PROCESS_MEMORY, ..BasicLimitInfo::default() },
            process_memory_limit: 0,
            ..ExtendedLimitInfo::default()
        };
        assert_eq!(pm.validate(), Err(SecErr::InvalidParameter));

        // Invalid UI restriction bit.
        assert_eq!(BasicUiRestrictions::new(0x200).validate(), Err(SecErr::InvalidParameter));
        assert_eq!(BasicUiRestrictions::from_bytes(&[0u8; 3]), Err(SecErr::BufferTooSmall));
    }

    #[test]
    fn ui_restrictions_individually_and_combined() {
        for action in UiAction::ALL {
            let ui = BasicUiRestrictions::new(action.flag());
            ui.validate().unwrap();
            let raw = ui.to_bytes();
            assert_eq!(BasicUiRestrictions::from_bytes(&raw).unwrap(), ui);

            let mut policy = JobPolicy::new();
            policy.set_ui_restrictions(ui).unwrap();
            for other in UiAction::ALL {
                if other == action {
                    assert!(!policy.ui_allows(other));
                    assert_eq!(policy.check_ui_action(other), Err(JobViolation::UiRestricted(other)));
                } else {
                    assert!(policy.ui_allows(other));
                    assert_eq!(policy.check_ui_action(other), Ok(()));
                }
            }
        }
    }

    #[test]
    fn active_process_memory_time_and_breakaway() {
        let mut p = JobPolicy::new();
        p.set_extended_limits(ExtendedLimitInfo {
            basic: BasicLimitInfo {
                limit_flags: JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                    | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                    | JOB_OBJECT_LIMIT_PROCESS_MEMORY
                    | JOB_OBJECT_LIMIT_JOB_MEMORY
                    | JOB_OBJECT_LIMIT_WORKINGSET
                    | JOB_OBJECT_LIMIT_PROCESS_TIME
                    | JOB_OBJECT_LIMIT_JOB_TIME,
                active_process_limit: 2,
                minimum_working_set_size: 4096,
                maximum_working_set_size: 4096 * 10,
                per_process_user_time_limit: 1000,
                per_job_user_time_limit: 5000,
                ..BasicLimitInfo::default()
            },
            process_memory_limit: 1024 * 1024,
            job_memory_limit: 2 * 1024 * 1024,
            ..ExtendedLimitInfo::default()
        })
        .unwrap();

        assert!(p.kill_on_close());
        assert_eq!(p.can_assign_process(0), Ok(()));
        assert_eq!(p.can_assign_process(1), Ok(()));
        let err = p.can_assign_process(2).unwrap_err();
        assert_eq!(err, JobViolation::ActiveProcessLimit { limit: 2, active: 2 });
        assert_eq!(err.notification_msg(), Some(JOB_OBJECT_MSG_ACTIVE_PROCESS_LIMIT));

        assert_eq!(p.check_process_memory(1024 * 1024), Ok(()));
        let merr = p.check_process_memory(1024 * 1024 + 1).unwrap_err();
        assert_eq!(merr.notification_msg(), Some(JOB_OBJECT_MSG_PROCESS_MEMORY_LIMIT));

        assert_eq!(p.check_job_memory(2 * 1024 * 1024), Ok(()));
        let jerr = p.check_job_memory(2 * 1024 * 1024 + 1).unwrap_err();
        assert_eq!(jerr.notification_msg(), Some(JOB_OBJECT_MSG_JOB_MEMORY_LIMIT));

        assert_eq!(p.check_working_set(4096), Ok(()));
        assert_eq!(p.check_working_set(4096 * 10), Ok(()));
        assert!(matches!(p.check_working_set(2048), Err(JobViolation::WorkingSetLimit { .. })));

        assert_eq!(p.check_process_time(1000), Ok(()));
        assert_eq!(
            p.check_process_time(1001).unwrap_err().notification_msg(),
            Some(JOB_OBJECT_MSG_END_OF_PROCESS_TIME)
        );
        assert_eq!(p.check_job_time(5000), Ok(()));
        assert_eq!(p.check_job_time(5001).unwrap_err().notification_msg(), Some(JOB_OBJECT_MSG_END_OF_JOB_TIME));

        // Breakaway flags.
        assert_eq!(p.check_child_creation(false), Ok(true));
        assert_eq!(p.check_child_creation(true), Err(JobViolation::BreakawayDenied));

        p.limits.basic.limit_flags |= JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        assert_eq!(p.check_child_creation(true), Ok(false));

        p.limits.basic.limit_flags |= JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        assert_eq!(p.check_child_creation(false), Ok(false));
    }

    #[test]
    fn chrome_preset_and_nested_composition() {
        let chrome = JobPolicy::chrome_renderer_preset();
        assert!(chrome.kill_on_close());
        assert!(chrome.die_on_unhandled_exception());
        assert_eq!(chrome.can_assign_process(0), Err(JobViolation::ActiveProcessLimit { limit: 0, active: 0 }));
        for action in [
            UiAction::Handles,
            UiAction::ReadClipboard,
            UiAction::WriteClipboard,
            UiAction::SystemParameters,
            UiAction::DisplaySettings,
            UiAction::GlobalAtoms,
            UiAction::Desktop,
            UiAction::ExitWindows,
        ] {
            assert_eq!(chrome.check_ui_action(action), Err(JobViolation::UiRestricted(action)));
        }
        assert_eq!(chrome.check_ui_action(UiAction::Ime), Ok(()));
        assert_eq!(
            chrome.check_security_token(true, true),
            Err(JobViolation::SecurityPolicyDenied(JOB_OBJECT_SECURITY_NO_ADMIN))
        );
        assert_eq!(
            chrome.check_security_token(false, false),
            Err(JobViolation::SecurityPolicyDenied(JOB_OBJECT_SECURITY_RESTRICTED_TOKEN))
        );
        assert_eq!(chrome.check_security_token(false, true), Ok(()));

        // Nested policy: tighter memory/process limits win, UI restrictions union.
        let mut parent = JobPolicy::new();
        parent
            .set_extended_limits(ExtendedLimitInfo {
                basic: BasicLimitInfo {
                    limit_flags: JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                        | JOB_OBJECT_LIMIT_JOB_MEMORY
                        | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                        | JOB_OBJECT_LIMIT_BREAKAWAY_OK,
                    active_process_limit: 5,
                    ..BasicLimitInfo::default()
                },
                job_memory_limit: 256 * 1024 * 1024,
                ..ExtendedLimitInfo::default()
            })
            .unwrap();
        parent.set_ui_restrictions(BasicUiRestrictions::new(JOB_OBJECT_UILIMIT_IME)).unwrap();

        let mut child = JobPolicy::new();
        child
            .set_extended_limits(ExtendedLimitInfo {
                basic: BasicLimitInfo {
                    limit_flags: JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_JOB_MEMORY,
                    active_process_limit: 10,
                    ..BasicLimitInfo::default()
                },
                job_memory_limit: 64 * 1024 * 1024,
                ..ExtendedLimitInfo::default()
            })
            .unwrap();
        child
            .set_ui_restrictions(BasicUiRestrictions::new(
                JOB_OBJECT_UILIMIT_DESKTOP | JOB_OBJECT_UILIMIT_READCLIPBOARD,
            ))
            .unwrap();

        let eff = child.combine_with_parent(&parent);
        assert!(eff.kill_on_close());
        assert_eq!(eff.limits.basic.active_process_limit, 5);
        assert_eq!(eff.limits.job_memory_limit, 64 * 1024 * 1024);
        assert!(!eff.ui_allows(UiAction::Ime));
        assert!(!eff.ui_allows(UiAction::Desktop));
        assert!(!eff.ui_allows(UiAction::ReadClipboard));
        assert!(eff.ui_allows(UiAction::WriteClipboard));
        assert_eq!(eff.check_child_creation(true), Err(JobViolation::BreakawayDenied));
    }
}
