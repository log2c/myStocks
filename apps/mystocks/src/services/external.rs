use super::*;
use mystocks_infrastructure::{
    diagnostics::{self, LogHealth},
    gist::GistCredentials,
    updater::{self, ReleaseAsset, UpdateChannel},
};
use tokio::sync::watch;

impl Services {
    pub(super) async fn fetch_remote(&self) -> ServiceResult<RemoteData> {
        self.ensure_running()?;
        let generation = self.generation();
        let sync = self.config().sync;
        let credentials =
            GistCredentials::from_config(&sync).map_err(mapping::infrastructure_error)?;
        let remote = self
            .network()?
            .gist
            .fetch(&credentials, &self.request_cancel())
            .await
            .map_err(mapping::infrastructure_error)?;
        self.ensure_generation(generation)?;
        let current_sync = self.config().sync;
        if current_sync.gist_id != sync.gist_id || current_sync.gist_token != sync.gist_token {
            return Err(ServiceError::retryable("Gist 设置已改变，请重新获取"));
        }
        let result = RemoteData {
            content: remote.content.clone(),
            updated_at: remote.updated_at.clone(),
        };
        *lock(&self.inner.remote) = Some(remote);
        Ok(result)
    }

    pub(super) async fn upload_remote(&self, content: &str) -> ServiceResult<RemoteData> {
        self.ensure_running()?;
        let generation = self.generation();
        let config = self.config();
        let credentials =
            GistCredentials::from_config(&config.sync).map_err(mapping::infrastructure_error)?;
        let content = content.to_owned();
        let content = Self::blocking(move || {
            DataStore::canonicalize_text(&content).map_err(mapping::infrastructure_error)
        })
        .await?;
        let baseline = lock(&self.inner.remote).clone();
        let expected = baseline
            .as_ref()
            .map(|value| value.updated_at.as_str())
            .filter(|value| !value.is_empty())
            .or_else(|| {
                (!config.sync.gist_remote_updated_at.is_empty())
                    .then_some(config.sync.gist_remote_updated_at.as_str())
            });
        let etag = baseline.as_ref().and_then(|value| value.etag.as_deref());
        let uploaded = self
            .network()?
            .gist
            .upload_if_unchanged(
                &credentials,
                &content,
                expected,
                etag,
                &self.request_cancel(),
            )
            .await
            .map_err(mapping::infrastructure_error)?;
        self.ensure_generation(generation)?;
        let current_sync = self.config().sync;
        if current_sync.gist_id != config.sync.gist_id
            || current_sync.gist_token != config.sync.gist_token
        {
            return Err(ServiceError::retryable(
                "Gist 设置已改变，本次结果未应用至新账户",
            ));
        }
        let remote = GistSnapshot {
            content: content.clone(),
            updated_at: uploaded.updated_at.clone(),
            etag: uploaded.etag,
            html_url: uploaded.html_url,
        };
        *lock(&self.inner.remote) = Some(remote);
        Ok(RemoteData {
            content,
            updated_at: uploaded.updated_at,
        })
    }

    pub(super) async fn find_update(&self, beta: bool) -> ServiceResult<Option<UpdateRelease>> {
        self.ensure_running()?;
        let generation = self.generation();
        let release = self
            .network()?
            .updater
            .check(
                env!("CARGO_PKG_VERSION"),
                if beta {
                    UpdateChannel::Beta
                } else {
                    UpdateChannel::Stable
                },
                &self.request_cancel(),
            )
            .await
            .map_err(mapping::infrastructure_error)?;
        self.ensure_generation(generation)?;
        let Some(release) = release else {
            return Ok(None);
        };
        let asset = release.platform_asset().cloned().ok_or_else(|| {
            ServiceError::new(format!(
                "版本 {} 尚未发布适用于当前系统和架构的更新包",
                release.tag_name
            ))
        })?;
        let result = UpdateRelease {
            version: release.tag_name.clone(),
            notes: release.body,
            download_url: asset.browser_download_url.clone(),
            filename: asset.name.clone(),
        };
        let mut releases = lock(&self.inner.releases);
        if releases.len() >= 8 {
            releases.clear();
        }
        releases.insert(release.tag_name, asset);
        Ok(Some(result))
    }

    pub(super) async fn fetch_update(
        &self,
        release: &UpdateRelease,
        accelerated: bool,
        progress: mpsc::Sender<DownloadProgress>,
        cancel: CancellationToken,
    ) -> ServiceResult<PathBuf> {
        self.ensure_running()?;
        if cancel.is_cancelled() {
            return Err(ServiceError::new("更新下载已取消"));
        }
        let generation = self.generation();
        let asset = lock(&self.inner.releases)
            .get(&release.version)
            .filter(|asset| {
                asset.name == release.filename && asset.browser_download_url == release.download_url
            })
            .cloned()
            .unwrap_or_else(|| ReleaseAsset {
                name: release.filename.clone(),
                browser_download_url: release.download_url.clone(),
                size: 0,
            });
        let updater = self.network()?.updater;
        let directory = self.inner.paths.downloads_dir.clone();
        let request_cancel = self.request_cancel();
        let operation_cancel = cancel.child_token();
        let (updates, mut receiver) = watch::channel(updater::DownloadProgress::default());
        let download = updater.download(
            &asset,
            &directory,
            accelerated,
            Some(&updates),
            &operation_cancel,
        );
        tokio::pin!(download);
        let result = loop {
            tokio::select! { biased;
                _ = cancel.cancelled() => { operation_cancel.cancel(); break download.await; },
                _ = request_cancel.cancelled() => { operation_cancel.cancel(); break download.await; },
                result = &mut download => break result,
                changed = receiver.changed() => {
                    if changed.is_ok() {
                        let update = *receiver.borrow_and_update();
                        let _ = progress.try_send(DownloadProgress { downloaded: update.bytes_received, total: update.bytes_total });
                    }
                }
            }
        }.map_err(mapping::infrastructure_error)?;
        self.ensure_generation(generation)?;
        let update = *receiver.borrow();
        let _ = progress.try_send(DownloadProgress {
            downloaded: result.bytes_received,
            total: update.bytes_total.or(Some(result.bytes_received)),
        });
        Ok(result.path)
    }

    pub(super) async fn install_downloaded_update(
        &self,
        archive: PathBuf,
        progress: tokio::sync::mpsc::UnboundedSender<UpdateInstallProgress>,
    ) -> ServiceResult<()> {
        self.ensure_running()?;
        let _ = progress.send(UpdateInstallProgress {
            stage: UpdateInstallStage::Preparing,
            ..Default::default()
        });
        let executable = std::env::current_exe()
            .map_err(|error| ServiceError::new(format!("无法定位当前应用：{error}")))?;
        let target = mystocks_platform::system::current_application_bundle(&executable)
            .map_err(|error| ServiceError::new(error.to_string()))?;
        let parent = target
            .parent()
            .ok_or_else(|| ServiceError::new("当前应用目录无效"))?
            .to_path_buf();
        let _ = progress.send(UpdateInstallProgress {
            stage: UpdateInstallStage::Extracting,
            ..Default::default()
        });
        let stage_progress = progress.clone();
        let staged = Self::blocking(move || {
            updater::stage_update_archive_with_progress(
                &archive,
                &parent,
                move |completed, total| {
                    let _ = stage_progress.send(UpdateInstallProgress {
                        stage: UpdateInstallStage::Extracting,
                        completed_bytes: completed,
                        total_bytes: Some(total),
                    });
                },
            )
            .map_err(mapping::infrastructure_error)
        })
        .await?;
        let _ = progress.send(UpdateInstallProgress {
            stage: UpdateInstallStage::PreparingRestart,
            ..Default::default()
        });
        let launch_args: Vec<_> = std::env::args_os().skip(1).collect();
        let staging_dir = staged.staging_dir.clone();
        let request = match mystocks_platform::system::prepare_update_restart(
            &executable,
            staged.bundle_path(),
            &target,
            &launch_args,
        ) {
            Ok(request) => request,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(ServiceError::new(error.to_string()));
            }
        };
        let _ = progress.send(UpdateInstallProgress {
            stage: UpdateInstallStage::StartingHelper,
            ..Default::default()
        });
        match mystocks_platform::system::spawn_update_restart(&request) {
            Ok(_) => Ok(()),
            Err(error) => {
                let _ = std::fs::remove_file(&request.helper_path);
                let _ = std::fs::remove_dir_all(&staging_dir);
                Err(ServiceError::new(error.to_string()))
            }
        }
    }

    pub(super) async fn export_local_diagnostics(&self) -> ServiceResult<PathBuf> {
        self.ensure_running()?;
        let logger = lock(&self.inner.logger)
            .clone()
            .ok_or_else(|| ServiceError::new("启动日志尚未初始化"))?;
        // A failed flush is itself useful diagnostic health; still export the
        // emergency records and manifest instead of withholding the bundle.
        let flush_failed = match logger.flush_async().await {
            Ok(()) => false,
            Err(error) => {
                self.log_error("diagnostics_flush_failed", &error.to_string());
                true
            }
        };
        self.ensure_running()?;
        let health = LogHealth {
            logs_dropped: logger.dropped_records(),
            write_error: flush_failed || logger.write_failed(),
        };
        let directory = self.inner.paths.log_dir.clone();
        let session = self.inner.session.clone();
        Self::blocking(move || {
            let destination = directory.join("diagnostics");
            std::fs::create_dir_all(&destination)
                .map_err(|error| ServiceError::new(format!("无法创建设备诊断导出目录：{error}")))?;
            diagnostics::export_diagnostics(&directory, &destination, &session, health)
                .map_err(mapping::infrastructure_error)
        })
        .await
    }

    pub(super) async fn open_system_path(&self, value: &str) -> ServiceResult<()> {
        self.ensure_running()?;
        let value = value.to_owned();
        Self::blocking(move || {
            if value
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
                || value
                    .get(..8)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
                || value
                    .get(..7)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("mailto:"))
            {
                mystocks_platform::system::open_url_background(&value)
                    .map_err(|error| ServiceError::new(error.to_string()))
            } else {
                mystocks_platform::system::open_path_background(&value)
                    .map_err(|error| ServiceError::new(error.to_string()))
            }
        })
        .await
    }

    pub(super) async fn open_system_directory(&self, name: &str) -> ServiceResult<()> {
        self.ensure_running()?;
        let path = match name.trim().to_ascii_lowercase().as_str() {
            "data" | "watchlist" => self.inner.paths.data_file.parent().map(Path::to_path_buf),
            "config" | "settings" => self
                .inner
                .paths
                .settings_file
                .parent()
                .map(Path::to_path_buf),
            "log" | "logs" => Some(self.inner.paths.log_dir.clone()),
            "cache" => Some(self.inner.paths.cache_dir.clone()),
            "download" | "downloads" => Some(self.inner.paths.downloads_dir.clone()),
            _ => return Err(ServiceError::new(format!("未知应用目录：{name}"))),
        }
        .ok_or_else(|| ServiceError::new("应用目录路径为空"))?;
        Self::blocking(move || {
            mystocks_platform::system::open_directory_background(path)
                .map_err(|error| ServiceError::new(error.to_string()))
        })
        .await
    }
}
