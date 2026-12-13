//! 市场总览与成分窗口。列表操作只发送应用命令，数据来自可订阅快照。
//! 大盘沿用 Qt 的等宽双栏和固定底部指数区。
use crate::{AppView, charts, components::*};
use chrono::Timelike as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{button::*, *},
    *,
};
use mystocks_application::ui::WindowKind;
use mystocks_application::ui::*;
use std::time::Instant;

/// 旧版大盘底部指数区固定 7 列 × 2 行。
const MARKET_INDEX_COLUMNS: usize = 7;
const MARKET_INDEX_COUNT: usize = MARKET_INDEX_COLUMNS * 2;
const MARKET_INDEX_HEIGHT: f32 = 142.;
/// UI 槽位沿用旧版顺序；数据源缺项不能把后面的指数前移。
const MARKET_INDEXES: [(&str, &str); 13] = [
    ("tdx:main:1:000001", "上证指数"),
    ("tdx:main:0:399001", "深证成指"),
    ("tdx:main:0:399006", "创业板指"),
    ("tdx:main:1:000680", "科创综指"),
    ("tdx:ex:27:HSI", "恒生指数"),
    ("tdx:ex:27:HZ5017", "恒生科技"),
    ("tdx:ex:10:USDCNH", "美元/人民币"),
    ("tdx:ex:12:A_IXIC", "纳斯达克综合"),
    ("tdx:ex:74:DJIA", "道琼斯BuyWrite"),
    ("tdx:main:1:880003", "平均股价"),
    ("tdx:ex:30:AUL8", "黄金主连"),
    ("tdx:ex:12:CNY0", "富时A50期指连续"),
    ("tdx:ex:17:BZ00W", "布油金融主连"),
];
const MARKET_BOARD_ROW_HEIGHT: f32 = 22.;
const MARKET_HEAT_CARD_HEIGHT: f32 = 50.;

fn market_panel() -> Div {
    div()
        .v_flex()
        .min_w_0()
        .min_h_0()
        .p(px(12.))
        .gap(px(8.))
        .rounded_lg()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
}

/// content 上下边距 16，标题至正文 36，底部间距 14。
fn market_body_height(height: f32) -> f32 {
    (height - 32. - 36. - 14. - MARKET_INDEX_HEIGHT).max(340.)
}
/// 旧版涨停/跌停使用独立强调色，不跟随普通涨跌色。
const LIMIT_UP: u32 = 0xbb07ae;
const LIMIT_DOWN: u32 = 0xfc7d02;

impl AppView {
    pub(crate) fn render_market(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let market = self.snapshot.market.clone();
        let summary = &market.summary;
        let height: f32 = window.bounds().size.height.into();
        let width: f32 = window.bounds().size.width.into();
        let column_width = (width - 36. - 18.) / 2.;
        let body_height = market_body_height(height);
        let summary_height = (body_height * 0.39).clamp(128., body_height - 106.);
        let left = div()
            .id("market-left")
            .test_support()
            .v_flex()
            .w(px(column_width))
            .flex_shrink_0()
            .min_w_0()
            .min_h_0()
            .gap(px(10.))
            .h_full()
            .child(market_summary_card(
                summary,
                market.timeline.last().map(|point| point.timestamp),
                summary_height,
                cx,
            ))
            .child(self.breadth_card(&market, cx));
        let drag = cx.listener(|_: &mut AppView, _: &MouseDownEvent, window, _| {
            crate::windows::start_window_drag(window)
        });
        base()
            .relative()
            .px(px(18.))
            .py(px(16.))
            .child(
                div()
                    .id("market-header")
                    .test_support()
                    .relative()
                    .h(px(28.))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("market-title")
                            .test_support()
                            .size_full()
                            .h_flex()
                            .items_center()
                            .justify_center()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_base()
                            .on_mouse_down(MouseButton::Left, drag)
                            .child("大盘行情"),
                    )
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .h_full()
                            .h_flex()
                            .occlude()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                Button::new("window-refresh")
                                    .small()
                                    .ghost()
                                    .child(
                                        // 手动刷新期间图标持续旋转（每圈 900ms），
                                        // 行情返回后停在原位。
                                        svg()
                                            .path(gpui_kit::assets::IconName::RefreshCw.path())
                                            .size(px(12.))
                                            .text_color(rgb(0xffffff))
                                            .with_transformation(gpui_kit::Transformation::rotate(
                                                gpui_kit::radians(self.refresh_spin.map_or(
                                                    0.,
                                                    |started| {
                                                        started.elapsed().as_secs_f32()
                                                            * std::f32::consts::TAU
                                                            / 0.9
                                                    },
                                                )),
                                            )),
                                    )
                                    .tooltip("刷新")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_spin = Some(Instant::now());
                                        send(&this.bridge, UiCommand::Refresh);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("market-updated")
                                    .test_support()
                                    .max_w(px(190.))
                                    .truncate()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(format!("更新于 {}", market_text(&summary.updated_at))),
                            )
                            .child(crate::components::close_button(
                                "window-close",
                                &self.bridge,
                                WindowKind::Market,
                            )),
                    ),
            )
            .child(div().h(px(8.)).flex_shrink_0())
            .child(
                div()
                    .id("market-body")
                    .test_support()
                    .h_flex()
                    .h(px(body_height))
                    .flex_shrink_0()
                    .min_h_0()
                    .items_stretch()
                    .gap(px(18.))
                    .child(left)
                    .child(self.ranking_card(&market, body_height, column_width, cx)),
            )
            .child(div().h(px(14.)).flex_shrink_0())
            .child(market_index_cards(&market, &self.bridge))
            .when(market.error.is_some(), |this| {
                // 不挤占固定网格；错误提示浮在标题下方。
                this.child(
                    div()
                        .absolute()
                        .top(px(44.))
                        .left(px(18.))
                        .text_xs()
                        .text_color(rgb(0xe5b667))
                        .child(market.error.clone().unwrap_or_default()),
                )
            })
    }

    /// 旧版左栏下方卡片：趋势 / 分布 / 涨跌停池共用一个面板。
    fn breadth_card(
        &mut self,
        market: &MarketView,
        cx: &mut Context<Self>,
    ) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
        let tabs = ["趋势", "分布", "涨跌停池"];
        let mut card = market_panel()
            .id("market-breadth")
            .test_support()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(tabs.iter().enumerate().map(|(index, label)| {
                        Button::new(("market-tab", index))
                            .label(*label)
                            .small()
                            .when(self.market_tab == index, |button| button.primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.market_tab = index;
                                cx.notify();
                            }))
                    })),
            );
        card = match self.market_tab {
            0 => {
                // 图例在画布外，只对应画布中的三条曲线。悬停时图例切到鼠标所在
                // 那一分钟，移开后回到最新采样，避免与画布内读数不一致。
                let hovered = self
                    .breadth_hover
                    .and_then(|timestamp| {
                        market
                            .timeline
                            .iter()
                            .min_by_key(|point| (point.timestamp - timestamp).abs())
                    })
                    .filter(|point| point.up.is_some() || point.down.is_some());
                let shown = hovered.or(market.timeline.last());
                let has_trend = market
                    .timeline
                    .iter()
                    .any(|point| point.up.is_some() || point.down.is_some());
                let has_flat = market.timeline.iter().any(|point| point.flat.is_some());
                let caption = self
                    .breadth_hover
                    .and_then(|timestamp| {
                        chrono::DateTime::from_timestamp_millis(timestamp)
                            .map(|time| time.with_timezone(&mystocks_domain::china_offset()))
                    })
                    .map(|time| format!("{}", time.format("%H:%M")))
                    .unwrap_or_else(|| "最新".into());
                card.child(
                    div()
                        .h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .text_xs()
                        .child(div().text_color(rgb(MUTED)).child(caption))
                        .child(div().text_color(rgb(UP)).child(format!(
                            "● 上涨 {} 家",
                            count(shown.and_then(|point| point.up))
                        )))
                        .when(has_flat, |this| {
                            this.child(div().text_color(rgb(MUTED)).child(format!(
                                "● 平盘 {} 家",
                                count(shown.and_then(|point| point.flat))
                            )))
                        })
                        .child(div().text_color(rgb(DOWN)).child(format!(
                            "● 下跌 {} 家",
                            count(shown.and_then(|point| point.down))
                        ))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .when(!has_trend, |this| {
                            this.child(empty_state("暂无趋势数据", "等待市场涨跌家数采样", cx))
                        })
                        .when(has_trend, |this| {
                            // 画布只回调时间戳，状态写入由本视图的监听器完成。
                            let apply = cx.listener(|this, timestamp: &Option<i64>, _, cx| {
                                if this.breadth_hover != *timestamp {
                                    this.breadth_hover = *timestamp;
                                    cx.notify();
                                }
                            });
                            let clear = cx.listener(|this, _: &Option<i64>, _, cx| {
                                if this.breadth_hover.is_some() {
                                    this.breadth_hover = None;
                                    cx.notify();
                                }
                            });
                            this.child(charts::breadth_canvas(
                                market.timeline.clone(),
                                self.breadth_hover,
                                apply,
                                clear,
                            ))
                        }),
                )
            }
            1 => {
                // 旧版为纵向柱状分布；无数据时由画布自身给出提示。
                card.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(charts::distribution_canvas(market.distribution.clone())),
                )
            }
            _ => {
                // 涨跌停池：顶部是当日汇总（家数 / 曾开板 / 上一交易日），
                // 下面是涨停、跌停两列表格，各自滚动。
                let bridge = self.bridge.clone();
                let summary = market.limit_pool_summary;
                card.child(
                    // 汇总用两行两段：涨停侧（家数/炸板/昨日）与跌停侧，避免六段
                    // 文字在约 250px 宽的卡片里各自换行。
                    div()
                        .id("limit-pool-summary")
                        .test_support()
                        .v_flex()
                        .flex_shrink_0()
                        .gap_1()
                        .pb_1()
                        .text_xs()
                        .child(
                            div()
                                .h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .text_color(rgb(LIMIT_UP))
                                        .child(format!("涨停 {}", count(summary.up))),
                                )
                                .child(
                                    div()
                                        .text_color(rgb(MUTED))
                                        .child(format!("炸板 {}", count(summary.up_open))),
                                )
                                .child(
                                    div()
                                        .text_color(rgb(MUTED))
                                        .child(format!("昨 {} 家", count(summary.up_previous))),
                                ),
                        )
                        .child(
                            div()
                                .h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .text_color(rgb(LIMIT_DOWN))
                                        .child(format!("跌停 {}", count(summary.down))),
                                )
                                .child(
                                    div()
                                        .text_color(rgb(MUTED))
                                        .child(format!("开板 {}", count(summary.down_open))),
                                )
                                .child(
                                    div()
                                        .text_color(rgb(MUTED))
                                        .child(format!("昨 {} 家", count(summary.down_previous))),
                                ),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .flex_1()
                        .min_h_0()
                        .gap_3()
                        .overflow_hidden()
                        .child(limit_pool_column(
                            "limit-up-scroll",
                            "涨停",
                            LIMIT_UP,
                            count(market.summary.limit_up),
                            &market.limit_up,
                            &bridge,
                        ))
                        .child(limit_pool_column(
                            "limit-down-scroll",
                            "跌停",
                            LIMIT_DOWN,
                            count(market.summary.limit_down),
                            &market.limit_down,
                            &bridge,
                        )),
                )
            }
        };
        card
    }
    /// 旧版右栏：行业 / 概念 / 小时人气 / 今日人气排行。
    fn ranking_card(
        &mut self,
        market: &MarketView,
        body_height: f32,
        column_width: f32,
        cx: &mut Context<Self>,
    ) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
        let rank_tabs = ["热门板块", "热门概念", "1小时热度", "24小时热度"];
        let ranked = match self.rank_tab {
            0 => market.sectors.clone(),
            1 => market.concepts.clone(),
            2 => market.hot_hour.clone(),
            _ => market.hot_day.clone(),
        };
        let list = if self.rank_tab >= 2 {
            self.heat_cards(ranked, cx)
        } else {
            // 榜单为空时把该部分具体的失败原因带到空状态里，便于定位网络问题。
            let error = if self.rank_tab == 0 {
                market.sectors_error.as_deref()
            } else {
                market.concepts_error.as_deref()
            };
            self.ranked_list(ranked, false, error, cx)
        };
        market_panel()
            .id("market-ranking")
            .test_support()
            .w(px(column_width))
            .flex_shrink_0()
            .min_w_0()
            .min_h_0()
            .when(body_height > 0., |this| this.h(px(body_height)))
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_1()
                    .children(rank_tabs.iter().enumerate().map(|(index, label)| {
                        Button::new(("rank-tab", index))
                            .label(*label)
                            .small()
                            .when(self.rank_tab == index, |button| button.primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.rank_tab != index {
                                    this.close_preview();
                                }
                                this.rank_tab = index;
                                cx.notify();
                            }))
                    })),
            )
            .child(list)
    }

    fn heat_cards(&mut self, mut rows: Vec<RankedRow>, cx: &mut Context<Self>) -> Div {
        sort_market_rows(
            &mut rows,
            MarketColumn::for_view(false, self.rank_tab),
            self.sort_column,
            self.sort_desc,
        );
        div().v_flex().flex_1().min_h_0().child(
            div()
                .id("heat-scroll")
                .v_flex()
                .gap(px(6.))
                .flex_1()
                .min_h_0()
                .h_full()
                .overflow_y_scroll()
                .on_scroll(cx.listener(|this, _, _, _| {
                    if this.hover_code.is_some() {
                        this.close_preview();
                    }
                }))
                .when(rows.is_empty(), |this| {
                    this.child(empty_state("暂无热度排行", "等待服务端返回热度数据", cx))
                })
                .children(rows.iter().enumerate().map(|(index, row)| {
                    let bridge = self.bridge.clone();
                    let code = row.code.clone();
                    let name = row.name.clone();
                    let mutation = if row.watched {
                        WatchMutation::Remove(row.code.clone())
                    } else {
                        WatchMutation::Add(WatchEntry {
                            code: row.code.clone(),
                            name: row.name.clone(),
                            cost: None,
                        })
                    };
                    div()
                        .id(("heat-card", index))
                        .test_support()
                        .h_flex()
                        .h(px(MARKET_HEAT_CARD_HEIGHT))
                        .flex_shrink_0()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .child(
                            div()
                                .id(("heat-open", index))
                                .v_flex()
                                .flex_1()
                                .min_w_0()
                                .cursor_pointer()
                                .child(
                                    div()
                                        .h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .id(("heat-name", index))
                                                .on_hover(cx.listener({
                                                    let code = row.code.clone();
                                                    let name = row.name.clone();
                                                    move |this, hovered, _, _| {
                                                        this.preview_hover(&code, &name, *hovered)
                                                    }
                                                }))
                                                .test_support()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(market_text(&row.name)),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(price_color(row.pct))
                                                .child(percent(row.pct)),
                                        ),
                                )
                                .child(
                                    div()
                                        .h_flex()
                                        .gap_2()
                                        .text_xs()
                                        .text_color(rgb(MUTED))
                                        .child(
                                            div()
                                                .id(("heat-code", index))
                                                .on_hover(cx.listener({
                                                    let code = row.code.clone();
                                                    let name = row.name.clone();
                                                    move |this, hovered, _, _| {
                                                        this.preview_hover(&code, &name, *hovered)
                                                    }
                                                }))
                                                .test_support()
                                                .child(market_code(&row.code)),
                                        )
                                        .child(format!("{} 热度", MarketColumn::Heat.text(row)))
                                        .when(!row.tags.is_empty(), |this| {
                                            this.child(
                                                div()
                                                    .id(("heat-tags", index))
                                                    .test_support()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(row.tags.join(" · ")),
                                            )
                                        }),
                                )
                                .on_click(move |_, _, _| {
                                    send(
                                        &bridge,
                                        UiCommand::OpenChart {
                                            code: code.clone(),
                                            name: name.clone(),
                                            period: ChartPeriod::Timeline,
                                            hover: false,
                                        },
                                    )
                                })
                                .test_support(),
                        )
                        .child(
                            action_button(
                                ("heat-watch", index),
                                if row.watched { "−" } else { "+" },
                                &self.bridge,
                                UiCommand::MutateWatchlist(mutation),
                            )
                            .ghost()
                            .xsmall(),
                        )
                })),
        )
    }

    pub(crate) fn render_constituents(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Div {
        let view = self.snapshot.constituents.clone();
        let drag = cx.listener(|_: &mut AppView, _: &MouseDownEvent, window, _| {
            crate::windows::start_window_drag(window)
        });
        let chart = UiCommand::OpenChart {
            code: view.code.clone(),
            name: view.name.clone(),
            period: ChartPeriod::Timeline,
            hover: false,
        };
        let refresh = UiCommand::OpenConstituents {
            code: view.code.clone(),
            name: view.name.clone(),
        };
        // 通用 window_header 的“刷新”不拉取成分；这里复用同样的组件，但明确发送成分命令。
        base()
            .child(
                div()
                    .h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .on_mouse_down(MouseButton::Left, drag)
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(market_text(&view.name)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(if view.loading {
                                        "正在刷新成分行情…".to_string()
                                    } else {
                                        format!(
                                            "{} 个已返回成分 · 点击证券查看走势",
                                            view.rows.len()
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(action_button(
                                "board-chart",
                                "查看板块走势",
                                &self.bridge,
                                chart,
                            ))
                            .child(action_button(
                                "window-refresh",
                                "刷新成分",
                                &self.bridge,
                                refresh,
                            ))
                            .child(action_button(
                                "window-settings",
                                "设置",
                                &self.bridge,
                                UiCommand::SetWindowVisible {
                                    window: WindowKind::Settings,
                                    visible: true,
                                },
                            ))
                            .child(crate::components::close_button(
                                "window-close",
                                &self.bridge,
                                WindowKind::Constituents,
                            )),
                    ),
            )
            .child(
                div()
                    .v_flex()
                    .p_4()
                    .gap_3()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("金额列按元换算为万 / 亿 / 万亿；缺失数据为 —，排序时始终置后"),
                    )
                    .child(self.ranked_list(view.rows, true, None, cx))
                    .when(view.error.is_some(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(rgb(UP))
                                .child(view.error.clone().unwrap_or_default()),
                        )
                    }),
            )
    }

    fn ranked_list(
        &mut self,
        mut rows: Vec<RankedRow>,
        detailed: bool,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let columns = MarketColumn::for_view(detailed, self.rank_tab);
        sort_market_rows(&mut rows, columns, self.sort_column, self.sort_desc);
        let mut headers = div()
            .h_flex()
            .items_center()
            .gap_1()
            .h(px(MARKET_BOARD_ROW_HEIGHT))
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("名称"),
            );
        for &column in columns {
            let id = column.id();
            let label = if self.sort_column == id {
                format!(
                    "{} {}",
                    column.label(),
                    if self.sort_desc { "↓" } else { "↑" }
                )
            } else {
                column.label().to_string()
            };
            headers = headers.child(
                div()
                    .w(px(column.width()))
                    .flex_shrink_0()
                    .h_flex()
                    .justify_end()
                    .child(
                        Button::new(("rank-sort", id))
                            .label(label)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.sort_column == id {
                                    this.sort_desc = !this.sort_desc;
                                } else {
                                    this.sort_column = id;
                                    this.sort_desc = true;
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap(px(6.))
            .child(headers)
            .child(
                div()
                    .id(if detailed {
                        "members-scroll"
                    } else {
                        "rank-scroll"
                    })
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(rows.is_empty(), |this| {
                        this.child(empty_state(
                            if detailed {
                                "暂无成分行情"
                            } else {
                                "暂无排行"
                            },
                            match (detailed, error) {
                                (true, _) => "可使用右上方“刷新成分”重新加载",
                                (false, Some(error)) => error,
                                (false, None) => "等待服务端返回所选排行",
                            },
                            cx,
                        ))
                    })
                    .children(rows.iter().enumerate().map(|(index, row)| {
                        let bridge = self.bridge.clone();
                        let code = row.code.clone();
                        let name = row.name.clone();
                        let board = row.board;
                        let mut cells = div().h_flex().gap_1().items_center().size_full().child(
                            div()
                                .id(("rank-open", index))
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .cursor_pointer()
                                .h_flex()
                                .items_center()
                                .h_full()
                                .child(div().truncate().text_xs().child(market_text(&row.name)))
                                .on_click(move |_, _, _| {
                                    send(
                                        &bridge,
                                        if board {
                                            UiCommand::OpenConstituents {
                                                code: code.clone(),
                                                name: name.clone(),
                                            }
                                        } else {
                                            UiCommand::OpenChart {
                                                code: code.clone(),
                                                name: name.clone(),
                                                period: ChartPeriod::Timeline,
                                                hover: false,
                                            }
                                        },
                                    )
                                })
                                .test_support(),
                        );
                        for &column in columns {
                            let color = match column {
                                MarketColumn::Pct
                                | MarketColumn::YearPct
                                | MarketColumn::NetInflow => price_color(column.value(row)),
                                MarketColumn::Price => price_color(row.pct),
                                _ => rgb(TEXT).into(),
                            };
                            cells = cells.child(
                                div()
                                    .w(px(column.width()))
                                    .flex_shrink_0()
                                    .text_right()
                                    .text_xs()
                                    .text_color(color)
                                    .child(column.text(row)),
                            );
                        }
                        div()
                            .id(("rank-row", index))
                            .test_support()
                            .h(px(MARKET_BOARD_ROW_HEIGHT))
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .child(cells)
                    })),
            )
    }
}

/// 排序 ID 保留原有 1=涨幅、2=净流入、3=年涨幅、4=市值；新增 5=热度、6=价格。
#[derive(Clone, Copy)]
enum MarketColumn {
    Pct,
    NetInflow,
    YearPct,
    MarketCap,
    Heat,
    Price,
}

impl MarketColumn {
    fn for_view(detailed: bool, rank_tab: usize) -> &'static [Self] {
        if detailed {
            &[Self::Price, Self::Pct, Self::MarketCap, Self::YearPct]
        } else if rank_tab >= 2 {
            &[Self::Pct, Self::Heat, Self::YearPct]
        } else {
            &[Self::Pct, Self::NetInflow, Self::YearPct]
        }
    }

    fn id(self) -> usize {
        match self {
            Self::Pct => 1,
            Self::NetInflow => 2,
            Self::YearPct => 3,
            Self::MarketCap => 4,
            Self::Heat => 5,
            Self::Price => 6,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Pct => "涨跌幅",
            Self::NetInflow => "主力净流入",
            Self::YearPct => "今年涨幅",
            Self::MarketCap => "市值",
            Self::Heat => "热度",
            Self::Price => "现价",
        }
    }

    fn width(self) -> f32 {
        match self {
            Self::NetInflow | Self::MarketCap | Self::Heat => 84.,
            Self::Pct => 56.,
            _ => 68.,
        }
    }

    fn value(self, row: &RankedRow) -> Option<f64> {
        match self {
            Self::Pct => row.pct,
            Self::NetInflow => row.net_inflow,
            Self::YearPct => row.year_pct,
            Self::MarketCap => row.market_cap,
            Self::Heat => row.heat,
            Self::Price => row.price,
        }
        .filter(|value| value.is_finite())
    }

    fn text(self, row: &RankedRow) -> String {
        let value = self.value(row);
        match self {
            Self::Pct | Self::YearPct => percent(value),
            Self::NetInflow | Self::MarketCap => amount(value),
            Self::Heat => value
                .map(|value| value.to_string())
                .unwrap_or_else(|| "—".into()),
            Self::Price => number(value, 2),
        }
    }
}

// 只接受当前表格实际显示的排序列；不同排行切换不按隐藏字段排序。
fn sort_market_rows(
    rows: &mut [RankedRow],
    columns: &[MarketColumn],
    sort_column: usize,
    sort_desc: bool,
) {
    if let Some(column) = columns.iter().find(|column| column.id() == sort_column) {
        rows.sort_by(|a, b| match (column.value(a), column.value(b)) {
            (Some(a), Some(b)) if sort_desc => b.total_cmp(&a),
            (Some(a), Some(b)) => a.total_cmp(&b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        });
    }
}

/// 涨跌停池单列：名称后可跟封板形态与成交额，右侧固定现价与涨跌幅两列。
/// 卡片在双栏布局里只有约 250px，五列表格会把名称挤没，因此成交额折到
/// 名称下方的小字里，只有现价、涨跌幅保持对齐的定宽列。
fn limit_pool_column(
    id: &'static str,
    title: &'static str,
    color: u32,
    total: String,
    rows: &[LimitPoolRow],
    bridge: &UiBridge,
) -> Div {
    div()
        .v_flex()
        .h_full()
        .overflow_hidden()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .gap_1()
        .child(
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .pb_1()
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(56.))
                        .truncate()
                        .text_xs()
                        .text_color(rgb(color))
                        .child(format!("{title} {total}")),
                )
                .child(
                    div()
                        .w(px(50.))
                        .flex_shrink_0()
                        .text_right()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("现价"),
                )
                .child(
                    div()
                        .w(px(52.))
                        .flex_shrink_0()
                        .text_right()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("涨跌幅"),
                ),
        )
        .child(
            div()
                .id(id)
                .test_support()
                .flex_1()
                .min_h_0()
                .h_full()
                .overflow_y_scroll()
                .when(rows.is_empty(), |this| {
                    this.child(div().text_xs().text_color(rgb(MUTED)).child("暂无记录"))
                })
                .children(rows.iter().enumerate().map(|(index, row)| {
                    let bridge = bridge.clone();
                    let code = row.code.clone();
                    let name = row.name.clone();
                    // 第二行：形态（首板/回封/跌停）+ 成交额，二者都缺时不占行高。
                    // 第二行：形态与成交额；两者都缺时不额外占行高。
                    let mut detail = row.streak.clone();
                    if let Some(turnover) = row.turnover {
                        if !detail.is_empty() {
                            detail.push_str(" · ");
                        }
                        detail.push_str(&compact_amount(turnover));
                    }
                    div()
                        .id((id, index))
                        .test_support()
                        .h_flex()
                        .items_center()
                        .min_h(px(26.))
                        .py(px(3.))
                        .gap_2()
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .cursor_pointer()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .v_flex()
                                .child(div().min_w_0().truncate().child(market_text(&row.name)))
                                .when(!detail.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(10.))
                                            .text_color(rgb(if row.reopened {
                                                color
                                            } else {
                                                MUTED
                                            }))
                                            .child(detail),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .w(px(50.))
                                .flex_shrink_0()
                                .text_right()
                                .text_xs()
                                .child(number(row.price, 2)),
                        )
                        .child(
                            div()
                                .w(px(52.))
                                .flex_shrink_0()
                                .text_right()
                                .text_xs()
                                .text_color(price_color(row.pct))
                                .whitespace_nowrap()
                                .child(percent(row.pct)),
                        )
                        .on_click(move |_, _, _| {
                            send(
                                &bridge,
                                UiCommand::OpenChart {
                                    code: code.clone(),
                                    name: name.clone(),
                                    period: ChartPeriod::Timeline,
                                    hover: false,
                                },
                            )
                        })
                })),
        )
}

/// 池行第二行的成交额：只有 ≈90px，亿级只保留一位小数。
fn compact_amount(value: f64) -> String {
    if !value.is_finite() {
        return "—".into();
    }
    if value.abs() >= 1e8 {
        format!("{:.1}亿", value / 1e8)
    } else if value.abs() >= 1e4 {
        format!("{:.0}万", value / 1e4)
    } else {
        format!("{value:.0}")
    }
}

/// 旧版摘要卡：上半 5 格涨跌家数，下半 4 格成交额。涨停/跌停沿用旧版
/// 固定品红与橙色，避免与普通涨跌色混淆。
fn market_summary_card(
    summary: &MarketSummary,
    last_sample_ms: Option<i64>,
    height: f32,
    _: &App,
) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
    let counts = [
        ("上涨", count(summary.up), UP),
        ("平盘", count(summary.flat), MUTED),
        ("下跌", count(summary.down), DOWN),
        ("涨停", count(summary.limit_up), LIMIT_UP),
        ("跌停", count(summary.limit_down), LIMIT_DOWN),
    ];
    let change = summary.turnover_change.or_else(|| {
        summary
            .turnover
            .zip(summary.previous_turnover)
            .map(|(today, previous)| today - previous)
    });
    let change_color = match change {
        Some(value) if value > 0. => UP,
        Some(value) if value < 0. => DOWN,
        Some(_) => MUTED,
        None => MUTED,
    };
    let forecast = estimate_full_day_turnover(summary, last_sample_ms);
    let turnover = [
        ("当日成交额", amount(summary.turnover), TEXT),
        ("昨日成交", amount(summary.previous_turnover), TEXT),
        ("较昨日变动", amount(change), change_color),
        ("预测全天", amount(forecast), TEXT),
    ];
    market_panel()
        .id("market-summary")
        .test_support()
        .h(px(height))
        .flex_shrink_0()
        .gap(px(6.))
        .child(
            div()
                .id("market-summary-counts")
                .test_support()
                .relative()
                .h_flex()
                .flex_1()
                .min_h_0()
                .pt(px(14.))
                .items_center()
                .gap(px(5.))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .text_center()
                        .text_xs()
                        .child("涨跌家数"),
                )
                .children(counts.into_iter().map(|(label, value, color)| {
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(color))
                                .truncate()
                                .child(label),
                        )
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(color))
                                .child(value),
                        )
                })),
        )
        .child(
            div()
                .id("market-summary-turnover")
                .test_support()
                .relative()
                .h_flex()
                .flex_1()
                .min_h_0()
                .pt(px(14.))
                .border_t_1()
                .border_color(rgb(BORDER))
                .items_center()
                .gap(px(5.))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .text_center()
                        .text_xs()
                        .child("成交额"),
                )
                .children(turnover.into_iter().map(|(label, value, color)| {
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .truncate()
                                .child(label),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(color))
                                .truncate()
                                .child(value),
                        )
                })),
        )
}

/// 名称只是兼容旧数据源；优先使用完整代码，避免深市 000001 等同码证券串位。
fn market_index_row(market: &MarketView, slot: usize) -> Option<&QuoteRow> {
    let &(code, name) = MARKET_INDEXES.get(slot)?;
    market
        .indexes
        .iter()
        .find(|row| row.code == code)
        .or_else(|| market.indexes.iter().find(|row| row.name.trim() == name))
}

fn market_index_color(row: Option<&QuoteRow>) -> Hsla {
    // 现价通常为正，不能用它判断涨跌。与涨幅单元格共用语义颜色。
    match row.and_then(|row| row.cells.get(3)) {
        Some(cell) if cell.value.is_some_and(f64::is_finite) => match cell.tone {
            Tone::Up => rgb(UP).into(),
            Tone::Down => rgb(DOWN).into(),
            _ => price_color(cell.value),
        },
        _ => rgb(MUTED).into(),
    }
}

fn market_index_text(row: Option<&QuoteRow>, column: usize) -> String {
    row.and_then(|row| row.cells.get(column))
        .filter(|cell| cell.value.is_some_and(f64::is_finite))
        .map(|cell| market_text(&cell.text))
        .unwrap_or_else(|| "—".into())
}

/// 固定两行，每行恰好七格；第十四格留白，不参与行情匹配。
fn market_index_cards(
    market: &MarketView,
    bridge: &UiBridge,
) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
    market_panel()
        .id("market-index-grid")
        .test_support()
        .px(px(10.))
        .py(px(9.))
        .gap(px(6.))
        .h(px(MARKET_INDEX_HEIGHT))
        .flex_shrink_0()
        .children(
            (0..MARKET_INDEX_COUNT / MARKET_INDEX_COLUMNS).map(|grid_row| {
                div()
                    .id(("market-index-grid-row", grid_row))
                    .test_support()
                    .h_flex()
                    .h(px(58.))
                    .flex_shrink_0()
                    .gap(px(6.))
                    .children((0..MARKET_INDEX_COLUMNS).map(|column| {
                        let slot = grid_row * MARKET_INDEX_COLUMNS + column;
                        let mut cell = div()
                            .id(("market-index", slot))
                            .test_support()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .items_center()
                            .justify_center()
                            .gap(px(3.));
                        let Some(&(code, name)) = MARKET_INDEXES.get(slot) else {
                            // 留白格也占相同边框宽度，避免第二行 flex 分配与第一行不同。
                            return cell.border_1().border_color(transparent_black());
                        };
                        let row = market_index_row(market, slot);
                        let color = market_index_color(row);
                        let change = format!(
                            "{} {}",
                            market_index_text(row, 4),
                            market_index_text(row, 3)
                        );
                        cell = cell
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .overflow_hidden()
                            .child(
                                div()
                                    .id(("market-index-name", slot))
                                    .test_support()
                                    .w_full()
                                    .truncate()
                                    .text_center()
                                    .text_size(px(10.))
                                    .line_height(px(14.))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .id(("market-index-price", slot))
                                    .test_support()
                                    .text_size(px(11.))
                                    .line_height(px(14.))
                                    .text_color(color)
                                    .child(market_index_text(row, 2)),
                            )
                            .child(
                                div()
                                    .id(("market-index-change", slot))
                                    .test_support()
                                    .w_full()
                                    .truncate()
                                    .text_center()
                                    .text_size(px(9.))
                                    .line_height(px(14.))
                                    .text_color(color)
                                    .child(change),
                            );
                        // 缺报价仍可按固定代码打开图表，名称不会被其它指数覆盖。
                        let bridge = bridge.clone();
                        let code = row
                            .map(|row| row.code.clone())
                            .unwrap_or_else(|| code.into());
                        cell.cursor_pointer().on_click(move |_, _, _| {
                            send(
                                &bridge,
                                UiCommand::OpenChart {
                                    code: code.clone(),
                                    name: name.into(),
                                    period: ChartPeriod::Timeline,
                                    hover: false,
                                },
                            )
                        })
                    }))
            }),
        )
}

/// 旧版全天成交额预测：接口值优先，缺失时按交易进度线性外推（进度下限 6%）。
fn estimate_full_day_turnover(summary: &MarketSummary, last_sample_ms: Option<i64>) -> Option<f64> {
    let today = summary
        .turnover
        .filter(|value| value.is_finite() && *value > 0.)?;
    if let Some(forecast) = summary
        .forecast
        .filter(|value| value.is_finite() && *value > 0.)
    {
        return Some(today.max(forecast));
    }
    let Some(timestamp) = last_sample_ms.filter(|value| *value > 0) else {
        return Some(today);
    };
    let Some(sample) = chrono::DateTime::from_timestamp_millis(timestamp) else {
        return Some(today);
    };
    let time = sample
        .with_timezone(&mystocks_domain::china_offset())
        .time();
    let minutes = time.hour() as i64 * 60 + time.minute() as i64;
    let elapsed = if minutes <= 9 * 60 + 30 {
        0
    } else if minutes <= 11 * 60 + 30 {
        minutes - (9 * 60 + 30)
    } else if minutes <= 13 * 60 {
        120
    } else if minutes <= 15 * 60 {
        120 + (minutes - 13 * 60)
    } else {
        240
    };
    let progress = (elapsed as f64 / 240.).clamp(0.06, 1.);
    Some(today.max(today / progress))
}

fn market_text(value: &str) -> String {
    if value.trim().is_empty() {
        "—".into()
    } else {
        value.to_string()
    }
}

fn market_code(value: &str) -> String {
    market_text(value.rsplit(':').next().unwrap_or(value))
}

#[cfg(test)]
mod tests {
    use super::{
        LIMIT_DOWN, LIMIT_UP, MARKET_INDEX_COUNT, MarketColumn, MarketSummary, RankedRow,
        estimate_full_day_turnover, sort_market_rows,
    };

    #[test]
    fn limit_pool_keeps_the_legacy_accent_colors_and_index_grid_is_fourteen_cells() {
        // 旧版涨停品红、跌停橙，二者都与普通涨跌色不同。
        assert_ne!(LIMIT_UP, super::UP);
        assert_ne!(LIMIT_DOWN, super::DOWN);
        assert_eq!(MARKET_INDEX_COUNT, 14);
    }

    #[test]
    fn full_day_turnover_prefers_the_api_forecast_then_extrapolates() {
        let mut summary = MarketSummary {
            turnover: Some(100.),
            ..MarketSummary::default()
        };
        // 接口预测优先，且不低于当日已成交额。
        summary.forecast = Some(240.);
        assert_eq!(estimate_full_day_turnover(&summary, Some(0)), Some(240.));
        summary.forecast = Some(50.);
        assert_eq!(estimate_full_day_turnover(&summary, Some(0)), Some(100.));
        // 无预测时按采样时间外推；午休按 120 分钟计。
        summary.forecast = None;
        let noon = chrono::DateTime::from_timestamp_millis(
            chrono::NaiveDate::from_ymd_opt(2026, 12, 10)
                .unwrap()
                .and_hms_opt(12, 0, 0)
                .unwrap()
                .and_utc()
                .timestamp_millis()
                - 8 * 3600 * 1000,
        )
        .unwrap()
        .timestamp_millis();
        assert_eq!(
            estimate_full_day_turnover(&summary, Some(noon)),
            Some(100. / 0.5)
        );
        // 开盘初期用 6% 下限，避免把早盘成交额放大成天文数字。
        let open = noon - 2 * 3600 * 1000 - 30 * 60 * 1000;
        let early = estimate_full_day_turnover(&summary, Some(open)).unwrap();
        assert!((early - 100. / 0.06).abs() < 1e-6);
        // 无成交额时没有预测；无采样时间时退回当日成交额。
        summary.turnover = None;
        assert_eq!(estimate_full_day_turnover(&summary, Some(noon)), None);
        summary.turnover = Some(100.);
        assert_eq!(estimate_full_day_turnover(&summary, None), Some(100.));
        assert_eq!(
            estimate_full_day_turnover(&summary, Some(i64::MAX)),
            Some(100.)
        );
        for (offset_minutes, expected) in [
            (0, 200.),
            (60, 200.),
            (120, 100. / 0.75),
            (180, 100.),
            (240, 100.),
        ] {
            assert_eq!(
                estimate_full_day_turnover(&summary, Some(noon + offset_minutes * 60_000)),
                Some(expected),
            );
        }
        for invalid in [0., -1., f64::NAN, f64::INFINITY] {
            summary.turnover = Some(invalid);
            assert_eq!(estimate_full_day_turnover(&summary, Some(noon)), None);
        }
    }

    #[test]
    fn fixed_index_slots_match_identity_and_keep_missing_names() {
        use mystocks_application::ui::{Cell, MarketView, QuoteRow, Tone};
        let quote = |code: &str, name: &str| QuoteRow {
            code: code.into(),
            name: name.into(),
            ..QuoteRow::default()
        };
        let mut market = MarketView {
            indexes: vec![
                quote("tdx:ex:27:HSI", "恒生指数"),
                quote("tdx:main:0:399006", "创业板指"),
                quote("1.000680", "科创综指"),
                quote("tdx:main:0:000001", "平安银行"),
            ],
            ..MarketView::default()
        };
        assert_eq!(super::MARKET_INDEXES.len(), 13);
        assert_eq!(super::MARKET_INDEX_COLUMNS, 7);
        assert!(super::market_index_row(&market, 0).is_none());
        assert!(super::market_index_row(&market, 1).is_none());
        assert_eq!(
            super::market_index_row(&market, 2).unwrap().name,
            "创业板指"
        );
        assert_eq!(
            super::market_index_row(&market, 3).unwrap().name,
            "科创综指"
        );
        assert_eq!(
            super::market_index_row(&market, 4).unwrap().name,
            "恒生指数"
        );
        assert!(super::market_index_row(&market, 13).is_none());
        assert_eq!(super::MARKET_INDEXES[12].1, "布油金融主连");
        let mut cells = vec![Cell::default(); 5];
        cells[2] = Cell {
            value: Some(2165.48),
            tone: Tone::Up,
            text: "2165.48".into(),
        };
        cells[3] = Cell {
            value: Some(-0.26),
            tone: Tone::Down,
            text: "-0.26%".into(),
        };
        market.indexes[1].cells = cells;
        let row = super::market_index_row(&market, 2);
        assert_eq!(
            super::market_index_color(row),
            super::price_color(Some(-0.26))
        );
        assert_eq!(super::market_index_text(row, 2), "2165.48");
        assert_eq!(super::market_index_text(None, 2), "—");
        assert!((super::market_body_height(715.) - 491.).abs() < 0.001);
        assert_eq!(super::MARKET_BOARD_ROW_HEIGHT, 22.);
        assert_eq!(super::MARKET_HEAT_CARD_HEIGHT, 50.);
    }

    #[test]
    fn columns_match_board_popularity_and_constituent_semantics() {
        for (detailed, tab, expected) in [
            (false, 0, vec![1, 2, 3]),
            (false, 1, vec![1, 2, 3]),
            (false, 2, vec![1, 5, 3]),
            (false, 3, vec![1, 5, 3]),
            (true, 0, vec![6, 1, 4, 3]),
            (true, 3, vec![6, 1, 4, 3]),
        ] {
            let actual: Vec<_> = MarketColumn::for_view(detailed, tab)
                .iter()
                .map(|column| column.id())
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn heat_and_inflow_use_separate_sources_and_units() {
        let mut row = RankedRow {
            heat: Some(12500.25),
            net_inflow: Some(125000000.),
            ..RankedRow::default()
        };
        assert_eq!(MarketColumn::Heat.label(), "热度");
        assert_eq!(MarketColumn::Heat.text(&row), "12500.25");
        assert_eq!(MarketColumn::NetInflow.label(), "主力净流入");
        assert_eq!(MarketColumn::NetInflow.text(&row), "1.25亿");

        row.net_inflow = None;
        assert_eq!(MarketColumn::NetInflow.text(&row), "—");
        assert_eq!(MarketColumn::Heat.text(&row), "12500.25");
        row.heat = None;
        row.net_inflow = Some(-125000000.);
        assert_eq!(MarketColumn::Heat.text(&row), "—");
        assert_eq!(MarketColumn::NetInflow.text(&row), "-1.25亿");
    }

    #[test]
    fn every_numeric_column_keeps_missing_and_non_finite_last_in_both_directions() {
        let rows: Vec<_> = [
            ("missing", None),
            ("low", Some(-1.)),
            ("nan", Some(f64::NAN)),
            ("high", Some(2.)),
            ("positive-infinity", Some(f64::INFINITY)),
            ("negative-infinity", Some(f64::NEG_INFINITY)),
        ]
        .into_iter()
        .map(|(code, value)| RankedRow {
            code: code.into(),
            price: value,
            pct: value,
            net_inflow: value,
            year_pct: value,
            market_cap: value,
            heat: value,
            ..RankedRow::default()
        })
        .collect();
        for column in [
            MarketColumn::Pct,
            MarketColumn::NetInflow,
            MarketColumn::YearPct,
            MarketColumn::MarketCap,
            MarketColumn::Heat,
            MarketColumn::Price,
        ] {
            for descending in [false, true] {
                let mut sorted = rows.clone();
                sort_market_rows(&mut sorted, &[column], column.id(), descending);
                let expected_valid = if descending {
                    ["high", "low"]
                } else {
                    ["low", "high"]
                };
                assert_eq!(sorted[0].code, expected_valid[0]);
                assert_eq!(sorted[1].code, expected_valid[1]);
                assert_eq!(
                    sorted[2..]
                        .iter()
                        .map(|row| row.code.as_str())
                        .collect::<Vec<_>>(),
                    ["missing", "nan", "positive-infinity", "negative-infinity"],
                );
                for row in &sorted[2..] {
                    assert_eq!(column.text(row), "—");
                }
            }
        }
    }

    #[test]
    fn popularity_sort_does_not_use_a_hidden_inflow_column() {
        let mut rows = vec![
            RankedRow {
                code: "first".into(),
                heat: Some(5.),
                net_inflow: Some(1.),
                ..RankedRow::default()
            },
            RankedRow {
                code: "second".into(),
                heat: Some(2.),
                net_inflow: Some(10.),
                ..RankedRow::default()
            },
        ];
        let columns = MarketColumn::for_view(false, 2);
        sort_market_rows(&mut rows, columns, MarketColumn::NetInflow.id(), true);
        assert_eq!(rows[0].code, "first");
        sort_market_rows(&mut rows, columns, MarketColumn::Heat.id(), false);
        assert_eq!(rows[0].code, "second");
    }
}
