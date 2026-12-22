//! WS 事件扇出（Swift `WSEventHub` / Tauri `tokio::sync::broadcast` 的无运行时版）。
//!
//! 每个在线 WS 会话持有一个 `std::sync::mpsc::Receiver<String>`，在它自己的
//! 线程里 `recv_timeout` 轮询；广播只是遍历发送端，断掉的会话顺手摘掉。
//! 没有订阅者时 `send` 是 O(1)，主线程永远不因 WS 阻塞。

use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 单个会话最多积压这么多帧；超过即丢最旧的——事件是提示，不是账本。
const SESSION_BUFFER: usize = 128;

#[derive(Clone, Default)]
pub struct Hub {
    sessions: Arc<Mutex<Vec<SyncSender<String>>>>,
}

impl Hub {
    pub fn new() -> Self {
        Self::default()
    }

    /// 新会话登记，拿到自己的接收端。
    pub fn subscribe(&self) -> Receiver<String> {
        let (tx, rx) = std::sync::mpsc::sync_channel(SESSION_BUFFER);
        self.sessions.lock().unwrap().push(tx);
        rx
    }

    /// 扇出一帧文本；没人听就是没人听。慢消费者只是丢帧，不丢连接；
    /// 只有对端已经走了（Disconnected）才把会话摘掉。
    pub fn send(&self, frame: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|tx| {
            !matches!(
                tx.try_send(frame.to_owned()),
                Err(std::sync::mpsc::TrySendError::Disconnected(_))
            )
        });
    }

    /// 在线会话数。只有测试用，所以不外露——库里的 `pub fn len` 会被要求
    /// 配一个 `is_empty`，而这里没人需要它。
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }
}

/// 会话线程的收件箱轮询：有帧就拿，没帧等一小会儿。
pub fn poll(rx: &Receiver<String>, timeout: Duration) -> Option<String> {
    rx.recv_timeout(timeout).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fan_out_and_prune_dead_sessions() {
        let hub = Hub::new();
        let a = hub.subscribe();
        let b = hub.subscribe();
        hub.send("1");
        assert_eq!(a.try_recv().unwrap(), "1");
        assert_eq!(b.try_recv().unwrap(), "1");
        drop(b);
        hub.send("2");
        assert_eq!(a.try_recv().unwrap(), "2");
        assert_eq!(hub.len(), 1);
    }

    #[test]
    fn overflow_drops_dead_but_keeps_live() {
        let hub = Hub::new();
        let a = hub.subscribe();
        for i in 0..(SESSION_BUFFER + 5) {
            hub.send(&i.to_string());
        }
        // a 没被踢：满了只是丢帧，不是断链。
        assert_eq!(hub.len(), 1);
        assert!(a.try_recv().is_ok());
    }
}
