//! 脚本工坊的界面：列脚本、编辑、跑一遍、存回去。
//!
//! 界面只是一层皮：文件操作在 `workshop.rs`，脚本执行在 `script.rs`。
//! 这里管的是「编辑器里的内容」——它得跨次渲染保留，所以放在视图的状态里。

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Textarea, TextareaState},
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
            editor,
            report: None,
            status: String::new(),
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
                self.editor
                    .update(cx, |editor, cx| editor.set_value(source, window, cx));
                self.status = format!("已打开 {name}");
                self.report = None;
            }
            Err(error) => {
                self.status = error;
            }
        }
    }

    /// 新建一个空脚本。
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.name = String::new();
        self.editor
            .update(cx, |editor, cx| editor.set_value("", window, cx));
        self.report = None;
        self.status = "新脚本（填个名字再保存）".into();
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
    let name = state.read(cx).name.clone();
    let status = state.read(cx).status.clone();

    v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(div().text_sm().child(if name.is_empty() {
                    "新脚本".to_owned()
                } else {
                    name
                }))
                .child({
                    let state = state.clone();
                    let dir = dir.clone();
                    Button::new("workshop-save")
                        .small()
                        .primary()
                        .label("保存")
                        .on_click(move |_, _, cx| {
                            state.update(cx, |state, inner| {
                                let source = state.editor.read(inner).value().to_string();
                                let name = state.name.trim().to_owned();
                                match workshop::write_script(&dir, &name, &source) {
                                    Ok(()) => {
                                        state.status = format!("已保存 {name}");
                                        state.report = None;
                                    }
                                    Err(error) => state.status = error,
                                }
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
                            let source = state.read(cx).editor.read(cx).value().to_string();
                            let name = state.read(cx).name.trim().to_owned();
                            // 先存再跑：跑的就是编辑器里的内容，不是磁盘上的旧版。
                            let dir = crate::script::scripts_dir();
                            if !name.is_empty() {
                                let _ = workshop::write_script(&dir, &name, &source);
                            }
                            let engine = ScriptEngine::new(dir);
                            let report = workshop::run_script(
                                &engine,
                                &name,
                                &serde_json::json!({}),
                                std::time::Duration::from_secs(10),
                            );
                            state.update(cx, |state, _| {
                                state.report = Some(report.clone());
                                state.status = report.summary();
                            });
                        })
                })
                .child({
                    let state = state.clone();
                    Button::new("workshop-delete")
                        .small()
                        .danger()
                        .label("删除")
                        .on_click(move |_, _, cx| {
                            let name = state.read(cx).name.trim().to_owned();
                            state.update(cx, |state, _| {
                                match workshop::delete_script(&dir, &name) {
                                    Ok(()) => {
                                        state.name.clear();
                                        state.status = format!("已删除 {name}");
                                    }
                                    Err(error) => state.status = error,
                                }
                            });
                        })
                }),
        )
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
