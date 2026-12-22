//! 脚本工坊：在设置面板里写脚本、跑一遍、存起来。
//!
//! 脚本是本机文件（`MacDesktopNotify/scripts/<name>.js`）。工坊做四件事：
//! 列出现有的、写一个、跑一次、存回去。
//!
//! 文件操作都在这里（纯函数，好测）；面板只管画界面。

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::valid_script;
use crate::script::{ScriptEngine, ScriptOutput};

/// 脚本文件的大小上限。与引擎的 256 KiB 上限一致。
pub const MAX_SCRIPT_BYTES: u64 = 256 * 1024;

/// 工坊示例只读取输入，不联网、不调用其他脚本。
pub const SUMMARY_TEMPLATE: &str = r#"const total = Number(input.total || 0);
const failed = Number(input.failed || 0);
console.log("失败数", failed);
return {
  title: failed ? "测试需要检查" : "测试通过",
  body: "共 " + total + " 项，失败 " + failed + " 项",
  urgency: failed ? "critical" : "normal"
};"#;

/// 一个脚本文件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptInfo {
    pub name: String,
    pub bytes: u64,
}

/// 列出脚本目录里的 `.js` 文件（按名字排序）。
pub fn list_scripts(dir: &Path) -> Vec<ScriptInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut scripts: Vec<ScriptInfo> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("js") {
                return None;
            }
            let name = path.file_stem()?.to_str()?.to_owned();
            if !valid_script(&name) {
                return None;
            }
            let bytes = std::fs::metadata(&path).ok()?.len();
            Some(ScriptInfo { name, bytes })
        })
        .collect();
    scripts.sort_by(|a, b| a.name.cmp(&b.name));
    scripts
}

/// 读一个脚本的正文。
pub fn read_script(dir: &Path, name: &str) -> Result<String, String> {
    let path = script_path(dir, name)?;
    let bytes = std::fs::read(&path).map_err(|e| format!("读不了脚本：{e}"))?;
    if bytes.len() as u64 > MAX_SCRIPT_BYTES {
        return Err("脚本太大（上限 256 KiB）".into());
    }
    String::from_utf8(bytes).map_err(|_| "脚本不是合法 UTF-8".into())
}

/// 写一个脚本。名字要合法；正文过大会拒绝。
///
/// 走原子写（tmp + rename）：写到一半崩了不会留下半个脚本，下一次运行
/// 读到的是坏的。
pub fn write_script(dir: &Path, name: &str, source: &str) -> Result<(), String> {
    let path = script_path(dir, name)?;
    if source.len() as u64 > MAX_SCRIPT_BYTES {
        return Err("脚本太大（上限 256 KiB）".into());
    }
    crate::atomic_file::write_atomic(&path, source.as_bytes())
        .map_err(|e| format!("写不了脚本：{e}"))
}

/// 删一个脚本。
pub fn delete_script(dir: &Path, name: &str) -> Result<(), String> {
    let path = script_path(dir, name)?;
    std::fs::remove_file(&path).map_err(|e| format!("删不掉脚本：{e}"))
}

/// 脚本文件路径。名字不合法就不给路径——路径穿越（`../`）在这儿被挡住。
fn script_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if !valid_script(name) {
        return Err("脚本名非法（仅字母数字与 -_，最长 64）".into());
    }
    Ok(dir.join(format!("{name}.js")))
}

/// 跑一次脚本的结果（面板显示用）。
#[derive(Clone, Debug, PartialEq)]
pub struct RunReport {
    pub ok: bool,
    /// 脚本的返回值（JSON 化的字符串）。
    pub result: String,
    /// 失败原因。
    pub error: Option<String>,
    /// `console.log` 的输出。
    pub logs: Vec<String>,
}

impl RunReport {
    pub fn from_output(output: ScriptOutput) -> Self {
        Self {
            ok: output.ok,
            result: if output.ok {
                serde_json::to_string_pretty(&output.value)
                    .unwrap_or_else(|_| output.value.to_string())
            } else {
                String::new()
            },
            error: output.error,
            logs: output.logs,
        }
    }

    /// 一行摘要（面板顶部的状态行）。
    pub fn summary(&self) -> String {
        if self.ok {
            format!("跑通了 · {} 行日志", self.logs.len())
        } else {
            format!("失败：{}", self.error.as_deref().unwrap_or("未知错误"))
        }
    }
}

/// 跑一次脚本。输入是 JSON 文本（面板给一个输入框）。
pub fn run_script(
    engine: &ScriptEngine,
    name: &str,
    input: &Value,
    timeout: std::time::Duration,
) -> RunReport {
    let mut host = crate::script::NullHost;
    RunReport::from_output(engine.execute(name, input.clone(), timeout, &mut host))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gpui-nc-workshop-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn scripts_are_listed_by_name() {
        let dir = temp_dir();
        std::fs::write(dir.join("beta.js"), "// b").unwrap();
        std::fs::write(dir.join("alpha.js"), "// a").unwrap();
        std::fs::write(dir.join("notes.txt"), "不是脚本").unwrap();
        std::fs::write(dir.join("../evil.js"), "// 逃出去的").unwrap();

        let scripts = list_scripts(&dir);
        let names: Vec<&str> = scripts.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            ["alpha", "beta"],
            "按名排序，非 .js 与名字不合法的都不算"
        );
        assert_eq!(scripts[0].bytes, 4);
    }

    #[test]
    fn reading_and_writing_round_trip() {
        let dir = temp_dir();
        write_script(&dir, "demo", "return 1;").unwrap();
        assert_eq!(read_script(&dir, "demo").unwrap(), "return 1;");
        write_script(&dir, "demo", "return 2;").unwrap();
        assert_eq!(read_script(&dir, "demo").unwrap(), "return 2;");
    }

    #[test]
    fn illegal_names_are_refused() {
        let dir = temp_dir();
        let long = "x".repeat(65);
        for name in ["../evil", "a/b", "", "with space", long.as_str()] {
            assert!(write_script(&dir, name, "x").is_err(), "{name} 不该被接受");
            assert!(read_script(&dir, name).is_err(), "{name} 不该被读到");
            assert!(delete_script(&dir, name).is_err(), "{name} 不该被删");
        }
        // 目录里也没多出文件。
        assert!(list_scripts(&dir).is_empty());
    }

    #[test]
    fn deleting_removes_the_file() {
        let dir = temp_dir();
        write_script(&dir, "gone", "// x").unwrap();
        assert_eq!(list_scripts(&dir).len(), 1);
        delete_script(&dir, "gone").unwrap();
        assert!(list_scripts(&dir).is_empty());
        assert!(delete_script(&dir, "gone").is_err(), "再删一次会报错");
    }

    #[test]
    fn an_oversized_script_is_refused() {
        let dir = temp_dir();
        let huge = "x".repeat(MAX_SCRIPT_BYTES as usize + 1);
        assert!(write_script(&dir, "huge", &huge).is_err());
        assert!(list_scripts(&dir).is_empty());
    }

    #[test]
    fn summary_template_reflects_the_input() {
        let dir = temp_dir();
        write_script(&dir, "summary", SUMMARY_TEMPLATE).unwrap();
        let engine = ScriptEngine::new(dir.clone());
        for (failed, urgency) in [(0, "normal"), (1, "critical")] {
            let report = run_script(
                &engine,
                "summary",
                &json!({"total":12,"failed":failed}),
                std::time::Duration::from_secs(2),
            );
            assert!(report.ok, "{:?}", report.error);
            assert_eq!(
                serde_json::from_str::<Value>(&report.result).unwrap()["urgency"],
                urgency
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn running_reports_the_result_and_the_logs() {
        let dir = temp_dir();
        write_script(
            &dir,
            "run",
            "console.log('hi'); return { ok: true, n: input.n * 2 };",
        )
        .unwrap();
        let engine = ScriptEngine::new(dir.clone());
        let report = run_script(
            &engine,
            "run",
            &json!({"n": 21}),
            std::time::Duration::from_secs(2),
        );
        assert!(report.ok, "{:?}", report.error);
        assert_eq!(report.logs, ["hi"]);
        assert!(report.result.contains("42"), "{}", report.result);
        assert!(report.summary().contains("跑通了"));

        write_script(&dir, "boom", "throw new Error('炸了');").unwrap();
        let failed = run_script(
            &engine,
            "boom",
            &json!({}),
            std::time::Duration::from_secs(2),
        );
        assert!(!failed.ok);
        assert!(failed.error.as_deref().unwrap().contains("炸了"));
        assert!(failed.summary().contains("失败"));
    }
}
