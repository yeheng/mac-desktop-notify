//! The desktop client owns the main thread. All producers feed the same serial business actor.
use crate::{
    api,
    center::{Bridge, Command, NotificationCenter, Request},
    config::{self, Config},
    history_store::NotificationHistoryStore,
    hotkey::{self, HotkeyAction},
    hub::Hub,
    model,
    native::{NativeUi, Runtime, UiCommand},
};
use std::{
    io::Read,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

#[cfg(unix)]
mod mac {
    use super::*;
    use crate::native::UiEvent;
    unsafe extern "C" {
        pub(super) fn mdn_captured() -> bool;
        pub(super) fn mdn_run(
            context: *const std::ffi::c_void,
            post: extern "C" fn(*const std::ffi::c_void, *const u8, usize),
        );
        fn mdn_dispatch(bytes: *const u8, len: usize);
    }

    #[derive(Clone)]
    pub(super) struct AppKit;
    impl NativeUi for AppKit {
        fn dispatch(&self, command: UiCommand) -> Result<(), String> {
            #[derive(serde::Serialize)]
            struct Envelope {
                version: u8,
                command: UiCommand,
            }
            let bytes = serde_json::to_vec(&Envelope {
                version: 1,
                command,
            })
            .map_err(|e| e.to_string())?;
            // The provider copies the borrowed bytes before returning.
            unsafe { mdn_dispatch(bytes.as_ptr(), bytes.len()) }
            Ok(())
        }
    }
    pub(super) extern "C" fn post(context: *const std::ffi::c_void, data: *const u8, len: usize) {
        if context.is_null() || data.is_null() {
            return;
        }
        // mdn_run holds the bridge for the entire delegate lifetime.
        let (bridge, bytes) = unsafe {
            (
                &*context.cast::<Bridge>(),
                std::slice::from_raw_parts(data, len),
            )
        };
        match serde_json::from_slice::<UiEvent>(bytes) {
            Ok(event) => {
                let _ = bridge
                    .tx
                    .send(Request::Work(Box::new(move |c, cx| cx.event(c, event))));
            }
            Err(e) => eprintln!("[native] invalid event: {e}"),
        }
    }
}
pub fn instance_running() -> bool {
    #[cfg(unix)]
    {
        api::shared_socket_is_taken()
    }
    #[cfg(windows)]
    {
        crate::win::instance_running()
    }
}

fn legacy_filter_exists(settings: &std::path::Path, dir: &std::path::Path) -> bool {
    let raw = std::fs::read(settings)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .unwrap_or_default();
    let name = match raw.pointer("/ingress/hook") {
        None => "on_ingress",
        Some(serde_json::Value::String(s)) => s.trim(),
        _ => return false,
    };
    model::valid_script(name) && dir.join(format!("{name}.js")).is_file()
}

pub fn run() {
    let config = Config::load();
    #[cfg(unix)]
    if config.socket_enabled && instance_running() {
        eprintln!("已有通知中心在运行");
        return;
    }
    model::set_extra_url_schemes(config.allowed_url_schemes.clone());
    let hub = Arc::new(Hub::new());
    let (bridge, requests) = Bridge::channel();
    #[cfg(unix)]
    let (ui, captured) = (mac::AppKit, unsafe { mac::mdn_captured() });
    #[cfg(windows)]
    let Some((ui, desktop)) = crate::win::prepare() else {
        return;
    };
    #[cfg(windows)]
    let captured = false;
    let (keys, events) = mpsc::channel();
    for (spec, action) in [
        (config.hotkeys.history.as_deref(), HotkeyAction::History),
        (
            config.hotkeys.silence.as_deref(),
            HotkeyAction::ToggleSilence,
        ),
    ] {
        if let Some(spec) = spec
            && !hotkey::parse(spec).is_some_and(|key| hotkey::register(action, key, keys.clone()))
        {
            eprintln!("[hotkey] 注册失败 {spec}")
        }
    }
    drop(keys);
    let keys_bridge = bridge.clone();
    let keys_ui = ui.clone();
    std::thread::spawn(move || {
        for action in events {
            match action {
                HotkeyAction::History => {
                    let _ = keys_ui.dispatch(UiCommand::Window {
                        name: "history".into(),
                    });
                }
                HotkeyAction::ToggleSilence => {
                    keys_bridge.send(Command::ToggleSilence);
                }
            }
        }
    });

    let worker = bridge.clone();
    let thread = std::thread::spawn(move || {
        let mut cx = Runtime::new(Box::new(ui), worker.tx.clone());
        let mut center = NotificationCenter::new(
            config.clone(),
            hub.clone(),
            NotificationHistoryStore::new(config::history_path()),
            config::settings_path(),
        );
        center.capture_active = captured;
        center.attach_bridge(worker.clone());
        cx.configure(&config);
        if config.launch_at_login {
            cx.emit(UiCommand::Login { enabled: true })
        }
        if config.check_updates {
            check_release(worker.clone())
        }
        let old_dir = std::env::var_os("NC_SCRIPTS_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                    .join("Library/Application Support/MacDesktopNotify/scripts")
            });
        if legacy_filter_exists(&config::settings_path(), &old_dir) {
            cx.emit(UiCommand::Message {text:"旧版入口脚本已停用，原先过滤或脱敏的通知可能直接显示。请在发送端处理敏感内容，或使用 ingress.rules 过滤。".into()});
        }
        api::start(Arc::new(worker), hub, &config);
        let problems = api::listener_problems();
        if !problems.is_empty() {
            let mut card = model::CardPayload::minimal("本地接口异常");
            card.body_markdown = problems.join("\n\n");
            eprintln!("{}", card.body_markdown);
            center.handle_command(Command::Deliver(Box::new(card), None), &mut cx);
        }
        if std::env::var_os("NC_OPEN_HISTORY").is_some() {
            cx.emit(UiCommand::Window {
                name: "history".into(),
            });
        } else if std::env::var_os("NC_OPEN_SETTINGS").is_some()
            || (std::env::current_exe()
                .is_ok_and(|p| p.ends_with("MacDesktopNotify.app/Contents/MacOS/MacDesktopNotify"))
                && !config::settings_path().exists()
                && !config::history_path().exists())
        {
            cx.emit(UiCommand::Window {
                name: "settings".into(),
            });
        }
        let mut next = Instant::now() + Duration::from_millis(250);
        loop {
            cx.publish(&center);
            match requests.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(Request::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(request) => center.handle(request, &mut cx),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if Instant::now() >= next {
                if center.ticking {
                    center.tick(&mut cx);
                }
                center.flush(&mut cx, false);
                next = Instant::now() + Duration::from_millis(250);
            }
        }
        center.flush(&mut cx, true);
    });
    #[cfg(unix)]
    unsafe {
        mac::mdn_run(std::ptr::from_ref(&bridge).cast(), mac::post)
    }
    #[cfg(windows)]
    desktop.run(&bridge);
    let _ = bridge.tx.send(Request::Quit);
    thread.join().expect("notification actor");
}
fn release_version(tag: &str) -> Option<[u32; 3]> {
    let mut parts = tag.trim_start_matches('v').split('.');
    let version = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(version)
}

fn check_release(bridge: Bridge) {
    std::thread::spawn(move || {
        let task = (|| {
            let response =
                ureq::get("https://api.github.com/repos/yeheng/mac-desktop-notify/releases/latest")
                    .set("User-Agent", "MacDesktopNotify")
                    .timeout(std::time::Duration::from_secs(10))
                    .call()
                    .ok()?;
            let info: serde_json::Value =
                serde_json::from_reader(response.into_reader().take(256 * 1024)).ok()?;
            let tag = info["tag_name"].as_str()?;
            let latest = release_version(tag)?;
            let current =
                release_version(option_env!("VERSION").unwrap_or(env!("CARGO_PKG_VERSION")))?;
            (latest > current).then(|| tag.to_owned())
        })();
        if let Some(version) = task {
            let mut note = model::CardPayload::minimal(format!("通知中心 {version} 可用"));
            note.group = Some("mdn-release".into());
            note.click_url =
                Some("https://github.com/yeheng/mac-desktop-notify/releases/latest".into());
            note.body_markdown = "查看版本说明与下载".into();
            bridge.send(Command::Deliver(Box::new(note), None));
        }
    });
}
#[cfg(test)]
mod tests {
    #[::core::prelude::v1::test]
    fn upgrade_detects_existing_filters_without_executing_them() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let path = dir.join("settings.json");
        std::fs::write(dir.join("on_ingress.js"), "").unwrap();
        assert!(super::legacy_filter_exists(&path, dir));
        std::fs::write(&path, br#"{"ingress":{"hook":null}}"#).unwrap();
        assert!(!super::legacy_filter_exists(&path, dir));
        std::fs::write(&path, br#"{"ingress":{"hook":"custom"}}"#).unwrap();
        assert!(!super::legacy_filter_exists(&path, dir));
        std::fs::write(dir.join("custom.js"), "").unwrap();
        assert!(super::legacy_filter_exists(&path, dir));
    }

    #[test]
    fn compare_stable_versions() {
        use super::release_version;
        assert!(release_version("v0.10.0") > release_version("0.9.5"));
        assert_eq!(release_version("1.0.0-preview"), None);
        assert_eq!(release_version("1.0.0.1"), None);
    }
}
