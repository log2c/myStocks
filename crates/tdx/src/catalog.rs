//! Directory paging and progressive search cache. Scans never use quotation lanes.
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};

use tokio::{
    sync::{Mutex, Notify},
    time::Instant,
};

use gotdx::proto::{
    MacBoardMembersQuotesDynamic, MacBoardMembersQuotesDynamicRequest, exchange_mac_board_code,
};

use crate::{Error, Result, TdxClient, client::map_gotdx_error, dto::*, map, network::Context};

#[derive(Default)]
struct CatalogState {
    items: Vec<CatalogEntry>,
    expires: Option<Instant>,
    warnings: Vec<String>,
    loading_extended: bool,
    finished: bool,
}
#[derive(Default)]
pub(crate) struct CatalogCache {
    state: Mutex<CatalogState>,
    boards: Mutex<HashMap<BoardKind, (Vec<Board>, Instant)>>,
    loading: AtomicBool,
    generation: AtomicU64,
    changed: Notify,
}
impl CatalogCache {
    pub async fn clear(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        *self.state.lock().await = CatalogState::default();
        self.boards.lock().await.clear();
        self.loading.store(false, Ordering::Release);
        self.changed.notify_waiters();
    }
}

impl TdxClient {
    pub async fn board_list_page(
        &self,
        kind: BoardKind,
        start: u16,
        count: u16,
    ) -> Result<BoardPage> {
        self.board_page(kind, start, count, &self.context()).await
    }
    async fn board_page(
        &self,
        kind: BoardKind,
        start: u16,
        count: u16,
        context: &Context,
    ) -> Result<BoardPage> {
        if count == 0 || count > 150 {
            return Err(Error::InvalidRequest(
                "board page size must be 1..=150".into(),
            ));
        }
        let client = self.client(MarketFamily::Main);
        let reply = self
            .run(context, "TDX board list", async {
                client.get_mac_board_list(kind as u16, start, count).await
            })
            .await?;
        map::board_page(&reply)
    }
    pub async fn board_list(&self, kind: BoardKind) -> Result<Vec<Board>> {
        self.board_list_with_context(kind, &self.context()).await
    }
    async fn board_list_with_context(
        &self,
        kind: BoardKind,
        context: &Context,
    ) -> Result<Vec<Board>> {
        let ttl = self.config().catalog_ttl;
        if let Some((boards, at)) = self.inner.catalog.boards.lock().await.get(&kind).cloned()
            && at.elapsed() < ttl
        {
            return Ok(boards);
        }
        let epoch = self.epoch(MarketFamily::Main);
        let mut items = Vec::new();
        let mut start = 0u32;
        let mut seen = HashSet::new();
        while start < 10000 {
            let page = self
                .board_page(kind, start as u16, (10000 - start).min(150) as u16, context)
                .await?;
            let count = page.items.len() as u32;
            if count == 0 {
                break;
            }
            let before = items.len();
            for board in page.items {
                if seen.insert(board.symbol.clone()) {
                    items.push(board);
                }
            }
            if items.len() == before {
                return Err(Error::Data("board server repeated a page".into()));
            }
            start += count;
            if page.total > 0 && start >= page.total as u32 {
                break;
            }
        }
        if epoch == self.epoch(MarketFamily::Main) {
            self.inner
                .catalog
                .boards
                .lock()
                .await
                .insert(kind, (items.clone(), Instant::now()));
        }
        Ok(items)
    }
    pub async fn board_members(
        &self,
        board: &Symbol,
        query: BoardMembersRequest,
    ) -> Result<Vec<CatalogEntry>> {
        validate_member_query(board, &query)?;
        let context = self.context();
        let mut items = Vec::new();
        let mut offset = 0;
        let mut seen = HashSet::new();
        while offset < query.count {
            let page_query = BoardMembersRequest {
                start: query
                    .start
                    .checked_add(offset)
                    .ok_or_else(|| Error::InvalidRequest("member offset overflow".into()))?,
                count: (query.count - offset).min(80),
                ..query
            };
            let client = self.client(board.family);
            let reply = self
                .run(&context, "TDX board members", async {
                    client
                        .get_mac_board_members(
                            &board.code,
                            page_query.sort_field,
                            page_query.start,
                            page_query.count as u8,
                            u16::from(page_query.order.wire()),
                        )
                        .await
                })
                .await?;
            let (total, page) = map::board_members(board.family, &reply)?;
            let count = page.len() as u32;
            if count == 0 {
                break;
            }
            let before = items.len();
            for item in page {
                if seen.insert(item.symbol.clone()) {
                    items.push(item);
                }
            }
            if items.len() == before {
                return Err(Error::Data("membership server repeated a page".into()));
            }
            offset += count;
            if query.start + offset >= total {
                break;
            }
        }
        Ok(items)
    }
    pub async fn board_member_quotes(
        &self,
        board: &Symbol,
        query: BoardMembersRequest,
        bitmap: FieldBitmap,
    ) -> Result<RawQuotePage> {
        self.member_quotes_with_context(board, query, bitmap, &self.context())
            .await
    }
    pub(crate) async fn member_quotes_with_context(
        &self,
        board: &Symbol,
        query: BoardMembersRequest,
        bitmap: FieldBitmap,
        context: &Context,
    ) -> Result<RawQuotePage> {
        validate_member_query(board, &query)?;
        let mut result = RawQuotePage {
            bitmap,
            total: 0,
            items: Vec::new(),
        };
        let mut seen = HashSet::new();
        let mut offset = 0;
        let mut response_bitmap = None;
        while offset < query.count {
            let page_query = BoardMembersRequest {
                start: query
                    .start
                    .checked_add(offset)
                    .ok_or_else(|| Error::InvalidRequest("member offset overflow".into()))?,
                count: (query.count - offset).min(80),
                ..query
            };
            let board_code = exchange_mac_board_code(&board.code)
                .map_err(|error| map_gotdx_error(gotdx::Error::Protocol(error)))?;
            let request = MacBoardMembersQuotesDynamicRequest {
                board_code,
                sort_type: page_query.sort_field,
                start: page_query.start,
                page_size: page_query.count as u8,
                sort_order: page_query.order.wire(),
                filter: page_query.filter,
                field_bitmap: bitmap.0,
                ..Default::default()
            };
            let client = self.client(board.family);
            let reply = self
                .run(context, "TDX board quotes", async {
                    client
                        .execute_protocol(&MacBoardMembersQuotesDynamic::new(request))
                        .await
                })
                .await?;
            let page = map::board_member_quotes(board.family, bitmap, &reply)?;
            if response_bitmap.is_some_and(|bits| bits != page.bitmap) {
                return Err(Error::Data(
                    "member quote field bitmap changed across pages".into(),
                ));
            }
            response_bitmap = Some(page.bitmap);
            result.bitmap = page.bitmap;
            result.total = page.total;
            let count = page.items.len() as u32;
            if count == 0 {
                break;
            }
            let before = result.items.len();
            for item in page.items {
                if seen.insert(item.symbol.clone()) {
                    result.items.push(item);
                }
            }
            if result.items.len() == before {
                return Err(Error::Data("member quote server repeated a page".into()));
            }
            offset += count;
            if query.start + offset >= result.total {
                break;
            }
        }
        Ok(result)
    }
    pub async fn security_count(&self, market: u16) -> Result<u16> {
        let market = u8::try_from(market)
            .map_err(|_| Error::InvalidRequest("security market exceeds one byte".into()))?;
        let client = self.standard_client();
        self.run(&self.context(), "TDX security count", async {
            client.stock_count(market).await
        })
        .await
    }
    pub async fn security_list_page(
        &self,
        market: u16,
        start: u32,
        count: u32,
    ) -> Result<Vec<Security>> {
        self.security_page(market, start, count, &self.context())
            .await
    }
    async fn security_page(
        &self,
        market: u16,
        start: u32,
        count: u32,
        context: &Context,
    ) -> Result<Vec<Security>> {
        let wire_market = u8::try_from(market)
            .map_err(|_| Error::InvalidRequest("security market exceeds one byte".into()))?;
        let client = self.standard_client();
        let reply = self
            .run(context, "TDX security list", async {
                client
                    .get_security_list_range(wire_market, start, count)
                    .await
            })
            .await?;
        reply
            .list
            .iter()
            .map(|item| map::security_for_market(MarketFamily::Main, market, item))
            .collect()
    }
    pub async fn security_list(&self, market: u16) -> Result<Vec<Security>> {
        self.securities_with_context(market, &self.context()).await
    }
    async fn securities_with_context(
        &self,
        market: u16,
        context: &Context,
    ) -> Result<Vec<Security>> {
        let wire_market = u8::try_from(market)
            .map_err(|_| Error::InvalidRequest("security market exceeds one byte".into()))?;
        let client = self.standard_client();
        let total = u32::from(
            self.run(context, "TDX security count", async {
                client.stock_count(wire_market).await
            })
            .await?,
        );
        let mut items = Vec::new();
        let mut start = 0;
        let mut seen = HashSet::new();
        while start < total {
            let page = self
                .security_page(market, start, (total - start).min(1000), context)
                .await?;
            if page.is_empty() {
                break;
            }
            start += page.len() as u32;
            let before = items.len();
            for item in page {
                if seen.insert(item.symbol.clone()) {
                    items.push(item);
                }
            }
            if items.len() == before {
                return Err(Error::Data("security server repeated a page".into()));
            }
        }
        Ok(items)
    }
    pub async fn extended_count(&self) -> Result<u32> {
        let client = self.extended_client();
        self.run(&self.context(), "TDX extended count", async {
            client.ex_count().await
        })
        .await
    }
    pub async fn extended_categories(&self) -> Result<Vec<ExtendedCategory>> {
        let client = self.extended_client();
        let items = self
            .run(&self.context(), "TDX extended categories", async {
                client.ex_category_list().await
            })
            .await?;
        Ok(items.iter().map(map::extended_category).collect())
    }
    pub async fn extended_list_page(
        &self,
        start: u32,
        count: u16,
    ) -> Result<Vec<ExtendedSecurity>> {
        Ok(self.extended_page(start, count, &self.context()).await?.1)
    }
    /// Returns `(wire row count, canonical rows)`. The wire count drives paging
    /// because malformed extended rows are filtered out of the canonical list.
    async fn extended_page(
        &self,
        start: u32,
        count: u16,
        context: &Context,
    ) -> Result<(usize, Vec<ExtendedSecurity>)> {
        if count == 0 || count > 1000 {
            return Err(Error::InvalidRequest(
                "extended page must request 1..=1000 entries".into(),
            ));
        }
        let client = self.extended_client();
        let reply = self
            .run(context, "TDX extended list", async {
                client.ex_get_list(start, count).await
            })
            .await?;
        if reply.start != start {
            return Err(Error::Data(
                "extended list offset does not match request".into(),
            ));
        }
        // The extended directory contains separator/placeholder rows whose
        // codes are not canonical symbols; skip those instead of discarding a
        // whole 100k-row catalog page for one malformed entry.
        let received = reply.list.len();
        Ok((
            received,
            reply
                .list
                .iter()
                .filter_map(|item| map::extended_symbol(item).ok())
                .collect(),
        ))
    }
    pub async fn extended_list(&self) -> Result<Vec<ExtendedSecurity>> {
        self.extended_with_context(&self.context()).await
    }
    async fn extended_with_context(&self, context: &Context) -> Result<Vec<ExtendedSecurity>> {
        let client = self.extended_client();
        let total = self
            .run(context, "TDX extended count", async {
                client.ex_count().await
            })
            .await?;
        if total > 200000 {
            return Err(Error::Data("extended catalog exceeds 200000 rows".into()));
        }
        let mut start = 0;
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        // ExCount is an advertised upper bound. Servers may cap pages or end early.
        while start < total {
            let (received, page) = self
                .extended_page(start, (total - start).min(1000) as u16, context)
                .await?;
            if received == 0 {
                break;
            }
            start += received as u32;
            for item in page {
                if seen.insert(item.symbol.clone()) {
                    items.push(item);
                }
            }
        }
        Ok(items)
    }

    /// Start a progressive catalog load. A mainland search can finish before the
    /// large extended directory; all successful sources remain visible on errors.
    pub fn warm_catalog(&self) {
        let cache = &self.inner.catalog;
        if cache.loading.swap(true, Ordering::AcqRel) {
            return;
        }
        let generation = cache.generation.load(Ordering::Acquire);
        let client = self.with_request_options(crate::RequestOptions::default());
        tokio::spawn(async move {
            client.scan_catalog(generation).await;
        });
    }
    async fn scan_catalog(&self, generation: u64) {
        let context = self.context();
        // Three mainland markets are scanned together; fill the small standard
        // pool first so they do not queue behind a single dial.
        let _ = self
            .run(&context, "prefill directory pool", async {
                self.standard_client().prefill().await
            })
            .await;
        let epochs = [
            self.epoch(MarketFamily::Main),
            self.epoch(MarketFamily::Extended),
        ];
        let mainland = async {
            let (sz, sh, bj, boards) = tokio::join!(
                self.securities_with_context(0, &context),
                self.securities_with_context(1, &context),
                self.securities_with_context(2, &context),
                self.board_list_with_context(BoardKind::All, &context)
            );
            let mut items = Vec::new();
            let mut warnings = Vec::new();
            for (market, result) in [(0, sz), (1, sh), (2, bj)] {
                match result {
                    Ok(securities) => items.extend(securities.into_iter().map(|s| CatalogEntry {
                        kind: if s.symbol.market == 1 && s.symbol.code.starts_with("88") {
                            CatalogKind::Board
                        } else {
                            CatalogKind::Security
                        },
                        symbol: s.symbol,
                        name: s.name,
                    })),
                    Err(error) => warnings.push(format!("market {market}: {error}")),
                }
            }
            match boards {
                Ok(boards) => items.extend(boards.into_iter().map(|b| CatalogEntry {
                    symbol: b.symbol,
                    name: b.name,
                    kind: CatalogKind::Board,
                })),
                Err(error) => warnings.push(format!("boards: {error}")),
            }
            dedup_entries(&mut items);
            if !items.is_empty() && self.scan_current(generation, epochs) {
                let mut state = self.inner.catalog.state.lock().await;
                state.items = items.clone();
                state.warnings = warnings.clone();
                state.loading_extended = true;
                state.expires = Some(Instant::now() + Duration::from_secs(120));
                state.finished = false;
                drop(state);
                self.inner.catalog.changed.notify_waiters();
            }
            (items, warnings)
        };
        let ((mut items, mut warnings), extended) =
            tokio::join!(mainland, self.extended_with_context(&context));
        if !self.scan_current(generation, epochs) {
            if self.inner.catalog.generation.load(Ordering::Acquire) == generation {
                self.inner.catalog.loading.store(false, Ordering::Release);
                self.inner.catalog.changed.notify_waiters();
            }
            return;
        }
        match extended {
            Ok(securities) => items.extend(securities.into_iter().map(|s| CatalogEntry {
                symbol: s.symbol,
                name: s.name,
                kind: CatalogKind::Extended,
            })),
            Err(error) => warnings.push(format!("extended market: {error}")),
        }
        dedup_entries(&mut items);
        let ttl = if warnings.is_empty() {
            self.config().catalog_ttl
        } else {
            Duration::from_secs(60)
        };
        let mut state = self.inner.catalog.state.lock().await;
        *state = CatalogState {
            items,
            expires: Some(Instant::now() + ttl),
            warnings,
            loading_extended: false,
            finished: true,
        };
        drop(state);
        self.inner.catalog.loading.store(false, Ordering::Release);
        self.inner.catalog.changed.notify_waiters();
    }
    fn scan_current(&self, generation: u64, epochs: [u64; 2]) -> bool {
        self.inner.catalog.generation.load(Ordering::Acquire) == generation
            && self.epoch(MarketFamily::Main) == epochs[0]
            && self.epoch(MarketFamily::Extended) == epochs[1]
    }
    pub async fn search(&self, keyword: &str, count: usize) -> Result<SearchResult> {
        let keyword = keyword.trim().to_uppercase();
        if keyword.is_empty() {
            return Ok(SearchResult {
                items: Vec::new(),
                warnings: Vec::new(),
                loading_extended: false,
            });
        }
        let context = self.context();
        loop {
            let notified = self.inner.catalog.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let state = self.inner.catalog.state.lock().await;
            if state.expires.is_some_and(|expiry| expiry > Instant::now()) {
                if state.items.is_empty() && state.finished {
                    return Err(Error::Data(state.warnings.join("; ")));
                }
                if !state.items.is_empty() {
                    let mut items: Vec<_> = state
                        .items
                        .iter()
                        .filter(|item| {
                            item.name.to_uppercase().contains(&keyword)
                                || item.symbol.code.to_uppercase().contains(&keyword)
                                || item.symbol.canonical().to_uppercase().contains(&keyword)
                        })
                        .cloned()
                        .collect();
                    let score = |item: &CatalogEntry| {
                        let name = item.name.to_uppercase();
                        let code = item.symbol.code.to_uppercase();
                        if code == keyword || name == keyword {
                            0
                        } else if code.starts_with(&keyword) || name.starts_with(&keyword) {
                            1
                        } else {
                            2
                        }
                    };
                    items.sort_by(|a, b| score(a).cmp(&score(b)).then(a.symbol.cmp(&b.symbol)));
                    items.truncate(if (1..=100).contains(&count) {
                        count
                    } else {
                        30
                    });
                    return Ok(SearchResult {
                        items,
                        warnings: state.warnings.clone(),
                        loading_extended: state.loading_extended,
                    });
                }
            }
            drop(state);
            self.warm_catalog();
            context
                .run("wait security catalog", async {
                    notified.await;
                    Ok(())
                })
                .await?;
        }
    }
}
fn validate_member_query(board: &Symbol, query: &BoardMembersRequest) -> Result<()> {
    board.validate()?;
    exchange_mac_board_code(&board.code)
        .map_err(|error| map_gotdx_error(gotdx::Error::Protocol(error)))?;
    if query.count == 0 || query.count > 10000 || query.start.checked_add(query.count).is_none() {
        return Err(Error::InvalidRequest(
            "member count must be 1..=10000 and offset must fit u32".into(),
        ));
    }
    Ok(())
}
fn dedup_entries(items: &mut Vec<CatalogEntry>) {
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.symbol.clone()));
}
