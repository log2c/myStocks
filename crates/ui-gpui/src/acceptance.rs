//! 用真正的 GPUI renderer 验证布局，不启动网络、托盘或全局热键。
use crate::*;
use gpui_kit::test::TestWindowExt as _;

/// 生成确定性的渲染测试图，只用于验收和回归。
#[cfg(feature = "visual-tests")]
pub fn render_acceptance(output: &std::path::Path) -> anyhow::Result<()> {
    use gpui_kit::{
        HeadlessAppContext,
        component::{Theme, ThemeMode},
    };
    use mystocks_application::ui::*;
    use std::future::Future;

    fn ready<T: 'static>(task: Task<T>) -> T {
        let mut task = std::pin::pin!(task);
        match task
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("window task has not settled"),
        }
    }
    std::fs::create_dir_all(output)?;
    let mut settings = mystocks_application::ui::SettingsView {
        sections: vec![SettingsSection {
            id: "refresh".into(),
            title: "刷新与交易时段".into(),
            fields: vec![
                SettingField {
                    key: "refresh.poll_ms".into(),
                    label: "行情轮询间隔（毫秒）".into(),
                    help: "快照和推送按配置调度，行情工作不会阻塞界面。".into(),
                    value: serde_json::json!(1000),
                    kind: FieldKind::Number {
                        min: 500.,
                        max: 60000.,
                        step: 100.,
                    },
                    enabled: true,
                },
                SettingField {
                    key: "refresh.debug_ignore_trading_time".into(),
                    label: "忽略交易时间".into(),
                    help: "调试时允许在非交易时间持续请求行情。".into(),
                    value: serde_json::json!(false),
                    kind: FieldKind::Bool,
                    enabled: true,
                },
            ],
        }],
        ..SettingsView::default()
    };
    let text_field = |key: &str, label: &str| SettingField {
        key: key.into(),
        label: label.into(),
        help: String::new(),
        value: serde_json::json!(""),
        kind: FieldKind::Text,
        enabled: true,
    };
    settings.sections.extend([
        SettingsSection {
            id: "appearance".into(),
            title: "悬浮窗外观".into(),
            fields: vec![
                SettingField {
                    key: "appearance.opacity".into(),
                    label: "窗口透明度".into(),
                    help: String::new(),
                    value: serde_json::json!(0.9),
                    kind: FieldKind::Number {
                        min: 0.2,
                        max: 1.,
                        step: 0.05,
                    },
                    enabled: true,
                },
                SettingField {
                    key: "appearance.transparent_background_opacity".into(),
                    label: "背景透明度".into(),
                    help: String::new(),
                    value: serde_json::json!(60),
                    kind: FieldKind::Number {
                        min: 0.,
                        max: 100.,
                        step: 1.,
                    },
                    enabled: true,
                },
            ],
        },
        SettingsSection {
            id: "network".into(),
            title: "网络".into(),
            fields: vec![
                text_field("network.proxy_host", "代理地址"),
                SettingField {
                    key: "network.proxy_port".into(),
                    label: "代理端口".into(),
                    help: String::new(),
                    value: serde_json::json!(0),
                    kind: FieldKind::Number {
                        min: 0.,
                        max: 65535.,
                        step: 1.,
                    },
                    enabled: true,
                },
            ],
        },
        SettingsSection {
            id: "tdx".into(),
            title: "通达信".into(),
            fields: vec![
                text_field("tdx.main_server", "主行情节点"),
                text_field("tdx.ex_server", "扩展行情节点"),
            ],
        },
    ]);
    settings.watchlist = [("a", "甲"), ("b", "乙"), ("c", "丙")]
        .into_iter()
        .map(|(code, name)| WatchEntry {
            code: code.into(),
            name: name.into(),
            cost: None,
        })
        .collect();
    settings.groups = vec![
        GroupView {
            name: "关注".into(),
            codes: vec!["b".into(), "a".into()],
            is_all: false,
        },
        GroupView {
            name: "长线".into(),
            codes: vec!["a".into()],
            is_all: false,
        },
        GroupView {
            name: "所有".into(),
            codes: vec!["a".into(), "b".into(), "c".into()],
            is_all: true,
        },
    ];
    settings.available_indexes = vec![WatchEntry {
        code: "index".into(),
        name: "测试指数".into(),
        cost: None,
    }];
    let mut snapshot = AppSnapshot {
        startup: StartupState::Ready,
        language: "zh_CN".into(),
        active_group: "关注".into(),
        settings,
        visibility: Visibility {
            floating: true,
            market: true,
            settings: true,
            ..Visibility::default()
        },
        groups: vec![
            GroupView {
                name: "关注".into(),
                ..GroupView::default()
            },
            GroupView {
                name: "所有".into(),
                is_all: true,
                ..GroupView::default()
            },
        ],
        columns: [(1, "名称"), (2, "价格"), (3, "涨跌幅"), (9, "涨速")]
            .into_iter()
            .map(|(id, title)| ColumnView {
                id,
                title: title.into(),
                visible: true,
                max_width: 0.,
            })
            .collect(),
        ..AppSnapshot::default()
    };
    // 仅渲染验收夹具；生产数据路径从不使用此处的行情。
    snapshot.rows = vec![
        fixture_quote("tdx:main:1:000001", "上证指数", 3387.23, 0.42, true),
        fixture_quote("tdx:main:1:600519", "贵州茅台", 1432.50, -0.83, false),
        fixture_quote("tdx:ex:31:00700", "H腾讯控股", 422.40, 1.28, false),
    ];
    snapshot.market.summary = MarketSummary {
        up: Some(3562),
        flat: Some(184),
        down: Some(1739),
        limit_up: Some(68),
        limit_down: Some(12),
        turnover: Some(1.36e12),
        previous_turnover: Some(1.21e12),
        turnover_change: Some(1.5e11),
        forecast: Some(1.68e12),
        updated_at: "渲染测试夹具 · 非实时行情".into(),
    };
    snapshot.market.timeline = (0..60)
        .map(|index| BreadthPoint {
            timestamp: 1796693400000 + index * 60000,
            up: Some((1900 + index * 25) as u32),
            down: Some((3200 - index * 17) as u32),
            flat: Some((400 - index / 3) as u32),
            limit_up: Some(30),
            limit_down: Some(12),
        })
        .collect();
    snapshot.market.sectors = vec![
        RankedRow {
            code: "tdx:main:1:881156".into(),
            name: "半导体".into(),
            pct: Some(3.42),
            net_inflow: Some(2.7e9),
            year_pct: Some(28.6),
            tags: vec!["板块不应显示此标签".into()],
            board: true,
            ..RankedRow::default()
        },
        RankedRow {
            code: "tdx:main:1:881124".into(),
            name: "电力设备".into(),
            pct: Some(2.18),
            net_inflow: Some(1.6e9),
            board: true,
            ..RankedRow::default()
        },
    ];
    snapshot.market.indexes = vec![
        // 故意乱序且缺九项，验证按固定代码/名称落位而非数组下标。
        fixture_quote("tdx:main:1:000680", "科创综指", 986.25, 1.14, true),
        fixture_quote("tdx:main:0:399006", "创业板指", 2165.48, -0.26, true),
        snapshot.rows[0].clone(),
        fixture_quote("tdx:main:0:399001", "深证成指", 10420.16, 0.38, true),
    ];
    snapshot.market.hot_hour = vec![RankedRow {
        code: "tdx:main:1:600519".into(),
        name: "贵州茅台".into(),
        price: Some(1432.50),
        pct: Some(-0.83),
        heat: Some(6578.0),
        market_cap: Some(1.8e12),
        tags: vec!["白酒".into(), "机构重仓".into()],
        watched: true,
        ..RankedRow::default()
    }];
    snapshot.market.hot_day = snapshot.market.hot_hour.clone();
    snapshot.market.concepts = snapshot.market.sectors.clone();
    snapshot.market.distribution = [(-10, 12), (-5, 400), (0, 184), (5, 620), (10, 68)]
        .into_iter()
        .map(|(pct, count)| DistributionBucket {
            label: format!("{pct}%"),
            count,
        })
        .collect();
    snapshot.market.limit_up = vec![
        LimitPoolRow {
            code: "tdx:main:1:600519".into(),
            name: "贵州茅台".into(),
            pct: Some(10.),
            price: Some(1583.2),
            turnover: Some(4.21e9),
            streak: "首板".into(),
            ..LimitPoolRow::default()
        },
        LimitPoolRow {
            code: "tdx:main:0:300750".into(),
            name: "宁德时代".into(),
            pct: Some(20.),
            price: Some(268.44),
            turnover: Some(1.35e10),
            streak: "回封".into(),
            reopened: true,
            ..LimitPoolRow::default()
        },
        LimitPoolRow {
            code: "tdx:main:2:920001".into(),
            name: "北交样例".into(),
            pct: Some(30.),
            ..LimitPoolRow::default()
        },
    ];
    snapshot.market.limit_down = vec![LimitPoolRow {
        code: "tdx:main:0:000001".into(),
        name: "平安银行".into(),
        pct: Some(-10.),
        price: Some(9.87),
        turnover: Some(8.6e8),
        streak: "跌停".into(),
        ..LimitPoolRow::default()
    }];
    snapshot.market.limit_pool_summary = LimitPoolSummaryView {
        up: Some(57),
        up_open: Some(15),
        up_previous: Some(59),
        down: Some(6),
        down_open: Some(8),
        down_previous: Some(1),
    };
    snapshot.chart = ChartView {
        code: "tdx:main:1:600519".into(),
        name: "贵州茅台".into(),
        period: ChartPeriod::Day,
        pre_close: Some(1430.),
        cost: Some(1400.),
        total_shares: Some(125619.78),
        // 固定的原始 API 行情时间；K 线即使有值也不显示年龄角标。
        quote_updated_at_ms: Some(1_796_696_940_000),
        candles: (0..100)
            .map(|index| {
                let open = 1400. + index as f64 * 0.4 + (index as f64 * 0.4).sin() * 16.;
                let close = open + (index as f64 * 0.8).sin() * 8.;
                Candle {
                    timestamp: 1700000000000 + index * 86400000,
                    label: format!("2026-{:02}-{:02}", 9 + index / 28, index % 28 + 1),
                    open,
                    high: open.max(close) + 5.,
                    low: open.min(close) - 4.,
                    close,
                    volume: 100000. + (index as f64 * 0.5).sin().abs() * 100000.,
                    amount: Some(2.1e9),
                    turnover: Some(0.2),
                    pre_close: Some(open - 2.),
                }
            })
            .collect(),
        ..ChartView::default()
    };
    snapshot.constituents = ConstituentView {
        code: "tdx:main:1:881156".into(),
        name: "半导体".into(),
        rows: snapshot.market.hot_day.clone(),
        ..ConstituentView::default()
    };
    snapshot.hover_chart = snapshot.chart.clone();
    let filter = std::env::var("MYSTOCKS_RENDER_FILTER").unwrap_or_default();
    for (kind, filename, width, height) in [
        (WindowKind::Floating, "floating.png", 480., 220.),
        (WindowKind::Terminal, "terminal.png", 920., 480.),
        (
            WindowKind::Floating,
            "floating-geometry-save.png",
            480.,
            220.,
        ),
        (WindowKind::Market, "market.png", 860., 715.),
        (WindowKind::Market, "market-narrow.png", 860., 715.),
        (WindowKind::Market, "market-enlarged.png", 1032., 858.),
        (WindowKind::Market, "market-distribution.png", 860., 715.),
        (WindowKind::Market, "market-pools.png", 860., 715.),
        (WindowKind::Market, "market-heat.png", 860., 715.),
        (WindowKind::Market, "market-empty.png", 860., 715.),
        (WindowKind::Settings, "settings.png", 840., 595.),
        (WindowKind::Settings, "settings-alerts.png", 840., 595.),
        (
            WindowKind::Settings,
            "settings-alerts-expanded.png",
            816.,
            578.,
        ),
        (
            WindowKind::Settings,
            "settings-alerts-empty.png",
            840.,
            595.,
        ),
        (WindowKind::Settings, "settings-minimum.png", 816., 578.),
        (WindowKind::Settings, "settings-enlarged.png", 1080., 765.),
        (WindowKind::Settings, "settings-scrollbars.png", 960., 680.),
        (WindowKind::Chart, "chart.png", 810., 510.),
        (WindowKind::Chart, "chart-minimum.png", 540., 340.),
        (WindowKind::Chart, "chart-geometry-save.png", 810., 510.),
        (WindowKind::Chart, "chart-code-only.png", 860., 580.),
        (WindowKind::HoverChart, "hover-code-only.png", 540., 340.),
        (WindowKind::Chart, "chart-five-day.png", 860., 580.),
        (WindowKind::Chart, "chart-narrow.png", 800., 620.),
        (WindowKind::Chart, "chart-day-cost-above.png", 1060., 720.),
        (WindowKind::Chart, "chart-week-cost-below.png", 1060., 720.),
        (WindowKind::Chart, "chart-month-cost-above.png", 1060., 720.),
        (
            WindowKind::Chart,
            "chart-timeline-api-extrema.png",
            1060.,
            720.,
        ),
        (WindowKind::HoverChart, "hover-chart.png", 540., 340.),
        (
            WindowKind::HoverChart,
            "hover-ashare-hourly.png",
            540.,
            340.,
        ),
        (WindowKind::Constituents, "constituents.png", 760., 560.),
    ] {
        if !filter.is_empty() && !filename.starts_with(&filter) {
            continue;
        }
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(AppAssets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
        });
        let mut scenario = snapshot.clone();
        match filename {
            name if name.starts_with("settings-alerts") => {
                let security = mystocks_domain::SecurityId::parse("tdx:main:1:600519")?;
                scenario.settings.watchlist = vec![WatchEntry {
                    code: security.to_string(),
                    name: "贵州茅台".into(),
                    cost: Some(1500.),
                }];
                scenario.settings.alert_rules = vec![mystocks_domain::AlertRule {
                    id: 1,
                    security: security.clone(),
                    condition: mystocks_domain::AlertCondition::PriceAbove,
                    threshold: 1510.,
                    enabled: true,
                    one_shot: false,
                    cooldown_secs: 60,
                }];
                scenario.alert_events = vec![mystocks_domain::AlertEvent {
                    sequence: 1,
                    rule_id: 1,
                    security,
                    name: "贵州茅台".into(),
                    condition: mystocks_domain::AlertCondition::PriceAbove,
                    value: 1511.,
                    threshold: 1510.,
                    triggered_at_ms: 1797298200000,
                    quote_updated_at_ms: 1797298200000,
                }];
                scenario.alert_sequence = 1;
                if filename == "settings-alerts-empty.png" {
                    scenario.settings.alert_rules.clear();
                    scenario.alert_events.clear();
                }
            }
            "market-empty.png" => scenario.market = MarketView::default(),
            "settings-scrollbars.png" => {
                // 独立长列表，不改变 settings.png 的三股票事件夹具。
                scenario.settings.watchlist = (0..48)
                    .map(|index| WatchEntry {
                        code: format!("scroll-{index:02}"),
                        name: format!("滚动股票 {index:02}"),
                        cost: None,
                    })
                    .collect();
                scenario.settings.available_indexes = scenario.settings.watchlist.clone();
                scenario.settings.search_results = scenario.settings.watchlist[..29].to_vec();
                scenario.settings.search_results.push(WatchEntry {
                    code: "300432".into(),
                    name: "富临精工".into(),
                    cost: None,
                });
                scenario.settings.groups = (0..40)
                    .map(|index| GroupView {
                        name: format!("滚动分组 {index:02}"),
                        codes: scenario.settings.watchlist[..32]
                            .iter()
                            .map(|entry| entry.code.clone())
                            .collect(),
                        is_all: false,
                    })
                    .collect();
                scenario.settings.sections[0].fields = (0..16)
                    .map(|index| SettingField {
                        key: format!("scroll-field-{index}"),
                        label: format!("滚动表单项 {index}"),
                        help: String::new(),
                        value: serde_json::json!(false),
                        kind: FieldKind::Bool,
                        enabled: true,
                    })
                    .collect();
                scenario
                    .settings
                    .sections
                    .extend((0..24).map(|index| SettingsSection {
                        id: format!("scroll-section-{index}"),
                        title: format!("滚动分类 {index}"),
                        fields: Vec::new(),
                    }));
            }
            "chart-code-only.png" => {
                scenario.chart.code = "tdx:main:1:688256".into();
                scenario.chart.name = scenario.chart.code.clone();
            }
            "hover-code-only.png" => {
                scenario.hover_chart.code = "tdx:main:1:688256".into();
                scenario.hover_chart.name.clear();
            }
            "chart-day-cost-above.png" => scenario.chart.cost = Some(2000.),
            "chart-week-cost-below.png" => {
                scenario.chart.period = ChartPeriod::Week;
                scenario.chart.cost = Some(1000.);
            }
            "chart-month-cost-above.png" => {
                scenario.chart.period = ChartPeriod::Month;
                scenario.chart.cost = Some(2000.);
            }
            "chart-five-day.png" => {
                scenario.chart.period = ChartPeriod::FiveDay;
                scenario.chart.candles.clear();
                scenario.chart.timeline.clear();
                scenario.chart.timeline_sessions.clear();
                scenario.chart.trade_periods.clear();
                for day in [4, 7, 8] {
                    let date = chrono::NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
                    let begin = date
                        .and_hms_opt(9, 30, 0)
                        .unwrap()
                        .and_utc()
                        .timestamp_millis()
                        - 8 * 3600 * 1000;
                    let end = begin + 60 * 60000;
                    scenario.chart.timeline_sessions.push(TimelineSession {
                        date: date.to_string(),
                        begin_ms: begin,
                        end_ms: end,
                        previous_close: Some(1430.),
                    });
                    scenario.chart.trade_periods.push(ChartTradePeriod {
                        begin_ms: begin,
                        end_ms: end,
                    });
                    scenario
                        .chart
                        .timeline
                        .extend((0..60).map(|index| TimelinePoint {
                            timestamp: begin + index * 60000,
                            label: format!(
                                "12-{day:02} {:02}:{:02}",
                                9 + (30 + index) / 60,
                                (30 + index) % 60
                            ),
                            price: 1430. + day as f64 + (index as f64 / 4.).sin() * 8.,
                            average: Some(1430.),
                            volume: 10000.,
                        }));
                }
            }
            "chart-timeline-api-extrema.png" | "hover-ashare-hourly.png" => {
                scenario.chart.period = ChartPeriod::Timeline;
                scenario.chart.timeline_high = Some(1460.);
                scenario.chart.timeline_low = Some(1410.);
                scenario.chart.timeline = (0..60)
                    .map(|index| TimelinePoint {
                        timestamp: 1796693400000 + index * 60000,
                        label: format!("{:02}:{:02}", 9 + (30 + index) / 60, (30 + index) % 60),
                        price: 1430. + (index as f64 / 4.).sin() * 8.,
                        average: Some(1430.),
                        volume: 10000. + index as f64 * 100.,
                    })
                    .collect();
                let begin = scenario.chart.timeline[0].timestamp;
                scenario.chart.trade_periods = vec![
                    ChartTradePeriod {
                        begin_ms: begin,
                        end_ms: begin + 120 * 60_000,
                    },
                    ChartTradePeriod {
                        begin_ms: begin + 210 * 60_000,
                        end_ms: begin + 330 * 60_000,
                    },
                ];
                scenario.chart.candles.clear();
                if kind == WindowKind::HoverChart {
                    scenario.hover_chart = scenario.chart.clone();
                }
            }
            _ => {}
        }
        let quote_age_expected = matches!(kind, WindowKind::Chart | WindowKind::HoverChart)
            && if kind == WindowKind::HoverChart {
                scenario.hover_chart.period.is_timeline()
            } else {
                scenario.chart.period.is_timeline()
            };
        let chart_has_cost = scenario.chart.cost.is_some();
        let state = Arc::new(scenario.clone());
        let (bridge, mut commands, _publisher) = UiBridge::channel(scenario, 64);
        let pending = cx.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(width), px(height)),
                    ))),
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                move |window, cx| {
                    let view = cx.new(|cx| AppView::new(kind, bridge, state, window, cx));
                    if filename.starts_with("settings-alerts") {
                        view.update(cx, |view, _| {
                            view.selected_section = "alerts".into();
                            if filename == "settings-alerts-expanded.png" {
                                view.alert_settings.expanded.insert(1);
                                view.alert_settings.history_open = true;
                            }
                        });
                    }
                    if kind == WindowKind::Market {
                        view.update(cx, |view, _| match filename {
                            "market-distribution.png" => view.market_tab = 1,
                            "market-pools.png" => view.market_tab = 2,
                            "market-heat.png" => view.rank_tab = 2,
                            _ => {}
                        });
                    }
                    crate::windows::bind_window_close(&view, window, cx);
                    view
                },
            )
        });
        cx.run_until_parked();
        let (handle, view) = ready(pending)?;
        cx.update_window(handle, |_, window, cx| {
            crate::windows::configure_root_background(kind, window, cx);
            window.render_frame(cx);
        })?;
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))?;
        let image = cx.capture_screenshot(handle)?;
        anyhow::ensure!(
            image.width() > 100 && image.height() > 50,
            "rendered window is empty"
        );
        image.save(output.join(filename))?;
        println!(
            "Rendered {} ({}×{})",
            filename,
            image.width(),
            image.height()
        );
        if matches!(kind, WindowKind::Chart | WindowKind::HoverChart) {
            cx.update_window(handle, |_, window, _| {
                if quote_age_expected {
                    assert!(
                        window.find("chart-quote-age").visible(),
                        "{filename}: timeline with API timestamp must show quote age"
                    );
                    assert!(window.find("chart-latest-price").visible());
                    assert!(window.find("chart-timeline-change-stack").visible());
                    assert!(window.find("chart-period-change").visible());
                    assert!(window.find("chart-period-amount").visible());
                } else {
                    assert!(
                        window.try_find("chart-quote-age").is_none(),
                        "{filename}: K line must omit quote age even with API timestamp"
                    );
                    if chart_has_cost {
                        assert!(window.find("chart-cost-summary").visible());
                        assert!(window.find("chart-cost-tone").visible());
                    }
                }
            })?;
        }
        if filename == "floating-geometry-save.png" {
            cx.update_window(handle, |_, window, cx| {
                window.resize(size(px(640.), px(280.)));
                window.bounds_changed(cx);
            })?;
            cx.run_until_parked();
            let mut saved = None;
            while let Ok(command) = commands.try_recv() {
                if let UiCommand::SaveWindowRect {
                    window: WindowKind::Floating,
                    rect,
                    display: _,
                } = command
                {
                    saved = Some(rect);
                }
            }
            assert_eq!(
                saved.map(|rect| (rect.width, rect.height)),
                Some((640., 280.)),
                "a floating window bounds change must emit its final persisted geometry"
            );
        }
        if filename == "chart-geometry-save.png" {
            cx.update_window(handle, |_, window, cx| {
                window.resize(size(px(945.), px(595.)));
                window.bounds_changed(cx);
            })?;
            cx.run_until_parked();
            let mut saved = None;
            while let Ok(command) = commands.try_recv() {
                if let UiCommand::SaveWindowRect {
                    window: WindowKind::Chart,
                    rect,
                    display: _,
                } = command
                {
                    saved = Some(rect);
                }
            }
            assert_eq!(
                saved.map(|rect| (rect.width, rect.height)),
                Some((945., 595.)),
                "a native chart resize must emit its final persisted geometry"
            );
        }
        if filename == "settings-alerts.png" {
            cx.update_window(handle, |_, window, cx| {
                assert!(window.find("nav-alerts").visible());
                assert!(window.find("alert-toggle-1").visible());
                assert!(window.try_find("alert-once-1").is_none());
                window.click("alert-toggle-1", cx);
                window.click("alert-more-1", cx);
            })?;
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                assert!(window.find("alert-once-1").visible());
                window.click("alert-once-1", cx);
            })?;
            cx.run_until_parked();
            let mut toggled = false;
            let mut one_shot = false;
            while let Ok(command) = commands.try_recv() {
                match command {
                    UiCommand::MutateAlert(AlertMutation::SetEnabled {
                        id: 1,
                        enabled: false,
                    }) => toggled = true,
                    UiCommand::MutateAlert(AlertMutation::SetOneShot {
                        id: 1,
                        one_shot: true,
                    }) => one_shot = true,
                    _ => {}
                }
            }
            assert!(
                toggled && one_shot,
                "alert controls must send typed mutations"
            );
        }
        if filename == "settings-alerts-empty.png" {
            cx.update_window(handle, |_, window, cx| {
                window.click("alert-security-picker", cx);
            })?;
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.input("600519", cx))?;
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.press("enter", cx))?;
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.click("alert-add", cx))?;
            cx.run_until_parked();
            assert!(matches!(
                commands.try_recv(),
                Ok(UiCommand::MutateAlert(AlertMutation::Create { code }))
                    if code == "tdx:main:1:600519"
            ));
        }
        if kind == WindowKind::Market {
            cx.update_window(handle, |_, window, _| {
                let header = window.find("market-header").bounds();
                assert!((header.size.height - px(28.)).abs() < px(1.));
                assert!(
                    (window.find("market-title").bounds().center().x - px(width / 2.)).abs()
                        < px(1.)
                );
                assert!(window.find("market-updated").visible());
                assert!(window.find("window-refresh").visible());
                assert!(window.find("window-close").visible());
                let refresh = window.find("window-refresh").bounds();
                let close = window.find("window-close").bounds();
                assert!((refresh.size.height - close.size.height).abs() < px(1.));
                assert!(
                    (refresh.size.width - close.size.width).abs() < px(3.),
                    "refresh={refresh:?} close={close:?}"
                );
                assert!(window.try_find("window-settings").is_none());
                assert!(window.try_find("market-content-scroll").is_none());
                let left = window.find("market-left").bounds();
                let right = window.find("market-ranking").bounds();
                assert!((left.size.width - right.size.width).abs() < px(1.));
                assert!((right.origin.x - left.right() - px(18.)).abs() < px(1.));
                assert!((left.origin.y - right.origin.y).abs() < px(1.));
                assert!((left.bottom() - right.bottom()).abs() < px(1.));
                let summary = window.find("market-summary").bounds();
                assert!((summary.size.height - left.size.height * 0.39).abs() < px(1.));
                let breadth = window.find("market-breadth").bounds();
                assert!((breadth.origin.y - summary.bottom() - px(10.)).abs() < px(1.));
                let grid = window.find("market-index-grid").bounds();
                assert!((grid.size.height - px(142.)).abs() < px(1.));
                assert!((grid.origin.y - right.bottom() - px(14.)).abs() < px(1.));
                assert!(grid.bottom() <= px(height - 15.));
                let first = window.find(("market-index", 0usize)).bounds();
                for slot in 0..14usize {
                    let cell = window.find(("market-index", slot)).bounds();
                    assert!(window.find(("market-index", slot)).visible());
                    assert!((cell.size.width - first.size.width).abs() < px(1.));
                    assert!((cell.size.height - px(58.)).abs() < px(1.));
                    // 逐格检查间距，避免七列的半像素取整误差累积。
                    let expected_x = if slot % 7 == 0 {
                        first.origin.x
                    } else {
                        window.find(("market-index", slot - 1)).bounds().right() + px(6.)
                    };
                    assert!(
                        (cell.origin.x - expected_x).abs() < px(1.),
                        "{filename} index {slot}: first={first:?} cell={cell:?}"
                    );
                    assert!(
                        (cell.origin.y - first.origin.y - px(64.) * (slot / 7) as f32).abs()
                            < px(1.)
                    );
                    assert!(cell.right() <= grid.right() && cell.bottom() <= grid.bottom());
                    if slot < 13 {
                        assert!(window.find(("market-index-name", slot)).visible());
                        assert!(window.find(("market-index-price", slot)).visible());
                        assert!(window.find(("market-index-change", slot)).visible());
                    }
                }
                assert!(window.try_find(("market-index-name", 13usize)).is_none());
                if filename == "market-heat.png" {
                    assert!(
                        (window.find(("heat-card", 0usize)).bounds().size.height - px(50.)).abs()
                            < px(1.)
                    );
                    assert!(window.find(("heat-tags", 0usize)).visible());
                    assert!(window.find(("heat-watch", 0usize)).visible());
                    assert!(window.try_find(("rank-sort", 2usize)).is_none());
                } else if filename != "market-empty.png" {
                    assert!(
                        (window.find(("rank-row", 0usize)).bounds().size.height - px(22.)).abs()
                            < px(1.)
                    );
                    assert!(window.find(("rank-sort", 2usize)).visible());
                    assert!(window.find(("rank-sort", 3usize)).visible());
                    assert!(window.try_find(("rank-watch", 0usize)).is_none());
                    assert!(window.try_find(("heat-tags", 0usize)).is_none());
                }
                if filename == "market-pools.png" {
                    let up = window.find("limit-up-scroll").bounds();
                    let down = window.find("limit-down-scroll").bounds();
                    assert!(up.origin.x < down.origin.x);
                    assert!((up.origin.y - down.origin.y).abs() < px(1.));
                    assert!(up.size.height > px(0.) && down.size.height > px(0.));
                }
            })?;
        }
        if kind == WindowKind::Terminal {
            cx.update_window(handle, |_, window, cx| {
                assert!(window.find("terminal-root").visible());
                assert!(window.find(("terminal-control", 0usize)).visible());
                assert!(window.find("terminal-output").visible());
                assert!(window.find("terminal-prompt").visible());
                assert!(window.find(("terminal-table-line", 0usize)).visible());
                assert!(window.find(("terminal-row", 0usize)).visible());
                window.click("terminal-root", cx);
                window.press("right", cx);
            })?;
            cx.run_until_parked();
            assert!(matches!(
                commands.try_recv(),
                Ok(UiCommand::SelectGroup(name)) if name == "所有"
            ));
        }
        while commands.try_recv().is_ok() {}
        match kind {
            WindowKind::Floating => {
                let elapsed = Instant::now() - std::time::Duration::from_secs(2);
                cx.update_window(handle, |_, _, cx| {
                    view.update(cx, |view, cx| {
                        let mut next = (*view.snapshot).clone();
                        next.floating_style.hover_reading = true;
                        next.floating_style.hover_delay_ms = 1000;
                        next.floating_style.reading_delay_ms = 100;
                        next.visibility.chart = false;
                        let code = next.rows[0].code.clone();
                        view.set_floating_hovered(true);
                        view.floating_passthrough = false;
                        // State acceptance for entering over a non-first column:
                        // reading needs root dwell, with no preview code or timer.
                        view.hover_code = None;
                        view.hover_at = None;
                        view.reading_at = elapsed;
                        view.set_snapshot(Arc::new(next.clone()), cx);
                        view.hover_tick();
                        assert!(view.reading, "非首列整窗悬停也应增强阅读");
                        assert!(view.hover_code.is_none() && view.hover_at.is_none());
                        // Use the same handler as actual first-column enter/exit.
                        view.floating_preview_hover(&code, true);
                        view.floating_preview_hover(&code, false);
                        assert_eq!(view.reading_at, elapsed, "跨列不能重置阅读计时");
                        assert!(view.reading, "跨列不能中断阅读");
                        view.floating_preview_hover(&code, true);
                        view.hover_at = Some(elapsed);
                        next.visibility.chart = true;
                        view.set_snapshot(Arc::new(next), cx);
                        assert_eq!(view.hover_code.as_deref(), Some(code.as_str()));
                        assert_eq!(view.reading_at, elapsed);
                        assert!(view.hover_at.is_none());
                        view.hover_tick();
                        assert!(view.reading, "详情可见时仍应启用阅读增强");
                        // 详情可见期间新的 hover 也只能增强阅读，不能积累预览计时。
                        view.hover_at = Some(elapsed);
                        view.hover_tick();
                        assert!(view.hover_at.is_none());
                    });
                })?;
                assert!(matches!(
                    commands.try_recv()?,
                    UiCommand::CloseHoverChart {
                        source: WindowKind::Floating
                    }
                ));
                assert!(
                    commands.try_recv().is_err(),
                    "普通 Chart guard 必须继续阻止预览"
                );
                cx.update_window(handle, |_, _, cx| {
                    view.update(cx, |view, cx| {
                        let mut next = (*view.snapshot).clone();
                        next.visibility.chart = false;
                        // 关闭详情撤销旧预览计时，同时保留独立的整窗阅读状态。
                        view.hover_at = Some(elapsed);
                        view.set_snapshot(Arc::new(next), cx);
                        assert!(view.hover_at.is_none());
                        assert!(view.hover_code.is_some() && view.reading);
                        assert_eq!(view.reading_at, elapsed);
                        view.hover_tick();
                    });
                })?;
                assert!(commands.try_recv().is_err(), "关闭详情不能自动弹出旧预览");
                cx.update_window(handle, |_, _, cx| {
                    view.update(cx, |view, cx| {
                        // 后续首列 hover 重新开始计时；普通行情快照不应重置它。
                        let fresh = Instant::now();
                        view.hover_at = Some(fresh);
                        view.set_snapshot(view.snapshot.clone(), cx);
                        assert_eq!(view.hover_at, Some(fresh));
                        view.hover_tick();
                    });
                })?;
                assert!(commands.try_recv().is_err(), "新 hover 应等待完整延迟");
                cx.update_window(handle, |_, _, cx| {
                    view.update(cx, |view, _| {
                        view.hover_at = Some(elapsed);
                        view.hover_tick();
                    });
                })?;
                assert!(matches!(commands.try_recv()?, UiCommand::OpenHoverChart {
                    code, source: WindowKind::Floating, ..
                } if code == snapshot.rows[0].code));
                assert!(commands.try_recv().is_err());
                view.update(&mut cx, |view, cx| {
                    assert!(view.reading);
                    view.floating_passthrough = true;
                    view.reading_tick();
                    assert!(!view.reading, "有效穿透必须退出阅读");
                    view.floating_passthrough = false;
                    view.reading_tick();
                    assert!(view.reading, "激活键解除穿透后使用整窗驻留计时");
                    view.dragging = true;
                    view.reading_tick();
                    assert!(!view.reading, "拖动必须退出阅读");
                    view.dragging = false;
                    view.press = Some(point(px(1.), px(1.)));
                    view.reading_tick();
                    assert!(!view.reading, "原生拖动从按下开始阻止阅读重入");
                    view.press = None;
                    view.reading_tick();
                    assert!(view.reading);
                    let mut next = (*view.snapshot).clone();
                    next.floating_style.opacity = 0.37;
                    view.set_snapshot(Arc::new(next), cx);
                    assert!(view.reading, "普通快照不能覆盖阅读状态");
                    assert_eq!(
                        crate::floating::effective_floating_opacity(
                            &view.snapshot.floating_style,
                            view.reading
                        ),
                        1.
                    );
                    assert_eq!(view.snapshot.floating_style.opacity, 0.37);
                    view.set_floating_hovered(false);
                    assert!(!view.reading, "离窗立即退出阅读");
                    assert_eq!(
                        crate::floating::effective_floating_opacity(
                            &view.snapshot.floating_style,
                            view.reading
                        ),
                        0.37
                    );
                    view.set_floating_hovered(true);
                    assert!(!view.reading, "重新进入需要完整延迟");
                    view.reading_at = elapsed;
                    view.reading_tick();
                    assert!(view.reading);
                    let mut next = (*view.snapshot).clone();
                    next.floating_style.hover_reading = false;
                    view.set_snapshot(Arc::new(next), cx);
                    assert!(!view.reading);
                });
            }
            WindowKind::Settings if filename == "settings-scrollbars.png" => {
                use crate::settings::group_control_id as group_id;
                let down = || ScrollDelta::Pixels(point(px(0.), px(-100_000.)));
                let up = || ScrollDelta::Pixels(point(px(0.), px(100_000.)));
                cx.update_window(handle, |_, window, cx| {
                    for (viewport, bar) in [
                        ("settings-nav", "settings-nav-scrollbar"),
                        ("settings-body", "settings-body-scrollbar"),
                    ] {
                        let bounds = window.find(viewport).bounds();
                        assert!(bounds.size.height > px(0.) && bounds.size.height < px(height));
                        assert!(bounds.origin.y >= px(0.) && bounds.bottom() <= px(height));
                        assert!(window.find(bar).visible());
                    }
                    window.scroll("settings-body", down(), cx);
                    assert!(window.find("scroll-field-15").visible());
                    window.click("scroll-field-15", cx);
                    window.scroll("settings-nav", down(), cx);
                    assert!(window.find("nav-about").visible());
                    window.click("nav-about", cx);
                    assert_eq!(view.read(cx).settings_body_scroll.offset().y, px(0.));
                    window.scroll("settings-nav", up(), cx);
                    window.click("nav-indexes", cx);
                    window.scroll("settings-body", down(), cx);
                    assert!(window.find(("index-choice", 47usize)).visible());
                    window.click(("index-choice", 47usize), cx);
                })?;
                let emitted: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
                assert!(emitted.iter().any(|command| matches!(command,
                    UiCommand::SetSetting { key, .. } if key == "scroll-field-15")));
                assert!(emitted.iter().any(|command| matches!(command,
                    UiCommand::MutateWatchlist(WatchMutation::SetIndexes(codes)) if codes == &["scroll-47"])));
                cx.update_window(handle, |_, window, cx| {
                    window.click("nav-watchlist", cx);
                    assert!(window.find("watch-save").visible());
                    assert!(window.find("watchlist-filter").visible());
                    assert!(window.find("settings-watchlist-scrollbar").visible());
                    let save_top = window.find("watch-save").bounds().origin.y;
                    // 搜索结果和已添加自选共用内部 viewport，工具栏固定在正文顶部。
                    for _ in 0..30 {
                        if window.find(("search-add", 29usize)).visible() {
                            break;
                        }
                        window.scroll(
                            "settings-watchlist-results",
                            ScrollDelta::Pixels(point(px(0.), px(-100.))),
                            cx,
                        );
                    }
                    assert!(window.find(("search-add", 29usize)).visible());
                    window.click(("search-add", 29usize), cx);
                    assert!(matches!(commands.try_recv().ok(),
                        Some(UiCommand::MutateWatchlist(WatchMutation::Replace(entries)))
                            if entries.len() == 49
                                && entries.last().is_some_and(|entry| entry.code == "300432" && entry.name == "富临精工")
                    ));
                    view.update(cx, |view, cx| {
                        let mut next = (*view.snapshot).clone();
                        next.settings.watchlist.push(WatchEntry {
                            code: "300432".into(),
                            name: "富临精工".into(),
                            cost: None,
                        });
                        view.set_snapshot(Arc::new(next), cx);
                    });
                    window.render_frame(cx);
                    assert_eq!(window.find(("search-add", 29usize)).disabled(), Some(true));
                    window.scroll("settings-watchlist-results", down(), cx);
                    assert!(window.find(("watch-remove", 47usize)).visible());
                    assert_eq!(window.find("watch-save").bounds().origin.y, save_top);
                    view.update(cx, |view, cx| {
                        view.watchlist_filter.update(cx, |input, cx| {
                            input.set_value("scroll-47", window, cx);
                        });
                    });
                    window.render_frame(cx);
                    assert!(window.find(("watch-remove", 0usize)).visible());
                    assert!(window.try_find(("watch-remove", 47usize)).is_none());
                    view.update(cx, |view, cx| {
                        view.watchlist_filter.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                        });
                    });
                    window.render_frame(cx);
                    let offset = view.read(cx).settings_body_scroll.offset();
                    assert!(offset.y < px(0.));
                    view.update(cx, |view, cx| {
                        let mut next = (*view.snapshot).clone();
                        next.settings.status = "行情快照刷新".into();
                        view.set_snapshot(Arc::new(next), cx);
                    });
                    window.render_frame(cx);
                    assert_eq!(view.read(cx).settings_body_scroll.offset(), offset);
                    window.scroll("settings-watchlist-results", up(), cx);
                    assert!(window.find("watch-save").visible());
                    window.click("watch-save", cx);
                    window.click("nav-groups", cx);
                    assert!(window.try_find("settings-body-scrollbar").is_none());
                    let body = window.find("settings-body").bounds();
                    for (viewport, bar) in [
                        ("settings-group-list", "settings-group-list-scrollbar"),
                        ("settings-group-members", "settings-group-members-scrollbar"),
                    ] {
                        let bounds = window.find(viewport).bounds();
                        assert!(
                            bounds.size.height > px(0.) && bounds.size.height < body.size.height
                        );
                        assert!(
                            bounds.origin.y >= body.origin.y && bounds.bottom() <= body.bottom()
                        );
                        assert!(window.find(bar).visible());
                    }
                    window.scroll("settings-group-members", down(), cx);
                    assert!(
                        window
                            .find(group_id("member-remove", "滚动分组 00", "scroll-31"))
                            .visible()
                    );
                    assert_eq!(view.read(cx).settings_group_list_scroll.offset().y, px(0.));
                    // 拖动列表滚动条到底部，验证它确实驱动同一 viewport。
                    let bar = window.find("settings-group-list-scrollbar").bounds();
                    window.drag(
                        point(bar.right() - px(4.), bar.origin.y + px(8.)),
                        point(bar.right() - px(4.), bar.bottom() - px(8.)),
                        cx,
                    );
                    assert!(view.read(cx).settings_group_list_scroll.offset().y < px(0.));
                    assert!(
                        window
                            .find(group_id("group-select", "滚动分组 39", ""))
                            .visible()
                    );
                    window.click(group_id("group-select", "滚动分组 39", ""), cx);
                    assert_eq!(
                        view.read(cx).settings_group_members_scroll.offset().y,
                        px(0.)
                    );
                    assert!(window.find("groups-save").visible());
                    assert!(window.find("group-add-open").visible());
                    window.click("group-add-open", cx);
                    assert!(window.find("group-add-candidates-scrollbar").visible());
                    let candidates = window.find("group-add-candidates").bounds();
                    let dialog = window.find("group-add-dialog").bounds();
                    assert!(
                        candidates.size.height > px(0.)
                            && candidates.size.height < dialog.size.height
                    );
                    assert!(
                        candidates.origin.y >= dialog.origin.y
                            && candidates.bottom() <= dialog.bottom()
                    );
                    window.scroll("group-add-candidates", down(), cx);
                    assert!(
                        window
                            .find(group_id("group-add-choice", "滚动分组 39", "scroll-47"))
                            .visible()
                    );
                    window.click(group_id("group-add-choice", "滚动分组 39", "scroll-47"), cx);
                    assert!(window.find("group-add-cancel").visible());
                    assert!(window.find("group-add-confirm").visible());
                    window.click("group-add-confirm", cx);
                    assert!(!window.has_active_dialog(cx));
                })?;
                let emitted: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
                assert!(
                    emitted
                        .iter()
                        .any(|command| matches!(command, UiCommand::SaveWatchlist))
                );
                assert!(emitted.iter().any(|command| matches!(command,
                    UiCommand::MutateWatchlist(WatchMutation::SetGroupMembers { group, codes, checked: true })
                    if group == "滚动分组 39" && codes == &["scroll-47"])));
            }
            WindowKind::Settings if filename == "settings.png" => {
                cx.update_window(handle, |_, window, cx| {
                    window.click("refresh.debug_ignore_trading_time", cx)
                })?;
                assert!(std::iter::from_fn(||commands.try_recv().ok()).any(|command|matches!(command,UiCommand::SetSetting{key,value} if key=="refresh.debug_ignore_trading_time"&&value==serde_json::json!(true))));
                cx.update_window(handle, |_, window, _| {
                    for removed in [
                        "settings-save",
                        "settings-cancel",
                        "window-refresh",
                        "window-settings",
                    ] {
                        assert!(
                            window.try_find(removed).is_none(),
                            "settings must omit {removed}"
                        );
                    }
                    assert!(window.find("window-close").visible());
                })?;
                // Slider smoke：两份 Number schema 走持久实体；重复渲染不重复订阅。
                cx.update_window(handle, |_, window, cx| {
                    // 测速步骤停在 tdx 分区；滑块只在外观分区渲染，先切回去并等
                    // 布局完成（slider 实体在首次真实布局时创建）。
                    window.click("nav-appearance", cx);
                    window.render_frame(cx);
                    window.render_frame(cx);
                    assert_eq!(view.read(cx).selected_section, "appearance");

                    let subscriptions = view.read(cx)._subscriptions.len();
                    window.render_frame(cx);
                    window.render_frame(cx);
                    assert_eq!(view.read(cx)._subscriptions.len(), subscriptions);
                    assert_eq!(view.read(cx).settings_sliders.len(), 2);
                    // 测试窗口没有真实滚动视口，外观分区只布局首屏，因此这里验证
                    // 两个设置都绑定到持久 slider 实体、且不再走文本输入。
                    for key in [
                        "appearance.opacity",
                        "appearance.transparent_background_opacity",
                    ] {
                        assert!(!view.read(cx).inputs.contains_key(key));
                        assert!(
                            view.read(cx).settings_sliders.contains_key(key),
                            "{key} must stay bound to a slider entity"
                        );
                    }

                    view.update(cx, |view, cx| {
                        let mut next = (*view.snapshot).clone();
                        for field in next
                            .settings
                            .sections
                            .iter_mut()
                            .flat_map(|section| &mut section.fields)
                        {
                            match field.key.as_str() {
                                "appearance.opacity" => field.value = serde_json::json!(0.65),
                                "appearance.transparent_background_opacity" => {
                                    field.value = serde_json::json!(21)
                                }
                                _ => {}
                            }
                        }
                        view.set_snapshot(Arc::new(next), cx);
                    });
                    window.render_frame(cx);
                    for (key, percent) in [
                        ("appearance.opacity", 65.),
                        ("appearance.transparent_background_opacity", 21.),
                    ] {
                        assert_eq!(
                            view.read(cx).settings_sliders[key].read(cx).value().end(),
                            percent
                        );
                    }
                })?;
                assert!(
                    commands.try_recv().is_err(),
                    "programmatic snapshot must not submit or save"
                );
                cx.update_window(handle, |_, window, cx| {
                    use gpui_kit::component::slider::{SliderEvent, SliderValue};
                    let slider = view.read(cx).settings_sliders["appearance.opacity"].clone();
                    slider.update(cx, |slider, cx| {
                        slider.set_value(70., window, cx);
                        cx.emit(SliderEvent::Change(SliderValue::Single(70.)));
                        cx.emit(SliderEvent::Change(SliderValue::Single(70.)));
                        cx.emit(SliderEvent::Release(SliderValue::Single(70.)));
                    });
                })?;
                let UiCommand::SetSettingWithReceipt {
                    key,
                    value,
                    receipt,
                } = commands.try_recv()?
                else {
                    panic!("slider must submit with a processing receipt");
                };
                assert_eq!(key, "appearance.opacity");
                assert_eq!(value, serde_json::json!(0.7));
                assert!(receipt > 0);
                assert!(
                    commands.try_recv().is_err(),
                    "duplicate Change and Release must not submit"
                );
                cx.update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        let mut next = (*view.snapshot).clone();
                        next.settings.last_setting_receipt = receipt;
                        let field = next
                            .settings
                            .sections
                            .iter_mut()
                            .flat_map(|section| &mut section.fields)
                            .find(|field| field.key == "appearance.opacity")
                            .unwrap();
                        field.value = serde_json::json!(0.7);
                        view.set_snapshot(Arc::new(next), cx);
                    });
                    window.render_frame(cx);
                })?;
                assert!(
                    commands.try_recv().is_err(),
                    "receipt snapshot must not resubmit"
                );
                cx.update_window(handle, |_, window, cx| window.click("nav-network", cx))?;
                // 直接修改输入实体，刻意不触发 Enter/Blur，以验证按钮自身 flush。
                cx.update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.inputs["network.proxy_host"]
                            .update(cx, |input, cx| input.set_value("127.0.0.1", window, cx));
                    });
                    window.click("nav-tdx", cx);
                })?;
                cx.update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        for (key, value) in [
                            ("tdx.main_server", "192.0.2.10:7709"),
                            ("tdx.ex_server", "192.0.2.11:7727"),
                        ] {
                            view.inputs[key]
                                .update(cx, |input, cx| input.set_value(value, window, cx));
                        }
                    });
                })?;
                assert!(
                    std::iter::from_fn(|| commands.try_recv().ok()).all(|command| !matches!(
                        command,
                        UiCommand::SetSetting { .. } | UiCommand::ProbeServers { .. }
                    ))
                );
                for (button, extended) in [("probe-main", false), ("probe-ex", true)] {
                    cx.update_window(handle, |_, window, cx| {
                        view.update(cx, |view, cx| {
                            view.inputs["network.proxy_port"].update(cx, |input, cx| {
                                input.set_value("invalid-port", window, cx)
                            });
                        });
                        window.click(button, cx);
                    })?;
                    assert!(
                        std::iter::from_fn(|| commands.try_recv().ok()).all(|command| !matches!(
                            command,
                            UiCommand::SetSetting { .. } | UiCommand::ProbeServers { .. }
                        )),
                        "invalid input must prevent both partial submission and probing"
                    );
                    cx.update_window(handle, |_, window, cx| {
                        view.update(cx, |view, cx| {
                            view.inputs["network.proxy_port"]
                                .update(cx, |input, cx| input.set_value("1080", window, cx));
                        });
                        window.click(button, cx);
                    })?;
                    let submitted: Vec<_> =
                        std::iter::from_fn(|| commands.try_recv().ok()).collect();
                    assert!(
                        matches!(submitted.last(), Some(UiCommand::ProbeServers { extended: actual }) if *actual == extended)
                    );
                    // 点击后必须有即时回显：本地提示已受理测速，状态行随即可见。
                    let notice = cx.update(|cx| view.read(cx).probe_notice.clone());
                    assert_eq!(
                        notice.as_deref(),
                        Some(if extended {
                            "正在测速扩展行情…"
                        } else {
                            "正在测速主行情…"
                        }),
                        "{button} must acknowledge the click immediately"
                    );
                    for (key, value) in [
                        ("network.proxy_host", serde_json::json!("127.0.0.1")),
                        ("network.proxy_port", serde_json::json!(1080)),
                        ("tdx.main_server", serde_json::json!("192.0.2.10:7709")),
                        ("tdx.ex_server", serde_json::json!("192.0.2.11:7727")),
                    ] {
                        assert!(submitted[..submitted.len() - 1].iter().any(|command| {
                            matches!(command, UiCommand::SetSetting { key: actual_key, value: actual_value } if actual_key == key && actual_value == &value)
                        }), "{key} must be submitted before {button}");
                    }
                }
                // Input events autosave; no global SaveSettings command is involved.
                cx.update_window(handle, |_, window, cx| {
                    window.click("nav-network", cx);
                    view.update(cx, |view, cx| {
                        let input = &view.inputs["network.proxy_host"];
                        input.update(cx, |input, cx| input.set_value("enter.example", window, cx));
                        input.focus_handle(cx).focus(window, cx);
                    });
                    window.press("enter", cx);
                })?;
                assert!(std::iter::from_fn(|| commands.try_recv().ok()).any(|command|
                    matches!(command, UiCommand::SetSetting { key, value } if key == "network.proxy_host" && value == serde_json::json!("enter.example"))));
                cx.update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.inputs["network.proxy_host"]
                            .update(cx, |input, cx| input.set_value("blur.example", window, cx))
                    });
                    window.click("network.proxy_port", cx);
                })?;
                assert!(std::iter::from_fn(|| commands.try_recv().ok()).any(|command|
                    matches!(command, UiCommand::SetSetting { key, value } if key == "network.proxy_host" && value == serde_json::json!("blur.example"))));
                cx.update_window(handle, |_, window, cx| {
                    window.click("nav-indexes", cx);
                })?;
                while commands.try_recv().is_ok() {}
                cx.update_window(handle, |_, window, cx| {
                    window.click(("index-choice", 0usize), cx);
                })?;
                assert!(
                    matches!(commands.try_recv()?, UiCommand::MutateWatchlist(WatchMutation::SetIndexes(codes)) if codes == ["index"])
                );
                assert!(commands.try_recv().is_err());
                cx.update_window(handle, |_, window, cx| window.click("nav-groups", cx))?;
                while commands.try_recv().is_ok() {}
                use crate::settings::group_control_id as group_id;
                cx.update_window(handle, |_, window, _| {
                    assert!(window.find("groups-save").visible());
                    assert!(window.find("settings-groups-layout").visible());
                    assert!(window.find("settings-group-toolbar").visible());
                    assert!(window.try_find("settings-group-candidates").is_none());
                    assert!(
                        window.find("settings-group-list").bounds().origin.x
                            < window.find("settings-group-members").bounds().origin.x
                    );
                    let first = window.find(group_id("group-ordered-member", "关注", "b"));
                    let second = window.find(group_id("group-ordered-member", "关注", "a"));
                    assert!(first.bounds().origin.y < second.bounds().origin.y);
                })?;
                // 打开、选择和取消都不能写入应用草稿。
                cx.update_window(handle, |_, window, cx| {
                    window.click("group-add-open", cx);
                    assert!(window.has_active_dialog(cx));
                    assert!(window.find("group-add-dialog").visible());
                    assert_eq!(
                        window
                            .find(group_id("group-add-choice", "关注", "a"))
                            .disabled(),
                        Some(true)
                    );
                    window.click(group_id("group-add-choice", "关注", "c"), cx);
                    window.click("group-add-cancel", cx);
                    assert!(!window.has_active_dialog(cx));
                })?;
                assert!(commands.try_recv().is_err());
                // 点击顺序为 c、b，提交仍按自选顺序 b、c，整批仅一条命令。
                cx.update_window(handle, |_, window, cx| {
                    window.click(group_id("group-select", "长线", ""), cx);
                    window.click("group-add-open", cx);
                    assert_eq!(
                        window
                            .find(group_id("group-add-choice", "长线", "c"))
                            .checked(),
                        Some(false)
                    );
                    window.click(group_id("group-add-choice", "长线", "c"), cx);
                    window.click(group_id("group-add-choice", "长线", "b"), cx);
                })?;
                assert!(commands.try_recv().is_err());
                cx.update_window(handle, |_, window, cx| {
                    window.click("group-add-confirm", cx)
                })?;
                assert!(
                    matches!(commands.try_recv()?, UiCommand::MutateWatchlist(WatchMutation::SetGroupMembers {
                    group, codes, checked: true,
                }) if group == "长线" && codes == ["b", "c"])
                );
                assert!(commands.try_recv().is_err());
                cx.update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        let mut next = (*view.snapshot).clone();
                        next.settings.groups[1].codes = vec!["a".into(), "b".into(), "c".into()];
                        view.set_snapshot(Arc::new(next), cx);
                    });
                    window.render_frame(cx);
                    window.click(group_id("group-member-select", "长线", "a"), cx);
                    window.click(group_id("group-member-select", "长线", "c"), cx);
                    window.click("group-members-remove-selected", cx);
                })?;
                assert!(
                    matches!(commands.try_recv()?, UiCommand::MutateWatchlist(WatchMutation::SetGroupMembers {
                    group, codes, checked: false,
                }) if group == "长线" && codes == ["a", "c"])
                );
                assert!(commands.try_recv().is_err());
                cx.update_window(handle, |_, window, cx| {
                    window.click(group_id("group-select", "关注", ""), cx);
                    window.click(group_id("member-up", "关注", "a"), cx);
                })?;
                assert!(
                    matches!(commands.try_recv()?, UiCommand::MutateWatchlist(WatchMutation::MoveGroupMember {
                    group, code, delta: -1,
                }) if group == "关注" && code == "a")
                );
                assert!(commands.try_recv().is_err());
                cx.update_window(handle, |_, window, cx| {
                    window.click(group_id("member-top", "关注", "a"), cx);
                })?;
                assert!(matches!(
                    commands.try_recv()?,
                    UiCommand::MutateWatchlist(WatchMutation::MoveGroupMember {
                        group,
                        code,
                        delta: i32::MIN,
                    }) if group == "关注" && code == "a"
                ));
                cx.update_window(handle, |_, window, cx| {
                    window.click(group_id("member-bottom", "关注", "b"), cx);
                })?;
                assert!(matches!(
                    commands.try_recv()?,
                    UiCommand::MutateWatchlist(WatchMutation::MoveGroupMember {
                        group,
                        code,
                        delta: i32::MAX,
                    }) if group == "关注" && code == "b"
                ));
                assert!(commands.try_recv().is_err());
                cx.update_window(handle, |_, window, cx| {
                    window.click(group_id("group-remove", "关注", ""), cx);
                    assert!(window.find("group-delete-confirm").visible());
                    window.click("group-delete-cancel", cx);
                    window.click(group_id("group-select", "所有", ""), cx);
                    for id in [
                        "group-add-open",
                        "group-members-remove-selected",
                        "group-members-select-visible",
                    ] {
                        assert_eq!(window.find(id).disabled(), Some(true));
                        window.click(id, cx);
                    }
                    assert_eq!(
                        window
                            .find(group_id("group-member-select", "所有", "a"))
                            .disabled(),
                        Some(true)
                    );
                    assert!(
                        window
                            .try_find(group_id("member-up", "所有", "a"))
                            .is_none()
                    );
                    assert!(
                        window
                            .try_find(group_id("member-remove", "所有", "a"))
                            .is_none()
                    );
                    assert!(window.find("settings-group-automatic").visible());
                    window.click(group_id("group-select", "关注", ""), cx);
                    view.update(cx, |view, cx| {
                        view.inputs["network.proxy_port"]
                            .update(cx, |input, cx| input.set_value("invalid-port", window, cx));
                        view.ensure_input("cost:a", "invalid-cost", false, window, cx);
                    });
                    window.click("groups-save", cx);
                })?;
                // Group save is independent of invalid ordinary and cost inputs.
                assert!(matches!(commands.try_recv()?, UiCommand::SaveWatchlist));
                assert!(commands.try_recv().is_err());
                cx.update_window(handle, |_, window, cx| {
                    window.click("nav-watchlist", cx);
                    assert!(window.find("watch-save").visible());
                    view.update(cx, |view, cx| {
                        view.inputs["group-name:关注"]
                            .update(cx, |input, cx| input.set_value("", window, cx))
                    });
                    window.click("window-close", cx);
                })?;
                assert!(
                    commands.try_recv().is_err(),
                    "invalid ordinary input blocks close without partial commands"
                );
                for entry in [0, 2] {
                    cx.update_window(handle, |_, window, cx| {
                        view.update(cx, |view, cx| {
                            view.inputs["network.proxy_port"]
                                .update(cx, |input, cx| input.set_value("1080", window, cx));
                            view.inputs["network.proxy_host"].update(cx, |input, cx| {
                                input.set_value("close.example", window, cx)
                            });
                            let mut next = (*view.snapshot).clone();
                            next.floating_style.right_click_close = true;
                            view.set_snapshot(Arc::new(next), cx);
                        });
                        match entry {
                            0 => window.click("window-close", cx),
                            // The system callback uses this method without a Window context.
                            _ => view.update(cx, |view, cx| view.request_close(cx)),
                        }
                    })?;
                    let emitted: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
                    assert!(matches!(emitted.last(), Some(UiCommand::CloseSettings)));
                    assert!(
                        emitted[..emitted.len() - 1]
                            .iter()
                            .all(|command| matches!(command, UiCommand::SetSetting { .. }))
                    );
                    assert!(emitted.iter().any(|command| matches!(command, UiCommand::SetSetting { key, value }
                        if key == "network.proxy_host" && value == &serde_json::json!("close.example"))));
                }
                cx.update_window(handle, |_, window, cx| {
                    window.right_click("nav-watchlist", cx);
                })?;
                assert!(
                    commands.try_recv().is_err(),
                    "right-click must not close settings"
                );
                cx.update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        let mut next = (*view.snapshot).clone();
                        next.settings.status = "几何已保存".into();
                        view.set_snapshot(Arc::new(next), cx);
                    });
                    window.render_frame(cx);
                    assert!(window.notifications(cx).is_empty());
                })?;
                for (sequence, is_error, count) in [(1, false, 1), (1, false, 1), (2, true, 2)] {
                    cx.update_window(handle, |_, window, cx| {
                        view.update(cx, |view, cx| {
                            let mut next = (*view.snapshot).clone();
                            next.settings.notice = Some(SettingsNotice {
                                sequence,
                                message: if is_error {
                                    "保存失败"
                                } else {
                                    "已保存"
                                }
                                .into(),
                                is_error,
                            });
                            view.set_snapshot(Arc::new(next), cx);
                        });
                        window.render_frame(cx);
                        window.render_frame(cx);
                        assert_eq!(window.notifications(cx).len(), count);
                        for toast in window.find_all("notification") {
                            assert!(
                                (toast.bounds().center().x - window.bounds().size.width / 2.).abs()
                                    < px(2.)
                            );
                            assert!(toast.bounds().origin.y > window.bounds().size.height / 2.);
                        }
                    })?;
                }
            }
            WindowKind::Market if filename == "market.png" => {
                cx.update_window(handle, |_, window, cx| {
                    window.click(("rank-open", 0usize), cx)
                })?;
                assert!(std::iter::from_fn(||commands.try_recv().ok()).any(|command|matches!(command,UiCommand::OpenConstituents{code,..} if code=="tdx:main:1:881156")));
                cx.update_window(handle, |_, window, cx| {
                    window.click(("market-tab", 1usize), cx)
                })?;
                cx.run_until_parked();
                cx.update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.market_tab = 2;
                        view.sort_column = 2;
                        view.sort_desc = false;
                        cx.notify();
                    });
                    window.render_frame(cx);
                    assert!(window.find("limit-up-scroll").visible());
                    window.click(("limit-up-scroll", 0usize), cx);
                    window.click(("market-tab", 3usize), cx);
                    window.render_frame(cx);
                    assert!(window.find("limit-down-scroll").visible());
                    window.click(("limit-down-scroll", 0usize), cx);
                    assert_eq!(view.read(cx).market_tab, 3);
                    assert_eq!(view.read(cx).sort_column, 2);
                    assert!(!view.read(cx).sort_desc);
                })?;
                let pool_commands: Vec<_> =
                    std::iter::from_fn(|| commands.try_recv().ok()).collect();
                for expected in ["tdx:main:1:600519", "tdx:main:0:000001"] {
                    assert!(pool_commands.iter().any(|command| matches!(command,
                        UiCommand::OpenChart { code, hover: false, .. } if code == expected)));
                }
                cx.update_window(handle, |_, window, cx| {
                    window.click(("market-index", 2usize), cx);
                    window.click(("market-index", 12usize), cx);
                    window.click(("rank-tab", 1usize), cx);
                    assert!(window.find(("rank-sort", 2usize)).visible());
                    window.click(("rank-sort", 3usize), cx);
                    assert_eq!(view.read(cx).sort_column, 3);
                    window.click(("rank-tab", 2usize), cx);
                    assert!(window.find(("heat-watch", 0usize)).visible());
                    window.click(("heat-open", 0usize), cx);
                    window.click(("heat-watch", 0usize), cx);
                    window.click(("rank-tab", 3usize), cx);
                    assert!(window.find(("heat-card", 0usize)).visible());
                    assert!(window.find("market-share").visible());
                    assert!(view.read(cx).refresh_spin.is_none());
                    window.click("window-refresh", cx);
                    window.click("window-refresh", cx);
                    // 请求先于 loading 快照抵达时，后续 UI tick 不应清掉动画。
                    assert!(view.read(cx).refresh_spin.is_some());
                    assert!(!view.read(cx).refresh_spin_loading_seen);
                    window.click("window-close", cx);
                })?;
                let emitted: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
                for expected in ["tdx:main:0:399006", "tdx:ex:17:BZ00W", "tdx:main:1:600519"] {
                    assert!(emitted.iter().any(|command| matches!(command,
                        UiCommand::OpenChart { code, hover: false, .. } if code == expected)));
                }
                assert!(emitted.iter().any(|command| matches!(command,
                    UiCommand::MutateWatchlist(WatchMutation::Remove(code)) if code == "tdx:main:1:600519")));
                assert!(
                    emitted
                        .iter()
                        .any(|command| matches!(command, UiCommand::Refresh))
                );
                assert!(emitted.iter().any(|command| matches!(
                    command,
                    UiCommand::SetWindowVisible {
                        window: WindowKind::Market,
                        visible: false
                    }
                )));
                for tab in [2usize, 3] {
                    cx.update_window(handle, |_, window, cx| {
                        window.click(("rank-tab", tab), cx);
                        view.update(cx, |view, cx| {
                            let mut next = (*view.snapshot).clone();
                            next.rows.clear(); // 非自选热度条目仍携带 API 名称。
                            next.visibility.chart = false;
                            next.visibility.hover_chart = false;
                            view.set_snapshot(Arc::new(next), cx);
                        });
                        window.render_frame(cx);
                    })?;
                    while commands.try_recv().is_ok() {}
                    for target in ["heat-name", "heat-code"] {
                        cx.update_window(handle, |_, window, cx| {
                            window.hover((target, 0usize), cx);
                            view.update(cx, |view, _| {
                                assert_eq!(view.hover_code.as_deref(), Some("tdx:main:1:600519"));
                                view.hover_at =
                                    Some(Instant::now() - std::time::Duration::from_secs(20));
                                view.hover_tick();
                            });
                        })?;
                        assert!(matches!(commands.try_recv()?, UiCommand::OpenHoverChart {
                            code, name, source: WindowKind::Market
                        } if code == "tdx:main:1:600519" && name == "贵州茅台"));
                        cx.update_window(handle, |_, window, cx| {
                            window.hover(("heat-watch", 0usize), cx);
                            assert!(view.read(cx).hover_code.is_none());
                        })?;
                        assert!(matches!(
                            commands.try_recv()?,
                            UiCommand::CloseHoverChart {
                                source: WindowKind::Market
                            }
                        ));
                    }
                    cx.update_window(handle, |_, window, cx| {
                        window.hover(("heat-name", 0usize), cx);
                        window.click(("rank-tab", 0usize), cx);
                        assert!(view.read(cx).hover_code.is_none());
                    })?;
                    while commands.try_recv().is_ok() {}
                }
            }
            WindowKind::Constituents => {
                cx.update_window(handle, |_, window, cx| {
                    window.hover("constituent-name", cx);
                    view.update(cx, |view, _| {
                        view.hover_at = Some(Instant::now() - std::time::Duration::from_secs(20));
                        view.hover_tick();
                    });
                })?;
                assert!(matches!(commands.try_recv()?, UiCommand::OpenHoverChart {
                    code, name, source: WindowKind::Constituents
                } if code == "tdx:main:1:881156" && name == "半导体"));
                cx.update_window(handle, |_, window, cx| window.click("window-refresh", cx))?;
                assert!(
                    std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
                        command,
                        UiCommand::OpenConstituents { code, .. } if code == "tdx:main:1:881156"
                    ))
                );
            }
            WindowKind::Chart => {
                cx.update_window(handle, |_, window, cx| {
                    window.click(("chart-period", 2usize), cx)
                })?;
                assert!(
                    std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
                        command,
                        UiCommand::SetChartPeriod {
                            period: ChartPeriod::FiveDay,
                            hover: false
                        }
                    ))
                );
                cx.update_window(handle, |_, window, cx| {
                    window.click(("chart-period", 3usize), cx)
                })?;
                assert!(
                    std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
                        command,
                        UiCommand::SetChartPeriod {
                            period: ChartPeriod::Week,
                            hover: false
                        }
                    ))
                );
            }
            _ => {}
        }
        println!("Verified {:?} control events", kind);
    }

    // A translucent child exposes an opaque plugin background immediately.
    // Use the same native surface for the Settings control to isolate Root styling.
    struct RootAlphaProbe;
    impl Render for RootAlphaProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().bg(rgba(0x18233166))
        }
    }
    for (kind, filename, expected_alpha) in [
        (WindowKind::Floating, "root-floating-alpha.png", 102_u8),
        (WindowKind::HoverChart, "root-hover-alpha.png", 102),
        (WindowKind::Settings, "root-settings-opaque.png", 255),
    ] {
        if !filter.is_empty() && !filename.starts_with(&filter) {
            continue;
        }
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(AppAssets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            cx.set_reduce_motion(true);
        });
        let pending = cx.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(640.), px(400.)),
                    ))),
                    window_background: WindowBackgroundAppearance::Transparent,
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                |_, cx| cx.new(|_| RootAlphaProbe),
            )
        });
        cx.run_until_parked();
        let (handle, view) = ready(pending)?;
        cx.update_window(handle, |_, window, cx| {
            crate::windows::configure_root_background(kind, window, cx);
            assert_eq!(
                gpui_kit::base::Root::read(window, cx).view().entity_id(),
                view.entity_id(),
                "{filename}: Root must directly host application content"
            );
            window.render_frame(cx);
        })?;
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))?;
        let image = cx.capture_screenshot(handle)?;
        let alpha = image.get_pixel(image.width() / 2, image.height() / 2)[3];
        anyhow::ensure!(
            alpha.abs_diff(expected_alpha) <= 1,
            "{filename}: expected alpha {expected_alpha}, got {alpha}"
        );
        image.save(output.join(filename))?;
        cx.update_window(handle, |_, window, cx| {
            window.open_dialog(cx, |dialog, _, _| dialog.title("透明 Root 验收"));
            window.push_notification(
                component::notification::Notification::new()
                    .message("透明 Root 通知")
                    .autohide(false),
                cx,
            );
        })?;
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("dialog").visible());
            assert!(window.find("notification").visible());
        })?;
        println!("Verified {filename}: alpha, single Root, dialog and notification");
    }
    Ok(())
}

#[cfg(feature = "visual-tests")]
fn fixture_quote(
    code: &str,
    name: &str,
    price: f64,
    pct: f64,
    is_index: bool,
) -> mystocks_application::ui::QuoteRow {
    use mystocks_application::ui::*;
    let mut cells = vec![Cell::default(); 10];
    cells[0].text = code.rsplit(':').next().unwrap_or(code).into();
    cells[1].text = name.into();
    let tone = if pct > 0. {
        Tone::Up
    } else if pct < 0. {
        Tone::Down
    } else {
        Tone::Neutral
    };
    cells[2] = Cell {
        text: format!("{price:.3}"),
        tone,
        value: Some(price),
    };
    cells[3] = Cell {
        text: format!("{pct:+.2}%"),
        tone,
        value: Some(pct),
    };
    cells[4] = Cell {
        text: format!("{:+.2}", price - price / (1. + pct / 100.)),
        tone,
        value: Some(price - price / (1. + pct / 100.)),
    };
    cells[9] = Cell {
        text: if is_index {
            String::new()
        } else {
            "+0.12%".into()
        },
        tone: Tone::Up,
        value: Some(0.12),
    };
    QuoteRow {
        code: code.into(),
        name: name.into(),
        cells,
        is_index,
        flash: false,
    }
}
