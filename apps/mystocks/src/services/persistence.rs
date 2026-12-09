use super::*;
use mystocks_infrastructure::logging::LogLevel;

impl Services {
    pub(super) async fn load_state(&self) -> ServiceResult<LoadedState> {
        self.ensure_running()?;
        let _gate = self.inner.files_gate.lock().await;
        let config_store = self.inner.config_store.clone();
        let data_store = self.inner.data_store.clone();
        let logs = self.inner.paths.log_dir.clone();
        let previous_logger = lock(&self.inner.logger).clone();
        let (loaded, logger) = Self::blocking(move || {
            let configuration = config_store.load().map_err(mapping::infrastructure_error)?;
            let indexes = config_store
                .load_watch_indexes()
                .map_err(mapping::infrastructure_error)?;
            let data = data_store
                .bootstrap()
                .map_err(mapping::infrastructure_error)?;
            let mut watchlist = data.watchlist;
            let mut config = configuration.config;
            // The Qt app always showed the SDK's built-in node pool even when
            // the saved pool was empty/@Invalid(). Materialize those nodes so
            // the Rust settings page exposes the same migration result.
            if config.tdx.main_server_pool.is_empty() {
                config.tdx.main_server_pool = tdx::default_main_servers()
                    .iter()
                    .map(tdx::Server::address)
                    .collect();
            }
            if config.tdx.ex_server_pool.is_empty() {
                config.tdx.ex_server_pool = tdx::default_extended_servers()
                    .iter()
                    .map(tdx::Server::address)
                    .collect();
            }
            if !data.group_all_position_present {
                watchlist.group_all_position =
                    (config.watch.group_all_position.max(0) as usize).min(watchlist.groups.len());
            }
            config.watch.group_all_position = watchlist.group_all_position as i32;
            let mut notices = configuration.warnings;
            notices.extend(data.warnings);
            if configuration.missing {
                notices.push("首次启动，使用默认设置".into());
            }
            if !configuration.migrations.is_empty() {
                notices.push(format!(
                    "已兼容读取 {} 项旧版配置，保存时迁移",
                    configuration.migrations.len()
                ));
            }
            if data.migrated_legacy_codes {
                notices.push(format!(
                    "已识别 {} 项旧证券代码，原文件保持至显式保存",
                    data.migrations.len()
                ));
            }
            if indexes.migrated {
                notices.push("已规范化指数代码".into());
            }
            let unsupported = watchlist
                .stocks
                .iter()
                .filter(|item| !item.security.is_supported())
                .count();
            if unsupported > 0 {
                notices.push(format!(
                    "保留 {unsupported} 项旧来源证券；需要有效映射后才能查询"
                ));
            }
            let logger = match previous_logger {
                Some(logger) => {
                    logger.set_config(&config.log);
                    logger
                }
                None => {
                    let logger = FileLogger::new(logs, &config.log)
                        .map_err(mapping::infrastructure_error)?;
                    #[cfg(not(test))]
                    if let Err(error) = logger.install_global() {
                        logger
                            .log(LogLevel::Warn, &error.to_string())
                            .map_err(mapping::infrastructure_error)?;
                    }
                    logger
                }
            };
            logger
                .log(
                    LogLevel::Info,
                    &format!(
                        "myStocks {} load: {} stocks, {} groups, {} indexes",
                        env!("CARGO_PKG_VERSION"),
                        watchlist.stocks.len(),
                        watchlist.groups.len(),
                        indexes.items.len()
                    ),
                )
                .map_err(mapping::infrastructure_error)?;
            Ok((
                LoadedState {
                    config,
                    watchlist,
                    indexes: indexes.items,
                    notices,
                },
                logger,
            ))
        })
        .await?;
        *lock(&self.inner.logger) = Some(logger);
        self.ensure_running()?;
        Ok(loaded)
    }

    pub(super) async fn configure_state(&self, config: &Config) -> ServiceResult<()> {
        self.ensure_running()?;
        let _gate = self.inner.configure_gate.lock().await;
        let config = config.clone().normalized();
        let previous = self.config();
        let replace_network =
            read(&self.inner.network).is_none() || previous.network != config.network;
        let restart_requests = replace_network
            || previous.tdx != config.tdx
            || previous.refresh.poll_ms != config.refresh.poll_ms;
        let needs_mapping = restart_requests;
        let candidate = config.clone();
        let logger = lock(&self.inner.logger).clone();
        let (tdx_config, network) = Self::blocking(move || {
            let mapped = if needs_mapping {
                Some(mapping::tdx_config(&candidate)?)
            } else {
                None
            };
            let network = if replace_network {
                Some(NetworkServices::new(
                    HttpClient::from_config(&candidate).map_err(mapping::infrastructure_error)?,
                ))
            } else {
                None
            };
            if let Some(logger) = logger {
                logger.set_config(&candidate.log);
            }
            Ok((mapped, network))
        })
        .await?;
        self.ensure_running()?;
        if let Some(mapped) = tdx_config {
            self.inner
                .tdx
                .reconfigure(mapped)
                .await
                .map_err(mapping::tdx_error)?;
        }
        if restart_requests {
            let replacement = self.inner.shutdown.child_token();
            write(&self.inner.network_cancel).cancel();
            *write(&self.inner.network_cancel) = replacement;
            self.inner.generation.fetch_add(1, Ordering::AcqRel);
            let mut state = lock(&self.inner.quotes);
            state.push = None;
            state.push_signature.clear();
            state.push_retry_at = None;
            state.full_signature.clear();
            state.last_full = None;
            state.breadth = None;
            state.precision.clear();
            drop(state);
            lock(&self.inner.chart_cache).clear();
            *lock(&self.inner.market) = market::MarketState::default();
            self.inner.market_changed.notify_waiters();
        }
        if previous.watch != config.watch {
            lock(&self.inner.market).invalidate_rankings();
        }
        if previous.sync.gist_id != config.sync.gist_id
            || previous.sync.gist_token != config.sync.gist_token
        {
            *lock(&self.inner.remote) = None;
        }
        if let Some(network) = network {
            tracing::info!(route = ?network.http.route(), "HTTP configuration committed");
            *write(&self.inner.network) = Some(network);
        }
        *write(&self.inner.config) = config;
        Ok(())
    }

    pub(super) async fn persist_config(
        &self,
        config: &Config,
        indexes: &[WatchItem],
    ) -> ServiceResult<()> {
        self.ensure_running()?;
        let _gate = self.inner.files_gate.lock().await;
        let config = config.clone().normalized();
        let indexes = indexes.to_vec();
        let store = self.inner.config_store.clone();
        Self::blocking(move || {
            // Validate both network adapters before touching the persistent document.
            mapping::tdx_config(&config)?;
            HttpClient::from_config(&config).map_err(mapping::infrastructure_error)?;
            for item in &indexes {
                if !item.security.is_supported() || !item.security.is_predefined_index() {
                    return Err(ServiceError::new(format!(
                        "不是可用的预置指数：{}",
                        item.security
                    )));
                }
            }
            store
                .save_with_indexes(&config, &indexes)
                .map_err(mapping::infrastructure_error)?;
            Ok(())
        })
        .await
    }

    pub(super) async fn persist_watchlist(&self, watchlist: &Watchlist) -> ServiceResult<()> {
        self.ensure_running()?;
        let _gate = self.inner.files_gate.lock().await;
        let mut watchlist = watchlist.clone();
        let store = self.inner.data_store.clone();
        Self::blocking(move || {
            watchlist.normalize();
            store
                .save(&watchlist)
                .map_err(mapping::infrastructure_error)?;
            Ok(())
        })
        .await
    }

    pub(super) async fn local_watchlist_text(&self) -> ServiceResult<String> {
        self.ensure_running()?;
        let store = self.inner.data_store.clone();
        Self::blocking(move || store.load_text().map_err(mapping::infrastructure_error)).await
    }

    pub(super) async fn replace_local_watchlist(&self, content: &str) -> ServiceResult<()> {
        self.ensure_running()?;
        let _gate = self.inner.files_gate.lock().await;
        let store = self.inner.data_store.clone();
        let config_store = self.inner.config_store.clone();
        let content = content.to_owned();
        let baseline = lock(&self.inner.remote)
            .clone()
            .filter(|remote| remote.content == content);
        Self::blocking(move || {
            store
                .save_text(&content)
                .map_err(mapping::infrastructure_error)?;
            if let Some(remote) = baseline {
                config_store
                    .save_sync_state(
                        &chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
                        &remote.updated_at,
                    )
                    .map_err(mapping::infrastructure_error)?;
            }
            Ok(())
        })
        .await
    }
}
