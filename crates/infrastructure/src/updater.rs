//! GitHub 发布检查与流式原子下载。不启动定时器、不打开安装包、不调用 GUI。

use crate::{Error, Result, atomic_file::sync_parent, http::HttpClient, paths::DesktopPlatform};
use futures::StreamExt;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::BTreeSet,
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

pub const ACCELERATION_PREFIX: &str = "https://gh-proxy.com/";
/// 参考 ghproxy-extension 的公开节点：直连失败后按顺序回落到这些加速前缀。
/// 它们只代理 GitHub 域名，因此非 GitHub 地址不会被改写。
pub const ACCELERATION_PREFIXES: [&str; 3] = [
    ACCELERATION_PREFIX,
    "https://github.tbap.top/",
    "https://gh.dpik.top/",
];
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
    accelerated_url_with(ACCELERATION_PREFIX, url)
}

fn accelerated_url_with(prefix: &str, url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || ACCELERATION_PREFIXES.iter().any(|prefix| {
            trimmed
                .get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        })
    {
        trimmed.into()
    } else {
        format!("{}{trimmed}", prefix.trim_end_matches('/').to_owned() + "/")
    }
}

/// 加速节点只代理 GitHub 的 API 与下载域名；其他地址保持直连，避免把
/// 内网/本机测试地址交给第三方。
fn is_github_api(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case("api.github.com"))
}

fn is_github_download(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        let host = host.to_ascii_lowercase();
        host == "github.com"
            || host.ends_with(".github.com")
            || host == "raw.githubusercontent.com"
            || host == "codeload.github.com"
            || host == "gist.githubusercontent.com"
    })
}

/// 更新检查地址候选：直连优先，失败后再通过加速节点访问同一个 API。
fn check_candidates(url: &Url) -> Vec<Url> {
    let mut candidates = vec![url.clone()];
    if !is_github_api(url) {
        return candidates;
    }
    for prefix in ACCELERATION_PREFIXES {
        if let Ok(proxied) = Url::parse(&accelerated_url_with(prefix, url.as_str()))
            && !candidates.contains(&proxied)
        {
            candidates.push(proxied);
        }
    }
    candidates
}

/// 下载地址候选：用户选择加速时优先走加速节点，否则直连；另一侧仍然作为
/// 兜底，保证国内网络与 GitHub 偶发故障都能继续下载。
fn download_candidates(url: &Url, accelerate: bool) -> Vec<Url> {
    let direct = url.clone();
    if !is_github_download(url) {
        return vec![direct];
    }
    let mut accelerated = Vec::new();
    for prefix in ACCELERATION_PREFIXES {
        if let Ok(proxied) = Url::parse(&accelerated_url_with(prefix, url.as_str()))
            && proxied != direct
            && !accelerated.contains(&proxied)
        {
            accelerated.push(proxied);
        }
    }
    if accelerate {
        accelerated.push(direct);
        accelerated
    } else {
        let mut candidates = vec![direct];
        candidates.extend(accelerated);
        candidates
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
/// GitHub 的历史发布里 `body`/`assets` 等字段可能是 `null` 而不是缺失；
/// `serde(default)` 只处理缺失，这里把 `null` 也当成默认值，避免整份列表解析失败。
fn null_as_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub browser_download_url: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub size: u64,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    #[serde(default, deserialize_with = "null_as_default")]
    pub tag_name: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub html_url: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub body: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub assets: Vec<ReleaseAsset>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub prerelease: bool,
    #[serde(default, deserialize_with = "null_as_default")]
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
        || !name.ends_with(".zip")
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
    Some(score + 10)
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StagedUpdate {
    /// The unique directory containing the extracted bundle. It is intentionally
    /// outside the current installation bundle so a failed validation cannot
    /// modify the running application.
    pub staging_dir: PathBuf,
    pub bundle_dir: PathBuf,
    pub platform: DesktopPlatform,
}

impl StagedUpdate {
    pub fn bundle_path(&self) -> &Path {
        &self.bundle_dir
    }

    /// Return owned paths for handing to a process that will outlive this value.
    pub fn into_paths(self) -> (PathBuf, PathBuf) {
        (self.staging_dir, self.bundle_dir)
    }
}

pub const MAX_UPDATE_ENTRIES: usize = 4096;
pub const MAX_UPDATE_FILE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_UPDATE_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;

/// Extract a release archive into a unique sibling staging directory.
///
/// The archive must contain exactly one supported release bundle at its root:
/// `MyStocks/` on Windows or `MyStocks.app/` on macOS. Every path is checked
/// before extraction, and all limits are applied to uncompressed bytes. The
/// returned directory is owned by the caller and should be removed after the
/// replacement helper has completed.
pub fn stage_update_archive(
    archive: impl AsRef<Path>,
    staging_parent: impl AsRef<Path>,
) -> Result<StagedUpdate> {
    stage_update_archive_with_progress(archive, staging_parent, |_, _| {})
}

pub fn stage_update_archive_with_progress(
    archive: impl AsRef<Path>,
    staging_parent: impl AsRef<Path>,
    progress: impl FnMut(u64, u64) + Send + 'static,
) -> Result<StagedUpdate> {
    stage_update_archive_for_with_progress(
        archive,
        staging_parent,
        DesktopPlatform::current(),
        progress,
    )
}

/// Platform-explicit form of [`stage_update_archive`], useful for packaging
/// tests and callers that have already selected a release target.
pub fn stage_update_archive_for(
    archive: impl AsRef<Path>,
    staging_parent: impl AsRef<Path>,
    platform: DesktopPlatform,
) -> Result<StagedUpdate> {
    stage_update_archive_for_with_progress(archive, staging_parent, platform, |_, _| {})
}

pub fn stage_update_archive_for_with_progress(
    archive: impl AsRef<Path>,
    staging_parent: impl AsRef<Path>,
    platform: DesktopPlatform,
    mut progress: impl FnMut(u64, u64),
) -> Result<StagedUpdate> {
    let archive = archive.as_ref();
    let parent = staging_parent.as_ref();
    let root = match platform {
        DesktopPlatform::Windows => "MyStocks",
        DesktopPlatform::MacOs => "MyStocks.app",
        DesktopPlatform::Linux => {
            return Err(Error::Config("当前发布包仅支持 Windows 或 macOS".into()));
        }
    };
    if archive.as_os_str().is_empty() || parent.as_os_str().is_empty() {
        return Err(Error::Config("更新包路径不能为空".into()));
    }
    if std::fs::symlink_metadata(archive)
        .map_err(|error| Error::io("读取更新包", archive, error))?
        .file_type()
        .is_symlink()
    {
        return Err(Error::Config("更新包不能是符号链接".into()));
    }
    std::fs::create_dir_all(parent)
        .map_err(|error| Error::io("创建更新 staging 父目录", parent, error))?;
    if std::fs::symlink_metadata(parent)
        .map_err(|error| Error::io("读取更新 staging 父目录", parent, error))?
        .file_type()
        .is_symlink()
    {
        return Err(Error::Config("更新 staging 父目录不能是符号链接".into()));
    }

    let file = File::open(archive).map_err(|error| Error::io("打开更新包", archive, error))?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|_| Error::payload("更新包解压", "ZIP 格式无效"))?;
    if zip.is_empty() || zip.len() > MAX_UPDATE_ENTRIES {
        return Err(Error::payload("更新包解压", "ZIP 条目数量无效"));
    }

    let mut names = BTreeSet::new();
    let mut total_bytes = 0u64;
    let mut has_executable = false;
    let mut has_info_plist = false;
    for index in 0..zip.len() {
        let entry = zip
            .by_index(index)
            .map_err(|_| Error::payload("更新包解压", "ZIP 条目无法读取"))?;
        let name = validate_zip_entry_name(entry.name(), root)?;
        if !names.insert(name.clone()) {
            return Err(Error::payload("更新包解压", "ZIP 含有重复路径"));
        }
        let mode = entry.unix_mode();
        if mode.is_some_and(|mode| {
            let kind = mode & 0o170000;
            kind == 0o120000 || (kind != 0 && kind != 0o040000 && kind != 0o100000)
        }) {
            return Err(Error::payload("更新包解压", "ZIP 含有符号链接或特殊文件"));
        }
        if !entry.is_dir() {
            let size = entry.size();
            if size > MAX_UPDATE_FILE_BYTES {
                return Err(Error::payload("更新包解压", "单个文件超过大小上限"));
            }
            total_bytes = total_bytes
                .checked_add(size)
                .ok_or_else(|| Error::payload("更新包解压", "文件总大小溢出"))?;
            if total_bytes > MAX_UPDATE_TOTAL_BYTES {
                return Err(Error::payload("更新包解压", "文件总大小超过上限"));
            }
        }
        let expected_executable = match platform {
            DesktopPlatform::Windows => format!("{root}/MyStocks.exe"),
            DesktopPlatform::MacOs => format!("{root}/Contents/MacOS/MyStocks"),
            DesktopPlatform::Linux => unreachable!(),
        };
        has_executable |= name == expected_executable;
        has_info_plist |= name == format!("{root}/Contents/Info.plist");
    }
    if !has_executable || (platform == DesktopPlatform::MacOs && !has_info_plist) {
        return Err(Error::payload(
            "更新包解压",
            "ZIP 不包含当前平台要求的应用 bundle",
        ));
    }

    let staging = tempfile::Builder::new()
        .prefix(".mystocks-update-")
        .tempdir_in(parent)
        .map_err(|error| Error::io("创建更新 staging 目录", parent, error))?;
    let staging_path = staging.path().to_path_buf();
    let bundle_path = staging_path.join(root);
    let mut completed_bytes = 0u64;
    let mut reported_bytes = 0u64;
    progress(0, total_bytes);
    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|_| Error::payload("更新包解压", "ZIP 条目无法读取"))?;
        let name = validate_zip_entry_name(entry.name(), root)?;
        let destination = staging_path.join(name.replace('/', std::path::MAIN_SEPARATOR_STR));
        if entry.is_dir() {
            std::fs::create_dir_all(&destination)
                .map_err(|error| Error::io("创建更新目录", &destination, error))?;
            continue;
        }
        let parent = destination
            .parent()
            .ok_or_else(|| Error::payload("更新包解压", "ZIP 目标路径无效"))?;
        std::fs::create_dir_all(parent)
            .map_err(|error| Error::io("创建更新目录", parent, error))?;
        if parent_has_symlink(parent, &staging_path) {
            return Err(Error::payload("更新包解压", "ZIP 目标路径包含符号链接"));
        }
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)
            .map_err(|error| Error::io("创建更新文件", &destination, error))?;
        let expected_size = entry.size();
        let mut copied = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = entry
                .read(&mut buffer)
                .map_err(|_| Error::payload("更新包解压", "ZIP 文件读取失败"))?;
            if read == 0 {
                break;
            }
            copied = copied
                .checked_add(read as u64)
                .ok_or_else(|| Error::payload("更新包解压", "文件大小溢出"))?;
            if copied > expected_size || copied > MAX_UPDATE_FILE_BYTES {
                return Err(Error::payload("更新包解压", "实际文件超过声明大小"));
            }
            std::io::Write::write_all(&mut output, &buffer[..read])
                .map_err(|error| Error::io("写入更新文件", &destination, error))?;
            completed_bytes = completed_bytes
                .checked_add(read as u64)
                .ok_or_else(|| Error::payload("更新包解压", "文件总大小溢出"))?;
            if completed_bytes.saturating_sub(reported_bytes) >= 256 * 1024
                || completed_bytes == total_bytes
            {
                progress(completed_bytes, total_bytes);
                reported_bytes = completed_bytes;
            }
        }
        if copied != expected_size {
            return Err(Error::payload("更新包解压", "文件长度与 ZIP 声明不一致"));
        }
        output
            .sync_all()
            .map_err(|error| Error::io("同步更新文件", &destination, error))?;
        apply_zip_permissions(
            &destination,
            entry.unix_mode(),
            name == format!("{root}/Contents/MacOS/MyStocks"),
        );
    }
    if !bundle_path.is_dir() {
        return Err(Error::payload("更新包解压", "应用 bundle 目录缺失"));
    }
    let staging_dir = staging.keep();
    Ok(StagedUpdate {
        staging_dir,
        bundle_dir: bundle_path,
        platform,
    })
}

fn validate_zip_entry_name(name: &str, root: &str) -> Result<String> {
    if name.is_empty() || name.contains('\\') || name.contains('\0') || name.contains(':') {
        return Err(Error::payload("更新包解压", "ZIP 路径包含非法字符"));
    }
    let path = Path::new(name);
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::Normal(component)) if component == root)
        || components.any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(Error::payload(
            "更新包解压",
            "ZIP 路径包含绝对路径或路径穿越",
        ));
    }
    // `Path` drops a trailing separator, giving one canonical name for a
    // directory entry and preventing duplicate file/directory aliases.
    Ok(path
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/"))
}

fn parent_has_symlink(path: &Path, root: &Path) -> bool {
    let mut current = path;
    while current.starts_with(root) && current != root {
        if std::fs::symlink_metadata(current)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return true;
        }
        current = match current.parent() {
            Some(parent) => parent,
            None => break,
        };
    }
    false
}

fn apply_zip_permissions(path: &Path, mode: Option<u32>, executable: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let permissions = mode.map_or(0o644, |mode| mode & 0o777);
        let permissions = if executable && permissions & 0o111 == 0 {
            0o755
        } else {
            permissions
        };
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(permissions));
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode, executable);
    }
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
        let mut last_error = None;
        for (index, candidate) in check_candidates(&url).into_iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(Error::Canceled);
            }
            let builder = self
                .http
                .get(candidate.clone())
                .header("Accept", "application/vnd.github+json")
                // 直连优先但要快速失败，避免国内网络长时间空等。
                .timeout(if index == 0 {
                    CHECK_TIMEOUT
                } else {
                    CHECK_TIMEOUT + Duration::from_secs(5)
                });
            let value: serde_json::Value = match self.http.json(builder, "更新检查", cancel).await
            {
                Ok(value) => value,
                Err(Error::HttpStatus { status: 404, .. }) => return Ok(None),
                Err(Error::Canceled) => return Err(Error::Canceled),
                Err(error) => {
                    tracing::debug!(%error, source = %candidate, "update check source failed");
                    last_error = Some(error);
                    continue;
                }
            };
            // 普通响应但格式不符（例如加速节点返回了错误页 JSON）时换下一个来源。
            match select_release(value, channel, &current) {
                Ok(release) => return Ok(release),
                Err(error) => {
                    tracing::debug!(%error, source = %candidate, "update payload rejected");
                    last_error = Some(error);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| Error::Config("所有更新检查地址均不可用".into())))
    }

    /// 逐块写入同目录临时文件，完整成功后才替换目标。取消或失败由 TempPath 自动清理。
    /// 直连与加速节点互为兜底：任一来源失败后换下一个来源重新下载。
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
        let url = Url::parse(asset.browser_download_url.trim())
            .map_err(|_| Error::Config("下载地址无效".into()))?;
        if !matches!(url.scheme(), "https" | "http") {
            return Err(Error::Config("下载地址必须是 HTTP(S)".into()));
        }
        let candidates = download_candidates(&url, accelerate);
        let mut last_error = None;
        for (index, source) in candidates.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(Error::Canceled);
            }
            if index > 0 {
                tracing::warn!(source = %source, "update download retrying with fallback source");
            }
            match self
                .download_once(asset, directory, source.clone(), progress, cancel)
                .await
            {
                Ok(result) => return Ok(result),
                Err(Error::Canceled) => return Err(Error::Canceled),
                Err(error) => {
                    tracing::debug!(%error, source = %source, "update download source failed");
                    last_error = Some(error);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| Error::Config("没有可用的更新包下载地址".into())))
    }

    async fn download_once(
        &self,
        asset: &ReleaseAsset,
        directory: &Path,
        url: Url,
        progress: Option<&tokio::sync::watch::Sender<DownloadProgress>>,
        cancel: &CancellationToken,
    ) -> Result<DownloadResult> {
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
/// 把 GitHub 响应解析成候选发布，并按渠道挑选最新且高于本地的版本。
fn select_release(
    value: serde_json::Value,
    channel: UpdateChannel,
    current: &ReleaseVersion,
) -> Result<Option<ReleaseInfo>> {
    let releases: Vec<ReleaseInfo> = if channel == UpdateChannel::Beta {
        serde_json::from_value(value).map_err(|_| Error::payload("更新检查", "发布列表格式无效"))?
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
            if &version <= current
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
    fn acceleration_only_rewrites_github_hosts_and_keeps_a_direct_fallback() {
        let api =
            Url::parse("https://api.github.com/repos/log2c/myStocks/releases/latest").unwrap();
        let checks = check_candidates(&api);
        assert_eq!(checks[0], api);
        assert_eq!(checks.len(), 1 + ACCELERATION_PREFIXES.len());
        for (candidate, prefix) in checks[1..].iter().zip(ACCELERATION_PREFIXES) {
            assert_eq!(candidate.as_str(), format!("{prefix}{}", api.as_str()));
        }

        let local = Url::parse("http://127.0.0.1:8080/releases/latest").unwrap();
        assert_eq!(check_candidates(&local), vec![local.clone()]);
        assert_eq!(download_candidates(&local, true), vec![local.clone()]);

        let asset =
            Url::parse("https://github.com/log2c/myStocks/releases/download/v1.0.0/x.zip").unwrap();
        let direct_first = download_candidates(&asset, false);
        assert_eq!(direct_first[0], asset);
        assert_eq!(direct_first.len(), 1 + ACCELERATION_PREFIXES.len());
        let accelerated_first = download_candidates(&asset, true);
        assert_eq!(accelerated_first.last(), Some(&asset));
        assert_eq!(accelerated_first.len(), direct_first.len());
        for (index, candidate) in accelerated_first.iter().enumerate() {
            assert!(!accelerated_first[..index].contains(candidate));
        }
    }

    #[test]
    fn releases_with_null_fields_still_parse_and_select() {
        // 历史发布可能把 body/assets 等字段给成 null；整份列表不能因此失效。
        let value = serde_json::json!([
            {
                "tag_name": "v0.0.5",
                "html_url": null,
                "body": null,
                "assets": null,
                "prerelease": null,
                "draft": null
            },
            {
                "tag_name": "v1.0.0-beta.5",
                "html_url": "https://github.com/log2c/myStocks/releases/tag/v1.0.0-beta.5",
                "body": "notes",
                "assets": [
                    {"name": "a.zip", "browser_download_url": "https://x/a.zip", "size": null}
                ],
                "prerelease": true
            }
        ]);
        let list: Vec<ReleaseInfo> = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(list[0].tag_name, "v0.0.5");
        assert_eq!(list[0].body, "");
        assert!(list[0].assets.is_empty());
        assert!(!list[0].prerelease);
        assert_eq!(list[1].assets[0].size, 0);
        let current = ReleaseVersion::parse("1.0.0-beta.4").unwrap();
        let selected = select_release(value.clone(), UpdateChannel::Beta, &current)
            .unwrap()
            .expect("beta channel accepts the newer prerelease");
        assert_eq!(selected.tag_name, "v1.0.0-beta.5");
        // 稳定通道只接收单个发布对象；带 null 字段的老发布也不能解析失败。
        assert!(
            select_release(value[0].clone(), UpdateChannel::Stable, &current)
                .unwrap()
                .is_none()
        );
    }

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
                "MyStocks-windows-release-v0.0.7.exe",
                "MyStocks-windows-release-v0.0.7.msi",
                "MyStocks-macos-release-arm64.zip",
                "MyStocks-macos-release-x86_64.zip",
                "MyStocks-macos-arm64.dmg",
                "MyStocks-macos-x86_64.dmg",
                "MyStocks-macos-arm64.pkg",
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
                .asset_for(DesktopPlatform::Windows, Architecture::X86_64)
                .unwrap()
                .name,
            "MyStocks-windows-release-v0.0.7.zip"
        );
        assert_eq!(
            release
                .asset_for(DesktopPlatform::MacOs, Architecture::Arm64)
                .unwrap()
                .name,
            "MyStocks-macos-release-arm64.zip"
        );
        assert_eq!(
            release
                .asset_for(DesktopPlatform::MacOs, Architecture::X86_64)
                .unwrap()
                .name,
            "MyStocks-macos-release-x86_64.zip"
        );
        assert!(
            release
                .asset_for(DesktopPlatform::Linux, Architecture::Arm64)
                .is_none()
        );
        assert!(validate_asset_name("../../evil").is_err());
        assert!(validate_asset_name("C:\\evil.zip").is_err());
    }

    #[test]
    fn stages_valid_windows_bundle_and_preserves_failure_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let archive_path = root.path().join("valid.zip");
        let file = File::create(&archive_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("MyStocks/MyStocks.exe", options).unwrap();
        std::io::Write::write_all(&mut writer, b"binary").unwrap();
        writer.start_file("MyStocks/LICENSE", options).unwrap();
        std::io::Write::write_all(&mut writer, b"license").unwrap();
        writer.finish().unwrap();

        let mut progress_updates = Vec::new();
        let staged = stage_update_archive_for_with_progress(
            &archive_path,
            root.path(),
            DesktopPlatform::Windows,
            |completed, total| progress_updates.push((completed, total)),
        )
        .unwrap();
        assert_eq!(progress_updates.first(), Some(&(0, 13)));
        assert_eq!(progress_updates.last(), Some(&(13, 13)));
        assert!(
            progress_updates
                .windows(2)
                .all(|pair| pair[0].0 <= pair[1].0)
        );
        assert!(
            progress_updates
                .iter()
                .all(|(completed, total)| total == &13 && completed <= total)
        );
        assert_eq!(
            std::fs::read(staged.bundle_path().join("MyStocks.exe")).unwrap(),
            b"binary"
        );
        assert!(staged.staging_dir.starts_with(root.path()));
        std::fs::remove_dir_all(staged.staging_dir).unwrap();

        let traversal = root.path().join("traversal.zip");
        let file = File::create(&traversal).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer.start_file("MyStocks/../outside", options).unwrap();
        std::io::Write::write_all(&mut writer, b"nope").unwrap();
        writer.finish().unwrap();
        assert!(
            stage_update_archive_for(&traversal, root.path(), DesktopPlatform::Windows).is_err()
        );
        assert!(
            !std::fs::read_dir(root.path())
                .unwrap()
                .filter_map(|entry| entry.ok())
                .any(|entry| entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".mystocks-update-"))
        );
    }

    #[test]
    fn rejects_invalid_bundle_structure_and_symlink_entries() {
        let root = tempfile::tempdir().unwrap();
        let archive_path = root.path().join("invalid.zip");
        let file = File::create(&archive_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer
            .start_file("MyStocks/not-the-executable", options)
            .unwrap();
        std::io::Write::write_all(&mut writer, b"nope").unwrap();
        writer.finish().unwrap();
        assert!(
            stage_update_archive_for(&archive_path, root.path(), DesktopPlatform::Windows).is_err()
        );

        let archive_path = root.path().join("symlink.zip");
        let file = File::create(&archive_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer
            .add_symlink("MyStocks/MyStocks.exe", "target", options)
            .unwrap();
        writer.finish().unwrap();
        assert!(
            stage_update_archive_for(&archive_path, root.path(), DesktopPlatform::Windows).is_err()
        );
    }

    #[test]
    fn stages_valid_macos_bundle_and_requires_metadata() {
        let root = tempfile::tempdir().unwrap();
        let archive_path = root.path().join("macos.zip");
        let file = File::create(&archive_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (name, content) in [
            ("MyStocks.app/Contents/Info.plist", b"plist".as_slice()),
            ("MyStocks.app/Contents/MacOS/MyStocks", b"binary".as_slice()),
        ] {
            writer.start_file(name, options).unwrap();
            std::io::Write::write_all(&mut writer, content).unwrap();
        }
        writer.finish().unwrap();
        let staged =
            stage_update_archive_for(&archive_path, root.path(), DesktopPlatform::MacOs).unwrap();
        assert_eq!(
            std::fs::read(staged.bundle_path().join("Contents/MacOS/MyStocks")).unwrap(),
            b"binary"
        );
        std::fs::remove_dir_all(staged.staging_dir).unwrap();

        let missing = root.path().join("missing-plist.zip");
        let file = File::create(&missing).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("MyStocks.app/Contents/MacOS/MyStocks", options)
            .unwrap();
        std::io::Write::write_all(&mut writer, b"binary").unwrap();
        writer.finish().unwrap();
        assert!(stage_update_archive_for(&missing, root.path(), DesktopPlatform::MacOs).is_err());
    }
}
