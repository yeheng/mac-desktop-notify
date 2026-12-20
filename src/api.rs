//! HTTP + WebSocket + Unix socket 三通道 API。
//!
//! Swift `HTTPServer/HTTPCodec/APIRouter/WSEventHub/APIListenerService` 的
//! 移植（经由 Tauri 版）：同一套路由同时挂在 127.0.0.1 TCP 与 Unix socket
//! 上；`/v1/events` 升级为 WebSocket 后可收命令帧、发事件帧。协议要点：
//!
//! - HTTP/1.1 每响应 `Connection: close`（无 keep-alive）；
//! - 头 ≤ 8 KiB（超限 431）、体 ≤ 32 KiB（超限 413，不是畸形）；
//! - Host 头必须是本机名（DNS rebinding 防御），带 Origin 的请求还必须
//!   来自本机（跨站请求防御）；
//! - 错误形状统一 `{"error":…, "field":…?}`；405 = 已知路径错方法；
//! - 校验/归一化全部走 validator 一条管线（HTTP 与 WS 两扇门共享）。
//!
//! 线程模型：每个连接一个 OS 线程（上限 64），全部通过 [`Bridge`] 把命令
//! 送进 GPUI 主线程的 actor 并同步等应答——这里没有任何通知状态。

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::center::{AskOutcome, Bridge, Command, StatusSnapshot, WaitSink};
use crate::hub::{Hub, poll};
use crate::model::{ActionResolution, CardPayload, LivePatch, NotificationAction, PushOutcome};
use crate::validator;

// ── 桥接：actor 往返（测试换假实现） ──────────────────────────────────

pub trait ApiBridge: Send + Sync + 'static {
    /// 同步投递并等待去向应答（HTTP/WS 门要 outcome）。
    ///
    /// `None` = 通知中心没应答（actor 卡住或正在退出）。这与
    /// `PushOutcome::Withheld` 是两回事：后者是静默闸门拦下、确实
    /// 只入了历史。分不清就会把“没送出去”说成“送出去了”。
    fn deliver(&self, item: CardPayload) -> Option<PushOutcome>;
    fn send(&self, command: Command);
    fn broadcast_ask(&self, item: CardPayload, wait: Duration) -> Option<bool> {
        self.send(Command::Ask(Box::new(item), wait, WaitSink::Broadcast));
        Some(true)
    }
    fn status(&self) -> Option<StatusSnapshot>;
    /// 历史全量 + 已读 id 集（/v1/history 与 unreadCount 的数据源）。
    fn history(&self) -> Option<(Vec<CardPayload>, Vec<uuid::Uuid>)>;
    /// 同步跑一个用户脚本。失败也是载荷里的 `ok: false`，不是 HTTP 错误。
    fn exec_script(&self, script: &str, input: Option<Value>, timeout_ms: Option<i64>) -> Value {
        let _ = (input, timeout_ms);
        json!({
            "ok": false,
            "error": format!("找不到脚本 `{script}`"),
            "logs": [],
        })
    }
    /// `/v1/ask`：上屏并阻塞到用户决策、卡片离屏或 `wait` 到期。
    /// 默认实现没有等待者机制——回 `None`，路由层回 503。
    fn ask(&self, item: CardPayload, wait: Duration) -> Option<AskOutcome> {
        let _ = (item, wait);
        None
    }
    fn update_task(&self, _id: uuid::Uuid, _patch: LivePatch) -> Option<bool> {
        None
    }
    /// `PATCH /v1/live/{group}`：原地改这一组最新的一张在屏卡。
    /// `Some(true)` = 改到了；`Some(false)` = 该组没有在屏的卡（不是错误）；
    /// `None` = 通知中心没应答。
    fn update_live(&self, group: String, patch: LivePatch) -> Option<bool> {
        let _ = (group, patch);
        None
    }
}

impl ApiBridge for Bridge {
    fn broadcast_ask(&self, item: CardPayload, wait: Duration) -> Option<bool> {
        match self.gate_pass(item) {
            crate::ingress::GateOutcome::Drop => Some(false),
            crate::ingress::GateOutcome::Pass(item) => self
                .send(Command::Ask(item, wait, WaitSink::Broadcast))
                .then_some(true),
        }
    }

    fn update_task(&self, id: uuid::Uuid, mut patch: LivePatch) -> Option<bool> {
        patch.task_only = true;
        self.update_card(id, patch)
    }

    fn deliver(&self, item: CardPayload) -> Option<PushOutcome> {
        Bridge::deliver(self, item)
    }

    fn ask(&self, item: CardPayload, wait: Duration) -> Option<AskOutcome> {
        Bridge::ask(self, item, wait)
    }

    fn update_live(&self, group: String, patch: LivePatch) -> Option<bool> {
        Bridge::update_live(self, group, patch)
    }

    fn send(&self, command: Command) {
        let _ = Bridge::send(self, command);
    }

    fn status(&self) -> Option<StatusSnapshot> {
        Bridge::status(self)
    }

    fn history(&self) -> Option<(Vec<CardPayload>, Vec<uuid::Uuid>)> {
        Bridge::history(self).map(|snapshot| (snapshot.items, snapshot.read_ids))
    }

    fn exec_script(&self, script: &str, input: Option<Value>, timeout_ms: Option<i64>) -> Value {
        self.run_script(
            script,
            input.unwrap_or_else(|| json!({})),
            crate::script::clamp_exec_timeout(timeout_ms),
        )
    }
}

// ── HTTP codec（Swift HTTPCodec 移植） ─────────────────────────────────

pub const MAX_HEAD_LENGTH: usize = 8192;
pub const MAX_BODY_LENGTH: usize = 32768;
/// `/v1/history` 的 limit 上限。README 与客户端都按这个数做契约。
pub const MAX_HISTORY_LIMIT: usize = 50;

pub struct HttpHead {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub content_length: usize,
}

pub enum HeadResult {
    NeedMore,
    Malformed,
    /// 头部本身就超限（> 8 KiB）。与 Malformed 分开：这个有话可说，
    /// 客户端应该收到 431 而不是“连接被重置”。
    TooLarge,
    Head(HttpHead, Vec<u8>),
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// percent 解码；失败回退原文（键值同一策略——Swift 同款）。
fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            // '%' 后必须还剩两个十六进制位，否则这就不是一个转义序列。
            b'%' if i + 2 < bytes.len() => {
                let hex = bytes.get(i + 1..i + 3);
                match hex.and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 3;
                    }
                    None => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned())
}

pub fn parse_request_head(data: &[u8]) -> HeadResult {
    let delim = b"\r\n\r\n";
    let Some(pos) = find_subslice(data, delim) else {
        // 头部缓冲可能已含 ≤3 字节 delimiter 前缀，仍然可以顶到上限。
        return if data.len() > MAX_HEAD_LENGTH + 3 {
            HeadResult::TooLarge
        } else {
            HeadResult::NeedMore
        };
    };
    if pos > MAX_HEAD_LENGTH {
        return HeadResult::TooLarge;
    }
    let head_text = String::from_utf8_lossy(&data[..pos]);
    let mut lines = head_text.split("\r\n");
    let Some(request_line) = lines.next() else {
        return HeadResult::Malformed;
    };
    let parts: Vec<&str> = request_line.split(' ').filter(|p| !p.is_empty()).collect();
    // `METHOD SP target SP HTTP-version`；短于此或没有 HTTP/ 版本词 = 非法。
    if parts.len() < 3 || !parts[2].starts_with("HTTP/") {
        return HeadResult::Malformed;
    }
    let method = parts[0].to_uppercase();
    let target = parts[1];

    let (path, query) = match target.split_once('?') {
        Some((path, qs)) => {
            let mut query = HashMap::new();
            for pair in qs.split('&') {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                query.insert(percent_decode(k), percent_decode(v));
            }
            (path.to_owned(), query)
        }
        None => (target.to_owned(), HashMap::new()),
    };

    let mut headers = HashMap::new();
    for line in lines {
        let Some(colon) = line.find(':') else {
            return HeadResult::Malformed;
        };
        let key = line[..colon].trim().to_lowercase();
        let value = line[colon + 1..].trim().to_owned();
        headers.insert(key, value);
    }

    // 负 Content-Length 畸形；解析失败 = 视作无体（0）；超长不是畸形——
    // 服务器用 413 回答后关闭。
    let content_length = match headers.get("content-length") {
        Some(v) => match v.parse::<i64>() {
            Ok(n) if n < 0 => return HeadResult::Malformed,
            Ok(n) => n as usize,
            Err(_) => 0,
        },
        None => 0,
    };

    HeadResult::Head(
        HttpHead {
            method,
            path,
            query,
            headers,
            content_length,
        },
        data[pos + 4..].to_vec(),
    )
}

pub fn response(status: u16, reason: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    out
}

pub fn reason_for(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        101 => "Switching Protocols",
        _ => "Status",
    }
}

/// Host 头必须点名本机（DNS rebinding / 浏览器顺手打本地端口的防御）。
/// 缺席 = 非浏览器客户端（Unix socket 上的 curl），放行。
pub fn is_local_host(host_header: Option<&str>) -> bool {
    let Some(host) = host_header.filter(|h| !h.is_empty()) else {
        return true;
    };
    let mut host = host.to_lowercase();
    if host.starts_with('[') {
        if let Some(close) = host.find(']') {
            host.truncate(close + 1);
        }
    } else if let Some(colon) = host.find(':') {
        host.truncate(colon);
    }
    host == "127.0.0.1" || host == "localhost" || host == "[::1]"
}

/// Origin 白名单：只有本机来源算数。
///
/// 端口不比：浏览器发的是 `http://127.0.0.1:5173` 这种带端口的 Origin，
/// 整个字符串比对会把本机调试页面的真实请求也拒掉。
///
/// `null` 不在名单里：沙箱 iframe 与本地文件页都发 `Origin: null`，
/// 放行它等于对任意站点开门。
pub fn is_allowed_origin(origin: &str) -> bool {
    let origin = origin.trim();
    if origin.is_empty() {
        return false;
    }
    if origin.eq_ignore_ascii_case("file://") {
        return true;
    }
    let Ok(parsed) = url::Url::parse(origin) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1"
    )
}

/// 请求带的 Origin 必须指向本机——这是跨站请求（CSRF）的闸。
///
/// 浏览器发起的跨站 POST 一定带 Origin；不带 Origin 的是命令行客户端
/// （curl、脚本），它们不受浏览器同源策略约束，放行。闸门对所有方法
/// 生效，不只 WS 升级：只有 WS 有 Origin 闸的话，任何网页都能用简单
/// POST 打 `/v1/push`（往桌面弹通知）、`/v1/clear`（清历史）、
/// `/v1/exec`（跑脚本）——Host 头挡不住这个，浏览器发的就是 127.0.0.1。
pub fn origin_gate(headers: &HashMap<String, String>) -> bool {
    match headers.get("origin") {
        Some(origin) => is_allowed_origin(origin),
        None => true,
    }
}

/// 监听地址是不是回环（只有本机够得着）。
pub fn is_loopback_bind(bind: &str) -> bool {
    let host = bind.trim();
    host.is_empty()
        || host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|addr| addr.is_loopback())
}

/// `Authorization: Bearer <令牌>` 对不对。
///
/// 令牌比的是**字节**（不是字符）：令牌是 ASCII，用字节比避免 Unicode
/// 规范化把两个不同的令牌看成同一个。
pub fn bearer_ok(headers: &HashMap<String, String>, token: &str) -> bool {
    let Some(value) = headers.get("authorization") else {
        return false;
    };
    let Some(rest) = value.trim().strip_prefix("Bearer ") else {
        return false;
    };
    let given = rest.trim().as_bytes();
    let expected = token.as_bytes();
    // 长度不同就直接拒（不补齐——长度泄露不是威胁）。
    if given.len() != expected.len() {
        return false;
    }
    given
        .iter()
        .zip(expected.iter())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// RFC 6455 的 Sec-WebSocket-Key：存在且是合法 base64（Swift handshakeKey）。
fn valid_ws_key(key: &str) -> bool {
    if key.is_empty() || !key.len().is_multiple_of(4) {
        return false;
    }
    let bytes = key.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        let ok = b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/';
        let is_pad = *b == b'=' && i >= bytes.len() - 2;
        if !(ok || is_pad) {
            return false;
        }
    }
    true
}

// ── 路由（Swift APIRouter 移植：一条管线，两扇门） ────────────────────

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ClearDto {
    group: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SilenceDto {
    minutes: Option<i64>,
    group: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExecDto {
    script: String,
    input: Option<Value>,
    timeout_ms: Option<i64>,
}

pub fn default_silence_minutes() -> i64 {
    60
}
pub fn max_silence_minutes() -> i64 {
    1440
}

/// 静默请求的纯语义（Swift resolveSilence）：None=默认一小时；≤0=恢复；
/// 其余 clamp 到 1440。坏 JSON 是 400，绝不悄悄恢复。
#[derive(Debug, PartialEq)]
pub enum SilenceRequest {
    Silence(i64),
    Resume,
}

pub fn resolve_silence(minutes: Option<i64>) -> SilenceRequest {
    let minutes = minutes.unwrap_or_else(default_silence_minutes);
    if minutes <= 0 {
        return SilenceRequest::Resume;
    }
    SilenceRequest::Silence(minutes.min(max_silence_minutes()))
}

fn now_epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

struct SilenceApplied {
    silenced: bool,
    until: Option<f64>,
    /// 有组时这次请求只动这一组，`silenced` 说的是该组租约。
    group: Option<String>,
}

/// 静默管线（HTTP POST 与 WS silence 帧共用）。
/// 无 `group` 时是全局租约；有组时只动那一组。空白组是 400，不会悄悄变成全局。
fn apply_silence(
    bridge: &Arc<dyn ApiBridge>,
    minutes: Option<i64>,
    group: Option<&str>,
) -> Result<SilenceApplied, (u16, Value)> {
    if let Some(raw) = group {
        let Some(key) = validator::norm_group(Some(raw)) else {
            return Err(validator::error(400, "group 为空", Some("group")));
        };
        return Ok(match resolve_silence(minutes) {
            SilenceRequest::Resume => {
                bridge.send(Command::SilenceGroup {
                    group: key.clone(),
                    minutes: None,
                });
                SilenceApplied {
                    silenced: false,
                    until: None,
                    group: Some(key),
                }
            }
            SilenceRequest::Silence(minutes) => {
                bridge.send(Command::SilenceGroup {
                    group: key.clone(),
                    minutes: Some(minutes as f64),
                });
                SilenceApplied {
                    silenced: true,
                    until: Some(now_epoch() + minutes as f64 * 60.0),
                    group: Some(key),
                }
            }
        });
    }
    Ok(match resolve_silence(minutes) {
        SilenceRequest::Resume => {
            bridge.send(Command::Silence(None));
            SilenceApplied {
                silenced: false,
                until: None,
                group: None,
            }
        }
        SilenceRequest::Silence(minutes) => {
            bridge.send(Command::Silence(Some(minutes as f64)));
            SilenceApplied {
                silenced: true,
                until: Some(now_epoch() + minutes as f64 * 60.0),
                group: None,
            }
        }
    })
}

/// 历史条目 wire 形状（Swift HistoryItemDTO）：body（不是 bodyMarkdown），
/// timeout/group/native 缺席即省略。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItemDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_state: Option<crate::model::TaskState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub island: Option<crate::model::StatusLine>,
    pub id: uuid::Uuid,
    pub title: String,
    pub body: String,
    pub urgency: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<f64>,
    pub timestamp: f64,
    pub actions: Vec<NotificationAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub tags: Vec<String>,
    pub read: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native: Option<bool>,
    pub withheld: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub pinned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<ActionResolution>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

pub fn history_item_dto(item: &CardPayload, read: bool) -> HistoryItemDto {
    HistoryItemDto {
        id: item.id,
        source: item.source.clone(),
        task_state: item.task_state,
        island: item.island.clone(),
        title: item.title.clone(),
        body: item.body_markdown.clone(),
        urgency: item.urgency.label().to_owned(),
        timeout: item.timeout,
        timestamp: item.timestamp,
        actions: item.actions.clone(),
        group: item.group.clone(),
        tags: item.tags.clone(),
        read,
        native: item.native,
        withheld: item.withheld,
        pinned: item.pinned,
        resolution: item.resolution.clone(),
    }
}

fn known_path(path: &str) -> bool {
    matches!(
        path,
        "/v1/push"
            | "/v1/ask"
            | "/v1/clear"
            | "/v1/exec"
            | "/v1/silence"
            | "/v1/history"
            | "/v1/status"
    ) || live_group(path).is_some()
        || path.starts_with("/v1/tasks/")
}

/// `/v1/live/{group}` 的组名（百分号解码后）。没有组名就不是这条路由。
fn live_group(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/v1/live/")?;
    let group = percent_decode(rest);
    (!group.trim().is_empty()).then_some(group)
}

/// `/v1/ask` 的等待上限（秒）。缺省 2 分钟；下限 1 秒，上限 10 分钟。
const ASK_WAIT_DEFAULT: f64 = 120.0;
const ASK_WAIT_RANGE: (f64, f64) = (1.0, 600.0);

/// 同时阻塞在 `/v1/ask` 上的连接数上限。每条等待占住一个 OS 线程，
/// 不设上限的话 64 条连接全被提问占死，普通推送就进不来了。
const MAX_ASKS: usize = 16;
static ASKS_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// 提问名额：拿到就占一个，函数返回（无论成败）时归还。
struct AskSlot;

impl AskSlot {
    fn acquire() -> Option<Self> {
        let in_flight = ASKS_IN_FLIGHT.fetch_add(1, Ordering::AcqRel) + 1;
        if in_flight > MAX_ASKS {
            ASKS_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Self)
    }
}

impl Drop for AskSlot {
    fn drop(&mut self) {
        ASKS_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

/// 读出 `waitTimeout`（秒）。缺席/null = 缺省；不是数字 = 400；越界夹到范围内。
fn ask_wait(body: &[u8]) -> Result<Duration, (u16, Value)> {
    let raw: Value = serde_json::from_slice(body)
        .map_err(|_| validator::error(400, "请求体不是合法 JSON", None))?;
    wait_from_field(raw.get("waitTimeout"))
}

/// `waitTimeout` 字段 → 等待时长。HTTP 体与 WS 帧共用。
fn wait_from_field(field: Option<&Value>) -> Result<Duration, (u16, Value)> {
    let Some(field) = field.filter(|v| !v.is_null()) else {
        return Ok(Duration::from_secs_f64(ASK_WAIT_DEFAULT));
    };
    let Some(seconds) = field.as_f64().filter(|s| s.is_finite()) else {
        return Err(validator::error(
            400,
            "waitTimeout 必须是数字（秒）",
            Some("waitTimeout"),
        ));
    };
    let (low, high) = ASK_WAIT_RANGE;
    Ok(Duration::from_secs_f64(seconds.clamp(low, high)))
}

/// 一次请求 → 一次 JSON 应答。错误形状统一 `{"error", "field"?}`。
pub fn route(
    bridge: &Arc<dyn ApiBridge>,
    method: &str,
    path: &str,
    query: &HashMap<String, String>,
    body: Option<&[u8]>,
) -> (u16, Value) {
    match (method, path) {
        ("POST", "/v1/push") => {
            let Some(body) = body else {
                return validator::error(400, "请求体不是合法 JSON", None);
            };
            match validator::validate(body) {
                Ok(item) => match bridge.deliver(item.clone()) {
                    Some(outcome) => {
                        let mut result = json!({"outcome":outcome.label(),"id":item.id});
                        if item.task_state.is_some() && outcome != PushOutcome::Dropped {
                            result["taskId"] = json!(item.id);
                        }
                        (200, result)
                    }
                    // 通知中心没应答：不能说成 withheld（那是静默闸门的
                    // 说法）。与 /v1/history 一样回 503。
                    None => validator::error(503, "通知中心不可用", None),
                },
                Err((status, e)) => (status, e),
            }
        }
        ("POST", "/v1/ask") => {
            let Some(body) = body else {
                return validator::error(400, "请求体不是合法 JSON", None);
            };
            let wait = match ask_wait(body) {
                Ok(wait) => wait,
                Err(error) => return error,
            };
            let item = match validator::validate(body) {
                Ok(item) => item,
                Err(error) => return error,
            };
            let Some(_slot) = AskSlot::acquire() else {
                return validator::error(429, "同时等待的提问太多", None);
            };
            match bridge.ask(item.clone(), wait) {
                // 结局都在 body 里（status 字段区分），HTTP 恒 200：
                // 提问本身成功了，「用户没理」不是协议错误。
                Some(outcome) => (200, outcome.to_json(item.id)),
                None => validator::error(503, "通知中心不可用", None),
            }
        }
        ("PATCH", p) if p.starts_with("/v1/tasks/") => {
            let Ok(id) = uuid::Uuid::parse_str(&p["/v1/tasks/".len()..]) else {
                return validator::error(400, "taskId 必须是 UUID", Some("taskId"));
            };
            let patch = match validator::validate_patch(body.unwrap_or_default()) {
                Ok(patch) => patch,
                Err(error) => return error,
            };
            match bridge.update_task(id, patch) {
                Some(updated) => (200, json!({"ok":true,"updated":updated,"taskId":id})),
                None => validator::error(503, "通知中心不可用", None),
            }
        }
        ("PATCH", p) if live_group(p).is_some() => {
            let Some(body) = body else {
                return validator::error(400, "请求体不是合法 JSON", None);
            };
            let patch = match validator::validate_patch(body) {
                Ok(patch) => patch,
                Err(error) => return error,
            };
            if patch.task_state.is_some() {
                return validator::error(400, "请按 taskId 更新任务", Some("taskState"));
            }
            let Some(group) = validator::norm_group(live_group(p).as_deref()) else {
                return validator::error(400, "group 参数缺失或为空", Some("group"));
            };
            match bridge.update_live(group.clone(), patch) {
                // 卡片已经离屏不是错误：进度上报的循环不该为此刷一屏错误。
                Some(updated) => (200, json!({"ok": true, "updated": updated, "group": group})),
                None => validator::error(503, "通知中心不可用", None),
            }
        }
        ("POST", "/v1/clear") => {
            // 无体/空体 = 清全部；有体必须解析——坏 JSON 是 400，
            // 绝不悄悄清全部。
            match body.filter(|b| !b.is_empty()) {
                None => {
                    bridge.send(Command::Clear(None));
                    (200, json!({"ok": true}))
                }
                Some(raw) => match serde_json::from_slice::<ClearDto>(raw) {
                    Ok(dto) => {
                        bridge.send(Command::Clear(validator::norm_group(dto.group.as_deref())));
                        (200, json!({"ok": true}))
                    }
                    Err(_) => validator::error(400, "请求体不是合法 JSON", None),
                },
            }
        }
        ("POST", "/v1/exec") => {
            let Some(body) = body else {
                return validator::error(400, "请求体不是合法 JSON", None);
            };
            match serde_json::from_slice::<ExecDto>(body) {
                Ok(dto) => (
                    200,
                    bridge.exec_script(&dto.script, dto.input, dto.timeout_ms),
                ),
                Err(_) => validator::error(400, "请求体不是合法 JSON", None),
            }
        }
        ("POST", "/v1/silence") => {
            // 无体/空体 = 一小时（菜单项同款默认）；有体必须解析。
            let (minutes, group) = match body.filter(|b| !b.is_empty()) {
                None => (None, None),
                Some(raw) => match serde_json::from_slice::<SilenceDto>(raw) {
                    Ok(dto) => (dto.minutes, dto.group),
                    Err(_) => return validator::error(400, "请求体不是合法 JSON", None),
                },
            };
            let applied = match apply_silence(bridge, minutes, group.as_deref()) {
                Ok(applied) => applied,
                Err(error) => return error,
            };
            let mut v = json!({"ok": true, "silenced": applied.silenced});
            if let Some(until) = applied.until {
                v["until"] = until.into();
            }
            if let Some(group) = applied.group {
                v["group"] = group.into();
            }
            (200, v)
        }
        ("DELETE", "/v1/silence") => {
            bridge.send(Command::Silence(None));
            (200, json!({"ok": true, "silenced": false}))
        }
        ("GET", "/v1/history") => {
            let requested = query
                .get("limit")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(20)
                .max(1)
                .min(MAX_HISTORY_LIMIT as i64) as usize;
            let Some((items, read_ids)) = bridge.history() else {
                return validator::error(503, "通知中心不可用", None);
            };
            let items: Vec<_> = items.into_iter().filter(|item| !item.sensitive).collect();
            let start = items.len().saturating_sub(requested);
            let read: std::collections::HashSet<uuid::Uuid> = read_ids.into_iter().collect();
            let dtos: Vec<Value> = items[start..]
                .iter()
                .map(|item| {
                    serde_json::to_value(history_item_dto(item, read.contains(&item.id)))
                        .unwrap_or(Value::Null)
                })
                .collect();
            let unread_count = items.iter().filter(|i| !read.contains(&i.id)).count();
            (200, json!({"items": dtos, "unreadCount": unread_count}))
        }
        ("GET", "/v1/status") => {
            let Some((items, read_ids)) = bridge.history() else {
                return validator::error(503, "通知中心不可用", None);
            };
            let read: std::collections::HashSet<uuid::Uuid> = read_ids.into_iter().collect();
            let unread_count = items.iter().filter(|i| !read.contains(&i.id)).count();
            let snapshot = bridge.status();
            let silenced = snapshot.as_ref().is_some_and(|status| status.silenced);
            let group_silence = snapshot
                .as_ref()
                .map(|status| {
                    status
                        .group_silence
                        .iter()
                        .map(|row| json!({"group": row.group, "until": row.until}))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            (
                200,
                json!({
                    "unreadCount": unread_count,
                    "historyCount": items.len(),
                    "silenced": silenced,
                    // v4 删了待显示队列，但字段保留恒 0（不破坏既有客户端）。
                    "pendingCount": 0,
                    "groupSilence": group_silence,
                    "listening": listening_snapshot(),
                }),
            )
        }
        (_, p) if known_path(p) => validator::error(405, "方法不允许", None),
        _ => validator::error(404, "未知路径", None),
    }
}

// ── WS 命令帧（Swift APIRouter.handleWSCommand 移植） ──────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)] // wire 形状即文档：字段齐全才能说清协议
struct WsCommand {
    task_id: Option<uuid::Uuid>,
    task_state: Option<crate::model::TaskState>,
    source: Option<String>,
    sensitive: Option<bool>,
    op: String,
    #[serde(rename = "ref")]
    ref_: Option<String>,
    title: Option<String>,
    body: Option<String>,
    urgency: Option<String>,
    timeout: Option<f64>,
    group: Option<String>,
    actions: Option<Vec<Value>>,
    blocks: Option<Vec<Value>>,
    island: Option<Value>,
    script: Option<String>,
    click_url: Option<String>,
    tags: Option<Vec<Value>>,
    native: Option<Value>,
    input: Option<Value>,
    timeout_ms: Option<i64>,
    minutes: Option<i64>,
    /// 故意不收窄成 f64：给错类型时要报「waitTimeout 必须是数字」，不是「帧不是合法 JSON」。
    wait_timeout: Option<Value>,
}

/// 结果帧：nil 字段省略（Swift JSONEncoder encodeIfPresent 同款），
/// 但 silence 的 result 对象里 until 显式 null（Swift .null 同款）。
fn ws_result(ref_id: Option<&str>, ok: bool) -> Value {
    let mut v = json!({"type": "result", "ok": ok});
    if let Some(r) = ref_id {
        v["ref"] = r.into();
    }
    v
}

fn ws_result_error(ref_id: Option<&str>, error: &str) -> Value {
    let mut v = ws_result(ref_id, false);
    v["error"] = error.into();
    v
}

/// 一帧命令 → 一帧结果。永不抛：错误都是 ok:false 结果帧，
/// 客户端可以按 ref 关联。
pub fn handle_ws_command(bridge: &Arc<dyn ApiBridge>, text: &str) -> Value {
    let cmd: WsCommand = match serde_json::from_str(text) {
        Ok(cmd) => cmd,
        Err(_) => return ws_result_error(None, "帧不是合法 JSON"),
    };
    let ref_id = cmd.ref_.clone();
    let ref_id = ref_id.as_deref();
    match cmd.op.as_str() {
        "push" => {
            // 帧 → 同一 push 管线的 JSON 体（HTTP 门同款 validate）。
            let body = json!({
                "title": cmd.title,
                "body": cmd.body,
                "source":cmd.source, "taskState":cmd.task_state, "sensitive":cmd.sensitive,
                "urgency": cmd.urgency,
                "timeout": cmd.timeout,
                "group": cmd.group,
                "actions": cmd.actions.unwrap_or_default(),
                "blocks": cmd.blocks,
                "island": cmd.island,
                "script": cmd.script,
                "clickUrl": cmd.click_url,
                "tags": cmd.tags.unwrap_or_default(),
                "native": cmd.native,
            });
            match validator::validate(body.to_string().as_bytes()) {
                Ok(item) => match bridge.deliver(item.clone()) {
                    Some(outcome) => {
                        let mut v = ws_result(ref_id, true);
                        v["outcome"] = outcome.label().into();
                        if item.task_state.is_some() && outcome != PushOutcome::Dropped {
                            v["taskId"] = json!(item.id);
                        }
                        v["id"] = item.id.to_string().into();
                        v
                    }
                    // 没应答 = 不知道送没送出去，不谎报 withheld。
                    None => ws_result_error(ref_id, "通知中心不可用"),
                },
                Err((_, e)) => ws_result_error(ref_id, e["error"].as_str().unwrap_or("非法推送")),
            }
        }
        "silence" => match apply_silence(bridge, cmd.minutes, cmd.group.as_deref()) {
            Ok(applied) => {
                let mut v = ws_result(ref_id, true);
                // until 显式 null（Swift result .object 里 .null 不省略）。
                let mut result = json!({"silenced": applied.silenced, "until": applied.until});
                if let Some(group) = applied.group {
                    result["group"] = group.into();
                }
                v["result"] = result;
                v
            }
            Err((_, error)) => {
                ws_result_error(ref_id, error["error"].as_str().unwrap_or("非法静默"))
            }
        },
        "clear" => {
            bridge.send(Command::Clear(validator::norm_group(cmd.group.as_deref())));
            ws_result(ref_id, true)
        }
        "exec" => {
            let Some(script) = cmd.script.as_deref() else {
                return ws_result_error(ref_id, "缺少 script");
            };
            let outcome = bridge.exec_script(script, cmd.input.clone(), cmd.timeout_ms);
            let mut v = ws_result(ref_id, outcome["ok"].as_bool().unwrap_or(false));
            if let Some(error) = outcome.get("error") {
                v["error"] = error.clone();
            }
            if let Some(result) = outcome.get("result") {
                v["result"] = result.clone();
            }
            v["logs"] = outcome.get("logs").cloned().unwrap_or_else(|| json!([]));
            v
        }
        "ask" => {
            // WS 不阻塞：结果帧先回「已上屏」，结局稍后走 `askResult` 帧。
            let body = json!({
                "title": cmd.title,
                "body": cmd.body,
                "source":cmd.source, "taskState":cmd.task_state, "sensitive":cmd.sensitive,
                "urgency": cmd.urgency,
                "timeout": cmd.timeout,
                "group": cmd.group,
                "actions": cmd.actions.unwrap_or_default(),
                "blocks": cmd.blocks,
                "island": cmd.island,
                "script": cmd.script,
                "clickUrl": cmd.click_url,
                "tags": cmd.tags.unwrap_or_default(),
                "native": cmd.native,
            });
            let wait = match wait_from_field(cmd.wait_timeout.as_ref()) {
                Ok(wait) => wait,
                Err((_, error)) => {
                    return ws_result_error(ref_id, error["error"].as_str().unwrap_or("非法提问"));
                }
            };
            match validator::validate(body.to_string().as_bytes()) {
                Ok(item) => {
                    let id = item.id.to_string();
                    let Some(pending) = bridge.broadcast_ask(item, wait) else {
                        return ws_result_error(ref_id, "通知中心不可用");
                    };
                    let mut v = ws_result(ref_id, true);
                    v["id"] = id.into();
                    v["pending"] = pending.into();
                    if !pending {
                        v["status"] = "dropped".into();
                    }
                    v
                }
                Err((_, e)) => ws_result_error(ref_id, e["error"].as_str().unwrap_or("非法提问")),
            }
        }
        "update" => {
            // 原地改在屏的卡。补丁体从帧里现取：缺席的字段不动，不存在的字段忽略。
            let patch_body = json!({
                "taskState":cmd.task_state,
                "title": cmd.title,
                "body": cmd.body,
                "island": cmd.island,
                "actions": cmd.actions,
            });
            match validator::validate_patch(patch_body.to_string().as_bytes()) {
                Ok(patch) => {
                    if let Some(id) = cmd.task_id {
                        let Some(updated) = bridge.update_task(id, patch) else {
                            return ws_result_error(ref_id, "通知中心不可用");
                        };
                        let mut result = ws_result(ref_id, true);
                        result["updated"] = updated.into();
                        return result;
                    }
                    let Some(group) = validator::norm_group(cmd.group.as_deref()) else {
                        return ws_result_error(ref_id, "缺少 group");
                    };
                    if patch.task_state.is_some() {
                        return ws_result_error(ref_id, "请按 taskId 更新任务");
                    }
                    bridge.send(Command::UpdateLive {
                        group,
                        patch: Box::new(patch),
                        reply: None,
                    });
                    ws_result(ref_id, true)
                }
                Err((_, e)) => ws_result_error(ref_id, e["error"].as_str().unwrap_or("非法补丁")),
            }
        }
        _ => ws_result_error(ref_id, "未知操作"),
    }
}

// ── WS 会话 ────────────────────────────────────────────────────────────

trait RawStream: Read + Write + Send + 'static {
    fn set_timeout(&self, d: Option<Duration>) -> std::io::Result<()>;
    /// 半关闭写端：应答先到，客户端不必等我们把请求体读完。
    fn shutdown_write(&self) -> std::io::Result<()>;
}

impl RawStream for TcpStream {
    fn set_timeout(&self, d: Option<Duration>) -> std::io::Result<()> {
        self.set_read_timeout(d)
    }

    fn shutdown_write(&self) -> std::io::Result<()> {
        self.shutdown(Shutdown::Write)
    }
}

impl RawStream for UnixStream {
    fn set_timeout(&self, d: Option<Duration>) -> std::io::Result<()> {
        self.set_read_timeout(d)
    }

    fn shutdown_write(&self) -> std::io::Result<()> {
        self.shutdown(Shutdown::Write)
    }
}

fn ws_session<S: RawStream>(mut stream: S, key: &str, bridge: Arc<dyn ApiBridge>, hub: Arc<Hub>) {
    // 手工 101 握手（Swift WSCodec.upgradeResponse），帧层交给 tungstenite：
    // accept key 是 RFC 6455 的 SHA1+base64，tungstenite 公开同款函数。
    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if stream.write_all(handshake.as_bytes()).is_err() {
        return;
    }
    let _ = stream.flush();

    // 轮询读：200ms 超时让广播帧与读帧在同一线程交错。
    // tungstenite 对 WouldBlock 是可恢复的（partial 帧状态保留）。
    let _ = stream.set_timeout(Some(Duration::from_millis(200)));
    let mut ws = tungstenite::protocol::WebSocket::from_raw_socket(
        stream,
        tungstenite::protocol::Role::Server,
        None,
    );

    // hello 帧（Swift hub.register 同款）。
    let unread = bridge.status().map(|s| s.unread_count).unwrap_or(0);
    if ws
        .send(tungstenite::protocol::Message::Text(
            json!({"type": "hello", "unreadCount": unread})
                .to_string()
                .into(),
        ))
        .is_err()
    {
        return;
    }

    let rx = hub.subscribe();
    loop {
        use tungstenite::protocol::Message;
        loop {
            match ws.read() {
                Ok(Message::Text(text)) => {
                    let result = handle_ws_command(&bridge, text.as_str());
                    if ws.send(Message::Text(result.to_string().into())).is_err() {
                        return;
                    }
                }
                Ok(Message::Close(_)) => return,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    break;
                }
                Err(_) => return,
            }
        }
        while let Some(event) = poll(&rx, Duration::from_millis(15)) {
            if ws.send(Message::Text(event.into())).is_err() {
                return;
            }
        }
        let _ = ws.flush();
    }
}

// ── 连接泵（Swift ConnectionHandler 移植） ─────────────────────────────

const READ_DEADLINE: Duration = Duration::from_secs(30);

/// 提前应答（413 / Host 403）之后排空请求体的总时限。到点就关连接：
/// 慢客户端或超大体量读不完，那种情况仍然会 RST——但不会把线程拖住。
const DRAIN_DEADLINE: Duration = Duration::from_secs(1);

/// 请求体里还没从 socket 读走的字节数：解析头部时顺带读进来的那部分
/// （`rest`）已经在内存里，不算。
fn unread_body(head: &HttpHead, already_read: &[u8]) -> u64 {
    (head.content_length as u64).saturating_sub(already_read.len() as u64)
}

/// 提前应答之后把请求体读完再关连接。接收缓冲里留着未读数据时 `close()`
/// 发的是 RST 而不是 FIN：客户端读不到已经写出去的应答，只看到
/// Connection reset。写端先半关闭，应答立刻可达；然后读到够数或到时限为止。
fn finish_early<S: RawStream>(mut stream: S, unread: u64) {
    let _ = stream.shutdown_write();
    let deadline = Instant::now() + DRAIN_DEADLINE;
    let mut left = unread;
    let mut sink = [0u8; 16 * 1024];
    while left > 0 {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let _ = stream.set_timeout(Some(deadline - now));
        let want = sink.len().min(left.min(usize::MAX as u64) as usize);
        match stream.read(&mut sink[..want]) {
            Ok(0) | Err(_) => break,
            Ok(n) => left = left.saturating_sub(n as u64),
        }
    }
}

/// 头部就超限时不知道还有多少体要排空：读一点丢一点，到时限为止。
/// 目的与 [`finish_early`] 一样——让客户端读得到已经写出去的 431，
/// 而不是只看到 Connection reset。
fn drain_until_deadline<S: RawStream>(mut stream: S) {
    let _ = stream.shutdown_write();
    let deadline = Instant::now() + DRAIN_DEADLINE;
    let mut sink = [0u8; 16 * 1024];
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let _ = stream.set_timeout(Some(deadline - now));
        match stream.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

/// 同时在线的连接数上限。每个连接一个 OS 线程，不设上限 = 一段本地脚本
/// 就能把进程的线程数撑爆。
const MAX_CONNECTIONS: usize = 64;

static CONNECTIONS: AtomicUsize = AtomicUsize::new(0);

/// 连接计数守卫：连接结束（含异常退出）时归还名额。
struct ConnectionGuard;

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        CONNECTIONS.fetch_sub(1, Ordering::SeqCst);
    }
}

fn handle_connection<S: RawStream>(
    mut stream: S,
    bridge: Arc<dyn ApiBridge>,
    hub: Arc<Hub>,
    token: Option<String>,
) {
    if CONNECTIONS.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
        CONNECTIONS.fetch_sub(1, Ordering::SeqCst);
        let body = r#"{"error":"连接数已达上限"}"#.as_bytes();
        let _ = stream.write_all(&response(503, reason_for(503), body));
        return;
    }
    let _guard = ConnectionGuard;

    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 65536];
    let head = loop {
        match parse_request_head(&buf) {
            HeadResult::NeedMore => {
                let _ = stream.set_timeout(Some(READ_DEADLINE));
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
            HeadResult::Malformed => return,
            HeadResult::TooLarge => {
                // 头部就超限：说清楚，而不是默默断连。
                let body = r#"{"error":"请求头过大"}"#.as_bytes();
                let _ = stream.write_all(&response(431, reason_for(431), body));
                drain_until_deadline(stream);
                return;
            }
            HeadResult::Head(head, rest) => break (head, rest),
        }
    };
    let (head, mut body_buf) = head;

    // 令牌闸：设了令牌就必须带对。放在 Host 闸之前——不对的令牌不該看到
    // 「你的 Host 不对」这种信息。
    if let Some(token) = &token
        && !bearer_ok(&head.headers, token)
    {
        let body = r#"{"error":"需要有效的 Bearer 令牌"}"#.as_bytes();
        let _ = stream.write_all(&response(401, "Unauthorized", body));
        finish_early(stream, unread_body(&head, &body_buf));
        return;
    }
    // DNS rebinding 防御：Host 头必须点名本机（路由之前的闸）。
    // 远程监听（带令牌）时这条不适用：远端来的请求 Host 就是它的域名。
    let remote = token.is_some();
    if !remote && !is_local_host(head.headers.get("host").map(String::as_str)) {
        let body = r#"{"error":"非本机 Host 请求被拒绝"}"#.as_bytes();
        let _ = stream.write_all(&response(403, reason_for(403), body));
        finish_early(stream, unread_body(&head, &body_buf));
        return;
    }
    // 跨站防御（CSRF）：带 Origin 的请求必须来自本机。浏览器发起的跨站
    // POST 一定带 Origin；不带的是命令行客户端，放行。没有这道闸时，
    // 任意网页都能往桌面推通知、清历史、跑脚本——Host 头挡不住它，
    // 浏览器发的 Host 就是 127.0.0.1。
    if !remote && !origin_gate(&head.headers) {
        let body = r#"{"error":"非本机 Origin，请求被拒绝"}"#.as_bytes();
        let _ = stream.write_all(&response(403, reason_for(403), body));
        finish_early(stream, unread_body(&head, &body_buf));
        return;
    }
    if head.content_length > MAX_BODY_LENGTH {
        let body = r#"{"error":"请求体过大"}"#.as_bytes();
        let _ = stream.write_all(&response(413, reason_for(413), body));
        finish_early(stream, unread_body(&head, &body_buf));
        return;
    }

    let is_upgrade = head
        .headers
        .get("upgrade")
        .map(|v| v.to_lowercase().contains("websocket"))
        .unwrap_or(false);
    if is_upgrade {
        // Origin 闸在上面已经跑过（对所有方法生效），这里不再重复。
        // RFC 6455 §4.2.1：只讲 13。
        if let Some(version) = head.headers.get("sec-websocket-version")
            && version != "13"
        {
            let body = r#"{"error":"Sec-WebSocket-Version 不受支持"}"#.as_bytes();
            let _ = stream.write_all(&response(400, reason_for(400), body));
            return;
        }
        if head.path == "/v1/events" {
            match head.headers.get("sec-websocket-key") {
                Some(key) if valid_ws_key(key) => {
                    ws_session(stream, key, bridge, hub);
                    return;
                }
                _ => {
                    let body = r#"{"error":"Sec-WebSocket-Key 缺失或不是合法 base64"}"#.as_bytes();
                    let _ = stream.write_all(&response(400, reason_for(400), body));
                    return;
                }
            }
        }
        // 升级被拒：升级请求没有体，按无体常规路由（Swift 同款）。
    } else {
        while body_buf.len() < head.content_length {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => body_buf.extend_from_slice(&chunk[..n]),
            }
        }
    }

    let body = if head.content_length == 0 || is_upgrade {
        None
    } else {
        Some(&body_buf[..head.content_length])
    };
    let (status, value) = route(&bridge, &head.method, &head.path, &head.query, body);
    let _ = stream.write_all(&response(
        status,
        reason_for(status),
        value.to_string().as_bytes(),
    ));
}

// ── 监听器（Swift APIListenerService 移植） ────────────────────────────

pub struct Flags {
    pub http: AtomicBool,
    pub socket: AtomicBool,
    pub http_error: Mutex<Option<String>>,
    pub socket_error: Mutex<Option<String>>,
    pub socket_notice: Mutex<Option<String>>,
}

static FLAGS: std::sync::OnceLock<Arc<Flags>> = std::sync::OnceLock::new();
static SOCKET_OWNED: AtomicBool = AtomicBool::new(false);
static SOCKET_PATH: Mutex<Option<String>> = Mutex::new(None);
/// 实际绑上的 TCP 端口。配置里写 0 时由系统分配——不记下来谁也查不到。
static HTTP_PORT: Mutex<Option<u16>> = Mutex::new(None);

pub fn flags() -> Arc<Flags> {
    FLAGS
        .get_or_init(|| {
            Arc::new(Flags {
                http: AtomicBool::new(false),
                socket: AtomicBool::new(false),
                http_error: Mutex::new(None),
                socket_error: Mutex::new(None),
                socket_notice: Mutex::new(None),
            })
        })
        .clone()
}

/// 默认 socket 路径是客户端契约的一部分（README 协议表），保持
/// `MacDesktopNotify/api.sock`——与 Swift/Tauri 版同路径。
pub fn default_socket_path() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{home}/Library/Application Support/MacDesktopNotify/api.sock")
}

/// `sockaddr_un.sun_path` 103 可用字节；超长改向短路径（Swift 同款）。
pub fn resolve_socket_path(preferred: &str) -> (String, Option<String>) {
    if preferred.len() <= 103 {
        return (preferred.to_owned(), None);
    }
    let short = short_socket_path(preferred);
    (
        short.clone(),
        Some(format!(
            "socket 路径 {} 字节超过 103，已改向 {short}",
            preferred.len()
        )),
    )
}

/// `/tmp/mdn-<uid>-<hash 后 12 位>.sock`（FNV-1a 64，纯函数映射）。
pub fn short_socket_path(preferred: &str) -> String {
    unsafe extern "C" {
        fn getuid() -> u32;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in preferred.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let uid = unsafe { getuid() };
    format!("/tmp/mdn-{uid}-{:x}.sock", hash & 0xffff_ffff_ffff)
}

/// 存活探测：stale 文件拒不拒绝连接一眼可辨（Swift socketIsLive）。
fn socket_is_live(path: &str) -> bool {
    UnixStream::connect(path).is_ok()
}

/// 该路径上是否已有活着的监听者：另一个实例，或 Swift/Tauri 版。
/// 文件不存在、或只是崩溃留下的 stale 文件，都算没人。
pub fn socket_path_is_taken(path: &str) -> bool {
    std::path::Path::new(path).exists() && socket_is_live(path)
}

/// 共享 socket（客户端契约路径）是否已被占用。启动前探测用：被占了就别开了。
pub fn shared_socket_is_taken() -> bool {
    socket_path_is_taken(&resolve_socket_path(&default_socket_path()).0)
}

/// 实际绑上的 Unix socket 路径（没绑上就是 `None`）。
pub fn bound_socket_path() -> Option<String> {
    SOCKET_PATH.lock().unwrap().clone()
}

/// 实际绑上的 TCP 端口（没绑上就是 `None`）。
pub fn bound_http_port() -> Option<u16> {
    *HTTP_PORT.lock().unwrap()
}

/// 监听器现状的快照，给 `/v1/status` 与设置页用。既有字段（`http` /
/// `unixSocket`）不动，其余是新增：绑不上的原因、实际路径与端口都摆出来，
/// 免得「没监听」和「监听在别处」看起来一样。
pub fn listening_snapshot() -> Value {
    let f = flags();
    json!({
        "http": f.http.load(Ordering::SeqCst),
        "unixSocket": f.socket.load(Ordering::SeqCst),
        "httpPort": bound_http_port(),
        "socketPath": bound_socket_path(),
        "httpError": f.http_error.lock().unwrap().clone(),
        "socketError": f.socket_error.lock().unwrap().clone(),
        "socketNotice": f.socket_notice.lock().unwrap().clone(),
    })
}

/// 监听器没按配置就位的原因（没有就空）。启动时据此推诊断通知：
/// 端口被占、socket 被让给别人、路径改道——都是「客户端会打错门」的事，
/// 必须出声。
pub fn listener_problems() -> Vec<String> {
    let f = flags();
    [
        f.http_error.lock().unwrap().clone(),
        f.socket_error.lock().unwrap().clone(),
        f.socket_notice.lock().unwrap().clone(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// 绑定 TCP 监听。返回**实际**端口（传入 0 = 让系统分配）——测试需要它。
pub fn start_tcp(bridge: Arc<dyn ApiBridge>, hub: Arc<Hub>, port: u16) -> Option<u16> {
    start_tcp_on(bridge, hub, "127.0.0.1", port, None)
}

fn listener_token<'a>(bind: &str, token: Option<&'a str>) -> Result<Option<&'a str>, String> {
    let token = token.map(str::trim).filter(|s| !s.is_empty());
    if token.is_none() && !is_loopback_bind(bind) {
        return Err(format!(
            "拒绝监听 {bind}：远程访问必须设置 Bearer 令牌（httpToken）"
        ));
    }
    Ok(token)
}

/// 绑到指定地址。`token` 有值时每个请求都要带 `Authorization: Bearer <令牌>`。
///
/// 绑到**非回环**地址却没给令牌 = 把接口开到网络上还没锁：直接拒绝启动。
/// 这是刻意的：没有鉴权的远程通知接口等于把桌面上的内容送给整个局域网。
pub fn start_tcp_on(
    bridge: Arc<dyn ApiBridge>,
    hub: Arc<Hub>,
    bind: &str,
    port: u16,
    token: Option<&str>,
) -> Option<u16> {
    let bind = bind.trim();
    let bind = if bind.is_empty() { "127.0.0.1" } else { bind };
    let token = match listener_token(bind, token) {
        Ok(token) => token.map(str::to_owned),
        Err(error) => {
            *flags().http_error.lock().unwrap() = Some(error);
            *HTTP_PORT.lock().unwrap() = None;
            return None;
        }
    };
    let listener = match TcpListener::bind((bind, port)) {
        Ok(l) => l,
        Err(e) => {
            *flags().http_error.lock().unwrap() = Some(format!("{bind}:{port} 无法监听：{e}"));
            *HTTP_PORT.lock().unwrap() = None;
            return None;
        }
    };
    let bound = listener.local_addr().ok().map(|a| a.port());
    *HTTP_PORT.lock().unwrap() = bound;
    flags().http.store(true, Ordering::SeqCst);
    *flags().http_error.lock().unwrap() = None;
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let bridge = bridge.clone();
            let hub = hub.clone();
            let token = token.clone();
            std::thread::spawn(move || handle_connection(stream, bridge, hub, token));
        }
    });
    bound
}

/// 绑定 Unix socket 监听。返回**实际**路径——测试需要它。
pub fn start_unix(bridge: Arc<dyn ApiBridge>, hub: Arc<Hub>, preferred: &str) -> Option<String> {
    let (path, notice) = resolve_socket_path(preferred);
    *flags().socket_notice.lock().unwrap() = notice;
    // 每次尝试都从「没绑上」开始：失败后快照里不许留着上一次成功的路径。
    *SOCKET_PATH.lock().unwrap() = None;
    if std::path::Path::new(&path).exists() {
        // 文件在 ≠ 死了：先探测，活着就是另一个实例的——绝不拔线。
        if socket_is_live(&path) {
            *flags().socket_error.lock().unwrap() = Some("另一个实例正在使用该 socket".into());
            return None;
        }
        if let Err(e) = std::fs::remove_file(&path) {
            *flags().socket_error.lock().unwrap() = Some(format!("旧 socket 文件无法移除：{e}"));
            return None;
        }
    }
    if let Some(dir) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            *flags().socket_error.lock().unwrap() = Some(format!("Unix socket 无法监听：{e}"));
            return None;
        }
    };
    // 收紧刚建好的文件（0600）。
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    SOCKET_OWNED.store(true, Ordering::SeqCst);
    *SOCKET_PATH.lock().unwrap() = Some(path.clone());
    flags().socket.store(true, Ordering::SeqCst);
    *flags().socket_error.lock().unwrap() = None;
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let bridge = bridge.clone();
            let hub = hub.clone();
            // socket 是 0600 的本机文件，不走令牌。
            std::thread::spawn(move || handle_connection(stream, bridge, hub, None));
        }
    });
    Some(path)
}

/// 启动两路监听（配置开关各管各的；失败进 flags 供 /v1/status 与设置页）。
pub fn start(bridge: Arc<dyn ApiBridge>, hub: Arc<Hub>, config: &crate::config::Config) {
    if config.http_enabled {
        let _ = start_tcp_on(
            bridge.clone(),
            hub.clone(),
            &config.http_bind,
            config.http_port,
            config.http_token.as_deref(),
        );
    }
    if config.socket_enabled {
        start_unix(bridge, hub, &default_socket_path());
    }
}

/// 进程退出时只回收「本进程绑定」的 socket 文件。
pub fn cleanup_socket() {
    if SOCKET_OWNED.swap(false, Ordering::SeqCst)
        && let Some(path) = SOCKET_PATH.lock().unwrap().take()
    {
        let _ = std::fs::remove_file(path);
    }
}

// ── 单元测试：路由与帧的纯函数 ─────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::center::StatusSnapshot;
    use crate::model::Urgency;
    use std::collections::HashSet;

    /// 内存假桥：历史 + 已读集 + 事件序列，供断言。
    #[derive(Default)]
    struct FakeBridge {
        items: Mutex<Vec<CardPayload>>,
        read: Mutex<HashSet<uuid::Uuid>>,
        events: Mutex<Vec<String>>,
        group_silence: Mutex<Vec<crate::center::GroupSilence>>,
    }

    impl FakeBridge {
        fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }
    }

    impl ApiBridge for FakeBridge {
        fn deliver(&self, item: CardPayload) -> Option<PushOutcome> {
            self.items.lock().unwrap().push(item);
            Some(PushOutcome::Displayed)
        }

        fn send(&self, command: Command) {
            let label = match command {
                Command::Clear(None) => "clear-all".into(),
                Command::Clear(Some(key)) => format!("clear-group:{key}"),
                Command::Silence(None) => "resume".into(),
                Command::Silence(Some(m)) => format!("silence:{m}"),
                Command::SilenceGroup {
                    group,
                    minutes: None,
                } => {
                    format!("silence-group-resume:{group}")
                }
                Command::SilenceGroup {
                    group,
                    minutes: Some(minutes),
                } => format!("silence-group:{group}:{minutes}"),
                _ => "other".into(),
            };
            self.events.lock().unwrap().push(label);
        }

        fn status(&self) -> Option<StatusSnapshot> {
            // 两个 guard 同时活在同一个表达式里会把自己锁死——先落到局部变量。
            let count = self.items.lock().unwrap().len();
            Some(StatusSnapshot {
                unread_count: count,
                history_count: count,
                silenced: false,
                silenced_until: None,
                group_silence: self.group_silence.lock().unwrap().clone(),
            })
        }

        fn history(&self) -> Option<(Vec<CardPayload>, Vec<uuid::Uuid>)> {
            let items = self.items.lock().unwrap().clone();
            let read = self.read.lock().unwrap().iter().copied().collect();
            Some((items, read))
        }
    }

    fn bridge() -> Arc<FakeBridge> {
        Arc::new(FakeBridge::default())
    }

    fn as_dyn(b: &Arc<FakeBridge>) -> Arc<dyn ApiBridge> {
        b.clone()
    }

    fn item(title: &str) -> CardPayload {
        CardPayload {
            body_markdown: "body".into(),
            ..CardPayload::minimal(title)
        }
    }

    #[::core::prelude::v1::test]
    fn codec_parses_and_rejects() {
        let raw = b"POST /v1/push?a=1&b=%E4%BA%2C&c=%E5%90%8D HTTP/1.1\r\nHost: 127.0.0.1:4770\r\nContent-Length: 2\r\n\r\n{}";
        match parse_request_head(raw) {
            HeadResult::Head(head, rest) => {
                assert_eq!(head.method, "POST");
                assert_eq!(head.path, "/v1/push");
                assert_eq!(head.query.get("a").unwrap(), "1");
                // 非法 UTF-8 序列回退原文（Swift removingPercentEncoding 同款）。
                assert_eq!(head.query.get("b").unwrap(), "%E4%BA%2C");
                assert_eq!(head.query.get("c").unwrap(), "\u{540d}");
                assert_eq!(head.content_length, 2);
                assert_eq!(rest, br#"{}"#);
            }
            _ => panic!("expected head"),
        }
        assert!(matches!(
            parse_request_head(b"GET / HTTP/1.1"),
            HeadResult::NeedMore
        ));
        assert!(matches!(
            parse_request_head(b"garbage\r\n\r\n"),
            HeadResult::Malformed
        ));
        // 头部超限是 TooLarge（有自己的状态码），不是畸形。
        let huge = format!(
            "GET / HTTP/1.1\r\nX-Big: {}\r\n\r\n",
            "x".repeat(MAX_HEAD_LENGTH)
        );
        assert!(matches!(
            parse_request_head(huge.as_bytes()),
            HeadResult::TooLarge
        ));
        // 负 Content-Length 是畸形，不是 0。
        assert!(matches!(
            parse_request_head(b"POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n"),
            HeadResult::Malformed
        ));
    }

    #[::core::prelude::v1::test]
    fn host_and_origin_gates() {
        assert!(is_local_host(None));
        assert!(is_local_host(Some("127.0.0.1:4770")));
        assert!(is_local_host(Some("localhost")));
        assert!(is_local_host(Some("[::1]:4770")));
        assert!(!is_local_host(Some("evil.example.com")));
        assert!(is_allowed_origin("http://127.0.0.1"));
        assert!(is_allowed_origin("file://"));
        assert!(!is_allowed_origin("http://evil.example.com"));
    }

    /// Origin 闸：本机来源放行，外站来源与 `null` 拒绝。
    #[::core::prelude::v1::test]
    fn origin_gate_only_lets_local_origins_through() {
        // 带端口的本机来源算数：浏览器发的 Origin 就是带端口的。
        assert!(is_allowed_origin("http://127.0.0.1:5173"));
        assert!(is_allowed_origin("http://localhost:3000"));
        assert!(is_allowed_origin("https://localhost"));
        assert!(is_allowed_origin("http://[::1]:4770"));
        // 外站与伪 Origins 一律拒绝。
        assert!(!is_allowed_origin("https://evil.example.com"));
        assert!(!is_allowed_origin("http://localhost.evil.example.com"));
        assert!(!is_allowed_origin("null"));
        assert!(!is_allowed_origin(""));

        // 不带 Origin = 命令行客户端，放行。
        assert!(origin_gate(&HashMap::new()));
        let mut headers = HashMap::new();
        headers.insert("origin".to_string(), "http://127.0.0.1:5173".to_string());
        assert!(origin_gate(&headers));
        headers.insert("origin".to_string(), "https://evil.example.com".to_string());
        assert!(!origin_gate(&headers));
    }

    #[::core::prelude::v1::test]
    fn silence_resolve_clamps_like_swift() {
        assert_eq!(resolve_silence(None), SilenceRequest::Silence(60));
        assert_eq!(resolve_silence(Some(0)), SilenceRequest::Resume);
        assert_eq!(resolve_silence(Some(-5)), SilenceRequest::Resume);
        assert_eq!(resolve_silence(Some(30)), SilenceRequest::Silence(30));
        assert_eq!(resolve_silence(Some(10_000)), SilenceRequest::Silence(1440));
    }

    #[::core::prelude::v1::test]
    fn push_route_delivers_and_shapes_error() {
        let b = bridge();
        let d = as_dyn(&b);
        let (status, v) = route(
            &d,
            "POST",
            "/v1/push",
            &HashMap::new(),
            Some(r#"{"title":"t"}"#.as_bytes()),
        );
        assert_eq!(status, 200);
        assert_eq!(v["outcome"], "displayed");
        assert_eq!(v["id"].as_str().unwrap().len(), 36);

        // 缺 title：400 + field 提示。
        let (status, v) = route(
            &d,
            "POST",
            "/v1/push",
            &HashMap::new(),
            Some(r#"{"body":"x"}"#.as_bytes()),
        );
        assert_eq!(status, 400);
        assert_eq!(v["field"], "title");
        // 无体 / 坏 JSON。
        let (status, _) = route(&d, "POST", "/v1/push", &HashMap::new(), None);
        assert_eq!(status, 400);
        assert_eq!(b.items.lock().unwrap().len(), 1, "被拒的推送不进历史");
    }

    #[::core::prelude::v1::test]
    fn clear_semantics_two_doors_agree() {
        let b = bridge();
        let d = as_dyn(&b);
        let _ = route(&d, "POST", "/v1/clear", &HashMap::new(), None);
        let _ = route(&d, "POST", "/v1/clear", &HashMap::new(), Some(b""));
        let _ = route(
            &d,
            "POST",
            "/v1/clear",
            &HashMap::new(),
            Some(r#"{"group":"ci"}"#.as_bytes()),
        );
        let _ = route(
            &d,
            "POST",
            "/v1/clear",
            &HashMap::new(),
            Some(r#"{"group":" "} "#.as_bytes()),
        );
        let (status, _) = route(&d, "POST", "/v1/clear", &HashMap::new(), Some(b"not json"));
        assert_eq!(status, 400);
        assert_eq!(
            b.events(),
            vec!["clear-all", "clear-all", "clear-group:ci", "clear-all"]
        );
    }

    #[::core::prelude::v1::test]
    fn silence_two_doors_agree() {
        let b = bridge();
        let d = as_dyn(&b);
        let (status, v) = route(&d, "POST", "/v1/silence", &HashMap::new(), None);
        assert_eq!(status, 200);
        assert_eq!(v["silenced"], true);
        assert!(v["until"].is_number());
        let (status, v) = route(
            &d,
            "POST",
            "/v1/silence",
            &HashMap::new(),
            Some(r#"{"minutes":0}"#.as_bytes()),
        );
        assert_eq!(status, 200);
        assert_eq!(v["silenced"], false);
        assert!(v.get("until").is_none(), "until 缺席省略（HTTP 门）");
        let _ = route(&d, "DELETE", "/v1/silence", &HashMap::new(), None);
        assert_eq!(b.events(), vec!["silence:60", "resume", "resume"]);
    }

    #[::core::prelude::v1::test]
    fn group_silence_is_a_separate_lease() {
        let b = bridge();
        let d = as_dyn(&b);
        let (status, v) = route(
            &d,
            "POST",
            "/v1/silence",
            &HashMap::new(),
            Some(br#"{"group":"ci","minutes":30}"#),
        );
        assert_eq!(status, 200);
        assert_eq!(v["ok"], true);
        assert_eq!(v["silenced"], true);
        assert_eq!(v["group"], "ci");
        assert!(v["until"].as_f64().is_some());
        assert_eq!(b.events(), vec!["silence-group:ci:30"]);

        let (status, v) = route(
            &d,
            "POST",
            "/v1/silence",
            &HashMap::new(),
            Some(br#"{"group":"  ","minutes":30}"#),
        );
        assert_eq!(status, 400);
        assert_eq!(v["field"], "group");
        assert_eq!(b.events(), vec!["silence-group:ci:30"]);

        let (status, v) = route(
            &d,
            "POST",
            "/v1/silence",
            &HashMap::new(),
            Some(br#"{"group":"ci","minutes":0}"#),
        );
        assert_eq!(status, 200);
        assert_eq!(v["silenced"], false);
        assert_eq!(v["group"], "ci");
        assert!(v.get("until").is_none());
        assert_eq!(
            b.events(),
            vec!["silence-group:ci:30", "silence-group-resume:ci"]
        );

        let (status, _) = route(
            &d,
            "POST",
            "/v1/silence",
            &HashMap::new(),
            Some(br#"{"group":"ci","minutes":10000}"#),
        );
        assert_eq!(status, 200);
        assert_eq!(b.events().last().unwrap(), "silence-group:ci:1440");

        let v = handle_ws_command(&d, r#"{"op":"silence","group":"mail"}"#);
        assert_eq!(v["ok"], true);
        assert_eq!(v["result"]["group"], "mail");
        assert_eq!(v["result"]["silenced"], true);
        assert_eq!(b.events().last().unwrap(), "silence-group:mail:60");

        let v = handle_ws_command(&d, r#"{"op":"silence","group":""}"#);
        assert_eq!(v["ok"], false);
        assert_eq!(b.events().last().unwrap(), "silence-group:mail:60");
    }

    #[::core::prelude::v1::test]
    fn status_reports_group_silence() {
        let b = bridge();
        b.group_silence
            .lock()
            .unwrap()
            .push(crate::center::GroupSilence {
                group: "ci".into(),
                until: 10.0,
            });
        let d = as_dyn(&b);
        let (status, v) = route(&d, "GET", "/v1/status", &HashMap::new(), None);
        assert_eq!(status, 200);
        assert_eq!(v["groupSilence"][0]["group"], "ci");
        assert_eq!(v["groupSilence"][0]["until"], 10.0);
    }

    #[::core::prelude::v1::test]
    fn history_suffix_limit_and_wire_shape() {
        let b = bridge();
        let mut first_id = None;
        for i in 0..25 {
            let item = item(&format!("t{i}"));
            if i == 0 {
                first_id = Some(item.id);
            }
            b.items.lock().unwrap().push(item);
        }
        b.read.lock().unwrap().insert(first_id.unwrap());
        let d = as_dyn(&b);
        let mut q = HashMap::new();
        q.insert("limit".to_string(), "5".to_string());
        let (status, v) = route(&d, "GET", "/v1/history", &q, None);
        assert_eq!(status, 200);
        assert_eq!(v["items"].as_array().unwrap().len(), 5, "suffix：最新 5 条");
        assert_eq!(v["items"][0]["title"], "t20");
        assert_eq!(v["unreadCount"], 24);
        // wire 形状：body（非 bodyMarkdown）、timeout 缺席省略。
        let first = &v["items"][0];
        assert!(first.get("timeout").is_none());
        assert_eq!(first["body"], "body");
        assert_eq!(first["urgency"], "normal");
    }

    #[::core::prelude::v1::test]
    fn history_dto_carries_urgency_and_native() {
        let mut card = item("t");
        card.urgency = Urgency::Critical;
        card.native = Some(true);
        let dto = history_item_dto(&card, true);
        let v = serde_json::to_value(dto).unwrap();
        assert_eq!(v["urgency"], "critical");
        assert_eq!(v["native"], true);
        assert_eq!(v["read"], true);
        assert_eq!(v["withheld"], false);
        card.withheld = true;
        let v = serde_json::to_value(history_item_dto(&card, false)).unwrap();
        assert_eq!(v["withheld"], true);
    }

    #[::core::prelude::v1::test]
    fn history_limit_is_capped() {
        let b = bridge();
        for i in 0..80 {
            b.items.lock().unwrap().push(item(&format!("t{i}")));
        }
        let d = as_dyn(&b);
        let mut q = HashMap::new();
        q.insert("limit".to_string(), "1000".to_string());
        let (status, v) = route(&d, "GET", "/v1/history", &q, None);
        assert_eq!(status, 200);
        assert_eq!(
            v["items"].as_array().unwrap().len(),
            MAX_HISTORY_LIMIT,
            "limit 钳到上限，不会一次回一堆"
        );
        // 缺省与下限。
        let (_, v) = route(&d, "GET", "/v1/history", &HashMap::new(), None);
        assert_eq!(v["items"].as_array().unwrap().len(), 20);
        let mut q = HashMap::new();
        q.insert("limit".to_string(), "0".to_string());
        let (_, v) = route(&d, "GET", "/v1/history", &q, None);
        assert_eq!(v["items"].as_array().unwrap().len(), 1);
    }

    #[::core::prelude::v1::test]
    fn status_shape_has_pending_zero() {
        let b = bridge();
        b.items.lock().unwrap().push(item("t"));
        let d = as_dyn(&b);
        let (status, v) = route(&d, "GET", "/v1/status", &HashMap::new(), None);
        assert_eq!(status, 200);
        assert_eq!(v["pendingCount"], 0);
        assert_eq!(v["groupSilence"], json!([]));
        assert_eq!(v["historyCount"], 1);
        assert_eq!(v["unreadCount"], 1);
        assert!(v["listening"].is_object());
    }

    #[::core::prelude::v1::test]
    fn method_and_path_gates() {
        let b = bridge();
        let d = as_dyn(&b);
        let (status, v) = route(&d, "GET", "/v1/push", &HashMap::new(), None);
        assert_eq!(status, 405);
        assert_eq!(v["error"], "方法不允许");
        let (status, v) = route(&d, "GET", "/v1/nope", &HashMap::new(), None);
        assert_eq!(status, 404);
        assert_eq!(v["error"], "未知路径");
    }

    #[::core::prelude::v1::test]
    fn unavailable_center_is_503() {
        /// 什么都不答的桥：actor 没起来时的样子。
        struct DeadBridge;
        impl ApiBridge for DeadBridge {
            fn deliver(&self, _item: CardPayload) -> Option<PushOutcome> {
                None
            }
            fn send(&self, _command: Command) {}
            fn status(&self) -> Option<StatusSnapshot> {
                None
            }
            fn history(&self) -> Option<(Vec<CardPayload>, Vec<uuid::Uuid>)> {
                None
            }
        }
        let d: Arc<dyn ApiBridge> = Arc::new(DeadBridge);
        let (status, v) = route(&d, "GET", "/v1/status", &HashMap::new(), None);
        assert_eq!(status, 503);
        assert_eq!(v["error"], "通知中心不可用");
        let (status, _) = route(&d, "GET", "/v1/history", &HashMap::new(), None);
        assert_eq!(status, 503);
        // 推送没应答时不能说成 withheld（那是静默闸门的说法）。
        let (status, v) = route(
            &d,
            "POST",
            "/v1/push",
            &HashMap::new(),
            Some(r#"{"title":"t"}"#.as_bytes()),
        );
        assert_eq!(status, 503);
        assert_eq!(v["error"], "通知中心不可用");
        assert!(v.get("outcome").is_none(), "没应答就没有 outcome");
        // WS 帧同理：结果帧说失败，不编一个 outcome。
        let v = handle_ws_command(&d, r#"{"op":"push","ref":"r1","title":"t"}"#);
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"], "通知中心不可用");
        assert!(v.get("outcome").is_none());
    }

    #[::core::prelude::v1::test]
    fn ws_frames_two_doors_one_pipeline() {
        let b = bridge();
        let d = as_dyn(&b);
        // 垃圾帧。
        let v = handle_ws_command(&d, "not json");
        assert_eq!(v["error"], "帧不是合法 JSON");
        assert!(v.get("ref").is_none());
        // push 帧。
        let v = handle_ws_command(&d, r#"{"op":"push","ref":"r1","title":"t"}"#);
        assert_eq!(v["ok"], true);
        assert_eq!(v["ref"], "r1");
        assert_eq!(v["outcome"], "displayed");
        // 缺 title 的语义拒绝（不是帧解码失败）。
        let v = handle_ws_command(&d, r#"{"op":"push","ref":"r2"}"#);
        assert_eq!(v["ok"], false);
        assert_eq!(v["ref"], "r2");
        // silence：until 显式 null。
        let v = handle_ws_command(&d, r#"{"op":"silence","minutes":0}"#);
        assert_eq!(v["result"]["silenced"], false);
        assert!(v["result"]["until"].is_null());
        // clear + 未知操作。
        let v = handle_ws_command(&d, r#"{"op":"clear","group":"ci"}"#);
        assert_eq!(v["ok"], true);
        let v = handle_ws_command(&d, r#"{"op":"nope"}"#);
        assert_eq!(v["error"], "未知操作");
        assert_eq!(b.events(), vec!["resume", "clear-group:ci"]);
    }

    #[::core::prelude::v1::test]
    fn exec_runs_the_script_and_returns_its_value() {
        let dir = std::env::temp_dir().join(format!("gpui-nc-exec-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("sum.js"),
            "console.log(input.a); return input.a + input.b;",
        )
        .unwrap();
        let scripts = std::sync::Arc::new(crate::script::ScriptEngine::new(dir));
        let (bridge, _requests) = crate::center::Bridge::channel(scripts);
        let d: Arc<dyn ApiBridge> = Arc::new(bridge);
        let (status, v) = route(
            &d,
            "POST",
            "/v1/exec",
            &HashMap::new(),
            Some(r#"{"script":"sum","input":{"a":1,"b":2},"timeoutMs":50}"#.as_bytes()),
        );
        assert_eq!(status, 200);
        assert_eq!(v["ok"], true);
        assert_eq!(v["result"], 3);
        assert_eq!(v["logs"], json!(["1"]));
        // 坏 JSON / 无体是 400。脚本失败仍是 200。
        let (status, _) = route(&d, "POST", "/v1/exec", &HashMap::new(), Some(b"not json"));
        assert_eq!(status, 400);
        let (status, _) = route(&d, "POST", "/v1/exec", &HashMap::new(), None);
        assert_eq!(status, 400);
        let (status, missing) = route(
            &d,
            "POST",
            "/v1/exec",
            &HashMap::new(),
            Some(br#"{"script":"missing"}"#),
        );
        assert_eq!(status, 200);
        assert_eq!(missing["ok"], false);
        assert!(missing["error"].as_str().unwrap().contains("missing"));

        let v = handle_ws_command(
            &d,
            r#"{"op":"exec","ref":"e1","script":"sum","input":{"a":4,"b":5}}"#,
        );
        assert_eq!(v["type"], "result");
        assert_eq!(v["ref"], "e1");
        assert_eq!(v["ok"], true);
        assert_eq!(v["result"], 9);
        assert!(v["logs"].is_array());
        let v = handle_ws_command(&d, r#"{"op":"exec","ref":"e2"}"#);
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"], "缺少 script");
    }

    #[::core::prelude::v1::test]
    fn socket_path_redirect_and_key_validation() {
        let (short, notice) = resolve_socket_path("/tmp/x.sock");
        assert_eq!(short, "/tmp/x.sock");
        assert!(notice.is_none());
        let long = format!("/tmp/{}", "a".repeat(200));
        let (short, notice) = resolve_socket_path(&long);
        assert!(short.starts_with("/tmp/mdn-"));
        assert!(notice.is_some());
        assert!(valid_ws_key("dGhlIHNhbXBsZSBub25jZQ=="));
        assert!(!valid_ws_key(""));
        assert!(!valid_ws_key("not base64!!"));
    }

    #[::core::prelude::v1::test]
    fn socket_path_is_taken_only_by_a_live_listener() {
        // `sun_path` 只有 103 字节：macOS 的 temp_dir 加上 UUID 就超了，用 /tmp 短名。
        let path = format!("/tmp/nc-taken-{}.sock", uuid::Uuid::new_v4().simple());

        // 没有文件：没人。
        assert!(!socket_path_is_taken(&path));

        // 崩溃留下的 stale socket 文件：std 的 UnixListener 析构不 unlink，
        // 文件还在但没人听——连接被拒，仍然算没人（启动时会清掉它）。
        drop(UnixListener::bind(&path).unwrap());
        assert!(
            std::path::Path::new(&path).exists(),
            "stale socket 文件应当还在"
        );
        assert!(!socket_path_is_taken(&path), "stale 文件不算被占");

        // 真的有人在听：算被占——第二个实例据此退出。
        std::fs::remove_file(&path).unwrap();
        let _listener = UnixListener::bind(&path).unwrap();
        assert!(socket_path_is_taken(&path));

        std::fs::remove_file(&path).ok();
    }

    #[::core::prelude::v1::test]
    fn listening_snapshot_always_carries_reasons_and_actual_paths() {
        // 全局 flags 被并行的监听测试共享，所以只断言形状：键必须在，类型必须对。
        let v = listening_snapshot();
        for key in [
            "http",
            "unixSocket",
            "httpPort",
            "socketPath",
            "httpError",
            "socketError",
            "socketNotice",
        ] {
            assert!(v.get(key).is_some(), "listening 缺 {key}");
        }
        assert!(v["http"].is_boolean());
        assert!(v["unixSocket"].is_boolean());
        for key in [
            "httpPort",
            "socketPath",
            "httpError",
            "socketError",
            "socketNotice",
        ] {
            assert!(
                v[key].is_null() || v[key].is_number() || v[key].is_string(),
                "{key} 的类型不对：{}",
                v[key]
            );
        }
    }
}

// ── 集成测试：真实 socket ───────────────────────────────────────────────
//
// 单元测试全部走 `route()` / `handle_ws_command()` 这两个纯函数，**没有
// 一个跑过真实 socket**。这一组补的就是线路层：HTTP 头部解析与分帧、
// Connection: close 的响应边界、socket 文件的生命周期、WS 握手与帧层、
// Host/Origin 闸在真实请求上的行为。

#[cfg(test)]
mod wire_tests {
    use super::*;
    use crate::center::StatusSnapshot;
    use crate::hub::Hub;
    use std::collections::HashSet;
    use std::io::{Read, Write};

    #[derive(Default)]
    struct WireBridge {
        items: Mutex<Vec<CardPayload>>,
        read: Mutex<HashSet<uuid::Uuid>>,
        events: Mutex<Vec<String>>,
    }

    impl ApiBridge for WireBridge {
        fn deliver(&self, item: CardPayload) -> Option<PushOutcome> {
            self.items.lock().unwrap().push(item);
            Some(PushOutcome::Displayed)
        }

        fn send(&self, command: Command) {
            let label = match command {
                Command::Clear(None) => "clear-all".into(),
                Command::Clear(Some(key)) => format!("clear-group:{key}"),
                Command::Silence(None) => "resume".into(),
                Command::Silence(Some(m)) => format!("silence:{m}"),
                Command::SilenceGroup {
                    group,
                    minutes: None,
                } => {
                    format!("silence-group-resume:{group}")
                }
                Command::SilenceGroup {
                    group,
                    minutes: Some(minutes),
                } => format!("silence-group:{group}:{minutes}"),
                _ => "other".into(),
            };
            self.events.lock().unwrap().push(label);
        }

        fn status(&self) -> Option<StatusSnapshot> {
            Some(StatusSnapshot {
                unread_count: 0,
                history_count: self.items.lock().unwrap().len(),
                silenced: false,
                silenced_until: None,
                group_silence: Vec::new(),
            })
        }

        fn history(&self) -> Option<(Vec<CardPayload>, Vec<uuid::Uuid>)> {
            let items = self.items.lock().unwrap().clone();
            let read = self.read.lock().unwrap().iter().copied().collect();
            Some((items, read))
        }
    }

    fn tcp_server() -> (u16, Arc<WireBridge>) {
        let bridge = Arc::new(WireBridge::default());
        let port = start_tcp(
            bridge.clone() as Arc<dyn ApiBridge>,
            Arc::new(Hub::new()),
            0,
        )
        .expect("TCP 监听应成功");
        (port, bridge)
    }

    /// 起一条真实 Unix socket 监听（临时目录下的唯一路径）。
    fn unix_server() -> (String, Arc<WireBridge>) {
        let bridge = Arc::new(WireBridge::default());
        let path = std::env::temp_dir()
            .join(format!("nc-wire-{}", uuid::Uuid::new_v4()))
            .join("api.sock");
        let bound = start_unix(
            bridge.clone() as Arc<dyn ApiBridge>,
            Arc::new(Hub::new()),
            path.to_str().unwrap(),
        )
        .expect("Unix socket 监听应成功");
        (bound, bridge)
    }

    /// 发一段原始请求，读完整响应，返回 (状态码, 头, 体)。
    fn exchange<S: Read + Write>(mut stream: S, request: &str) -> (u16, String, String) {
        stream.write_all(request.as_bytes()).expect("写请求");
        stream.flush().expect("flush");
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).expect("读响应");
        let text = String::from_utf8_lossy(&buf).to_string();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_str(), ""));
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);
        (status, head.to_string(), body.to_string())
    }

    fn http(port: u16, request: &str) -> (u16, String, String) {
        let stream = TcpStream::connect(("127.0.0.1", port)).expect("连接 TCP");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        exchange(stream, request)
    }

    fn unix(path: &str, request: &str) -> (u16, String, String) {
        let stream = UnixStream::connect(path).expect("连接 Unix socket");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        exchange(stream, request)
    }

    /// 构造一条带体的 POST 请求——**长度必须由代码算**，手写常量早晚会
    /// 和体对不上（对不上时服务器会等一个永远不来的字节，测试就挂在读超时上）。
    fn post_request(path: &str, body: &str) -> String {
        format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        )
    }

    fn get_request(path: &str) -> String {
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
    }

    fn push_request(body: &str) -> String {
        post_request("/v1/push", body)
    }

    /// 带 Origin 的 POST——跨站请求防御的现场。长度必须由代码算。
    fn post_request_with_origin(path: &str, body: &str, origin: &str) -> String {
        format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: {origin}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
            body.len(),
        )
    }

    #[::core::prelude::v1::test]
    fn http_push_lands_in_history_and_status() {
        let (port, bridge) = tcp_server();
        let (status, head, body) = http(
            port,
            &push_request(r#"{"title":"构建完成","body":"12 个目标通过"}"#),
        );
        assert_eq!(status, 200);
        assert!(
            head.contains("Connection: close"),
            "响应必须声明关闭：{head}"
        );
        assert!(head.contains("Content-Length:"), "响应必须有长度：{head}");
        let json: Value = serde_json::from_str(&body).expect("响应体是 JSON");
        assert_eq!(json["outcome"], "displayed");
        assert_eq!(json["id"].as_str().unwrap().len(), 36);

        // 同一份状态从另一扇门读出来。
        let (status, _, body) = http(port, &get_request("/v1/history"));
        assert_eq!(status, 200);
        let json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["items"].as_array().unwrap().len(), 1);
        assert_eq!(json["items"][0]["title"], "构建完成");
        assert_eq!(json["items"][0]["body"], "12 个目标通过");

        let (status, _, body) = http(port, &get_request("/v1/status"));
        assert_eq!(status, 200);
        let json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["historyCount"], 1);
        assert!(json["listening"].is_object());
        assert_eq!(bridge.items.lock().unwrap().len(), 1);
    }

    #[::core::prelude::v1::test]
    fn http_invalid_push_is_400_and_changes_nothing() {
        let (port, bridge) = tcp_server();
        let (status, _, body) = http(port, &push_request(r#"{"body":"没有标题"}"#));
        assert_eq!(status, 400);
        let json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["field"], "title");
        assert!(
            bridge.items.lock().unwrap().is_empty(),
            "被拒的推送不进历史"
        );

        // 坏 JSON 同样是 400，不是 500。
        let (status, _, _) = http(port, &push_request("not json"));
        assert_eq!(status, 400);
        assert!(bridge.items.lock().unwrap().is_empty());
    }

    #[::core::prelude::v1::test]
    fn http_method_and_path_gates_over_the_wire() {
        let (port, _) = tcp_server();
        let (status, _, body) = http(port, "GET /v1/push HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert_eq!(status, 405);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["error"],
            "方法不允许"
        );
        let (status, _, _) = http(port, &get_request("/v1/nope"));
        assert_eq!(status, 404);
    }

    #[::core::prelude::v1::test]
    fn http_rejects_non_local_host_header() {
        let (port, bridge) = tcp_server();
        let (status, _, _) = http(
            port,
            "GET /v1/status HTTP/1.1\r\nHost: evil.example.com\r\n\r\n",
        );
        assert_eq!(status, 403, "DNS rebinding 防御必须在真实请求上生效");
        assert!(bridge.items.lock().unwrap().is_empty());
        // 缺席 Host 头 = 非浏览器客户端，放行。
        let (status, _, _) = http(port, "GET /v1/status HTTP/1.1\r\n\r\n");
        assert_eq!(status, 200);
    }

    /// 跨站请求防御：网页发起的简单 POST（Content-Type: text/plain，免预检）
    /// 带着外站 Origin 打本地接口，必须被拒。没有这道闸时，任何网页都能往
    /// 用户桌面推通知、清历史、跑脚本。
    #[::core::prelude::v1::test]
    fn http_rejects_cross_origin_requests_on_every_door() {
        let (port, bridge) = tcp_server();
        for (path, body) in [
            ("/v1/push", r#"{"title":"csrf"}"#),
            ("/v1/clear", "{}"),
            ("/v1/exec", "{}"),
        ] {
            let (status, _, response) = http(
                port,
                &post_request_with_origin(path, body, "https://evil.example.com"),
            );
            assert_eq!(status, 403, "外站 Origin 必须被拒：{response}");
            assert!(response.contains("Origin"), "403 要说清原因：{response}");
        }
        assert!(
            bridge.items.lock().unwrap().is_empty(),
            "被拒的跨站请求不进历史"
        );
        assert!(bridge.events.lock().unwrap().is_empty(), "跨站请求不发命令");

        // 本机来源照常放行（带端口也是本机）。
        let (status, _, _) = http(
            port,
            &post_request_with_origin("/v1/push", r#"{"title":"local"}"#, "http://127.0.0.1:5173"),
        );
        assert_eq!(status, 200);
        assert_eq!(bridge.items.lock().unwrap().len(), 1);

        // 不带 Origin 的命令行客户端放行。
        let (status, _, _) = http(port, &push_request(r#"{"title":"cli"}"#));
        assert_eq!(status, 200);
    }

    #[::core::prelude::v1::test]
    fn http_oversized_body_is_413_not_malformed() {
        let (port, _) = tcp_server();
        let big = "x".repeat(MAX_BODY_LENGTH + 1);
        let (status, _, body) = http(port, &push_request(&big));
        assert_eq!(status, 413);
        assert!(body.contains("过大"), "413 要说清原因：{body}");
    }

    /// 超限体量大到服务端一次读不完：它读完头部就应答 413 并关连接，接收缓冲里
    /// 必然还留着未读数据——`close()` 这时发 RST 而不是 FIN，客户端读不到已经
    /// 写出去的应答，只看到 Connection reset。这条不靠 sleep 赌时序，所以是
    /// 稳定复现；原来的 413 测试只是碰巧没踩到这条路径。
    #[::core::prelude::v1::test]
    fn http_oversized_body_gets_a_clean_413_while_still_uploading() {
        let (port, _) = tcp_server();
        // 512 KiB：远超 32 KiB 上限，又在服务端的排空时限内（见 DRAIN_DEADLINE）。
        let big = "x".repeat(512 * 1024);
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("连接 TCP");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));

        let head = format!(
            "POST /v1/push HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            big.len()
        );
        stream.write_all(head.as_bytes()).expect("写头部");
        stream.write_all(big.as_bytes()).expect("写体");
        stream.flush().expect("flush");

        let mut buf = Vec::new();
        stream
            .read_to_end(&mut buf)
            .expect("413 必须是可读的完整应答，不能是 Connection reset");
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.starts_with("HTTP/1.1 413"), "应答不完整：{text}");
        assert!(text.contains("过大"), "413 要说清原因：{text}");
    }

    /// Host 闸也是提前应答：带大体的非本机请求同样要拿到完整的 403，
    /// 而不是 Connection reset。
    #[::core::prelude::v1::test]
    fn http_non_local_host_with_a_large_body_gets_a_clean_403() {
        let (port, _) = tcp_server();
        let big = "x".repeat(512 * 1024);
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("连接 TCP");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));

        let head = format!(
            "POST /v1/push HTTP/1.1\r\nHost: evil.example.com\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            big.len()
        );
        stream.write_all(head.as_bytes()).expect("写头部");
        stream.write_all(big.as_bytes()).expect("写体");
        stream.flush().expect("flush");

        let mut buf = Vec::new();
        stream
            .read_to_end(&mut buf)
            .expect("403 必须是可读的完整应答，不能是 Connection reset");
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.starts_with("HTTP/1.1 403"), "应答不完整：{text}");
    }

    /// 头部超限要有话说：431 + 原因，而不是默默断连（客户端只能看到
    /// Connection reset，不知道哪里错了）。
    #[::core::prelude::v1::test]
    fn http_oversized_header_is_431_not_a_silent_reset() {
        let (port, _) = tcp_server();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("连接 TCP");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let big = "x".repeat(MAX_HEAD_LENGTH + 1024);
        let request = format!("GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Big: {big}\r\n\r\n");
        stream.write_all(request.as_bytes()).expect("写头部");
        stream.flush().expect("flush");
        let mut buf = Vec::new();
        stream
            .read_to_end(&mut buf)
            .expect("431 必须是可读的完整应答，不能是 Connection reset");
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.starts_with("HTTP/1.1 431"), "应答不完整：{text}");
        assert!(text.contains("过大"), "431 要说清原因：{text}");
    }

    #[::core::prelude::v1::test]
    fn http_silence_and_clear_round_trip() {
        let (port, bridge) = tcp_server();
        let (status, _, body) = http(port, &post_request("/v1/silence", r#"{"minutes":30}"#));
        assert_eq!(status, 200);
        let json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["silenced"], true);
        assert!(json["until"].is_number());
        assert_eq!(bridge.events.lock().unwrap().as_slice(), &["silence:30"]);

        let (status, _, body) = http(
            port,
            "DELETE /v1/silence HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["silenced"],
            false
        );
        assert_eq!(
            bridge.events.lock().unwrap().as_slice(),
            &["silence:30", "resume"]
        );

        let (status, _, _) = http(port, &post_request("/v1/clear", r#"{"group":"ci"}"#));
        assert_eq!(status, 200);
        assert_eq!(
            bridge.events.lock().unwrap().as_slice(),
            &["silence:30", "resume", "clear-group:ci"]
        );
    }

    #[::core::prelude::v1::test]
    fn unix_socket_serves_the_same_routes() {
        let (path, bridge) = unix_server();
        let (status, _, body) = unix(&path, &push_request(r#"{"title":"来自 unix"}"#));
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["outcome"],
            "displayed"
        );
        let (status, _, body) = unix(&path, &get_request("/v1/history"));
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["items"][0]["title"],
            "来自 unix"
        );
        assert_eq!(bridge.items.lock().unwrap().len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[::core::prelude::v1::test]
    fn unix_socket_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let (path, _) = unix_server();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "socket 文件必须是 0600");
        let _ = std::fs::remove_file(&path);
    }

    #[::core::prelude::v1::test]
    fn websocket_handshake_push_and_result_frame() {
        let (port, bridge) = tcp_server();
        let url = format!("ws://127.0.0.1:{port}/v1/events");
        let (mut ws, response) = tungstenite::connect(&url).expect("WS 握手应成功");
        assert_eq!(response.status().as_u16(), 101);
        if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_ref() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
        }

        // 握手的问候帧。
        let hello = ws.read().expect("读 hello 帧");
        let hello: Value = serde_json::from_str(hello.to_text().unwrap()).unwrap();
        assert_eq!(hello["type"], "hello");
        assert!(hello["unreadCount"].is_number());

        // 一条命令一帧结果。
        ws.send(tungstenite::Message::Text(
            r#"{"op":"push","ref":"r1","title":"来自 ws"}"#.into(),
        ))
        .expect("发命令帧");
        let reply = ws.read().expect("读结果帧");
        let reply: Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
        assert_eq!(reply["type"], "result");
        assert_eq!(reply["ref"], "r1");
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["outcome"], "displayed");
        assert_eq!(bridge.items.lock().unwrap().len(), 1);

        // 未知操作 = 错误结果帧，不是断连。
        ws.send(tungstenite::Message::Text(r#"{"op":"nope"}"#.into()))
            .unwrap();
        let reply = ws.read().expect("读错误帧");
        let reply: Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["error"], "未知操作");
    }

    #[::core::prelude::v1::test]
    fn websocket_rejects_bad_version_and_missing_key() {
        let (port, _) = tcp_server();
        // RFC 6455 §4.2.1：只讲 13。
        let (status, _, _) = http(
            port,
            "GET /v1/events HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 8\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        );
        assert_eq!(status, 400);
        // 缺 key → 400，不是 101。
        let (status, _, _) = http(
            port,
            "GET /v1/events HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n\r\n",
        );
        assert_eq!(status, 400);
    }

    #[::core::prelude::v1::test]
    fn websocket_rejects_foreign_origin() {
        let (port, _) = tcp_server();
        let (status, _, _) = http(
            port,
            "GET /v1/events HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nOrigin: http://evil.example.com\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        );
        assert_eq!(status, 403);
    }

    /// 只会回答提问的假桥：记下等待时长，按剧本给结局。
    struct AskBridge {
        outcome: Mutex<Option<AskOutcome>>,
        waits: Mutex<Vec<Duration>>,
    }

    /// 什么都不实现的桥：默认方法全回 None，用来验「没应答就说没应答」。
    struct NoAskBridge;

    impl ApiBridge for NoAskBridge {
        fn deliver(&self, _item: CardPayload) -> Option<PushOutcome> {
            None
        }
        fn send(&self, _command: Command) {}
        fn status(&self) -> Option<StatusSnapshot> {
            None
        }
        fn history(&self) -> Option<(Vec<CardPayload>, Vec<uuid::Uuid>)> {
            None
        }
    }

    impl ApiBridge for AskBridge {
        fn deliver(&self, _item: CardPayload) -> Option<PushOutcome> {
            Some(PushOutcome::Displayed)
        }
        fn send(&self, _command: Command) {}
        fn status(&self) -> Option<StatusSnapshot> {
            None
        }
        fn history(&self) -> Option<(Vec<CardPayload>, Vec<uuid::Uuid>)> {
            None
        }
        fn ask(&self, _item: CardPayload, wait: Duration) -> Option<AskOutcome> {
            self.waits.lock().unwrap().push(wait);
            self.outcome.lock().unwrap().clone()
        }
    }

    fn decided_outcome() -> AskOutcome {
        AskOutcome::Decided(ActionResolution::recorded(
            crate::model::Decision {
                action: 0,
                comment: Some("可以".into()),
                option: Some(crate::model::ActionOption {
                    label: "生产".into(),
                    value: "prod".into(),
                }),
                decided_at: 1_700_000_000.0,
            },
            "批准".into(),
            crate::model::DeliveryState::Done,
        ))
    }

    fn ask_bridge(outcome: Option<AskOutcome>) -> Arc<dyn ApiBridge> {
        Arc::new(AskBridge {
            outcome: Mutex::new(outcome),
            waits: Mutex::new(Vec::new()),
        })
    }

    #[::core::prelude::v1::test]
    fn ask_route_returns_the_outcome_in_the_body() {
        let bridge = ask_bridge(Some(decided_outcome()));
        let (status, v) = route(
            &bridge,
            "POST",
            "/v1/ask",
            &HashMap::new(),
            Some(r#"{"title":"部署?","actions":[{"label":"批准","reply":true}]}"#.as_bytes()),
        );
        assert_eq!(status, 200);
        assert_eq!(v["status"], "decided");
        assert_eq!(v["label"], "批准");
        assert_eq!(v["comment"], "可以");
        assert_eq!(v["option"], json!({"label": "生产", "value": "prod"}));
        assert_eq!(v["decidedAt"], 1_700_000_000.0);
        assert_eq!(v["delivery"], json!({"state": "done"}));
        assert!(v["id"].is_string());
    }

    /// 失败、离屏、拦下、超时都走 200 + `status`：提问本身成功了，
    /// 「用户没理」不是协议错误。
    #[::core::prelude::v1::test]
    fn ask_route_reports_every_ending_with_status_200() {
        let endings = [
            (
                AskOutcome::Failed(ActionResolution::recorded(
                    crate::model::Decision {
                        action: 0,
                        comment: None,
                        option: None,
                        decided_at: 1.0,
                    },
                    "批准".into(),
                    crate::model::DeliveryState::Failed {
                        reason: "HTTP 500".into(),
                    },
                )),
                "failed",
            ),
            (
                AskOutcome::Dismissed(crate::model::DismissReason::Closed),
                "dismissed",
            ),
            (AskOutcome::Withheld, "withheld"),
            (AskOutcome::TimedOut, "timeout"),
        ];
        for (outcome, status_name) in endings {
            let bridge = ask_bridge(Some(outcome));
            let (status, v) = route(
                &bridge,
                "POST",
                "/v1/ask",
                &HashMap::new(),
                Some(r#"{"title":"部署?"}"#.as_bytes()),
            );
            assert_eq!(status, 200, "{status_name} 也回 200");
            assert_eq!(v["status"], status_name);
        }
    }

    #[::core::prelude::v1::test]
    fn ask_route_clamps_the_wait_and_rejects_a_non_numeric_one() {
        let bridge = Arc::new(AskBridge {
            outcome: Mutex::new(Some(AskOutcome::TimedOut)),
            waits: Mutex::new(Vec::new()),
        });
        let api: Arc<dyn ApiBridge> = bridge.clone();
        let waits = |body: &str| {
            let (status, _) = route(
                &api,
                "POST",
                "/v1/ask",
                &HashMap::new(),
                Some(body.as_bytes()),
            );
            assert_eq!(status, 200);
            bridge
                .waits
                .lock()
                .unwrap()
                .last()
                .copied()
                .expect("记下了等待时长")
        };
        assert_eq!(waits(r#"{"title":"t"}"#), Duration::from_secs_f64(120.0));
        assert_eq!(
            waits(r#"{"title":"t","waitTimeout":5}"#),
            Duration::from_secs(5)
        );
        assert_eq!(
            waits(r#"{"title":"t","waitTimeout":99999}"#),
            Duration::from_secs(600),
            "上限夹到 10 分钟"
        );
        assert_eq!(
            waits(r#"{"title":"t","waitTimeout":0}"#),
            Duration::from_secs(1),
            "下限夹到 1 秒"
        );
        assert_eq!(
            waits(r#"{"title":"t","waitTimeout":null}"#),
            Duration::from_secs_f64(120.0),
            "null 当没给"
        );

        let (status, v) = route(
            &api,
            "POST",
            "/v1/ask",
            &HashMap::new(),
            Some(r#"{"title":"t","waitTimeout":"soon"}"#.as_bytes()),
        );
        assert_eq!(status, 400);
        assert_eq!(v["field"], "waitTimeout");
    }

    #[::core::prelude::v1::test]
    fn ask_route_answers_503_without_a_waiter_mechanism() {
        // 默认实现的桥（没有等待者机制）不能谎报结局。
        let d: Arc<dyn ApiBridge> = Arc::new(NoAskBridge);
        let (status, v) = route(
            &d,
            "POST",
            "/v1/ask",
            &HashMap::new(),
            Some(r#"{"title":"t"}"#.as_bytes()),
        );
        assert_eq!(status, 503);
        assert_eq!(v["error"], "通知中心不可用");
        // 已知路径错方法仍是 405。
        let (status, _) = route(&d, "GET", "/v1/ask", &HashMap::new(), None);
        assert_eq!(status, 405);
    }

    #[::core::prelude::v1::test]
    fn ws_ask_obeys_ingress_before_reporting_pending() {
        let scripts = Arc::new(crate::script::ScriptEngine::new(std::env::temp_dir()));
        let (bridge, _requests) = Bridge::channel(scripts);
        bridge.set_ingress(&serde_json::from_value(json!({
            "hook":null, "rules":[{"name":"quiet","match":{"group":"ci"},"action":{"action":"drop"}}]
        })).unwrap());
        let api: Arc<dyn ApiBridge> = Arc::new(bridge);
        let result = handle_ws_command(&api, r#"{"op":"ask","title":"test","group":"ci"}"#);
        assert_eq!(result["pending"], false);
        assert_eq!(result["status"], "dropped");
        let result = handle_ws_command(&api, r#"{"op":"ask","title":"test","group":"other"}"#);
        assert_eq!(result["pending"], true);
    }

    #[::core::prelude::v1::test]
    fn ws_ask_replies_pending_and_leaves_the_ending_to_the_wire() {
        let bridge = ask_bridge(Some(decided_outcome()));
        let v = handle_ws_command(
            &bridge,
            r#"{"op":"ask","ref":"a1","title":"部署?","actions":[{"label":"批准","reply":true}],"waitTimeout":30}"#,
        );
        assert_eq!(v["ok"], true);
        assert_eq!(v["ref"], "a1");
        assert_eq!(v["pending"], true);
        assert!(v["id"].is_string());

        let v = handle_ws_command(&bridge, r#"{"op":"ask","title":"t","waitTimeout":"soon"}"#);
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"], "waitTimeout 必须是数字（秒）");
    }

    /// 只会原地更新的假桥：记下组名，按剧本说改没改到。
    struct UpdateBridge {
        updated: Mutex<Option<bool>>,
        groups: Mutex<Vec<String>>,
        patches: Mutex<Vec<LivePatch>>,
    }

    impl ApiBridge for UpdateBridge {
        fn deliver(&self, _item: CardPayload) -> Option<PushOutcome> {
            Some(PushOutcome::Displayed)
        }
        fn send(&self, command: Command) {
            // WS 的 update 走命令通道（不等应答），也记下来。
            if let Command::UpdateLive { group, patch, .. } = command {
                self.groups.lock().unwrap().push(group);
                self.patches.lock().unwrap().push(*patch);
            }
        }
        fn status(&self) -> Option<StatusSnapshot> {
            None
        }
        fn history(&self) -> Option<(Vec<CardPayload>, Vec<uuid::Uuid>)> {
            None
        }
        fn update_live(&self, group: String, patch: LivePatch) -> Option<bool> {
            self.groups.lock().unwrap().push(group);
            self.patches.lock().unwrap().push(patch);
            *self.updated.lock().unwrap()
        }
    }

    fn update_bridge(updated: Option<bool>) -> Arc<UpdateBridge> {
        Arc::new(UpdateBridge {
            updated: Mutex::new(updated),
            groups: Mutex::new(Vec::new()),
            patches: Mutex::new(Vec::new()),
        })
    }

    #[::core::prelude::v1::test]
    fn live_patch_route_reports_whether_it_reached_a_card() {
        let bridge = update_bridge(Some(true));
        let api: Arc<dyn ApiBridge> = bridge.clone();
        let (status, v) = route(
            &api,
            "PATCH",
            "/v1/live/ci",
            &HashMap::new(),
            Some(r#"{"island":{"progress":0.4}}"#.as_bytes()),
        );
        assert_eq!(status, 200);
        assert_eq!(v["ok"], true);
        assert_eq!(v["updated"], true);
        assert_eq!(v["group"], "ci");
        assert_eq!(bridge.groups.lock().unwrap()[0], "ci");
        assert_eq!(
            bridge.patches.lock().unwrap()[0]
                .island
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .progress,
            Some(0.4)
        );

        // 卡片已经离屏：200 + updated:false，进度循环不必为此刷一屏错误。
        let api: Arc<dyn ApiBridge> = update_bridge(Some(false));
        let (status, v) = route(
            &api,
            "PATCH",
            "/v1/live/ci",
            &HashMap::new(),
            Some(r#"{"island":{"progress":0.9}}"#.as_bytes()),
        );
        assert_eq!(status, 200);
        assert_eq!(v["updated"], false);
    }

    #[::core::prelude::v1::test]
    fn live_patch_route_decodes_the_group_and_rejects_bad_requests() {
        let bridge = update_bridge(Some(true));
        let api: Arc<dyn ApiBridge> = bridge.clone();
        let (status, _) = route(
            &api,
            "PATCH",
            "/v1/live/%E7%94%9F%E4%BA%A7",
            &HashMap::new(),
            Some(r#"{"body":"好了"}"#.as_bytes()),
        );
        assert_eq!(status, 200);
        assert_eq!(bridge.groups.lock().unwrap()[0], "生产", "组名要解码");

        // 没有组名的路径不是这条路由；方法不对是 405；补丁为空是 400。
        let (status, _) = route(
            &api,
            "PATCH",
            "/v1/live/",
            &HashMap::new(),
            Some(r#"{"body":"x"}"#.as_bytes()),
        );
        assert_eq!(status, 404);
        let (status, _) = route(
            &api,
            "POST",
            "/v1/live/ci",
            &HashMap::new(),
            Some(r#"{"body":"x"}"#.as_bytes()),
        );
        assert_eq!(status, 405);
        let (status, v) = route(
            &api,
            "PATCH",
            "/v1/live/ci",
            &HashMap::new(),
            Some(r#"{"urgency":"critical"}"#.as_bytes()),
        );
        assert_eq!(status, 400);
        assert!(v["error"].as_str().unwrap().contains("没有可更新的字段"));
        let (status, _) = route(&api, "PATCH", "/v1/live/ci", &HashMap::new(), None);
        assert_eq!(status, 400);

        // 没有等待者机制之外的桥（默认实现）不能谎报「改到了」。
        let d: Arc<dyn ApiBridge> = Arc::new(NoAskBridge);
        let (status, v) = route(
            &d,
            "PATCH",
            "/v1/live/ci",
            &HashMap::new(),
            Some(r#"{"body":"x"}"#.as_bytes()),
        );
        assert_eq!(status, 503);
        assert_eq!(v["error"], "通知中心不可用");
    }

    #[::core::prelude::v1::test]
    fn ws_update_takes_a_group_and_a_patch() {
        let bridge = update_bridge(Some(true));
        let api: Arc<dyn ApiBridge> = bridge.clone();
        let v = handle_ws_command(
            &api,
            r#"{"op":"update","ref":"u1","group":"ci","island":{"text":"60%","progress":0.6}}"#,
        );
        assert_eq!(v["ok"], true);
        assert_eq!(v["ref"], "u1");
        let patches = bridge.patches.lock().unwrap();
        assert_eq!(patches.len(), 1, "WS 走的是命令通道");
        assert_eq!(
            patches[0].island.as_ref().unwrap().as_ref().unwrap().text,
            Some("60%".to_owned())
        );
        drop(patches);

        let v = handle_ws_command(&api, r#"{"op":"update","island":{"progress":0.6}}"#);
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"], "缺少 group");
        let v = handle_ws_command(&api, r#"{"op":"update","group":"ci","urgency":"critical"}"#);
        assert_eq!(v["ok"], false);
        assert!(v["error"].as_str().unwrap().contains("没有可更新的字段"));
    }

    #[::core::prelude::v1::test]
    fn bearer_tokens_are_compared_byte_wise() {
        let mut headers = HashMap::new();
        headers.insert("authorization".to_string(), "Bearer secret".to_string());
        assert!(bearer_ok(&headers, "secret"));
        assert!(!bearer_ok(&headers, "Secret"), "大小写要一致");
        assert!(!bearer_ok(&headers, "secrets"), "长度不同直接拒");
        assert!(!bearer_ok(&headers, ""), "空令牌不匹配");

        headers.insert("authorization".to_string(), "bearer secret".to_string());
        assert!(!bearer_ok(&headers, "secret"), "scheme 必须是 Bearer");

        headers.insert("authorization".to_string(), "Basic secret".to_string());
        assert!(!bearer_ok(&headers, "secret"));

        assert!(!bearer_ok(&HashMap::new(), "secret"), "没带头就是没带令牌");
    }

    #[::core::prelude::v1::test]
    fn only_loopback_binds_count_as_local() {
        for bind in ["127.0.0.1", "localhost", "::1", "127.9.9.9", ""] {
            assert!(is_loopback_bind(bind), "{bind} 是回环");
        }
        for bind in ["127.invalid", "0.0.0.0", "10.0.0.5", "192.168.1.2", "[::]"] {
            assert!(!is_loopback_bind(bind), "{bind} 不是回环");
        }
    }

    /// 绑到非回环地址却没给令牌 = 把接口开到网络上还没锁：拒绝启动。
    #[::core::prelude::v1::test]
    fn a_remote_bind_without_a_token_is_refused() {
        let bridge: Arc<dyn ApiBridge> = Arc::new(NoAskBridge);
        let hub = Arc::new(Hub::new());
        assert!(
            start_tcp_on(bridge.clone(), hub.clone(), "0.0.0.0", 0, None).is_none(),
            "没令牌就不许远程监听"
        );
        // 并行测试也会监听端口，共享的 http_error 会被其他实例覆盖。
        for empty in [None, Some(""), Some("  ")] {
            assert!(
                listener_token("0.0.0.0", empty)
                    .unwrap_err()
                    .contains("Bearer")
            );
        }
        // 给了令牌就能听。
        let port = start_tcp_on(bridge, hub, "127.0.0.1", 0, Some("secret"));
        assert!(port.is_some());
    }

    /// 令牌闸在 Host 闸之前：远程请求的 Host 不是本机名，但令牌对了就放行。
    #[::core::prelude::v1::test]
    fn a_remote_bind_accepts_bearer_and_rejects_the_rest() {
        struct EmptyBridge;
        impl ApiBridge for EmptyBridge {
            fn deliver(&self, _item: CardPayload) -> Option<PushOutcome> {
                Some(PushOutcome::Displayed)
            }
            fn send(&self, _command: Command) {}
            fn status(&self) -> Option<StatusSnapshot> {
                Some(StatusSnapshot {
                    unread_count: 0,
                    history_count: 0,
                    silenced: false,
                    silenced_until: None,
                    group_silence: Vec::new(),
                })
            }
            fn history(&self) -> Option<(Vec<CardPayload>, Vec<uuid::Uuid>)> {
                Some((Vec::new(), Vec::new()))
            }
        }
        let bridge: Arc<dyn ApiBridge> = Arc::new(EmptyBridge);
        let port = start_tcp_on(bridge, Arc::new(Hub::new()), "127.0.0.1", 0, Some("secret"))
            .expect("远程监听");
        let port = port.to_string();

        // 带对令牌：200（Host 不是本机名也行——远程监听时 Host 闸不跑）。
        let (status, _, body) = http(
            port.parse().unwrap(),
            "GET /v1/status HTTP/1.1\r\nHost: my-laptop.example\r\nAuthorization: Bearer secret\r\n\r\n",
        );
        assert_eq!(status, 200, "{body}");

        // 令牌不对：401，而且不说是 Host 的问题。
        let (status, _, body) = http(
            port.parse().unwrap(),
            "GET /v1/status HTTP/1.1\r\nHost: my-laptop.example\r\nAuthorization: Bearer wrong\r\n\r\n",
        );
        assert_eq!(status, 401);
        assert!(body.contains("令牌"));

        // 没带令牌：401。
        let (status, _, _) = http(
            port.parse().unwrap(),
            "GET /v1/status HTTP/1.1\r\nHost: my-laptop.example\r\n\r\n",
        );
        assert_eq!(status, 401);
    }
}
