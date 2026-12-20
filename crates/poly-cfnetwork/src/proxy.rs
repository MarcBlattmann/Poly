//! Proxy configuration and resolution (`CFNetwork/CFProxySupport.h`).

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Public `kCFProxy*` key and type strings (`CFNetwork/CFProxySupport.h`).
pub const K_CF_PROXY_TYPE_KEY: &str = "kCFProxyTypeKey";
pub const K_CF_PROXY_TYPE_NONE: &str = "kCFProxyTypeNone";
pub const K_CF_PROXY_TYPE_HTTP: &str = "kCFProxyTypeHTTP";
pub const K_CF_PROXY_TYPE_HTTPS: &str = "kCFProxyTypeHTTPS";
pub const K_CF_PROXY_TYPE_SOCKS: &str = "kCFProxyTypeSOCKS";
pub const K_CF_PROXY_TYPE_AUTO_CONFIG_URL: &str = "kCFProxyTypeAutoConfigurationURL";
pub const K_CF_PROXY_TYPE_AUTO_CONFIG_JS: &str = "kCFProxyTypeAutoConfigurationJavaScript";
pub const K_CF_PROXY_HOST_NAME_KEY: &str = "kCFProxyHostNameKey";
pub const K_CF_PROXY_PORT_NUMBER_KEY: &str = "kCFProxyPortNumberKey";

/// `kCFNetworkProxiesHTTPEnable` (`CFNetwork/CFProxySupport.h`).
pub const K_CF_NETWORK_PROXIES_HTTP_ENABLE: &str = "HTTPEnable";

/// `NSURLSessionTaskPriority*` (`Foundation/NSURLSession.h`, exported by CFNetwork).
pub const NS_URL_SESSION_TASK_PRIORITY_LOW: f32 = 0.0;
pub const NS_URL_SESSION_TASK_PRIORITY_DEFAULT: f32 = 0.5;
pub const NS_URL_SESSION_TASK_PRIORITY_HIGH: f32 = 1.0;

/// Proxy kind corresponding to `kCFProxyType*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyType {
    None,
    Http,
    Https,
    Socks,
    AutoConfigUrl,
    AutoConfigJavaScript,
}

impl ProxyType {
    pub const fn as_cf_key(self) -> &'static str {
        match self {
            Self::None => K_CF_PROXY_TYPE_NONE,
            Self::Http => K_CF_PROXY_TYPE_HTTP,
            Self::Https => K_CF_PROXY_TYPE_HTTPS,
            Self::Socks => K_CF_PROXY_TYPE_SOCKS,
            Self::AutoConfigUrl => K_CF_PROXY_TYPE_AUTO_CONFIG_URL,
            Self::AutoConfigJavaScript => K_CF_PROXY_TYPE_AUTO_CONFIG_JS,
        }
    }
}

/// One proxy entry returned in the `CFNetworkCopyProxiesForURL` array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyEntry {
    pub kind: ProxyType,
    pub host: Option<String>,
    pub port: Option<u16>,
}

impl ProxyEntry {
    pub const fn direct() -> Self {
        Self { kind: ProxyType::None, host: None, port: None }
    }
}

/// System proxy settings snapshot (`CFNetworkCopySystemProxySettings`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProxyConfig {
    pub http_enabled: bool,
    pub http_host: Option<String>,
    pub http_port: Option<u16>,
    pub https_enabled: bool,
    pub https_host: Option<String>,
    pub https_port: Option<u16>,
    pub socks_enabled: bool,
    pub socks_host: Option<String>,
    pub socks_port: Option<u16>,
}

impl ProxyConfig {
    /// Empty proxy settings (direct connection, no proxy).
    pub const fn direct() -> Self {
        Self {
            http_enabled: false,
            http_host: None,
            http_port: None,
            https_enabled: false,
            https_host: None,
            https_port: None,
            socks_enabled: false,
            socks_host: None,
            socks_port: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        !self.http_enabled && !self.https_enabled && !self.socks_enabled
    }

    /// Resolves proxies for a URL string using these settings.
    pub fn proxies_for_url(&self, url: &str) -> Vec<ProxyEntry> {
        let lower = url.to_ascii_lowercase();
        if lower.starts_with("https://")
            && self.https_enabled
            && let Some(host) = &self.https_host
        {
            return vec![ProxyEntry { kind: ProxyType::Https, host: Some(host.to_string()), port: self.https_port }];
        }
        if lower.starts_with("http://")
            && self.http_enabled
            && let Some(host) = &self.http_host
        {
            return vec![ProxyEntry { kind: ProxyType::Http, host: Some(host.to_string()), port: self.http_port }];
        }
        if self.socks_enabled
            && let Some(host) = &self.socks_host
        {
            return vec![ProxyEntry { kind: ProxyType::Socks, host: Some(host.to_string()), port: self.socks_port }];
        }
        direct_proxies_for_url()
    }
}

/// Default direct-connection result for `CFNetworkCopyProxiesForURL`:
/// a 1-element list containing `{ kCFProxyTypeKey: kCFProxyTypeNone }`.
pub fn direct_proxies_for_url() -> Vec<ProxyEntry> {
    vec![ProxyEntry::direct()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_config_is_empty_and_returns_none_proxy() {
        let cfg = ProxyConfig::direct();
        assert!(cfg.is_empty());
        let proxies = cfg.proxies_for_url("https://example.com/");
        assert_eq!(proxies, vec![ProxyEntry::direct()]);
        assert_eq!(proxies[0].kind.as_cf_key(), K_CF_PROXY_TYPE_NONE);
    }

    #[test]
    fn configured_http_proxy_matches_http_scheme_only() {
        let cfg = ProxyConfig {
            http_enabled: true,
            http_host: Some("proxy.local".into()),
            http_port: Some(8080),
            ..ProxyConfig::direct()
        };
        assert!(!cfg.is_empty());
        let http = cfg.proxies_for_url("http://example.com/path");
        assert_eq!(http.len(), 1);
        assert_eq!(http[0].kind, ProxyType::Http);
        assert_eq!(http[0].host.as_deref(), Some("proxy.local"));
        assert_eq!(http[0].port, Some(8080));

        let https = cfg.proxies_for_url("https://example.com/path");
        assert_eq!(https, vec![ProxyEntry::direct()]);
    }

    #[test]
    fn task_priority_constants_match_apple_docs() {
        assert_eq!(NS_URL_SESSION_TASK_PRIORITY_LOW, 0.0);
        assert_eq!(NS_URL_SESSION_TASK_PRIORITY_DEFAULT, 0.5);
        assert_eq!(NS_URL_SESSION_TASK_PRIORITY_HIGH, 1.0);
    }
}
