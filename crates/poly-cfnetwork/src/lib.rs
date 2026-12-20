//! Clean-room host-testable logic for Poly's `CFNetwork.framework`.
//!
//! Covers proxy settings (`CFNetworkCopySystemProxySettings`,
//! `CFNetworkCopyProxiesForURL`), HTTP message building/parsing/serialization
//! (`CFHTTPMessage*`), and HTTP read stream state (`CFReadStream*`).
//!
//! Constants cite Apple's public `CFNetwork` documentation
//! (`CFProxySupport.h`, `CFHTTPMessage.h`, `NSURLSession.h`).

#![no_std]

extern crate alloc;

pub mod http;
pub mod proxy;

pub use http::{HttpMessage, HttpReadStream, ReadStreamState};
pub use proxy::{
    K_CF_NETWORK_PROXIES_EXCEPTIONS_LIST, K_CF_NETWORK_PROXIES_HTTP_ENABLE, K_CF_NETWORK_PROXIES_HTTP_PORT,
    K_CF_NETWORK_PROXIES_HTTP_PROXY, K_CF_NETWORK_PROXIES_HTTPS_ENABLE, K_CF_NETWORK_PROXIES_HTTPS_PORT,
    K_CF_NETWORK_PROXIES_HTTPS_PROXY, K_CF_NETWORK_PROXIES_PAC_ENABLE, K_CF_NETWORK_PROXIES_PAC_URL_STRING,
    K_CF_NETWORK_PROXIES_SOCKS_ENABLE, K_CF_NETWORK_PROXIES_SOCKS_PORT, K_CF_NETWORK_PROXIES_SOCKS_PROXY,
    K_CF_PROXY_HOST_NAME_KEY, K_CF_PROXY_PORT_NUMBER_KEY, K_CF_PROXY_TYPE_AUTO_CONFIG_JS,
    K_CF_PROXY_TYPE_AUTO_CONFIG_URL, K_CF_PROXY_TYPE_HTTP, K_CF_PROXY_TYPE_HTTPS, K_CF_PROXY_TYPE_KEY,
    K_CF_PROXY_TYPE_NONE, K_CF_PROXY_TYPE_SOCKS, NS_URL_SESSION_TASK_PRIORITY_DEFAULT,
    NS_URL_SESSION_TASK_PRIORITY_HIGH, NS_URL_SESSION_TASK_PRIORITY_LOW, ProxyConfig, ProxyEntry, ProxyType,
    direct_proxies_for_url,
};
