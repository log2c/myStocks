use crate::client::CacheStats;

pub const EMPTY_FAIL: &str = "fail";
pub const EMPTY_OK: &str = "ok";

pub fn empty_flag(raw: &[u8]) -> Option<&'static str> {
    match raw {
        b"fail" => Some(EMPTY_FAIL),
        b"ok" => Some(EMPTY_OK),
        _ => None,
    }
}

pub fn kv_key(prefix: &str, name: &str) -> String {
    format!("{prefix}:kv:{name}")
}

#[allow(dead_code)]
pub(crate) fn bump(stats: &CacheStats, field: &std::sync::atomic::AtomicU64) {
    let _ = stats;
    field.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}
