//! Extended-market (Ex) low-level and high-level methods.

use gotdx_proto::protocols as p;
use gotdx_types::constants;

use crate::client::Client;
use crate::error::{Error, Result};
use crate::options::Mode;

fn fixed<const N: usize>(value: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let bytes = value.as_bytes();
    out[..bytes.len().min(N)].copy_from_slice(&bytes[..bytes.len().min(N)]);
    out
}

fn ex_stocks(categories: &[u8], codes: &[&str]) -> Result<Vec<p::ExStock>> {
    if categories.len() != codes.len() {
        return Err(Error::MarketCodeCount);
    }
    Ok(categories
        .iter()
        .copied()
        .zip(codes.iter().copied())
        .map(|(category, code)| p::ExStock {
            category,
            code: code.to_string(),
        })
        .collect())
}

fn quotes_sort_reverse(sort_type: u16, reverse: bool) -> u16 {
    if sort_type == constants::SortCode {
        0
    } else if reverse {
        2
    } else {
        1
    }
}

impl Client {
    async fn ensure_ex(&self) -> Result<()> {
        if self.mode() != Mode::Ex {
            return Err(Error::UnsupportedMode("ex"));
        }
        self.ensure_connected().await
    }

    pub async fn get_ex_server_info(&self) -> Result<p::ExServerInfoReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExServerInfo::new()).await
    }

    pub async fn ex_get_count(&self) -> Result<p::ExGetCountReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetCount::new()).await
    }

    pub async fn ex_get_category_list(&self) -> Result<p::ExGetCategoryListReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetCategoryList::new()).await
    }

    pub async fn ex_get_list(&self, start: u32, count: u16) -> Result<p::ExGetListReply> {
        self.ensure_ex().await?;
        let count = if count == 0 {
            constants::DefaultExListCount
        } else {
            count
        };
        self.execute(&p::ExGetList::new(p::ExGetListRequest { start, count }))
            .await
    }

    pub async fn ex_get_list_extra(
        &self,
        a: u16,
        b: u16,
        count: u16,
    ) -> Result<p::ExGetListExtraReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetListExtra::new(p::ExGetListExtraRequest {
            a,
            b,
            count,
        }))
        .await
    }

    pub async fn ex_get_quotes_list(
        &self,
        category: u8,
        start: u16,
        count: u16,
        sort_type: u16,
        reverse: bool,
    ) -> Result<p::ExGetQuotesListReply> {
        self.ensure_ex().await?;
        let count = if count == 0 {
            constants::DefaultExQuotesCount
        } else {
            count
        };
        self.execute(&p::ExGetQuotesList::new(p::ExGetQuotesListRequest {
            category,
            sort_type,
            start,
            count,
            sort_reverse: quotes_sort_reverse(sort_type, reverse),
        }))
        .await
    }

    pub async fn ex_get_quote(&self, category: u8, code: &str) -> Result<p::ExGetQuoteReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetQuote::new(p::ExGetQuoteRequest {
            category,
            code: fixed::<9>(code),
        }))
        .await
    }

    pub async fn ex_get_quotes(
        &self,
        categories: &[u8],
        codes: &[&str],
    ) -> Result<p::ExGetQuotesReply> {
        self.ensure_ex().await?;
        let stocks = ex_stocks(categories, codes)?;
        self.execute(&p::ExGetQuotes::new(p::ExGetQuotesRequest { stocks }))
            .await
    }

    pub async fn ex_get_quotes2(
        &self,
        categories: &[u8],
        codes: &[&str],
    ) -> Result<p::ExGetQuotesReply> {
        self.ensure_ex().await?;
        let stocks = ex_stocks(categories, codes)?;
        self.execute(&p::ExGetQuotes2::new(p::ExGetQuotesRequest { stocks }))
            .await
    }

    pub async fn ex_get_kline(
        &self,
        category: u8,
        code: &str,
        period: u16,
        start: u32,
        count: u16,
        times: u16,
    ) -> Result<p::ExGetKLineReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetKLine::new(p::ExGetKLineRequest {
            category,
            code: fixed::<9>(code),
            period,
            times,
            start,
            count,
        }))
        .await
    }

    pub async fn ex_get_kline2(
        &self,
        category: u8,
        code: &str,
        period: u16,
        start: u32,
        count: u32,
        times: u16,
    ) -> Result<p::ExGetKLine2Reply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetKLine2::new(p::ExGetKLine2Request {
            category,
            code: fixed::<23>(code),
            period,
            times,
            start,
            count,
            reserved: [0; 16],
        }))
        .await
    }

    pub async fn ex_get_experiment2487(
        &self,
        category: u8,
        code: &str,
    ) -> Result<p::ExExperiment2487Reply> {
        self.ensure_ex().await?;
        self.execute(&p::ExExperiment2487::new(p::ExExperiment2487Request {
            category,
            code: fixed::<23>(code),
        }))
        .await
    }

    pub async fn ex_get_experiment2488(
        &self,
        category: u8,
        code: &str,
        mode: u16,
    ) -> Result<p::ExExperiment2488Reply> {
        self.ensure_ex().await?;
        self.execute(&p::ExExperiment2488::new(p::ExExperiment2488Request {
            category,
            code: fixed::<23>(code),
            zero1: 0,
            mode,
            zero2: 0,
            zero3: 0,
        }))
        .await
    }

    pub async fn ex_get_history_transaction(
        &self,
        date: u32,
        category: u8,
        code: &str,
    ) -> Result<p::ExGetHistoryTransactionReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetHistoryTransaction::new(
            p::ExGetHistoryTransactionRequest {
                date,
                category,
                code: fixed::<43>(code),
                count: 0x78,
            },
        ))
        .await
    }

    pub async fn ex_get_tick_chart(
        &self,
        category: u8,
        code: &str,
    ) -> Result<p::ExGetTickChartReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetTickChart::new(p::ExGetTickChartRequest {
            category,
            code: fixed::<23>(code),
            reserved: [0; 8],
        }))
        .await
    }

    pub async fn ex_get_history_tick_chart(
        &self,
        date: u32,
        category: u8,
        code: &str,
    ) -> Result<p::ExGetHistoryTickChartReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetHistoryTickChart::new(
            p::ExGetHistoryTickChartRequest {
                date,
                category,
                code: fixed::<23>(code),
                reserved: [0; 6],
                unknown: 0,
            },
        ))
        .await
    }

    pub async fn ex_get_chart_sampling(
        &self,
        category: u8,
        code: &str,
    ) -> Result<p::ExGetChartSamplingReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetChartSampling::new(p::ExGetChartSamplingRequest {
            category: u16::from(category),
            code: fixed::<22>(code),
            one: 0,
            count: 0,
            reserved: [0; 9],
        }))
        .await
    }

    pub async fn ex_get_board_list(
        &self,
        board_type: u16,
        start: u16,
        page_size: u16,
    ) -> Result<p::ExGetBoardListReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetBoardList::new(p::ExGetBoardListRequest {
            page_size,
            board_type,
            start,
            ..Default::default()
        }))
        .await
    }

    pub async fn ex_get_mapping2562(
        &self,
        market: u16,
        start: u32,
        count: u32,
    ) -> Result<p::ExMapping2562Reply> {
        self.ensure_ex().await?;
        self.execute(&p::ExMapping2562::new(p::ExMapping2562Request {
            market,
            start,
            count,
        }))
        .await
    }

    pub async fn ex_get_file_meta(&self, filename: &str) -> Result<p::ExGetFileMetaReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExGetFileMeta::new(p::ExGetFileMetaRequest {
            filename: fixed::<40>(filename),
        }))
        .await
    }

    pub async fn ex_download_file(
        &self,
        filename: &str,
        start: u32,
        size: u32,
    ) -> Result<p::ExDownloadFileReply> {
        self.ensure_ex().await?;
        self.execute(&p::ExDownloadFile::new(p::ExDownloadFileRequest {
            start,
            size,
            filename: fixed::<40>(filename),
        }))
        .await
    }

    pub async fn ex_download_full_file(&self, filename: &str, size: u32) -> Result<Vec<u8>> {
        let limit = if size == 0 {
            self.ex_get_file_meta(filename)
                .await
                .map(|meta| meta.size)
                .unwrap_or(0)
        } else {
            size
        };
        let mut out = Vec::new();
        let mut downloaded = 0u32;
        loop {
            let reply = self
                .ex_download_file(
                    filename,
                    downloaded,
                    u32::from(constants::DefaultDownloadSize),
                )
                .await?;
            if reply.size == 0 {
                break;
            }
            out.extend_from_slice(&reply.data);
            downloaded = downloaded.saturating_add(reply.size);
            if limit != 0 && downloaded >= limit {
                break;
            }
        }
        Ok(out)
    }

    async fn ex_get_table(&self, detail: bool) -> Result<String> {
        self.ensure_ex().await?;
        let mut start = 0u32;
        let mut content = String::new();
        loop {
            let reply = if detail {
                self.execute(&p::ExTableDetail::new(start)).await?
            } else {
                self.execute(&p::ExTable::new(start)).await?
            };
            content.push_str(&reply.content);
            if reply.count == 0 {
                break;
            }
            start = start.saturating_add(reply.count);
        }
        Ok(content)
    }

    #[allow(non_snake_case)]
    pub async fn ExGetTable(&self) -> Result<String> {
        self.ex_table().await
    }

    #[allow(non_snake_case)]
    pub async fn ExGetTableDetail(&self) -> Result<String> {
        self.ex_table_detail().await
    }

    pub async fn ex_table(&self) -> Result<String> {
        self.ex_get_table(false).await
    }

    pub async fn ex_table_detail(&self) -> Result<String> {
        self.ex_get_table(true).await
    }

    // High-level aliases returning plain lists/values.

    pub async fn ex_count(&self) -> Result<u32> {
        Ok(self.ex_get_count().await?.count)
    }

    pub async fn ex_category_list(&self) -> Result<Vec<p::ExCategoryItem>> {
        Ok(self.ex_get_category_list().await?.list)
    }

    pub async fn ex_list(&self, start: u32, count: u16) -> Result<Vec<p::ExListItem>> {
        Ok(self.ex_get_list(start, count).await?.list)
    }

    pub async fn ex_list_extra(
        &self,
        a: u16,
        b: u16,
        count: u16,
    ) -> Result<Vec<p::ExExtraListItem>> {
        Ok(self.ex_get_list_extra(a, b, count).await?.list)
    }

    pub async fn ex_quotes_list(
        &self,
        category: u8,
        start: u16,
        count: u16,
        sort_type: u16,
        reverse: bool,
    ) -> Result<Vec<p::ExQuoteItem>> {
        Ok(self
            .ex_get_quotes_list(category, start, count, sort_type, reverse)
            .await?
            .list)
    }

    pub async fn ex_quote(&self, category: u8, code: &str) -> Result<p::ExQuoteItem> {
        Ok(self.ex_get_quote(category, code).await?.item)
    }

    pub async fn ex_quotes(
        &self,
        categories: &[u8],
        codes: &[&str],
    ) -> Result<Vec<p::ExQuoteItem>> {
        Ok(self.ex_get_quotes(categories, codes).await?.list)
    }

    pub async fn ex_quotes2(
        &self,
        categories: &[u8],
        codes: &[&str],
    ) -> Result<Vec<p::ExQuoteItem>> {
        Ok(self.ex_get_quotes2(categories, codes).await?.list)
    }

    pub async fn ex_kline(
        &self,
        category: u8,
        code: &str,
        period: u16,
        start: u32,
        count: u16,
        times: u16,
    ) -> Result<Vec<p::ExKLineItem>> {
        Ok(self
            .ex_get_kline(category, code, period, start, count, times)
            .await?
            .list)
    }

    pub async fn ex_kline2(
        &self,
        category: u8,
        code: &str,
        period: u16,
        start: u32,
        count: u32,
        times: u16,
    ) -> Result<Vec<p::ExKLineItem>> {
        Ok(self
            .ex_get_kline2(category, code, period, start, count, times)
            .await?
            .list)
    }

    pub async fn ex_history_transaction(
        &self,
        date: u32,
        category: u8,
        code: &str,
    ) -> Result<Vec<p::ExHistoryTransactionItem>> {
        Ok(self
            .ex_get_history_transaction(date, category, code)
            .await?
            .list)
    }

    pub async fn ex_tick_chart(&self, category: u8, code: &str) -> Result<Vec<p::ExTickChartData>> {
        Ok(self.ex_get_tick_chart(category, code).await?.list)
    }

    pub async fn ex_history_tick_chart(
        &self,
        date: u32,
        category: u8,
        code: &str,
    ) -> Result<Vec<p::ExTickChartData>> {
        Ok(self
            .ex_get_history_tick_chart(date, category, code)
            .await?
            .list)
    }

    pub async fn ex_chart_sampling(&self, category: u8, code: &str) -> Result<Vec<f64>> {
        Ok(self.ex_get_chart_sampling(category, code).await?.prices)
    }

    pub async fn ex_board_list(
        &self,
        board_type: u16,
        start: u16,
        page_size: u16,
    ) -> Result<Vec<p::ExBoardListItem>> {
        Ok(self
            .ex_get_board_list(board_type, start, page_size)
            .await?
            .list)
    }

    pub async fn ex_mapping2562(
        &self,
        market: u16,
        start: u32,
        count: u32,
    ) -> Result<Vec<p::ExMapping2562Item>> {
        Ok(self.ex_get_mapping2562(market, start, count).await?.list)
    }

    pub async fn ex_experiment2487(
        &self,
        category: u8,
        code: &str,
    ) -> Result<p::ExExperiment2487Reply> {
        self.ex_get_experiment2487(category, code).await
    }

    pub async fn ex_experiment2488(
        &self,
        category: u8,
        code: &str,
        mode: u16,
    ) -> Result<Vec<p::ExExperiment2488Item>> {
        Ok(self.ex_get_experiment2488(category, code, mode).await?.list)
    }

    // TDX goods semantic aliases (mostly Ex-backed).

    pub async fn goods_count(&self) -> Result<u32> {
        self.ex_count().await
    }

    pub async fn goods_category_list(&self) -> Result<Vec<p::ExCategoryItem>> {
        self.ex_category_list().await
    }

    pub async fn goods_list(&self, start: u32, count: u16) -> Result<Vec<p::ExListItem>> {
        self.ex_list(start, count).await
    }

    pub async fn goods_varieties(
        &self,
        market: u16,
        start: u32,
        count: u32,
    ) -> Result<Vec<p::ExMapping2562Item>> {
        if count > 1000 {
            return Err(Error::InvalidInput(format!(
                "goods varieties count exceeds 1000: {count}"
            )));
        }
        self.ex_mapping2562(market, start, count).await
    }

    pub async fn goods_quote(&self, market: u8, code: &str) -> Result<p::ExQuoteItem> {
        self.ex_quote(market, code).await
    }

    pub async fn goods_quotes(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<Vec<p::ExQuoteItem>> {
        self.ex_quotes(markets, codes).await
    }

    pub async fn goods_quotes_list(
        &self,
        market: u8,
        start: u16,
        count: u16,
        sort_type: u16,
        reverse: bool,
    ) -> Result<Vec<p::ExQuoteItem>> {
        self.ex_quotes_list(market, start, count, sort_type, reverse)
            .await
    }

    pub async fn goods_chart_sampling(&self, market: u8, code: &str) -> Result<Vec<f64>> {
        self.ex_chart_sampling(market, code).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn goods_kline(
        &self,
        market: u8,
        code: &str,
        period: u16,
        start: u32,
        count: u32,
        times: u16,
        adjust: u16,
    ) -> Result<Vec<p::MACSymbolBar>> {
        self.mac_symbol_bars(market, code, period, times, start, count, adjust)
            .await
    }

    pub async fn goods_tick_chart(
        &self,
        market: u8,
        code: &str,
        query_date: u32,
    ) -> Result<Vec<p::MacQuoteChartItem>> {
        Ok(self
            .get_mac_quotes_with_date(market, code, query_date)
            .await?
            .chart_data)
    }

    pub async fn goods_history_transaction(
        &self,
        market: u8,
        code: &str,
        query_date: u32,
        count: u32,
    ) -> Result<Vec<p::MacTransactionItem>> {
        let count = if count == 0 { 2000 } else { count };
        Ok(self
            .get_mac_transactions_with_date(market, code, 0, count as u16, query_date)
            .await?
            .list)
    }
}
