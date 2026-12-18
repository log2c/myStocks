use mystocks_domain::*;

#[test]
fn terminal_preferences_default_and_migrate_legacy_disguise_with_new_choice_precedence() {
    let fresh = Config::default().normalized();
    assert_eq!(
        fresh.appearance.terminal_disguise_choice.as_deref(),
        Some("blank")
    );
    assert_eq!(fresh.appearance.terminal_page_shortcut_modifier, "alt");
    assert_eq!(fresh.appearance.terminal_theme, "auto");

    let legacy_off: Config = serde_json::from_value(serde_json::json!({
        "appearance": {
            "terminal_disguise_enabled": false,
            "terminal_disguise_mode": "processes"
        }
    }))
    .unwrap();
    let legacy_off = legacy_off.normalized();
    assert_eq!(
        legacy_off.appearance.terminal_disguise_choice.as_deref(),
        Some("off")
    );
    assert_eq!(
        legacy_off.appearance.effective_terminal_disguise_choice(),
        "off"
    );

    let legacy_mode: Config = serde_json::from_value(serde_json::json!({
        "appearance": {
            "terminal_disguise_enabled": true,
            "terminal_disguise_mode": "simple"
        }
    }))
    .unwrap();
    assert_eq!(
        legacy_mode
            .normalized()
            .appearance
            .effective_terminal_disguise_choice(),
        "simple"
    );

    let new_wins: Config = serde_json::from_value(serde_json::json!({
        "appearance": {
            "terminal_disguise_choice": "blank",
            "terminal_disguise_enabled": false,
            "terminal_disguise_mode": "processes"
        }
    }))
    .unwrap();
    assert_eq!(
        new_wins
            .normalized()
            .appearance
            .effective_terminal_disguise_choice(),
        "blank"
    );
}

#[test]
fn terminal_preferences_normalize_and_roundtrip_all_choices() {
    for modifier in ["alt", "ctrl_alt", "function_keys"] {
        for theme in ["auto", "light", "dark", "custom"] {
            for disguise in ["off", "blank", "processes", "simple"] {
                let config: Config = serde_json::from_value(serde_json::json!({
                    "appearance": {
                        "terminal_disguise_choice": disguise,
                        "terminal_disguise_enabled": false,
                        "terminal_disguise_mode": "processes",
                        "terminal_page_shortcut_modifier": modifier,
                        "terminal_theme": theme
                    }
                }))
                .unwrap();
                let config = config.normalized();
                assert_eq!(
                    config.appearance.effective_terminal_disguise_choice(),
                    disguise
                );
                assert_eq!(config.appearance.terminal_page_shortcut_modifier, modifier);
                assert_eq!(config.appearance.terminal_theme, theme);
                let reloaded: Config =
                    serde_json::from_value(serde_json::to_value(config.for_persistence()).unwrap())
                        .unwrap();
                assert_eq!(reloaded.normalized(), config);
            }
        }
    }
    let mut invalid = Config::default();
    invalid.appearance.terminal_page_shortcut_modifier = "invalid".into();
    invalid.appearance.terminal_theme = "invalid".into();
    invalid.appearance.terminal_disguise_choice = Some("invalid".into());
    invalid.normalize();
    assert_eq!(invalid.appearance.terminal_page_shortcut_modifier, "alt");
    assert_eq!(invalid.appearance.terminal_theme, "auto");
    assert_eq!(
        invalid.appearance.terminal_disguise_choice.as_deref(),
        Some("blank")
    );
    invalid.appearance.terminal_page_shortcut_modifier = " CTRL_ALT ".into();
    invalid.appearance.terminal_theme = " LIGHT ".into();
    invalid.appearance.terminal_disguise_choice = Some(" SIMPLE ".into());
    invalid.normalize();
    assert_eq!(
        invalid.appearance.terminal_page_shortcut_modifier,
        "ctrl_alt"
    );
    assert_eq!(invalid.appearance.terminal_theme, "light");
    assert_eq!(
        invalid.appearance.terminal_disguise_choice.as_deref(),
        Some("simple")
    );
}

#[test]
fn defaults_and_persisted_column_ids_match_old_app() {
    let cfg = Config::default();
    assert_eq!(cfg.refresh.poll_ms, 1000);
    assert_eq!(cfg.refresh.quote_snapshot_secs, 3);
    assert_eq!(cfg.refresh.daily_kline_refresh_secs, 2);
    assert_eq!(cfg.chart.daily_kline_days, 60);
    assert_eq!(cfg.chart.daily_kline_ma_periods, vec![5, 10, 20, 30]);
    assert_eq!(cfg.chart.timeline_chart_hover_delay_ms, 500);
    assert_eq!(cfg.chart.timeline_chart_candle_style, "hollow");
    assert_eq!(cfg.chart.timeline_chart_adjustment, "forward");
    assert!(cfg.tdx.main_auto_select && cfg.tdx.ex_auto_select);
    assert!(cfg.tdx.main_server_pool.is_empty() && cfg.tdx.ex_server_pool.is_empty());
    assert_eq!(cfg.tdx.quote_source, "tdx");
    assert!(cfg.interaction.global_right_click_close);
    assert_eq!(QuoteColumn::BreakevenGain.id(), 8);
    assert_eq!(QuoteColumn::RiseSpeed.id(), 9);
    assert_eq!(
        normalized_column_order(&[8, 8, -1, 22, 0]),
        vec![8, 0, 1, 2, 3, 4, 5, 6, 7, 9]
    );
    assert_eq!(
        normalized_column_order(&[0, 1, 2, 3, 4, 5, 6, 7, 8]).last(),
        Some(&9)
    );
    assert_eq!(
        cfg.appearance.visible_logical_columns(),
        vec![
            QuoteColumn::Name,
            QuoteColumn::Price,
            QuoteColumn::Pct,
            QuoteColumn::RiseSpeed
        ]
    );
    assert_eq!(cfg.appearance.terminal_visible_columns, vec![1, 2, 3]);
    assert!(cfg.appearance.terminal_show_header);
    assert!(cfg.appearance.terminal_show_borders);
    assert!(!cfg.appearance.terminal_show_grid);
    assert!(!cfg.appearance.terminal_bold);
    assert!(cfg.appearance.terminal_color_enabled);
    assert_eq!(cfg.appearance.terminal_disguise_mode, "blank");
    assert_eq!(cfg.appearance.terminal_column_widths[&1], 16);
    assert_eq!(
        cfg.appearance.terminal_tone_columns,
        (0..10).collect::<Vec<_>>()
    );
    let legacy: Config = serde_json::from_value(serde_json::json!({"appearance": {}})).unwrap();
    assert_eq!(legacy.appearance.terminal_visible_columns, vec![1, 2, 3]);
    assert!(legacy.appearance.terminal_show_header);
    assert!(legacy.appearance.terminal_show_borders);
    assert!(!legacy.appearance.terminal_show_grid);
    assert!(!legacy.appearance.terminal_bold);
    assert!(legacy.appearance.terminal_color_enabled);
    assert_eq!(legacy.appearance.terminal_disguise_mode, "blank");
    assert_eq!(
        legacy.appearance.terminal_tone_columns,
        (0..10).collect::<Vec<_>>()
    );
    assert_eq!(cfg.appearance.window_rect, Rect::new(120, 120, 760, 280));
    assert_eq!(cfg.appearance.grid_color, Color::rgba(255, 255, 255, 80));
}

#[test]
fn chart_geometry_defaults_for_legacy_configs_and_normalizes_invalid_sizes() {
    let default = Rect::new(120, 120, 810, 587);
    let legacy: Config = serde_json::from_value(serde_json::json!({"appearance": {}})).unwrap();
    assert_eq!(legacy.appearance.chart_window_rect, default);
    for (width, height) in [(0, 580), (860, -1)] {
        let mut config = Config::default();
        config.appearance.chart_window_rect = Rect::new(-900, -400, width, height);
        config.normalize();
        assert_eq!(config.appearance.chart_window_rect, default);
    }
    for (width, height) in [(100, 580), (400, 50), (539, 390), (540, 391)] {
        let mut config = Config::default();
        config.appearance.chart_window_rect = Rect::new(-900, -400, width, height);
        config.normalize();
        assert_eq!(
            config.appearance.chart_window_rect,
            Rect::new(-900, -400, 540, 391)
        );
    }
    let mut config = Config::default();
    config.appearance.chart_window_rect = Rect::new(-900, -400, 920, 640);
    config.normalize();
    assert_eq!(
        config.appearance.chart_window_rect,
        Rect::new(-900, -400, 920, 666)
    );
    let once = config.appearance.chart_window_rect;
    config.normalize();
    assert_eq!(config.appearance.chart_window_rect, once);
    assert_eq!(normalize_chart_window_size(810., 999.).0, 810.);
    assert!((normalize_chart_window_size(810., 999.).1 - 586.5).abs() < 0.001);
    for invalid in [0., -1., f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let default = normalize_chart_window_size(invalid, 391.);
        assert_eq!(default.0, 810.);
        assert!((default.1 - 586.5).abs() < 0.001);
        let invalid_height = normalize_chart_window_size(540., invalid);
        assert_eq!(invalid_height.0, 810.);
        assert!((invalid_height.1 - 586.5).abs() < 0.001);
    }
}

#[test]
fn network_interface_wins_and_preserves_proxy_details() {
    let mut network = NetworkConfig {
        network_interface: " en0 ".into(),
        proxy_type: "SOCKS".into(),
        proxy_host: "proxy.example".into(),
        proxy_port: 1080,
        proxy_user: "u".into(),
        proxy_password: "p".into(),
        ..NetworkConfig::default()
    };
    network.normalize();
    assert_eq!(network.network_interface, "en0");
    assert_eq!(network.proxy_type, "none");
    assert_eq!(network.proxy_host, "proxy.example");
    assert_eq!(network.proxy_port, 1080);
    assert_eq!(network.proxy_password, "p");
    assert!(!network.proxy_active());
    network.network_interface.clear();
    network.proxy_type = "socks".into();
    network.normalize();
    assert_eq!(network.proxy_type, "socks5");
    assert!(network.proxy_active());
    network.proxy_port = 65536;
    network.normalize();
    assert_eq!(network.proxy_port, 0);
    network.proxy_type = "invalid".into();
    network.normalize();
    assert_eq!(network.proxy_type, "none");
}

#[test]
fn enabled_proxy_requires_a_host_and_valid_port() {
    for proxy_type in ["http", "socks5"] {
        let mut network = NetworkConfig {
            proxy_type: proxy_type.into(),
            proxy_user: "fixture-user".into(),
            proxy_password: "fixture-secret".into(),
            ..Default::default()
        };
        assert_eq!(
            network.validate(),
            Err(NetworkConfigError::MissingProxyHost)
        );
        network.proxy_host = "127.0.0.1".into();
        for port in [-1, 0, 65536] {
            network.proxy_port = port;
            network.normalize();
            let error = network.validate().unwrap_err();
            assert_eq!(error, NetworkConfigError::InvalidProxyPort);
            assert!(!error.to_string().contains("fixture-secret"));
        }
        for port in [1, 1080, 65535] {
            network.proxy_port = port;
            assert!(network.validate().is_ok());
            assert!(network.proxy_active());
        }
        network.proxy_port = 0;
        network.proxy_type = "none".into();
        assert!(network.validate().is_ok());
        network.proxy_type = proxy_type.into();
        network.network_interface = "selected-adapter".into();
        network.normalize();
        assert!(network.validate().is_ok());
    }
}

#[test]
fn user_agent_migration_and_session_selection_are_deterministic() {
    let mut cfg = NetworkConfig::default();
    assert_eq!(cfg.user_agent_mode, "random");
    let chosen = cfg.session_user_agent(7);
    assert!(builtin_user_agent_presets().contains(&chosen.as_str()));
    assert_eq!(chosen, cfg.session_user_agent(7));
    cfg.migrate_user_agent_mode(None, Some("legacy-agent/1.0"));
    assert_eq!(cfg.user_agent_mode, "custom");
    assert_eq!(cfg.session_user_agent(0).as_str(), "legacy-agent/1.0");
    assert_eq!(cfg.session_user_agent(999).as_str(), "legacy-agent/1.0");
    cfg.user_agent = "other-agent".into();
    assert_ne!(chosen.as_str(), "other-agent");
    cfg.migrate_user_agent_mode(Some("random"), Some("stored-custom"));
    assert_eq!(cfg.user_agent_mode, "random");
    assert_eq!(cfg.user_agent, "stored-custom");
    cfg.user_agent_mode = "custom".into();
    cfg.user_agent = " ".into();
    cfg.normalize();
    assert_eq!(cfg.user_agent, default_chrome100_user_agent());
}

#[test]
fn normalization_covers_config_ranges_and_empty_ma_choice() {
    let mut cfg = Config::default();
    cfg.refresh.poll_ms = 1;
    cfg.refresh.quote_snapshot_secs = 900;
    cfg.refresh.market_breadth_refresh_secs = 1;
    cfg.refresh.daily_kline_refresh_secs = 900;
    cfg.appearance.opacity = -4.0;
    cfg.appearance.transparent_background_opacity = 300;
    cfg.appearance.floating_window_font_size = 100;
    cfg.appearance.floating_window_padding_px = -1.0;
    cfg.appearance.column_order = vec![9, 9, -5, 11];
    cfg.appearance.column_max_widths.insert(0, -10);
    cfg.appearance.terminal_visible_columns = vec![3, 3, -1, 99];
    cfg.appearance.terminal_column_order = vec![3, 3, 99, 1];
    cfg.appearance.terminal_column_widths.insert(3, 90);
    cfg.appearance.terminal_column_widths.insert(77, 12);
    cfg.appearance.terminal_column_widths.insert(2, 2);
    cfg.appearance.terminal_tone_columns = vec![3, 3, -1, 99, 2];
    cfg.chart.daily_kline_days = 900;
    cfg.chart.timeline_chart_hover_delay_ms = 20000;
    cfg.chart.daily_kline_ma_periods = vec![250, 10, 10, 99, 60];
    cfg.chart.timeline_chart_candle_style = "diagonal".into();
    cfg.chart.timeline_chart_adjustment = "Backward".into();
    cfg.appearance.terminal_disguise_mode = "UNRECOGNIZED".into();
    cfg.tdx.quote_source = "eastmoney".into();
    cfg.watch.hot_rank_flip_secs = 0.1;
    cfg.watch.hot_sector_count = -4;
    cfg.interaction.hover_reading_delay_secs = 70.0;
    cfg.normalize();
    assert_eq!(cfg.refresh.poll_ms, 500);
    assert_eq!(cfg.refresh.quote_snapshot_secs, 300);
    assert_eq!(cfg.refresh.market_breadth_refresh_secs, 10);
    assert_eq!(cfg.refresh.daily_kline_refresh_secs, 300);
    assert_eq!(cfg.appearance.opacity, 0.2);
    assert_eq!(cfg.appearance.transparent_background_opacity, 100);
    assert_eq!(cfg.appearance.floating_window_font_size, 72);
    assert_eq!(cfg.appearance.floating_window_padding_px, 0.0);
    assert_eq!(
        cfg.appearance.column_order,
        vec![9, 0, 1, 2, 3, 4, 5, 6, 7, 8]
    );
    assert_eq!(cfg.appearance.column_max_widths[&0], 0);
    assert_eq!(cfg.appearance.terminal_visible_columns, vec![3]);
    assert_eq!(cfg.appearance.terminal_column_order[..3], [3, 1, 0]);
    assert_eq!(
        cfg.appearance.terminal_column_widths,
        [(1, 16), (3, 60)].into()
    );
    assert_eq!(cfg.appearance.terminal_tone_columns, vec![3, 2]);
    cfg.appearance.terminal_visible_columns.clear();
    cfg.normalize();
    assert_eq!(cfg.appearance.terminal_visible_columns, vec![1, 2, 3]);
    assert_eq!(cfg.chart.daily_kline_days, 800);
    assert_eq!(cfg.chart.timeline_chart_hover_delay_ms, 10000);
    assert_eq!(cfg.chart.daily_kline_ma_periods, vec![10, 60, 250]);
    assert_eq!(cfg.chart.timeline_chart_candle_style, "hollow");
    assert_eq!(cfg.chart.timeline_chart_adjustment, "backward");
    assert_eq!(cfg.appearance.terminal_disguise_mode, "blank");
    assert_eq!(cfg.tdx.quote_source, "tdx");
    assert_eq!(cfg.watch.hot_rank_flip_secs, 0.5);
    assert_eq!(cfg.watch.hot_sector_count, 1);
    assert_eq!(cfg.interaction.hover_reading_delay_secs, 60.0);
    cfg.appearance.terminal_tone_columns.clear();
    cfg.normalize();
    assert!(cfg.appearance.terminal_tone_columns.is_empty());
    cfg.chart.daily_kline_ma_periods.clear();
    cfg.chart.daily_kline_days = 0;
    cfg.chart.timeline_chart_hover_delay_ms = -1;
    cfg.normalize();
    assert!(cfg.chart.daily_kline_ma_periods.is_empty());
    assert_eq!(cfg.chart.daily_kline_days, 1);
    assert_eq!(cfg.chart.timeline_chart_hover_delay_ms, 0);
    let once = cfg.clone();
    cfg.normalize();
    assert_eq!(cfg, once);
}

#[test]
fn persistence_requires_explicit_token_opt_in_and_keeps_runtime_token() {
    let mut cfg = Config::default();
    cfg.tdx.token = "session-secret".into();
    assert!(cfg.for_persistence().tdx.token.is_empty());
    assert_eq!(cfg.tdx.token, "session-secret");
    cfg.tdx.remember_token = true;
    assert_eq!(cfg.for_persistence().tdx.token, "session-secret");
}

#[test]
fn nonfinite_config_values_fall_back_and_color_alpha_roundtrips() {
    let mut cfg = Config::default();
    cfg.appearance.opacity = f64::NAN;
    cfg.interaction.hover_reading_delay_secs = f64::INFINITY;
    cfg.watch.hot_rank_flip_secs = f64::NAN;
    cfg.normalize();
    assert_eq!(cfg.appearance.opacity, 0.9);
    assert_eq!(cfg.interaction.hover_reading_delay_secs, 1.0);
    assert_eq!(cfg.watch.hot_rank_flip_secs, 2.6);
    assert_eq!(
        Color::parse_hex("#8c244867").unwrap(),
        Color::rgba(36, 72, 103, 140)
    );
    assert_eq!(
        Color::parse_hex("#d66823").unwrap(),
        Config::default().appearance.cost_line_color
    );
    assert_eq!(Color::parse_hex("#abc").unwrap(), Color::rgb(170, 187, 204));
    assert!(Color::parse_hex("#１２３").is_err());
    assert_eq!(
        Color::parse_hex(&Color::rgba(36, 72, 103, 140).to_hex_argb()).unwrap(),
        Color::rgba(36, 72, 103, 140)
    );
}
