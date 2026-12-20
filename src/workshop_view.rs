//! 脚本工坊的界面：列脚本、编辑、跑一遍、存回去。
//!
//! 界面只是一层皮：文件操作在 `workshop.rs`，脚本执行在 `script.rs`。
//! 这里管的是「编辑器里的内容」——它得跨次渲染保留，所以放在视图的状态里。

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState, Textarea, TextareaState},
        v_flex,
    },
    *,
};

use crate::script::ScriptEngine;
use crate::workshop::{self, RunReport};

/// 工坊的状态。跨次渲染保留：光标、编辑过的内容、跑出来的结果。
pub struct WorkshopState {
    /// 正在编辑的脚本名（空 = 新脚本）。
    pub name: String,
    filename: Entity<InputState>,
    input: Entity<InputState>,
    runs: Vec<String>,
    running: bool,
    /// 编辑器。
    pub editor: Entity<TextareaState>,
    /// 上一次跑的结果。
    pub report: Option<RunReport>,
    /// 状态行（保存成功 / 失败原因）。
    pub status: String,
}

impl WorkshopState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = TextareaState::new(window, cx);
            editor.set_auto_grow(6, 20, cx);
            editor
        });
        Self {
            name: String::new(),
            filename: cx.new(|cx| InputState::new(window, cx).placeholder("脚本名，不含 .js")),
            input: cx.new(|cx| InputState::new(window, cx).placeholder("测试输入 JSON，默认 {}")),
            runs: vec![],
            running: false,
            editor,
            report: None,
            status: String::new(),
        }
    }

    fn save(&mut self, dir: &std::path::Path, cx: &mut Context<Self>) -> bool {
        let source = self.editor.read(cx).value();
        let name = self.filename.read(cx).value().trim().to_owned();
        let result = if self.name != name
            && crate::model::valid_script(&name)
            && dir.join(format!("{name}.js")).exists()
        {
            Err("同名脚本已存在，请先打开它".to_owned())
        } else {
            workshop::write_script(dir, &name, &source)
        };
        cx.notify();
        match result {
            Ok(()) => {
                self.status = format!("已保存 {name}");
                self.name = name;
                self.report = None;
                true
            }
            Err(error) => {
                self.status = error;
                false
            }
        }
    }

    /// 打开一个脚本（把它的内容读进编辑器）。
    pub fn open(
        &mut self,
        dir: &std::path::Path,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match workshop::read_script(dir, name) {
            Ok(source) => {
                self.name = name.to_owned();
                self.filename
                    .update(cx, |field, cx| field.set_value(name.to_owned(), window, cx));
                self.editor
                    .update(cx, |editor, cx| editor.set_value(source, window, cx));
                self.status = format!("已打开 {name}");
                self.report = None;
            }
            Err(error) => {
                self.status = error;
            }
        }
        cx.notify();
    }

    /// 新建一个空脚本。
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.name = String::new();
        self.input.update(cx, |field, cx| field.clean(window, cx));
        self.filename
            .update(cx, |field, cx| field.clean(window, cx));
        self.editor
            .update(cx, |editor, cx| editor.set_value("", window, cx));
        self.report = None;
        self.status = "新脚本（填个名字再保存）".into();
        cx.notify();
    }
}

/// 工坊那一页。
pub fn render(state: &gpui_kit::Entity<WorkshopState>, cx: &mut gpui_kit::App) -> gpui_kit::Div {
    let theme = cx.theme().clone();
    let dir = crate::script::scripts_dir();
    let scripts = workshop::list_scripts(&dir);

    v_flex()
        .gap_3()
        .w_full()
        .child(script_list(&scripts, state, cx))
        .child(editor_area(state, cx))
        .children(
            state
                .read(cx)
                .runs
                .iter()
                .rev()
                .map(|line| div().text_xs().child(line.clone())),
        )
        .child(
            v_flex()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().child("最近一次运行"))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(report_text(state.read(cx).report.as_ref())),
                        ),
                ),
        )
}

/// 脚本列表：每个脚本一个按钮，点开就进编辑器。
fn script_list(
    scripts: &[workshop::ScriptInfo],
    state: &gpui_kit::Entity<WorkshopState>,
    cx: &mut gpui_kit::App,
) -> gpui_kit::Div {
    let theme = cx.theme().clone();
    let dir = crate::script::scripts_dir();
    let current = state.read(cx).name.clone();

    h_flex()
        .flex_wrap()
        .gap_2()
        .child({
            let state = state.clone();
            Button::new("workshop-new")
                .small()
                .outline()
                .label("新建")
                .on_click(move |_, window, cx| {
                    state.update(cx, |state, cx| state.reset(window, cx));
                })
        })
        .child({
            let state = state.clone();
            Button::new("workshop-summary")
                .small()
                .outline()
                .label("测试摘要模板")
                .on_click(move |_, window, cx| {
                    state.update(cx, |state, cx| {
                        if !state.editor.read(cx).value().is_empty()
                            || !state.filename.read(cx).value().is_empty()
                            || !state.input.read(cx).value().is_empty()
                            || !state.name.is_empty()
                        {
                            state.status = "请先保存当前内容，再点「新建」使用模板".into();
                        } else {
                            state
                                .filename
                                .update(cx, |f, cx| f.set_value("test_summary", window, cx));
                            state.editor.update(cx, |e, cx| {
                                e.set_value(workshop::SUMMARY_TEMPLATE, window, cx)
                            });
                            state.input.update(cx, |f, cx| {
                                f.set_value(r#"{"total":12,"failed":1}"#, window, cx)
                            });
                            state.status = "修改失败数后点「运行」，会先保存脚本".into();
                        }
                        cx.notify();
                    });
                })
        })
        .children(scripts.iter().map(|script| {
            let state = state.clone();
            let dir = dir.clone();
            let name = script.name.clone();
            let label = format!("{} ({})", script.name, script.bytes);
            let selected = current == script.name;
            let mut button = Button::new(format!("workshop-open-{name}"))
                .small()
                .label(label)
                .on_click(move |_, window, cx| {
                    state.update(cx, |state, cx| state.open(&dir, &name, window, cx));
                });
            if selected {
                button = button.primary();
            } else {
                button = button.outline();
            }
            button
        }))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("脚本目录：{}", dir.display())),
        )
}

/// 编辑器 + 保存 / 运行 / 删除。
fn editor_area(state: &gpui_kit::Entity<WorkshopState>, cx: &mut gpui_kit::App) -> gpui_kit::Div {
    let theme = cx.theme().clone();
    let dir = crate::script::scripts_dir();
    let status = state.read(cx).status.clone();

    v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&state.read(cx).filename).small()),
                )
                .child({
                    let state = state.clone();
                    let dir = dir.clone();
                    Button::new("workshop-save")
                        .small()
                        .primary()
                        .label("保存")
                        .on_click(move |_, _, cx| {
                            state.update(cx, |state, cx| {
                                state.save(&dir, cx);
                            });
                        })
                })
                .child({
                    let state = state.clone();
                    Button::new("workshop-run")
                        .small()
                        .outline()
                        .label("运行")
                        .on_click(move |_, _, cx| {
                            let view = state.read(cx);
                            if view.running {
                                return;
                            }
                            let name = view.filename.read(cx).value().trim().to_owned();
                            let raw = view.input.read(cx).value();
                            let input = match serde_json::from_str(if raw.trim().is_empty() {
                                "{}"
                            } else {
                                raw.as_ref()
                            }) {
                                Ok(input) => input,
                                Err(e) => {
                                    state.update(cx, |state, cx| {
                                        state.status = format!("输入 JSON 无效 · {e}");
                                        cx.notify()
                                    });
                                    return;
                                }
                            };
                            let dir = crate::script::scripts_dir();
                            state.update(cx, |state, cx| {
                                if !state.save(&dir, cx) {
                                    return;
                                }
                                state.running = true;
                                state.status = "运行中…".into();
                                cx.notify();
                                cx.spawn(async move |weak, cx| {
                                    let target = name.clone();
                                    let report = cx
                                        .background_spawn(async move {
                                            workshop::run_script(
                                                &ScriptEngine::new(dir),
                                                &target,
                                                &input,
                                                std::time::Duration::from_secs(10),
                                            )
                                        })
                                        .await;
                                    let _ = weak.update(cx, |state, cx| {
                                        state.running = false;
                                        if state.runs.len() >= 5 {
                                            state.runs.remove(0);
                                        }
                                        let time =
                                            crate::timefmt::format_clock(crate::model::now_secs());
                                        state.runs.push(format!(
                                            "{time} · {name} · {}",
                                            report.summary()
                                        ));
                                        if state.name == name {
                                            state.status = report.summary();
                                            state.report = Some(report);
                                        }
                                        cx.notify();
                                    });
                                })
                                .detach();
                            });
                        })
                })
                .child({
                    let state = state.clone();
                    Button::new("workshop-delete")
                        .small()
                        .danger()
                        .label("删除")
                        .on_click(move |_, window, cx| {
                            let name = state.read(cx).name.clone();
                            if name.is_empty() {
                                return;
                            }
                            let reply = window.prompt(
                                PromptLevel::Warning,
                                "删除脚本？",
                                Some(&name),
                                &["取消", "删除"],
                                cx,
                            );
                            let state = state.clone();
                            let dir = dir.clone();
                            window
                                .spawn(cx, async move |cx| {
                                    if reply.await != Ok(1) {
                                        return;
                                    }
                                    let _ = cx.update(|window, cx| {
                                        state.update(cx, |state, cx| {
                                            if state.name != name {
                                                return;
                                            }
                                            match workshop::delete_script(&dir, &name) {
                                                Ok(()) => {
                                                    state.reset(window, cx);
                                                    state.status = format!("已删除 {name}");
                                                }
                                                Err(error) => state.status = error,
                                            }
                                            cx.notify();
                                        })
                                    });
                                })
                                .detach();
                        })
                }),
        )
        .child(Input::new(&state.read(cx).input).small())
        .child(
            h_flex()
                .h(px(220.))
                .w_full()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(Textarea::new(&state.read(cx).editor)),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(status),
        )
}

/// 跑完之后的文本。
fn report_text(report: Option<&RunReport>) -> String {
    let Some(report) = report else {
        return "还没跑过".into();
    };
    let mut parts = vec![report.summary()];
    if !report.logs.is_empty() {
        parts.push(format!("日志：\n{}", report.logs.join("\n")));
    }
    if !report.result.is_empty() {
        parts.push(format!("返回：\n{}", report.result));
    }
    if let Some(error) = &report.error {
        parts.push(format!("错误：\n{error}"));
    }
    parts.join("\n\n")
}
