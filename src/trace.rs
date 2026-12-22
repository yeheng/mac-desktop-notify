//! 可关闭的诊断追踪（NC_TRACE=1 时写 stderr）。
//!
//! 只记录匿名卡片序号、时刻和尺寸/次数；不写标题、正文或来源。

use std::collections::HashMap;
use std::fmt::Arguments;
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("NC_TRACE").is_some_and(|value| {
            let value = value.to_string_lossy();
            !value.is_empty() && value != "0"
        })
    })
}

/// 把通知 UUID 映射成进程内递增的匿名序号。
pub(crate) fn card_seq(id: Uuid) -> u64 {
    if !enabled() {
        return 0;
    }
    static MAP: OnceLock<Mutex<HashMap<Uuid, u64>>> = OnceLock::new();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let map = MAP.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
    *map.entry(id)
        .or_insert_with(|| NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

pub(crate) fn event(kind: &str, fields: Arguments<'_>) {
    if !enabled() {
        return;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let stderr = std::io::stderr();
    let mut out = stderr.lock();
    let _ = writeln!(out, "NCTRACE\t{}\t{}\t{}", now.as_nanos(), kind, fields);
}
