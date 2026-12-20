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

/// Public `kCFNetworkProxies*` system dictionary keys (`CFNetwork/CFProxySupport.h`).
pub const K_CF_NETWORK_PROXIES_HTTP_ENABLE: &str = "HTTPEnable";
pub const K_CF_NETWORK_PROXIES_HTTP_PROXY: &str = "HTTPProxy";
pub const K_CF_NETWORK_PROXIES_HTTP_PORT: &str = "HTTPPort";
pub const K_CF_NETWORK_PROXIES_HTTPS_ENABLE: &str = "HTTPSEnable";
pub const K_CF_NETWORK_PROXIES_HTTPS_PROXY: &str = "HTTPSProxy";
pub const K_CF_NETWORK_PROXIES_HTTPS_PORT: &str = "HTTPSPort";
pub const K_CF_NETWORK_PROXIES_SOCKS_ENABLE: &str = "SOCKSEnable";
pub const K_CF_NETWORK_PROXIES_SOCKS_PROXY: &str = "SOCKSProxy";
pub const K_CF_NETWORK_PROXIES_SOCKS_PORT: &str = "SOCKSPort";
pub const K_CF_NETWORK_PROXIES_EXCEPTIONS_LIST: &str = "ExceptionsList";
pub const K_CF_NETWORK_PROXIES_PAC_ENABLE: &str = "ProxyAutoConfigEnable";
pub const K_CF_NETWORK_PROXIES_PAC_URL_STRING: &str = "ProxyAutoConfigURLString";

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
    pub auto_config_url: Option<String>,
}

impl ProxyEntry {
    pub const fn direct() -> Self {
        Self { kind: ProxyType::None, host: None, port: None, auto_config_url: None }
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
    pub pac_enabled: bool,
    pub pac_url: Option<String>,
    pub exceptions: Vec<String>,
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
            pac_enabled: false,
            pac_url: None,
            exceptions: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        !self.http_enabled && !self.https_enabled && !self.socks_enabled && !self.pac_enabled
    }

    /// Returns `true` if `host` matches any bypass pattern in `exceptions`.
    pub fn is_host_bypassed(&self, host: &str) -> bool {
        let host_lower = host.to_ascii_lowercase();
        for pat in &self.exceptions {
            let p = pat.trim().to_ascii_lowercase();
            if p.is_empty() {
                continue;
            }
            if p == "*" {
                return true;
            }
            if let Some(suffix) = p.strip_prefix("*.") {
                if host_lower == suffix || host_lower.ends_with(&p[1..]) {
                    return true;
                }
            } else if let Some(suffix) = p.strip_prefix('.') {
                if host_lower == suffix || host_lower.ends_with(&p) {
                    return true;
                }
            } else if host_lower == p {
                return true;
            }
        }
        false
    }

    /// Resolves proxies for a URL string using these settings.
    pub fn proxies_for_url(&self, url: &str) -> Vec<ProxyEntry> {
        let (scheme, host) = parse_url_scheme_and_host(url);
        if let Some(h) = host
            && self.is_host_bypassed(h)
        {
            return direct_proxies_for_url();
        }
        if scheme.eq_ignore_ascii_case("https")
            && self.https_enabled
            && let Some(host) = self.https_host.as_deref().filter(|s| !s.is_empty())
        {
            return vec![ProxyEntry {
                kind: ProxyType::Https,
                host: Some(host.to_string()),
                port: self.https_port,
                auto_config_url: None,
            }];
        }
        if scheme.eq_ignore_ascii_case("http")
            && self.http_enabled
            && let Some(host) = self.http_host.as_deref().filter(|s| !s.is_empty())
        {
            return vec![ProxyEntry {
                kind: ProxyType::Http,
                host: Some(host.to_string()),
                port: self.http_port,
                auto_config_url: None,
            }];
        }
        if self.socks_enabled
            && let Some(host) = self.socks_host.as_deref().filter(|s| !s.is_empty())
        {
            return vec![ProxyEntry {
                kind: ProxyType::Socks,
                host: Some(host.to_string()),
                port: self.socks_port,
                auto_config_url: None,
            }];
        }
        if self.pac_enabled
            && let Some(pac) = self.pac_url.as_deref().filter(|s| !s.is_empty())
        {
            return vec![ProxyEntry {
                kind: ProxyType::AutoConfigUrl,
                host: None,
                port: None,
                auto_config_url: Some(pac.to_string()),
            }];
        }
        direct_proxies_for_url()
    }
}

/// Extracts `(scheme, host)` from an absolute URL string without allocations.
/// Handles optional userinfo (`user:pass@`), ports (`:8080`), and IPv6 literals (`[::1]:8080`).
pub fn parse_url_scheme_and_host(url: &str) -> (&str, Option<&str>) {
    let Some((scheme, rest)) = url.split_once("://") else {
        return ("", None);
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return (scheme, None);
    }
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let host = if let Some(after_open) = host_port.strip_prefix('[') {
        after_open.split_once(']').map(|(h, _)| h)
    } else {
        host_port.split_once(':').map(|(h, _)| h).or(Some(host_port))
    };
    (scheme, host.filter(|h| !h.is_empty()))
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
    fn https_socks_and_exceptions_resolve_cleanly() {
        let cfg = ProxyConfig {
            https_enabled: true,
            https_host: Some("secure-proxy.local".into()),
            https_port: Some(8443),
            socks_enabled: true,
            socks_host: Some("socks.local".into()),
            socks_port: Some(1080),
            exceptions: vec!["*.internal".into(), "localhost".into()],
            ..ProxyConfig::direct()
        };
        assert_eq!(cfg.proxies_for_url("https://example.com/")[0].kind, ProxyType::Https);
        assert_eq!(cfg.proxies_for_url("ftp://files.example.com/")[0].kind, ProxyType::Socks);
        assert_eq!(cfg.proxies_for_url("https://app.internal:9000/")[0].kind, ProxyType::None);
        assert_eq!(cfg.proxies_for_url("http://localhost:8080/")[0].kind, ProxyType::None);
        assert_eq!(cfg.proxies_for_url("https://internal/")[0].kind, ProxyType::None);
    }

    #[test]
    fn url_parser_handles_userinfo_ports_and_ipv6() {
        assert_eq!(parse_url_scheme_and_host("http://user:pw@example.com:8080/a?b=c"), ("http", Some("example.com")));
        assert_eq!(parse_url_scheme_and_host("https://[::1]:443/path"), ("https", Some("::1")));
        assert_eq!(parse_url_scheme_and_host("not-a-url"), ("", None));
    }

    #[test]
    fn pac_fallback_returns_auto_config_url() {
        let cfg = ProxyConfig {
            pac_enabled: true,
            pac_url: Some("http://wpad.local/proxy.pac".into()),
            ..ProxyConfig::direct()
        };
        let p = cfg.proxies_for_url("https://example.com/");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].kind, ProxyType::AutoConfigUrl);
        assert_eq!(p[0].auto_config_url.as_deref(), Some("http://wpad.local/proxy.pac"));
    }

    #[test]
    fn task_priority_constants_match_apple_docs() {
        assert_eq!(NS_URL_SESSION_TASK_PRIORITY_LOW, 0.0);
        assert_eq!(NS_URL_SESSION_TASK_PRIORITY_DEFAULT, 0.5);
        assert_eq!(NS_URL_SESSION_TASK_PRIORITY_HIGH, 1.0);
    }
}
