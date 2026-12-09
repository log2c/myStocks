//! MAC protocol client methods (main and extended MAC sites).

use gotdx_proto::protocols as p;

use crate::client::Client;
use crate::error::{Error, Result};
use crate::options::Mode;

fn fixed<const N: usize>(value: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let bytes = value.as_bytes();
    out[..bytes.len().min(N)].copy_from_slice(&bytes[..bytes.len().min(N)]);
    out
}

impl Client {
    async fn ensure_mac(&self) -> Result<()> {
        if !matches!(self.mode(), Mode::Mac | Mode::MacEx) {
            return Err(Error::UnsupportedMode("mac"));
        }
        self.ensure_connected().await
    }

    pub async fn get_mac_board_count(&self, board_type: u16) -> Result<p::MacBoardCountReply> {
        self.ensure_mac().await?;
        self.execute(&p::MacBoardCount::new(p::MacBoardListRequest {
            board_type,
            ..Default::default()
        }))
        .await
    }

    pub async fn get_mac_board_list(
        &self,
        board_type: u16,
        start: u16,
        page_size: u16,
    ) -> Result<p::MacBoardListReply> {
        self.ensure_mac().await?;
        self.execute(&p::MacBoardList::new(p::MacBoardListRequest {
            board_type,
            start,
            page_size,
            ..Default::default()
        }))
        .await
    }

    pub async fn get_mac_board_members(
        &self,
        board_symbol: &str,
        sort_type: u16,
        start: u32,
        page_size: u8,
        sort_order: u16,
    ) -> Result<p::MacBoardMembersReply> {
        self.ensure_mac().await?;
        self.execute(&p::MacBoardMembers::new(p::MacBoardMembersRequest {
            board_code: p::exchange_mac_board_code(board_symbol)?,
            sort_type,
            start,
            page_size,
            sort_order,
            ..Default::default()
        }))
        .await
    }

    pub async fn get_mac_board_members_quotes(
        &self,
        board_symbol: &str,
        sort_type: u16,
        start: u32,
        page_size: u8,
        sort_order: u8,
    ) -> Result<p::MacBoardMembersQuotesReply> {
        self.ensure_mac().await?;
        self.execute(&p::MacBoardMembersQuotes::new(
            p::MacBoardMembersQuotesRequest {
                board_code: p::exchange_mac_board_code(board_symbol)?,
                sort_type,
                start,
                page_size,
                sort_order,
                ..Default::default()
            },
        ))
        .await
    }

    pub async fn get_mac_board_members_quotes_dynamic(
        &self,
        board_symbol: &str,
        sort_type: u16,
        start: u32,
        page_size: u8,
        sort_order: u8,
        field_bitmap: [u8; 20],
    ) -> Result<p::MacBoardMembersQuotesDynamicReply> {
        self.ensure_mac().await?;
        self.execute(&p::MacBoardMembersQuotesDynamic::new(
            p::MacBoardMembersQuotesDynamicRequest {
                board_code: p::exchange_mac_board_code(board_symbol)?,
                sort_type,
                start,
                page_size,
                sort_order,
                filter: 0,
                field_bitmap,
                ..Default::default()
            },
        ))
        .await
    }

    pub async fn get_mac_quotes(&self, market: u8, code: &str) -> Result<p::MacQuotesReply> {
        self.get_mac_quotes_with_date(market, code, 0).await
    }

    pub async fn get_mac_quotes_with_date(
        &self,
        market: u8,
        code: &str,
        query_date: u32,
    ) -> Result<p::MacQuotesReply> {
        self.ensure_mac().await?;
        let _ = query_date;
        self.execute(&p::MacQuotes::new(p::MacQuotesRequest {
            market: u16::from(market),
            code: fixed::<22>(code),
            ..Default::default()
        }))
        .await
    }

    pub async fn get_mac_symbol_quotes(
        &self,
        markets: &[u8],
        codes: &[&str],
        field_bitmap: [u8; 20],
    ) -> Result<p::MacSymbolQuotesReply> {
        self.ensure_mac().await?;
        if markets.len() != codes.len() {
            return Err(Error::MarketCodeCount);
        }
        let stocks = markets
            .iter()
            .copied()
            .zip(codes.iter().copied())
            .map(|(market, code)| p::MacSymbolQuoteStock {
                market: u16::from(market),
                code: fixed::<22>(code),
            })
            .collect();
        self.execute(&p::MacSymbolQuotes::new(p::MacSymbolQuotesRequest {
            field_bitmap,
            stocks,
        }))
        .await
    }

    pub async fn get_mac_transactions(
        &self,
        market: u8,
        code: &str,
        start: u32,
        count: u16,
    ) -> Result<p::MacTransactionsReply> {
        self.get_mac_transactions_with_date(market, code, start, count, 0)
            .await
    }

    pub async fn get_mac_transactions_with_date(
        &self,
        market: u8,
        code: &str,
        start: u32,
        count: u16,
        query_date: u32,
    ) -> Result<p::MacTransactionsReply> {
        self.ensure_mac().await?;
        self.execute(&p::MacTransactions::new(p::MacTransactionsRequest {
            market: u16::from(market),
            code: fixed::<22>(code),
            query_date,
            start,
            count,
            reserved: [0; 10],
        }))
        .await
    }

    pub async fn get_mac_auction(
        &self,
        market: u8,
        code: &str,
        start: u32,
        count: u32,
    ) -> Result<p::MacAuctionReply> {
        self.ensure_mac().await?;
        self.execute(&p::MacAuction::new(p::MacAuctionRequest {
            market: u16::from(market),
            code: fixed::<22>(code),
            start,
            count,
            reserved: [0; 10],
        }))
        .await
    }

    pub async fn get_mac_symbol_info(
        &self,
        market: u8,
        code: &str,
    ) -> Result<p::MACSymbolInfoReply> {
        self.ensure_mac().await?;
        self.execute(&p::MACSymbolInfo::new(p::MACSymbolInfoRequest {
            market: u16::from(market),
            code: fixed::<22>(code),
            one: 1,
            reserved: [0; 12],
        }))
        .await
    }

    pub async fn get_mac_capital_flow(
        &self,
        market: u8,
        code: &str,
    ) -> Result<p::MACCapitalFlowReply> {
        self.ensure_mac().await?;
        self.execute(&p::MACCapitalFlow::new(p::MACCapitalFlowRequest {
            market: u16::from(market),
            symbol: fixed::<8>(code),
            ..Default::default()
        }))
        .await
    }

    pub async fn get_mac_server_info(&self) -> Result<p::MACServerInfoReply> {
        self.ensure_mac().await?;
        self.execute(&p::MACServerInfo::new(p::MACServerInfoRequest::default()))
            .await
    }

    pub async fn get_mac_kline_offset(
        &self,
        offset: u32,
        count: u32,
    ) -> Result<p::MACKLineOffsetReply> {
        self.ensure_mac().await?;
        self.execute(&p::MACKLineOffset::new(p::MACKLineOffsetRequest {
            offset,
            count,
            ..Default::default()
        }))
        .await
    }

    pub async fn get_mac_market_monitor(
        &self,
        market: u8,
        start: u16,
        count: u16,
    ) -> Result<p::MACMarketMonitorReply> {
        self.ensure_mac().await?;
        self.execute(&p::MACMarketMonitor::new(p::MACMarketMonitorRequest {
            market: u16::from(market),
            start,
            count,
            ..Default::default()
        }))
        .await
    }

    pub async fn get_mac_symbol_belong_board(
        &self,
        market: u8,
        symbol: &str,
    ) -> Result<p::MACSymbolBelongBoardReply> {
        self.ensure_mac().await?;
        self.execute(&p::MACSymbolBelongBoard::new(
            p::MACSymbolBelongBoardRequest {
                market: u16::from(market),
                symbol: fixed::<8>(symbol),
                ..Default::default()
            },
        ))
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn get_mac_symbol_bars(
        &self,
        market: u8,
        code: &str,
        period: u16,
        times: u16,
        start: u32,
        count: u16,
        adjust: u16,
    ) -> Result<p::MACSymbolBarsReply> {
        self.ensure_mac().await?;
        self.execute(&p::MACSymbolBars::new(p::MACSymbolBarsRequest {
            market: u16::from(market),
            code: fixed::<22>(code),
            period,
            times,
            start,
            count,
            adjust,
            flag1: 0,
            flag2: 0,
            flag3: 0,
            flag4: 0,
            zero: 0,
            reserved: [0; 4],
        }))
        .await
    }

    pub async fn get_mac_tick_charts(
        &self,
        market: u8,
        code: &str,
        query_date: u32,
        days: u16,
    ) -> Result<p::MACTickChartsReply> {
        self.ensure_mac().await?;
        self.execute(&p::MACTickCharts::new(p::MACTickChartsRequest {
            market: u16::from(market),
            code: fixed::<22>(code),
            query_date,
            days,
            ..Default::default()
        }))
        .await
    }

    pub async fn get_mac_file_list(
        &self,
        filename: &str,
        offset: u32,
    ) -> Result<p::MACFileListReply> {
        self.ensure_mac().await?;
        self.execute(&p::MACFileList::new(p::MACFileListRequest {
            offset,
            filename: fixed::<70>(filename),
            reserved: [0; 30],
        }))
        .await
    }

    pub async fn get_mac_file_download(
        &self,
        filename: &str,
        index: u32,
        offset: u32,
        size: u32,
    ) -> Result<p::MACFileDownloadReply> {
        self.ensure_mac().await?;
        self.execute(&p::MACFileDownload::new(p::MACFileDownloadRequest {
            index,
            offset,
            size,
            filename: fixed::<70>(filename),
            reserved: [0; 30],
        }))
        .await
    }

    // High-level helpers.

    pub async fn mac_board_count(&self, board_type: u16) -> Result<u16> {
        Ok(self.get_mac_board_count(board_type).await?.total)
    }

    pub async fn mac_board_list(
        &self,
        board_type: u16,
        count: u32,
    ) -> Result<Vec<p::MacBoardListItem>> {
        let count = if count == 0 { 10_000 } else { count };
        let mut out = Vec::new();
        let mut start = 0u16;
        while u32::from(start) < count {
            let remaining = count - u32::from(start);
            let page = remaining.min(150) as u16;
            let reply = self.get_mac_board_list(board_type, start, page).await?;
            if reply.list.is_empty() {
                break;
            }
            let len = reply.list.len();
            out.extend(reply.list);
            if len < usize::from(page) {
                break;
            }
            start = start.saturating_add(page);
        }
        Ok(out)
    }

    pub async fn mac_board_members(
        &self,
        board_symbol: &str,
        count: u32,
        sort_type: u16,
        sort_order: u16,
    ) -> Result<Vec<p::MacBoardMemberItem>> {
        let count = if count == 0 { 10_000 } else { count };
        let mut out = Vec::new();
        let mut start = 0u32;
        while start < count {
            let remaining = count - start;
            let page = remaining.min(80) as u8;
            let reply = self
                .get_mac_board_members(board_symbol, sort_type, start, page, sort_order)
                .await?;
            if reply.stocks.is_empty() {
                break;
            }
            let len = reply.stocks.len();
            out.extend(reply.stocks);
            if len < usize::from(page) {
                break;
            }
            start = start.saturating_add(u32::from(page));
        }
        Ok(out)
    }

    pub async fn mac_board_members_quotes(
        &self,
        board_symbol: &str,
        count: u32,
        sort_type: u16,
        sort_order: u8,
    ) -> Result<Vec<p::MacBoardMemberQuoteItem>> {
        let count = if count == 0 { 10_000 } else { count };
        let mut out = Vec::new();
        let mut start = 0u32;
        while start < count {
            let remaining = count - start;
            let page = remaining.min(80) as u8;
            let reply = self
                .get_mac_board_members_quotes(board_symbol, sort_type, start, page, sort_order)
                .await?;
            if reply.stocks.is_empty() {
                break;
            }
            let len = reply.stocks.len();
            out.extend(reply.stocks);
            if len < usize::from(page) {
                break;
            }
            start = start.saturating_add(u32::from(page));
        }
        Ok(out)
    }

    #[allow(non_snake_case)]
    #[allow(clippy::too_many_arguments)]
    pub async fn GetMACBoardMembersQuotesDynamicWithFilter(
        &self,
        board_symbol: &str,
        sort_type: u16,
        start: u32,
        page_size: u8,
        sort_order: u8,
        field_bitmap: [u8; 20],
    ) -> Result<p::MacBoardMembersQuotesDynamicReply> {
        self.get_mac_board_members_quotes_dynamic(
            board_symbol,
            sort_type,
            start,
            page_size,
            sort_order,
            field_bitmap,
        )
        .await
    }

    #[allow(non_snake_case)]
    pub async fn MACBoardMembersWithSort(
        &self,
        board_symbol: &str,
        count: u32,
        sort_type: u16,
        sort_order: u16,
    ) -> Result<Vec<p::MacBoardMemberItem>> {
        self.mac_board_members(board_symbol, count, sort_type, sort_order)
            .await
    }

    #[allow(non_snake_case)]
    pub async fn MACBoardMembersQuotesWithSort(
        &self,
        board_symbol: &str,
        count: u32,
        sort_type: u16,
        sort_order: u8,
    ) -> Result<Vec<p::MacBoardMemberQuoteItem>> {
        self.mac_board_members_quotes(board_symbol, count, sort_type, sort_order)
            .await
    }

    #[allow(non_snake_case)]
    pub async fn MACQuotesWithDate(
        &self,
        market: u8,
        code: &str,
        query_date: u32,
    ) -> Result<p::MacQuotesReply> {
        self.get_mac_quotes_with_date(market, code, query_date)
            .await
    }

    #[allow(non_snake_case)]
    pub async fn MACTransactionsWithDate(
        &self,
        market: u8,
        code: &str,
        start: u32,
        count: u32,
        query_date: u32,
    ) -> Result<Vec<p::MacTransactionItem>> {
        Ok(self
            .get_mac_transactions_with_date(market, code, start, count as u16, query_date)
            .await?
            .list)
    }

    #[allow(non_snake_case)]
    #[allow(clippy::too_many_arguments)]
    pub async fn MACBoardMembersQuotesDynamicWithFilter(
        &self,
        board_symbol: &str,
        sort_type: u16,
        start: u32,
        page_size: u8,
        sort_order: u8,
        field_bitmap: [u8; 20],
    ) -> Result<p::MacBoardMembersQuotesDynamicReply> {
        self.get_mac_board_members_quotes_dynamic(
            board_symbol,
            sort_type,
            start,
            page_size,
            sort_order,
            field_bitmap,
        )
        .await
    }

    pub async fn mac_quotes(&self, market: u8, code: &str) -> Result<p::MacQuotesReply> {
        self.get_mac_quotes(market, code).await
    }

    pub async fn mac_symbol_quotes(
        &self,
        markets: &[u8],
        codes: &[&str],
        field_bitmap: [u8; 20],
    ) -> Result<p::MacSymbolQuotesReply> {
        self.get_mac_symbol_quotes(markets, codes, field_bitmap)
            .await
    }

    pub async fn mac_transactions(
        &self,
        market: u8,
        code: &str,
        start: u32,
        count: u16,
    ) -> Result<Vec<p::MacTransactionItem>> {
        Ok(self
            .get_mac_transactions(market, code, start, count)
            .await?
            .list)
    }

    pub async fn mac_auction(
        &self,
        market: u8,
        code: &str,
        start: u32,
        count: u32,
    ) -> Result<Vec<p::MacAuctionItem>> {
        Ok(self.get_mac_auction(market, code, start, count).await?.list)
    }

    pub async fn mac_symbol_info(&self, market: u8, code: &str) -> Result<p::MACSymbolInfoReply> {
        self.get_mac_symbol_info(market, code).await
    }

    pub async fn mac_capital_flow(&self, market: u8, code: &str) -> Result<p::MACCapitalFlowReply> {
        self.get_mac_capital_flow(market, code).await
    }

    pub async fn mac_server_info(&self) -> Result<p::MACServerInfoReply> {
        self.get_mac_server_info().await
    }

    pub async fn mac_kline_offset(
        &self,
        offset: u32,
        count: u32,
    ) -> Result<p::MACKLineOffsetReply> {
        self.get_mac_kline_offset(offset, count).await
    }

    pub async fn mac_market_monitor(
        &self,
        market: u8,
        start: u16,
        count: u16,
    ) -> Result<Vec<p::MACMarketMonitorItem>> {
        Ok(self
            .get_mac_market_monitor(market, start, count)
            .await?
            .list)
    }

    pub async fn mac_symbol_belong_board(
        &self,
        market: u8,
        symbol: &str,
    ) -> Result<Vec<p::MACBelongBoardItem>> {
        Ok(self.get_mac_symbol_belong_board(market, symbol).await?.list)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn mac_symbol_bars(
        &self,
        market: u8,
        code: &str,
        period: u16,
        times: u16,
        start: u32,
        count: u32,
        adjust: u16,
    ) -> Result<Vec<p::MACSymbolBar>> {
        let mut out = Vec::new();
        let mut current = start;
        let mut remaining = count;
        while remaining > 0 {
            let page = remaining.min(700) as u16;
            let reply = self
                .get_mac_symbol_bars(market, code, period, times, current, page, adjust)
                .await?;
            if reply.list.is_empty() {
                break;
            }
            let len = reply.list.len();
            out.extend(reply.list);
            if len < usize::from(page) {
                break;
            }
            current = current.saturating_add(u32::from(page));
            remaining = remaining.saturating_sub(u32::from(page));
        }
        #[cfg(feature = "futures-calendar")]
        if let Some(path) = self.inner().options.futures_calendar_path.as_deref() {
            crate::futures_calendar::resolve_mac_futures_date_times(&mut out, code, path)?;
        }
        Ok(out)
    }

    pub async fn mac_tick_charts(
        &self,
        market: u8,
        code: &str,
        query_date: u32,
        days: u16,
    ) -> Result<p::MACTickChartsReply> {
        self.get_mac_tick_charts(market, code, query_date, days)
            .await
    }

    pub async fn mac_file_list(&self, filename: &str, offset: u32) -> Result<p::MACFileListReply> {
        self.get_mac_file_list(filename, offset).await
    }

    pub async fn mac_download_full_file(
        &self,
        filename: &str,
        index: u32,
        size: u32,
    ) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut offset = 0u32;
        let mut remaining = size;
        loop {
            let request_size = if remaining == 0 {
                30_000
            } else {
                remaining.min(30_000)
            };
            let reply = self
                .get_mac_file_download(filename, index.max(1), offset, request_size)
                .await?;
            if reply.size == 0 || reply.data.is_empty() {
                break;
            }
            out.extend_from_slice(&reply.data);
            offset = offset.saturating_add(reply.size);
            if remaining != 0 {
                remaining = remaining.saturating_sub(reply.size);
                if remaining == 0 {
                    break;
                }
            }
        }
        Ok(out)
    }
}
