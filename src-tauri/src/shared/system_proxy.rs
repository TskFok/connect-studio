//! 让 reqwest 客户端在 macOS 上遵守系统代理的例外列表。
//!
//! reqwest 在 macOS 上只读取系统代理地址，不读取 `ExceptionsList`，例外主机也会经过代理。
//! 例外规则与 `NO_PROXY` 语义不同（`169.254/16` 这类缩写网段、`example.com` 不含子域名等），
//! 因此不做转换，直接由 CFNetwork 按系统规则判断。其他平台沿用 reqwest 的行为。

/// 代替 `reqwest::Client::builder()`，用于访问用户填写的地址。
pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    #[cfg(target_os = "macos")]
    if !macos::env_configures_proxy(|name| std::env::var_os(name)) {
        return reqwest::Client::builder().proxy(macos::proxy(macos::system_settings));
    }
    reqwest::Client::builder()
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2_cf_network::{
        kCFProxyHostNameKey, kCFProxyPortNumberKey, kCFProxyTypeHTTP, kCFProxyTypeHTTPS,
        kCFProxyTypeKey, CFNetworkCopyProxiesForURL, CFNetworkCopySystemProxySettings,
    };
    use objc2_core_foundation::{
        CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL,
    };
    use std::ffi::OsString;

    type Settings = CFDictionary<CFString, CFType>;

    /// 代理环境变量是显式配置，整体优先于系统设置，此时沿用 reqwest 的行为：
    /// 设置了 `NO_PROXY` 就只看 `NO_PROXY`，系统例外列表也不作用于环境变量指定的代理。
    pub(super) fn env_configures_proxy(get: impl Fn(&str) -> Option<OsString>) -> bool {
        [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
        ]
        .into_iter()
        .any(|name| get(name).is_some_and(|value| !value.is_empty()))
    }

    pub(super) fn system_settings() -> Option<CFRetained<Settings>> {
        // SAFETY: 该函数没有前置条件，返回的字典以 CFString 为键、CF 对象为值。
        unsafe {
            CFNetworkCopySystemProxySettings()
                .map(|settings| CFRetained::cast_unchecked::<Settings>(settings))
        }
    }

    /// 每次建立连接时读取设置，系统代理变更立即生效；一次读取加判断约十几微秒。
    pub(super) fn proxy(
        settings: impl Fn() -> Option<CFRetained<Settings>> + Send + Sync + 'static,
    ) -> reqwest::Proxy {
        reqwest::Proxy::custom(move |url| proxy_for(&*settings()?, url.as_str()))
    }

    /// 返回访问 `url` 应使用的 HTTP 代理；例外主机或未启用代理时返回 `None`，即直连。
    ///
    /// 与 reqwest 一致，只使用 HTTP/HTTPS 代理，跳过 PAC 与 SOCKS。
    fn proxy_for(settings: &Settings, url: &str) -> Option<String> {
        let url = CFURL::from_string(None, &CFString::from_str(url), None)?;
        // SAFETY: `settings` 与返回数组中的字典都以 CFString 为键、CF 对象为值；
        // 键名常量由 CFNetwork 提供，在进程生命周期内有效。
        unsafe {
            let proxies = CFNetworkCopyProxiesForURL(&url, settings.as_opaque());
            let proxies = CFRetained::cast_unchecked::<CFArray<Settings>>(proxies);
            let proxy = proxies.iter().find(|proxy| {
                proxy
                    .get(kCFProxyTypeKey)
                    .and_then(|kind| kind.downcast::<CFString>().ok())
                    .is_some_and(|kind| *kind == *kCFProxyTypeHTTP || *kind == *kCFProxyTypeHTTPS)
            })?;
            let host = proxy
                .get(kCFProxyHostNameKey)?
                .downcast::<CFString>()
                .ok()?;
            let port = proxy
                .get(kCFProxyPortNumberKey)?
                .downcast::<CFNumber>()
                .ok()?
                .as_i32()?;
            Some(format!("http://{host}:{port}"))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{
            io::{Read, Write},
            net::{SocketAddr, TcpListener},
        };

        /// 与 `scutil --proxy` 结构相同的设置，不读取本机配置。
        fn settings(port: u16, exceptions: &[&str]) -> CFRetained<Settings> {
            let on = CFNumber::new_i32(1);
            let host = CFString::from_str("127.0.0.1");
            let port = CFNumber::new_i32(port.into());
            let exceptions: Vec<_> = exceptions.iter().map(|e| CFString::from_str(e)).collect();
            let exceptions = CFArray::from_retained_objects(&exceptions);
            let entries: [(&str, &CFType); 7] = [
                ("HTTPEnable", &on),
                ("HTTPProxy", &host),
                ("HTTPPort", &port),
                ("HTTPSEnable", &on),
                ("HTTPSProxy", &host),
                ("HTTPSPort", &port),
                ("ExceptionsList", exceptions.as_opaque()),
            ];
            let keys = entries.map(|(key, _)| CFString::from_str(key));
            CFDictionary::from_slices(&keys.each_ref().map(|key| &**key), &entries.map(|e| e.1))
        }

        #[test]
        fn exceptions_follow_system_rules() {
            let exceptions = [
                "127.0.0.1",
                "localhost",
                "192.168.0.0/16",
                "169.254/16",
                "*.local",
                "example.com",
                "<local>",
            ];
            let settings = settings(7890, &exceptions);
            for url in [
                "http://127.0.0.1:9200/",
                "http://localhost:3000/",
                "https://192.168.1.5/",
                "http://169.254.3.4/",
                "http://nas.local/",
                "https://example.com/",
            ] {
                assert_eq!(proxy_for(&settings, url), None, "{url} 应直连");
            }
            for url in [
                "http://api.test/",
                "https://api.test/",
                "http://192.169.1.5/",
                "http://192.168.evil.test/",
                "https://sub.example.com/",
            ] {
                assert_eq!(
                    proxy_for(&settings, url).as_deref(),
                    Some("http://127.0.0.1:7890"),
                    "{url} 应经过代理"
                );
            }
        }

        #[test]
        fn disabled_system_proxy_connects_directly() {
            assert_eq!(proxy_for(&CFDictionary::empty(), "http://api.test/"), None);
        }

        #[test]
        fn any_non_empty_proxy_variable_takes_precedence() {
            let env = |name: &'static str, value: &'static str| {
                env_configures_proxy(move |key| (key == name).then(|| value.into()))
            };
            assert!(env("NO_PROXY", "localhost"));
            assert!(env("https_proxy", "http://127.0.0.1:1"));
            assert!(!env("NO_PROXY", ""));
            assert!(!env("PATH", "/bin"));
        }

        fn serve_once(body: &'static str) -> SocketAddr {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            });
            addr
        }

        #[tokio::test]
        async fn client_bypasses_proxy_only_for_exceptions() {
            let target = serve_once("direct");
            let proxy_port = serve_once("proxied").port();
            let client = reqwest::Client::builder()
                .proxy(proxy(move || {
                    Some(settings(proxy_port, &["*.internal.test"]))
                }))
                .resolve("api.internal.test", target)
                .build()
                .unwrap();
            let get = |host: &str| {
                client
                    .get(format!("http://{host}:{}/", target.port()))
                    .send()
            };

            let direct = get("api.internal.test").await.unwrap();
            assert_eq!(direct.text().await.unwrap(), "direct");
            let proxied = get("api.external.test").await.unwrap();
            assert_eq!(proxied.text().await.unwrap(), "proxied");
        }
    }
}
