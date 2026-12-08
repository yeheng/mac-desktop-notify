//! 设置面板：改配置、落盘。
//!
//! 面板是配置的**唯一写入口**：每个字段的改动都交给 actor
//! （`NotificationCenter::set_config`），actor 当场生效（主题、计时、横幅
//! 几何）并防抖后写回 `settings.json`。面板自己不存配置——它读 actor 的
//! `config`，所以面板显示的永远是运行时真正在用的那份。
//!
//! 没碰过的字段不进文件：`Option` 字段保持 `None`，主题覆盖仍由组件库的
//! 默认值兜底；面板只显示生效值，不擅自把默认值写死进文件。
//! 字体从本机字体列表里选，颜色用色盘选。两项都有「跟随默认」，选它等于写回 `None`。

use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Colorize as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        color_picker::{ColorPickerEvent, ColorPickerState, ColorSelect},
        h_flex,
        setting::{
            NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage, Settings,
            SettingsState,
        },
        try_parse_color, v_flex,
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
    /// 本机字体族，打开面板时列一次。当前配置里有、列表里没有的名字另行补上。
    font_names: Vec<String>,
    /// 与 [`COLOR_FIELDS`] 对齐。色盘状态放在视图上，翻页和重绘都不丢。
    color_pickers: Vec<Entity<ColorPickerState>>,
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
        let font_names = cx.text_system().all_font_names();
        let mut subscriptions = vec![observe, appearance];
        let mut color_pickers = Vec::with_capacity(COLOR_FIELDS.len());
        for field in COLOR_FIELDS {
            let parsed = {
                let raw = (field.get)(&center.read(cx).config.theme.colors);
                raw.as_deref().and_then(|text| try_parse_color(text).ok())
            };
            let picker = cx.new(|cx| {
                let picker = ColorPickerState::new(window, cx);
                match parsed {
                    Some(color) => picker.default_value(color),
                    None => picker,
                }
            });
            let writer = center.clone();
            let get = field.get;
            let set = field.set;
            subscriptions.push(
                cx.subscribe(&picker, move |_, _, event: &ColorPickerEvent, cx| {
                    let ColorPickerEvent::Change(color) = event;
                    assign_color(&writer, get, set, color.map(|color| color.to_hex()), cx);
                }),
            );
            color_pickers.push(picker);
        }
        Self {
            center,
            state,
            font_names,
            color_pickers,
            _subscriptions: subscriptions,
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
                        .page(appearance_page(
                            &center,
                            &self.font_names,
                            &self.color_pickers,
                            cx,
                        ))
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

fn appearance_page(
    center: &Entity<NotificationCenter>,
    font_names: &[String],
    color_pickers: &[Entity<ColorPickerState>],
    cx: &App,
) -> SettingPage {
    let current_font = center.read(cx).config.theme.font_family.clone();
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
            .item(
                SettingItem::new(
                    "字体",
                    font_family_field(center, font_names, current_font.as_deref()),
                )
                .description("从本机已安装的字体里选。跟随默认用组件库的字体"),
            )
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

    let mut colors = SettingGroup::new()
        .title("配色")
        .description("不选则沿用组件库默认。每一项的「默认」只清掉这一项");
    for (field, picker) in COLOR_FIELDS.iter().zip(color_pickers.iter()) {
        colors = colors.item(color_item(center, field, picker));
    }
    page = page.group(colors);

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

fn font_family_field(
    center: &Entity<NotificationCenter>,
    font_names: &[String],
    current: Option<&str>,
) -> SettingField<SharedString> {
    let reader = center.clone();
    let writer = center.clone();
    SettingField::scrollable_dropdown(
        font_menu_options(font_names, current),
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
            let family = font_family_from_choice(&value);
            if writer.read(cx).config.theme.font_family == family {
                return;
            }
            apply(
                &writer,
                |config| config.theme.font_family = family.clone(),
                cx,
            );
        },
    )
    .default_value(SharedString::from(""))
}

/// 色盘一项。没选过是「跟随默认」；选中写 `#RRGGBB`（半透明带 alpha）。
/// 恢复默认清掉覆盖，不把组件库当前色写进文件。
fn color_item(
    center: &Entity<NotificationCenter>,
    field: &ColorField,
    picker: &Entity<ColorPickerState>,
) -> SettingItem {
    let title = field.title;
    let get = field.get;
    let set = field.set;
    let picker_render = picker.clone();
    let picker_reset = picker.clone();
    let center_dirty = center.clone();
    let center_page_dirty = center.clone();
    let center_page_reset = center.clone();
    SettingItem::new(
        title,
        SettingField::render(move |_options, _window, cx| {
            let dirty = get(&center_dirty.read(cx).config.theme.colors).is_some();
            let picker_click = picker_render.clone();
            let center_click = center_dirty.clone();
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    ColorSelect::new(&picker_render)
                        .placeholder("跟随默认")
                        .accessibility_label(title)
                        .w(px(220.)),
                )
                .when(dirty, |row| {
                    row.child(
                        Button::new(SharedString::from(format!("color-reset-{title}")))
                            .label("默认")
                            .ghost()
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                reset_color(&picker_click, &center_click, get, set, window, cx);
                            }),
                    )
                })
        })
        .on_reset(
            move |cx| get(&center_page_dirty.read(cx).config.theme.colors).is_some(),
            move |window, cx| reset_color(&picker_reset, &center_page_reset, get, set, window, cx),
        ),
    )
}

struct ColorField {
    title: &'static str,
    get: fn(&ThemeColors) -> Option<String>,
    set: fn(&mut ThemeColors, Option<String>),
}

const COLOR_FIELDS: &[ColorField] = &[
    ColorField {
        title: "背景色",
        get: |colors| colors.background.clone(),
        set: |colors, value| colors.background = value,
    },
    ColorField {
        title: "前景色",
        get: |colors| colors.foreground.clone(),
        set: |colors, value| colors.foreground = value,
    },
    ColorField {
        title: "主色",
        get: |colors| colors.primary.clone(),
        set: |colors, value| colors.primary = value,
    },
    ColorField {
        title: "主色前景",
        get: |colors| colors.primary_foreground.clone(),
        set: |colors, value| colors.primary_foreground = value,
    },
    ColorField {
        title: "浮层色",
        get: |colors| colors.popover.clone(),
        set: |colors, value| colors.popover = value,
    },
    ColorField {
        title: "浮层前景",
        get: |colors| colors.popover_foreground.clone(),
        set: |colors, value| colors.popover_foreground = value,
    },
    ColorField {
        title: "弱化色",
        get: |colors| colors.muted.clone(),
        set: |colors, value| colors.muted = value,
    },
    ColorField {
        title: "弱化前景",
        get: |colors| colors.muted_foreground.clone(),
        set: |colors, value| colors.muted_foreground = value,
    },
    ColorField {
        title: "边框色",
        get: |colors| colors.border.clone(),
        set: |colors, value| colors.border = value,
    },
    ColorField {
        title: "危险色",
        get: |colors| colors.danger.clone(),
        set: |colors, value| colors.danger = value,
    },
    ColorField {
        title: "危险前景",
        get: |colors| colors.danger_foreground.clone(),
        set: |colors, value| colors.danger_foreground = value,
    },
    ColorField {
        title: "信息色",
        get: |colors| colors.info.clone(),
        set: |colors, value| colors.info = value,
    },
    ColorField {
        title: "信息前景",
        get: |colors| colors.info_foreground.clone(),
        set: |colors, value| colors.info_foreground = value,
    },
    ColorField {
        title: "成功色",
        get: |colors| colors.success.clone(),
        set: |colors, value| colors.success = value,
    },
    ColorField {
        title: "成功前景",
        get: |colors| colors.success_foreground.clone(),
        set: |colors, value| colors.success_foreground = value,
    },
    ColorField {
        title: "警告色",
        get: |colors| colors.warning.clone(),
        set: |colors, value| colors.warning = value,
    },
    ColorField {
        title: "警告前景",
        get: |colors| colors.warning_foreground.clone(),
        set: |colors, value| colors.warning_foreground = value,
    },
];

/// 第一项是跟随默认。当前字体不在本机列表里时补进去，避免打开面板把已存的名字弄丢。
fn font_menu_options(names: &[String], current: Option<&str>) -> Vec<(SharedString, SharedString)> {
    let current = current.map(str::trim).filter(|name| !name.is_empty());
    let mut merged: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| !name.is_empty())
        .collect();
    if let Some(name) = current
        && !merged.iter().any(|have| *have == name)
    {
        merged.push(name);
        merged.sort_unstable();
    }
    let mut options = Vec::with_capacity(merged.len() + 1);
    options.push((SharedString::from(""), SharedString::from("跟随默认")));
    for name in merged {
        let name = SharedString::from(name);
        options.push((name.clone(), name));
    }
    options
}

fn font_family_from_choice(value: &str) -> Option<String> {
    let text = value.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_owned())
    }
}

fn assign_color(
    center: &Entity<NotificationCenter>,
    get: fn(&ThemeColors) -> Option<String>,
    set: fn(&mut ThemeColors, Option<String>),
    next: Option<String>,
    cx: &mut App,
) {
    if get(&center.read(cx).config.theme.colors) == next {
        return;
    }
    apply(center, |config| set(&mut config.theme.colors, next), cx);
}

fn reset_color(
    picker: &Entity<ColorPickerState>,
    center: &Entity<NotificationCenter>,
    get: fn(&ThemeColors) -> Option<String>,
    set: fn(&mut ThemeColors, Option<String>),
    window: &mut Window,
    cx: &mut App,
) {
    picker.update(cx, |state, cx| state.clear_value(window, cx));
    assign_color(center, get, set, None, cx);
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
        let scripts = std::sync::Arc::new(crate::script::ScriptEngine::new(dir.join("scripts")));
        let center = cx.update(|cx| {
            cx.new(|cx| {
                NotificationCenter::new(
                    cx,
                    config,
                    std::sync::Arc::new(Hub::new()),
                    store,
                    settings_path.clone(),
                    scripts,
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

    #[test]
    fn font_menu_keeps_default_first_and_a_missing_current_name() {
        assert_eq!(font_family_from_choice(""), None);
        assert_eq!(font_family_from_choice("  "), None);
        assert_eq!(
            font_family_from_choice(" PingFang SC "),
            Some("PingFang SC".into())
        );

        let names = vec!["Arial".into(), "PingFang SC".into()];
        let options = font_menu_options(&names, None);
        assert_eq!(options[0], ("".into(), "跟随默认".into()));
        assert_eq!(options[1].0.as_ref(), "Arial");
        assert_eq!(options[2].0.as_ref(), "PingFang SC");

        let with_current = font_menu_options(&names, Some("PingFang SC"));
        assert_eq!(with_current.len(), 3, "已在列表里的字体不重复");

        let missing = font_menu_options(&names, Some(" NotARealFont "));
        assert_eq!(missing[0].1.as_ref(), "跟随默认");
        assert!(
            missing
                .iter()
                .any(|(value, _)| value.as_ref() == "NotARealFont"),
            "配置里的字体不在本机列表时也要能选到"
        );
    }

    /// 外观页在 `SettingsView::render` 里的顺序。
    const APPEARANCE_PAGE_IX: usize = 3;

    #[gpui_kit::test]
    fn font_is_chosen_from_a_menu_and_a_palette_color_is_stored(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::setting::SelectIndex;
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let dir = std::env::temp_dir().join(format!("nc-theme-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        let seed = Config {
            theme: ThemeSettings {
                font_family: Some("NotARealFont".into()),
                ..ThemeSettings::default()
            },
            ..Config::default()
        };
        seed.save_to(&settings_path).unwrap();
        let config = Config::load_from(&settings_path);

        cx.update(gpui_kit::init);
        let store = crate::history_store::NotificationHistoryStore::new(dir.join("history.json"));
        let scripts = std::sync::Arc::new(crate::script::ScriptEngine::new(dir.join("scripts")));
        let center = cx.update(|cx| {
            cx.new(|cx| {
                NotificationCenter::new(
                    cx,
                    config,
                    std::sync::Arc::new(crate::hub::Hub::new()),
                    store,
                    settings_path,
                    scripts,
                )
            })
        });
        let for_window = center.clone();
        let (handle, view) = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds {
                            origin: point(px(0.), px(0.)),
                            size: size(px(900.), px(700.)),
                        })),
                        ..Default::default()
                    },
                    cx,
                    move |window, cx| {
                        cx.new(|cx| SettingsView::new(for_window.clone(), window, cx))
                    },
                )
            })
            .expect("open settings window");

        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |settings, cx| {
                settings.state.update(cx, |state, cx| {
                    state.set_selected_index(
                        SelectIndex {
                            page_ix: APPEARANCE_PAGE_IX,
                            group_ix: None,
                        },
                        cx,
                    );
                });
            });
            window.render_frame(cx);
            assert_eq!(
                window.find_by_label("字体: NotARealFont").label(),
                Some("字体: NotARealFont"),
                "字体是下拉选择，显示当前字体名，不是一个空输入框"
            );

            let picker = view.read(cx).color_pickers[COLOR_FIELDS
                .iter()
                .position(|field| field.title == "主色")
                .unwrap()]
            .clone();
            picker.update(cx, |state, cx| {
                state.select_color(hsla(0., 1., 0.5, 1.), window, cx);
            });
        })
        .expect("settings window closed");

        cx.update(|cx| {
            assert_eq!(
                center.read(cx).config.theme.colors.primary.as_deref(),
                Some("#FF0000"),
                "选中的颜色要写成色盘的十六进制"
            );
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("color-reset-主色", cx);
        })
        .expect("settings window closed");

        cx.update(|cx| {
            assert!(
                center.read(cx).config.theme.colors.primary.is_none(),
                "恢复默认清掉覆盖，不把组件库的色写进文件"
            );
            assert_eq!(
                center.read(cx).config.theme.font_family.as_deref(),
                Some("NotARealFont"),
                "清颜色不动字体"
            );
        });
        std::fs::remove_dir_all(dir).ok();
    }
}
