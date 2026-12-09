//! Low-level `Get*` protocol methods on [`crate::Client`].

use gotdx_proto::protocols::{
    Announcement, DownloadFile, DownloadFileRequest, ExchangeAnnouncement, GetAuction,
    GetAuctionRequest, GetChartSampling, GetChartSamplingRequest, GetCompanyCategory,
    GetCompanyCategoryRequest, GetCompanyContent, GetCompanyContentRequest, GetFileMeta,
    GetFileMetaRequest, GetFinanceInfo, GetFinanceInfoRequest, GetHistoryOrders,
    GetHistoryOrdersRequest, GetHistoryTransactionDataWithTrans, GetQuotes, GetQuotesEncrypt,
    GetQuotesEncryptRequest, GetQuotesList, GetQuotesListRequest, GetQuotesRequest,
    GetSecurityBars, GetSecurityBarsOffset, GetSecurityBarsRequest, GetSecurityCount,
    GetSecurityCountRequest, GetSecurityFeature452, GetSecurityFeature452Request, GetSecurityList,
    GetSecurityListOld, GetSecurityListOldRequest, GetSecurityListRequest, GetSecurityQuotes,
    GetSecurityQuotesRequest, GetTopBoard, GetTopBoardRequest, GetTransactionData,
    GetTransactionDataRequest, GetUnusual, GetUnusualRequest, GetXDXRInfo, GetXDXRInfoRequest,
    HeartBeat, Info,
};
use gotdx_proto::protocols::{
    GetHistoryMinuteTimeData, GetHistoryMinuteTimeDataRequest, GetHistoryTransactionData,
    GetHistoryTransactionDataRequest, GetIndexBars, GetIndexBarsRequest, GetIndexInfo,
    GetIndexInfoRequest, GetIndexMomentum, GetIndexMomentumRequest, GetMinuteTimeData,
    GetMinuteTimeDataRequest, GetVolumeProfile, GetVolumeProfileRequest,
};

use crate::client::Client;
use crate::error::Result;

impl Client {
    /// Low-level security count query.
    pub async fn get_security_count(
        &self,
        market: u8,
    ) -> Result<gotdx_proto::protocols::GetSecurityCountReply> {
        self.ensure_connected().await?;
        let protocol = GetSecurityCount::new(GetSecurityCountRequest {
            market: u16::from(market),
            date: 0,
        });
        self.execute(&protocol).await
    }

    /// Low-level paginated security list query.
    pub async fn get_security_list_range(
        &self,
        market: u8,
        start: u32,
        count: u32,
    ) -> Result<gotdx_proto::protocols::GetSecurityListReply> {
        self.ensure_connected().await?;
        let protocol = GetSecurityList::new(GetSecurityListRequest {
            market: u16::from(market),
            start,
            count,
            zero: 0,
        });
        self.execute(&protocol).await
    }

    /// Low-level five-level quote query.
    pub async fn get_security_quotes(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<gotdx_proto::protocols::GetSecurityQuotesReply> {
        self.ensure_connected().await?;
        let stock_list = build_stocks(markets, codes)?;
        let protocol = GetSecurityQuotes::new(GetSecurityQuotesRequest { stock_list });
        self.execute(&protocol).await
    }

    /// Alias of [`Client::get_security_quotes`], matching Go `GetQuotesDetail`.
    pub async fn get_quotes_detail(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<gotdx_proto::protocols::GetSecurityQuotesReply> {
        self.get_security_quotes(markets, codes).await
    }

    /// Low-level sorted quote list.
    pub async fn get_quotes_list(
        &self,
        category: u8,
        start: u16,
        count: u16,
        sort_type: u16,
        reverse: bool,
        filter: u16,
    ) -> Result<gotdx_proto::protocols::GetQuotesListReply> {
        self.ensure_connected().await?;
        let protocol = GetQuotesList::new(GetQuotesListRequest {
            category: u16::from(category),
            sort_type,
            start,
            count,
            sort_reverse: if reverse { 1 } else { 0 },
            mode: 5,
            filter,
            one: 1,
            zero: 0,
        });
        self.execute(&protocol).await
    }

    /// Low-level batch quote snapshot list.
    pub async fn get_quotes(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<gotdx_proto::protocols::GetQuotesReply> {
        self.ensure_connected().await?;
        let stocks = build_stocks(markets, codes)?;
        let protocol = GetQuotes::new(GetQuotesRequest { stocks });
        self.execute(&protocol).await
    }

    /// Low-level K-line query.
    #[allow(clippy::too_many_arguments)]
    pub async fn get_kline(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
        times: u16,
        adjust: u16,
    ) -> Result<gotdx_proto::protocols::GetSecurityBarsReply> {
        self.ensure_connected().await?;
        let protocol = GetSecurityBars::new(GetSecurityBarsRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            category,
            times,
            start,
            count,
            adjust,
            reserved: [0; 8],
        });
        self.execute(&protocol).await
    }

    /// Low-level index K-line query.
    #[allow(clippy::too_many_arguments)]
    pub async fn get_index_bars(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<gotdx_proto::protocols::GetIndexBarsReply> {
        self.ensure_connected().await?;
        let protocol = GetIndexBars::new(GetIndexBarsRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            category,
            times: 1,
            start,
            count,
            adjust: 0,
            reserved: [0; 8],
        });
        self.execute(&protocol).await
    }

    /// Low-level today's minute/tick data.
    pub async fn get_minute_time_data(
        &self,
        market: u8,
        code: &str,
    ) -> Result<gotdx_proto::protocols::GetMinuteTimeDataReply> {
        self.ensure_connected().await?;
        let protocol = GetMinuteTimeData::new(GetMinuteTimeDataRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            start: 0,
            count: gotdx_types::constants::DefaultTickChartCount,
        });
        self.execute(&protocol).await
    }

    /// Low-level paginated tick chart.
    pub async fn get_tick_chart(
        &self,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<gotdx_proto::protocols::GetMinuteTimeDataReply> {
        self.ensure_connected().await?;
        let protocol = GetMinuteTimeData::new(GetMinuteTimeDataRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            start,
            count,
        });
        self.execute(&protocol).await
    }

    /// Low-level historical minute/tick chart.
    pub async fn get_history_minute_time_data(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<gotdx_proto::protocols::GetHistoryMinuteTimeDataReply> {
        self.ensure_connected().await?;
        let protocol = GetHistoryMinuteTimeData::new(GetHistoryMinuteTimeDataRequest {
            date: date as i32,
            market,
            code: gotdx_proto::protocols::code6(code),
        });
        self.execute(&protocol).await
    }

    /// Low-level today's transactions.
    pub async fn get_transaction_data(
        &self,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<gotdx_proto::protocols::GetTransactionDataReply> {
        self.ensure_connected().await?;
        let protocol = GetTransactionData::new(GetTransactionDataRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            start,
            count,
        });
        self.execute(&protocol).await
    }

    /// Low-level historical transactions.
    pub async fn get_history_transaction_data(
        &self,
        date: u32,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<gotdx_proto::protocols::GetHistoryTransactionDataReply> {
        self.ensure_connected().await?;
        let protocol = GetHistoryTransactionData::new(GetHistoryTransactionDataRequest {
            date,
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            start,
            count,
        });
        self.execute(&protocol).await
    }

    /// Low-level index info.
    pub async fn get_index_info(
        &self,
        market: u8,
        code: &str,
    ) -> Result<gotdx_proto::protocols::GetIndexInfoReply> {
        self.ensure_connected().await?;
        let protocol = GetIndexInfo::new(GetIndexInfoRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            zero: 0,
        });
        self.execute(&protocol).await
    }

    /// Low-level index momentum.
    pub async fn get_index_momentum(
        &self,
        market: u8,
        code: &str,
    ) -> Result<gotdx_proto::protocols::GetIndexMomentumReply> {
        self.ensure_connected().await?;
        let protocol = GetIndexMomentum::new(GetIndexMomentumRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
        });
        self.execute(&protocol).await
    }

    /// Low-level volume profile.
    pub async fn get_volume_profile(
        &self,
        market: u8,
        code: &str,
    ) -> Result<gotdx_proto::protocols::GetVolumeProfileReply> {
        self.ensure_connected().await?;
        let protocol = GetVolumeProfile::new(GetVolumeProfileRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
        });
        self.execute(&protocol).await
    }

    /// Low-level auction query.
    pub async fn get_auction(
        &self,
        market: u8,
        code: &str,
        start: u32,
        count: u32,
    ) -> Result<gotdx_proto::protocols::GetAuctionReply> {
        self.ensure_connected().await?;
        let protocol = GetAuction::new(GetAuctionRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            start,
            count,
            ..Default::default()
        });
        self.execute(&protocol).await
    }

    /// Low-level top-board query.
    pub async fn get_top_board(
        &self,
        category: u8,
        size: u8,
    ) -> Result<gotdx_proto::protocols::GetTopBoardReply> {
        self.ensure_connected().await?;
        let protocol = GetTopBoard::new(GetTopBoardRequest {
            category,
            size,
            ..Default::default()
        });
        self.execute(&protocol).await
    }

    /// Low-level unusual-event query.
    pub async fn get_unusual(
        &self,
        market: u8,
        start: u32,
        count: u32,
    ) -> Result<gotdx_proto::protocols::GetUnusualReply> {
        self.ensure_connected().await?;
        let protocol = GetUnusual::new(GetUnusualRequest {
            market: u16::from(market),
            start,
            count,
        });
        self.execute(&protocol).await
    }

    /// Low-level chart-sampling query.
    pub async fn get_chart_sampling(
        &self,
        market: u8,
        code: &str,
    ) -> Result<gotdx_proto::protocols::GetChartSamplingReply> {
        self.ensure_connected().await?;
        let protocol = GetChartSampling::new(GetChartSamplingRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            reserved: [0; 28],
        });
        self.execute(&protocol).await
    }

    /// Low-level encrypted-quote query.
    pub async fn get_quotes_encrypt(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<gotdx_proto::protocols::GetQuotesEncryptReply> {
        self.ensure_connected().await?;
        let stocks = build_stocks(markets, codes)?;
        let protocol = GetQuotesEncrypt::new(GetQuotesEncryptRequest { stocks });
        self.execute(&protocol).await
    }

    /// Low-level old-format security-list query.
    pub async fn get_security_list_old(
        &self,
        market: u8,
        start: u16,
    ) -> Result<gotdx_proto::protocols::GetSecurityListOldReply> {
        self.ensure_connected().await?;
        let protocol = GetSecurityListOld::new(GetSecurityListOldRequest {
            market: u16::from(market),
            start,
        });
        self.execute(&protocol).await
    }

    /// Low-level historical order-book query.
    pub async fn get_history_orders(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<gotdx_proto::protocols::GetHistoryOrdersReply> {
        self.ensure_connected().await?;
        let protocol = GetHistoryOrders::new(GetHistoryOrdersRequest {
            date,
            market,
            code: gotdx_proto::protocols::code6(code),
        });
        self.execute(&protocol).await
    }

    /// Low-level F10 category query.
    pub async fn get_company_categories(
        &self,
        market: u8,
        code: &str,
    ) -> Result<gotdx_proto::protocols::GetCompanyCategoryReply> {
        self.ensure_connected().await?;
        let protocol = GetCompanyCategory::new(GetCompanyCategoryRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            zero: 0,
        });
        self.execute(&protocol).await
    }

    /// Low-level F10 content query.
    pub async fn get_company_content(
        &self,
        market: u8,
        code: &str,
        filename: &str,
        start: u32,
        length: u32,
    ) -> Result<gotdx_proto::protocols::GetCompanyContentReply> {
        self.ensure_connected().await?;
        let mut file = [0u8; 80];
        let bytes = filename.as_bytes();
        file[..bytes.len().min(80)].copy_from_slice(&bytes[..bytes.len().min(80)]);
        let protocol = GetCompanyContent::new(GetCompanyContentRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            zero: 0,
            filename: file,
            start,
            length,
            zero2: 0,
        });
        self.execute(&protocol).await
    }

    /// Low-level dividend / share-change history query.
    pub async fn get_xdxr_info(
        &self,
        market: u8,
        code: &str,
    ) -> Result<gotdx_proto::protocols::GetXDXRInfoReply> {
        self.ensure_connected().await?;
        let protocol = GetXDXRInfo::new(GetXDXRInfoRequest {
            one: 1,
            market,
            code: gotdx_proto::protocols::code6(code),
        });
        self.execute(&protocol).await
    }

    /// Low-level file metadata query.
    pub async fn get_file_meta(
        &self,
        filename: &str,
    ) -> Result<gotdx_proto::protocols::GetFileMetaReply> {
        self.ensure_connected().await?;
        let mut name = [0u8; 40];
        let bytes = filename.as_bytes();
        name[..bytes.len().min(40)].copy_from_slice(&bytes[..bytes.len().min(40)]);
        let protocol = GetFileMeta::new(GetFileMetaRequest { filename: name });
        self.execute(&protocol).await
    }

    /// Low-level chunked file download.
    pub async fn download_file(
        &self,
        filename: &str,
        start: u32,
        size: u32,
    ) -> Result<gotdx_proto::protocols::DownloadFileReply> {
        self.ensure_connected().await?;
        let mut name = [0u8; 300];
        let bytes = filename.as_bytes();
        name[..bytes.len().min(300)].copy_from_slice(&bytes[..bytes.len().min(300)]);
        let protocol = DownloadFile::new(DownloadFileRequest {
            start,
            size,
            filename: name,
        });
        self.execute(&protocol).await
    }

    /// Low-level heartbeat query.
    pub async fn get_server_heartbeat(&self) -> Result<gotdx_proto::protocols::HeartBeatReply> {
        self.ensure_connected().await?;
        self.execute(&HeartBeat::new()).await
    }

    /// Low-level exchange announcement query.
    pub async fn get_exchange_announcement(
        &self,
    ) -> Result<gotdx_proto::protocols::ExchangeAnnouncementReply> {
        self.ensure_connected().await?;
        self.execute(&ExchangeAnnouncement::new()).await
    }

    /// Low-level service announcement query.
    pub async fn get_announcement(&self) -> Result<gotdx_proto::protocols::AnnouncementReply> {
        self.ensure_connected().await?;
        self.execute(&Announcement::new()).await
    }

    /// Low-level server info query.
    pub async fn get_server_info(&self) -> Result<gotdx_proto::protocols::InfoReply> {
        self.ensure_connected().await?;
        self.execute(&Info::new()).await
    }

    /// Low-level feature452 query.
    pub async fn get_security_feature452(
        &self,
        start: u32,
        count: u32,
    ) -> Result<gotdx_proto::protocols::GetSecurityFeature452Reply> {
        self.ensure_connected().await?;
        let protocol = GetSecurityFeature452::new(GetSecurityFeature452Request {
            start,
            count,
            one: 1,
            zero: 0,
        });
        self.execute(&protocol).await
    }

    /// Low-level offset K-line query (delta-encoded prices).
    #[allow(clippy::too_many_arguments)]
    pub async fn get_security_bars_offset(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
        times: u16,
        adjust: u16,
    ) -> Result<gotdx_proto::protocols::GetSecurityBarsReply> {
        self.ensure_connected().await?;
        let protocol = GetSecurityBarsOffset::new(GetSecurityBarsRequest {
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            category,
            times,
            start,
            count,
            adjust,
            reserved: [0; 8],
        });
        self.execute(&protocol).await
    }

    /// Low-level direction-aware historical transactions.
    pub async fn get_history_transaction_data_with_trans(
        &self,
        date: u32,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<gotdx_proto::protocols::GetHistoryTransactionDataWithTransReply> {
        self.ensure_connected().await?;
        let protocol = GetHistoryTransactionDataWithTrans::new(GetHistoryTransactionDataRequest {
            date,
            market: u16::from(market),
            code: gotdx_proto::protocols::code6(code),
            start,
            count,
        });
        self.execute(&protocol).await
    }

    /// Low-level finance info (used for turnover).
    pub async fn get_finance_info(
        &self,
        market: u8,
        code: &str,
    ) -> Result<gotdx_proto::protocols::GetFinanceInfoReply> {
        self.ensure_connected().await?;
        let protocol = GetFinanceInfo::new(GetFinanceInfoRequest {
            one: 1,
            market,
            code: gotdx_proto::protocols::code6(code),
        });
        self.execute(&protocol).await
    }
}

pub(crate) fn build_stocks(
    markets: &[u8],
    codes: &[&str],
) -> Result<Vec<gotdx_proto::protocols::Stock>> {
    if markets.len() != codes.len() {
        return Err(crate::Error::MarketCodeCount);
    }
    Ok(markets
        .iter()
        .copied()
        .zip(codes.iter().copied())
        .map(|(market, code)| gotdx_proto::protocols::Stock {
            market,
            code: code.to_string(),
        })
        .collect())
}
