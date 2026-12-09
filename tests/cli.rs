//! `mdn` 的线路测试：真起一个 HTTP/WS 服务（假桥），真跑二进制。
//!
//! 这里验的是 CLI 自己的那一半——参数拼装、HTTP/1.1 客户端、退出码映射、
//! `wrap` 的退出码穿透。服务端的语义在 `src/api.rs` 的单测里。

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use gpui_nc::api::{ApiBridge, start_tcp};
use gpui_nc::center::{AskOutcome, StatusSnapshot};
use gpui_nc::hub::Hub;
use gpui_nc::model::{ActionKind, ActionStyle, CardPayload, PushOutcome};
use serde_json::{Value, json};

#[derive(Default)]
struct FakeBridge {
    pushed: Mutex<Vec<CardPayload>>,
    asked: Mutex<Vec<(CardPayload, std::time::Duration)>>,
    commands: Mutex<Vec<String>>,
    outcome: Mutex<Option<AskOutcome>>,
}

impl ApiBridge for FakeBridge {
    fn deliver(&self, item: CardPayload) -> Option<PushOutcome> {
        self.pushed.lock().unwrap().push(item);
        Some(PushOutcome::Displayed)
    }

    fn send(&self, command: gpui_nc::center::Command) {
        // Command 没有 Debug：只记它是不是「静默类」的命令，够断言就行。
        let label = match command {
            gpui_nc::center::Command::Silence(_) => "silence",
            gpui_nc::center::Command::SilenceGroup { .. } => "silence-group",
            gpui_nc::center::Command::Clear(_) => "clear",
            _ => "other",
        };
        self.commands.lock().unwrap().push(label.to_owned());
    }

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

    fn ask(&self, item: CardPayload, wait: std::time::Duration) -> Option<AskOutcome> {
        self.asked.lock().unwrap().push((item, wait));
        self.outcome.lock().unwrap().clone()
    }
}

struct Server {
    port: u16,
    bridge: Arc<FakeBridge>,
}

fn server() -> Server {
    let bridge = Arc::new(FakeBridge::default());
    let api: Arc<dyn ApiBridge> = bridge.clone();
    let port = start_tcp(api, Arc::new(Hub::new()), 0).expect("监听随机端口");
    Server { port, bridge }
}

impl Server {
    fn mdn(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_mdn"))
            .arg("--port")
            .arg(self.port.to_string())
            .args(args)
            .output()
            .expect("跑 mdn")
    }
}

fn stdout_json(output: &std::process::Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout 不是 JSON（{e}）：{}\nstderr：{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn decided() -> AskOutcome {
    AskOutcome::Decided(gpui_nc::model::ActionResolution::recorded(
        gpui_nc::model::Decision {
            action: 0,
            comment: None,
            option: None,
            decided_at: 1.0,
        },
        "批准".into(),
        gpui_nc::model::DeliveryState::Done,
    ))
}

#[test]
fn push_sends_the_flags_and_prints_the_outcome() {
    let server = server();
    let output = server.mdn(&[
        "push",
        "--title",
        "构建完成",
        "--body",
        "42 个用例全过",
        "--group",
        "ci",
        "--urgency",
        "critical",
        "--timeout",
        "8",
        "--tag",
        "ci",
        "--tag",
        "prod",
    ]);
    assert!(output.status.success(), "{:?}", output);
    let reply = stdout_json(&output);
    assert_eq!(reply["outcome"], "displayed");
    assert!(reply["id"].is_string());

    let pushed = server.bridge.pushed.lock().unwrap();
    assert_eq!(pushed.len(), 1);
    let card = &pushed[0];
    assert_eq!(card.title, "构建完成");
    assert_eq!(card.body_markdown, "42 个用例全过");
    assert_eq!(card.group.as_deref(), Some("ci"));
    assert_eq!(card.timeout, Some(8.0));
    assert_eq!(card.tags, ["ci", "prod"]);
    assert_eq!(card.urgency, gpui_nc::model::Urgency::Critical);
}

#[test]
fn push_accepts_a_raw_json_body() {
    let server = server();
    let output = server.mdn(&[
        "push",
        "--json",
        r#"{"title":"原始","actions":[{"label":"打开","url":"https://u.example"}]}"#,
    ]);
    assert!(output.status.success());
    let pushed = server.bridge.pushed.lock().unwrap();
    assert_eq!(pushed[0].title, "原始");
    assert!(matches!(pushed[0].actions[0].kind, ActionKind::Url { .. }));
}

#[test]
fn missing_title_is_a_usage_error() {
    let server = server();
    let output = server.mdn(&["push", "--body", "没有标题"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--title"));
}

#[test]
fn ask_builds_reply_actions_with_styles_and_options() {
    let server = server();
    *server.bridge.outcome.lock().unwrap() = Some(decided());
    let output = server.mdn(&[
        "ask",
        "--title",
        "部署到生产？",
        "--action",
        "批准#primary",
        "--action",
        "驳回#danger",
        "--option",
        "批准:灰度=canary",
        "--option",
        "批准:全量",
        "--wait",
        "30",
        "--quiet",
    ]);
    assert_eq!(output.status.code(), Some(0), "{:?}", output);
    assert_eq!(stdout_json(&output)["status"], "decided");

    let asked = server.bridge.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    let (card, wait) = &asked[0];
    assert_eq!(*wait, std::time::Duration::from_secs(30));
    assert_eq!(card.actions.len(), 2);
    assert_eq!(card.actions[0].kind, ActionKind::Reply);
    assert_eq!(card.actions[0].style, ActionStyle::Primary);
    assert_eq!(card.actions[1].style, ActionStyle::Danger);
    assert_eq!(card.actions[0].options.len(), 2);
    assert_eq!(card.actions[0].options[0].value, "canary");
    assert_eq!(card.actions[0].options[1].value, "全量", "没给值就用标签");
}

#[test]
fn ask_maps_every_ending_to_an_exit_code() {
    let server = server();
    for (outcome, code) in [
        (decided(), 0),
        (
            AskOutcome::Dismissed(gpui_nc::model::DismissReason::Closed),
            3,
        ),
        (AskOutcome::TimedOut, 4),
        (AskOutcome::Withheld, 5),
    ] {
        *server.bridge.outcome.lock().unwrap() = Some(outcome);
        let output = server.mdn(&["ask", "--title", "t", "--quiet"]);
        assert_eq!(output.status.code(), Some(code), "{:?}", output);
    }
    // 决策做出来了但没送达：退出码 2，摘要里带原因。
    *server.bridge.outcome.lock().unwrap() = Some(AskOutcome::Failed(
        gpui_nc::model::ActionResolution::recorded(
            gpui_nc::model::Decision {
                action: 0,
                comment: None,
                option: None,
                decided_at: 1.0,
            },
            "批准".into(),
            gpui_nc::model::DeliveryState::Failed {
                reason: "HTTP 500".into(),
            },
        ),
    ));
    let output = server.mdn(&["ask", "--title", "t"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("HTTP 500"));
}

#[test]
fn ask_rejects_a_non_numeric_wait() {
    let server = server();
    let output = server.mdn(&["ask", "--title", "t", "--wait", "soon"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(server.bridge.asked.lock().unwrap().is_empty());
}

#[test]
fn an_option_pointing_at_no_action_is_a_usage_error() {
    let server = server();
    let output = server.mdn(&[
        "ask",
        "--title",
        "t",
        "--action",
        "批准",
        "--option",
        "别的:生产",
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("不存在"));
}

#[test]
fn wrap_returns_the_command_exit_code_and_reports_failure() {
    let server = server();
    let output = server.mdn(&["wrap", "--", "sh", "-c", "exit 3"]);
    assert_eq!(output.status.code(), Some(3), "退出码照抄被包的命令");

    let pushed = server.bridge.pushed.lock().unwrap();
    assert_eq!(pushed.len(), 1);
    assert!(pushed[0].title.contains("失败"), "{}", pushed[0].title);
    assert!(pushed[0].title.contains('3'));
    assert_eq!(pushed[0].urgency, gpui_nc::model::Urgency::Critical);
    assert_eq!(pushed[0].group.as_deref(), Some("wrap:sh"));
}

#[test]
fn wrap_can_stay_quiet_on_success() {
    let server = server();
    let output = server.mdn(&["wrap", "--only-fail", "--", "sh", "-c", "exit 0"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(
        server.bridge.pushed.lock().unwrap().is_empty(),
        "成功就不吵"
    );

    let output = server.mdn(&["wrap", "--", "sh", "-c", "exit 0"]);
    assert_eq!(output.status.code(), Some(0));
    let pushed = server.bridge.pushed.lock().unwrap();
    assert_eq!(pushed.len(), 1);
    assert!(pushed[0].title.contains("完成"));
}

#[test]
fn wrap_without_a_command_is_a_usage_error() {
    let server = server();
    let output = server.mdn(&["wrap"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn silence_uses_delete_for_global_and_post_for_a_group() {
    let server = server();
    let output = server.mdn(&["silence", "30"]);
    assert!(output.status.success());
    assert_eq!(stdout_json(&output)["silenced"], true);

    let output = server.mdn(&["silence", "--off"]);
    assert!(output.status.success());
    assert_eq!(stdout_json(&output)["silenced"], false);

    // 组租约没有 DELETE 入口：分钟数 ≤ 0 就是解除。
    let output = server.mdn(&["silence", "--off", "--group", "ci"]);
    assert!(output.status.success());
    assert_eq!(stdout_json(&output)["group"], "ci");
    assert_eq!(stdout_json(&output)["silenced"], false);

    let output = server.mdn(&["silence", "not-a-number"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn status_prints_the_snapshot() {
    let server = server();
    let output = server.mdn(&["status"]);
    assert!(output.status.success());
    let snapshot = stdout_json(&output);
    assert_eq!(snapshot["silenced"], false);
    assert!(snapshot["listening"].is_object());
}

#[test]
fn unknown_command_and_help() {
    let server = server();
    let output = server.mdn(&["nope"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("未知命令"));

    let output = server.mdn(&["--help"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("mdn —"));
}

#[test]
fn watch_prints_the_frames_it_receives() {
    use std::io::{BufRead, BufReader};
    use std::time::Duration;

    let server = server();
    let mut child = Command::new(env!("CARGO_BIN_EXE_mdn"))
        .arg("--port")
        .arg(server.port.to_string())
        .arg("watch")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("跑 mdn watch");
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let hello = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("握手后应收到一帧");
    let _ = child.kill();
    let _ = child.wait();

    let frame: Value = serde_json::from_str(hello.trim()).expect("每帧一行 JSON");
    assert_eq!(frame["type"], "hello", "{frame}");
}

#[test]
fn a_dead_port_is_a_transport_error_not_a_crash() {
    // 端口 1 没人听：连不上就该是退出码 1 加一句人话。
    let output = Command::new(env!("CARGO_BIN_EXE_mdn"))
        .args(["--port", "1", "status"])
        .output()
        .expect("跑 mdn");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("连不上"), "{stderr}");
    let _ = json!(null);
}
