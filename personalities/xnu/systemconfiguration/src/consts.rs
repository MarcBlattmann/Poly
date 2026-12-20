//! Exported `kSC*` `CFStringRef` constants matching `personalities/xnu/corefoundation/src/bundle.rs`.

use crate::cf::{ConstStr, Shared, cfstr};

static SC_DYNAMIC_STORE_DOMAIN_STATE: ConstStr = cfstr!("State:");
static SC_DYNAMIC_STORE_PROP_NET_PRIMARY_INTERFACE: ConstStr = cfstr!("PrimaryInterface");

static SC_ENT_NET_IPV4: ConstStr = cfstr!("IPv4");
static SC_ENT_NET_IPV6: ConstStr = cfstr!("IPv6");
static SC_ENT_NET_INTERFACE: ConstStr = cfstr!("Interface");

static SC_PROP_NET_PROXIES_EXCEPTIONS_LIST: ConstStr = cfstr!("ExceptionsList");
static SC_PROP_NET_PROXIES_EXCLUDE_SIMPLE_HOSTNAMES: ConstStr = cfstr!("ExcludeSimpleHostnames");
static SC_PROP_NET_PROXIES_FTP_ENABLE: ConstStr = cfstr!("FTPEnable");
static SC_PROP_NET_PROXIES_FTP_PORT: ConstStr = cfstr!("FTPPort");
static SC_PROP_NET_PROXIES_FTP_PROXY: ConstStr = cfstr!("FTPProxy");
static SC_PROP_NET_PROXIES_HTTP_ENABLE: ConstStr = cfstr!("HTTPEnable");
static SC_PROP_NET_PROXIES_HTTP_PORT: ConstStr = cfstr!("HTTPPort");
static SC_PROP_NET_PROXIES_HTTP_PROXY: ConstStr = cfstr!("HTTPProxy");
static SC_PROP_NET_PROXIES_HTTPS_ENABLE: ConstStr = cfstr!("HTTPSEnable");
static SC_PROP_NET_PROXIES_HTTPS_PORT: ConstStr = cfstr!("HTTPSPort");
static SC_PROP_NET_PROXIES_HTTPS_PROXY: ConstStr = cfstr!("HTTPSProxy");
static SC_PROP_NET_PROXIES_PAC_ENABLE: ConstStr = cfstr!("ProxyAutoConfigEnable");
static SC_PROP_NET_PROXIES_PAC_URL_STRING: ConstStr = cfstr!("ProxyAutoConfigURLString");
static SC_PROP_NET_PROXIES_WPAD_ENABLE: ConstStr = cfstr!("ProxyAutoDiscoveryEnable");
static SC_PROP_NET_PROXIES_SOCKS_ENABLE: ConstStr = cfstr!("SOCKSEnable");
static SC_PROP_NET_PROXIES_SOCKS_PORT: ConstStr = cfstr!("SOCKSPort");
static SC_PROP_NET_PROXIES_SOCKS_PROXY: ConstStr = cfstr!("SOCKSProxy");

#[unsafe(no_mangle)]
pub static kSCDynamicStoreDomainState: Shared<ConstStr> = Shared(&SC_DYNAMIC_STORE_DOMAIN_STATE);
#[unsafe(no_mangle)]
pub static kSCDynamicStorePropNetPrimaryInterface: Shared<ConstStr> =
    Shared(&SC_DYNAMIC_STORE_PROP_NET_PRIMARY_INTERFACE);

#[unsafe(no_mangle)]
pub static kSCEntNetIPv4: Shared<ConstStr> = Shared(&SC_ENT_NET_IPV4);
#[unsafe(no_mangle)]
pub static kSCEntNetIPv6: Shared<ConstStr> = Shared(&SC_ENT_NET_IPV6);
#[unsafe(no_mangle)]
pub static kSCEntNetInterface: Shared<ConstStr> = Shared(&SC_ENT_NET_INTERFACE);

#[unsafe(no_mangle)]
pub static kSCPropNetProxiesExceptionsList: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_EXCEPTIONS_LIST);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesExcludeSimpleHostnames: Shared<ConstStr> =
    Shared(&SC_PROP_NET_PROXIES_EXCLUDE_SIMPLE_HOSTNAMES);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesFTPEnable: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_FTP_ENABLE);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesFTPPort: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_FTP_PORT);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesFTPProxy: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_FTP_PROXY);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesHTTPEnable: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_HTTP_ENABLE);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesHTTPPort: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_HTTP_PORT);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesHTTPProxy: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_HTTP_PROXY);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesHTTPSEnable: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_HTTPS_ENABLE);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesHTTPSPort: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_HTTPS_PORT);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesHTTPSProxy: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_HTTPS_PROXY);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesProxyAutoConfigEnable: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_PAC_ENABLE);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesProxyAutoConfigURLString: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_PAC_URL_STRING);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesProxyAutoDiscoveryEnable: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_WPAD_ENABLE);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesSOCKSEnable: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_SOCKS_ENABLE);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesSOCKSPort: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_SOCKS_PORT);
#[unsafe(no_mangle)]
pub static kSCPropNetProxiesSOCKSProxy: Shared<ConstStr> = Shared(&SC_PROP_NET_PROXIES_SOCKS_PROXY);
