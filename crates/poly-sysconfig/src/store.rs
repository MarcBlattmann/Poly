//! In-memory `SCDynamicStore` model with default Poly Virtual Mac state.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Default computer name reported by `SCDynamicStoreCopyComputerName`.
pub const DEFAULT_COMPUTER_NAME: &str = "Poly Virtual Mac";
/// Default Bonjour/local host name reported by `SCDynamicStoreCopyLocalHostName`.
pub const DEFAULT_LOCAL_HOST_NAME: &str = "poly";
/// Default primary network interface BSD name.
pub const DEFAULT_PRIMARY_INTERFACE: &str = "en0";
/// Default primary network service UUID.
pub const DEFAULT_PRIMARY_SERVICE: &str = "00000000-0000-0000-0000-000000000001";

/// Standard dynamic store domain string for transient runtime state.
pub const DOMAIN_STATE: &str = "State:";
/// Standard dynamic store domain string for persistent configuration.
pub const DOMAIN_SETUP: &str = "Setup:";

/// Standard network entity names.
pub const ENT_NET_INTERFACE: &str = "Interface";
pub const ENT_NET_IPV4: &str = "IPv4";
pub const ENT_NET_IPV6: &str = "IPv6";
pub const ENT_NET_PROXIES: &str = "Proxies";

/// Builds a global network entity key: `<domain>:/Network/Global/<entity>`.
pub fn key_network_global_entity(domain: &str, entity: &str) -> String {
    let base = domain.trim_end_matches(':');
    format!("{base}:/Network/Global/{entity}")
}

/// Builds the proxy settings key: `<domain>:/Network/Global/Proxies`.
pub fn key_proxies(domain: &str) -> String {
    key_network_global_entity(domain, ENT_NET_PROXIES)
}

/// A value stored in the in-memory `DynamicStore`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreValue {
    /// UTF-8 string value.
    String(String),
    /// 32-bit signed integer value.
    Int(i32),
    /// String array value.
    StringArray(Vec<String>),
    /// Dictionary of string keys to nested values.
    Dict(BTreeMap<String, StoreValue>),
}

/// System proxy configuration matching the `kSCPropNetProxies*` schema.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProxySettings {
    /// `kSCPropNetProxiesHTTPEnable` (0 or 1).
    pub http_enable: i32,
    /// `kSCPropNetProxiesHTTPProxy`.
    pub http_proxy: String,
    /// `kSCPropNetProxiesHTTPPort`.
    pub http_port: i32,
    /// `kSCPropNetProxiesHTTPSEnable` (0 or 1).
    pub https_enable: i32,
    /// `kSCPropNetProxiesHTTPSProxy`.
    pub https_proxy: String,
    /// `kSCPropNetProxiesHTTPSPort`.
    pub https_port: i32,
    /// `kSCPropNetProxiesFTPEnable` (0 or 1).
    pub ftp_enable: i32,
    /// `kSCPropNetProxiesFTPProxy`.
    pub ftp_proxy: String,
    /// `kSCPropNetProxiesFTPPort`.
    pub ftp_port: i32,
    /// `kSCPropNetProxiesSOCKSEnable` (0 or 1).
    pub socks_enable: i32,
    /// `kSCPropNetProxiesSOCKSProxy`.
    pub socks_proxy: String,
    /// `kSCPropNetProxiesSOCKSPort`.
    pub socks_port: i32,
    /// `kSCPropNetProxiesProxyAutoConfigEnable` (0 or 1).
    pub pac_enable: i32,
    /// `kSCPropNetProxiesProxyAutoConfigURLString`.
    pub pac_url: String,
    /// `kSCPropNetProxiesProxyAutoDiscoveryEnable` (0 or 1).
    pub wpad_enable: i32,
    /// `kSCPropNetProxiesExcludeSimpleHostnames` (0 or 1).
    pub exclude_simple_hostnames: i32,
    /// `kSCPropNetProxiesExceptionsList`.
    pub exceptions_list: Vec<String>,
}

impl ProxySettings {
    /// Returns the default proxy settings (all proxies disabled).
    pub fn disabled() -> Self {
        Self::default()
    }

    /// Converts these settings into a [`StoreValue::Dict`] keyed by Apple's
    /// public `kSCPropNetProxies*` string values.
    pub fn to_store_dict(&self) -> StoreValue {
        let mut dict = BTreeMap::new();
        dict.insert("HTTPEnable".to_string(), StoreValue::Int(self.http_enable));
        dict.insert("HTTPProxy".to_string(), StoreValue::String(self.http_proxy.clone()));
        dict.insert("HTTPPort".to_string(), StoreValue::Int(self.http_port));
        dict.insert("HTTPSEnable".to_string(), StoreValue::Int(self.https_enable));
        dict.insert("HTTPSProxy".to_string(), StoreValue::String(self.https_proxy.clone()));
        dict.insert("HTTPSPort".to_string(), StoreValue::Int(self.https_port));
        dict.insert("FTPEnable".to_string(), StoreValue::Int(self.ftp_enable));
        dict.insert("FTPProxy".to_string(), StoreValue::String(self.ftp_proxy.clone()));
        dict.insert("FTPPort".to_string(), StoreValue::Int(self.ftp_port));
        dict.insert("SOCKSEnable".to_string(), StoreValue::Int(self.socks_enable));
        dict.insert("SOCKSProxy".to_string(), StoreValue::String(self.socks_proxy.clone()));
        dict.insert("SOCKSPort".to_string(), StoreValue::Int(self.socks_port));
        dict.insert("ProxyAutoConfigEnable".to_string(), StoreValue::Int(self.pac_enable));
        dict.insert("ProxyAutoConfigURLString".to_string(), StoreValue::String(self.pac_url.clone()));
        dict.insert("ProxyAutoDiscoveryEnable".to_string(), StoreValue::Int(self.wpad_enable));
        dict.insert("ExcludeSimpleHostnames".to_string(), StoreValue::Int(self.exclude_simple_hostnames));
        dict.insert("ExceptionsList".to_string(), StoreValue::StringArray(self.exceptions_list.clone()));
        StoreValue::Dict(dict)
    }
}

/// In-memory backing store for `SCDynamicStore` sessions.
#[derive(Clone, Debug)]
pub struct DynamicStore {
    computer_name: String,
    local_host_name: String,
    proxies: ProxySettings,
    values: BTreeMap<String, StoreValue>,
    notification_keys: Vec<String>,
    notification_patterns: Vec<String>,
}

impl Default for DynamicStore {
    fn default() -> Self {
        Self::new()
    }
}

impl DynamicStore {
    /// Creates a new dynamic store populated with default VM entries.
    pub fn new() -> Self {
        let mut values = BTreeMap::new();

        let mut ipv4 = BTreeMap::new();
        ipv4.insert("PrimaryInterface".to_string(), StoreValue::String(DEFAULT_PRIMARY_INTERFACE.to_string()));
        ipv4.insert("PrimaryService".to_string(), StoreValue::String(DEFAULT_PRIMARY_SERVICE.to_string()));
        values.insert(key_network_global_entity(DOMAIN_STATE, ENT_NET_IPV4), StoreValue::Dict(ipv4));

        let proxies = ProxySettings::disabled();
        values.insert(key_proxies(DOMAIN_STATE), proxies.to_store_dict());

        Self {
            computer_name: DEFAULT_COMPUTER_NAME.to_string(),
            local_host_name: DEFAULT_LOCAL_HOST_NAME.to_string(),
            proxies,
            values,
            notification_keys: Vec::new(),
            notification_patterns: Vec::new(),
        }
    }

    /// Returns the configured computer name.
    pub fn computer_name(&self) -> &str {
        &self.computer_name
    }

    /// Sets the computer name.
    pub fn set_computer_name(&mut self, name: impl Into<String>) {
        self.computer_name = name.into();
    }

    /// Returns the configured local host name.
    pub fn local_host_name(&self) -> &str {
        &self.local_host_name
    }

    /// Sets the local host name.
    pub fn set_local_host_name(&mut self, name: impl Into<String>) {
        self.local_host_name = name.into();
    }

    /// Returns the current proxy settings.
    pub fn proxies(&self) -> &ProxySettings {
        &self.proxies
    }

    /// Updates proxy settings and synchronizes the `State:/Network/Global/Proxies` entry.
    pub fn set_proxies(&mut self, proxies: ProxySettings) {
        self.values.insert(key_proxies(DOMAIN_STATE), proxies.to_store_dict());
        self.proxies = proxies;
    }

    /// Retrieves a value by exact key.
    pub fn get(&self, key: &str) -> Option<&StoreValue> {
        self.values.get(key)
    }

    /// Inserts or replaces a value for `key`.
    pub fn set(&mut self, key: impl Into<String>, value: StoreValue) -> Option<StoreValue> {
        self.values.insert(key.into(), value)
    }

    /// Removes a value for `key`.
    pub fn remove(&mut self, key: &str) -> Option<StoreValue> {
        self.values.remove(key)
    }

    /// Replaces the watched notification keys and regex patterns.
    pub fn set_notification_keys(&mut self, keys: Vec<String>, patterns: Vec<String>) {
        self.notification_keys = keys;
        self.notification_patterns = patterns;
    }

    /// Returns the currently registered exact notification keys.
    pub fn notification_keys(&self) -> &[String] {
        &self.notification_keys
    }

    /// Returns the currently registered notification regex patterns.
    pub fn notification_patterns(&self) -> &[String] {
        &self.notification_patterns
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn key_builders_match_apple_format() {
        assert_eq!(key_network_global_entity("State:", "IPv4"), "State:/Network/Global/IPv4");
        assert_eq!(key_network_global_entity("State", "IPv6"), "State:/Network/Global/IPv6");
        assert_eq!(key_proxies("State:"), "State:/Network/Global/Proxies");
        assert_eq!(key_proxies("Setup:"), "Setup:/Network/Global/Proxies");
    }

    #[test]
    fn defaults_are_populated() {
        let store = DynamicStore::new();
        assert_eq!(store.computer_name(), "Poly Virtual Mac");
        assert_eq!(store.local_host_name(), "poly");

        let ipv4 = store.get("State:/Network/Global/IPv4").expect("default IPv4 dict");
        match ipv4 {
            StoreValue::Dict(d) => {
                assert_eq!(d.get("PrimaryInterface"), Some(&StoreValue::String("en0".to_string())));
                assert_eq!(
                    d.get("PrimaryService"),
                    Some(&StoreValue::String("00000000-0000-0000-0000-000000000001".to_string()))
                );
            }
            other => panic!("expected dict, got {other:?}"),
        }

        let p = store.proxies();
        assert_eq!(p.http_enable, 0);
        assert_eq!(p.https_enable, 0);
        assert_eq!(p.ftp_enable, 0);
        assert_eq!(p.socks_enable, 0);
        assert_eq!(p.pac_enable, 0);
        assert_eq!(p.wpad_enable, 0);
        assert_eq!(p.exclude_simple_hostnames, 0);
        assert!(p.http_proxy.is_empty());
        assert!(p.https_proxy.is_empty());
        assert!(p.ftp_proxy.is_empty());
        assert!(p.socks_proxy.is_empty());
        assert!(p.pac_url.is_empty());
        assert!(p.exceptions_list.is_empty());
    }

    #[test]
    fn get_set_remove_and_notifications() {
        let mut store = DynamicStore::new();
        let key = "State:/Network/Service/test/IPv4";
        assert!(store.get(key).is_none());
        store.set(key, StoreValue::String("ok".to_string()));
        assert_eq!(store.get(key), Some(&StoreValue::String("ok".to_string())));
        store.remove(key);
        assert!(store.get(key).is_none());

        store.set_notification_keys(
            vec!["State:/Network/Global/IPv4".to_string()],
            vec!["State:/Network/Service/.*/IPv4".to_string()],
        );
        assert_eq!(store.notification_keys(), &["State:/Network/Global/IPv4"]);
        assert_eq!(store.notification_patterns(), &["State:/Network/Service/.*/IPv4"]);
    }

    #[test]
    fn proxies_dict_and_name_setters() {
        let mut store = DynamicStore::new();
        store.set_computer_name("Test Mac");
        store.set_local_host_name("test-mac");
        assert_eq!(store.computer_name(), "Test Mac");
        assert_eq!(store.local_host_name(), "test-mac");

        // Default disabled proxies dict has all 17 keys with PAC/WPAD disabled.
        let StoreValue::Dict(def) = store.proxies().to_store_dict() else {
            panic!("expected dict");
        };
        assert_eq!(def.len(), 17);
        assert_eq!(def.get("HTTPEnable"), Some(&StoreValue::Int(0)));
        assert_eq!(def.get("HTTPSEnable"), Some(&StoreValue::Int(0)));
        assert_eq!(def.get("ProxyAutoConfigEnable"), Some(&StoreValue::Int(0)));
        assert_eq!(def.get("ProxyAutoDiscoveryEnable"), Some(&StoreValue::Int(0)));
        assert_eq!(def.get("ExceptionsList"), Some(&StoreValue::StringArray(Vec::new())));

        // Updating proxies synchronizes State:/Network/Global/Proxies.
        let custom = ProxySettings {
            http_enable: 1,
            http_proxy: "127.0.0.1".to_string(),
            http_port: 8080,
            exceptions_list: vec!["*.local".to_string()],
            ..ProxySettings::disabled()
        };
        store.set_proxies(custom);
        let synced = store.get("State:/Network/Global/Proxies").expect("synced proxies");
        let StoreValue::Dict(d) = synced else {
            panic!("expected dict");
        };
        assert_eq!(d.get("HTTPEnable"), Some(&StoreValue::Int(1)));
        assert_eq!(d.get("HTTPProxy"), Some(&StoreValue::String("127.0.0.1".to_string())));
        assert_eq!(d.get("HTTPPort"), Some(&StoreValue::Int(8080)));
        assert_eq!(d.get("ExceptionsList"), Some(&StoreValue::StringArray(vec!["*.local".to_string()])));
    }
}
