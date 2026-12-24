//! 动作回执存储：`notch-notify://ack` 按钮的点击结果落盘，供发起方轮询
//! （Swift `NotificationAckStore` 移植）。token 进文件名，先过白名单。

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::ActionOption;

/// 批注是单行输入框里的东西：理由是一句话，不是一篇文章。
pub const MAX_COMMENT_LENGTH: usize = 500;

/// 2001-01-01 的 Unix 纪元秒（Swift Date 参考纪元）。
pub const REFERENCE_EPOCH_OFFSET: f64 = 978_307_200.0;

/// 用户的审批决定。
///
/// `decided_at` 是 Swift `JSONEncoder` 默认 Date 编码——**2001 纪元秒**
/// （timeIntervalSinceReferenceDate）——为与 Swift 版回执文件字节兼容而
/// 照抄；WS ack 帧则另发 epoch 秒（Swift ackDidRecord 同款的不对称）。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NotificationAck {
    pub token: String,
    pub label: String,
    // wire 键是 Swift 属性名 `notificationID`（非 camelCase）——字节兼容。
    #[serde(rename = "notificationID")]
    pub notification_id: Uuid,
    pub decided_at: f64,
    /// 未要求批注或用户留空时缺席（旧档可解码）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// 用户在下拉列表里挑中的那一项；没挑过就缺席（与老 Swift 回执字节兼容）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<ActionOption>,
}

pub fn epoch_to_reference(epoch_secs: f64) -> f64 {
    epoch_secs - REFERENCE_EPOCH_OFFSET
}

/// token 只收文件名安全字符集（[A-Za-z0-9-_]，≤128）——它要进路径。
pub fn is_accepted_token(token: &str) -> bool {
    !token.is_empty()
        && token.chars().count() <= 128
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 批注归一：trim，空 = 无批注，500 字符封顶（Swift execute 同款）。
pub fn normalize_comment(raw: Option<String>) -> Option<String> {
    let trimmed = raw.unwrap_or_default().trim().to_string();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(MAX_COMMENT_LENGTH).collect())
}

pub fn now_epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub struct AckStore {
    pub dir: PathBuf,
}

impl AckStore {
    /// 回执目录是客户端契约（README：发起方轮询此路径），保持
    /// `MacDesktopNotify/acks/`——与 Swift/Tauri 版共享。
    pub fn default_dir() -> PathBuf {
        if let Ok(dir) = std::env::var("NC_ACKS_DIR") {
            return PathBuf::from(dir);
        }
        #[cfg(windows)]
        return crate::config::app_support_dir().join("acks");
        #[cfg(unix)]
        {
            let home = std::env::var("HOME").unwrap_or_default();
            PathBuf::from(home).join("Library/Application Support/MacDesktopNotify/acks")
        }
    }

    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn file_url(&self, token: &str) -> PathBuf {
        self.dir.join(format!("{token}.json"))
    }

    /// 原子写（tmp + rename）。token 不合法 = 静默不写（Swift write 的
    /// guard 同款；parse_ack 已在门口挡过一道）。
    pub fn write(&self, ack: &NotificationAck) -> std::io::Result<()> {
        if !is_accepted_token(&ack.token) {
            return Ok(());
        }
        let bytes = serde_json::to_vec(ack).map_err(std::io::Error::other)?;
        crate::atomic_file::write_atomic(&self.file_url(&ack.token), &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_whitelist() {
        assert!(is_accepted_token("approve-123_abc"));
        assert!(!is_accepted_token(""));
        assert!(!is_accepted_token("bad token"));
        assert!(!is_accepted_token("../x"));
        assert!(!is_accepted_token(&"a".repeat(129)));
    }

    #[test]
    fn ack_file_is_byte_compatible_with_swift() {
        let dir = std::env::temp_dir().join(format!("nc-ack-{}", Uuid::new_v4()));
        let store = AckStore::new(dir.clone());
        let id = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
        let ack = NotificationAck {
            token: "approve-123".into(),
            label: "批准".into(),
            notification_id: id,
            decided_at: epoch_to_reference(1_700_000_000.0),
            comment: Some("staging 还没回归".into()),
            option: None,
        };
        store.write(&ack).unwrap();
        let text = std::fs::read_to_string(store.file_url("approve-123")).unwrap();
        assert!(text.contains(r#""notificationID":"11111111-2222-3333-4444-555555555555""#));
        assert!(text.contains(r#""decidedAt":721692800.0"#));
        assert!(
            !text.contains(r#""option""#),
            "没选选项时不能写出 option 键"
        );

        let with_opt = NotificationAck {
            token: "approve-opt".into(),
            option: Some(ActionOption {
                label: "生产".into(),
                value: "prod".into(),
            }),
            ..ack.clone()
        };
        store.write(&with_opt).unwrap();
        let text_opt = std::fs::read_to_string(store.file_url("approve-opt")).unwrap();
        assert!(text_opt.contains(r#""option":{"label":"生产","value":"prod"}"#));
        // 坏 token 静默不写。
        let bad = NotificationAck {
            token: "../escape".into(),
            ..ack
        };
        store.write(&bad).unwrap();
        assert!(!dir.join("../escape.json").exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn comment_normalizes() {
        assert_eq!(
            normalize_comment(Some("  ok  ".into())).as_deref(),
            Some("ok")
        );
        assert_eq!(normalize_comment(Some("   ".into())), None);
        assert_eq!(normalize_comment(None), None);
        assert_eq!(
            normalize_comment(Some("x".repeat(600))).map(|c| c.chars().count()),
            Some(MAX_COMMENT_LENGTH)
        );
    }
}
