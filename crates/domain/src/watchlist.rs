use crate::{SecurityId, positive};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

/// 一条自选及其可选的每股成本。证券标识独立于显示名称。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WatchItem {
    #[serde(alias = "code")]
    pub security: SecurityId,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub cost: Option<f64>,
}
impl WatchItem {
    pub fn new(security: SecurityId, name: impl Into<String>) -> Self {
        Self {
            security,
            name: name.into(),
            cost: None,
        }
    }
    /// 用户自定义名称；空白和本证券 canonical 旧占位不算名称，显式短码保留。
    pub fn custom_name(&self) -> Option<&str> {
        let name = self.name.trim();
        (!name.is_empty() && name != self.security.canonical()).then_some(name)
    }
    /// 自定义名优先，其次有效市场名，最后回退短码；不会修改用户名称。
    pub fn display_name(&self, market_name: Option<&str>) -> String {
        self.custom_name()
            .or_else(|| {
                market_name.map(str::trim).filter(|name| {
                    !name.is_empty()
                        && *name != self.security.canonical()
                        && *name != self.security.symbol()
                })
            })
            .unwrap_or_else(|| self.security.symbol())
            .to_owned()
    }
    pub fn normalize(&mut self) {
        self.name = self.name.trim().into();
        if self.name == self.security.canonical() {
            self.name.clear();
        }
        self.cost = positive(self.cost);
    }
}
pub type StockItem = WatchItem;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StockGroup {
    pub name: String,
    #[serde(default, alias = "stocks", alias = "stockCodes")]
    pub stock_codes: Vec<SecurityId>,
}

/// 完整自选文档，包括停用来源；过滤只发生在读取活动项目时。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Watchlist {
    #[serde(alias = "ver")]
    pub version: u32,
    pub stocks: Vec<WatchItem>,
    pub groups: Vec<StockGroup>,
    pub group_all_position: usize,
}
impl Default for Watchlist {
    fn default() -> Self {
        Self {
            version: 1,
            stocks: Vec::new(),
            groups: Vec::new(),
            group_all_position: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum WatchlistError {
    #[error("自选中已存在证券：{0}")]
    DuplicateSecurity(SecurityId),
    #[error("分组名不能为空")]
    EmptyGroupName,
    #[error("分组已存在：{0}")]
    DuplicateGroup(String),
    #[error("分组不存在：{0}")]
    GroupNotFound(String),
    #[error("证券不在自选中：{0}")]
    SecurityNotFound(SecurityId),
    #[error("成本必须为有限正数")]
    InvalidCost,
}

impl Watchlist {
    pub fn new(stocks: Vec<WatchItem>, groups: Vec<StockGroup>) -> Self {
        let mut list = Self {
            stocks,
            groups,
            ..Self::default()
        };
        list.normalize();
        list
    }
    /// 稳定去重、不删除未支持来源；同名分组合并，保留首次出现的顺序。
    pub fn normalize(&mut self) {
        let mut positions = BTreeMap::new();
        let mut stocks: Vec<WatchItem> = Vec::with_capacity(self.stocks.len());
        for mut item in self.stocks.drain(..) {
            item.normalize();
            if let Some(&index) = positions.get(&item.security) {
                let prior: &mut WatchItem = &mut stocks[index];
                if prior.name.is_empty() && !item.name.is_empty() {
                    prior.name = item.name;
                }
                if prior.cost.is_none() {
                    prior.cost = item.cost;
                }
            } else {
                positions.insert(item.security.clone(), stocks.len());
                stocks.push(item);
            }
        }
        self.stocks = stocks;
        let mut groups: Vec<StockGroup> = Vec::with_capacity(self.groups.len());
        for mut group in self.groups.drain(..) {
            group.name = group.name.trim().into();
            if group.name.is_empty() {
                continue;
            }
            dedup_codes(&mut group.stock_codes);
            if let Some(existing) = groups.iter_mut().find(|prior| prior.name == group.name) {
                existing.stock_codes.extend(group.stock_codes);
                dedup_codes(&mut existing.stock_codes);
            } else {
                groups.push(group);
            }
        }
        self.groups = groups;
        self.group_all_position = self.group_all_position.min(self.groups.len());
    }
    pub fn get(&self, security: &SecurityId) -> Option<&WatchItem> {
        self.stocks.iter().find(|item| &item.security == security)
    }
    pub fn get_mut(&mut self, security: &SecurityId) -> Option<&mut WatchItem> {
        self.stocks
            .iter_mut()
            .find(|item| &item.security == security)
    }
    pub fn active_items(&self) -> Vec<&WatchItem> {
        self.stocks
            .iter()
            .filter(|item| item.security.is_supported())
            .collect()
    }
    pub fn ungrouped_items(&self) -> Vec<&WatchItem> {
        let grouped: BTreeSet<_> = self
            .groups
            .iter()
            .flat_map(|group| &group.stock_codes)
            .collect();
        self.stocks
            .iter()
            .filter(|item| !grouped.contains(&item.security))
            .collect()
    }
    /// `None` 表示“所有”组；普通分组按组内证券顺序返回。
    pub fn items_for_group(
        &self,
        group_name: Option<&str>,
        ungrouped_only: bool,
    ) -> Vec<&WatchItem> {
        match group_name {
            None if ungrouped_only => self.ungrouped_items(),
            None => self.stocks.iter().collect(),
            Some(name) => self
                .groups
                .iter()
                .find(|group| group.name == name)
                .map(|group| {
                    group
                        .stock_codes
                        .iter()
                        .filter_map(|security| self.get(security))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
    pub fn add(&mut self, mut item: WatchItem) -> Result<(), WatchlistError> {
        if self.get(&item.security).is_some() {
            return Err(WatchlistError::DuplicateSecurity(item.security));
        }
        item.normalize();
        self.stocks.push(item);
        Ok(())
    }
    pub fn remove(&mut self, security: &SecurityId) -> bool {
        let before = self.stocks.len();
        self.stocks.retain(|item| &item.security != security);
        for group in &mut self.groups {
            group.stock_codes.retain(|code| code != security);
        }
        self.stocks.len() != before
    }
    pub fn set_cost(
        &mut self,
        security: &SecurityId,
        cost: Option<f64>,
    ) -> Result<(), WatchlistError> {
        if cost.is_some() && positive(cost).is_none() {
            return Err(WatchlistError::InvalidCost);
        }
        self.get_mut(security)
            .ok_or_else(|| WatchlistError::SecurityNotFound(security.clone()))?
            .cost = cost;
        Ok(())
    }
    pub fn add_group(&mut self, name: impl Into<String>) -> Result<(), WatchlistError> {
        let name = name.into().trim().to_owned();
        if name.is_empty() {
            return Err(WatchlistError::EmptyGroupName);
        }
        if self.groups.iter().any(|group| group.name == name) {
            return Err(WatchlistError::DuplicateGroup(name));
        }
        self.groups.push(StockGroup {
            name,
            stock_codes: Vec::new(),
        });
        Ok(())
    }
    pub fn assign_to_group(
        &mut self,
        group_name: &str,
        security: &SecurityId,
    ) -> Result<(), WatchlistError> {
        if self.get(security).is_none() {
            return Err(WatchlistError::SecurityNotFound(security.clone()));
        }
        let group = self
            .groups
            .iter_mut()
            .find(|group| group.name == group_name)
            .ok_or_else(|| WatchlistError::GroupNotFound(group_name.into()))?;
        if !group.stock_codes.contains(security) {
            group.stock_codes.push(security.clone());
        }
        Ok(())
    }
    /// 保存只显示 TDX 的编辑结果时，恢复旧文档里未受支持的行与同名组成员。
    /// 已删除的活动行不会被恢复，旧分组的删除也不会被撤销。
    pub fn preserve_unsupported_from(&mut self, previous: &Self) {
        let mut existing: BTreeSet<_> = self
            .stocks
            .iter()
            .map(|item| item.security.clone())
            .collect();
        for item in &previous.stocks {
            if !item.security.is_supported() && existing.insert(item.security.clone()) {
                self.stocks.push(item.clone());
            }
        }
        for group in &mut self.groups {
            if let Some(old) = previous.groups.iter().find(|old| old.name == group.name) {
                for security in &old.stock_codes {
                    if !security.is_supported() && !group.stock_codes.contains(security) {
                        group.stock_codes.push(security.clone());
                    }
                }
            }
        }
        self.normalize();
    }
}

fn dedup_codes(codes: &mut Vec<SecurityId>) {
    let mut seen = BTreeSet::new();
    codes.retain(|code| seen.insert(code.clone()));
}

pub fn default_watch_stocks() -> Vec<WatchItem> {
    [
        (1, "600519", "Kweichow Moutai"),
        (0, "000001", "Ping An Bank"),
        (0, "300750", "CATL"),
    ]
    .into_iter()
    .filter_map(|(market, symbol, name)| {
        SecurityId::new(crate::MarketFamily::Main, market, symbol)
            .ok()
            .map(|id| WatchItem::new(id, name))
    })
    .collect()
}
