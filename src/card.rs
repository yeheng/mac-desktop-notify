//! 横幅文案与卡片交互组件。
//!

use gpui_kit::{
    assets::IconName,
    base::ObservedElement,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, Theme,
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

use crate::center::{Command, NotificationCenter};
use crate::model::{
    ActionKind, ActionOption, ActionResolution, ActionStyle, CardPayload, DeliveryState,
    NotificationAction, StatusLine, Urgency,
};

// 横幅的边框、内边距与各文本块的固定行高（逻辑像素）。
const BANNER_PADDING: f32 = 14.0;
const BANNER_GAP: f32 = 6.0;
const CONTROL_WIDTH: f32 = 36.0;
const CONTROL_HEIGHT: f32 = 24.0;
const CONTROLS_WIDTH: f32 = CONTROL_WIDTH * 2.0 + 4.0;
const TITLE_LINE: f32 = 22.0;
const META_LINE: f32 = 15.0;
const BODY_LINE: f32 = 20.0;
/// 批注输入行。只在草稿打开时加上。
const COMMENT_ROW: f32 = 40.0;
/// 动作按钮行（1~3 个按钮横排，全部走 content 槽）。
pub const ACTION_ROW: f32 = 40.0;
/// 进度条和上方间距，状态文字共用底行。
pub const ISLAND_ROW: f32 = 10.0;
/// 失败诊断卡的重试行。
const SYSTEM_ROW: f32 = 34.0;
/// 菜单项的行高（组件库 popup-menu 的实测值）。
pub const MENU_ITEM_HEIGHT: f32 = 26.0;
/// 菜单的上下内边距。
pub const MENU_PADDING: f32 = 10.0;
/// 菜单与卡片之间的余量。
pub const MENU_MARGIN: f32 = 24.0;

/// 正文的一块：围栏代码块（各行原样），或去掉 Markdown 记号的文字（一行一项）。
/// 代码块按行存而不是拼成一个字符串：空行、末尾换行在 join/split 之间会走样。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyBlock {
    Code(Vec<String>),
    Text(Vec<String>),
}

/// 把 Markdown 正文切成块：围栏代码块原样成块（围栏行自己和语言标注不进
/// 内容）；其余行去掉标题井号和强调符号，列表符号保留（它承载语义）。
/// 横幅的 [`plain_text`] 和历史面板的展开视图共用这一份解析。
pub fn body_blocks(markdown: &str) -> Vec<BodyBlock> {
    let mut blocks: Vec<BodyBlock> = Vec::new();
    let mut text: Vec<String> = Vec::new();
    let mut code: Option<Vec<String>> = None;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            if let Some(lines) = code.take() {
                blocks.push(BodyBlock::Code(lines));
            } else {
                flush_text(&mut text, &mut blocks);
                code = Some(Vec::new());
            }
            continue;
        }
        match &mut code {
            Some(lines) => lines.push(line.to_owned()),
            None => text.push(plain_line(line)),
        }
    }
    if let Some(lines) = code {
        blocks.push(BodyBlock::Code(lines));
    }
    flush_text(&mut text, &mut blocks);
    blocks
}

fn flush_text(text: &mut Vec<String>, blocks: &mut Vec<BodyBlock>) {
    if !text.is_empty() {
        blocks.push(BodyBlock::Text(std::mem::take(text)));
    }
}

fn plain_line(line: &str) -> String {
    line.trim_start()
        .trim_start_matches('#')
        .trim_start()
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
        .replace("~~", "")
}

/// Markdown → 纯文本的最小降级：各块按行拼起来，代码块保留原文。
pub fn plain_text(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    for block in body_blocks(markdown) {
        match block {
            BodyBlock::Code(lines) => {
                for line in lines {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
            BodyBlock::Text(lines) => {
                for line in lines {
                    let mut line = line;
                    if line.len() > 240
                        && let Some((end, _)) = line.grapheme_indices(true).nth(240)
                    {
                        line.truncate(end);
                        line.push('…');
                    }
                    out.push_str(&line);
                    out.push('\n');
                }
            }
        }
    }
    out.trim_end().to_owned()
}

#[derive(Clone, Debug)]
pub struct ToastCopy {
    pub title: SharedString,
    pub context: SharedString,
    pub body: SharedString,
}

pub fn toast_copy(item: &CardPayload) -> ToastCopy {
    let source = item.source.as_deref().or_else(|| item.grouping_key());
    let title = item.title.trim();
    let display_title = if title.is_empty() {
        source.unwrap_or("通知")
    } else {
        title
    };
    let mut context = Vec::new();
    if item.urgency == Urgency::Critical {
        context.push("需处理".to_owned());
    }
    if let Some(source) = source.filter(|s| *s != display_title) {
        context.push(source.to_owned());
    }
    if let Some(state) = item.task_state {
        context.push(state.label().into());
    }
    if item.occurrences > 1 {
        context.push(format!("更新 {} 次", item.occurrences - 1));
    }
    if let Some(status) = &item.island {
        let mut text = status.text.as_deref().unwrap_or_default().trim();
        if let Some(progress) = status.progress {
            let percent = format!("{:.0}%", progress * 100.);
            if let Some(prefix) = text.strip_suffix(&percent)
                && !prefix.ends_with(|c: char| c.is_ascii_digit() || c == '.')
            {
                text = prefix.trim_end_matches([' ', '·']);
            }
        }
        if !text.is_empty() && text != display_title && !context.iter().any(|s| s == text) {
            context.push(text.to_owned());
        }
    }
    ToastCopy {
        title: display_title.to_owned().into(),
        context: context.join(" · ").into(),
        body: plain_text(&item.body_markdown).into(),
    }
}

/// Leave room for a short source and a three-digit percentage beside the controls.
pub(crate) const MIN_INLINE_FOOTER: f32 = CONTROLS_WIDTH + 124.;

/// 顶部横幅窗口在首次布局前的高度估算。
pub fn toast_card_height(
    copy: &ToastCopy,
    width: f32,
    body_max_lines: usize,
    action_rows: usize,
    commenting: bool,
    has_progress: bool,
    system_rows: usize,
) -> f32 {
    // 最深一层会比窗口窄 10%。
    let inner = (width * 0.90 - 2.0 * BANNER_PADDING - 2.0).max(1.0);
    let title_height = TITLE_LINE * banner_lines(&copy.title, inner, 2).max(1) as f32;
    let mut height = 2.0 * BANNER_PADDING + 2.0 + title_height + BANNER_GAP + CONTROL_HEIGHT;
    if !copy.body.is_empty() {
        height += BANNER_GAP + BODY_LINE * banner_lines(&copy.body, inner, body_max_lines) as f32;
    }
    if has_progress {
        height += ISLAND_ROW;
    }
    if commenting {
        height += COMMENT_ROW;
    } else {
        height += action_rows as f32 * ACTION_ROW;
    }
    height += SYSTEM_ROW * system_rows as f32;
    height
}

pub fn action_row_width(card_width: f32) -> f32 {
    (card_width * 0.90 - 2.0 * BANNER_PADDING - 2.0).max(80.0)
}

pub(crate) fn body_overflows(text: &str, width: f32, limit: usize) -> bool {
    banner_lines(text, width, limit + 1) > limit
}

fn banner_lines(text: &str, width: f32, limit: usize) -> usize {
    text.lines()
        .map(|line| {
            let length: f32 = line
                .graphemes(true)
                .map(|ch| {
                    if ch.is_ascii() {
                        NARROW_CHAR
                    } else {
                        WIDE_CHAR
                    }
                })
                .sum();
            ((length / width.max(1.0)).ceil() as usize).max(1)
        })
        .sum::<usize>()
        .min(limit)
}

use crate::config::{ToastSettings, ToastStyle};

#[derive(Clone, Copy)]
pub(crate) struct BannerStyle {
    inner_width: f32,
    pub background: Hsla,
    pub border: Hsla,
    pub ink: Hsla,
    pub secondary: Hsla,
    pub accent: Hsla,
    pub radius: f32,
    pub size: f32,
    pub padding: f32,
    pub opacity: f32,
    pub kind: ToastStyle,
}

impl BannerStyle {
    pub fn text_width(&self) -> f32 {
        (self.inner_width * WIDE_CHAR / self.size).max(1.)
    }
    pub fn omitted(&self, item: &CardPayload, settings: &ToastSettings) -> bool {
        body_overflows(
            &plain_text(&item.body_markdown),
            self.text_width(),
            settings.body_max_lines,
        )
    }

    pub fn metrics(settings: &ToastSettings) -> (f32, f32) {
        let i = settings.style.index();
        let p = &settings.profiles[i];
        (
            p.padding.unwrap_or([14., 16., 16., 14.][i]),
            p.font_size.unwrap_or([13., 14., 14., 14.][i]),
        )
    }
    pub fn resolve(settings: &ToastSettings, theme: &Theme) -> Self {
        let kind = settings.style;
        let i = kind.index();
        let p = &settings.profiles[i];
        let (padding, size) = Self::metrics(settings);
        let dark = theme.is_dark();
        let base = match (kind, dark) {
            (ToastStyle::MacOs, false) => [0xf9f9fb, 0x1c1c1e, 0x535358, 0x175fc3],
            (ToastStyle::MacOs, true) => [0x262629, 0xf5f5f7, 0xc4c4ca, 0x82baff],
            (ToastStyle::Windows11, false) => [0xf3f3f3, 0x181818, 0x565656, 0x0067c0],
            (ToastStyle::Windows11, true) => [0x282828, 0xffffff, 0xd6d6d6, 0x60cdff],
            (ToastStyle::Windows10, false) => [0xf2f2f2, 0x111111, 0x484848, 0x0078d4],
            (ToastStyle::Windows10, true) => [0x202020, 0xffffff, 0xcccccc, 0x0078d4],
            _ => [0; 4],
        };
        let mut colors = if kind == ToastStyle::Legacy {
            [
                theme.popover,
                theme.foreground,
                theme.muted_foreground,
                theme.primary,
            ]
        } else {
            base.map(|c| Hsla::from(rgb(c)))
        };
        let overrides = if dark { &p.dark } else { &p.light };
        for (c, value) in colors.iter_mut().zip(overrides) {
            if let Some(raw) = value
                && let Ok(parsed) = gpui_kit::component::try_parse_color(raw)
            {
                *c = parsed;
            }
        }
        let [background, ink, secondary, accent] = colors;
        let opacity = p.opacity.unwrap_or([98., 96., 100., 100.][i]);
        Self {
            inner_width: settings.width - padding * 2. - 2.,
            background: background.opacity(opacity / 100.),
            border: if kind == ToastStyle::MacOs {
                ink.opacity(if dark { 0.12 } else { 0.09 })
            } else {
                theme.border
            },
            ink,
            secondary,
            accent,
            radius: p
                .radius
                .unwrap_or([18., 8., 0., f32::from(theme.radius_lg)][i]),
            size,
            padding,
            kind,
            opacity,
        }
    }
}

pub(crate) struct BannerCard<'a> {
    pub style: BannerStyle,
    pub item: &'a CardPayload,
    pub prepared: Option<&'a ToastCopy>,
    pub body_lines: usize,
    pub content: Option<AnyElement>,
    pub center: Option<&'a WeakEntity<NotificationCenter>>,
    pub countdown: Option<f32>,
    pub allow_tap: bool,
    pub full_text: bool,
    pub stack_count: usize,
    pub opacity: f32,
}

impl BannerCard<'_> {
    pub(crate) fn render(self, cx: &App) -> ObservedElement<Stateful<Div>> {
        let copy = self
            .prepared
            .cloned()
            .unwrap_or_else(|| toast_copy(self.item));
        let theme = cx.theme();
        let id = self.item.id;
        let style = self.style;
        let mac = style.kind == ToastStyle::MacOs;
        let critical = self.item.urgency == Urgency::Critical;
        let tint = if critical && mac {
            rgb(if theme.is_dark() { 0xffc47c } else { 0x894500 }).into()
        } else if critical {
            theme.danger
        } else {
            style.secondary
        };
        let mut menu = None;
        let mut controls = h_flex().gap_1().w(px(CONTROLS_WIDTH)).flex_shrink_0();
        if let Some(center) = self.center {
            let weak = center.clone();
            controls = controls
                .child(
                    Button::new(SharedString::from(format!("toast-manage-{id}")))
                        .xsmall()
                        .ghost()
                        .w(px(CONTROL_WIDTH))
                        .h(px(CONTROL_HEIGHT))
                        .label("更多")
                        .text_color(style.secondary)
                        .accessibility_label("管理通知")
                        .tooltip("管理通知")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let _ = weak.update(cx, |c, cx| c.toggle_toast_menu(id, cx));
                        }),
                )
                .child(banner_control(id, center, false).text_color(style.secondary));
            if let Some(actor) = center.upgrade()
                && actor.read(cx).toast_menu == Some(id)
            {
                menu = Some(actor.read(cx).management(self.item, center, cx));
            }
        } else {
            controls = controls
                .text_color(style.secondary)
                .justify_around()
                .h(px(CONTROL_HEIGHT))
                .text_xs()
                .items_center()
                .child("更多")
                .child("关闭");
        }
        let progress = self.item.island.as_ref().and_then(|status| status.progress);
        let has_detail = !copy.context.is_empty() || progress.is_some();
        let meta = div()
            .line_height(px(META_LINE))
            .text_xs()
            .font_medium()
            .text_color(tint)
            .truncate()
            .child(copy.context);
        let title_size = style.size + if mac { 1. } else { 2. };
        let title_width = style.inner_width * WIDE_CHAR / title_size;
        let full_text = self.full_text
            || (mac && self.allow_tap && body_overflows(&copy.title, title_width, 2));
        let title = div()
            .text_size(px(title_size))
            .line_height(px(title_size * 1.38))
            .font_semibold()
            .line_clamp(2)
            .text_ellipsis()
            .child(copy.title);
        let body = (!copy.body.is_empty()).then(|| {
            let line = style.size * 1.46;
            let excerpt = match copy.body.split_once('\n') {
                Some((first, _)) if self.body_lines == 1 => format!("{first}…").into(),
                _ => copy.body,
            };
            div()
                .text_size(px(style.size))
                .line_height(px(line))
                .text_color(style.secondary)
                .max_h(px(line * self.body_lines as f32))
                .line_clamp(self.body_lines)
                .text_ellipsis()
                .child(excerpt)
        });
        let summary = v_flex()
            .id(SharedString::from(format!("toast-summary-{id}")))
            .test_support()
            .gap_1()
            .when_some(self.center.filter(|_| self.allow_tap), |summary, center| {
                let center = center.clone();
                summary.cursor_pointer().on_click(move |_, window, cx| {
                    let _ = center.update(cx, |center, cx| {
                        center.request_close_banner(id, false, true, window, cx)
                    });
                })
            });
        let extra_actions = full_text
            || self.stack_count > 1
            || (has_detail && style.inner_width < MIN_INLINE_FOOTER);
        let mut controls = Some(controls);
        let footer = h_flex()
            .w_full()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().child(meta))
            .when_some(progress, |row, value| {
                row.child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(style.accent)
                        .child(format!("{:.0}%", value * 100.)),
                )
            })
            .when(!extra_actions, |row| row.children(controls.take()));

        v_flex()
            .id(if self.center.is_some() {
                "notification"
            } else {
                "notification-exit"
            })
            .test_support()
            .relative()
            .w_full()
            .gap(px(BANNER_GAP))
            .p(px(style.padding))
            .rounded(px(style.radius))
            .border_1()
            .border_color(style.border)
            .bg(style.background)
            .text_color(style.ink)
            .opacity(self.opacity)
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.18 * self.opacity.powi(3)),
                offset: point(px(0.), px(3.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
                inset: false,
            }])
            .when_some(self.center, |card, center| {
                let center = center.clone();
                card.occlude().on_aux_click(move |event, window, cx| {
                    if event.is_middle_click() {
                        let _ = center.update(cx, |center, cx| {
                            center.request_close_banner(id, false, false, window, cx)
                        });
                    }
                })
            })
            .child(summary.child(title).children(body))
            .when(has_detail || !extra_actions, |card| card.child(footer))
            .when_some(progress, |card, value| {
                card.child(
                    div()
                        .w_full()
                        .h(px(4.))
                        .rounded_full()
                        .bg(style.secondary.opacity(0.16))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(value.clamp(0., 1.) as f32))
                                .rounded_full()
                                .bg(style.accent),
                        ),
                )
            })
            .children(menu)
            .children(self.content)
            .when(extra_actions, |this| {
                let count = self.stack_count;
                let weak = self.center.cloned();
                let live = weak.is_some();
                this.child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .when(count > 1, |row| {
                            row.child(
                                Button::new("toast-expand")
                                    .xsmall()
                                    .ghost()
                                    .text_color(style.accent)
                                    .label(format!("展开全部 {count} 条"))
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(weak) = &weak {
                                            let _ =
                                                weak.update(cx, |c, cx| c.set_expanded(true, cx));
                                        }
                                    }),
                            )
                        })
                        .when(full_text, |row| {
                            row.child(
                                Button::new("toast-full")
                                    .xsmall()
                                    .ghost()
                                    .text_color(style.accent)
                                    .label("查看全文")
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        if live {
                                            crate::app::show_notification_history(
                                                Some(id),
                                                window,
                                                cx,
                                            );
                                        }
                                    }),
                            )
                        })
                        .when(count > 1, |row| {
                            row.child(
                                Button::new("toast-open-history")
                                    .text_color(style.secondary)
                                    .xsmall()
                                    .ghost()
                                    .label("全部历史")
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        crate::app::show_notification_history(None, window, cx);
                                    }),
                            )
                        })
                        .children(controls.take().map(|buttons| buttons.ml_auto())),
                )
            })
            .when_some(self.countdown, |card, fraction| {
                card.child(
                    div()
                        .absolute()
                        .left(px(style.padding + 2.0))
                        .right(px(style.padding + 2.0))
                        .bottom(px(5.0))
                        .h(px(2.0))
                        .rounded_full()
                        .bg(style.secondary.opacity(0.12))
                        .child(
                            div()
                                .id("toast-countdown-fill")
                                .test_support()
                                .h_full()
                                .w(relative(fraction))
                                .rounded_full()
                                .bg(style.secondary.opacity(0.52)),
                        ),
                )
            })
    }
}

pub(crate) fn banner_control(
    card: Uuid,
    center: &WeakEntity<NotificationCenter>,
    unread: bool,
) -> Button {
    let (suffix, label) = if unread {
        ("unread", "收起并标为未读")
    } else {
        ("close", "关闭并标为已读")
    };
    let center = center.clone();
    Button::new(SharedString::from(format!("toast-{suffix}-{card}")))
        .xsmall()
        .ghost()
        .h(px(CONTROL_HEIGHT))
        .map(|button| {
            if unread {
                button.label("保留未读")
            } else {
                button.w(px(CONTROL_WIDTH)).label("关闭")
            }
        })
        .tooltip(label)
        .accessibility_label(label)
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let _ = center.update(cx, |center, cx| {
                center.request_close_banner(card, unread, false, window, cx)
            });
        })
}

/// 按钮之间的间距。
const BUTTON_GAP: f32 = 8.0;
/// small 按钮的左右内边距加边框（`px_2` × 2 + `border` × 2）。
const BUTTON_PADDING: f32 = 18.0;
/// `text_sm`（14px）下一个拉丁字符与一个 CJK 字符的大致宽度。
const NARROW_CHAR: f32 = 7.5;
const WIDE_CHAR: f32 = 14.0;

/// small 动作按钮的估算宽度。
fn button_width(action: &NotificationAction) -> f32 {
    let text: f32 = action
        .label
        .graphemes(true)
        .map(|c| if c.is_ascii() { NARROW_CHAR } else { WIDE_CHAR })
        .sum();
    text + BUTTON_PADDING
        + if action.options.is_empty() {
            0.
        } else {
            WIDE_CHAR
        }
}

/// 1~3 个动作按钮在这个行宽下折成几行。逐个往当前行里放，放不下就另起一行，
/// 与 `flex_wrap` 的排法一致。窗口高度按它算，估少了按钮会被窗口裁掉。
pub fn action_row_count(actions: &[NotificationAction], row_width: f32) -> usize {
    let mut rows = 0;
    let mut line = 0.0;
    let mut line_open = false;
    for action in actions {
        let width = button_width(action);
        let fits = line_open && line + BUTTON_GAP + width <= row_width;
        if fits {
            line += BUTTON_GAP + width;
        } else {
            rows += 1;
            line = width;
            line_open = true;
        }
    }
    rows
}

pub fn island_icon_name(raw: &str) -> Option<IconName> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "check" | "done" | "success" => Some(IconName::CircleCheck),
        "alert" | "warning" | "warn" => Some(IconName::TriangleAlert),
        "error" | "fail" | "x" => Some(IconName::CircleX),
        "info" => Some(IconName::Info),
        "bell" | "notify" => Some(IconName::Bell),
        "clock" | "timer" | "wait" => Some(IconName::Timer),
        "terminal" | "shell" | "cli" => Some(IconName::Terminal),
        "git" | "branch" | "git-branch" => Some(IconName::GitBranch),
        "loader" | "sync" | "refresh" => Some(IconName::Loader),
        "rocket" | "deploy" => Some(IconName::Rocket),
        "sparkles" | "ai" | "agent" => Some(IconName::Sparkles),
        "download" => Some(IconName::Download),
        "upload" => Some(IconName::Upload),
        _ => None,
    }
}

/// 渲染 `island` 状态行 + 真实进度条（横幅和历史面板共用）。
pub fn island_view(island: &StatusLine, theme: &Theme) -> AnyElement {
    let (accent, secondary) = (theme.primary, theme.muted_foreground);
    let pct = island
        .progress
        .map(|p| (p.clamp(0.0, 1.0) * 100.0).round() as i32);
    let text = island
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let icon_raw = island
        .icon
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut header = h_flex()
        .w_full()
        .items_center()
        .gap_1p5()
        .text_xs()
        .text_color(secondary);

    if let Some(raw) = icon_raw {
        if let Some(name) = island_icon_name(&raw) {
            header = header.child(Icon::new(name).xsmall().text_color(accent));
        } else {
            header = header.child(div().child(raw));
        }
    }
    if let Some(text) = text {
        header = header.child(div().flex_1().min_w_0().truncate().child(text));
    } else if pct.is_some() {
        header = header.child(div().flex_1());
    }
    if let Some(pct) = pct {
        header = header.child(
            div()
                .flex_shrink_0()
                .text_color(accent)
                .font_semibold()
                .child(format!("{pct}%")),
        );
    }

    let mut box_el = v_flex().w_full().gap_1().mt_1().child(header);
    if let Some(progress) = island.progress {
        let fraction = progress.clamp(0.0, 1.0) as f32;
        box_el = box_el.child(
            div()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .bg(secondary.opacity(0.2))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(fraction))
                        .rounded_full()
                        .bg(accent),
                ),
        );
    }
    box_el.into_any_element()
}

/// 统一按动作的视觉语义着色（横幅与历史共用）。
pub fn apply_action_style(button: Button, style: ActionStyle) -> Button {
    match style {
        ActionStyle::Primary => button.primary(),
        ActionStyle::Danger => button.danger(),
        ActionStyle::Default => button.outline(),
    }
}

/// 决策摘要文案：历史面板直接展示用户当初点了什么、选了哪一项、批注与送达状态。
pub fn resolution_summary(resolution: &ActionResolution) -> String {
    let mut head = format!("已选：{}", resolution.label);
    if let Some(option) = &resolution.option {
        head.push_str(&format!(" → {}", option.label));
    }
    if let Some(comment) = &resolution.comment {
        head.push_str(&format!("（「{comment}」）"));
    }
    match &resolution.delivery {
        DeliveryState::Done => head,
        DeliveryState::Pending => format!("{head} · 发送中…"),
        DeliveryState::Failed { reason } => format!("{head} · 失败：{reason}"),
    }
}

/// 横幅上的分组静音。和历史行的按钮是同一条命令：60 分钟租约，再点解除。
/// 不写入设置，也不把这张还在屏上的卡片收掉。
pub fn group_silence_button(
    center: &WeakEntity<NotificationCenter>,
    card: Uuid,
    group: &str,
    silenced: bool,
) -> Button {
    let center = center.clone();
    let group = group.to_owned();
    let minutes = if silenced { None } else { Some(60.0) };
    Button::new(SharedString::from(format!("toast-silence-{card}")))
        .tooltip(if silenced {
            "恢复本组通知"
        } else {
            "静音此组 1 小时，当前通知保留"
        })
        .label(if silenced {
            "解除此组"
        } else {
            "静音此组"
        })
        .small()
        .ghost()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = center.update(cx, |center, cx| {
                center.dismiss_management(card, cx);
                center.handle_command(
                    Command::SilenceGroup {
                        group: group.clone(),
                        minutes,
                    },
                    cx,
                );
            });
        })
}

pub(crate) const REMINDERS: [(u32, &str); 3] = [(5, "5 分钟"), (15, "15 分钟"), (60, "1 小时")];

pub fn reminder_choices(center: &WeakEntity<NotificationCenter>, id: Uuid) -> AnyElement {
    h_flex()
        .gap_1()
        .flex_wrap()
        .text_xs()
        .child("稍后提醒")
        .children(REMINDERS.into_iter().map(|(minutes, label)| {
            let center = center.clone();
            Button::new(ElementId::NamedInteger("remind".into(), minutes as u64))
                .xsmall()
                .ghost()
                .label(label)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = center.update(cx, |actor, cx| actor.remind(id, Some(minutes), cx));
                })
        }))
        .into_any_element()
}

/// 阻塞中的 critical 才有的系统按钮。点了立刻结束阻塞，改跑稍后倒计时。
/// 不进入发送方的 `actions`，也不冒泡成一次「点卡片」。
pub fn later_button(center: &WeakEntity<NotificationCenter>, card: Uuid, seconds: f64) -> Button {
    let center = center.clone();
    Button::new(ElementId::NamedInteger("later".into(), 0))
        .label("倒计时收起")
        .tooltip(format!("解除阻塞，约 {seconds:.0} 秒后收起"))
        .small()
        .ghost()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = center.update(cx, |center, cx| {
                center.dismiss_management(card, cx);
                center.handle_command(Command::Snooze(card), cx)
            });
        })
}

/// 失败诊断卡上的重试按钮：带原选项和原批注重发失败的回调或脚本，并收掉诊断卡。
pub fn retry_button(
    center: &WeakEntity<NotificationCenter>,
    diagnostic_card: Uuid,
    original_card: Uuid,
) -> Button {
    let center = center.clone();
    Button::new(SharedString::from(format!("toast-retry-{diagnostic_card}")))
        .label("重试")
        .small()
        .primary()
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let _ = center.update(cx, |center, cx| {
                center.request_retry(original_card, window, cx);
            });
        })
}

/// 动作按钮：点了先截断冒泡（卡片本体的 on_click 是「点了就读/关闭」），
/// 再交给 actor 决定要不要先要批注。
pub fn action_button(
    center: &WeakEntity<NotificationCenter>,
    card: Uuid,
    index: usize,
    action: &NotificationAction,
) -> Button {
    let enabled = center.upgrade().is_some();
    let center = center.clone();
    let id = card;
    let action = action.clone();
    apply_action_style(
        Button::new(ElementId::NamedInteger("action".into(), index as u64))
            .label(action.label.clone())
            .max_w_full()
            .small(),
        action.style,
    )
    .disabled(!enabled)
    .on_click(move |_, window, cx| {
        // 卡片本体的 on_click 是「点了就读/打开并关闭」；按钮是另一个
        // 意图，不能让它冒泡成一次 tap。
        cx.stop_propagation();
        let _ = center.update(cx, |center, cx| {
            center.request_action(id, index, &action, None, window, cx)
        });
    })
}

/// 带下拉列表的动作按钮：点开是一列选项，挑一项就把选择送回发送方。
pub fn option_button(
    center: &WeakEntity<NotificationCenter>,
    card: Uuid,
    index: usize,
    action: &NotificationAction,
    anchor: Anchor,
) -> AnyElement {
    option_menu(center, card, index, action, anchor, None, false)
}

fn option_menu(
    center: &WeakEntity<NotificationCenter>,
    id: Uuid,
    index: usize,
    action: &NotificationAction,
    anchor: Anchor,
    mac: Option<&App>,
    toast: bool,
) -> AnyElement {
    let enabled = center.upgrade().is_some();
    let center = center.clone();
    let action = action.clone();
    let menu_center = center.clone();
    apply_action_style(
        Button::new(ElementId::NamedInteger("option".into(), index as u64))
            .label(if toast {
                format!("{}…", action.label)
            } else {
                action.label.clone()
            })
            .max_w_full()
            .small(),
        action.style,
    )
    .when_some(mac, |button, cx| mac_action(button, action.style, cx))
    .disabled(!enabled)
    .dropdown_caret(!toast)
    // 卡片本体的 on_click 是「点了就读/关闭」：按钮是另一个意图，
    // 不能让它冒泡成一次 tap（否则菜单刚开就被卡片关掉）。
    .on_click(|_, _, cx| cx.stop_propagation())
    .dropdown_menu_with_anchor(anchor, move |menu, _, _| {
        action.options.iter().fold(menu, |menu, option| {
            let expected = action.clone();
            let center = menu_center.clone();
            let option = option.clone();
            menu.item(
                PopupMenuItem::new(option.label.clone()).on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = center.update(cx, |center, cx| {
                        center.request_action(
                            id,
                            index,
                            &expected,
                            Some(option.clone()),
                            window,
                            cx,
                        )
                    });
                }),
            )
        })
    })
    .on_open_change(move |open, _, cx| {
        let _ = center.update(cx, |center, cx| {
            center.set_option_menu_open(id, index, *open, cx)
        });
    })
    .into_any_element()
}

/// 渲染横幅上的全部动作按钮行（普通按钮与下拉选项按钮可自由混排）。
pub fn action_buttons_row(
    center: &WeakEntity<NotificationCenter>,
    card: Uuid,
    actions: &[NotificationAction],
    anchor: Anchor,
    exclude_replies: bool,
) -> AnyElement {
    banner_actions(center, card, actions, anchor, exclude_replies, None)
}

pub(crate) fn mac_action(button: Button, style: ActionStyle, cx: &App) -> Button {
    let (fill, text) = match (style, cx.theme().is_dark()) {
        (ActionStyle::Primary, true) => (0x98b8ff, 0x102346),
        (ActionStyle::Danger, true) => (0x422e39, 0xffb3ba),
        (ActionStyle::Default, true) => (0x363b49, 0xe5eaf4),
        (ActionStyle::Primary, false) => (0x2856c6, 0xffffff),
        (ActionStyle::Danger, false) => (0xfce5e9, 0xa71d37),
        (ActionStyle::Default, false) => (0xe6ebf4, 0x24324a),
    };
    let fill = Hsla::from(rgb(fill));
    let text = Hsla::from(rgb(text));
    button
        .custom(
            ButtonCustomVariant::new(cx)
                .color(fill)
                .foreground(text)
                .hover(fill.blend(text.opacity(0.08)))
                .active(fill.blend(text.opacity(0.14))),
        )
        .bg(fill)
        .text_color(text)
        .h(px(32.))
        .rounded(px(9.))
        .flex_grow(1.)
}

pub(crate) fn banner_actions(
    center: &WeakEntity<NotificationCenter>,
    card: Uuid,
    actions: &[NotificationAction],
    anchor: Anchor,
    exclude_replies: bool,
    mac: Option<&App>,
) -> AnyElement {
    h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(BUTTON_GAP))
        .mt_1()
        .children(
            actions
                .iter()
                .enumerate()
                .filter(|(_, action)| !exclude_replies || !matches!(action.kind, ActionKind::Reply))
                .map(|(index, action)| {
                    if action.options.is_empty() {
                        action_button(center, card, index, action)
                            .when_some(mac, |button, cx| mac_action(button, action.style, cx))
                            .into_any_element()
                    } else {
                        option_menu(center, card, index, action, anchor, mac, true)
                    }
                }),
        )
        .into_any_element()
}

/// 批注输入。只在组件的 `content` 槽里出现，不替代卡片本身。
///
/// `option` 是用户在下拉列表里挑的那一项——写批注时也看得见挑了什么。
#[derive(IntoElement)]
pub struct CommentEntry {
    pub card: Uuid,
    pub input: Entity<InputState>,
    pub option: Option<ActionOption>,
    pub center: WeakEntity<NotificationCenter>,
}

impl RenderOnce for CommentEntry {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.card;
        let center = self.center.clone();
        let escape_center = self.center.clone();
        let cancel_center = self.center.clone();
        let theme = cx.theme().clone();
        h_flex()
            .id("comment-entry")
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    let _ = escape_center.update(cx, |center, cx| center.cancel_comment(cx));
                }
            })
            .w_full()
            .gap_2()
            .items_center()
            .mt_1()
            .when_some(self.option.clone(), |this, option| {
                this.child(
                    div()
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .bg(theme.primary)
                        .text_color(theme.primary_foreground)
                        .text_xs()
                        .child(option.label),
                )
            })
            .child(div().flex_1().child(Input::new(&self.input)))
            .child(
                Button::new("comment-send")
                    .small()
                    .primary()
                    .label("发送")
                    .tooltip("发送批注与决策 ⌘↩")
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ =
                            center.update(cx, |center, cx| center.submit_comment(id, window, cx));
                    }),
            )
            .child(
                Button::new("comment-cancel")
                    .small()
                    .ghost()
                    .label("取消")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = cancel_center.update(cx, |center, cx| center.cancel_comment(cx));
                    }),
            )
    }
}

/// 一条动作的简短说明（tooltip / 历史面板辅助文本用）。
pub fn action_hint(action: &NotificationAction) -> &'static str {
    if !action.options.is_empty() {
        return match &action.kind {
            ActionKind::Callback { .. } => "挑一项后回调发送方",
            ActionKind::Script { .. } => "挑一项后运行脚本",
            ActionKind::Url { .. } => "挑一项后写回执",
            ActionKind::FocusApp { .. } => "挑一项后切到该应用",
            ActionKind::Reply => "挑一项后回传发起方",
        };
    }
    match &action.kind {
        ActionKind::Url { .. } => "打开链接",
        ActionKind::Script { .. } => "运行脚本",
        ActionKind::Callback { .. } => "回调发送方",
        ActionKind::FocusApp { .. } => "切到该应用",
        ActionKind::Reply => "把选择回传给发起方",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn plain_text_strips_markdown_noise() {
        assert_eq!(plain_text("**main** 已通过检查"), "main 已通过检查");
        assert_eq!(plain_text("## 标题\n- a\n- b"), "标题\n- a\n- b");
        assert_eq!(plain_text("```\nls -la\n```"), "ls -la");
        assert_eq!(plain_text("`code` and ~~gone~~"), "code and gone");
        assert_eq!(plain_text("   "), "");
    }

    #[::core::prelude::v1::test]
    fn plain_text_truncates_runaway_lines() {
        let long = "x".repeat(500);
        let out = plain_text(&long);
        assert_eq!(out.chars().count(), 241);
        assert!(out.ends_with('…'));
        // 代码块里的长行不截：日志要原样可读。
        assert_eq!(
            plain_text(&format!("```\n{long}\n```")).chars().count(),
            500
        );
    }

    #[::core::prelude::v1::test]
    fn body_blocks_split_code_from_text_and_keep_lines_verbatim() {
        use BodyBlock::{Code, Text};
        let blocks = body_blocks("## 标题\n正文 `code`\n```rust\nfn main() {\n\n}\n```\n- a");
        assert_eq!(
            blocks,
            vec![
                Text(vec!["标题".into(), "正文 code".into()]),
                Code(vec!["fn main() {".into(), "".into(), "}".into()]),
                Text(vec!["- a".into()]),
            ],
            "围栏行和语言标注不进内容，代码里的空行原样保留"
        );
        // 没闭合的围栏：后面全是代码。
        assert_eq!(
            body_blocks("a\n```\nb\nc"),
            vec![Text(vec!["a".into()]), Code(vec!["b".into(), "c".into()])]
        );
        // 空代码块也成块，展开视图才知道这里有一段（空的）代码。
        assert_eq!(body_blocks("```\n```"), vec![Code(vec![])]);
        assert!(body_blocks("").is_empty());
    }

    fn action(label: &str) -> crate::model::NotificationAction {
        crate::model::NotificationAction {
            label: label.into(),
            kind: ActionKind::Url {
                url: "https://x.example".into(),
            },
            wants_comment: false,
            options: Vec::new(),
            style: ActionStyle::Default,
        }
    }

    #[::core::prelude::v1::test]
    fn toast_preserves_emoji_and_shows_progress_once_without_icons() {
        let family = "👩‍👩‍👧‍👦";
        let mut item = CardPayload::minimal("同步完成 🎉");
        item.body_markdown = family.repeat(241);
        item.island = Some(StatusLine {
            icon: Some("rocket".into()),
            text: Some("同步 65%".into()),
            progress: Some(0.65),
        });
        let copy = toast_copy(&item);
        assert_eq!(copy.title, "同步完成 🎉");
        assert_eq!(copy.context, "同步");
        assert_eq!(copy.body.as_ref(), format!("{}…", family.repeat(240)));
        assert_eq!(plain_text(&family.repeat(60)), family.repeat(60));
        assert_eq!(banner_lines(family, WIDE_CHAR, 2), 1);
        item.island.as_mut().unwrap().text = Some("剩余 165%".into());
        assert_eq!(toast_copy(&item).context, "剩余 165%");
    }

    #[::core::prelude::v1::test]
    fn toast_copy_prioritizes_title_source_and_plain_body() {
        let mut item = CardPayload::minimal("  构建失败  ");
        item.body_markdown = "**main** 未通过".into();
        item.group = Some("ci".into());
        item.tags = vec!["rust".into()];
        item.occurrences = 2;
        item.urgency = Urgency::Critical;

        let copy = toast_copy(&item);
        assert_eq!(copy.title, "构建失败");
        assert_eq!(copy.context, "需处理 · ci · 更新 1 次");
        assert_eq!(copy.body, "main 未通过");
    }

    #[::core::prelude::v1::test]
    fn empty_title_falls_back_without_repeating_the_group() {
        let mut item = CardPayload::minimal("   ");
        item.group = Some("mail".into());
        let copy = toast_copy(&item);
        assert_eq!(copy.title, "mail");
        assert!(copy.context.is_empty());
        assert!(copy.body.is_empty());
        assert_eq!(toast_copy(&CardPayload::minimal("")).title, "通知");
    }

    #[::core::prelude::v1::test]
    fn estimated_body_lines_respect_both_width_and_line_limit() {
        assert_eq!(banner_lines("a\nb\nc\nd\ne", 80.0, 4), 4);
        assert_eq!(banner_lines("长".repeat(20).as_str(), 80.0, 10), 4);
    }

    #[::core::prelude::v1::test]
    fn resolution_summary_formats_option_comment_and_delivery_state() {
        let res = ActionResolution {
            action_index: 0,
            label: "部署".into(),
            option: Some(ActionOption {
                label: "生产".into(),
                value: "prod".into(),
            }),
            comment: Some("紧急修复".into()),
            decided_at: 1.0,
            delivery: DeliveryState::Failed {
                reason: "HTTP 500".into(),
            },
        };
        assert_eq!(
            resolution_summary(&res),
            "已选：部署 → 生产（「紧急修复」） · 失败：HTTP 500"
        );
    }

    #[::core::prelude::v1::test]
    fn height_grows_with_text_actions_island_comment_and_system_row() {
        let short = toast_copy(&CardPayload::minimal("hi"));
        let tall = ToastCopy {
            body: "one\ntwo".into(),
            ..short.clone()
        };
        let height = |copy, rows, comment, island, system: bool| {
            toast_card_height(copy, 382., 4, rows, comment, island, usize::from(system))
        };
        let base = height(&short, 0, false, false, false);
        assert!(height(&tall, 0, false, false, false) > base);
        assert_eq!(height(&short, 1, false, false, false), base + ACTION_ROW);
        assert_eq!(
            height(&short, 2, false, false, false),
            base + ACTION_ROW * 2.0
        );
        assert_eq!(height(&short, 1, true, false, false), base + COMMENT_ROW);
        assert_eq!(height(&short, 0, false, true, false), base + ISLAND_ROW);
        assert_eq!(height(&short, 0, false, false, true), base + SYSTEM_ROW);
    }

    #[::core::prelude::v1::test]
    fn action_rows_follow_the_available_width() {
        assert!((action_row_width(382.0) - 313.8).abs() < 0.01);
        assert_eq!(action_row_width(20.0), 80.0, "再窄也按 80px 估");

        let short = [action("允许"), action("驳回")];
        assert_eq!(action_row_count(&short, 324.0), 1);

        // 没有动作就没有行。
        assert_eq!(action_row_count(&[], 324.0), 0);

        // 三个 24 字的长按钮各占一行：每个 24×14 + 18 = 354 > 324。
        let long_label = "长".repeat(24);
        let long = [
            action(&long_label),
            action(&long_label),
            action(&long_label),
        ];
        assert_eq!(action_row_count(&long, 324.0), 3);

        // 短的挨着长的放得下：46 + 8 + 242 = 296 ≤ 324。
        let mixed = [action("部署"), action("部署到生产环境并通知所有相关人员")];
        assert_eq!(action_row_count(&mixed, 324.0), 1);
        // 行宽不够就折行。
        assert_eq!(action_row_count(&mixed, 200.0), 2);

        // 选项按钮的省略号占一个全角字符。
        let mut dropdown = action("部署");
        dropdown.options.push(ActionOption {
            label: "生产".into(),
            value: "prod".into(),
        });
        let three = [dropdown, action("取消"), action("重试")];
        assert_eq!(action_row_count(&three, 168.0), 1);
        assert_eq!(action_row_count(&three, 167.0), 2);
    }

    #[::core::prelude::v1::test]
    fn island_icon_names_map_to_lucide_and_unknown_names_render_as_text() {
        assert!(matches!(
            island_icon_name(" Rocket "),
            Some(IconName::Rocket)
        ));
        assert!(matches!(island_icon_name("FAIL"), Some(IconName::CircleX)));
        assert!(island_icon_name("🚀").is_none());
        assert!(island_icon_name("").is_none());
    }
}
