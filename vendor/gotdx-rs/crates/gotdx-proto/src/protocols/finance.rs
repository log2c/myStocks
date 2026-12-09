use crate::codec::Reader;
use crate::protocols::common::Protocol;
use crate::wire::{ReqHeader, RespHeader, KMSG_FINANCEINFO};
use crate::Result;

/// Request for finance/float-share info.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetFinanceInfoRequest {
    pub one: u16,
    pub market: u8,
    pub code: [u8; 6],
}

/// Finance info reply (fields kept in protocol order).
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetFinanceInfoReply {
    pub num: u16,
    pub market: u8,
    pub code: String,
    pub float_shares: f32,
    pub province: u16,
    pub industry: u16,
    pub updated_date: u32,
    #[cfg_attr(feature = "serde", serde(rename = "IPODate"))]
    pub ipo_date: u32,
    pub total_shares: f32,
    pub state_shares: f32,
    pub sponsor_legal_shares: f32,
    pub legal_shares: f32,
    pub b_shares: f32,
    pub h_shares: f32,
    #[cfg_attr(feature = "serde", serde(rename = "EPS"))]
    pub eps: f32,
    pub total_assets: f32,
    pub current_assets: f32,
    pub fixed_assets: f32,
    pub intangible_assets: f32,
    pub shareholder_count: f32,
    pub current_liabilities: f32,
    pub long_term_liabilities: f32,
    pub capital_reserve: f32,
    pub total_equity: f32,
    pub operating_revenue: f32,
    pub operating_cost: f32,
    pub accounts_receivable: f32,
    pub operating_profit: f32,
    pub investment_income: f32,
    pub net_cash_flow: f32,
    pub total_cash_inflow: f32,
    pub inventory: f32,
    pub total_profit: f32,
    pub after_tax_profit: f32,
    pub net_profit: f32,
    pub undistributed_profit: f32,
    pub net_assets_per_share: f32,
    pub reserved2: f32,
}

/// Finance-info protocol.
#[derive(Debug, Clone)]
pub struct GetFinanceInfo {
    header: ReqHeader,
    request: GetFinanceInfoRequest,
}

impl GetFinanceInfo {
    pub fn new(mut request: GetFinanceInfoRequest) -> Self {
        if request.one == 0 {
            request.one = 1;
        }
        let mut header = ReqHeader::new(KMSG_FINANCEINFO);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(mut request: GetFinanceInfoRequest, seq_id: u32) -> Self {
        if request.one == 0 {
            request.one = 1;
        }
        let mut header = ReqHeader::with_seq(KMSG_FINANCEINFO, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetFinanceInfoRequest {
        &self.request
    }
}

impl Protocol for GetFinanceInfo {
    type Reply = GetFinanceInfoReply;

    fn method(&self) -> u16 {
        KMSG_FINANCEINFO
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(9);
        payload.extend_from_slice(&self.request.one.to_le_bytes());
        payload.push(self.request.market);
        payload.extend_from_slice(&self.request.code);
        Ok(crate::protocols::common::frame(&self.header, 11, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let num = reader.u16()?;
        let market = reader.u8()?;
        let code = String::from_utf8_lossy(reader.take(6)?)
            .trim_end_matches('\0')
            .to_string();
        let float_shares = reader.f32()?;
        let province = reader.u16()?;
        let industry = reader.u16()?;
        let updated_date = reader.u32()?;
        let ipo_date = reader.u32()?;
        let total_shares = reader.f32()?;
        let state_shares = reader.f32()?;
        let sponsor_legal_shares = reader.f32()?;
        let legal_shares = reader.f32()?;
        let b_shares = reader.f32()?;
        let h_shares = reader.f32()?;
        let eps = reader.f32()?;
        let total_assets = reader.f32()?;
        let current_assets = reader.f32()?;
        let fixed_assets = reader.f32()?;
        let intangible_assets = reader.f32()?;
        let shareholder_count = reader.f32()?;
        let current_liabilities = reader.f32()?;
        let long_term_liabilities = reader.f32()?;
        let capital_reserve = reader.f32()?;
        let total_equity = reader.f32()?;
        let operating_revenue = reader.f32()?;
        let operating_cost = reader.f32()?;
        let accounts_receivable = reader.f32()?;
        let operating_profit = reader.f32()?;
        let investment_income = reader.f32()?;
        let net_cash_flow = reader.f32()?;
        let total_cash_inflow = reader.f32()?;
        let inventory = reader.f32()?;
        let total_profit = reader.f32()?;
        let after_tax_profit = reader.f32()?;
        let net_profit = reader.f32()?;
        let undistributed_profit = reader.f32()?;
        let net_assets_per_share = reader.f32()?;
        let reserved2 = reader.f32()?;

        Ok(GetFinanceInfoReply {
            num,
            market,
            code,
            float_shares,
            province,
            industry,
            updated_date,
            ipo_date,
            total_shares,
            state_shares,
            sponsor_legal_shares,
            legal_shares,
            b_shares,
            h_shares,
            eps,
            total_assets,
            current_assets,
            fixed_assets,
            intangible_assets,
            shareholder_count,
            current_liabilities,
            long_term_liabilities,
            capital_reserve,
            total_equity,
            operating_revenue,
            operating_cost,
            accounts_receivable,
            operating_profit,
            investment_income,
            net_cash_flow,
            total_cash_inflow,
            inventory,
            total_profit,
            after_tax_profit,
            net_profit,
            undistributed_profit,
            net_assets_per_share,
            reserved2,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocols::common::Protocol;

    #[test]
    fn request_layout() {
        let protocol = GetFinanceInfo::with_seq(
            GetFinanceInfoRequest {
                one: 0,
                market: 0,
                code: *b"000001",
            },
            1,
        );
        assert_eq!(protocol.request().one, 1);
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 21);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 11);
    }
}
