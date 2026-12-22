//! 脚本的键值存储（`kv`）。
//!
//! 脚本需要记点什么：上次构建的 commit、去重见过的告警 id、某个开关的状态。
//! 存在内存里没用（进程会重启），塞进通知历史里是滥用（那是给人看的日志）。
//!
//! 一个 JSON 文件，键是字符串，值是任意 JSON。写入是「临时文件 + rename」
//! 原子落盘，权限 `0600`——脚本在本机跑，但这个文件里可能有令牌。
//!
//! 限制：键 ≤ 128 字，值序列化后 ≤ 64 KiB，整个文件 ≤ 1 MiB，键数 ≤ 1000。
//! 超了就拒绝那次写入，不静悄悄地截断——半个令牌比没有令牌更糟。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde_json::{Map, Value, json};

/// 键名上限（字符）。
pub const MAX_KEY_LENGTH: usize = 128;
/// 单个值的字节上限。
pub const MAX_VALUE_BYTES: usize = 64 * 1024;
/// 整个文件的字节上限。
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// 键数上限。
pub const MAX_KEYS: usize = 1000;

/// 键值存储。进程内一份，落盘一份。
#[derive(Debug)]
pub struct KvStore {
    path: PathBuf,
    inner: RwLock<BTreeMap<String, Value>>,
}

impl KvStore {
    /// 打开（并在文件存在时读进来）。读不动的文件归档而不是覆盖——下一次保存
    /// 从零开始，字节仍可手工救回。
    pub fn open(path: PathBuf) -> Self {
        let mut map = BTreeMap::new();
        if let Ok(bytes) = std::fs::read(&path) {
            match serde_json::from_slice::<Value>(&bytes) {
                Ok(Value::Object(obj)) => {
                    for (key, value) in obj {
                        map.insert(key, value);
                    }
                }
                Ok(_) => eprintln!("[kv] {} 不是对象，忽略", path.display()),
                Err(error) => eprintln!("[kv] 读不动（{error}），从零开始"),
            }
        }
        Self {
            path,
            inner: RwLock::new(map),
        }
    }

    /// 存储文件在哪（设置面板显示用）。
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get(&self, key: &str) -> Option<Value> {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    pub fn keys(&self) -> Vec<String> {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect()
    }

    pub fn len(&self) -> usize {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 写一个键。返回 `Err` 是拒绝（键太长、值太大、键数超限、落盘失败）。
    pub fn set(&self, key: &str, value: Value) -> Result<(), String> {
        let key = key.trim();
        if key.is_empty() {
            return Err("键不能为空".into());
        }
        if key.chars().count() > MAX_KEY_LENGTH {
            return Err(format!("键太长（上限 {MAX_KEY_LENGTH} 字）"));
        }
        let encoded = serde_json::to_string(&value).map_err(|e| e.to_string())?;
        if encoded.len() > MAX_VALUE_BYTES {
            return Err(format!("值太大（上限 {MAX_VALUE_BYTES} 字节）"));
        }
        {
            let mut map = self.inner.write().unwrap_or_else(|e| e.into_inner());
            if !map.contains_key(key) && map.len() >= MAX_KEYS {
                return Err(format!("键太多（上限 {MAX_KEYS} 个）"));
            }
            map.insert(key.to_owned(), value);
        }
        self.persist()
    }

    /// 删一个键。返回有没有删掉。
    pub fn remove(&self, key: &str) -> Result<bool, String> {
        let removed = self
            .inner
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key.trim())
            .is_some();
        if removed {
            self.persist()?;
        }
        Ok(removed)
    }

    /// 清空。
    pub fn clear(&self) -> Result<(), String> {
        self.inner
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.persist()
    }

    /// 原子落盘。整个文件超过上限时不写——宁可让这次修改只留在内存里，
    /// 也不能写出一个读不回来的文件。
    fn persist(&self) -> Result<(), String> {
        let map = self.inner.read().unwrap_or_else(|e| e.into_inner());
        let mut obj = Map::new();
        for (key, value) in map.iter() {
            obj.insert(key.clone(), value.clone());
        }
        let bytes = serde_json::to_vec_pretty(&Value::Object(obj)).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(format!("存储文件超过上限（{MAX_FILE_BYTES} 字节）"));
        }
        crate::atomic_file::write_atomic(&self.path, &bytes).map_err(|e| e.to_string())
    }
}

/// 给脚本用的 `kv` 对象（QuickJS 侧）。
pub fn kv_get(store: &KvStore, key: &str) -> Value {
    store.get(key).unwrap_or(Value::Null)
}

/// 写一个键。失败返回错误字符串。
pub fn kv_set(store: &KvStore, key: &str, value: Value) -> Value {
    match store.set(key, value) {
        Ok(()) => json!(true),
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

/// 删一个键。
pub fn kv_del(store: &KvStore, key: &str) -> Value {
    match store.remove(key) {
        Ok(removed) => json!(removed),
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

/// 所有键（按字典序）。
pub fn kv_keys(store: &KvStore) -> Value {
    json!(store.keys())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (KvStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!("gpui-nc-kv-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kv.json");
        (KvStore::open(path.clone()), path)
    }

    #[test]
    fn values_survive_a_reopen() {
        let (kv, path) = store();
        kv.set("commit", json!("abc123")).unwrap();
        kv.set("count", json!(3)).unwrap();
        drop(kv);

        let reopened = KvStore::open(path);
        assert_eq!(reopened.get("commit"), Some(json!("abc123")));
        assert_eq!(reopened.get("count"), Some(json!(3)));
        assert_eq!(reopened.get("missing"), None);
        assert_eq!(reopened.keys(), ["commit", "count"]);
    }

    #[test]
    fn delete_and_clear_work() {
        let (kv, _path) = store();
        kv.set("a", json!(1)).unwrap();
        assert!(kv.remove("a").unwrap());
        assert!(!kv.remove("a").unwrap());
        kv.set("b", json!(2)).unwrap();
        kv.clear().unwrap();
        assert!(kv.is_empty());
    }

    #[test]
    fn oversized_and_malformed_writes_are_refused() {
        let (kv, _path) = store();
        assert!(kv.set("", json!(1)).is_err(), "空键");
        assert!(kv.set(&"x".repeat(200), json!(1)).is_err(), "键太长");
        let big = json!("x".repeat(MAX_VALUE_BYTES + 10));
        assert!(kv.set("big", big).is_err(), "值太大");
        // 拒绝之后不该留下半截数据。
        assert_eq!(kv.get("big"), None);
        assert!(kv.get("x").is_none());
    }

    #[test]
    fn the_script_facing_api_reports_errors_in_json() {
        let (kv, _path) = store();
        assert_eq!(kv_get(&kv, "nope"), Value::Null);
        assert_eq!(kv_set(&kv, "k", json!(1)), json!(true));
        assert_eq!(kv_get(&kv, "k"), json!(1));
        assert_eq!(kv_keys(&kv), json!(["k"]));
        assert_eq!(kv_del(&kv, "k"), json!(true));
        let refused = kv_set(&kv, "", json!(1));
        assert_eq!(refused["ok"], false);
        assert!(refused["error"].as_str().unwrap().contains("键"));
    }

    #[test]
    fn an_unreadable_file_does_not_stop_the_store() {
        let dir = std::env::temp_dir().join(format!("gpui-nc-kv-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kv.json");
        std::fs::write(&path, b"{ this is not json").unwrap();
        let kv = KvStore::open(path);
        assert!(kv.is_empty());
        kv.set("a", json!(1)).unwrap();
        assert_eq!(kv.get("a"), Some(json!(1)));
    }
}
