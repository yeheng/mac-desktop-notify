//! 消息历史日志：Swift `NotificationLog.swift` 的移植。
//!
//! 内存态唯一真源（history + readIDs）；持久化（原子写）在
//! `history_store.rs` 之上，不进这里。两条不变式：
//! 1. 已读状态只对仍在 history 里的 id 有意义（prune 收口，不搞平行清理）；
//! 2. 容量在写入时执行——默认 50 条，`settings.json` 的 `historyLimit` 可改，最老的先走。

use std::collections::HashSet;

use uuid::Uuid;

use crate::model::CardPayload;

/// 磁盘历史的默认上限。运行时用 [`NotificationLog::with_limit`]。
pub const MAX_HISTORY_COUNT: usize = 50;

#[derive(Clone)]
pub struct NotificationLog {
    history: Vec<CardPayload>,
    read_ids: HashSet<Uuid>,
    limit: usize,
}

impl Default for NotificationLog {
    fn default() -> Self {
        Self::with_limit(MAX_HISTORY_COUNT)
    }
}

impl NotificationLog {
    pub fn with_limit(limit: usize) -> Self {
        Self {
            history: Vec::new(),
            read_ids: HashSet::new(),
            limit: limit.max(1),
        }
    }
    pub fn history(&self) -> &[CardPayload] {
        &self.history
    }

    pub fn read_ids(&self) -> &HashSet<Uuid> {
        &self.read_ids
    }

    /// 仅测试与恢复路径使用：直接写已读集。
    #[cfg(test)]
    pub fn read_ids_mut(&mut self) -> &mut HashSet<Uuid> {
        &mut self.read_ids
    }

    pub fn contains(&self, id: Uuid) -> bool {
        self.history.iter().any(|m| m.id == id)
    }

    pub fn unread_count(&self) -> usize {
        self.history
            .iter()
            .filter(|m| !self.read_ids.contains(&m.id))
            .count()
    }

    /// 记录一条消息，容量在此执行。淘汰的已读标记由 prune 收口。
    pub fn record(&mut self, notification: CardPayload) {
        self.history.push(notification);
        let overflow = self.history.len().saturating_sub(self.limit);
        if overflow > 0 {
            self.history.drain(0..overflow);
            self.prune_read_state();
        }
    }

    /// 整组移除（`clear?group=` 与分组顶替），返回被移除的 id。
    pub fn remove_group(&mut self, key: &str) -> Vec<Uuid> {
        let removed: Vec<Uuid> = self
            .history
            .iter()
            .filter(|m| m.grouping_key() == Some(key))
            .map(|m| m.id)
            .collect();
        let set: HashSet<Uuid> = removed.iter().copied().collect();
        self.remove_all(&set);
        removed
    }

    pub fn remove_all(&mut self, ids: &HashSet<Uuid>) {
        self.history.retain(|m| !ids.contains(&m.id));
        self.read_ids.retain(|id| !ids.contains(id));
    }

    /// 历史条目标已读（历史页/展开行用；在册且未读才动，返回是否有变）。
    pub fn mark_read(&mut self, id: Uuid) -> bool {
        self.contains(id) && self.read_ids.insert(id)
    }

    /// 在册且已读才改回未读。不在册的 id 不动。
    pub fn mark_unread(&mut self, id: Uuid) -> bool {
        self.contains(id) && self.read_ids.remove(&id)
    }

    /// 全部标已读。
    pub fn mark_all_read(&mut self) {
        let ids: Vec<Uuid> = self.history.iter().map(|m| m.id).collect();
        self.read_ids.extend(ids);
    }

    /// 按 id 取条目（历史面板与决策记录共用）。
    pub fn get(&self, id: Uuid) -> Option<&CardPayload> {
        self.history.iter().find(|message| message.id == id)
    }

    /// 按 id 拿可变引用（更新置顶或决策状态等就地字段）。
    pub fn get_mut(&mut self, id: Uuid) -> Option<&mut CardPayload> {
        self.history.iter_mut().find(|message| message.id == id)
    }

    /// 撤销删除：把刚删掉的条目按时间戳插回合适位置并恢复已读态，遵守容量上限。
    pub fn restore_entries(&mut self, entries: Vec<(CardPayload, bool)>) -> usize {
        let mut restored = 0;
        for (item, was_read) in entries {
            if self.contains(item.id) {
                continue;
            }
            let id = item.id;
            let pos = self
                .history
                .iter()
                .position(|existing| existing.timestamp > item.timestamp)
                .unwrap_or(self.history.len());
            self.history.insert(pos, item);
            if was_read {
                self.read_ids.insert(id);
            }
            restored += 1;
        }
        let overflow = self.history.len().saturating_sub(self.limit);
        if overflow > 0 {
            self.history.drain(0..overflow);
            self.prune_read_state();
        }
        restored
    }

    /// 按 id 换掉内容，位置和已读标记不动。id 对不上或已不在册则不动。
    pub fn replace(&mut self, id: Uuid, item: CardPayload) -> bool {
        if item.id != id {
            return false;
        }
        let Some(slot) = self.history.iter_mut().find(|message| message.id == id) else {
            return false;
        };
        *slot = item;
        true
    }

    /// 移除单条并返回它。
    pub fn remove(&mut self, id: Uuid) -> Option<CardPayload> {
        let idx = self.history.iter().position(|m| m.id == id)?;
        let item = self.history.remove(idx);
        self.read_ids.remove(&id);
        Some(item)
    }

    pub fn clear(&mut self) {
        self.history.clear();
        self.read_ids.clear();
    }

    /// 恢复自磁盘快照。
    pub fn restore(&mut self, items: Vec<CardPayload>, read: HashSet<Uuid>) {
        self.history = items.into_iter().rev().take(self.limit).rev().collect();
        self.read_ids = read;
        self.prune_read_state();
    }

    /// 已读标记只对 history 里仍存在的 id 有意义。
    fn prune_read_state(&mut self) {
        let live: HashSet<Uuid> = self.history.iter().map(|m| m.id).collect();
        self.read_ids.retain(|id| live.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CardPayload, now_secs};

    fn item(id: u32, group: Option<&str>) -> CardPayload {
        CardPayload {
            id: Uuid::from_u64_pair(id as u64, 0),
            title: format!("t{id}"),
            timestamp: now_secs(),
            group: group.map(str::to_string),
            ..CardPayload::minimal("t")
        }
    }

    #[test]
    fn cap_drops_oldest_and_prunes_read() {
        let mut log = NotificationLog::default();
        for i in 0..60 {
            log.record(item(i, None));
        }
        assert_eq!(log.history().len(), MAX_HISTORY_COUNT);
        // 最老的 10 条被淘汰，对应已读标记一并消失。
        assert!(!log.contains(Uuid::from_u64_pair(0, 0)));
        assert!(log.contains(Uuid::from_u64_pair(59, 0)));
    }

    #[test]
    fn configured_limit_replaces_the_old_cap() {
        let mut log = NotificationLog::with_limit(3);
        for i in 0..5 {
            log.record(item(i, None));
        }
        assert_eq!(log.history().len(), 3);
        assert!(!log.contains(Uuid::from_u64_pair(0, 0)));
        assert!(log.contains(Uuid::from_u64_pair(4, 0)));
    }

    #[test]
    fn group_removal_takes_read_state_along() {
        let mut log = NotificationLog::default();
        log.record(item(1, Some("ci")));
        log.record(item(2, Some("ci")));
        log.record(item(3, None));
        let id1 = Uuid::from_u64_pair(1, 0);
        log.read_ids.insert(id1);
        let removed = log.remove_group("ci");
        assert_eq!(removed.len(), 2);
        assert_eq!(log.history().len(), 1);
        assert!(!log.read_ids().contains(&id1));
    }

    #[test]
    fn unread_counts_only_live_unread() {
        let mut log = NotificationLog::default();
        log.record(item(1, None));
        log.record(item(2, None));
        let id1 = Uuid::from_u64_pair(1, 0);
        log.read_ids.insert(id1);
        assert_eq!(log.unread_count(), 1);
        // 幽灵已读（对应消息已不在）不计数。
        log.read_ids.insert(Uuid::from_u64_pair(99, 0));
        log.prune_read_state();
        assert_eq!(log.unread_count(), 1);
    }

    #[test]
    fn mark_unread_only_flips_cards_still_in_the_log() {
        let mut log = NotificationLog::default();
        log.record(item(1, None));
        let id = Uuid::from_u64_pair(1, 0);
        assert!(log.mark_read(id));
        assert!(!log.mark_read(id), "已经是已读");
        assert!(log.mark_unread(id));
        assert_eq!(log.unread_count(), 1);
        assert!(!log.mark_unread(id), "已经是未读");
        assert!(!log.mark_unread(Uuid::from_u64_pair(9, 0)));
        assert!(!log.mark_read(Uuid::from_u64_pair(9, 0)));
    }
}
