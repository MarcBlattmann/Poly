//! Clean-room `DiskArbitration.framework` (`<DiskArbitration/DiskArbitration.h>`):
//! sessions, disks, BSD name normalization, claim/unmount/eject state,
//! dissenters, and callback registration.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

// Public SDK dictionary key constants (`<DiskArbitration/DADisk.h>`).
pub const K_DA_DISK_DESCRIPTION_DEVICE_MODEL_KEY: &str = "DADeviceModel";
pub const K_DA_DISK_DESCRIPTION_DEVICE_REVISION_KEY: &str = "DADeviceRevision";
pub const K_DA_DISK_DESCRIPTION_DEVICE_VENDOR_KEY: &str = "DADeviceVendor";
pub const K_DA_DISK_DESCRIPTION_MEDIA_BSD_NAME_KEY: &str = "DAMediaBSDName";
pub const K_DA_DISK_DESCRIPTION_MEDIA_REMOVABLE_KEY: &str = "DAMediaRemovable";
pub const K_DA_DISK_DESCRIPTION_MEDIA_SIZE_KEY: &str = "DAMediaSize";
pub const K_DA_DISK_DESCRIPTION_VOLUME_NAME_KEY: &str = "DAVolumeName";
pub const K_DA_DISK_DESCRIPTION_VOLUME_PATH_KEY: &str = "DAVolumePath";
pub const K_DA_DISK_DESCRIPTION_VOLUME_UUID_KEY: &str = "DAVolumeUUID";
pub const K_DA_DISK_DESCRIPTION_WATCH_VOLUME_PATH: &str = "DAVolumePath";
pub const K_DA_DISK_DESCRIPTION_MATCH_VOLUME_MOUNTABLE: &str = "DAVolumeMountable";

/// DiskArbitration status codes (`<DiskArbitration/DADissenter.h>`).
pub const K_DA_RETURN_SUCCESS: i32 = 0;
pub const K_DA_RETURN_ERROR: i32 = -119_930_879; // err_local_diskarbitration | 1

/// Normalize a BSD device path such as `"/dev/rdisk2s1"` or `"/dev/disk0s1"` to `"disk2s1"` / `"disk0s1"`.
pub fn normalize_bsd_name(name: &str) -> &str {
    let s = name.strip_prefix("/dev/").unwrap_or(name);
    s.strip_prefix('r').filter(|rest| rest.starts_with("disk")).unwrap_or(s)
}

/// Extract the whole-disk BSD name from a partition name (e.g. `"disk0s2s1"` -> `"disk0"`).
pub fn whole_disk_name(name: &str) -> String {
    let norm = normalize_bsd_name(name);
    if let Some(rest) = norm.strip_prefix("disk") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let mut out = String::from("disk");
            out.push_str(&digits);
            return out;
        }
    }
    String::from(norm)
}

/// `DADissenter` state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dissenter {
    pub status: i32,
    pub status_string: Option<String>,
}

impl Dissenter {
    pub fn new(status: i32, status_string: Option<&str>) -> Self {
        Self { status, status_string: status_string.map(String::from) }
    }
}

/// `DADisk` metadata record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub bsd_name: String,
    pub device_model: String,
    pub device_vendor: String,
    pub device_revision: String,
    pub volume_name: String,
    pub volume_path: String,
    pub removable: bool,
    pub media_size: u64,
    pub claimed: bool,
    pub mounted: bool,
    pub ejected: bool,
}

impl Disk {
    pub fn from_bsd_name(raw_name: &str) -> Self {
        let bsd = String::from(normalize_bsd_name(raw_name));
        Self {
            bsd_name: bsd,
            device_model: String::from("Poly Virtual Disk"),
            device_vendor: String::from("Poly"),
            device_revision: String::from("1.0"),
            volume_name: String::from("Macintosh HD"),
            volume_path: String::from("/"),
            removable: false,
            media_size: 0,
            claimed: false,
            mounted: true,
            ejected: false,
        }
    }

    pub fn whole_disk(&self) -> Self {
        let whole = whole_disk_name(&self.bsd_name);
        let mut d = self.clone();
        d.bsd_name = whole;
        d
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackKind {
    Appeared,
    Disappeared,
    DescriptionChanged,
}

#[derive(Debug, Clone, Copy)]
pub struct RegisteredCallback {
    pub kind: CallbackKind,
    pub callback: usize,
    pub context: usize,
}

/// `DASession` state.
#[derive(Debug, Default)]
pub struct Session {
    pub scheduled_run_loops: Vec<usize>,
    pub callbacks: Vec<RegisteredCallback>,
    pub disks: BTreeMap<String, Disk>,
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn schedule(&mut self, run_loop: usize) {
        if !self.scheduled_run_loops.contains(&run_loop) {
            self.scheduled_run_loops.push(run_loop);
        }
    }

    pub fn unschedule(&mut self, run_loop: usize) {
        self.scheduled_run_loops.retain(|&rl| rl != run_loop);
    }

    pub fn register_callback(&mut self, kind: CallbackKind, callback: usize, context: usize) {
        self.callbacks.push(RegisteredCallback { kind, callback, context });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_bsd_names_and_extracts_whole_disk() {
        assert_eq!(normalize_bsd_name("/dev/disk0s1"), "disk0s1");
        assert_eq!(normalize_bsd_name("/dev/rdisk2s1"), "disk2s1");
        assert_eq!(normalize_bsd_name("disk1"), "disk1");
        assert_eq!(whole_disk_name("/dev/disk0s2s1"), "disk0");
        assert_eq!(whole_disk_name("disk12s3"), "disk12");
        assert_eq!(whole_disk_name("other"), "other");
    }

    #[test]
    fn session_schedule_and_disk_state() {
        let mut s = Session::new();
        s.schedule(0x1000);
        s.schedule(0x1000);
        assert_eq!(s.scheduled_run_loops.len(), 1);
        s.unschedule(0x1000);
        assert!(s.scheduled_run_loops.is_empty());

        let d = Disk::from_bsd_name("/dev/disk0s1");
        assert_eq!(d.bsd_name, "disk0s1");
        assert_eq!(d.whole_disk().bsd_name, "disk0");

        let dis = Dissenter::new(K_DA_RETURN_ERROR, Some("busy"));
        assert_eq!(dis.status, K_DA_RETURN_ERROR);
        assert_eq!(dis.status_string.as_deref(), Some("busy"));
    }
}
