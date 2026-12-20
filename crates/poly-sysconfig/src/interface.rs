//! `SCNetworkInterface` model.

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Metadata describing a network interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkInterface {
    /// BSD device name (e.g., `"en0"`).
    pub bsd_name: String,
    /// Colon-separated MAC address string (e.g., `"52:54:00:12:34:56"`).
    pub hardware_address: String,
    /// User-visible display name (e.g., `"Ethernet"`).
    pub display_name: String,
    /// Interface type identifier (e.g., `"Ethernet"`).
    pub interface_type: String,
}

impl NetworkInterface {
    /// Returns Poly's default virtual Ethernet interface (`en0`).
    pub fn default_ethernet() -> Self {
        Self {
            bsd_name: "en0".to_string(),
            hardware_address: "52:54:00:12:34:56".to_string(),
            display_name: "Ethernet".to_string(),
            interface_type: "Ethernet".to_string(),
        }
    }

    /// Returns the list of all virtual network interfaces exposed to guests.
    pub fn all_default() -> Vec<Self> {
        vec![Self::default_ethernet()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_interface_is_en0_ethernet() {
        let all = NetworkInterface::all_default();
        assert_eq!(all.len(), 1);
        let en0 = &all[0];
        assert_eq!(en0.bsd_name, "en0");
        assert_eq!(en0.hardware_address, "52:54:00:12:34:56");
        assert_eq!(en0.display_name, "Ethernet");
        assert_eq!(en0.interface_type, "Ethernet");
    }
}
