//! `mdn`：通知中心的伴侣命令行。
//!
//! 它不与通知中心共享进程，就是一个 HTTP / Unix socket 客户端——路径与协议
//! 常量取自 `gpui_nc::api`，不另写一份。
//!
//! ```text
//! mdn push   --title "构建完成" --body "42 个用例全过" --group ci
//! mdn ask    --title "部署到生产？" --action "批准#primary" --option "批准:灰度" --wait 120
//! mdn wrap   --only-fail -- make test
//! mdn silence 30 --group ci
//! mdn status
//! mdn watch
//! ```
//!
//! 退出码：`0` 成功（`ask` 是「用户决定了」）、`1` 传输或协议错误、`2` 用法错误、
//! `ask` 另有 `2` 决策没送达 / `3` 卡片离屏 / `4` 等待超时 / `5` 被静默拦下。
//! `wrap` 原样返回被包命令的退出码。

use std::io::{Read, Write};
use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const USAGE: &str = "\
mdn — 桌面通知中心的命令行

用法：
  mdn [--unix] [--socket PATH] [--port N] <命令> [选项]

命令：
  push     推一条通知
  ask      推一条并等用户回答（阻塞到决策、离屏或超时）
  wrap     跑一条命令，结束时推结果；退出码照抄被包的命令
  silence  静默 / 解除静默（全局或某一组）
  backup   导出设置和历史到新目录（含密钥，妥善保管）
  restore  从可信备份目录恢复，先退出应用
  status   打印 /v1/status
  update   更新任务，mdn update UUID --json '{\"taskState\":\"succeeded\"}'
  watch    订阅 WebSocket 事件流（每帧一行 JSON）

通用选项：
  --unix            仅 macOS 可用（默认走 127.0.0.1:4770）
  --socket PATH     指定 socket 路径（隐含 --unix）
  --port N          TCP 端口（也可用 NC_HTTP_PORT）

push / ask 的选项：
  --title T         标题（除非用 --json）
  --body B          正文（Markdown）
  --group G         分组：同组新消息顶替旧消息
  --urgency U       low | normal | critical
  --timeout S       停留秒数（1…60）
  --source NAME     来源名称
  --sensitive       不写入历史文件，不镜像或升级转发
  --task-state S    running / succeeded / failed / cancelled
  --tag T           标签，可重复
  --action A        动作，可重复。写法：
                      '标签'            纯回答（只对 ask 有意义）
                      '标签#primary'    纯回答 + 样式（primary / danger / default）
                      '标签=URL'        打开链接
                      '标签@URL'        回调（App POST 决策过去）
  --option O        给某个动作加下拉项，可重复：'动作标签:选项[=值]'
  --json '<JSON>'   直接给整份推送体（仍可用 --sensitive）

ask 另有：
  --wait S          最长等待秒数（1…600，缺省 120）
  --quiet           不在 stderr 打印人话摘要

wrap 另有：
  --only-fail       成功时不推通知
  --track           同步显示运行中和结果，--only-fail 优先
  --title T         通知标题里的名字（缺省用命令名）
  --group G         分组（缺省 wrap:<命令名>）

silence：
  mdn silence [分钟] [--group G] [--off]
";

/// 走哪个门。
enum Channel {
    Tcp(String),
    Unix(String),
}

/// 两条门都是「读 + 写 + 超时」，合成一个类型好让 HTTP 与 WS 共用。
enum Stream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Stream::Tcp(stream) => stream.read(buf),
            #[cfg(unix)]
            Stream::Unix(stream) => stream.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Tcp(stream) => stream.write(buf),
            #[cfg(unix)]
            Stream::Unix(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Tcp(stream) => stream.flush(),
            #[cfg(unix)]
            Stream::Unix(stream) => stream.flush(),
        }
    }
}

impl Stream {
    /// 超时设不上（socket 已经半死）不算错：真正的失败会在读写时报出来。
    fn set_timeouts(&self, read: Duration) {
        let write = Some(Duration::from_secs(10));
        match self {
            Stream::Tcp(stream) => {
                let _ = stream.set_read_timeout(Some(read));
                let _ = stream.set_write_timeout(write);
            }
            #[cfg(unix)]
            Stream::Unix(stream) => {
                let _ = stream.set_read_timeout(Some(read));
                let _ = stream.set_write_timeout(write);
            }
        }
    }
}

fn connect(channel: &Channel) -> Result<Stream, String> {
    match channel {
        #[cfg(windows)]
        Channel::Unix(path) => Err(format!(
            "Windows 不支持 Unix socket（{path}），请使用 --port"
        )),
        Channel::Tcp(addr) => TcpStream::connect(addr)
            .map(Stream::Tcp)
            .map_err(|e| format!("连不上 {addr}：{e}（通知中心在跑吗？请检查监听端口）")),
        #[cfg(unix)]
        Channel::Unix(path) => UnixStream::connect(path)
            .map(Stream::Unix)
            .map_err(|e| format!("连不上 {path}：{e}（通知中心在跑吗？）")),
    }
}

/// 一次请求 → (状态码, 应答体)。应答体原样返回：服务端一律 `Connection: close`，
/// 读到 EOF 就是全部。
fn api_token(channel: &Channel) -> Result<Option<String>, String> {
    if matches!(channel, Channel::Unix(_)) {
        return Ok(None);
    }
    let Some(token) = std::env::var("NC_HTTP_TOKEN")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    if !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("NC_HTTP_TOKEN 含有无效字符".to_owned());
    }
    Ok(Some(token))
}

fn request(
    channel: &Channel,
    method: &str,
    path: &str,
    body: Option<&str>,
    read_timeout: Duration,
) -> Result<(u16, String), String> {
    let mut stream = connect(channel)?;
    stream.set_timeouts(read_timeout);
    let payload = body.unwrap_or_default();
    let bearer = api_token(channel)?
        .map(|s| format!("Authorization: Bearer {s}\r\n"))
        .unwrap_or_default();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{bearer}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(payload.as_bytes()))
        .and_then(|()| stream.flush())
        .map_err(|e| format!("写请求失败：{e}"))?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("读应答失败：{e}"))?;
    parse_response(&raw)
}

fn parse_response(raw: &[u8]) -> Result<(u16, String), String> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text.split_once("\r\n\r\n").ok_or("应答里没有头体分隔")?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or("应答状态行看不懂")?;
    Ok((status, body.to_owned()))
}

// ── 参数解析 ───────────────────────────────────────────────────────────

#[derive(Default)]
struct Parsed {
    options: Vec<(String, Option<String>)>,
    positional: Vec<String>,
}

/// 取值的选项名单；不在名单里的 `--x` 一律当布尔开关。
const VALUE_OPTIONS: [&str; 14] = [
    "--socket",
    "--port",
    "--title",
    "--body",
    "--group",
    "--source",
    "--task-state",
    "--urgency",
    "--timeout",
    "--tag",
    "--action",
    "--option",
    "--json",
    "--wait",
];

fn parse(args: &[String]) -> Parsed {
    let mut parsed = Parsed::default();
    let mut index = 0;
    let mut only_positional = false;
    while index < args.len() {
        let arg = &args[index];
        if only_positional || !arg.starts_with("--") {
            parsed.positional.push(arg.clone());
            index += 1;
            continue;
        }
        if arg == "--" {
            only_positional = true;
            index += 1;
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
            None => (arg.clone(), None),
        };
        let value = match inline {
            Some(value) => Some(value),
            None if VALUE_OPTIONS.contains(&name.as_str()) && index + 1 < args.len() => {
                index += 1;
                Some(args[index].clone())
            }
            None => None,
        };
        parsed.options.push((name, value));
        index += 1;
    }
    parsed
}

impl Parsed {
    fn get(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .and_then(|(_, value)| value.as_deref())
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.options
            .iter()
            .filter(|(key, _)| key == name)
            .filter_map(|(_, value)| value.as_deref())
            .collect()
    }

    fn flag(&self, name: &str) -> bool {
        self.options.iter().any(|(key, _)| key == name)
    }
}

fn channel_of(parsed: &Parsed) -> Channel {
    if let Some(path) = parsed.get("--socket") {
        return Channel::Unix(path.to_owned());
    }
    if parsed.flag("--unix") {
        return Channel::Unix(gpui_nc::api::default_socket_path());
    }
    let port = parsed
        .get("--port")
        .map(str::to_owned)
        .or_else(|| std::env::var("NC_HTTP_PORT").ok())
        .unwrap_or_else(|| "4770".to_owned());
    Channel::Tcp(format!("127.0.0.1:{port}"))
}

// ── 推送体 ─────────────────────────────────────────────────────────────

/// 动作的小语法：`标签` / `标签#样式` / `标签=URL` / `标签@URL`。
/// 认不出的分隔符当纯回答——`ask` 才是它真正有用的地方。
fn parse_action(raw: &str) -> Result<Value, String> {
    let (head, style) = match raw.rsplit_once('#') {
        Some((head, style))
            if matches!(style, "primary" | "danger" | "destructive" | "default") =>
        {
            (head, Some(style))
        }
        _ => (raw, None),
    };
    let mut action = json!({ "label": head });
    if let Some((label, target)) = head.split_once('=') {
        action = json!({ "label": label, "url": target });
    } else if let Some((label, target)) = head.split_once('@') {
        action = json!({ "label": label, "callback": target });
    } else if head.contains('!') {
        return Err("已移除脚本动作，请使用回调或纯回答".into());
    } else {
        action = json!({ "label": head, "reply": true });
    }
    if let Some(style) = style {
        action["style"] = style.into();
    }
    Ok(action)
}

/// `--option '动作标签:选项[=值]'` → (动作标签, 选项 JSON)。
fn parse_option(raw: &str) -> Result<(String, Value), String> {
    let (action, rest) = raw
        .split_once(':')
        .ok_or_else(|| format!("--option 形如 动作标签:选项[=值]，实际是 {raw}"))?;
    let (label, value) = match rest.split_once('=') {
        Some((label, value)) => (label, Some(value)),
        None => (rest, None),
    };
    if action.is_empty() || label.is_empty() {
        return Err(format!("--option 里的动作与选项都不能为空：{raw}"));
    }
    let mut option = json!({ "label": label });
    if let Some(value) = value {
        option["value"] = value.into();
    }
    Ok((action.to_owned(), option))
}

/// 选项挂到同名动作上；找不到就报错——静悄悄地丢掉选项等于骗用户。
fn attach_options(actions: &mut [Value], options: &[(&str, Value)]) -> Result<(), String> {
    for (action_label, option) in options {
        let target = actions
            .iter_mut()
            .find(|action| action["label"].as_str() == Some(*action_label))
            .ok_or_else(|| format!("--option 指向的动作「{action_label}」不存在"))?;
        target
            .as_object_mut()
            .and_then(|map| {
                map.entry("options")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
            })
            .ok_or_else(|| format!("动作「{action_label}」的 options 不是数组"))?
            .push(option.clone());
    }
    Ok(())
}

fn build_body(parsed: &Parsed) -> Result<Value, String> {
    if let Some(raw) = parsed.get("--json") {
        let mut body: Value =
            serde_json::from_str(raw).map_err(|e| format!("--json 不是合法 JSON：{e}"))?;
        if !body.is_object() {
            return Err("--json 需要一个对象".into());
        }
        if parsed.flag("--sensitive") {
            body["sensitive"] = true.into();
        }
        return Ok(body);
    }
    let title = parsed
        .get("--title")
        .ok_or("缺少 --title（或用 --json 给整份推送体）")?;
    let mut body = json!({ "title": title });
    if let Some(value) = parsed.get("--body") {
        body["body"] = value.into();
    }
    if let Some(value) = parsed.get("--source") {
        body["source"] = value.into();
    }
    if let Some(value) = parsed.get("--task-state") {
        body["taskState"] = value.into();
    }
    if parsed.flag("--sensitive") {
        body["sensitive"] = true.into();
    }
    if let Some(value) = parsed.get("--group") {
        body["group"] = value.into();
    }
    if let Some(value) = parsed.get("--urgency") {
        body["urgency"] = value.into();
    }
    if let Some(value) = parsed.get("--timeout") {
        let seconds: f64 = value
            .parse()
            .map_err(|_| format!("--timeout 要是数字（秒），实际是 {value}"))?;
        body["timeout"] = json!(seconds);
    }
    let tags = parsed.all("--tag");
    if !tags.is_empty() {
        body["tags"] = json!(tags);
    }
    let mut actions: Vec<Value> = parsed
        .all("--action")
        .into_iter()
        .map(parse_action)
        .collect::<Result<_, _>>()?;
    let options: Vec<(String, Value)> = parsed
        .all("--option")
        .into_iter()
        .map(parse_option)
        .collect::<Result<_, _>>()?;
    if !options.is_empty() {
        let borrowed: Vec<(&str, Value)> = options
            .iter()
            .map(|(action, option)| (action.as_str(), option.clone()))
            .collect();
        attach_options(&mut actions, &borrowed)?;
    }
    if !actions.is_empty() {
        body["actions"] = Value::Array(actions);
    }
    Ok(body)
}

// ── 命令 ───────────────────────────────────────────────────────────────

/// 打印应答：成功上 stdout，失败上 stderr。返回退出码。
fn report(result: Result<(u16, String), String>) -> i32 {
    match result {
        Ok((200, body)) => {
            println!("{body}");
            0
        }
        Ok((status, body)) => {
            eprintln!("mdn: HTTP {status} {body}");
            1
        }
        Err(error) => {
            eprintln!("mdn: {error}");
            1
        }
    }
}

fn push(channel: &Channel, parsed: &Parsed) -> i32 {
    let body = match build_body(parsed) {
        Ok(body) => body.to_string(),
        Err(error) => {
            eprintln!("mdn: {error}");
            return 2;
        }
    };
    report(request(
        channel,
        "POST",
        "/v1/push",
        Some(&body),
        Duration::from_secs(10),
    ))
}

fn ask(channel: &Channel, parsed: &Parsed) -> i32 {
    let mut body = match build_body(parsed) {
        Ok(body) => body,
        Err(error) => {
            eprintln!("mdn: {error}");
            return 2;
        }
    };
    let wait = match parsed.get("--wait") {
        Some(raw) => match raw.parse::<f64>() {
            Ok(seconds) if seconds.is_finite() => seconds.clamp(1.0, 600.0),
            _ => {
                eprintln!("mdn: --wait 要是数字（秒），实际是 {raw}");
                return 2;
            }
        },
        None => 120.0,
    };
    body["waitTimeout"] = json!(wait);
    // 服务端按 waitTimeout 答复；多留一段给时钟步长与往返。
    let timeout = Duration::from_secs_f64(wait + 30.0);
    let result = request(channel, "POST", "/v1/ask", Some(&body.to_string()), timeout);
    let payload = match result {
        Ok((200, payload)) => payload,
        Ok((code, payload)) => {
            eprintln!("mdn: HTTP {code} {payload}");
            return 1;
        }
        Err(error) => {
            eprintln!("mdn: {error}");
            return 1;
        }
    };
    println!("{payload}");
    let value: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
    let outcome = value["status"].as_str().unwrap_or_default();
    if !parsed.flag("--quiet") {
        eprintln!("mdn: {}", summarize(&value));
    }
    match outcome {
        "decided" => 0,
        "failed" => 2,
        "dismissed" => 3,
        "timeout" => 4,
        "withheld" => 5,
        _ => 1,
    }
}

/// 一行人话摘要，给交互用（机器读 stdout 的 JSON）。
fn summarize(value: &Value) -> String {
    let status = value["status"].as_str().unwrap_or("?");
    let label = value["label"].as_str().unwrap_or_default();
    let option = value["option"]["label"].as_str();
    let reason = value["reason"].as_str();
    match status {
        "decided" => match option {
            Some(option) => format!("decided → {label}（{option}）"),
            None => format!("decided → {label}"),
        },
        "failed" => format!("failed → {label}：{}", reason.unwrap_or("没送达")),
        "dismissed" => format!("dismissed（{}）", reason.unwrap_or("卡片离屏")),
        "withheld" => "withheld：被静默闸门拦下，没上屏".to_owned(),
        "timeout" => "timeout：等超时了，没人回答".to_owned(),
        other => other.to_owned(),
    }
}

fn wrap(channel: &Channel, parsed: &Parsed) -> i32 {
    let command: Vec<String> = parsed.positional.iter().skip(1).cloned().collect();
    let Some((program, args)) = command.split_first() else {
        eprintln!("mdn: wrap 后面要有命令，用 `--` 分隔：mdn wrap -- make test");
        return 2;
    };
    let name = parsed
        .get("--title")
        .map(str::to_owned)
        .unwrap_or_else(|| program.clone());
    let group = parsed
        .get("--group")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("wrap:{program}"));
    let started = Instant::now();
    let mut child = match std::process::Command::new(program).args(args).spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!("mdn: 跑不了 {program}：{error}");
            return 127;
        }
    };
    let mut payload = json!({
        "title":format!("{name} 执行中"),"source":parsed.get("--source").unwrap_or("Terminal"),
        "taskState":"running","group":group,"tags":["mdn-wrap"],"sensitive":parsed.flag("--sensitive"),
    });
    let track = parsed.flag("--track") && !parsed.flag("--only-fail");
    let task = if track {
        request(
            channel,
            "POST",
            "/v1/push",
            Some(&payload.to_string()),
            Duration::from_secs(3),
        )
        .ok()
        .filter(|(status, _)| *status == 200)
        .and_then(|(_, body)| serde_json::from_str::<Value>(&body).ok())
        .filter(|v| v["outcome"] != "dropped")
        .and_then(|v| uuid::Uuid::parse_str(v["id"].as_str()?).ok())
    } else {
        None
    };
    let status = child.wait();
    let elapsed = started.elapsed().as_secs_f64();
    let (code, ok) = match status {
        Ok(status) => (status.code().unwrap_or(-1), status.success()),
        Err(error) => {
            eprintln!("mdn: 跑不了 {program}：{error}");
            return 127;
        }
    };
    if ok && parsed.flag("--only-fail") {
        return 0;
    }
    let title = if ok {
        format!("✅ {name} 完成")
    } else {
        format!("❌ {name} 失败（退出码 {code}）")
    };
    payload["title"] = title.into();
    payload["body"] = format!("用时 {elapsed:.1}s").into();
    payload["taskState"] = if ok {
        "succeeded"
    } else if code == -1 {
        "cancelled"
    } else {
        "failed"
    }
    .into();
    if let Some(id) = task {
        match request(
            channel,
            "PATCH",
            &format!("/v1/tasks/{id}"),
            Some(&payload.to_string()),
            Duration::from_secs(10),
        ) {
            Ok((200, body))
                if serde_json::from_str::<Value>(&body).is_ok_and(|v| v["updated"] == true) =>
            {
                return code;
            }
            Ok((404, _)) | Ok((405, _)) => {}
            _ => {
                eprintln!("mdn: 未能确认任务 {id} 的结果已更新");
                return code;
            }
        }
    }
    if !ok {
        payload["urgency"] = "critical".into();
    }
    // 通知推不出去不该盖掉命令自己的退出码——脚本靠的是那个。
    let _ = request(
        channel,
        "POST",
        "/v1/push",
        Some(&payload.to_string()),
        Duration::from_secs(10),
    );
    code
}

fn silence(channel: &Channel, parsed: &Parsed) -> i32 {
    let group = parsed.get("--group");
    if parsed.flag("--off") {
        if group.is_some() {
            // 组租约没有 DELETE 入口：分钟数 ≤ 0 就是解除。
            let body = json!({ "minutes": 0, "group": group });
            return report(request(
                channel,
                "POST",
                "/v1/silence",
                Some(&body.to_string()),
                Duration::from_secs(10),
            ));
        }
        return report(request(
            channel,
            "DELETE",
            "/v1/silence",
            None,
            Duration::from_secs(10),
        ));
    }
    let minutes = match parsed
        .get("--minutes")
        .map(str::to_owned)
        .or_else(|| parsed.positional.get(1).cloned())
    {
        Some(raw) => match raw.parse::<i64>() {
            Ok(minutes) => minutes,
            Err(_) => {
                eprintln!("mdn: 分钟数要是整数，实际是 {raw}");
                return 2;
            }
        },
        None => 60,
    };
    let mut body = json!({ "minutes": minutes });
    if let Some(group) = group {
        body["group"] = group.into();
    }
    report(request(
        channel,
        "POST",
        "/v1/silence",
        Some(&body.to_string()),
        Duration::from_secs(10),
    ))
}

fn status(channel: &Channel) -> i32 {
    report(request(
        channel,
        "GET",
        "/v1/status",
        None,
        Duration::from_secs(10),
    ))
}

fn watch(channel: &Channel) -> i32 {
    let url = match channel {
        Channel::Tcp(addr) => format!("ws://{addr}/v1/events"),
        // socket 上没有主机名；Host 头只用来过本机闸。
        Channel::Unix(_) => "ws://localhost/v1/events".to_owned(),
    };
    let stream = match connect(channel) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("mdn: {error}");
            return 1;
        }
    };
    use tungstenite::client::IntoClientRequest;
    let Ok(mut handshake) = url.into_client_request() else {
        eprintln!("mdn: 无效的 WebSocket 地址");
        return 2;
    };
    match api_token(channel) {
        Ok(Some(token)) => {
            let Ok(header) = format!("Bearer {token}").parse() else {
                return 2;
            };
            handshake.headers_mut().insert("authorization", header);
        }
        Ok(None) => {}
        Err(error) => {
            eprintln!("mdn: {error}");
            return 2;
        }
    }
    let (mut socket, _) = match tungstenite::client::client(handshake, stream) {
        Ok(handshake) => handshake,
        Err(error) => {
            eprintln!("mdn: 握手失败：{error}");
            return 1;
        }
    };
    loop {
        match socket.read() {
            Ok(tungstenite::Message::Text(text)) => println!("{}", text.as_str()),
            Ok(tungstenite::Message::Close(_)) => return 0,
            Ok(_) => {}
            Err(error) => {
                eprintln!("mdn: 连接断了：{error}");
                return 1;
            }
        }
    }
}

fn backup(dir: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;
    #[cfg(unix)]
    std::fs::DirBuilder::new().mode(0o700).create(dir)?;
    #[cfg(windows)]
    std::fs::create_dir(dir)?;
    for (name, file) in [
        ("settings.json", gpui_nc::config::settings_path()),
        ("history.json", gpui_nc::config::history_path()),
    ] {
        if file.try_exists()? {
            gpui_nc::atomic_file::write_atomic(&dir.join(name), &std::fs::read(file)?)?;
        }
    }
    gpui_nc::atomic_file::write_atomic(&dir.join("mdn.version"), b"1")
}

fn restore(dir: &std::path::Path) -> std::io::Result<()> {
    use gpui_nc::config::{Config, history_path, settings_path};
    use gpui_nc::history_store::{HistoryLoadOutcome, NotificationHistoryStore};
    use std::io::Error;
    if std::fs::read(dir.join("mdn.version"))? != b"1" {
        return Err(Error::other("不支持的备份版本"));
    }
    let settings = dir.join("settings.json");
    let history = dir.join("history.json");
    let config = if settings.try_exists()? {
        let bytes = std::fs::read(&settings)?;
        let _: Config = serde_json::from_slice(&bytes).map_err(Error::other)?;
        Some(bytes)
    } else {
        None
    };
    let data = if history.try_exists()? {
        if !matches!(
            NotificationHistoryStore::new(history.clone()).load(),
            HistoryLoadOutcome::Loaded(..)
        ) {
            return Err(Error::other("无效的历史快照"));
        }
        Some(std::fs::read(history)?)
    } else {
        None
    };
    if config.is_none() && data.is_none() {
        return Err(Error::other("备份为空"));
    }
    let before = dir.with_file_name(format!("mdn-before-{}", uuid::Uuid::new_v4()));
    backup(&before)?;
    eprintln!("原数据已备份到 {}", before.display());
    if let Some(bytes) = config {
        gpui_nc::atomic_file::write_atomic(&settings_path(), &bytes)?;
    }
    if let Some(bytes) = data {
        gpui_nc::atomic_file::write_atomic(&history_path(), &bytes)?;
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = parse(&args);
    if parsed.flag("--help") {
        print!("{USAGE}");
        std::process::exit(0);
    }
    if parsed.positional.is_empty() {
        eprint!("{USAGE}");
        std::process::exit(2);
    }
    let channel = channel_of(&parsed);
    let code = match parsed.positional[0].as_str() {
        "push" => push(&channel, &parsed),
        "ask" => ask(&channel, &parsed),
        "wrap" => wrap(&channel, &parsed),
        "silence" => silence(&channel, &parsed),
        "backup" | "restore" => {
            let Some(dir) = parsed.positional.get(1) else {
                eprintln!("mdn: 缺少备份目录");
                std::process::exit(2)
            };
            let result = if parsed.positional[0] == "backup" {
                backup(std::path::Path::new(dir))
            } else if gpui_nc::app::instance_running() || connect(&channel).is_ok() {
                Err(std::io::Error::other("请先退出通知中心再恢复"))
            } else {
                restore(std::path::Path::new(dir))
            };
            match result {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("mdn: {e}");
                    1
                }
            }
        }
        "status" => status(&channel),
        "update" => {
            let Some(id) = parsed
                .positional
                .get(1)
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
            else {
                eprintln!("mdn: update 需要任务 UUID");
                std::process::exit(2)
            };
            let Some(body) = parsed.get("--json") else {
                eprintln!("mdn: update 需要 --json");
                std::process::exit(2)
            };
            if let Err((_, error)) = gpui_nc::validator::validate_patch(body.as_bytes()) {
                eprintln!("mdn: {error}");
                std::process::exit(2)
            }
            report(request(
                &channel,
                "PATCH",
                &format!("/v1/tasks/{id}"),
                Some(body),
                Duration::from_secs(10),
            ))
        }
        "watch" => watch(&channel),
        other => {
            eprintln!("mdn: 未知命令 {other}\n\n{USAGE}");
            2
        }
    };
    std::process::exit(code);
}
