//! 历史持久化：Swift `NotificationHistoryStore.swift` 的移植。
//!
//! 落盘内容刻意比活会话窄：屏上消息是瞬态，值得跨重启的只有历史与
//! 已读集。写入原子（tmp + rename）；读取永远给三态答案而不是抛错——
//! 坏档/降级档不会被下一次保存覆盖成空历史（静默全损）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::history::NotificationLog;
use crate::model::CardPayload;

const CURRENT_SCHEMA_VERSION: i32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistorySnapshot {
    schema_version: i32,
    items: Vec<CardPayload>,
    read_ids: Vec<String>,
}

/// 一次读取找到的东西（三态，永不 Err）。
pub enum HistoryLoadOutcome {
    /// 磁盘上什么都没有：全新安装，或历史刚被清空。
    NoHistory,
    Loaded(Vec<CardPayload>, std::collections::HashSet<uuid::Uuid>),
    /// 在但读不了：字节可能还有救，调用方应归档而非覆盖。
    Unreadable,
}

#[derive(Clone)]
pub struct NotificationHistoryStore {
    path: PathBuf,
}

impl NotificationHistoryStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn load(&self) -> HistoryLoadOutcome {
        if !self.path.exists() {
            return HistoryLoadOutcome::NoHistory;
        }
        let Ok(bytes) = std::fs::read(&self.path) else {
            return HistoryLoadOutcome::Unreadable;
        };
        let Ok(snapshot) = serde_json::from_slice::<HistorySnapshot>(&bytes) else {
            return HistoryLoadOutcome::Unreadable;
        };
        if snapshot.schema_version != CURRENT_SCHEMA_VERSION {
            return HistoryLoadOutcome::Unreadable;
        }
        let read = snapshot
            .read_ids
            .iter()
            .filter_map(|s| uuid::Uuid::parse_str(s).ok())
            .collect();
        HistoryLoadOutcome::Loaded(snapshot.items, read)
    }

    /// 把读不了的档挪开（history-unreadable-<ts>.json），下次保存从零开始
    /// 而不毁掉可能仍可手工救回的字节。挪不动就别碰它。
    pub fn archive_unreadable(&self) -> Option<PathBuf> {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let stem = self.path.file_stem()?.to_string_lossy().into_owned();
        let archived = self
            .path
            .with_file_name(format!("{stem}-unreadable-{ts}.json"));
        std::fs::rename(&self.path, &archived).ok()?;
        Some(archived)
    }

    /// 原子写：tmp + rename（崩溃不留半档）。
    pub fn save(&self, log: &NotificationLog) -> std::io::Result<()> {
        let snapshot = HistorySnapshot {
            schema_version: CURRENT_SCHEMA_VERSION,
            items: log
                .history()
                .iter()
                .filter(|item| !item.sensitive)
                .cloned()
                .collect(),
            read_ids: {
                let mut ids: Vec<String> = log
                    .history()
                    .iter()
                    .filter(|m| !m.sensitive && log.read_ids().contains(&m.id))
                    .map(|m| m.id.to_string())
                    .collect();
                ids.sort();
                ids
            },
        };
        let bytes = serde_json::to_vec(&snapshot).map_err(std::io::Error::other)?;
        crate::atomic_file::write_atomic(&self.path, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn item(id: u32) -> CardPayload {
        CardPayload {
            id: Uuid::from_u64_pair(id as u64, 0),
            title: format!("t{id}"),
            body_markdown: "**b**".into(),
            tags: vec!["ci".into()],
            ..CardPayload::minimal("t")
        }
    }

    #[test]
    fn sensitive_items_leave_no_body_or_id_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let store = NotificationHistoryStore::new(dir.path().join("history.json"));
        let mut log = NotificationLog::default();
        let mut private = item(1);
        private.sensitive = true;
        let id = private.id;
        log.record(private);
        log.mark_read(id);
        log.record(item(2));
        store.save(&log).unwrap();
        let HistoryLoadOutcome::Loaded(items, read) = store.load() else {
            panic!("快照损坏")
        };
        assert!(read.is_empty());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "t2");
    }

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("nc-hist-{}", Uuid::new_v4()));
        let store = NotificationHistoryStore::new(dir.join("history.json"));

        assert!(matches!(store.load(), HistoryLoadOutcome::NoHistory));

        let mut log = NotificationLog::default();
        log.record(item(1));
        let mut withheld = item(2);
        withheld.withheld = true;
        log.record(withheld);
        log.read_ids_mut().insert(Uuid::from_u64_pair(1, 0));
        store.save(&log).unwrap();

        match store.load() {
            HistoryLoadOutcome::Loaded(items, read) => {
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].body_markdown, "**b**");
                assert!(!items[0].withheld);
                assert!(items[1].withheld, "未上屏标记要随历史一起落盘");
                assert!(read.contains(&Uuid::from_u64_pair(1, 0)));
            }
            _ => panic!("expected loaded"),
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn unreadable_is_archived_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("nc-hist-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.json");
        std::fs::write(
            &path,
            b"{\"schemaVersion\": 99, \"items\": [], \"readIds\": []}",
        )
        .unwrap();

        let store = NotificationHistoryStore::new(path.clone());
        assert!(matches!(store.load(), HistoryLoadOutcome::Unreadable));
        let archived = store.archive_unreadable().unwrap();
        assert!(archived.exists());
        assert!(!path.exists());
        assert!(matches!(store.load(), HistoryLoadOutcome::NoHistory));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn truncated_file_is_unreadable() {
        let dir = std::env::temp_dir().join(format!("nc-hist-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.json");
        std::fs::write(&path, b"{\"schemaVersion\":1,\"items\":[{\"ti").unwrap();
        let store = NotificationHistoryStore::new(path);
        assert!(matches!(store.load(), HistoryLoadOutcome::Unreadable));
        std::fs::remove_dir_all(dir).ok();
    }
}
