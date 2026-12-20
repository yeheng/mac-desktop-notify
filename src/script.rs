//! 用户脚本：进程内 QuickJS。
//!
//! 脚本放在 `MacDesktopNotify/scripts/<name>.js`（`NC_SCRIPTS_DIR` 可改道）。
//! 正文被包进 `function (input) { … }`，所以顶层 `return` 可用。脚本只看得到
//! `console.log`、`notify.push`、`notify.clear` 和同步 `fetch`。
//!
//! 三条路径共用这一次执行：推送回填、动作钩子、`/v1/exec`。并发最多 4 个，
//! 多出来的立刻失败（`busy`），不排队。回填和钩子 15 秒，exec 由调用方给
//! 预算。超时靠引擎中断，不另起线程去杀。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::model::{ActionOption, CardPayload, truncate, valid_script};
use crate::validator::{self, MAX_BODY_LENGTH};

/// 回填和按钮钩子的预算。
pub const JOB_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_INFLIGHT: usize = 4;
const MAX_LOG_LINES: usize = 200;
const MAX_LOG_CHARS: usize = 2000;
const MAX_SOURCE_BYTES: u64 = 256 * 1024;
const MAX_FETCH_BODY: u64 = 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// QuickJS 堆上限。脚本是本机文件，这个数只挡住失控分配。
const MEMORY_LIMIT: usize = 32 * 1024 * 1024;

/// exec 的 `timeoutMs`：缺省 10 秒，钳到 100 ms…10 s。
pub fn clamp_exec_timeout(timeout_ms: Option<i64>) -> Duration {
    let ms = timeout_ms.unwrap_or(10_000).clamp(100, 10_000);
    Duration::from_millis(ms as u64)
}

/// `NC_SCRIPTS_DIR`，否则与 Swift / Tauri 版共享的脚本目录。
pub fn scripts_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("NC_SCRIPTS_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Application Support/MacDesktopNotify/scripts")
}

/// kv 存储的位置：脚本目录**外面**的 `kv.json`（`MacDesktopNotify/kv.json`）。
/// 脚本目录是客户端契约（别人也往里放 `.js`），kv 不混进去。
pub fn kv_path(scripts_dir: &Path) -> PathBuf {
    match scripts_dir.parent() {
        Some(parent) => parent.join("kv.json"),
        None => scripts_dir.join("kv.json"),
    }
}

/// 一次执行的结果。`value` 只在成功时有意义。
#[derive(Clone, Debug)]
pub struct ScriptOutput {
    pub ok: bool,
    pub value: Value,
    pub error: Option<String>,
    pub logs: Vec<String>,
}

impl ScriptOutput {
    pub fn failure(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            value: Value::Null,
            error: Some(error.into()),
            logs: Vec::new(),
        }
    }

    /// `/v1/exec` 与 WS exec 帧的载荷。失败也是 200，错误在 `error` 里。
    pub fn to_exec_json(&self) -> Value {
        let mut value = json!({"ok": self.ok, "logs": self.logs});
        if self.ok {
            value["result"] = self.value.clone();
        } else if let Some(error) = &self.error {
            value["error"] = error.clone().into();
        }
        value
    }
}

/// 不做任何事的宿主。工坊里「只跑一遍看看结果」用这个：脚本能 `console.log`
/// 和 `fetch`，但推不了通知（推了也无处可推——没有桥）。
pub struct NullHost;

impl ScriptHost for NullHost {
    fn push(&mut self, _fields: Value) -> String {
        "rejected: 试运行不能推送".into()
    }

    fn clear(&mut self, _group: Option<String>) {}
}

/// 脚本里的 `notify.*`。`push` 的返回值原样交回 JavaScript。
pub trait ScriptHost {
    fn push(&mut self, fields: Value) -> String;
    fn clear(&mut self, group: Option<String>);
    /// 改一张已在屏上的卡（`notify.update`）。默认不支持：宿主没实现就
    /// 如实说「不支持」，不假装成功。
    fn update(&mut self, _id: &str, _fields: Value) -> String {
        "rejected: 不支持原地更新".into()
    }
}

/// 回填入参：`{id, title, body, urgency, timeout?, group?, actions?}`。
pub fn backfill_input(item: &CardPayload) -> Value {
    let mut input = json!({
        "id": item.id.to_string(),
        "title": item.title,
        "source":item.source, "taskState":item.task_state,
        "body": item.body_markdown,
        "urgency": item.urgency.label(),
    });
    if let Some(timeout) = item.timeout {
        input["timeout"] = json!(timeout);
    }
    if let Some(group) = &item.group {
        input["group"] = json!(group);
    }
    if !item.actions.is_empty() {
        input["actions"] = serde_json::to_value(&item.actions).unwrap_or_else(|_| json!([]));
    }
    input
}

/// 按钮钩子入参：`{label, comment?, option?, args?, notification}`。
pub fn hook_input(
    label: &str,
    comment: Option<&str>,
    option: Option<&ActionOption>,
    args: Option<&Value>,
    notification: &CardPayload,
) -> Value {
    let mut input = json!({
        "label": label,
        "notification": backfill_input(notification),
    });
    if let Some(comment) = comment {
        input["comment"] = json!(comment);
    }
    if let Some(option) = option {
        input["option"] = json!({"label": option.label, "value": option.value});
    }
    if let Some(args) = args {
        input["args"] = args.clone();
    }
    input
}

/// 脚本返回的对象盖到原消息上。出现的键覆盖，缺席的键保持原值。
/// `clickUrl` 是例外：缺席就清掉。覆盖后的字段再走一遍入口归一化。
/// 卡片的 id、时间戳、已读、出现次数和 withheld 不动。
pub fn apply_backfill(original: &CardPayload, returned: &Value) -> Result<CardPayload, String> {
    apply_overlay(original, returned, false)
}

/// 盖字段。`keep_click_url` = 缺席时**不**清掉 `clickUrl`——入口钩子不该
/// 因为没提到链接就把链接弄丢（回填脚本则是「重写整条消息」，缺席即清）。
pub fn apply_overlay(
    original: &CardPayload,
    returned: &Value,
    keep_click_url: bool,
) -> Result<CardPayload, String> {
    let Some(overlay) = returned.as_object() else {
        return Err("脚本必须返回对象".into());
    };
    let mut push = json!({
        "title": original.title,
        "body": original.body_markdown,
        "urgency": original.urgency.label(),
        "actions": original.actions,
        "tags": original.tags,
    });
    if let Some(timeout) = original.timeout {
        push["timeout"] = json!(timeout);
    }
    if let Some(group) = &original.group {
        push["group"] = json!(group);
    }
    if let Some(url) = &original.click_url {
        push["clickUrl"] = json!(url);
    }
    if let Some(island) = &original.island {
        push["island"] = serde_json::to_value(island).unwrap_or(Value::Null);
    }
    if let Some(native) = original.native {
        push["native"] = json!(native);
    }
    const KEYS: &[&str] = &[
        "title", "body", "urgency", "timeout", "group", "tags", "actions", "clickUrl", "island",
        "native", "blocks",
    ];
    for key in KEYS {
        if overlay.contains_key(*key) {
            push[*key] = overlay[*key].clone();
        }
    }
    if !keep_click_url && !overlay.contains_key("clickUrl") {
        push.as_object_mut().map(|obj| obj.remove("clickUrl"));
    }
    let bytes = serde_json::to_vec(&push).map_err(|_| "回填无法编码".to_owned())?;
    let mut item = validator::validate(&bytes)
        .map_err(|(_, error)| error["error"].as_str().unwrap_or("回填被拒绝").to_owned())?;
    item.id = original.id;
    item.task_state = original.task_state;
    item.sensitive = original.sensitive;
    item.source.clone_from(&original.source);
    item.remind_at = original.remind_at;
    item.timestamp = original.timestamp;
    item.read = original.read;
    item.occurrences = original.occurrences;
    item.withheld = original.withheld;
    item.pinned = original.pinned;
    item.resolution = original.resolution.clone();
    item.retry_of = original.retry_of;
    item.script = None;
    Ok(item)
}

/// 失败也是一次回填：正文换成警告，并附上日志尾部三行。
pub fn failure_markdown(error: &str, logs: &[String]) -> String {
    let mut body = format!("⚠️ 脚本失败：{error}");
    let start = logs.len().saturating_sub(3);
    if start < logs.len() {
        body.push_str("\n\n");
        body.push_str(&logs[start..].join("\n"));
    }
    truncate(&body, MAX_BODY_LENGTH)
}

/// `notify.push` 的字段。去掉 `script`（防递归）；动作只留 url，
/// script / callback 键删掉，让归一化把它们当成普通链接或丢掉。
pub fn sanitize_push(mut fields: Value) -> Value {
    let Some(obj) = fields.as_object_mut() else {
        return Value::Null;
    };
    obj.remove("script");
    if let Some(actions) = obj.get_mut("actions").and_then(Value::as_array_mut) {
        for action in actions {
            if let Some(action) = action.as_object_mut() {
                action.remove("script");
                action.remove("callback");
            }
        }
    }
    fields
}

struct Permit {
    inflight: Arc<Mutex<usize>>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut count = self
            .inflight
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *count = count.saturating_sub(1);
    }
}

/// 进程内引擎。一次执行一个 QuickJS runtime，不跨线程共享。
#[derive(Clone)]
pub struct ScriptEngine {
    dir: PathBuf,
    inflight: Arc<Mutex<usize>>,
    /// 脚本的键值存储。`Arc`：一次执行里拿到的和下一次执行里拿到的��是同一份。
    kv: Arc<crate::kv::KvStore>,
}

impl ScriptEngine {
    /// kv 放在脚本目录里（`dir/kv.json`）。测试用这个：每个临时目录一份，
    /// 不会几个测试共用一个文件。
    pub fn new(dir: PathBuf) -> Self {
        let kv = crate::kv::KvStore::open(dir.join("kv.json"));
        Self::with_kv(dir, kv)
    }

    /// kv 放在指定路径（生产：脚本目录的旁边）。
    pub fn with_kv_path(dir: PathBuf, kv_path: PathBuf) -> Self {
        Self::with_kv(dir, crate::kv::KvStore::open(kv_path))
    }

    /// 自带 kv 存储（测试用：临时目录，不碰用户的真实文件）。
    pub fn with_kv(dir: PathBuf, kv: crate::kv::KvStore) -> Self {
        Self {
            dir,
            inflight: Arc::new(Mutex::new(0)),
            kv: Arc::new(kv),
        }
    }

    /// 键值存储。脚本里的 `kv.*` 就是它。
    pub fn kv(&self) -> &crate::kv::KvStore {
        &self.kv
    }

    fn try_acquire(&self) -> Option<Permit> {
        let mut count = self
            .inflight
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if *count >= MAX_INFLIGHT {
            return None;
        }
        *count += 1;
        drop(count);
        Some(Permit {
            inflight: self.inflight.clone(),
        })
    }

    /// 脚本文件在不在。入口钩子用它判断「要不要跑」——文件不在就安静跳过，
    /// 不必每次推送都报一次「找不到脚本」。
    pub fn exists(&self, name: &str) -> bool {
        valid_script(name) && self.dir.join(format!("{name}.js")).is_file()
    }

    /// 读脚本、占一个名额、跑完。文件不存在不占名额。
    pub fn execute(
        &self,
        name: &str,
        input: Value,
        timeout: Duration,
        host: &mut dyn ScriptHost,
    ) -> ScriptOutput {
        if !valid_script(name) {
            return ScriptOutput::failure("script 名非法（仅字母数字与 -_，最长 64）");
        }
        let path = self.dir.join(format!("{name}.js"));
        let source = match read_source(&path) {
            Ok(source) => source,
            Err(error) => return ScriptOutput::failure(error),
        };
        let Some(_permit) = self.try_acquire() else {
            return ScriptOutput::failure("busy");
        };
        evaluate(&source, &input, timeout, host, self.kv.clone())
    }
}

fn read_source(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|_| format!("找不到脚本 `{}`", file_stem(path)))?;
    if meta.len() > MAX_SOURCE_BYTES {
        return Err("脚本超过 256 KiB".into());
    }
    std::fs::read_to_string(path).map_err(|_| format!("找不到脚本 `{}`", file_stem(path)))
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("script")
        .to_owned()
}

fn push_log(logs: &mut Vec<String>, line: String) {
    let line = truncate(&line, MAX_LOG_CHARS);
    if logs.len() >= MAX_LOG_LINES {
        let overflow = logs.len() + 1 - MAX_LOG_LINES;
        logs.drain(0..overflow);
    }
    logs.push(line);
}

// 回调发生在跑脚本的那条线程上，而且一定在 `evaluate` 返回之前。
// QuickJS 的函数对象要活过 `Ctx`，用线程局部比把宿主引用塞进闭包简单。
thread_local! {
    static SCRIPT_HOST: RefCell<Option<(*mut (), *const ())>> = const { RefCell::new(None) };
    static SCRIPT_LOGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// 胖指针拆成数据指针和 vtable，好放进 `'static` 的线程局部。
fn erase_host(host: &mut dyn ScriptHost) -> (*mut (), *const ()) {
    let ptr = host as *mut dyn ScriptHost;
    unsafe { std::mem::transmute_copy(&ptr) }
}

fn restore_host(parts: (*mut (), *const ())) -> *mut dyn ScriptHost {
    unsafe { std::mem::transmute_copy(&parts) }
}

fn evaluate(
    source: &str,
    input: &Value,
    timeout: Duration,
    host: &mut dyn ScriptHost,
    kv: Arc<crate::kv::KvStore>,
) -> ScriptOutput {
    let runtime = match rquickjs::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => return ScriptOutput::failure(format!("脚本引擎无法启动：{error}")),
    };
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(256 * 1024);
    let deadline = Instant::now() + timeout;
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = match rquickjs::Context::full(&runtime) {
        Ok(context) => context,
        Err(error) => return ScriptOutput::failure(format!("脚本引擎无法启动：{error}")),
    };
    // 拆掉胖指针再存。下面的调用在本函数返回前结束。
    let erased = erase_host(host);
    SCRIPT_HOST.with(|slot| *slot.borrow_mut() = Some(erased));
    SCRIPT_LOGS.with(|slot| slot.borrow_mut().clear());
    let run = context.with(|ctx| bind_and_run(ctx, source, input, deadline, kv.clone()));
    SCRIPT_HOST.with(|slot| *slot.borrow_mut() = None);
    let logs = SCRIPT_LOGS.with(|slot| std::mem::take(&mut *slot.borrow_mut()));
    match run {
        Ok(value) => ScriptOutput {
            ok: true,
            value,
            error: None,
            logs,
        },
        Err(error) => {
            let message =
                if Instant::now() >= deadline || error.to_lowercase().contains("interrupt") {
                    "超时".to_owned()
                } else {
                    error
                };
            ScriptOutput {
                ok: false,
                value: Value::Null,
                error: Some(message),
                logs,
            }
        }
    }
}

fn bind_and_run(
    ctx: rquickjs::Ctx<'_>,
    source: &str,
    input: &Value,
    deadline: Instant,
    kv: Arc<crate::kv::KvStore>,
) -> Result<Value, String> {
    use rquickjs::CatchResultExt as _;
    let globals = ctx.globals();
    globals
        .set(
            "__log",
            rquickjs::Function::new(ctx.clone(), |line: String| {
                SCRIPT_LOGS.with(|slot| push_log(&mut slot.borrow_mut(), line));
            })
            .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    globals
        .set(
            "__push",
            rquickjs::Function::new(ctx.clone(), |payload: String| -> String {
                let fields = serde_json::from_str(&payload).unwrap_or(Value::Null);
                call_host(|host| host.push(sanitize_push(fields)))
                    .unwrap_or_else(|| "rejected: 通知中心不可用".into())
            })
            .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    globals
        .set(
            "__clear",
            rquickjs::Function::new(ctx.clone(), |group: String| {
                let group = if group.is_empty() { None } else { Some(group) };
                call_host(|host| host.clear(group));
            })
            .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    globals
        .set(
            "__update",
            rquickjs::Function::new(ctx.clone(), |id: String, payload: String| -> String {
                let fields = serde_json::from_str(&payload).unwrap_or(Value::Null);
                call_host(|host| host.update(&id, fields))
                    .unwrap_or_else(|| "rejected: 通知中心不可用".into())
            })
            .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    globals
        .set(
            "__kvGet",
            rquickjs::Function::new(ctx.clone(), {
                let kv = kv.clone();
                move |key: String| -> String { crate::kv::kv_get(&kv, &key).to_string() }
            })
            .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    globals
        .set(
            "__kvSet",
            rquickjs::Function::new(ctx.clone(), {
                let kv = kv.clone();
                move |key: String, value: String| -> String {
                    let parsed = serde_json::from_str(&value).unwrap_or(Value::Null);
                    crate::kv::kv_set(&kv, &key, parsed).to_string()
                }
            })
            .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    globals
        .set(
            "__kvDel",
            rquickjs::Function::new(ctx.clone(), {
                let kv = kv.clone();
                move |key: String| -> String { crate::kv::kv_del(&kv, &key).to_string() }
            })
            .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    globals
        .set(
            "__kvKeys",
            rquickjs::Function::new(ctx.clone(), move || -> String {
                crate::kv::kv_keys(&kv).to_string()
            })
            .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    globals
        .set(
            "__fetch",
            rquickjs::Function::new(ctx.clone(), move |url: String, options: String| -> String {
                let parsed = serde_json::from_str(&options).unwrap_or(Value::Null);
                http_fetch(&url, &parsed, deadline).to_string()
            })
            .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    let input_json = serde_json::to_string(input).unwrap_or_else(|_| "null".into());
    globals
        .set("__inputJson", input_json)
        .map_err(|error| error.to_string())?;
    match ctx.eval::<String, _>(wrap(source).as_str()).catch(&ctx) {
        Ok(encoded) => {
            serde_json::from_str(&encoded).map_err(|_| "脚本返回值无法编码为 JSON".into())
        }
        Err(error) => Err(error.to_string()),
    }
}

/// 先把指针取出再调用，避免回调里再次借用线程局部。
fn call_host<T>(body: impl FnOnce(&mut dyn ScriptHost) -> T) -> Option<T> {
    let parts = SCRIPT_HOST.with(|slot| *slot.borrow())?;
    // 指针只在 `evaluate` 返回前、并且只在这条线程上使用。
    Some(body(unsafe { &mut *restore_host(parts) }))
}

/// 用户正文放进 `function (input)`，外层 IIFE 把返回值收成 JSON 字符串。
fn wrap(source: &str) -> String {
    format!(
        r#"(function() {{
  const __input = JSON.parse(__inputJson);
  function __show(value) {{
    if (typeof value === "string") return value;
    if (value === undefined) return "undefined";
    if (value === null) return "null";
    if (typeof value === "object") {{
      try {{ return JSON.stringify(value); }} catch (error) {{ return String(value); }}
    }}
    return String(value);
  }}
  const console = {{
    log: function() {{
      const parts = [];
      for (let i = 0; i < arguments.length; i++) parts.push(__show(arguments[i]));
      __log(parts.join(" "));
    }}
  }};
  const notify = {{
    push: function(fields) {{
      return __push(JSON.stringify(fields === undefined ? null : fields));
    }},
    clear: function(group) {{
      __clear(group === undefined || group === null ? "" : String(group));
    }},
    update: function(id, fields) {{
      return __update(String(id), JSON.stringify(fields === undefined ? null : fields));
    }}
  }};
  const kv = {{
    get: function(key) {{
      return JSON.parse(__kvGet(String(key)));
    }},
    set: function(key, value) {{
      return JSON.parse(__kvSet(String(key), JSON.stringify(value === undefined ? null : value)));
    }},
    del: function(key) {{
      return JSON.parse(__kvDel(String(key)));
    }},
    keys: function() {{
      return JSON.parse(__kvKeys());
    }}
  }};
  function fetch(url, options) {{
    return JSON.parse(__fetch(String(url), JSON.stringify(options === undefined ? null : options)));
  }}
  const __user = (function() {{
    return function (input) {{
{source}
    }};
  }})();
  const __ret = __user(__input);
  if (typeof __ret === "undefined") return "null";
  const encoded = JSON.stringify(__ret);
  return encoded === undefined ? "null" : encoded;
}})()"#
    )
}

fn http_fetch(url: &str, options: &Value, deadline: Instant) -> Value {
    let Ok(parsed) = url::Url::parse(url) else {
        return fetch_error("URL 不合法");
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return fetch_error("只允许 http/https");
    }
    let method = options
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET")
        .trim()
        .to_ascii_uppercase();
    if !matches!(
        method.as_str(),
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"
    ) {
        return fetch_error("方法不支持");
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    let timeout = remaining.min(FETCH_TIMEOUT);
    if timeout.is_zero() {
        return fetch_error("超时");
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout_write(timeout)
        .build();
    let mut request = agent.request(&method, parsed.as_str());
    if let Some(headers) = options.get("headers").and_then(Value::as_object) {
        for (name, value) in headers {
            let Some(value) = value.as_str() else {
                continue;
            };
            if header_is_unsafe(name) || header_is_unsafe(value) {
                continue;
            }
            request = request.set(name, value);
        }
    }
    let body = options.get("body").and_then(Value::as_str).unwrap_or("");
    let result = if body.is_empty() || method == "GET" || method == "HEAD" {
        request.call()
    } else {
        request.send_string(body)
    };
    match result {
        Ok(response) => response_json(response.status(), response),
        Err(ureq::Error::Status(status, response)) => response_json(status, response),
        Err(error) => fetch_error(&error.to_string()),
    }
}

fn header_is_unsafe(value: &str) -> bool {
    value
        .bytes()
        .any(|byte| byte == b'\r' || byte == b'\n' || byte == 0)
}

fn response_json(status: u16, response: ureq::Response) -> Value {
    use std::io::Read as _;
    let mut buf = Vec::new();
    let _ = response
        .into_reader()
        .take(MAX_FETCH_BODY)
        .read_to_end(&mut buf);
    json!({
        "ok": (200..300).contains(&status),
        "status": status,
        "body": String::from_utf8_lossy(&buf),
    })
}

fn fetch_error(error: &str) -> Value {
    json!({"ok": false, "status": 0, "body": "", "error": error})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex as StdMutex};
    use std::thread;

    struct RecordingHost {
        pushed: Vec<Value>,
        cleared: Vec<Option<String>>,
        push_result: String,
        updated: Vec<(String, Value)>,
        update_result: String,
    }

    impl RecordingHost {
        fn ok() -> Self {
            Self {
                pushed: Vec::new(),
                cleared: Vec::new(),
                push_result: "displayed".into(),
                updated: Vec::new(),
                update_result: "updated".into(),
            }
        }
    }

    impl ScriptHost for RecordingHost {
        fn push(&mut self, fields: Value) -> String {
            self.pushed.push(fields);
            self.push_result.clone()
        }

        fn clear(&mut self, group: Option<String>) {
            self.cleared.push(group);
        }

        fn update(&mut self, id: &str, fields: Value) -> String {
            self.updated.push((id.to_owned(), fields));
            self.update_result.clone()
        }
    }

    fn engine_with(source_name: &str, source: &str) -> (ScriptEngine, PathBuf) {
        let dir = std::env::temp_dir().join(format!("gpui-nc-script-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{source_name}.js")), source).unwrap();
        // kv 显式给临时路径：默认路径在脚本目录的旁边，测试里那是 /tmp——
        // 几个测试会共用同一个 kv 文件。
        let kv = crate::kv::KvStore::open(dir.join("kv.json"));
        (ScriptEngine::with_kv(dir.clone(), kv), dir)
    }

    #[test]
    fn return_overlays_input_and_logs_are_capped() {
        let (engine, _dir) = engine_with(
            "fill",
            r#"
            console.log("a", {k: 1});
            console.log("x".repeat(3000));
            return { title: input.title + "!", body: input.body, keep: true };
            "#,
        );
        let mut host = RecordingHost::ok();
        let output = engine.execute(
            "fill",
            json!({"title": "构建", "body": "原文"}),
            Duration::from_secs(2),
            &mut host,
        );
        assert!(output.ok, "{:?}", output.error);
        assert_eq!(output.value["title"], "构建!");
        assert_eq!(output.value["body"], "原文");
        assert!(output.value.get("keep").is_some());
        assert_eq!(output.logs[0], r#"a {"k":1}"#);
        assert_eq!(output.logs[1].chars().count(), MAX_LOG_CHARS);
    }

    #[test]
    fn kv_reads_and_writes_across_executions() {
        let (engine, _dir) = engine_with(
            "state",
            r#"
            const seen = kv.get("seen");
            const count = (seen || 0) + 1;
            kv.set("seen", count);
            kv.set("last", { at: "now", n: count });
            return { count, keys: kv.keys(), last: kv.get("last") };
            "#,
        );
        let mut host = RecordingHost::ok();
        let first = engine.execute("state", json!({}), Duration::from_secs(2), &mut host);
        assert!(first.ok, "{:?}", first.error);
        assert_eq!(first.value["count"], 1);
        assert_eq!(first.value["last"]["n"], 1);

        // 第二次跑：状态还在（同一个存储）。
        let second = engine.execute("state", json!({}), Duration::from_secs(2), &mut host);
        assert_eq!(second.value["count"], 2);
        assert_eq!(second.value["last"]["n"], 2);
        assert_eq!(second.value["keys"], json!(["last", "seen"]));
    }

    #[test]
    fn kv_deletes_and_reports_errors() {
        let (engine, _dir) = engine_with(
            "state",
            r#"
            kv.set("a", 1);
            const removed = kv.del("a");
            const missing = kv.del("a");
            const bad = kv.set("", 1);
            return { removed, missing, bad, value: kv.get("a") };
            "#,
        );
        let mut host = RecordingHost::ok();
        let output = engine.execute("state", json!({}), Duration::from_secs(2), &mut host);
        assert!(output.ok, "{:?}", output.error);
        assert_eq!(output.value["removed"], true);
        assert_eq!(output.value["missing"], false);
        assert_eq!(output.value["bad"]["ok"], false);
        assert_eq!(output.value["value"], Value::Null);
    }

    #[test]
    fn notify_update_passes_the_id_and_the_patch_through() {
        let (engine, _dir) = engine_with(
            "upd",
            r#"
            const outcome = notify.update("11111111-2222-3333-4444-555555555555", {
              island: { text: "60%", progress: 0.6 }
            });
            return outcome;
            "#,
        );
        let mut host = RecordingHost::ok();
        let output = engine.execute("upd", json!({}), Duration::from_secs(2), &mut host);
        assert!(output.ok, "{:?}", output.error);
        assert_eq!(output.value, "updated");
        assert_eq!(host.updated.len(), 1);
        assert_eq!(host.updated[0].0, "11111111-2222-3333-4444-555555555555");
        assert_eq!(host.updated[0].1["island"]["progress"], 0.6);
    }

    #[test]
    fn push_strips_nested_script_and_clear_forwards_the_group() {
        let (engine, _dir) = engine_with(
            "bridge",
            r#"
            const outcome = notify.push({
              title: "内推",
              script: "again",
              actions: [{label: "开", url: "https://e.example", script: "no", callback: "https://c.example"}]
            });
            notify.clear("ci");
            notify.clear();
            return outcome;
            "#,
        );
        let mut host = RecordingHost::ok();
        let output = engine.execute("bridge", json!({}), Duration::from_secs(2), &mut host);
        assert!(output.ok, "{:?}", output.error);
        assert_eq!(output.value, "displayed");
        assert!(host.pushed[0].get("script").is_none());
        let action = &host.pushed[0]["actions"][0];
        assert_eq!(action["url"], "https://e.example");
        assert!(action.get("script").is_none());
        assert!(action.get("callback").is_none());
        assert_eq!(host.cleared, vec![Some("ci".into()), None]);
    }

    #[test]
    fn missing_file_and_bad_name_do_not_take_a_slot() {
        let engine = ScriptEngine::new(PathBuf::from("/tmp/gpui-nc-no-such-scripts"));
        let mut host = RecordingHost::ok();
        let missing = engine.execute("nope", json!({}), Duration::from_secs(1), &mut host);
        assert_eq!(missing.error.as_deref(), Some("找不到脚本 `nope`"));
        let bad = engine.execute("../x", json!({}), Duration::from_secs(1), &mut host);
        assert!(bad.error.unwrap().contains("非法"));
    }

    #[test]
    fn fourth_slot_is_the_last_and_the_next_is_busy() {
        let (engine, _dir) = engine_with("block", r#"return notify.push({title: "t"});"#);
        let entered = Arc::new(AtomicUsize::new(0));
        let release = Arc::new((StdMutex::new(false), Condvar::new()));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let engine = engine.clone();
            let entered = entered.clone();
            let release = release.clone();
            handles.push(thread::spawn(move || {
                struct Hold {
                    entered: Arc<AtomicUsize>,
                    release: Arc<(StdMutex<bool>, Condvar)>,
                }
                impl ScriptHost for Hold {
                    fn push(&mut self, _fields: Value) -> String {
                        self.entered.fetch_add(1, Ordering::SeqCst);
                        let (lock, cv) = &*self.release;
                        let mut go = lock.lock().unwrap();
                        while !*go {
                            go = cv.wait(go).unwrap();
                        }
                        "displayed".into()
                    }
                    fn clear(&mut self, _group: Option<String>) {}
                }
                let mut host = Hold { entered, release };
                engine.execute("block", json!({}), Duration::from_secs(5), &mut host)
            }));
        }
        let start = Instant::now();
        while entered.load(Ordering::SeqCst) < 4 {
            if start.elapsed() > Duration::from_secs(5) {
                panic!("四个脚本没有都进入 push");
            }
            thread::sleep(Duration::from_millis(10));
        }
        let mut host = RecordingHost::ok();
        let busy = engine.execute("block", json!({}), Duration::from_secs(1), &mut host);
        assert_eq!(busy.error.as_deref(), Some("busy"));
        assert!(host.pushed.is_empty(), "busy 不能再调用宿主");
        {
            let (lock, cv) = &*release;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        for handle in handles {
            let output = handle.join().unwrap();
            assert!(output.ok, "{:?}", output.error);
        }
    }

    #[test]
    fn a_tight_loop_is_interrupted() {
        let (engine, _dir) = engine_with("loop", "while (true) {}");
        let mut host = RecordingHost::ok();
        let started = Instant::now();
        let output = engine.execute("loop", json!({}), Duration::from_millis(200), &mut host);
        assert!(!output.ok);
        assert_eq!(output.error.as_deref(), Some("超时"));
        assert!(started.elapsed() < Duration::from_secs(3), "中断没有生效");
    }

    #[test]
    fn fetch_rejects_non_http_and_reads_a_local_response() {
        let (engine, _dir) = engine_with(
            "net",
            r#"
            const blocked = fetch("file:///etc/passwd");
            const page = fetch(input.url);
            return { blocked: blocked.error, status: page.status, body: page.body, ok: page.ok };
            "#,
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            let _ = std::io::Write::write_all(
                &mut stream,
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK",
            );
        });
        let mut host = RecordingHost::ok();
        let output = engine.execute(
            "net",
            json!({"url": format!("http://127.0.0.1:{port}/")}),
            Duration::from_secs(3),
            &mut host,
        );
        assert!(output.ok, "{:?}", output.error);
        assert_eq!(output.value["blocked"], "只允许 http/https");
        assert_eq!(output.value["status"], 200);
        assert_eq!(output.value["body"], "OK");
        assert_eq!(output.value["ok"], true);
    }

    #[test]
    fn backfill_keeps_absent_keys_except_click_url_and_renormalizes() {
        let mut original = CardPayload::minimal("待定");
        original.body_markdown = "原文".into();
        original.click_url = Some("https://old.example".into());
        original.group = Some("ci".into());
        original.occurrences = 3;
        let id = original.id;
        let updated = apply_backfill(
            &original,
            &json!({
                "title": "完成",
                "body": "新正文",
                "timeout": 100,
                "actions": [{"label": "看", "url": "https://new.example"}]
            }),
        )
        .unwrap();
        assert_eq!(updated.id, id);
        assert_eq!(updated.title, "完成");
        assert_eq!(updated.body_markdown, "新正文");
        assert_eq!(updated.timeout, Some(60.0), "超时要重新钳制");
        assert!(updated.click_url.is_none(), "没返回 clickUrl 就要清掉");
        assert_eq!(updated.group.as_deref(), Some("ci"));
        assert_eq!(updated.occurrences, 3);
        assert_eq!(updated.actions.len(), 1);
        assert!(updated.script.is_none());

        let kept = apply_backfill(
            &original,
            &json!({"clickUrl": "https://keep.example", "title": "仍在"}),
        )
        .unwrap();
        assert_eq!(kept.click_url.as_deref(), Some("https://keep.example"));
        assert_eq!(kept.body_markdown, "原文");

        let rejected = apply_backfill(&original, &json!(1)).unwrap_err();
        assert!(rejected.contains("对象"));
    }

    #[test]
    fn failure_markdown_appends_the_last_three_log_lines() {
        let text = failure_markdown("爆炸", &["1".into(), "2".into(), "3".into(), "4".into()]);
        assert!(text.starts_with("⚠️ 脚本失败：爆炸"));
        assert!(text.contains("2\n3\n4"));
        assert!(!text.contains("1\n"));
    }

    #[test]
    fn hook_input_carries_the_chosen_option_next_to_the_comment() {
        let notification = CardPayload::minimal("部署");
        let option = ActionOption {
            label: "生产".into(),
            value: "prod".into(),
        };
        let input = hook_input(
            "部署",
            Some("走灰度"),
            Some(&option),
            Some(&json!({"env": "prod"})),
            &notification,
        );
        assert_eq!(input["label"], "部署");
        assert_eq!(input["comment"], "走灰度");
        assert_eq!(input["option"]["label"], "生产");
        assert_eq!(input["option"]["value"], "prod");
        assert_eq!(input["args"]["env"], "prod");
        assert_eq!(input["notification"]["id"], notification.id.to_string());

        // 没挑选项、没写批注：这两个键不出现，老脚本不受影响。
        let bare = hook_input("部署", None, None, None, &notification);
        assert!(bare.get("option").is_none() && bare.get("comment").is_none());
    }

    #[test]
    fn backfill_keeps_the_users_marks_and_the_decision() {
        let mut original = CardPayload::minimal("待定");
        original.pinned = true;
        original.retry_of = Some(uuid::Uuid::new_v4());
        original.resolution = Some(crate::model::ActionResolution::recorded(
            crate::model::Decision {
                action: 0,
                comment: None,
                option: Some(ActionOption {
                    label: "生产".into(),
                    value: "prod".into(),
                }),
                decided_at: 1_700_000_000.0,
            },
            "部署".into(),
            crate::model::DeliveryState::Failed {
                reason: "HTTP 502".into(),
            },
        ));
        let updated = apply_backfill(&original, &json!({"title": "完成"})).unwrap();
        assert!(updated.pinned);
        assert_eq!(updated.retry_of, original.retry_of);
        assert_eq!(updated.resolution, original.resolution);
    }
}
