//! 设置面板：改配置、落盘。
//!
//! 面板是配置的**唯一写入口**：每个字段的改动都交给 actor
//! （`NotificationCenter::set_config`），actor 当场生效（主题、计时、横幅
//! 几何）并防抖后写回 `settings.json`。面板自己不存配置——它读 actor 的
//! `config`，所以面板显示的永远是运行时真正在用的那份。
//!
//! 没碰过的字段不进文件：`Option` 字段保持 `None`，主题覆盖仍由组件库的
//! 默认值兜底；面板只显示生效值，不擅自把默认值写死进文件。

use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, h_flex,
        setting::{
            NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage, Settings,
            SettingsState,
        },
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::center::{ConfigSaveState, NotificationCenter, refresh_appearance};
use crate::config::{
    Config, SystemNotificationMode, ThemeAppearance, ThemeColors, ThemeSettings, ToastPosition,
};

pub struct SettingsView {
    center: Entity<NotificationCenter>,
    /// 组件库自己的面板状态：当前页与搜索词。放在外面，才能跨次渲染保留。
    state: Entity<SettingsState>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(
        center: Entity<NotificationCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&center, |_, _, cx| cx.notify());
        // 跟随系统外观时，系统切明暗这个窗口也要跟着换。
        let appearance_center = center.clone();
        let appearance = window.observe_window_appearance(move |window, cx| {
            let config = appearance_center.read(cx).config.clone();
            refresh_appearance(&config, Some(window), cx);
        });
        let state = cx.new(|cx| SettingsState::new(window, cx));
        Self {
            center,
            state,
            _subscriptions: vec![observe, appearance],
        }
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let path = self.center.read(cx).settings_path().display().to_string();
        let (label, color) = match self.center.read(cx).config_save_state() {
            ConfigSaveState::Idle => ("尚未修改".to_owned(), theme.muted_foreground),
            ConfigSaveState::Saved => ("已保存到设置文件".to_owned(), theme.success),
            ConfigSaveState::Failed(reason) => (format!("保存失败：{reason}"), theme.danger),
        };
        h_flex()
            .w_full()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().min_w_0().child(format!("设置文件：{path}")))
            .child(div().flex_shrink_0().text_color(color).child(label))
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let center = self.center.clone();
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                div().flex_1().min_h_0().child(
                    Settings::new("nc-settings")
                        .state(&self.state)
                        .page(general_page(&center))
                        .page(toast_page(&center))
                        .page(timing_page(&center))
                        .page(appearance_page(&center))
                        .page(api_page(&center)),
                ),
            )
            .child(self.footer(cx))
    }
}

// ── 页 ────────────────────────────────────────────────────────────────────

fn general_page(center: &Entity<NotificationCenter>) -> SettingPage {
    SettingPage::new("通用")
        .icon(IconName::Bell)
        .group(
            SettingGroup::new()
                .title("通知")
                .item(
                    SettingItem::new(
                        "默认停留时长",
                        number_field(
                            center,
                            number_options(1.0, 60.0, 0.5),
                            |c| c.dwell_seconds,
                            |c, v| c.dwell_seconds = v,
                        ),
                    )
                    .description("发送方没给 timeout 时，横幅停留多少秒"),
                )
                .item(
                    SettingItem::new(
                        "卡片位置",
                        dropdown_field(
                            center,
                            position_options(),
                            |c| c.position.as_str().to_owned(),
                            |c, v| {
                                if let Some(position) = ToastPosition::parse(&v) {
                                    c.position = position;
                                }
                            },
                        ),
                    )
                    .description("横幅靠屏幕的哪个角"),
                )
                .item(
                    SettingItem::new(
                        "系统通知镜像",
                        dropdown_field(
                            center,
                            system_mode_options(),
                            |c| c.system_notification_mode.as_str().to_owned(),
                            |c, v| {
                                if let Some(mode) = SystemNotificationMode::parse(&v) {
                                    c.system_notification_mode = mode;
                                }
                            },
                        ),
                    )
                    .description("卡片没上屏时，要不要补发一条系统通知"),
                )
                .item(
                    SettingItem::new(
                        "critical 自动老化",
                        switch_field(
                            center,
                            |c| c.age_out_criticals,
                            |c, v| c.age_out_criticals = v,
                        ),
                    )
                    .description("critical 挂太久就降级成普通倒计时；关掉则一直等处理"),
                ),
        )
        .group(
            SettingGroup::new().title("历史").item(
                SettingItem::new(
                    "历史保留条数",
                    number_field(
                        center,
                        number_options(1.0, 10_000.0, 10.0),
                        |c| c.history_limit as f64,
                        |c, v| c.history_limit = v.round() as usize,
                    ),
                )
                .description("历史列表最多留多少条；屏上的卡片不受这个数限制"),
            ),
        )
}

fn toast_page(center: &Entity<NotificationCenter>) -> SettingPage {
    SettingPage::new("横幅")
        .icon(IconName::Monitor)
        .group(
            SettingGroup::new()
                .title("几何")
                .item(SettingItem::new(
                    "横幅宽度",
                    number_field(
                        center,
                        number_options(160.0, 1200.0, 1.0),
                        |c| to_field(c.toast.width),
                        |c, v| c.toast.width = from_field(v),
                    ),
                ))
                .item(SettingItem::new(
                    "屏幕边距",
                    number_field(
                        center,
                        number_options(0.0, 80.0, 1.0),
                        |c| to_field(c.toast.margin),
                        |c, v| c.toast.margin = from_field(v),
                    ),
                ))
                .item(SettingItem::new(
                    "上沿留白",
                    number_field(
                        center,
                        number_options(0.0, 64.0, 1.0),
                        |c| to_field(c.toast.corner_inset),
                        |c, v| c.toast.corner_inset = from_field(v),
                    ),
                ))
                .item(SettingItem::new(
                    "阴影余量",
                    number_field(
                        center,
                        number_options(0.0, 64.0, 1.0),
                        |c| to_field(c.toast.shadow_pad),
                        |c, v| c.toast.shadow_pad = from_field(v),
                    ),
                )),
        )
        .group(SettingGroup::new().title("内容").item(SettingItem::new(
            "正文最大行数",
            number_field(
                center,
                number_options(1.0, 20.0, 1.0),
                |c| c.toast.body_max_lines as f64,
                |c, v| c.toast.body_max_lines = v.round() as usize,
            ),
        )))
}

fn timing_page(center: &Entity<NotificationCenter>) -> SettingPage {
    SettingPage::new("计时").icon(IconName::Timer).group(
        SettingGroup::new()
            .title("保持")
            .item(
                SettingItem::new(
                    "动作保持时长",
                    number_field(
                        center,
                        number_options(0.0, 86_400.0, 30.0),
                        |c| c.timing.action_hold_seconds,
                        |c, v| c.timing.action_hold_seconds = v,
                    ),
                )
                .description("带按钮的通知没人理时，倒计时先挂起多久"),
            )
            .item(
                SettingItem::new(
                    "critical 静默倒计时",
                    number_field(
                        center,
                        number_options(0.0, 86_400.0, 30.0),
                        |c| c.timing.critical_idle_seconds,
                        |c, v| c.timing.critical_idle_seconds = v,
                    ),
                )
                .description("critical 老化降级后，按住不动多久才真正走"),
            )
            .item(
                SettingItem::new(
                    "critical 稍后提醒",
                    number_field(
                        center,
                        number_options(0.0, 86_400.0, 30.0),
                        |c| c.timing.critical_snooze_seconds,
                        |c, v| c.timing.critical_snooze_seconds = v,
                    ),
                )
                .description("稍后提醒的间隔"),
            ),
    )
}

fn appearance_page(center: &Entity<NotificationCenter>) -> SettingPage {
    let mut page = SettingPage::new("外观").icon(IconName::Palette).group(
        SettingGroup::new()
            .title("主题")
            .item(SettingItem::new(
                "明暗模式",
                dropdown_field(
                    center,
                    appearance_options(),
                    |c| c.theme.mode.as_str().to_owned(),
                    |c, v| {
                        if let Some(mode) = ThemeAppearance::parse(&v) {
                            c.theme.mode = mode;
                        }
                    },
                ),
            ))
            .item(SettingItem::new("字体", font_family_field(center)))
            .item(SettingItem::new(
                "字号",
                theme_number_field(
                    center,
                    number_options(10.0, 32.0, 1.0),
                    |t| t.font_size,
                    |t, v| t.font_size = Some(v),
                    |cx| f32::from(cx.theme().font_size),
                ),
            ))
            .item(SettingItem::new(
                "圆角",
                theme_number_field(
                    center,
                    number_options(0.0, 32.0, 1.0),
                    |t| t.radius,
                    |t, v| t.radius = Some(v),
                    |cx| f32::from(cx.theme().radius),
                ),
            ))
            .item(SettingItem::new(
                "通知卡片圆角",
                theme_number_field(
                    center,
                    number_options(0.0, 48.0, 1.0),
                    |t| t.radius_lg,
                    |t, v| t.radius_lg = Some(v),
                    |cx| f32::from(cx.theme().radius_lg),
                ),
            )),
    );

    page = page.group(
        SettingGroup::new()
            .title("配色")
            .description("留空表示沿用组件库默认；非法颜色不会写进文件")
            .item(color_item(
                center,
                "背景色",
                |c| c.background.clone(),
                |c, v| c.background = v,
            ))
            .item(color_item(
                center,
                "前景色",
                |c| c.foreground.clone(),
                |c, v| c.foreground = v,
            ))
            .item(color_item(
                center,
                "主色",
                |c| c.primary.clone(),
                |c, v| c.primary = v,
            ))
            .item(color_item(
                center,
                "主色前景",
                |c| c.primary_foreground.clone(),
                |c, v| c.primary_foreground = v,
            ))
            .item(color_item(
                center,
                "浮层色",
                |c| c.popover.clone(),
                |c, v| c.popover = v,
            ))
            .item(color_item(
                center,
                "浮层前景",
                |c| c.popover_foreground.clone(),
                |c, v| c.popover_foreground = v,
            ))
            .item(color_item(
                center,
                "弱化色",
                |c| c.muted.clone(),
                |c, v| c.muted = v,
            ))
            .item(color_item(
                center,
                "弱化前景",
                |c| c.muted_foreground.clone(),
                |c, v| c.muted_foreground = v,
            ))
            .item(color_item(
                center,
                "边框色",
                |c| c.border.clone(),
                |c, v| c.border = v,
            ))
            .item(color_item(
                center,
                "危险色",
                |c| c.danger.clone(),
                |c, v| c.danger = v,
            ))
            .item(color_item(
                center,
                "危险前景",
                |c| c.danger_foreground.clone(),
                |c, v| c.danger_foreground = v,
            ))
            .item(color_item(
                center,
                "信息色",
                |c| c.info.clone(),
                |c, v| c.info = v,
            ))
            .item(color_item(
                center,
                "信息前景",
                |c| c.info_foreground.clone(),
                |c, v| c.info_foreground = v,
            ))
            .item(color_item(
                center,
                "成功色",
                |c| c.success.clone(),
                |c, v| c.success = v,
            ))
            .item(color_item(
                center,
                "成功前景",
                |c| c.success_foreground.clone(),
                |c, v| c.success_foreground = v,
            ))
            .item(color_item(
                center,
                "警告色",
                |c| c.warning.clone(),
                |c, v| c.warning = v,
            ))
            .item(color_item(
                center,
                "警告前景",
                |c| c.warning_foreground.clone(),
                |c, v| c.warning_foreground = v,
            )),
    );

    page
}

fn api_page(center: &Entity<NotificationCenter>) -> SettingPage {
    SettingPage::new("接口")
        .icon(IconName::Settings)
        .group(
            SettingGroup::new()
                .title("本地接口")
                .description("监听器在启动时绑定；改完这几项要重启应用才生效")
                .item(SettingItem::render(|_, _, cx| listener_status(cx)))
                .item(SettingItem::new(
                    "启用 HTTP",
                    switch_field(center, |c| c.http_enabled, |c, v| c.http_enabled = v),
                ))
                .item(
                    SettingItem::new(
                        "HTTP 端口",
                        number_field(
                            center,
                            number_options(0.0, 65_535.0, 1.0),
                            |c| c.http_port as f64,
                            |c, v| c.http_port = v.round() as u16,
                        ),
                    )
                    .description("0 表示由系统分配一个空闲端口"),
                )
                .item(SettingItem::new(
                    "启用 Unix socket",
                    switch_field(center, |c| c.socket_enabled, |c, v| c.socket_enabled = v),
                )),
        )
        .group(
            SettingGroup::new()
                .title("历史面板")
                .item(SettingItem::new(
                    "窗口宽度",
                    number_field(
                        center,
                        number_options(280.0, 1600.0, 1.0),
                        |c| to_field(c.history_window.width),
                        |c, v| c.history_window.width = from_field(v),
                    ),
                ))
                .item(SettingItem::new(
                    "窗口高度",
                    number_field(
                        center,
                        number_options(240.0, 1600.0, 1.0),
                        |c| to_field(c.history_window.height),
                        |c, v| c.history_window.height = from_field(v),
                    ),
                )),
        )
}

// ── 字段 ──────────────────────────────────────────────────────────────────

/// 监听器的实际状态。监听在启动时就绑好了，运行期不会再变，所以直接读
/// `api` 的全局快照：绑不上的原因、实际端口与 socket 路径都摆出来——
/// 「没监听」和「监听在别处」不能看起来一样。
fn listener_status(cx: &App) -> gpui_kit::Div {
    use std::sync::atomic::Ordering::SeqCst;

    let theme = cx.theme().clone();
    let flags = crate::api::flags();
    let http_ok = flags.http.load(SeqCst);
    let socket_ok = flags.socket.load(SeqCst);
    let http_error = flags.http_error.lock().unwrap().clone();
    let socket_error = flags.socket_error.lock().unwrap().clone();
    let socket_notice = flags.socket_notice.lock().unwrap().clone();
    let port = crate::api::bound_http_port();
    let socket_path = crate::api::bound_socket_path();

    let line = |text: String, reason: Option<String>| {
        // 没监听但也没有原因 = 配置里本来就关着：不该用报错色吓人。
        let color = if reason.is_none() {
            theme.muted_foreground
        } else {
            theme.danger
        };
        v_flex()
            .gap_0p5()
            .text_xs()
            .text_color(color)
            .child(text)
            .when_some(reason, |this, reason| this.child(reason))
    };

    let http_text = match (http_ok, port) {
        (true, Some(port)) => format!("HTTP：127.0.0.1:{port} 监听中"),
        (true, None) => "HTTP：监听中".to_owned(),
        (false, _) => "HTTP：未监听".to_owned(),
    };
    let socket_text = match (socket_ok, socket_path) {
        (true, Some(path)) => format!("Unix socket：{path} 监听中"),
        (true, None) => "Unix socket：监听中".to_owned(),
        (false, _) => "Unix socket：未监听".to_owned(),
    };

    v_flex()
        .w_full()
        .gap_1()
        .py_1()
        .child(line(http_text, http_error))
        .child(line(socket_text, socket_error))
        .when_some(socket_notice, |this, notice| {
            this.child(
                div()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(format!("注意：{notice}")),
            )
        })
}

/// 一次改动：改配置 → 交给 actor（当场生效 + 防抖落盘）→ 同步窗口尺寸。
fn apply(center: &Entity<NotificationCenter>, edit: impl FnOnce(&mut Config), cx: &mut App) {
    let mut config = center.read(cx).config.clone();
    edit(&mut config);
    center.update(cx, |center, cx| center.set_config(config, cx));
    crate::sync_window_config(cx);
}

fn switch_field(
    center: &Entity<NotificationCenter>,
    get: fn(&Config) -> bool,
    set: fn(&mut Config, bool),
) -> SettingField<bool> {
    let reader = center.clone();
    let writer = center.clone();
    SettingField::switch(
        move |cx: &App| get(&reader.read(cx).config),
        move |value: bool, cx: &mut App| apply(&writer, |config| set(config, value), cx),
    )
}

fn number_field(
    center: &Entity<NotificationCenter>,
    options: NumberFieldOptions,
    get: fn(&Config) -> f64,
    set: fn(&mut Config, f64),
) -> SettingField<f64> {
    let reader = center.clone();
    let writer = center.clone();
    SettingField::number_input(
        options,
        move |cx: &App| get(&reader.read(cx).config),
        move |value: f64, cx: &mut App| apply(&writer, |config| set(config, value), cx),
    )
}

fn dropdown_field(
    center: &Entity<NotificationCenter>,
    options: Vec<(SharedString, SharedString)>,
    get: fn(&Config) -> String,
    set: fn(&mut Config, String),
) -> SettingField<SharedString> {
    let reader = center.clone();
    let writer = center.clone();
    SettingField::dropdown(
        options,
        move |cx: &App| SharedString::from(get(&reader.read(cx).config)),
        move |value: SharedString, cx: &mut App| {
            apply(&writer, |config| set(config, value.to_string()), cx)
        },
    )
}

/// 主题里的可选数字：没设置时显示当前生效的值（组件库默认）。
/// 改过之后写进文件；没碰过就一直是 `None`。
fn theme_number_field(
    center: &Entity<NotificationCenter>,
    options: NumberFieldOptions,
    get: fn(&ThemeSettings) -> Option<f32>,
    set: fn(&mut ThemeSettings, f32),
    effective: fn(&App) -> f32,
) -> SettingField<f64> {
    let reader = center.clone();
    let writer = center.clone();
    SettingField::number_input(
        options,
        move |cx: &App| {
            let configured = get(&reader.read(cx).config.theme).map(to_field);
            configured.unwrap_or_else(|| f64::from(effective(cx)))
        },
        move |value: f64, cx: &mut App| {
            apply(
                &writer,
                |config| set(&mut config.theme, from_field(value)),
                cx,
            )
        },
    )
}

fn font_family_field(center: &Entity<NotificationCenter>) -> SettingField<SharedString> {
    let reader = center.clone();
    let writer = center.clone();
    SettingField::input(
        move |cx: &App| {
            SharedString::from(
                reader
                    .read(cx)
                    .config
                    .theme
                    .font_family
                    .clone()
                    .unwrap_or_default(),
            )
        },
        move |value: SharedString, cx: &mut App| {
            let text = value.trim().to_owned();
            apply(
                &writer,
                |config| {
                    config.theme.font_family = if text.is_empty() {
                        None
                    } else {
                        Some(text.clone())
                    };
                },
                cx,
            );
        },
    )
}

/// 颜色项：留空 = 沿用组件库默认。非法颜色不进文件——主题层本来也会忽略它。
fn color_item(
    center: &Entity<NotificationCenter>,
    title: &str,
    get: fn(&ThemeColors) -> Option<String>,
    set: fn(&mut ThemeColors, Option<String>),
) -> SettingItem {
    let reader = center.clone();
    let writer = center.clone();
    SettingItem::new(
        title,
        SettingField::input(
            move |cx: &App| {
                SharedString::from(get(&reader.read(cx).config.theme.colors).unwrap_or_default())
            },
            move |value: SharedString, cx: &mut App| {
                let text = value.trim().to_owned();
                if !text.is_empty() && gpui_kit::component::try_parse_color(&text).is_err() {
                    return;
                }
                let slot = if text.is_empty() { None } else { Some(text) };
                apply(
                    &writer,
                    |config| set(&mut config.theme.colors, slot.clone()),
                    cx,
                );
            },
        ),
    )
}

// ── 选项与换算 ────────────────────────────────────────────────────────────

fn number_options(min: f64, max: f64, step: f64) -> NumberFieldOptions {
    NumberFieldOptions { min, max, step }
}

fn position_options() -> Vec<(SharedString, SharedString)> {
    [
        (ToastPosition::TopRight, "右上"),
        (ToastPosition::TopCenter, "顶部居中"),
        (ToastPosition::TopLeft, "左上"),
        (ToastPosition::BottomRight, "右下"),
        (ToastPosition::BottomLeft, "左下"),
        (ToastPosition::BottomCenter, "底部居中"),
    ]
    .into_iter()
    .map(|(position, label)| (position.as_str().into(), label.into()))
    .collect()
}

fn system_mode_options() -> Vec<(SharedString, SharedString)> {
    [
        (SystemNotificationMode::Off, "不镜像"),
        (SystemNotificationMode::WhenHidden, "只在没上屏时"),
        (SystemNotificationMode::Always, "每条都发"),
    ]
    .into_iter()
    .map(|(mode, label)| (mode.as_str().into(), label.into()))
    .collect()
}

fn appearance_options() -> Vec<(SharedString, SharedString)> {
    [
        (ThemeAppearance::System, "跟随系统"),
        (ThemeAppearance::Light, "浅色"),
        (ThemeAppearance::Dark, "深色"),
    ]
    .into_iter()
    .map(|(mode, label)| (mode.as_str().into(), label.into()))
    .collect()
}

/// f32 → 面板里的数字：留两位小数，别把 0.1 显示成 0.10000000149011612。
fn to_field(value: f32) -> f64 {
    (value as f64 * 100.0).round() / 100.0
}

/// 面板里的数字 → f32。
fn from_field(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    // 父模块 glob 了 gpui_kit，`#[test]` 会被 gpui 的 test 宏遮蔽（它会再吐出一个
    // 不带路径的 `#[test]`，无限递归）；显式把 prelude 的那个请回来。
    #[allow(unused_imports)]
    use ::core::prelude::v1::test;

    #[test]
    fn field_conversions_round_trip() {
        assert_eq!(to_field(382.0), 382.0);
        assert_eq!(to_field(0.1), 0.1, "别把 0.1 显示成一串浮点噪声");
        assert_eq!(from_field(to_field(12.5)), 12.5);
        assert_eq!(from_field(to_field(16.0)), 16.0);
    }

    #[test]
    fn option_lists_carry_wire_names() {
        let positions = position_options();
        assert_eq!(positions.len(), 6);
        assert_eq!(positions[0].0, "topRight");
        assert_eq!(system_mode_options()[1].0, "whenHidden");
        assert_eq!(appearance_options()[0].0, "system");
    }

    /// 面板的验收口径：设置文件里的值要显示出来，改了要写回去。
    #[gpui_kit::test]
    fn panel_reads_the_file_and_writes_changes_back(cx: &mut TestAppContext) {
        use crate::center::NotificationCenter;
        use crate::history_store::NotificationHistoryStore;
        use crate::hub::Hub;

        let dir = std::env::temp_dir().join(format!("nc-panel-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        // 先放一份设置文件：critical 不老化。
        let seed = Config {
            age_out_criticals: false,
            ..Config::default()
        };
        seed.save_to(&settings_path).unwrap();
        let config = Config::load_from(&settings_path);
        assert!(!config.age_out_criticals, "设置文件要先被读进来");

        cx.update(gpui_kit::init);
        let store = NotificationHistoryStore::new(dir.join("history.json"));
        let center = cx.update(|cx| {
            cx.new(|cx| {
                NotificationCenter::new(
                    cx,
                    config,
                    std::sync::Arc::new(Hub::new()),
                    store,
                    settings_path.clone(),
                )
            })
        });
        let for_window = center.clone();
        let (handle, _) = cx.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(0.), px(0.)),
                        size: size(px(900.), px(700.)),
                    })),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| SettingsView::new(for_window.clone(), window, cx)),
            )
            .expect("open settings window")
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("check").checked(),
                Some(false),
                "面板要按设置文件显示，而不是按默认值"
            );
            window.click("check", cx);
        })
        .expect("settings window closed");

        cx.update(|cx| {
            assert!(
                center.read(cx).config.age_out_criticals,
                "点一下开关，配置当场就变"
            );
        });
        // 防抖 300ms 之后落盘。
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();

        let saved = Config::load_from(&settings_path);
        assert!(saved.age_out_criticals, "改动要写回设置文件");
        std::fs::remove_dir_all(dir).ok();
    }
}
