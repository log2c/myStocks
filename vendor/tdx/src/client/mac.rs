//! Typed asynchronous API for the MAC quotation family.
//!
//! Wrap a connected [`super::StandardClient`] with [`Client::new`]. Unlike the
//! standard-quote client, MAC servers accept requests without a separate
//! decision on the setup handshake: the mobile client sends none, and replies on
//! the socket may belong to other request types (for example `0x1226`), which
//! the transport routes by identifier so a stray reply never fails a request.

use tokio::net::ToSocketAddrs;

use crate::protocol::{self, mac, Frame};
use crate::Result;

use super::StandardClient;

/// High-level asynchronous API for MAC market data.
pub struct Client {
    inner: StandardClient,
}

impl Client {
    /// Connect to a standard quotation server without any automatic handshake.
    pub async fn connect(addr: impl ToSocketAddrs) -> Result<Self> {
        Ok(Self::new(StandardClient::connect(addr).await?))
    }

    /// Wrap an already-connected standard transport.
    pub fn new(inner: StandardClient) -> Self {
        Self { inner }
    }

    /// Borrow the underlying transport.
    pub fn inner(&self) -> &StandardClient {
        &self.inner
    }

    /// Recover the underlying transport.
    pub fn into_inner(self) -> StandardClient {
        self.inner
    }

    /// Send the standard setup handshake without awaiting its reply.
    ///
    /// Useful before paging the security directory over the same connection.
    pub async fn setup(&self) -> Result<()> {
        self.inner
            .write_untracked(&protocol::standard::Request::Connect.frame()?)
            .await
    }

    /// Send the ExHq login handshake without awaiting its reply.
    ///
    /// Extended servers expect it once per connection before count/list/detail
    /// requests, so a caller that owns the connection should send it first.
    pub async fn login(&self) -> Result<()> {
        self.inner
            .write_untracked(&protocol::exhq::frame_setup())
            .await
    }

    /// Set the timeout applied to later requests.
    pub fn set_request_timeout(&self, duration: std::time::Duration) {
        self.inner.set_request_timeout(duration);
    }

    /// Close the connection.
    pub async fn close(&self) -> Result<()> {
        self.inner.close().await
    }

    async fn send(&self, frame: &Frame) -> Result<crate::protocol::Response> {
        let response = self.inner.request(frame).await?;
        if response.r#type != frame.r#type {
            return Err(crate::Error::InvalidFrame(format!(
                "response type {:#06x} does not match request type {:#06x}",
                response.r#type, frame.r#type
            )));
        }
        Ok(response)
    }

    /// Fetch a batch of quotes with the requested dynamic fields.
    ///
    /// Symbols are `(wire market, code)` pairs; the caller must keep a batch at
    /// or below the server limit, which this crate does not impose.
    pub async fn quotes(
        &self,
        bitmap: mac::FieldBitmap,
        stocks: &[(u16, &str)],
    ) -> Result<mac::MacQuotesReply> {
        let frame = mac::frame_quotes(bitmap, stocks)?;
        let response = self.send(&frame).await?;
        mac::decode_quotes(&response.data)
    }

    /// Fetch one page of sorted board members with the requested fields.
    pub async fn board_quotes(
        &self,
        request: mac::MacBoardQuotesRequest,
    ) -> Result<mac::MacQuotesReply> {
        let frame = mac::frame_board_quotes(request)?;
        let response = self.send(&frame).await?;
        mac::decode_quotes(&response.data)
    }

    /// Fetch one page of the board directory.
    pub async fn board_list(
        &self,
        request: mac::MacBoardListRequest,
    ) -> Result<mac::MacBoardListReply> {
        let frame = mac::frame_board_list(request)?;
        let response = self.send(&frame).await?;
        mac::decode_board_list(&response.data)
    }

    /// Fetch one page of board membership without quotes.
    pub async fn board_members(
        &self,
        board_code: u32,
        sort_type: u16,
        start: u32,
        page_size: u8,
        sort_order: u16,
    ) -> Result<mac::MacBoardMembersReply> {
        let frame = mac::frame_board_members(board_code, sort_type, start, page_size, sort_order)?;
        let response = self.send(&frame).await?;
        mac::decode_board_members(&response.data)
    }

    /// Fetch one page of K-lines.
    pub async fn bars(
        &self,
        request: mac::MacBarsRequest,
        code: &str,
    ) -> Result<mac::MacBarsReply> {
        let frame = mac::frame_bars(request, code)?;
        let response = self.send(&frame).await?;
        mac::decode_bars(&response.data)
    }

    /// Fetch up to five sessions of minute ticks.
    pub async fn tick_charts(
        &self,
        request: mac::MacTickChartsRequest,
        code: &str,
    ) -> Result<mac::MacTickChartsReply> {
        let frame = mac::frame_tick_charts(request, code)?;
        let response = self.send(&frame).await?;
        mac::decode_tick_charts(&response.data)
    }
}
