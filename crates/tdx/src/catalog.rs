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

use crate::{Error, Result, TdxClient, dto::*, network::Context, protocol};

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
        let request = protocol::board_list_request(kind, start, count)?;
        let body = self
            .exchange(MarketFamily::Main, LaneKind::Scan, &request, context)
            .await?;
        protocol::parse_board_list(MarketFamily::Main, &body)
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
            let request = protocol::board_members_request(&board.code, &page_query, None)?;
            let body = self
                .exchange(board.family, LaneKind::Bulk, &request, &context)
                .await?;
            let (total, page) = protocol::parse_board_members(board.family, &body)?;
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
            let request = protocol::board_members_request(&board.code, &page_query, Some(bitmap))?;
            let body = self
                .exchange(board.family, LaneKind::Bulk, &request, context)
                .await?;
            let page = protocol::parse_quotes(board.family, protocol::BOARD_MEMBERS, &body)?;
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
        let body = self
            .exchange(
                MarketFamily::Main,
                LaneKind::Scan,
                &protocol::security_count_request(market),
                &self.context(),
            )
            .await?;
        protocol::parse_security_count(&body)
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
        let request = protocol::security_list_request(market, start, count)?;
        let body = self
            .exchange(MarketFamily::Main, LaneKind::Scan, &request, context)
            .await?;
        protocol::parse_security_list(market, &body)
    }
    pub async fn security_list(&self, market: u16) -> Result<Vec<Security>> {
        self.securities_with_context(market, &self.context()).await
    }
    async fn securities_with_context(
        &self,
        market: u16,
        context: &Context,
    ) -> Result<Vec<Security>> {
        let body = self
            .exchange(
                MarketFamily::Main,
                LaneKind::Scan,
                &protocol::security_count_request(market),
                context,
            )
            .await?;
        let total = protocol::parse_security_count(&body)? as u32;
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
        let body = self
            .exchange(
                MarketFamily::Extended,
                LaneKind::Scan,
                &protocol::Request::mac(protocol::EXTENDED_COUNT, Vec::new()),
                &self.context(),
            )
            .await?;
        protocol::parse_extended_count(&body)
    }
    pub async fn extended_categories(&self) -> Result<Vec<ExtendedCategory>> {
        let body = self
            .exchange(
                MarketFamily::Extended,
                LaneKind::Scan,
                &protocol::Request::mac(protocol::EXTENDED_CATEGORIES, Vec::new()),
                &self.context(),
            )
            .await?;
        protocol::parse_extended_categories(&body)
    }
    pub async fn extended_list_page(
        &self,
        start: u32,
        count: u16,
    ) -> Result<Vec<ExtendedSecurity>> {
        self.extended_page(start, count, &self.context()).await
    }
    async fn extended_page(
        &self,
        start: u32,
        count: u16,
        context: &Context,
    ) -> Result<Vec<ExtendedSecurity>> {
        let request = protocol::extended_list_request(start, count)?;
        let body = self
            .exchange(MarketFamily::Extended, LaneKind::Scan, &request, context)
            .await?;
        let (response_start, page) = protocol::parse_extended_list(&body)?;
        if response_start != start {
            return Err(Error::Data(
                "extended list offset does not match request".into(),
            ));
        }
        Ok(page)
    }
    pub async fn extended_list(&self) -> Result<Vec<ExtendedSecurity>> {
        self.extended_with_context(&self.context()).await
    }
    async fn extended_with_context(&self, context: &Context) -> Result<Vec<ExtendedSecurity>> {
        let body = self
            .exchange(
                MarketFamily::Extended,
                LaneKind::Scan,
                &protocol::Request::mac(protocol::EXTENDED_COUNT, Vec::new()),
                context,
            )
            .await?;
        let total = protocol::parse_extended_count(&body)?;
        if total > 200000 {
            return Err(Error::Data("extended catalog exceeds 200000 rows".into()));
        }
        let mut start = 0;
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        // ExCount is an advertised upper bound. Servers may cap pages or end early.
        while start < total {
            let page = self
                .extended_page(start, (total - start).min(1000) as u16, context)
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
                return Err(Error::Data("extended server repeated a page".into()));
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
    protocol::board_code(&board.code)?;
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
