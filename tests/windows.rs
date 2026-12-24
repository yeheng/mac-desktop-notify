//! Run only on a disposable desktop. The app registers the current user's toast protocol.
#![cfg(windows)]
use serde_json::Value;
use std::{
    net::TcpListener,
    process::{Child, Command},
    ptr::null,
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
    core::w,
};

struct App(Child);
impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn wait(label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {label}");
        thread::sleep(Duration::from_millis(100));
    }
}
fn window(pid: u32) -> HWND {
    let mut hwnd = std::ptr::null_mut();
    wait("app window", || unsafe {
        hwnd = FindWindowW(w!("Yeheng.MacDesktopNotify"), null());
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, &mut owner);
        owner == pid && IsWindowVisible(hwnd) != 0
    });
    hwnd
}
fn click(hwnd: HWND, id: i32) {
    unsafe {
        let button = GetDlgItem(hwnd, id);
        assert!(!button.is_null());
        assert_ne!(PostMessageW(button, BM_CLICK, 0, 0), 0);
    }
}
fn quit(mut app: App, hwnd: HWND) {
    click(hwnd, 18);
    wait("graceful exit", || app.0.try_wait().unwrap().is_some());
    assert!(app.0.wait().unwrap().success());
}

#[test]
#[ignore = "registers an AUMID and protocol for this Windows user"]
fn desktop_round_trip() {
    assert!(!gpui_nc::app::instance_running());
    let dir = tempfile::tempdir().unwrap();
    let history = dir.path().join("history.json");
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    let bin = std::env::var_os("MDN_TEST_BIN_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_BIN_EXE_gpui-nc"))
                .parent()
                .unwrap()
                .to_owned()
        });
    let launch = || {
        App(Command::new(bin.join("gpui-nc.exe"))
            .arg("--history")
            .env("NC_HTTP_PORT", &port)
            .env("NC_HISTORY_PATH", &history)
            .env("NC_SETTINGS_PATH", dir.path().join("settings.json"))
            .spawn()
            .unwrap())
    };
    let cli = |args: &[&str]| -> Value {
        let out = Command::new(bin.join("mdn.exe"))
            .env("NC_HTTP_PORT", &port)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out);
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let app = launch();
    let hwnd = window(app.0.id());
    assert!(gpui_nc::app::instance_running());
    let task = cli(&[
        "push",
        "--title",
        "Build <1> & test",
        "--task-state",
        "running",
    ]);
    let id = task["id"].as_str().unwrap();
    assert_eq!(
        cli(&["update", id, "--json", r#"{"island":{"progress":0.5}}"#])["updated"],
        true
    );
    wait("history row", || unsafe {
        SendMessageW(GetDlgItem(hwnd, 2), LB_GETCOUNT, 0, 0) == 1
    });
    assert_eq!(cli(&["status"])["unreadCount"], 1);
    click(hwnd, 9);
    wait("mark read", || cli(&["status"])["unreadCount"] == 0);
    unsafe {
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
    }
    wait("hide to tray", || unsafe { IsWindowVisible(hwnd) == 0 });
    let mut other = launch();
    wait("second instance exits", || {
        other.0.try_wait().unwrap().is_some()
    });
    assert_eq!(window(app.0.id()), hwnd);
    quit(app, hwnd);
    assert!(std::fs::read_to_string(&history).unwrap().contains(id));
    let app = launch();
    let hwnd = window(app.0.id());
    assert_eq!(cli(&["status"])["historyCount"], 1);
    assert_eq!(
        cli(&["update", id, "--json", r#"{"taskState":"succeeded"}"#])["updated"],
        true
    );
    let mut ask = Command::new(bin.join("mdn.exe"))
        .env("NC_HTTP_PORT", &port)
        .args([
            "ask",
            "--title",
            "Synthetic approval",
            "--action",
            "Approve#primary",
            "--option",
            "Approve:Canary",
            "--wait",
            "45",
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    wait("approval row", || unsafe {
        SendMessageW(GetDlgItem(hwnd, 2), LB_GETCOUNT, 0, 0) == 2
    });
    unsafe {
        SendMessageW(GetDlgItem(hwnd, 2), LB_SETCURSEL, 0, 0);
        SendMessageW(hwnd, WM_COMMAND, 2 | ((LBN_SELCHANGE as usize) << 16), 0);
    }
    wait("approval option", || unsafe {
        SendMessageW(GetDlgItem(hwnd, 6), CB_GETCOUNT, 0, 0) == 1
    });
    unsafe {
        SendMessageW(GetDlgItem(hwnd, 6), CB_SETCURSEL, 0, 0);
    }
    click(hwnd, 8);
    wait("synthetic approval dialog", || unsafe {
        let dialog = GetLastActivePopup(hwnd);
        let mut owner = 0;
        GetWindowThreadProcessId(dialog, &mut owner);
        if dialog == hwnd
            || owner != app.0.id()
            || GetWindow(dialog, GW_OWNER) != hwnd
            || GetDlgItem(dialog, IDYES).is_null()
        {
            return false;
        }
        click(dialog, IDYES);
        true
    });
    wait("approval result", || ask.try_wait().unwrap().is_some());
    let answer = ask.wait_with_output().unwrap();
    assert!(answer.status.success());
    let value: Value = serde_json::from_slice(&answer.stdout).unwrap();
    assert_eq!(value["status"], "decided");
    assert_eq!(value["option"]["label"], "Canary");
    quit(app, hwnd);
}
