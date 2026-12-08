//! GitHub 发布检查与流式原子下载。不启动定时器、不打开安装包、不调用 GUI。

use crate::{Error, Result, atomic_file::sync_parent, http::HttpClient, paths::DesktopPlatform};
use futures::StreamExt;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

pub const ACCELERATION_PREFIX: &str = "https://gh-proxy.com/";
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

/// 同时接受 SemVer beta.7 和历史标签 0.0.7.beta7；比较不受整数位数限制。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleaseVersion {
    core: Vec<String>,
    prerelease: Vec<String>,
}
impl ReleaseVersion {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().strip_prefix(['v', 'V']).unwrap_or(raw.trim());
        let (without_build, build) = raw
            .split_once('+')
            .map_or((raw, None), |(a, b)| (a, Some(b)));
        if build.is_some_and(|b| b.is_empty() || !b.split('.').all(valid_identifier)) {
            return None;
        }
        let (core, pre) = if let Some((core, pre)) = without_build.split_once('-') {
            (core, Some(pre.to_owned()))
        } else {
            let mut legacy = None;
            for marker in [".alpha", ".beta", ".rc"] {
                if let Some(position) = without_build.to_ascii_lowercase().find(marker) {
                    legacy = Some((
                        &without_build[..position],
                        without_build[position + 1..].to_owned(),
                    ));
                    break;
                }
            }
            legacy.map_or((without_build, None), |(core, pre)| (core, Some(pre)))
        };
        if core.is_empty()
            || !core
                .split('.')
                .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        let mut core: Vec<String> = core.split('.').map(normalize_digits).collect();
        while core.len() > 1 && core.last().is_some_and(|n| n == "0") {
            core.pop();
        }
        let mut prerelease = Vec::new();
        if let Some(pre) = pre {
            if pre.is_empty() || !pre.split('.').all(valid_identifier) {
                return None;
            }
            for part in pre.split('.') {
                let lower = part.to_ascii_lowercase();
                let legacy = ["alpha", "beta", "rc"].into_iter().find_map(|name| {
                    lower
                        .strip_prefix(name)
                        .filter(|tail| !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()))
                        .map(|tail| (name, tail))
                });
                if let Some((name, number)) = legacy {
                    prerelease.push(name.into());
                    prerelease.push(normalize_digits(number));
                } else {
                    prerelease.push(if part.bytes().all(|b| b.is_ascii_digit()) {
                        normalize_digits(part)
                    } else {
                        part.into()
                    });
                }
            }
        }
        Some(Self { core, prerelease })
    }
    pub fn is_prerelease(&self) -> bool {
        !self.prerelease.is_empty()
    }
}
impl Ord for ReleaseVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        for index in 0..self.core.len().max(other.core.len()) {
            let order = compare_digits(
                self.core.get(index).map(String::as_str).unwrap_or("0"),
                other.core.get(index).map(String::as_str).unwrap_or("0"),
            );
            if order != Ordering::Equal {
                return order;
            }
        }
        match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            _ => {}
        }
        for (left, right) in self.prerelease.iter().zip(&other.prerelease) {
            let numeric_l = left.bytes().all(|b| b.is_ascii_digit());
            let numeric_r = right.bytes().all(|b| b.is_ascii_digit());
            let order = match (numeric_l, numeric_r) {
                (true, true) => compare_digits(left, right),
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                _ => left.cmp(right),
            };
            if order != Ordering::Equal {
                return order;
            }
        }
        self.prerelease.len().cmp(&other.prerelease.len())
    }
}
impl PartialOrd for ReleaseVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
fn valid_identifier(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
fn normalize_digits(value: &str) -> String {
    let normalized = value.trim_start_matches('0');
    if normalized.is_empty() {
        "0".into()
    } else {
        normalized.into()
    }
}
fn compare_digits(left: &str, right: &str) -> Ordering {
    left.len().cmp(&right.len()).then_with(|| left.cmp(right))
}
pub fn is_newer_version(current: &str, remote: &str) -> bool {
    ReleaseVersion::parse(current)
        .zip(ReleaseVersion::parse(remote))
        .is_some_and(|(current, remote)| remote > current)
}

pub fn accelerated_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .get(..ACCELERATION_PREFIX.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(ACCELERATION_PREFIX))
    {
        trimmed.into()
    } else {
        format!("{ACCELERATION_PREFIX}{trimmed}")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Architecture {
    Arm64,
    X86_64,
    X86,
    Other,
}
impl Architecture {
    pub const fn current() -> Self {
        if cfg!(target_arch = "aarch64") {
            Self::Arm64
        } else if cfg!(target_arch = "x86_64") {
            Self::X86_64
        } else if cfg!(target_arch = "x86") {
            Self::X86
        } else {
            Self::Other
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
}
impl ReleaseInfo {
    pub fn platform_asset(&self) -> Option<&ReleaseAsset> {
        self.asset_for(DesktopPlatform::current(), Architecture::current())
    }
    pub fn asset_for(
        &self,
        platform: DesktopPlatform,
        architecture: Architecture,
    ) -> Option<&ReleaseAsset> {
        self.assets
            .iter()
            .enumerate()
            .filter_map(|(index, asset)| {
                asset_score(asset, platform, architecture)
                    .map(|score| (score, std::cmp::Reverse(index), asset))
            })
            .max_by_key(|(score, index, _)| (*score, *index))
            .map(|(_, _, asset)| asset)
    }
}
fn asset_score(
    asset: &ReleaseAsset,
    platform: DesktopPlatform,
    architecture: Architecture,
) -> Option<u16> {
    let name = asset.name.to_ascii_lowercase();
    if asset.browser_download_url.is_empty()
        || name.contains("checksum")
        || name.contains("sha256")
        || name.contains("symbols")
        || name.ends_with(".sig")
        || name.ends_with(".asc")
    {
        return None;
    }
    let matches_platform = match platform {
        DesktopPlatform::MacOs => ["macos", "darwin", "osx", "mac-", "mac_"]
            .iter()
            .any(|key| name.contains(key)),
        DesktopPlatform::Windows => ["windows", "win64", "win32", "win-", "win_"]
            .iter()
            .any(|key| name.contains(key)),
        DesktopPlatform::Linux => name.contains("linux") || name.ends_with(".appimage"),
    };
    if !matches_platform {
        return None;
    }
    let arm = name.contains("arm64") || name.contains("aarch64");
    let x64 = name.contains("x86_64")
        || name.contains("amd64")
        || name.contains("x64")
        || name.contains("win64");
    let x86 = name.contains("i686")
        || name.contains("i386")
        || name.contains("win32")
        || (name.contains("x86") && !x64);
    let universal = name.contains("universal");
    let score = if universal {
        110
    } else if arm || x64 || x86 {
        if (arm && architecture == Architecture::Arm64)
            || (x64 && architecture == Architecture::X86_64)
            || (x86 && architecture == Architecture::X86)
        {
            120
        } else {
            return None;
        }
    } else {
        80
    };
    let extension = if name.ends_with(".dmg")
        || name.ends_with(".exe")
        || name.ends_with(".msi")
        || name.ends_with(".appimage")
    {
        20
    } else if name.ends_with(".zip")
        || name.ends_with(".tar.gz")
        || name.ends_with(".tar.xz")
        || name.ends_with(".pkg")
    {
        10
    } else if name.ends_with(".deb") || name.ends_with(".rpm") {
        5
    } else {
        return None;
    };
    Some(score + extension)
}

#[derive(Clone, Debug)]
pub struct UpdateEndpoints {
    pub latest: Url,
    pub releases: Url,
}
impl Default for UpdateEndpoints {
    fn default() -> Self {
        Self {
            latest: Url::parse("https://api.github.com/repos/log2c/myStocks/releases/latest")
                .unwrap(),
            releases: Url::parse("https://api.github.com/repos/log2c/myStocks/releases").unwrap(),
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateChannel {
    Stable,
    Beta,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DownloadProgress {
    pub bytes_received: u64,
    pub bytes_total: Option<u64>,
}
#[derive(Clone, Debug)]
pub struct DownloadResult {
    pub path: PathBuf,
    pub bytes_received: u64,
}

#[derive(Clone, Debug)]
pub struct Updater {
    http: HttpClient,
    endpoints: UpdateEndpoints,
}
impl Updater {
    pub fn new(http: HttpClient) -> Self {
        Self {
            http,
            endpoints: UpdateEndpoints::default(),
        }
    }
    pub fn with_endpoints(http: HttpClient, endpoints: UpdateEndpoints) -> Self {
        Self { http, endpoints }
    }
    pub async fn check(
        &self,
        current_version: &str,
        channel: UpdateChannel,
        cancel: &CancellationToken,
    ) -> Result<Option<ReleaseInfo>> {
        let current = ReleaseVersion::parse(current_version)
            .ok_or_else(|| Error::Config("本地版本格式无效".into()))?;
        let url = match channel {
            UpdateChannel::Stable => self.endpoints.latest.clone(),
            UpdateChannel::Beta => self.endpoints.releases.clone(),
        };
        let builder = self
            .http
            .get(url)
            .header("Accept", "application/vnd.github+json")
            .timeout(CHECK_TIMEOUT);
        let value: serde_json::Value = match self.http.json(builder, "更新检查", cancel).await {
            Err(Error::HttpStatus { status: 404, .. }) => return Ok(None),
            result => result?,
        };
        let releases: Vec<ReleaseInfo> = if channel == UpdateChannel::Beta {
            serde_json::from_value(value)
                .map_err(|_| Error::payload("更新检查", "发布列表格式无效"))?
        } else {
            vec![
                serde_json::from_value(value)
                    .map_err(|_| Error::payload("更新检查", "发布信息格式无效"))?,
            ]
        };
        Ok(releases
            .into_iter()
            .filter(|release| !release.draft && !release.tag_name.trim().is_empty())
            .filter_map(|release| {
                let version = ReleaseVersion::parse(&release.tag_name)?;
                if version <= current
                    || (channel == UpdateChannel::Stable
                        && (release.prerelease || version.is_prerelease()))
                {
                    None
                } else {
                    Some((version, release))
                }
            })
            .max_by(|(left, _), (right, _)| left.cmp(right))
            .map(|(_, release)| release))
    }

    /// 逐块写入同目录临时文件，完整成功后才替换目标。取消或失败由 TempPath 自动清理。
    pub async fn download(
        &self,
        asset: &ReleaseAsset,
        directory: &Path,
        accelerate: bool,
        progress: Option<&tokio::sync::watch::Sender<DownloadProgress>>,
        cancel: &CancellationToken,
    ) -> Result<DownloadResult> {
        validate_asset_name(&asset.name)?;
        if cancel.is_cancelled() {
            return Err(Error::Canceled);
        }
        let source = if accelerate {
            accelerated_url(&asset.browser_download_url)
        } else {
            asset.browser_download_url.trim().into()
        };
        let url = Url::parse(&source).map_err(|_| Error::Config("下载地址无效".into()))?;
        if !matches!(url.scheme(), "https" | "http") {
            return Err(Error::Config("下载地址必须是 HTTP(S)".into()));
        }
        let response = self
            .http
            .send(
                self.http.get(url).timeout(DOWNLOAD_TIMEOUT),
                "更新包下载",
                cancel,
            )
            .await?;
        let expected_total = response
            .content_length()
            .or((asset.size > 0).then_some(asset.size));
        if response
            .content_length()
            .zip((asset.size > 0).then_some(asset.size))
            .is_some_and(|(length, size)| length != size)
        {
            return Err(Error::payload("更新包下载", "响应长度与资产大小不一致"));
        }
        tokio::fs::create_dir_all(directory)
            .await
            .map_err(|e| Error::io("创建下载目录", directory, e))?;
        let destination = directory.join(&asset.name);
        if tokio::fs::symlink_metadata(&destination)
            .await
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err(Error::Config("下载目标不能是符号链接".into()));
        }
        let temporary = tempfile::Builder::new()
            .prefix(".mystocks-download-")
            .suffix(".part")
            .tempfile_in(directory)
            .map_err(|e| Error::io("创建下载临时文件", directory, e))?;
        let (file, temp_path) = temporary.into_parts();
        let mut file = tokio::fs::File::from_std(file);
        let mut stream = response.bytes_stream();
        let mut received = 0u64;
        let publish = |received| {
            if let Some(sender) = progress {
                sender.send_replace(DownloadProgress {
                    bytes_received: received,
                    bytes_total: expected_total,
                });
            }
        };
        publish(0);
        loop {
            let next = tokio::select! { biased; _ = cancel.cancelled() => return Err(Error::Canceled), next = stream.next() => next };
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|e| Error::network("更新包下载", &e))?;
            received = received
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| Error::payload("更新包下载", "下载长度溢出"))?;
            if expected_total.is_some_and(|total| received > total) {
                return Err(Error::payload("更新包下载", "实际长度超过声明大小"));
            }
            tokio::select! { biased; _ = cancel.cancelled() => return Err(Error::Canceled), result = file.write_all(&chunk) => result.map_err(|e| Error::io("写入更新包",&destination,e))? };
            publish(received);
        }
        if received == 0 || expected_total.is_some_and(|total| received != total) {
            return Err(Error::payload("更新包下载", "下载内容为空或未完整接收"));
        }
        file.flush()
            .await
            .map_err(|e| Error::io("刷新更新包", &destination, e))?;
        file.sync_all()
            .await
            .map_err(|e| Error::io("同步更新包", &destination, e))?;
        drop(file);
        if cancel.is_cancelled() {
            return Err(Error::Canceled);
        }
        temp_path
            .persist(&destination)
            .map_err(|e| Error::io("提交下载文件", &destination, e.error))?;
        sync_parent(&destination)?;
        publish(received);
        Ok(DownloadResult {
            path: destination,
            bytes_received: received,
        })
    }
    pub fn is_newer_version(current: &str, remote: &str) -> bool {
        is_newer_version(current, remote)
    }
    pub fn accelerated_url(url: &str) -> String {
        accelerated_url(url)
    }
}
fn validate_asset_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.trim() != name
        || name.contains(['\\', '/', '\0'])
        || name.contains(':')
        || name.chars().any(char::is_control)
        || Path::new(name).components().count() != 1
        || !matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
    {
        return Err(Error::Config("更新包文件名不能包含路径或控制字符".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn semantic_and_legacy_beta_precedence() {
        for (current, remote) in [
            ("0.0.7", "v0.0.8-beta.1"),
            ("0.0.8-beta.2", "v0.0.8-beta.10"),
            ("0.0.8-beta.10", "v0.0.8"),
            ("0.0.8-alpha.1", "v0.0.8-beta.1"),
            ("0.0.7.beta7", "0.0.7.beta10"),
            ("v0.0.7.beta7", "0.0.7-beta.8"),
            ("0.0.7.beta7", "0.0.7"),
            ("0.0.7-beta.99999999999999999999999", "0.0.7"),
        ] {
            assert!(is_newer_version(current, remote), "{current} -> {remote}");
        }
        for (current, remote) in [
            ("0.0.8", "v0.0.8-beta.1"),
            ("0.0.8-beta.10", "v0.0.8-beta.2"),
            ("0.0.8-beta.1+local", "v0.0.8-beta.1+remote"),
            ("0.0.8", "invalid"),
            ("0.0.7.beta7", "0.0.7-beta.7"),
            ("1.0", "1.0.0"),
            ("1.0", "1.0-"),
            ("1.0", "1.0+"),
        ] {
            assert!(!is_newer_version(current, remote), "{current} -> {remote}");
        }
    }
    #[test]
    fn mirror_rules_and_platform_assets() {
        assert_eq!(accelerated_url("  "), "");
        let url =
            "https://github.com/log2c/myStocks/releases/download/v1.2.3/MyStocks-macos-release.zip";
        assert_eq!(accelerated_url(url), format!("{ACCELERATION_PREFIX}{url}"));
        assert_eq!(accelerated_url(&accelerated_url(url)), accelerated_url(url));
        assert_eq!(
            accelerated_url(&accelerated_url(url).to_uppercase()).to_lowercase(),
            accelerated_url(url).to_lowercase()
        );
        let release = ReleaseInfo {
            assets: [
                "MyStocks-windows-release-v0.0.7.zip",
                "MyStocks-macos-release-v0.0.7.zip",
                "MyStocks-macos-arm64.dmg",
                "MyStocks-macos-x86_64.dmg",
                "MyStocks-macos-arm64.sha256",
            ]
            .into_iter()
            .map(|name| ReleaseAsset {
                name: name.into(),
                browser_download_url: url.into(),
                size: 0,
            })
            .collect(),
            ..Default::default()
        };
        assert_eq!(
            release
                .asset_for(DesktopPlatform::MacOs, Architecture::Arm64)
                .unwrap()
                .name,
            "MyStocks-macos-arm64.dmg"
        );
        assert_eq!(
            release
                .asset_for(DesktopPlatform::MacOs, Architecture::X86_64)
                .unwrap()
                .name,
            "MyStocks-macos-x86_64.dmg"
        );
        assert!(
            release
                .asset_for(DesktopPlatform::Linux, Architecture::Arm64)
                .is_none()
        );
        assert!(validate_asset_name("../../evil").is_err());
        assert!(validate_asset_name("C:\\evil.zip").is_err());
    }
}
