//! 全部 HTTP 服务共用 rustls/UA/代理/网卡选择和安全日志。无配置时不使用环境代理。

use crate::{Error, Result};
use futures::StreamExt;
use mystocks_domain::{Config, NetworkConfig};
use reqwest::{
    Client, Method, Request, RequestBuilder, Response, Url,
    header::{HeaderMap, HeaderValue, USER_AGENT},
};
use serde::de::DeserializeOwned;
use std::{
    net::IpAddr,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
pub const JSON_BODY_LIMIT: usize = 16 * 1024 * 1024;
static REQUEST_ID: AtomicU64 = AtomicU64::new(1);
static SESSION_SEED: OnceLock<u64> = OnceLock::new();

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HttpRoute {
    Direct,
    Proxy {
        kind: String,
        host: String,
        port: u16,
    },
    Interface {
        name: String,
        local_address: Option<IpAddr>,
        binding: InterfaceBinding,
    },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InterfaceBinding {
    Device,
    LocalAddress,
}

#[derive(Clone)]
pub struct HttpClient {
    client: Client,
    user_agent: Arc<str>,
    route: HttpRoute,
    network: NetworkConfig,
}
impl std::fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpClient")
            .field("route", &self.route)
            .finish_non_exhaustive()
    }
}
impl HttpClient {
    pub fn from_config(config: &Config) -> Result<Self> {
        Self::new(&config.network)
    }
    pub fn new(config: &NetworkConfig) -> Result<Self> {
        let seed = *SESSION_SEED.get_or_init(|| {
            let mut bytes = [0u8; 8];
            if getrandom::fill(&mut bytes).is_ok() {
                u64::from_ne_bytes(bytes)
            } else {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|v| v.as_nanos() as u64)
                    .unwrap_or(0)
                    ^ u64::from(std::process::id())
            }
        });
        Self::with_seed(config, seed)
    }
    /// 显式种子让离线测试与所有客户端共享相同的进程 UA。
    pub fn with_seed(config: &NetworkConfig, session_seed: u64) -> Result<Self> {
        let mut network = config.clone();
        network.normalize();
        network
            .validate()
            .map_err(|error| Error::Config(error.to_string()))?;
        let user_agent: Arc<str> = network
            .session_user_agent(session_seed)
            .into_string()
            .into();
        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(&user_agent)
                .map_err(|_| Error::Config("User-Agent 含无效控制字符".into()))?,
        );
        let mut builder = Client::builder()
            .use_rustls_tls()
            .no_proxy()
            .default_headers(headers)
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(REQUEST_TIMEOUT)
            .pool_idle_timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 10 {
                    attempt.error("too many redirects")
                } else if attempt.previous().last().is_some_and(|previous| {
                    previous.scheme() == "https" && attempt.url().scheme() != "https"
                }) {
                    attempt.error("HTTPS downgrade is forbidden")
                } else {
                    attempt.follow()
                }
            }));
        let route = if !network.network_interface.is_empty() {
            let interface =
                mystocks_platform::network::resolve_interface(&network.network_interface)
                    .map_err(|e| Error::Config(format!("网卡绑定失败：{e}")))?;
            if !interface.is_up {
                return Err(Error::Config("选定网卡未启用".into()));
            }
            if interface.addresses.iter().all(IpAddr::is_unspecified) {
                return Err(Error::Config("选定网卡没有有效地址".into()));
            }
            #[cfg(any(
                target_os = "macos",
                target_os = "linux",
                target_os = "android",
                target_os = "ios"
            ))]
            {
                // reqwest/hyper 在 connect 前设置 IP_BOUND_IF/SO_BINDTODEVICE，设置失败会终止连接。
                builder = builder.interface(&interface.name);
                HttpRoute::Interface {
                    name: interface.name,
                    local_address: None,
                    binding: InterfaceBinding::Device,
                }
            }
            #[cfg(windows)]
            {
                // reqwest 0.12 在 Windows 只提供源地址绑定；明确报告能力，绝不退到默认源地址。
                let address = interface
                    .ipv4_address()
                    .map(IpAddr::V4)
                    .or_else(|| interface.ipv6_address().map(IpAddr::V6))
                    .ok_or_else(|| Error::Config("选定网卡没有可绑定的源地址".into()))?;
                builder = builder.local_address(address);
                tracing::info!(
                    binding = "source-address",
                    "Windows HTTP 使用选定网卡源地址绑定"
                );
                HttpRoute::Interface {
                    name: interface.name,
                    local_address: Some(address),
                    binding: InterfaceBinding::LocalAddress,
                }
            }
            #[cfg(not(any(
                target_os = "macos",
                target_os = "linux",
                target_os = "android",
                target_os = "ios",
                windows
            )))]
            {
                return Err(Error::Config("当前平台不能为 HTTP 绑定选定网卡".into()));
            }
        } else if network.proxy_active() {
            let mut proxy_url = Url::parse(&format!(
                "{}://localhost",
                if network.proxy_type == "socks5" {
                    "socks5h"
                } else {
                    "http"
                }
            ))
            .map_err(|_| Error::Config("代理类型无效".into()))?;
            let host = network.proxy_host.trim_matches(['[', ']']);
            proxy_url
                .set_host(Some(host))
                .map_err(|_| Error::Config("代理主机无效".into()))?;
            proxy_url
                .set_port(Some(network.proxy_port as u16))
                .map_err(|_| Error::Config("代理端口无效".into()))?;
            let mut proxy =
                reqwest::Proxy::all(proxy_url).map_err(|_| Error::Config("代理地址无效".into()))?;
            if !network.proxy_user.is_empty() || !network.proxy_password.is_empty() {
                proxy = proxy.basic_auth(&network.proxy_user, &network.proxy_password);
            }
            builder = builder.proxy(proxy);
            HttpRoute::Proxy {
                kind: network.proxy_type.clone(),
                host: network.proxy_host.clone(),
                port: network.proxy_port as u16,
            }
        } else {
            HttpRoute::Direct
        };
        let client = builder
            .build()
            .map_err(|e| Error::network("创建 HTTP 客户端", &e))?;
        Ok(Self {
            client,
            user_agent,
            route,
            network,
        })
    }
    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }
    pub fn route(&self) -> &HttpRoute {
        &self.route
    }
    pub fn request(&self, method: Method, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.client.request(method, url)
    }
    pub fn get(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.client.get(url)
    }

    pub async fn send(
        &self,
        builder: RequestBuilder,
        operation: &str,
        cancel: &CancellationToken,
    ) -> Result<Response> {
        let response = self.send_response(builder, operation, cancel).await?;
        if !response.status().is_success() {
            return Err(Error::HttpStatus {
                operation: operation.into(),
                status: response.status().as_u16(),
            });
        }
        Ok(response)
    }

    pub(crate) async fn send_response(
        &self,
        builder: RequestBuilder,
        operation: &str,
        cancel: &CancellationToken,
    ) -> Result<Response> {
        if cancel.is_cancelled() {
            return Err(Error::Canceled);
        }
        self.validate_interface()?;
        let request = builder.build().map_err(|e| Error::network(operation, &e))?;
        let id = REQUEST_ID.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        // 只记录方法、脱敏地址和时间；Authorization、Cookie、请求/响应正文永不写日志。
        tracing::info!(request_id=id, operation, method=%request.method(), url=%safe_url_for_log(request.url()), "HTTP 开始");
        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Error::Canceled),
            response = self.client.execute(request) => response.map_err(|e| Error::network(operation, &e)),
        };
        match &response {
            Ok(response) => tracing::info!(
                request_id = id,
                operation,
                status = response.status().as_u16(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "HTTP 完成"
            ),
            Err(_) => tracing::warn!(
                request_id = id,
                operation,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "HTTP 传输失败"
            ),
        }
        response
    }

    pub async fn bytes(
        &self,
        builder: RequestBuilder,
        operation: &str,
        limit: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let response = self.send(builder, operation, cancel).await?;
        read_body(response, operation, limit, cancel).await
    }
    pub async fn json<T: DeserializeOwned>(
        &self,
        builder: RequestBuilder,
        operation: &str,
        cancel: &CancellationToken,
    ) -> Result<T> {
        let bytes = self
            .bytes(builder, operation, JSON_BODY_LIMIT, cancel)
            .await?;
        serde_json::from_slice(&bytes).map_err(|_| Error::payload(operation, "无效 JSON"))
    }
    pub async fn probe(&self, url: Url, cancel: &CancellationToken) -> Result<Duration> {
        let started = Instant::now();
        self.bytes(self.get(url), "连接探测", 1024 * 1024, cancel)
            .await?;
        Ok(started.elapsed())
    }
    fn validate_interface(&self) -> Result<()> {
        if self.network.network_interface.is_empty() {
            return Ok(());
        }
        let iface = mystocks_platform::network::resolve_interface(&self.network.network_interface)
            .map_err(|e| Error::Config(format!("网卡状态检查失败：{e}")))?;
        if !iface.is_up {
            return Err(Error::Config("选定网卡已停用".into()));
        }
        if let HttpRoute::Interface {
            local_address: Some(address),
            ..
        } = &self.route
            && !iface.addresses.contains(address)
        {
            return Err(Error::Config(
                "选定网卡地址已改变，请重建 HTTP 客户端".into(),
            ));
        }
        Ok(())
    }
}

pub(crate) async fn read_body(
    response: Response,
    operation: &str,
    limit: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(Error::BodyTooLarge {
            operation: operation.into(),
            limit,
        });
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    loop {
        let chunk = tokio::select! { biased; _ = cancel.cancelled() => return Err(Error::Canceled), chunk = stream.next() => chunk };
        let Some(chunk) = chunk else { break };
        let chunk = chunk.map_err(|e| Error::network(operation, &e))?;
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(Error::BodyTooLarge {
                operation: operation.into(),
                limit,
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub fn safe_url_for_log(url: &Url) -> String {
    let mut safe = url.clone();
    let _ = safe.set_username("");
    let _ = safe.set_password(None);
    safe.set_fragment(None);
    // Gist ID/文件版本也可能是私密定位符，日志只保留资源类别。
    if safe.path().starts_with("/gists/") {
        safe.set_path("/gists/<redacted>");
    }
    if safe
        .host_str()
        .is_some_and(|host| host.ends_with("githubusercontent.com"))
    {
        safe.set_path("/<redacted>");
    }
    let pairs: Vec<(String, String)> = safe
        .query_pairs()
        .map(|(key, value)| {
            let lower = key.to_ascii_lowercase();
            let sensitive = [
                "token",
                "password",
                "secret",
                "authorization",
                "credential",
                "signature",
                "api_key",
                "access_key",
            ]
            .iter()
            .any(|part| lower.contains(part));
            (
                key.into_owned(),
                if sensitive {
                    "<redacted>".into()
                } else {
                    value.into_owned()
                },
            )
        })
        .collect();
    safe.set_query(None);
    if !pairs.is_empty() {
        safe.query_pairs_mut().extend_pairs(pairs);
    }
    safe.to_string()
}

/// 返回仅包含方法和脱敏 URL 的摘要，供应用层诊断展示。
pub fn safe_request_summary(request: &Request) -> String {
    format!("{} {}", request.method(), safe_url_for_log(request.url()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_agent_proxy_exclusion_and_sensitive_urls() {
        let mut config = NetworkConfig::default();
        let a = HttpClient::with_seed(&config, 1).unwrap();
        let b = HttpClient::with_seed(&config, 1).unwrap();
        assert_eq!(a.user_agent(), b.user_agent());
        config.user_agent_mode = "custom".into();
        config.user_agent = "offline-fixture".into();
        assert_eq!(
            HttpClient::with_seed(&config, 2).unwrap().user_agent(),
            "offline-fixture"
        );
        let safe = safe_url_for_log(
            &Url::parse(
                "https://user:password@example.com/gists/private-id?token=real-secret&field=199112",
            )
            .unwrap(),
        );
        assert!(!safe.contains("password"));
        assert!(!safe.contains("private-id"));
        assert!(!safe.contains("real-secret"));
        assert!(safe.contains("199112"));
    }
    #[test]
    fn incomplete_proxy_cannot_silently_use_a_direct_route() {
        for proxy_type in ["http", "socks5"] {
            let mut config = NetworkConfig {
                proxy_type: proxy_type.into(),
                proxy_user: "fixture-user".into(),
                proxy_password: "fixture-secret".into(),
                ..Default::default()
            };
            let error = HttpClient::with_seed(&config, 0).unwrap_err();
            assert!(error.to_string().contains("代理主机"));
            assert!(!error.to_string().contains("fixture-secret"));
            config.proxy_host = "127.0.0.1".into();
            for port in [0, -1, 65536] {
                config.proxy_port = port;
                assert!(HttpClient::with_seed(&config, 0).is_err());
            }
        }
    }

    #[test]
    fn nonexistent_interface_cannot_fall_back_to_proxy_or_default_route() {
        let config = NetworkConfig {
            network_interface: "mystocks-nonexistent-interface".into(),
            proxy_type: "http".into(),
            proxy_host: "127.0.0.1".into(),
            proxy_port: 1,
            ..Default::default()
        };
        assert!(HttpClient::with_seed(&config, 0).is_err());
    }
}
