//! The functions our `winhttp.dll` and `wininet.dll` export (by name),
//! for the check `cargo xtask win32` makes of the built DLLs (ADR 0095).

/// `winhttp.dll`'s exports, sorted.
pub const WINHTTP_EXPORTS: &[&str] = &[
    "WinHttpAddRequestHeaders",
    "WinHttpCheckPlatform",
    "WinHttpCloseHandle",
    "WinHttpConnect",
    "WinHttpGetDefaultProxyConfiguration",
    "WinHttpGetIEProxyConfigForCurrentUser",
    "WinHttpOpen",
    "WinHttpOpenRequest",
    "WinHttpQueryDataAvailable",
    "WinHttpQueryHeaders",
    "WinHttpQueryOption",
    "WinHttpReadData",
    "WinHttpReceiveResponse",
    "WinHttpSendRequest",
    "WinHttpSetOption",
    "WinHttpSetStatusCallback",
    "WinHttpSetTimeouts",
    "WinHttpWriteData",
];

/// `wininet.dll`'s exports, sorted.
pub const WININET_EXPORTS: &[&str] = &[
    "HttpAddRequestHeadersA",
    "HttpAddRequestHeadersW",
    "HttpOpenRequestA",
    "HttpOpenRequestW",
    "HttpQueryInfoA",
    "HttpQueryInfoW",
    "HttpSendRequestA",
    "HttpSendRequestW",
    "InternetCloseHandle",
    "InternetConnectA",
    "InternetConnectW",
    "InternetCrackUrlA",
    "InternetCrackUrlW",
    "InternetGetConnectedState",
    "InternetGetConnectedStateExW",
    "InternetOpenA",
    "InternetOpenUrlA",
    "InternetOpenUrlW",
    "InternetOpenW",
    "InternetQueryDataAvailable",
    "InternetQueryOptionW",
    "InternetReadFile",
    "InternetSetOptionA",
    "InternetSetOptionW",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_and_unique() {
        assert!(WINHTTP_EXPORTS.windows(2).all(|w| w[0] < w[1]));
        assert!(WININET_EXPORTS.windows(2).all(|w| w[0] < w[1]));
    }
}
