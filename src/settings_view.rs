//! 设置面板：macOS「系统设置」样式的两栏面板。
//!
//! 左栏固定 215px：搜索框 + 带彩色图标块的页面列表；右栏是居中的页标题、
//! 圆角卡片列表和底部状态条。组件库自带的 `Settings` 是 shadcn 形状
//! （可拖宽的侧栏、线框图标、带重置按钮的页头、无卡片的分组），做不出
//! 原生的样子，所以壳在这里自己画；页面本身仍是数据（[`Page`] →
//! [`Group`] → [`Row`]），行里的控件复用组件库的 Switch / Input / 下拉。
//!
//! 横幅在独立草稿中预览，应用时只合并横幅字段。其他设置仍即时生效。
//!
//! 没碰过的字段不进文件：`Option` 字段保持 `None`，主题覆盖仍由组件库的
//! 默认值兜底；面板只显示生效值，不擅自把默认值写死进文件。
//! 字体从本机字体列表里选，颜色用色盘选。两项都有「跟随默认」，选它等于写回 `None`。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::{
    assets::IconName,
    base::{ElementExt as _, Root, TestSupportExt as _},
    component::{
        ActiveTheme as _, Colorize as _, Icon, Selectable as _, Sizable as _, Theme,
        button::{Button, ButtonVariants as _},
        color_picker::{ColorPickerEvent, ColorPickerState, ColorSelect},
        h_flex,
        input::{Input, InputEvent, InputState, NumberInput},
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        setting::NumberFieldOptions,
        slider::{Slider, SliderEvent, SliderState},
        switch::Switch,
        try_parse_color, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::card::{BannerCard, BannerStyle};
use crate::center::{Command, ConfigSaveState, NotificationCenter, refresh_appearance};
use crate::config::ToastStyle;
use crate::config::{
    Config, SYSTEM_SOUNDS, SystemNotificationMode, ThemeAppearance, ThemeColors, ThemeSettings,
    ToastPosition,
};
use crate::model::{
    ActionKind, ActionOption, ActionStyle, CardPayload, NotificationAction, StatusLine, Urgency,
};

/// 侧栏宽度，与系统设置一致。不可拖：原生就不让拖。
const SIDEBAR_W: f32 = 215.;
/// 一行的高度。带说明的行会更高。
const ROW_MIN_H: f32 = 34.;
/// 卡片圆角。
const CARD_RADIUS: f32 = 10.;
/// 侧栏里从这里开始新的一段（前面留一道空隙，不加标题，和系统设置一样）。
const SECTION_BREAKS: [usize; 1] = [AUTOMATION_PAGE_IX];

type Reader<T> = Rc<dyn Fn(&App) -> T>;
type Writer<T> = Rc<dyn Fn(T, &mut App)>;
type RenderFn = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type OptionsFn = Rc<dyn Fn(&App) -> Vec<(SharedString, SharedString)>>;

/// 行右侧的控件。读取和写入都是闭包：读 actor 的配置，写经 `apply` 交给 actor。
pub(crate) enum Field {
    Switch {
        read: Reader<bool>,
        write: Writer<bool>,
    },
    Number {
        options: NumberFieldOptions,
        read: Reader<f64>,
        write: Writer<f64>,
    },
    Text {
        read: Reader<SharedString>,
        write: Writer<SharedString>,
    },
    Dropdown {
        /// 下拉选项在每次渲染时求值：字体列表这类昂贵数据首次打开对应页才枚举。
        options: OptionsFn,
        scrollable: bool,
        read: Reader<SharedString>,
        write: Writer<SharedString>,
    },
    /// 整块自定义内容（预览、监听状态、测试按钮、工坊）。
    Element(RenderFn),
}

/// 一行：左边标题和说明，右边控件；没标题就是一整块自定义内容。
pub(crate) struct Row {
    title: Option<SharedString>,
    description: Option<SharedString>,
    keywords: Vec<SharedString>,
    field: Field,
}

impl Row {
    pub(crate) fn new(title: impl Into<SharedString>, field: Field) -> Self {
        Self {
            title: Some(title.into()),
            description: None,
            keywords: Vec::new(),
            field,
        }
    }

    pub(crate) fn element(render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        Self {
            title: None,
            description: None,
            keywords: Vec::new(),
            field: Field::Element(Rc::new(render)),
        }
    }

    pub(crate) fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub(crate) fn keywords<I, S>(mut self, keywords: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<SharedString>,
    {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }

    fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        if query.is_empty() {
            return true;
        }
        self.title
            .as_ref()
            .is_some_and(|t| t.to_lowercase().contains(&query))
            || self
                .description
                .as_ref()
                .is_some_and(|d| d.to_lowercase().contains(&query))
            || self
                .keywords
                .iter()
                .any(|k| k.to_lowercase().contains(&query))
    }
}

/// 一张卡片。标题在卡片上方，说明在卡片下方。
pub(crate) struct Group {
    title: Option<SharedString>,
    footer: Option<SharedString>,
    /// 横幅草稿组：数字行带滑块，改动要点「应用」才生效。
    sliders: bool,
    rows: Vec<Row>,
}

impl Group {
    pub(crate) fn new() -> Self {
        Self {
            title: None,
            footer: None,
            sliders: false,
            rows: Vec::new(),
        }
    }

    pub(crate) fn sliders(mut self) -> Self {
        self.sliders = true;
        self
    }

    pub(crate) fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub(crate) fn footer(mut self, footer: impl Into<SharedString>) -> Self {
        self.footer = Some(footer.into());
        self
    }

    pub(crate) fn row(mut self, row: Row) -> Self {
        self.rows.push(row);
        self
    }
}

/// 侧栏里的一项。图标块用 `tint` 的两端渐变。
pub(crate) struct Page {
    title: SharedString,
    icon: IconName,
    tint: (Hsla, Hsla),
    groups: Vec<Group>,
}

impl Page {
    pub(crate) fn new(title: impl Into<SharedString>, icon: IconName, tint: (u32, u32)) -> Self {
        Self {
            title: title.into(),
            icon,
            tint: (rgb_u32(tint.0), rgb_u32(tint.1)),
            groups: Vec::new(),
        }
    }

    pub(crate) fn group(mut self, group: Group) -> Self {
        self.groups.push(group);
        self
    }

    /// 换个身份并接上另一页的分组：两页并成一页时用。
    fn absorb(mut self, title: &str, icon: IconName, tint: (u32, u32), other: Page) -> Self {
        self.title = title.into();
        self.icon = icon;
        self.tint = (rgb_u32(tint.0), rgb_u32(tint.1));
        self.groups.extend(other.groups);
        self
    }

    #[cfg(test)]
    fn matches(&self, query: &str) -> bool {
        self.groups
            .iter()
            .any(|group| group.rows.iter().any(|row| row.matches(query)))
    }
}

/// 原生系统设置的颜色，按明暗各一套。控件（开关、输入框、下拉）仍用主题色，
/// 这里只管壳：窗口底、卡片、侧栏、文字和分隔线。
#[derive(Clone, Copy)]
struct Palette {
    window: Hsla,
    card: Hsla,
    sidebar: Hsla,
    sidebar_hover: Hsla,
    sidebar_selected: Hsla,
    label: Hsla,
    secondary: Hsla,
    separator: Hsla,
}

fn gray(value: u8, alpha: f32) -> Hsla {
    hsla(0., 0., f32::from(value) / 255., alpha)
}

/// 系统强调色：AppKit 的 `+controlAccentColor`，转成 sRGB 再取分量。
/// 每次渲染都重新读（几个 objc 调用而已），用户在系统设置里换了强调色，
/// 面板下一次重绘就跟上。非 macOS 或读不到时返回 `None`。
#[cfg(target_os = "macos")]
fn system_accent() -> Option<Hsla> {
    use objc2::runtime::AnyObject;

    unsafe {
        let color: *mut AnyObject = objc2::msg_send![objc2::class!(NSColor), controlAccentColor];
        if color.is_null() {
            return None;
        }
        // 系统色是动态色，直接问分量会抛异常：先转到 sRGB。
        let space: *mut AnyObject = objc2::msg_send![objc2::class!(NSColorSpace), sRGBColorSpace];
        let srgb: *mut AnyObject = objc2::msg_send![color, colorUsingColorSpace: space];
        if srgb.is_null() {
            return None;
        }
        let red: f64 = objc2::msg_send![srgb, redComponent];
        let green: f64 = objc2::msg_send![srgb, greenComponent];
        let blue: f64 = objc2::msg_send![srgb, blueComponent];
        let alpha: f64 = objc2::msg_send![srgb, alphaComponent];
        Some(
            Rgba {
                r: red as f32,
                g: green as f32,
                b: blue as f32,
                a: alpha as f32,
            }
            .into(),
        )
    }
}

#[cfg(not(target_os = "macos"))]
fn system_accent() -> Option<Hsla> {
    None
}

/// `0xRRGGBB` → 不透明色。
fn rgb_u32(value: u32) -> Hsla {
    let channel = |shift: u32| f32::from((value >> shift) as u8) / 255.;
    Rgba {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: 1.,
    }
    .into()
}

impl Palette {
    fn for_theme(theme: &Theme) -> Self {
        if theme.is_dark() {
            Self {
                window: gray(0x1E, 1.),
                card: gray(0x2C, 1.),
                sidebar: gray(0x1E, 0.78),
                sidebar_hover: gray(0xFF, 0.06),
                sidebar_selected: gray(0xFF, 0.12),
                label: gray(0xFF, 0.85),
                secondary: gray(0xFF, 0.55),
                separator: gray(0xFF, 0.1),
            }
        } else {
            Self {
                window: gray(0xEC, 1.),
                card: gray(0xFF, 1.),
                sidebar: gray(0xEC, 0.78),
                sidebar_hover: gray(0x00, 0.05),
                sidebar_selected: gray(0x00, 0.09),
                label: gray(0x00, 0.85),
                secondary: gray(0x00, 0.5),
                separator: gray(0x00, 0.08),
            }
        }
    }
}

type MatchedGroup<'a> = (usize, &'a Group, Vec<(usize, &'a Row)>);

/// 上一次查询的过滤结果：查询不变时逐帧复用，不重复做小写化和逐行匹配。
struct Filter {
    query: String,
    /// pages[页][组] = 命中的原始行号；空组和空页由调用方跳过。
    pages: Vec<Vec<Vec<usize>>>,
}

impl Filter {
    fn build(pages: &[Page], query: &str) -> Self {
        let pages = pages
            .iter()
            .map(|page| {
                page.groups
                    .iter()
                    .map(|group| {
                        group
                            .rows
                            .iter()
                            .enumerate()
                            .filter_map(|(ix, row)| row.matches(query).then_some(ix))
                            .collect()
                    })
                    .collect()
            })
            .collect();
        Self {
            query: query.to_owned(),
            pages,
        }
    }

    fn visible(&self) -> Vec<usize> {
        self.pages
            .iter()
            .enumerate()
            .filter(|(_, groups)| groups.iter().any(|rows| !rows.is_empty()))
            .map(|(ix, _)| ix)
            .collect()
    }
}

/// 各页在侧栏里的顺序。懒加载、横幅预览和状态条都按这些下标分派。
const NOTIFY_PAGE_IX: usize = 1;
const APPEARANCE_PAGE_IX: usize = 2;
const AUTOMATION_PAGE_IX: usize = 3;

pub struct SettingsView {
    center: Entity<NotificationCenter>,
    /// 页面是数据：行里的闭包每次渲染都读 actor，所以建一次就够。
    pages: Vec<Page>,
    selected: usize,
    query: Entity<InputState>,
    /// 上一次查询的过滤结果，查询值变化才重建。
    filter: Option<Filter>,
    /// 每页一个滚动句柄，切页和清空搜索都保留各自的滚动位置。
    scrolls: Vec<ScrollHandle>,
    /// 以下资源首次进入对应页面时才创建：色盘、字体列表、工坊编辑器。
    palette_slots: Vec<PickerSlot>,
    picker_slots: Vec<PickerSlot>,
    font_names: Rc<RefCell<Option<Rc<Vec<String>>>>>,
    workshop_slot: Rc<RefCell<Option<Entity<crate::workshop_view::WorkshopState>>>>,
    /// 与 [`COLOR_FIELDS`] 对齐的色盘状态，供测试按索引取用。
    #[allow(dead_code)]
    color_pickers: Vec<Option<Entity<ColorPickerState>>>,
    preview: Entity<TestCard>,
    draft: Entity<Config>,
    preview_plain: bool,
    trial: Option<AnyWindowHandle>,
    native_trial: Option<crate::appkit_toast::Panel>,
    /// 面板根焦点：接收 ⌘F 这类窗口级快捷键，首次出现后接管焦点。
    panel_focus: FocusHandle,
    focused_once: bool,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(
        center: Entity<NotificationCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 中心也会为投递、已读和退场发通知，设置内容只依赖配置与保存状态。
        let mut last_config = center.read(cx).config.clone();
        let mut last_save = center.read(cx).config_save_state().clone();
        let mut last_sources = known_sources(center.read(cx));
        let observe = cx.observe(&center, move |view, actor, cx| {
            let current = actor.read(cx);
            let mut changed = false;
            if view.selected == NOTIFY_PAGE_IX {
                let sources = known_sources(current);
                if sources != last_sources {
                    last_sources = sources;
                    changed = true;
                }
            }
            if last_config != current.config || &last_save != current.config_save_state() {
                last_config.clone_from(&current.config);
                last_save.clone_from(current.config_save_state());
                changed = true;
            }
            if changed {
                cx.notify()
            }
        });
        // 跟随系统外观时，系统切明暗这个窗口也要跟着换。
        let appearance_center = center.clone();
        let appearance = window.observe_window_appearance(move |window, cx| {
            let config = appearance_center.read(cx).config.clone();
            refresh_appearance(&config, Some(window), cx);
        });
        // Esc 先让输入框退出组合输入，再按 clean_on_escape 清空搜索。
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索")
                .clean_on_escape()
        });
        // 只有值真的变了才重绘并重算过滤；光标移动、选区变化不触发整页重绘。
        let query_events = cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut subscriptions = vec![observe, appearance, query_events];
        let preview = cx.new(|_| TestCard::Progress);
        let snapshot = center.read(cx).config.clone();
        let draft = cx.new(|_| snapshot);
        subscriptions.push(cx.observe(&draft, |_, _, cx| cx.notify()));
        subscriptions.push(cx.observe(&preview, |_, _, cx| cx.notify()));
        let palette_slots: Vec<PickerSlot> = (0..4).map(|_| Rc::new(RefCell::new(None))).collect();
        let picker_slots: Vec<PickerSlot> = COLOR_FIELDS
            .iter()
            .map(|_| Rc::new(RefCell::new(None)))
            .collect();
        let font_names = Rc::new(RefCell::new(None));
        let workshop_slot = Rc::new(RefCell::new(None));
        let pages = vec![
            general_page(&center),
            notify_banner_page(&center, &draft, &palette_slots),
            appearance_page(&center, font_names.clone(), &picker_slots),
            automation_page(&center, &workshop_slot),
        ];
        Self {
            center,
            pages,
            selected: 0,
            query,
            filter: None,
            scrolls: (0..4).map(|_| ScrollHandle::new()).collect(),
            palette_slots,
            picker_slots,
            font_names,
            workshop_slot,
            color_pickers: vec![None; COLOR_FIELDS.len()],
            preview,
            draft,
            preview_plain: false,
            trial: None,
            native_trial: None,
            panel_focus: cx.focus_handle(),
            focused_once: false,
            _subscriptions: subscriptions,
        }
    }

    /// 首次进入需要重资源的页面时才创建色盘、工坊编辑器；字体列表在首次渲染
    /// 字体那一行时再枚举。未打开过的页面只有静态标题和关键词，搜索照样能用。
    fn ensure_page_resources(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        match ix {
            NOTIFY_PAGE_IX => {
                for index in 0..self.palette_slots.len() {
                    if self.palette_slots[index].borrow().is_some() {
                        continue;
                    }
                    let picker = cx.new(|cx| ColorPickerState::new(window, cx));
                    let writer = self.draft.clone();
                    let sample = self.preview.clone();
                    let subscription =
                        cx.subscribe(&picker, move |_, _, event: &ColorPickerEvent, cx| {
                            let ColorPickerEvent::Change(color) = event;
                            let dark = cx.theme().is_dark();
                            writer.update(cx, |d, cx| {
                                let p = &mut d.toast.profiles[d.toast.style.index()];
                                let colors = if dark { &mut p.dark } else { &mut p.light };
                                colors[index] = color.map(|c| c.to_hex());
                                cx.notify();
                            });
                            if index == 3 {
                                sample.update(cx, |v, cx| {
                                    *v = TestCard::Progress;
                                    cx.notify();
                                });
                            }
                        });
                    self._subscriptions.push(subscription);
                    *self.palette_slots[index].borrow_mut() = Some(picker);
                }
            }
            APPEARANCE_PAGE_IX => {
                for (slot_ix, field) in COLOR_FIELDS.iter().enumerate() {
                    if self.picker_slots[slot_ix].borrow().is_some() {
                        continue;
                    }
                    let parsed = {
                        let raw = (field.get)(&self.center.read(cx).config.theme.colors);
                        raw.as_deref().and_then(|text| try_parse_color(text).ok())
                    };
                    let picker = cx.new(|cx| {
                        let picker = ColorPickerState::new(window, cx);
                        match parsed {
                            Some(color) => picker.default_value(color),
                            None => picker,
                        }
                    });
                    let writer = self.center.clone();
                    let get = field.get;
                    let set = field.set;
                    // 连续拖色时同一帧只落最后一个值，避免每个中间色都触发一次全量 set_config。
                    let pending: Rc<RefCell<Option<Option<String>>>> = Rc::new(RefCell::new(None));
                    let scheduled = Rc::new(Cell::new(false));
                    let subscription =
                        cx.subscribe(&picker, move |_, _, event: &ColorPickerEvent, cx| {
                            let ColorPickerEvent::Change(color) = event;
                            *pending.borrow_mut() = Some(color.map(|color| color.to_hex()));
                            if scheduled.replace(true) {
                                return;
                            }
                            let pending = pending.clone();
                            let scheduled = scheduled.clone();
                            let writer = writer.clone();
                            cx.defer(move |cx| {
                                scheduled.set(false);
                                let next = pending.borrow_mut().take();
                                if let Some(next) = next {
                                    assign_color(&writer, get, set, next, cx);
                                }
                            });
                        });
                    self._subscriptions.push(subscription);
                    self.color_pickers[slot_ix] = Some(picker.clone());
                    *self.picker_slots[slot_ix].borrow_mut() = Some(picker);
                }
                if self.font_names.borrow().is_none() {
                    let names = Rc::new(cx.text_system().all_font_names());
                    *self.font_names.borrow_mut() = Some(names);
                }
            }
            AUTOMATION_PAGE_IX if self.workshop_slot.borrow().is_none() => {
                let workshop = cx.new(|cx| crate::workshop_view::WorkshopState::new(window, cx));
                self._subscriptions
                    .push(cx.observe(&workshop, |_, _, cx| cx.notify()));
                *self.workshop_slot.borrow_mut() = Some(workshop);
            }
            _ => {}
        }
    }

    /// 键盘交回搜索框。
    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut App) {
        let handle = self.query.focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// 面板级快捷键：⌘F 聚焦搜索；单独的 Esc 交给输入框或弹层处理。
    fn on_panel_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = &keystroke.modifiers;
        if keystroke.key == "f"
            && modifiers.platform
            && !modifiers.control
            && !modifiers.alt
            && !modifiers.shift
            && !modifiers.function
        {
            self.focus_search(window, cx);
            cx.stop_propagation();
        }
    }

    /// 切到某一页。
    pub(crate) fn select_page(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.selected != ix {
            self.selected = ix;
            cx.notify();
        }
    }

    fn sidebar(
        &self,
        visible: &[usize],
        selected: Option<usize>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut list = v_flex()
            .id("settings-nav")
            .role(Role::Tree)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(2.))
            .px(px(2.));
        for (position, &ix) in visible.iter().enumerate() {
            if position > 0 && SECTION_BREAKS.contains(&ix) {
                list = list.child(div().h(px(10.)));
            }
            list = list.child(self.nav_item(ix, selected == Some(ix), p, cx));
        }
        v_flex()
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_shrink_0()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.separator)
            .pt(px(38.))
            .px(px(10.))
            .pb(px(10.))
            .gap(px(10.))
            .child(
                div()
                    .px(px(2.))
                    .child(Input::new(&self.query).small().prefix(IconName::Search)),
            )
            .child(list)
    }

    fn nav_item(&self, ix: usize, active: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let page = &self.pages[ix];
        let hover = p.sidebar_hover;
        div()
            .id(("settings-nav-item", ix))
            .test_support()
            .role(Role::TreeItem)
            .aria_label(page.title.clone())
            .aria_selected(active)
            .w_full()
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(6.))
            .rounded(px(6.))
            .cursor_pointer()
            .when(active, |this| this.bg(p.sidebar_selected))
            .when(!active, |this| this.hover(move |this| this.bg(hover)))
            .on_click(cx.listener(move |this, _, _, cx| this.select_page(ix, cx)))
            .child(icon_tile(page.icon, page.tint))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .text_color(p.label)
                    .when(active, |this| this.font_weight(FontWeight::SEMIBOLD))
                    .child(page.title.clone()),
            )
            .into_any_element()
    }

    fn content(
        &self,
        selected: Option<usize>,
        filter: &Filter,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(ix) = selected else {
            return v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(p.window)
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_color(p.secondary)
                .child(Icon::new(IconName::Search).large())
                .child("没有匹配的设置")
                .into_any_element();
        };
        let page = &self.pages[ix];
        let groups: Vec<MatchedGroup<'_>> = page
            .groups
            .iter()
            .enumerate()
            .filter_map(|(group_ix, group)| {
                let rows: Vec<(usize, &Row)> = filter.pages[ix][group_ix]
                    .iter()
                    .map(|&row_ix| (row_ix, &group.rows[row_ix]))
                    .collect();
                (!rows.is_empty()).then_some((group_ix, group, rows))
            })
            .collect();
        let scroll = self.scrolls[ix].clone();
        let header_title = page.title.clone();
        // 输入框的 keyed state 按页、组和原始行号分开：搜索过滤改变的是可见行，
        // 不改变行的身份，不会把光标和输入状态挪到另一项上。
        let cards: Vec<AnyElement> = groups
            .into_iter()
            .map(|(group_ix, group, rows)| {
                let key = format!("{ix}-{group_ix}");
                self.group(&key, group_ix, group, rows, p, window, cx)
            })
            .collect();
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(p.window)
            // 标题栏是透明的：这一条就是标题栏，页名居中画在内容区的正中。
            .child(
                div()
                    .h(px(40.))
                    .w_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.label)
                            .child(header_title),
                    ),
            )
            .when(ix == NOTIFY_PAGE_IX || ix == APPEARANCE_PAGE_IX, |panel| {
                panel.child(self.banner_preview(ix == NOTIFY_PAGE_IX, window, cx))
            })
            .child(
                v_flex()
                    .id(("settings-scroll", ix))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .vertical_scrollbar(&scroll)
                    .px(px(20.))
                    .pb(px(20.))
                    .gap(px(18.))
                    .children(cards),
            )
            .child(self.status_bar(ix == NOTIFY_PAGE_IX, p, cx))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn group(
        &self,
        key: &str,
        group_ix: usize,
        group: &Group,
        rows: Vec<(usize, &Row)>,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = rows.len();
        let rows: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(position, (row_ix, row))| {
                self.row(
                    key,
                    row_ix,
                    row,
                    position + 1 == count,
                    group.sliders,
                    p,
                    window,
                    cx,
                )
            })
            .collect();
        v_flex()
            .w_full()
            .gap(px(6.))
            .when_some(group.title.clone(), |this, title| {
                this.child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.secondary)
                        .child(title),
                )
            })
            .child(
                v_flex()
                    .id(SharedString::from(format!("group-{group_ix}")))
                    .w_full()
                    .rounded(px(CARD_RADIUS))
                    .bg(p.card)
                    .overflow_hidden()
                    .children(rows),
            )
            .when_some(group.footer.clone(), |this, footer| {
                this.child(
                    div()
                        .text_size(px(11.))
                        .text_color(p.secondary)
                        .child(footer),
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        key: &str,
        row_ix: usize,
        row: &Row,
        last: bool,
        sliders: bool,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let control = self.field(
            key,
            row_ix,
            &row.field,
            row.title.clone().unwrap_or_default(),
            sliders,
            window,
            cx,
        );
        let base = h_flex()
            .w_full()
            .min_h(px(ROW_MIN_H))
            .px(px(12.))
            .py(px(6.))
            .items_center()
            .gap(px(12.))
            .when(!last, |this| this.border_b_1().border_color(p.separator));
        match row.title.clone() {
            Some(title) => base
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(13.)).text_color(p.label).child(title))
                        .when_some(row.description.clone(), |this, description| {
                            this.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.secondary)
                                    .child(description),
                            )
                        }),
                )
                .child(div().flex_shrink_0().child(control)),
            None => base.child(div().flex_1().min_w_0().child(control)),
        }
        .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn field(
        &self,
        key: &str,
        row_ix: usize,
        field: &Field,
        title: SharedString,
        sliders: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match field {
            Field::Element(render) => render(window, cx),
            Field::Switch { read, write } => {
                let checked = read(cx);
                let write = write.clone();
                // 开关的选中色跟系统强调色（系统设置 → 外观 → 强调色），和原生
                // 控件一致；读不到（非 macOS）才退回主题主色。
                let mut switch = Switch::new("check")
                    .accessibility_label(title)
                    .checked(checked);
                if let Some(accent) = system_accent() {
                    switch = switch.color(accent);
                }
                switch
                    .on_click(move |checked: &bool, _, cx| write(*checked, cx))
                    .into_any_element()
            }
            Field::Dropdown {
                options,
                scrollable,
                read,
                write,
            } => {
                let value = read(cx);
                let options = options(cx);
                let scrollable = *scrollable;
                let label = options
                    .iter()
                    .find(|(option, _)| *option == value)
                    .map(|(_, label)| label.clone())
                    .unwrap_or_else(|| value.clone());
                let write = write.clone();
                // The popover shares its trigger ID. Use the original row index even when filtered.
                Button::new(SharedString::from(format!("dropdown-{key}-{row_ix}")))
                    .accessibility_label(format!("{title}: {label}"))
                    .label(label)
                    .dropdown_caret(true)
                    .outline()
                    .small()
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        let current = value.clone();
                        let write = write.clone();
                        options
                            .iter()
                            .fold(menu, |menu, (option, label)| {
                                let checked = *option == current;
                                menu.item(
                                    PopupMenuItem::new(label.clone())
                                        .checked(checked)
                                        .on_click({
                                            let option = option.clone();
                                            let write = write.clone();
                                            move |_, _, cx| write(option.clone(), cx)
                                        }),
                                )
                            })
                            .scrollable(scrollable)
                    })
                    .into_any_element()
            }
            Field::Number {
                options,
                read,
                write,
            } => self.number_field(
                key, row_ix, options, read, write, title, sliders, window, cx,
            ),
            Field::Text { read, write } => {
                self.text_field(key, row_ix, read, write, title, window, cx)
            }
        }
    }

    /// 数字输入框的输入状态要跨帧活着，按键存在窗口的 keyed state 里。
    /// 中间态（"-"、""、"1."）和越界值都留着让用户继续敲；写回配置的永远在范围内。
    #[allow(clippy::too_many_arguments)]
    fn number_field(
        &self,
        key: &str,
        row_ix: usize,
        options: &NumberFieldOptions,
        read: &Reader<f64>,
        write: &Writer<f64>,
        title: SharedString,
        sliders: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let value = read(cx);
        let set_value = write.clone();
        let opts = options.clone();
        let sync_opts = options.clone();
        // 搜索会改变行号，字段标题避免复用到另一项的事件订阅。
        let with_slider = sliders;
        let key = SharedString::from(format!("number-{key}-{row_ix}-{title}"));
        let state = window.use_keyed_state(key, cx, move |window, cx| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_string())
                    .step(opts.step)
                    .min(opts.min)
                    .max(opts.max)
            });
            let slider = with_slider.then(|| {
                cx.new(|_| {
                    SliderState::new()
                        .max(opts.max as f32)
                        .min(opts.min as f32)
                        .step(opts.step as f32)
                        .default_value(value as f32)
                })
            });
            let slide = set_value.clone();
            let mut subscriptions = vec![cx.subscribe_in(
                &input,
                window,
                move |state: &mut NumberFieldState, input, event: &InputEvent, _, cx| {
                    if let InputEvent::Change = event {
                        input.update(cx, |input, cx| {
                            let text = input.value();
                            if text == state.last.to_string() {
                                return;
                            }
                            if let Ok(parsed) = text.parse::<f64>() {
                                let clamped = parsed.clamp(opts.min, opts.max);
                                set_value(clamped, cx);
                                state.last = clamped;
                            }
                        });
                    }
                },
            )];
            if let Some(slider) = &slider {
                subscriptions.push(cx.subscribe(slider, move |_, _, event: &SliderEvent, cx| {
                    if let SliderEvent::Change(value) = event {
                        slide(value.start() as f64, cx);
                    }
                }));
            }
            NumberFieldState {
                slider,
                input,
                last: value,
                _subscriptions: subscriptions,
            }
        });
        // 配置在别处改了（或 min/max 变了），输入框要跟上。
        state.update(cx, |state, cx| {
            state.input.update(cx, |input, cx| {
                input.set_step(Some(sync_opts.step.into()), window, cx);
                input.set_min(Some(sync_opts.min), window, cx);
                input.set_max(Some(sync_opts.max), window, cx);
            });
            if let Some(slider) = &state.slider
                && slider.read(cx).value().start() != value as f32
            {
                slider.update(cx, |slider, cx| slider.set_value(value as f32, window, cx));
            }
            if state.last != value {
                state.last = value;
                state.input.update(cx, |input, cx| {
                    input.set_value(SharedString::from(value.to_string()), window, cx)
                });
            }
        });
        let state = state.read(cx);
        let number = NumberInput::new(&state.input)
            .accessibility_label(title.clone())
            .small()
            .w(px(96.));
        if let Some(slider) = &state.slider {
            h_flex()
                .gap_2()
                .child(
                    Slider::new(slider)
                        .horizontal()
                        .accessibility_label(title)
                        .w(px(120.)),
                )
                .child(number)
                .into_any_element()
        } else {
            number.into_any_element()
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text_field(
        &self,
        key: &str,
        row_ix: usize,
        read: &Reader<SharedString>,
        write: &Writer<SharedString>,
        title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let value = read(cx);
        let set_value = write.clone();
        let initial = value.clone();
        let key = SharedString::from(format!("text-{key}-{row_ix}"));
        let state = window.use_keyed_state(key, cx, move |window, cx| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(initial));
            let subscription = cx.subscribe(&input, move |_, input, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    set_value(input.read(cx).value(), cx);
                }
            });
            TextFieldState {
                input,
                _subscription: subscription,
            }
        });
        state.update(cx, |state, cx| {
            if state.input.read(cx).value() != value {
                state
                    .input
                    .update(cx, |input, cx| input.set_value(value.clone(), window, cx));
            }
        });
        let state = state.read(cx);
        Input::new(&state.input)
            .aria_label(title)
            .small()
            .w(px(200.))
            .into_any_element()
    }

    fn banner_preview(&self, editing: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let d = if editing {
            self.draft.read(cx)
        } else {
            &self.center.read(cx).config
        };
        let kind = *self.preview.read(cx);
        let dirty = editing && self.banner_dirty(cx);
        let width = d.toast.width;
        let style = BannerStyle::resolve(&d.toast, cx.theme());
        let sample = test_card(kind);
        let content = sample_content(&sample, style, cx);
        let (anchor_x, _) = d.toast_position().normalized();
        let anchor = position_options()
            .into_iter()
            .find(|(k, _)| k.as_ref() == d.toast_position().as_str())
            .map(|(_, label)| label)
            .unwrap_or_default();
        let mut tabs = h_flex().flex_wrap().gap_1();
        for (index, (title, kind2)) in [
            ("普通", TestCard::Plain),
            ("长文", TestCard::Long),
            ("进度", TestCard::Progress),
            ("审批", TestCard::Approval),
            ("选项", TestCard::Choice),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                Button::new(("preview-sample", index))
                    .xsmall()
                    .label(title)
                    .selected(kind == kind2)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.preview.update(cx, |v, cx| {
                            *v = kind2;
                            cx.notify();
                        })
                    })),
            );
        }
        tabs = tabs.child(
            Button::new("preview-bg")
                .xsmall()
                .ghost()
                .label("背景")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.preview_plain = !this.preview_plain;
                    cx.notify();
                })),
        );
        let preview = div()
            .id("banner-preview")
            .flex()
            .when(
                width + 24. <= f32::from(window.viewport_size().width) - SIDEBAR_W - 32.,
                |row| {
                    if anchor_x == 1. {
                        row.justify_end()
                    } else if anchor_x == 0.5 {
                        row.justify_center()
                    } else {
                        row
                    }
                },
            )
            .w_full()
            .max_h(window.viewport_size().height * 0.34)
            .overflow_scroll()
            .bg(if self.preview_plain {
                rgb(0x999fa8)
            } else {
                rgb(0x6486b1)
            })
            .rounded(px(10.))
            .p_3()
            .child(
                div().w(px(width)).flex_shrink_0().child(
                    BannerCard {
                        style,
                        prepared: None,
                        item: &sample,
                        body_lines: d.toast.body_max_lines,
                        content,
                        center: None,
                        countdown: None,
                        allow_tap: false,
                        stack_count: 0,
                        full_text: style.omitted(&sample, &d.toast),
                        opacity: 1.,
                    }
                    .render(cx),
                ),
            );
        v_flex()
            .flex_shrink_0()
            .w_full()
            .px_4()
            .pb_2()
            .gap_1()
            .child(tabs)
            .child(preview)
            .when(editing, |panel| {
                panel.child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(div().text_xs().flex_1().child(format!(
                            "{anchor} · {} px · {}",
                            width,
                            if dirty {
                                "未应用"
                            } else {
                                match d.toast.backend {
                                    crate::config::ToastBackend::Island => "灵动岛",
                                    crate::config::ToastBackend::AppKit => "AppKit",
                                    crate::config::ToastBackend::Gpui => "GPUI",
                                }
                            }
                        )))
                        .child(
                            Button::new("toast-trial")
                                .xsmall()
                                .label("桌面试弹")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let d = this.draft.read(cx).clone();
                                    let sample = test_card(*this.preview.read(cx));
                                    if let Some(previous) = this.trial.take() {
                                        let _ = previous.update(cx, |_, w, _| w.remove_window());
                                    }
                                    this.native_trial = None;
                                    if d.toast.backend.uses_appkit() {
                                        this.native_trial = Some(
                                            crate::appkit_toast::Panel::trial(&d, &sample, cx),
                                        );
                                    } else {
                                        this.trial = open_trial(d, sample, cx);
                                    }
                                })),
                        )
                        .child(
                            Button::new("toast-reset")
                                .xsmall()
                                .ghost()
                                .label("恢复默认")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.draft.update(cx, |d, cx| {
                                        let style = d.toast.style;
                                        d.toast.profiles[style.index()] = Default::default();
                                        restore_layout(d, style);
                                        cx.notify();
                                    })
                                })),
                        )
                        .child(Button::new("toast-cancel").xsmall().label("撤销").on_click(
                            cx.listener(|this, _, _, cx| {
                                let current = this.center.read(cx).config.clone();
                                this.draft.update(cx, |d, cx| {
                                    *d = current;
                                    cx.notify();
                                });
                            }),
                        ))
                        .child(
                            Button::new("toast-apply")
                                .xsmall()
                                .primary()
                                .label("应用")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let d = this.draft.read(cx).clone();
                                    apply(
                                        &this.center,
                                        move |c| {
                                            c.position = d.position;
                                            c.toast = d.toast;
                                        },
                                        cx,
                                    );
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    fn banner_dirty(&self, cx: &App) -> bool {
        let draft = self.draft.read(cx);
        let config = &self.center.read(cx).config;
        draft.toast != config.toast || draft.position != config.position
    }

    fn status_bar(&self, editing: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.center.read(cx).settings_path().display().to_string();
        let (label, color) = match self.center.read(cx).config_save_state() {
            ConfigSaveState::Idle | ConfigSaveState::Saved if self.banner_dirty(cx) => {
                ("横幅草稿未应用".to_owned(), cx.theme().foreground)
            }
            ConfigSaveState::Idle if editing => (
                "横幅样式改完点「应用」，其余设置自动保存".to_owned(),
                p.secondary,
            ),
            ConfigSaveState::Idle => ("更改将自动保存".to_owned(), p.secondary),
            ConfigSaveState::Saving => ("保存中…".to_owned(), p.secondary),
            ConfigSaveState::Saved => ("已保存到设置文件".to_owned(), cx.theme().success),
            ConfigSaveState::Failed(reason) => (format!("保存失败：{reason}"), cx.theme().danger),
        };
        let failed = matches!(
            self.center.read(cx).config_save_state(),
            ConfigSaveState::Failed(_)
        );
        h_flex()
            .w_full()
            .h(px(30.))
            .flex_shrink_0()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .bg(p.window)
            .border_t_1()
            .border_color(p.separator)
            .text_size(px(12.))
            .text_color(p.secondary)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("设置文件：{path}")),
            )
            .child(div().text_color(color).child(label))
            .when(failed, |this| {
                this.child(
                    Button::new("retry-settings-save")
                        .xsmall()
                        .ghost()
                        .label("重试")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.center
                                .update(cx, |center, cx| center.retry_config_save(cx));
                        })),
                )
            })
    }
}

struct NumberFieldState {
    slider: Option<Entity<SliderState>>,
    input: Entity<InputState>,
    last: f64,
    _subscriptions: Vec<Subscription>,
}

struct TextFieldState {
    input: Entity<InputState>,
    _subscription: Subscription,
}

/// 侧栏图标：20×20 的圆角块，两端渐变，里面一个白色小图标。
fn icon_tile(icon: IconName, tint: (Hsla, Hsla)) -> impl IntoElement {
    div()
        .size(px(20.))
        .flex_shrink_0()
        .rounded(px(5.))
        .bg(linear_gradient(
            135.,
            linear_color_stop(tint.0, 0.),
            linear_color_stop(tint.1, 1.),
        ))
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(icon).xsmall().text_color(white()))
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 窗口背景是毛玻璃，只给侧栏透出来；Root 的主题底色会把它盖住，先抹掉。
        Root::update(window, cx, |root, _, _| {
            root.style().background = Some(transparent_black().into());
        });
        let p = Palette::for_theme(cx.theme());
        let query = self.query.read(cx).value().to_lowercase();
        if self
            .filter
            .as_ref()
            .is_none_or(|filter| filter.query != query)
        {
            self.filter = Some(Filter::build(&self.pages, &query));
        }
        let visible = self
            .filter
            .as_ref()
            .map(Filter::visible)
            .unwrap_or_default();
        // 搜索把当前页过滤掉时先显示第一个匹配页，选择本身留着，清空搜索就回来。
        let selected = if visible.contains(&self.selected) {
            Some(self.selected)
        } else {
            visible.first().copied()
        };
        if let Some(ix) = selected {
            self.ensure_page_resources(ix, window, cx);
        }
        if !self.focused_once {
            self.focused_once = true;
            let focus = self.panel_focus.clone();
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        let filter = self.filter.as_ref().expect("filter just built");
        h_flex()
            .id("settings-panel")
            .track_focus(&self.panel_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_panel_key(event, window, cx);
            }))
            .size_full()
            .text_size(px(13.))
            .text_color(p.label)
            .child(self.sidebar(&visible, selected, &p, cx))
            .child(self.content(selected, filter, &p, window, cx))
    }
}

// ── 页 ────────────────────────────────────────────────────────────────────

fn link_cli(binary: &std::path::Path, home: &std::path::Path) -> std::io::Result<()> {
    let dir = home.join(".local/bin");
    if !binary.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "未找到随应用安装的 mdn",
        ));
    }
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("mdn");
    if std::fs::read_link(&path).is_ok_and(|target| target == binary) {
        return Ok(());
    }
    std::os::unix::fs::symlink(binary, path)
}

fn quick_start() -> Group {
    const EXAMPLES: [(&str, &str); 4] = [
        ("复制连通检查", "~/.local/bin/mdn status"),
        ("复制任务示例", "~/.local/bin/mdn wrap --track -- sleep 3"),
        (
            "复制审批示例",
            "~/.local/bin/mdn ask --title '继续构建？' --action 继续 --action 取消 --wait 60",
        ),
        (
            "仅失败时提醒",
            "~/.local/bin/mdn wrap --only-fail -- cargo test",
        ),
    ];
    Group::new()
        .title("快速接入")
        .footer("安装到 ~/.local/bin/mdn，不覆盖已有文件。将该目录加入 PATH 后，在终端粘贴示例。")
        .row(
            Row::element(|_, _| {
                let install = Button::new("install-cli")
                    .small()
                    .outline()
                    .label("安装 mdn")
                    .on_click(|_, window, cx| {
                        let result = std::env::current_exe().and_then(|app| {
                            let home = std::env::var_os("HOME")
                                .ok_or_else(|| std::io::Error::other("未找到主目录"))?;
                            link_cli(&app.with_file_name("mdn"), std::path::Path::new(&home))
                        });
                        let text = match result {
                            Ok(()) => "已安装到 ~/.local/bin/mdn".to_owned(),
                            Err(e) => format!("未安装 mdn · {e}"),
                        };
                        drop(window.prompt(PromptLevel::Info, &text, None, &["好"], cx));
                    });
                let examples = EXAMPLES.into_iter().map(|(label, cmd)| {
                    Button::new(label)
                        .small()
                        .ghost()
                        .label(label)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(cmd.into()))
                        })
                });
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(install)
                    .children(examples)
                    .into_any_element()
            })
            .keywords(["快速接入", "安装", "命令行", "mdn", "CLI", "测试", "终端"]),
        )
}

fn general_page(center: &Entity<NotificationCenter>) -> Page {
    Page::new("通用", IconName::Settings, (0xADADB5, 0x77777F))
        .group(quick_start())
        .group(
            Group::new()
                .title("测试")
                .footer("发一条通知看看横幅和历史面板的样子，不用敲 curl。静默时它只会进历史。")
                .row(
                    Row::element({
                        let center = center.clone();
                        move |_, _| test_cards(&center).into_any_element()
                    })
                    .keywords(["测试", "通知", "横幅", "预览"]),
                ),
        )
        .group(
            Group::new()
                .title("启动与隐私")
                .row(
                    Row::new(
                        "启动时检查更新",
                        switch_field(center, |c| c.check_updates, |c, v| c.check_updates = v),
                    )
                    .description("向 GitHub 查询正式版本。发现新版本时提示，手动确认下载。"),
                )
                .row(
                    Row::new(
                        "横幅跟随鼠标所在屏幕",
                        switch_field(center, |c| c.follow_pointer, |c, v| c.follow_pointer = v),
                    )
                    .description("新一叠通知到达时选屏，操作期间保持原位"),
                )
                .row(
                    Row::new(
                        "开机自启",
                        switch_field(center, |c| c.launch_at_login, |c, v| c.launch_at_login = v),
                    )
                    .description("需要打成 .app 才有 bundle；`cargo run` 的裸二进制注册不上")
                    .keywords(["登录", "启动", "login"]),
                )
                .row(
                    Row::new(
                        "录屏时隐藏内容",
                        switch_field(
                            center,
                            |c| c.privacy.redact_when_captured,
                            |c, v| c.privacy.redact_when_captured = v,
                        ),
                    )
                    .description("录制或共享期间，横幅隐藏正文、来源和动作。通知中心保留原文。")
                    .keywords(["录屏", "共享", "隐私"]),
                ),
        )
        .group(
            Group::new()
                .title("历史")
                .row(
                    Row::new(
                        "保留天数",
                        number_field(
                            center,
                            number_options(0., 3650., 1.),
                            |c| c.history_days as f64,
                            |c, v| c.history_days = v.round() as u32,
                        ),
                    )
                    .description("0 不按时间清理。置顶、活动任务和提醒除外，仍受总条数限制"),
                )
                .row(
                    Row::new(
                        "保留条数",
                        number_field(
                            center,
                            number_options(1.0, 10_000.0, 10.0),
                            |c| c.history_limit as f64,
                            |c, v| c.history_limit = v.round() as usize,
                        ),
                    )
                    .description("历史列表最多留多少条；屏上的卡片不受这个数限制")
                    .keywords(["历史", "history"]),
                )
                .row(
                    Row::new(
                        "面板宽度",
                        number_field(
                            center,
                            number_options(280.0, 1600.0, 1.0),
                            |c| to_field(c.history_window.width),
                            |c, v| c.history_window.width = from_field(v),
                        ),
                    )
                    .description("历史面板窗口的初始宽度（像素）"),
                )
                .row(
                    Row::new(
                        "面板高度",
                        number_field(
                            center,
                            number_options(240.0, 1600.0, 1.0),
                            |c| to_field(c.history_window.height),
                            |c, v| c.history_window.height = from_field(v),
                        ),
                    )
                    .description("历史面板窗口的初始高度（像素）"),
                ),
        )
}

fn known_sources(actor: &NotificationCenter) -> std::collections::BTreeSet<String> {
    actor
        .history()
        .iter()
        .filter(|m| !m.sensitive)
        .filter_map(|m| m.source.clone())
        .chain(actor.config.source_policies.keys().cloned())
        .collect()
}

fn source_rules(center: &Entity<NotificationCenter>) -> Group {
    use crate::config::SourcePolicy;
    let center = center.clone();
    Group::new()
        .title("来源规则")
        .footer("按发送方提供的来源名称匹配。仅失败模式会拦下审批。")
        .row(
            Row::element(move |_, cx| {
                let actor = center.read(cx);
                let names = known_sources(actor);
                v_flex()
                    .gap_2()
                    .when(names.is_empty(), |v| {
                        v.child("收到带来源的通知后，可在此设置提醒规则")
                    })
                    .children(names.into_iter().map(|name| {
                        let center = center.clone();
                        let current = actor
                            .config
                            .source_policies
                            .get(&name)
                            .copied()
                            .unwrap_or_default();
                        let choices = [
                            (SourcePolicy::Normal, "跟随模式"),
                            (SourcePolicy::Failures, "仅失败"),
                            (SourcePolicy::History, "仅历史"),
                        ];
                        let label = choices.iter().find(|(p, _)| *p == current).unwrap().1;
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .child(
                                Button::new(SharedString::from(format!("source-{name}")))
                                    .small()
                                    .outline()
                                    .dropdown_caret(true)
                                    .label(label)
                                    .dropdown_menu(move |menu, _, _| {
                                        choices.into_iter().fold(menu, |menu, (policy, text)| {
                                            let center = center.clone();
                                            let name = name.clone();
                                            menu.item(
                                                PopupMenuItem::new(text)
                                                    .checked(policy == current)
                                                    .on_click(move |_, _, cx| {
                                                        apply(
                                                            &center,
                                                            |c| {
                                                                if policy == SourcePolicy::Normal {
                                                                    c.source_policies.remove(&name);
                                                                } else {
                                                                    c.source_policies.insert(
                                                                        name.clone(),
                                                                        policy,
                                                                    );
                                                                }
                                                            },
                                                            cx,
                                                        )
                                                    }),
                                            )
                                        })
                                    }),
                            )
                    }))
                    .into_any_element()
            })
            .keywords(["来源", "规则", "静音", "失败"]),
        )
}

fn notify_page(center: &Entity<NotificationCenter>) -> Page {
    use crate::config::FocusMode;
    Page::new("通知", IconName::BellRing, (0xFF6B6B, 0xD92D3A))
        .group(
            Group::new()
                .title("停留与计时")
                .row(
                    Row::new(
                        "默认停留时长",
                        number_field(
                            center,
                            number_options(1.0, 60.0, 0.5),
                            |c| c.dwell_seconds,
                            |c, v| c.dwell_seconds = v,
                        ),
                    )
                    .description("发送方没给 timeout 时，横幅停留多少秒")
                    .keywords(["timeout", "停留", "倒计时"]),
                )
                .row(
                    Row::new(
                        "动作保持时长",
                        number_field(
                            center,
                            number_options(0.0, 86_400.0, 30.0),
                            |c| c.timing.action_hold_seconds,
                            |c, v| c.timing.action_hold_seconds = v,
                        ),
                    )
                    .description("带按钮的通知没人理时，倒计时先挂起多久")
                    .keywords(["保持", "hold"]),
                )
                .row(
                    Row::new(
                        "critical 自动老化",
                        switch_field(
                            center,
                            |c| c.age_out_criticals,
                            |c, v| c.age_out_criticals = v,
                        ),
                    )
                    .description("critical 挂太久就降级成普通倒计时；关掉则一直等处理")
                    .keywords(["critical", "老化", "关键"]),
                )
                .row(
                    Row::new(
                        "critical 静默倒计时",
                        number_field(
                            center,
                            number_options(0.0, 86_400.0, 30.0),
                            |c| c.timing.critical_idle_seconds,
                            |c, v| c.timing.critical_idle_seconds = v,
                        ),
                    )
                    .description("critical 老化降级后，按住不动多久才真正走")
                    .keywords(["critical", "idle"]),
                )
                .row(
                    Row::new(
                        "关键通知收起倒计时",
                        number_field(
                            center,
                            number_options(0.0, 86_400.0, 30.0),
                            |c| c.timing.critical_snooze_seconds,
                            |c, v| c.timing.critical_snooze_seconds = v,
                        ),
                    )
                    .description("点「倒计时收起」后的停留时间")
                    .keywords(["稍后", "snooze", "critical"]),
                ),
        )
        .group(
            Group::new().title("专注模式").row(
                Row::new("通知方式", dropdown_field(
                    center,
                    FocusMode::ALL.into_iter().map(|m| (m.label().into(), m.label().into())).collect(),
                    |c| c.focus_mode.label().into(),
                    |c, v| {
                        if let Some(mode) = FocusMode::ALL.into_iter().find(|m| m.label() == v) {
                            c.focus_mode = mode;
                        }
                    },
                ))
                .description("编程保留任务结果和重要通知。专注只提醒关键、失败和审批。演示同时隐藏内容。勿扰只记历史。")
                .keywords(["专注", "编程", "演示", "勿扰"]),
            ),
        )
        .group(source_rules(center))
        .group(
            Group::new().title("系统通知").row(
                Row::new(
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
                .description("卡片没上屏时，要不要补发一条系统通知")
                .keywords(["镜像", "mirror", "系统"]),
            ),
        )
        .group(
            Group::new()
                .title("定时静默")
                .footer("每天的固定时间段不上屏（只进历史）。跨午夜也算，比如 22:00 到 08:00。")
                .row(
                    Row::new(
                        "启用",
                        switch_field(
                            center,
                            |c| c.quiet_hours.enabled,
                            |c, v| c.quiet_hours.enabled = v,
                        ),
                    )
                    .keywords(["静默", "勿扰", "quiet", "夜间"]),
                )
                .row(
                    Row::new(
                        "开始",
                        text_field(
                            center,
                            |c| c.quiet_hours.start.clone(),
                            |c, v| c.quiet_hours.start = v,
                        ),
                    )
                    .description("HH:MM，24 小时制"),
                )
                .row(
                    Row::new(
                        "结束",
                        text_field(
                            center,
                            |c| c.quiet_hours.end.clone(),
                            |c, v| c.quiet_hours.end = v,
                        ),
                    )
                    .description("HH:MM，24 小时制；写坏了会收回缺省值"),
                ),
        )
        .group(
            Group::new()
                .title("声音")
                .footer(
                    "默认安静。打开后按紧急度放一声系统提示音；卡片没上屏（静默拦下）时不出声。",
                )
                .row(Row::new(
                    "播放提示音",
                    switch_field(center, |c| c.sound.enabled, |c, v| c.sound.enabled = v),
                ))
                .row(
                    Row::new(
                        "关键通知",
                        dropdown_field(
                            center,
                            sound_options(),
                            |c| c.sound.critical.clone().unwrap_or_else(|| "无".into()),
                            |c, v| c.sound.critical = (v != "无").then_some(v),
                        ),
                    )
                    .description("critical 的声音"),
                )
                .row(
                    Row::new(
                        "普通通知",
                        dropdown_field(
                            center,
                            sound_options(),
                            |c| c.sound.normal.clone().unwrap_or_else(|| "无".into()),
                            |c, v| c.sound.normal = (v != "无").then_some(v),
                        ),
                    )
                    .description("normal 的声音"),
                )
                .row(
                    Row::new(
                        "低优先级",
                        dropdown_field(
                            center,
                            sound_options(),
                            |c| c.sound.low.clone().unwrap_or_else(|| "无".into()),
                            |c, v| c.sound.low = (v != "无").then_some(v),
                        ),
                    )
                    .description("low 的声音；缺省无声"),
                ),
        )
}

fn draft_number(
    draft: &Entity<Config>,
    options: NumberFieldOptions,
    get: fn(&Config) -> f64,
    set: fn(&mut Config, f64),
) -> Field {
    let reader = draft.clone();
    let writer = draft.clone();
    Field::Number {
        options,
        read: Rc::new(move |cx| get(reader.read(cx))),
        write: Rc::new(move |v, cx| {
            writer.update(cx, |d, cx| {
                set(d, v);
                cx.notify();
            })
        }),
    }
}
fn draft_choice(
    draft: &Entity<Config>,
    options: Vec<(SharedString, SharedString)>,
    get: fn(&Config) -> String,
    set: fn(&mut Config, String),
) -> Field {
    let reader = draft.clone();
    let writer = draft.clone();
    Field::Dropdown {
        options: Rc::new(move |_| options.clone()),
        scrollable: false,
        read: Rc::new(move |cx| get(reader.read(cx)).into()),
        write: Rc::new(move |v, cx| {
            writer.update(cx, |d, cx| {
                set(d, v.to_string());
                cx.notify();
            })
        }),
    }
}
fn choose_style(d: &mut Config, style: ToastStyle) {
    if d.toast.style == style {
        return;
    }
    let previous = d.toast.style.index();
    d.toast.profiles[previous].layout = Some(crate::config::ToastLayout {
        position: d.position,
        width: d.toast.width,
        margin: d.toast.margin,
        lines: d.toast.body_max_lines,
        inset: d.toast.corner_inset,
        shadow: d.toast.shadow_pad,
    });
    restore_layout(d, style);
}
fn restore_layout(d: &mut Config, style: ToastStyle) {
    d.toast.style = style;
    let i = style.index();
    if let Some(layout) = d.toast.profiles[i].layout.take() {
        d.position = layout.position;
        d.toast.width = layout.width;
        d.toast.margin = layout.margin;
        d.toast.body_max_lines = layout.lines;
        d.toast.corner_inset = layout.inset;
        d.toast.shadow_pad = layout.shadow;
        return;
    }
    d.toast.body_max_lines = 2;
    d.toast.corner_inset = 12.;
    d.toast.shadow_pad = 16.;
    let mac = d.toast.backend.mac_layout();
    (d.toast.width, d.toast.margin) = [mac, (364., 12.), (360., 12.), (382., 8.)][i];
    d.position = if matches!(style, ToastStyle::Windows10 | ToastStyle::Windows11) {
        ToastPosition::BottomRight
    } else {
        ToastPosition::TopRight
    };
}
type PickerSlot = Rc<RefCell<Option<Entity<ColorPickerState>>>>;

fn banner_page(center: &Entity<Config>, palette: &[PickerSlot]) -> Page {
    use crate::config::ToastBackend;
    let mut skin = Group::new()
        .sliders()
        .title("横幅样式")
        .footer("配色按明暗模式分别保存。可在外观页切换明暗模式。")
        .row(
            Row::new(
                "横幅实现",
                draft_choice(
                    center,
                    vec![
                        ("gpui".into(), "GPUI".into()),
                        ("appkit".into(), "AppKit（实验）".into()),
                        ("island".into(), "灵动岛（AppKit）".into()),
                    ],
                    |d| {
                        match d.toast.backend {
                            ToastBackend::Gpui => "gpui",
                            ToastBackend::AppKit => "appkit",
                            ToastBackend::Island => "island",
                        }
                        .into()
                    },
                    |d, v| {
                        d.toast.select_backend(match v.as_str() {
                            "island" => ToastBackend::Island,
                            "appkit" => ToastBackend::AppKit,
                            _ => ToastBackend::Gpui,
                        })
                    },
                ),
            )
            .description("灵动岛固定在屏幕顶部中央，悬停展开。上方为 GPUI 示意，点「桌面试弹」查看原生效果。")
            .keywords(["AppKit", "GPUI", "原生", "渲染", "灵动岛", "island"]),
        )
        .row(Row::new(
            "系统风格",
            draft_choice(
                center,
                [
                    ("macOS", "macOS"),
                    ("windows11", "Windows 11"),
                    ("windows10", "Windows 10"),
                    ("legacy", "沿用应用主题"),
                ]
                .into_iter()
                .map(|(v, l)| (v.into(), l.into()))
                .collect(),
                |d| d.toast.style.key().to_owned(),
                |d, v| {
                    choose_style(
                        d,
                        match v.as_str() {
                            "windows11" => ToastStyle::Windows11,
                            "windows10" => ToastStyle::Windows10,
                            "legacy" => ToastStyle::Legacy,
                            _ => ToastStyle::MacOs,
                        },
                    )
                },
            ),
        ));
    for (index, (title, min, max)) in [
        ("卡片圆角", 0., 48.),
        ("正文字号", 10., 32.),
        ("内边距", 6., 32.),
        ("不透明度 (%)", 60., 100.),
    ]
    .into_iter()
    .enumerate()
    {
        let reader = center.clone();
        let writer = center.clone();
        skin = skin.row(Row::new(
            title,
            Field::Number {
                options: number_options(min, max, 1.),
                read: Rc::new(move |cx| {
                    let style = BannerStyle::resolve(&reader.read(cx).toast, cx.theme());
                    [style.radius, style.size, style.padding, style.opacity][index] as f64
                }),
                write: Rc::new(move |v, cx| {
                    writer.update(cx, |d, cx| {
                        let p = &mut d.toast.profiles[d.toast.style.index()];
                        let slot = match index {
                            0 => &mut p.radius,
                            1 => &mut p.font_size,
                            2 => &mut p.padding,
                            _ => &mut p.opacity,
                        };
                        *slot = Some(v as f32);
                        cx.notify();
                    })
                }),
            },
        ));
    }
    for (index, title) in ["横幅背景", "标题颜色", "正文颜色", "进度颜色"]
        .into_iter()
        .enumerate()
    {
        let slot = palette[index].clone();
        let draft = center.clone();
        skin = skin.row(Row::new(
            title,
            Field::Element(Rc::new(move |window, cx| {
                let Some(picker) = slot.borrow().clone() else {
                    return div().into_any_element();
                };
                let style = BannerStyle::resolve(&draft.read(cx).toast, cx.theme());
                let mut color = [style.background, style.ink, style.secondary, style.accent][index];
                if index == 0 {
                    color.a = 1.;
                }
                if picker.read(cx).value() != Some(color) {
                    picker.update(cx, |s, cx| s.set_value(color, window, cx));
                }
                ColorSelect::new(&picker)
                    .accessibility_label(title)
                    .w(px(164.))
                    .into_any_element()
            })),
        ));
    }
    Page::new("横幅", IconName::AppWindow, (0x5AA9FF, 0x1E6FE8))
        .group(skin)
        .group(
            Group::new()
                .sliders()
                .title("灵动岛触发")
                .footer("触发区从屏幕顶部中央向两侧和下方延伸。快速划过不会展开，移出后 180 毫秒内返回会保持展开。")
                .row(
                    Row::new(
                        "触发区宽度（pt）",
                        draft_number(
                            center,
                            number_options(40.0, 600.0, 10.0),
                            |c| c.toast.island_trigger_width as f64,
                            |c, v| c.toast.island_trigger_width = v.round() as u32,
                        ),
                    )
                    .description("左右对称，默认 240 pt")
                    .keywords(["灵动岛", "触发范围", "延迟", "悬停", "误触"]),
                )
                .row(
                    Row::new(
                        "触发区高度（pt）",
                        draft_number(
                            center,
                            number_options(4.0, 80.0, 2.0),
                            |c| c.toast.island_trigger_height as f64,
                            |c, v| c.toast.island_trigger_height = v.round() as u32,
                        ),
                    )
                    .description("从屏幕顶边向下，默认 28 pt")
                    .keywords(["灵动岛", "触发范围", "延迟", "悬停", "误触"]),
                )
                .row(
                    Row::new(
                        "停留时间（毫秒）",
                        draft_number(
                            center,
                            number_options(0.0, 1500.0, 50.0),
                            |c| c.toast.island_trigger_delay_ms as f64,
                            |c, v| c.toast.island_trigger_delay_ms = v.round() as u32,
                        ),
                    )
                    .description("默认 250 毫秒，设为 0 立即展开")
                    .keywords(["灵动岛", "触发范围", "延迟", "悬停", "误触"]),
                ),
        )
        .group(
            Group::new()
                .sliders()
                .title("位置与尺寸")
                .row(
                    Row::new(
                        "卡片位置",
                        draft_choice(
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
                    .description("切换到灵动岛时保留此设置，切回其他横幅后生效")
                    .keywords(["位置", "position", "角落"]),
                )
                .row(
                    Row::new(
                        "宽度",
                        draft_number(
                            center,
                            number_options(160.0, 1200.0, 1.0),
                            |c| to_field(c.toast.width),
                            |c, v| c.toast.width = from_field(v),
                        ),
                    )
                    .keywords(["宽度", "width"]),
                )
                .row(
                    Row::new(
                        "屏幕边距",
                        draft_number(
                            center,
                            number_options(0.0, 80.0, 1.0),
                            |c| to_field(c.toast.margin),
                            |c, v| c.toast.margin = from_field(v),
                        ),
                    )
                    .description("卡片离屏幕边缘的距离")
                    .keywords(["边距", "margin"]),
                )
                .row(
                    Row::new(
                        "上沿留白",
                        draft_number(
                            center,
                            number_options(0.0, 64.0, 1.0),
                            |c| to_field(c.toast.corner_inset),
                            |c, v| c.toast.corner_inset = from_field(v),
                        ),
                    )
                    .description("实际留白不会小于圆角加 4px，否则上圆角会被裁成直角")
                    .keywords(["留白", "圆角", "inset"]),
                )
                .row(
                    Row::new(
                        "阴影余量",
                        draft_number(
                            center,
                            number_options(0.0, 64.0, 1.0),
                            |c| to_field(c.toast.shadow_pad),
                            |c, v| c.toast.shadow_pad = from_field(v),
                        ),
                    )
                    .description("卡片阴影伸出窗口下沿的余量")
                    .keywords(["阴影", "shadow"]),
                ),
        )
        .group(
            Group::new().sliders().title("内容").row(
                Row::new(
                    "正文最大行数",
                    draft_number(
                        center,
                        number_options(1.0, 20.0, 1.0),
                        |c| c.toast.body_max_lines as f64,
                        |c, v| c.toast.body_max_lines = v.round() as usize,
                    ),
                )
                .keywords(["正文", "行数", "body"]),
            ),
        )
}

/// 通知与横幅合成一页：横幅各组写草稿、要点「应用」，整块放在页首，
/// 预览和「应用」就在它们上面；其余通知设置即时生效，接在后面。
fn notify_banner_page(
    center: &Entity<NotificationCenter>,
    draft: &Entity<Config>,
    palette: &[PickerSlot],
) -> Page {
    banner_page(draft, palette).absorb(
        "通知与横幅",
        IconName::BellRing,
        (0xFF6B6B, 0xD92D3A),
        notify_page(center),
    )
}

fn appearance_page(
    center: &Entity<NotificationCenter>,
    font_names: Rc<RefCell<Option<Rc<Vec<String>>>>>,
    color_pickers: &[PickerSlot],
) -> Page {
    let mut page = Page::new("外观", IconName::Palette, (0xD08CFF, 0x8E3BD9)).group(
        Group::new()
            .title("主题")
            .row(
                Row::new(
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
                )
                .keywords(["深色", "浅色", "dark", "light"]),
            )
            .row(
                Row::new("字体", font_family_field(center, font_names))
                    .description("从本机已安装的字体里选。跟随默认用组件库的字体")
                    .keywords(["字体", "font"]),
            )
            .row(Row::new(
                "字号",
                theme_number_field(
                    center,
                    number_options(10.0, 32.0, 1.0),
                    |t| t.font_size,
                    |t, v| t.font_size = Some(v),
                    |cx| f32::from(cx.theme().font_size),
                ),
            ))
            .row(Row::new(
                "圆角",
                theme_number_field(
                    center,
                    number_options(0.0, 32.0, 1.0),
                    |t| t.radius,
                    |t, v| t.radius = Some(v),
                    |cx| f32::from(cx.theme().radius),
                ),
            ))
            .row(
                Row::new(
                    "通知卡片圆角",
                    theme_number_field(
                        center,
                        number_options(0.0, 48.0, 1.0),
                        |t| t.radius_lg,
                        |t, v| t.radius_lg = Some(v),
                        |cx| f32::from(cx.theme().radius_lg),
                    ),
                )
                .keywords(["横幅", "卡片", "圆角"]),
            ),
    );

    for (index, (title, fields)) in COLOR_GROUPS.into_iter().enumerate() {
        let mut group = Group::new().title(title);
        if index == 0 {
            group = group.footer("不选则沿用组件库默认。每一项的「默认」只清掉这一项。");
        }
        for &field in fields {
            group = group.row(color_item(
                center,
                &COLOR_FIELDS[field],
                color_pickers[field].clone(),
            ));
        }
        page = page.group(group);
    }

    page
}

/// 脚本工坊那一页。
fn workshop_page(slot: &Rc<RefCell<Option<Entity<crate::workshop_view::WorkshopState>>>>) -> Page {
    let slot = slot.clone();
    Page::new("脚本", IconName::Code, (0xFFB65C, 0xF08C00)).group(
        Group::new()
            .title("脚本工坊")
            .footer(
                "脚本是本机文件（MacDesktopNotify/scripts）。在这里写、跑一遍、存回去；跑的时候推不了通知，只看日志与返回值",
            )
            .row(
                Row::element(move |_, cx| {
                    let Some(workshop) = slot.borrow().clone() else {
                        return div().into_any_element();
                    };
                    crate::workshop_view::render(&workshop, cx).into_any_element()
                })
                .keywords(["脚本", "script", "工坊"]),
            ),
    )
}

/// 接口与脚本合成一页。
fn automation_page(
    center: &Entity<NotificationCenter>,
    slot: &Rc<RefCell<Option<Entity<crate::workshop_view::WorkshopState>>>>,
) -> Page {
    api_page(center).absorb(
        "自动化",
        IconName::Plug,
        (0x3FD9CC, 0x0E9F95),
        workshop_page(slot),
    )
}

fn api_page(center: &Entity<NotificationCenter>) -> Page {
    Page::new("接口", IconName::Plug, (0x3FD9CC, 0x0E9F95))
        .group(
            Group::new()
                .title("本地接口")
                .footer("监听器在启动时绑定；改完这几项要重启应用才生效。")
                .row(
                    Row::element(|_, cx| listener_status(cx).into_any_element())
                        .keywords(["监听", "HTTP", "socket", "端口", "状态"]),
                )
                .row(
                    Row::new(
                        "启用 HTTP",
                        switch_field(center, |c| c.http_enabled, |c, v| c.http_enabled = v),
                    )
                    .keywords(["http", "端口", "监听"]),
                )
                .row(
                    Row::new(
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
                .row(
                    Row::new(
                        "启用 Unix socket",
                        switch_field(center, |c| c.socket_enabled, |c, v| c.socket_enabled = v),
                    )
                    .keywords(["socket", "unix"]),
                ),
        )
        .group(
            Group::new().title("调用权限").row(Row::new("允许接口调用脚本",switch_field(center,|c|c.ingress.allow_script_requests,|c,v|c.ingress.allow_script_requests=v)).description("关闭后拒绝接口执行、推送回填和脚本动作。已配置的入口钩子和定时探针仍会运行。")),
        )
        .group(
            Group::new().title("链接").row(
                Row::new(
                    "额外放行的 URL scheme",
                    text_field(
                        center,
                        |c| c.allowed_url_schemes.join(", "),
                        |c, v| {
                            c.allowed_url_schemes = v
                                .split(',')
                                .map(|s| s.trim().to_owned())
                                .filter(|s| !s.is_empty())
                                .collect();
                        },
                    ),
                )
                .description(
                    "逗号分隔，例如 vscode, slack。默认只有 http/https/mailto 与回执按钮能点开；file、javascript、data 永远放行不了",
                )
                .keywords(["链接", "url", "scheme", "放行"]),
            ),
        )
}

// ── 测试卡 ────────────────────────────────────────────────────────────────

/// 设置页「测试」能发的几种卡。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TestCard {
    Long,
    Plain,
    Progress,
    Approval,
    Choice,
}

/// 回执按钮：点了写 `acks/<token>.json`，不打开任何链接，也不发任何网络请求。
fn ack_action(
    label: &str,
    token: &str,
    wants_comment: bool,
    style: ActionStyle,
    options: Vec<ActionOption>,
) -> NotificationAction {
    let url = if wants_comment {
        format!("notch-notify://ack?token={token}&input=1")
    } else {
        format!("notch-notify://ack?token={token}")
    };
    NotificationAction {
        label: label.into(),
        kind: ActionKind::Url { url },
        wants_comment,
        options,
        style,
    }
}

/// 独立的短时试弹窗口。没有通知中心引用，不能送出真实动作。
struct TrialBanner {
    config: Config,
    sample: CardPayload,
    started: std::time::Instant,
}
impl Render for TrialBanner {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Root::update(window, cx, |root, _, _| {
            root.style().background = Some(transparent_black().into())
        });
        let d = &self.config;
        let style = BannerStyle::resolve(&d.toast, cx.theme());
        let inset = px(d.toast.margin + d.toast.corner_clearance(f32::from(cx.theme().radius_lg)));
        let bottom = d.position.is_bottom();
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.started);
        let t = if cx.reduce_motion() {
            1.
        } else {
            crate::toast::enter_progress(
                elapsed,
                crate::toast::enter_duration(&d.toast, d.position),
            )
        };
        if t < 1. {
            window.request_animation_frame();
        }
        let (dx, dy) = crate::toast::entry_vector(style.kind, d.position, d.toast.width);
        let card = BannerCard {
            style,
            prepared: None,
            item: &self.sample,
            body_lines: d.toast.body_max_lines,
            content: sample_content(&self.sample, style, cx),
            center: None,
            countdown: None,
            allow_tap: false,
            stack_count: 0,
            full_text: style.omitted(&self.sample, &d.toast),
            opacity: crate::toast::enter_opacity(t),
        }
        .render(cx);
        let pad = px(d.toast.shadow_pad);
        let max = crate::toast::primary_visible_bounds(cx).size.height;
        let panel = div()
            .id("trial-dismiss")
            .absolute()
            .w_full()
            .left(px(dx * (1. - t)))
            .child(card)
            .on_click(|_, window, _| window.remove_window())
            .on_prepaint(move |bounds, window, _| {
                let target = (bounds.size.height + inset + pad).min(max);
                if !bottom && (window.viewport_size().height - target).abs() > px(1.) {
                    window.on_next_frame(move |window, _| {
                        window.resize(size(bounds.size.width, target))
                    });
                }
            });
        div().size_full().child(if bottom {
            panel.bottom(inset - px(dy * (1. - t)))
        } else {
            panel.top(inset + px(dy * (1. - t)))
        })
    }
}
fn open_trial(config: Config, sample: CardPayload, cx: &mut App) -> Option<AnyWindowHandle> {
    let mut bounds = crate::toast::toast_window_bounds(
        config.position,
        crate::toast::primary_visible_bounds(cx),
        &config.toast,
    );
    if !config.position.is_bottom() {
        bounds.size.height = px(260.);
    }
    let (handle, _) = gpui_kit::open_window(
        crate::toast::toast_window_options(bounds),
        cx,
        move |window, cx| {
            crate::toast::disable_window_shadow(window);
            cx.new(|cx| TrialBanner {
                config,
                sample,
                started: cx.background_executor().now(),
            })
        },
    )
    .map_err(|e| eprintln!("无法打开试弹窗口：{e}"))
    .ok()?;
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_secs(5))
            .await;
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    })
    .detach();
    Some(handle)
}

fn sample_content(sample: &CardPayload, style: BannerStyle, cx: &App) -> Option<AnyElement> {
    if !sample.actions.is_empty() {
        Some(crate::card::banner_actions(
            &WeakEntity::new_invalid(),
            sample.id,
            &sample.actions,
            Anchor::TopRight,
            false,
            (style.kind == ToastStyle::MacOs).then_some(cx),
        ))
    } else {
        None
    }
}

fn test_card(kind: TestCard) -> CardPayload {
    match kind {
        TestCard::Long=>CardPayload{body_markdown:"集成测试在连接数据库时超时，已重试三次。请检查测试环境的连接配置和服务日志，修复后重新运行构建。".repeat(3),group:Some("BuildKit".into()),..CardPayload::minimal("构建失败")},
        TestCard::Plain => CardPayload {
            body_markdown: "本机测试包已生成，可以开始试用了 🎉".into(),
            timeout: Some(8.0),
            ..CardPayload::minimal("构建完成")
        },
        TestCard::Progress => CardPayload {
            body_markdown: "正在编译主分支的最新改动。".into(),
            group: Some("demo".into()),
            tags: vec!["demo".into()],
            island: Some(StatusLine {
                text: Some("编译".into()),
                icon: None,
                progress: Some(0.42),
            }),
            timeout: Some(20.0),
            ..CardPayload::minimal("构建进度")
        },
        TestCard::Approval => CardPayload {
            body_markdown: "是否将这次构建发布到测试环境？".into(),
            urgency: Urgency::Critical,
            group: Some("demo".into()),
            tags: vec!["demo".into()],
            actions: vec![
                ack_action(
                    "允许",
                    "demo-approve",
                    false,
                    ActionStyle::Primary,
                    Vec::new(),
                ),
                ack_action("驳回", "demo-reject", true, ActionStyle::Danger, Vec::new()),
            ],
            ..CardPayload::minimal("发布审批")
        },
        TestCard::Choice => CardPayload {
            body_markdown:
                "选择部署环境，可附上批注。确认后，环境和批注会一起写入回执。".into(),
            group: Some("demo".into()),
            tags: vec!["demo".into()],
            timeout: Some(60.0),
            actions: vec![ack_action(
                "部署",
                "demo-deploy",
                true,
                ActionStyle::Primary,
                vec![
                    ActionOption {
                        label: "预发".into(),
                        value: "staging".into(),
                    },
                    ActionOption {
                        label: "生产".into(),
                        value: "prod".into(),
                    },
                ],
            )],
            ..CardPayload::minimal("部署到哪个环境？")
        },
    }
}

/// 设置页「测试」的四个按钮。卡片走和 API 一样的投递入口，所以横幅、历史、
/// 决策记录看到的都是真实行为。
fn test_cards(center: &Entity<NotificationCenter>) -> gpui_kit::Div {
    let button = |id: &'static str, label: &'static str, kind: TestCard| {
        let center = center.clone();
        Button::new(id)
            .small()
            .outline()
            .label(label)
            .on_click(move |_, _, cx| {
                center.update(cx, |center, cx| {
                    center.handle_command(Command::Deliver(Box::new(test_card(kind)), None), cx)
                });
            })
    };
    h_flex()
        .flex_wrap()
        .gap(px(6.))
        .child(button("test-plain", "普通", TestCard::Plain))
        .child(button("test-progress", "带进度", TestCard::Progress))
        .child(button("test-approval", "关键审批", TestCard::Approval))
        .child(button("test-choice", "带选项", TestCard::Choice))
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
            .gap(px(2.))
            .text_size(px(11.))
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
        .gap(px(4.))
        .child(line(http_text, http_error))
        .child(line(socket_text, socket_error))
        .when_some(socket_notice, |this, notice| {
            this.child(
                div()
                    .text_size(px(11.))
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
    crate::app::sync_window_config(cx);
}

fn switch_field(
    center: &Entity<NotificationCenter>,
    get: fn(&Config) -> bool,
    set: fn(&mut Config, bool),
) -> Field {
    let reader = center.clone();
    let writer = center.clone();
    Field::Switch {
        read: Rc::new(move |cx: &App| get(&reader.read(cx).config)),
        write: Rc::new(move |value: bool, cx: &mut App| {
            apply(&writer, |config| set(config, value), cx)
        }),
    }
}

fn number_field(
    center: &Entity<NotificationCenter>,
    options: NumberFieldOptions,
    get: fn(&Config) -> f64,
    set: fn(&mut Config, f64),
) -> Field {
    let reader = center.clone();
    let writer = center.clone();
    Field::Number {
        options,
        read: Rc::new(move |cx: &App| get(&reader.read(cx).config)),
        write: Rc::new(move |value: f64, cx: &mut App| {
            apply(&writer, |config| set(config, value), cx)
        }),
    }
}

fn dropdown_field(
    center: &Entity<NotificationCenter>,
    options: Vec<(SharedString, SharedString)>,
    get: fn(&Config) -> String,
    set: fn(&mut Config, String),
) -> Field {
    let reader = center.clone();
    let writer = center.clone();
    Field::Dropdown {
        options: Rc::new(move |_| options.clone()),
        scrollable: false,
        read: Rc::new(move |cx: &App| SharedString::from(get(&reader.read(cx).config))),
        write: Rc::new(move |value: SharedString, cx: &mut App| {
            apply(&writer, |config| set(config, value.to_string()), cx)
        }),
    }
}

/// 一行自由文本。逗号分隔的列表也走它——设置面板不做语法解析。
fn text_field(
    center: &Entity<NotificationCenter>,
    get: fn(&Config) -> String,
    set: fn(&mut Config, String),
) -> Field {
    let reader = center.clone();
    let writer = center.clone();
    Field::Text {
        read: Rc::new(move |cx: &App| SharedString::from(get(&reader.read(cx).config))),
        write: Rc::new(move |value: SharedString, cx: &mut App| {
            apply(&writer, |config| set(config, value.to_string()), cx)
        }),
    }
}

/// 主题里的可选数字：没设置时显示当前生效的值（组件库默认）。
/// 改过之后写进文件；没碰过就一直是 `None`。
fn theme_number_field(
    center: &Entity<NotificationCenter>,
    options: NumberFieldOptions,
    get: fn(&ThemeSettings) -> Option<f32>,
    set: fn(&mut ThemeSettings, f32),
    effective: fn(&App) -> f32,
) -> Field {
    let reader = center.clone();
    let writer = center.clone();
    Field::Number {
        options,
        read: Rc::new(move |cx: &App| {
            let configured = get(&reader.read(cx).config.theme).map(to_field);
            configured.unwrap_or_else(|| f64::from(effective(cx)))
        }),
        write: Rc::new(move |value: f64, cx: &mut App| {
            apply(
                &writer,
                |config| set(&mut config.theme, from_field(value)),
                cx,
            )
        }),
    }
}

/// 字体下拉：本机字体列表第一次渲染这一行时才枚举，按当前配置补上缺失的已存字体。
fn font_family_field(
    center: &Entity<NotificationCenter>,
    font_names: Rc<RefCell<Option<Rc<Vec<String>>>>>,
) -> Field {
    let reader = center.clone();
    let options_reader = center.clone();
    let writer = center.clone();
    Field::Dropdown {
        options: Rc::new(move |cx: &App| {
            let names = {
                let cached = font_names.borrow().clone();
                match cached {
                    Some(names) => names,
                    None => {
                        let names = Rc::new(cx.text_system().all_font_names());
                        *font_names.borrow_mut() = Some(names.clone());
                        names
                    }
                }
            };
            let current = options_reader.read(cx).config.theme.font_family.clone();
            font_menu_options(&names, current.as_deref())
        }),
        scrollable: true,
        read: Rc::new(move |cx: &App| {
            SharedString::from(
                reader
                    .read(cx)
                    .config
                    .theme
                    .font_family
                    .clone()
                    .unwrap_or_default(),
            )
        }),
        write: Rc::new(move |value: SharedString, cx: &mut App| {
            let family = font_family_from_choice(&value);
            if writer.read(cx).config.theme.font_family == family {
                return;
            }
            apply(
                &writer,
                |config| config.theme.font_family = family.clone(),
                cx,
            );
        }),
    }
}

/// 色盘一行。没选过是「跟随默认」；选中写 `#RRGGBB`（半透明带 alpha）。
/// 恢复默认清掉覆盖，不把组件库当前色写进文件。
fn color_item(center: &Entity<NotificationCenter>, field: &ColorField, picker: PickerSlot) -> Row {
    let title = SharedString::from(field.title);
    let get = field.get;
    let set = field.set;
    let center_dirty = center.clone();
    let render_title = title.clone();
    let render: RenderFn = Rc::new(move |_window, cx| {
        let Some(picker_render) = picker.borrow().clone() else {
            return div().into_any_element();
        };
        let dirty = get(&center_dirty.read(cx).config.theme.colors).is_some();
        let picker_click = picker_render.clone();
        let center_click = center_dirty.clone();
        h_flex()
            .gap(px(8.))
            .items_center()
            .child(
                ColorSelect::new(&picker_render)
                    .placeholder("跟随默认")
                    .accessibility_label(render_title.clone())
                    .w(px(200.)),
            )
            .when(dirty, |row| {
                row.child(
                    Button::new(SharedString::from(format!("color-reset-{render_title}")))
                        .label("默认")
                        .ghost()
                        .small()
                        .on_click(move |_, window, cx| {
                            reset_color(&picker_click, &center_click, get, set, window, cx);
                        }),
                )
            })
            .into_any_element()
    });
    Row::new(title, Field::Element(render)).keywords(["颜色", "配色", "主题"])
}

struct ColorField {
    title: &'static str,
    get: fn(&ThemeColors) -> Option<String>,
    set: fn(&mut ThemeColors, Option<String>),
}

/// 配色按用途分组，下标指向 [`COLOR_FIELDS`]（色盘状态按同一索引对齐）。
const COLOR_GROUPS: [(&str, &[usize]); 3] = [
    ("基础", &[0, 1, 6, 7, 8]),
    ("强调", &[2, 3, 4, 5]),
    ("状态", &[9, 10, 11, 12, 13, 14, 15, 16]),
];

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
        && !merged.contains(&name)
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

/// 提示音下拉：「无」+ 系统声音名。名字写错不会出声，所以这里只列真的有的。
fn sound_options() -> Vec<(SharedString, SharedString)> {
    std::iter::once("无".to_owned())
        .chain(SYSTEM_SOUNDS.iter().map(|name| (*name).to_owned()))
        .map(|name| (SharedString::from(name.clone()), SharedString::from(name)))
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

    /// 开一个带测试窗口的面板。
    fn open_panel(
        cx: &mut TestAppContext,
        settings_path: std::path::PathBuf,
        config: Config,
        dir: &std::path::Path,
    ) -> (
        Entity<crate::center::NotificationCenter>,
        AnyWindowHandle,
        Entity<SettingsView>,
    ) {
        use crate::center::NotificationCenter;
        use crate::history_store::NotificationHistoryStore;
        use crate::hub::Hub;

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
                            // 合并后的通知与横幅页很长：窗口给高一些，测试要点的行不用滚动就可见。
                            size: size(px(900.), px(1600.)),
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
        (center, handle, view)
    }

    #[test]
    fn field_conversions_round_trip() {
        assert_eq!(to_field(382.0), 382.0);
        assert_eq!(to_field(0.1), 0.1, "别把 0.1 显示成一串浮点噪声");
        assert_eq!(from_field(to_field(12.5)), 12.5);
        assert_eq!(from_field(to_field(16.0)), 16.0);
    }

    /// 系统强调色要能读出来，且是个合法的 sRGB 颜色（分量在 0..=1）。
    #[cfg(target_os = "macos")]
    #[test]
    fn system_accent_is_a_valid_srgb_color() {
        let accent = system_accent().expect("macOS 上 controlAccentColor 总能取到");
        let rgba: Rgba = accent.into();
        assert!((0.0..=1.0).contains(&rgba.r));
        assert!((0.0..=1.0).contains(&rgba.g));
        assert!((0.0..=1.0).contains(&rgba.b));
        assert_eq!(rgba.a, 1.0, "强调色是不透明的");
    }

    /// 滑块只跟横幅草稿行：草稿组的数字行是「数字框 + 滑块」，即时生效的行只有数字框。
    #[gpui_kit::test]
    fn sliders_belong_to_banner_draft_rows(cx: &mut TestAppContext) {
        use gpui_kit::test::TestQueryExt as _;
        let dir = tempfile::tempdir().unwrap();
        let (_, handle, view) = open_panel(
            cx,
            dir.path().join("settings.json"),
            Config::default(),
            dir.path(),
        );
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.select_page(NOTIFY_PAGE_IX, cx));
            window.render_frame(cx);
            assert_eq!(window.find_all_by_label("宽度").len(), 2, "草稿行带滑块");
            assert_eq!(
                window.find_all_by_label("默认停留时长").len(),
                1,
                "计时行不带滑块"
            );
        })
        .expect("settings window closed");
    }

    /// 配色分组不重不漏：每个色项恰好出现在一组里。
    #[test]
    fn color_groups_cover_every_color_field_once() {
        let mut seen = vec![0; COLOR_FIELDS.len()];
        for (_, fields) in COLOR_GROUPS {
            for &index in fields {
                seen[index] += 1;
            }
        }
        assert!(seen.iter().all(|count| *count == 1), "{seen:?}");
    }

    #[test]
    fn option_lists_carry_wire_names() {
        let positions = position_options();
        assert_eq!(positions.len(), 6);
        assert_eq!(positions[0].0, "topRight");
        assert_eq!(system_mode_options()[1].0, "whenHidden");
        assert_eq!(appearance_options()[0].0, "system");
    }

    /// 搜索按行匹配：标题、说明、关键词都算；没标题的自定义行只看关键词。
    #[test]
    fn rows_match_on_title_description_and_keywords() {
        let titled = Row::new(
            "开机自启",
            Field::Element(Rc::new(|_, _| div().into_any_element())),
        )
        .description("需要 bundle")
        .keywords(["login"]);
        assert!(titled.matches(""));
        assert!(titled.matches("自启"));
        assert!(titled.matches("bundle"));
        assert!(titled.matches("LOGIN"));
        assert!(!titled.matches("声音"));

        let element = Row::element(|_, _| div().into_any_element()).keywords(["预览"]);
        assert!(element.matches(""));
        assert!(element.matches("预览"));
        assert!(!element.matches("自启"));

        // 页面只要有一行命中就留下。
        let page = Page::new("通用", IconName::Settings, (0, 0)).group(Group::new().row(titled));
        assert!(page.matches("login"));
        assert!(!page.matches("声音"));
    }

    /// 面板的验收口径：设置文件里的值要显示出来，改了要写回去。
    #[gpui_kit::test]
    fn panel_reads_the_file_and_writes_changes_back(cx: &mut TestAppContext) {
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

        let (center, handle, view) = open_panel(cx, settings_path.clone(), config, &dir);

        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| view.select_page(NOTIFY_PAGE_IX, cx));
            window.render_frame(cx);
            // 「停留与计时」是通知与横幅页的第 5 组：前四组是横幅草稿。
            assert_eq!(
                window.within("group-4").find("check").checked(),
                Some(false),
                "面板要按设置文件显示，而不是按默认值"
            );
            window.within("group-4").click("check", cx);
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

    #[test]
    fn cli_link_is_idempotent_and_preserves_existing_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let bin = home.join("mdn");
        std::fs::write(&bin, "test").unwrap();
        link_cli(&bin, home).unwrap();
        link_cli(&bin, home).unwrap();
        let other = home.join("other");
        std::fs::write(&other, "other").unwrap();
        assert!(link_cli(&other, home).is_err());
        assert_eq!(
            std::fs::read_link(home.join(".local/bin/mdn")).unwrap(),
            bin
        );
    }

    #[::core::prelude::v1::test]
    fn test_cards_cover_the_shapes_the_panel_can_show() {
        let plain = test_card(TestCard::Plain);
        assert_eq!(plain.urgency, Urgency::Normal);
        assert!(plain.actions.is_empty());

        let progress = test_card(TestCard::Progress);
        assert_eq!(
            progress.island.as_ref().and_then(|i| i.progress),
            Some(0.42)
        );
        assert_eq!(progress.group.as_deref(), Some("demo"));

        let approval = test_card(TestCard::Approval);
        assert_eq!(approval.urgency, Urgency::Critical);
        let styles: Vec<ActionStyle> = approval.actions.iter().map(|a| a.style).collect();
        assert_eq!(styles, [ActionStyle::Primary, ActionStyle::Danger]);
        assert!(
            approval
                .actions
                .iter()
                .all(|a| matches!(&a.kind, ActionKind::Url { url } if url.starts_with("notch-notify://ack"))),
            "测试卡只能写本机回执，不能往外部发请求"
        );
        assert!(!approval.actions[0].wants_comment && approval.actions[1].wants_comment);

        let choice = test_card(TestCard::Choice);
        assert_eq!(choice.actions[0].options.len(), 2);
        assert!(choice.actions[0].wants_comment);
        // 选项只挂在决策上：回执按钮得真的是决策，选项才留得住。
        assert!(choice.actions[0].kind.is_decision());
    }

    /// 设置页的测试按钮走真实投递入口：点一下，通知中心里就有这张卡。
    #[gpui_kit::test]
    fn test_buttons_deliver_cards_through_the_real_entry(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("nc-test-cards-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (center, handle, _view) =
            open_panel(cx, dir.join("settings.json"), Config::default(), &dir);

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("test-approval", cx);
        })
        .expect("settings window closed");
        cx.update(|cx| {
            let center = center.read(cx);
            assert_eq!(center.history().len(), 1);
            let card = &center.history()[0];
            assert_eq!(card.title, "发布审批");
            assert_eq!(card.urgency, Urgency::Critical);
            assert_eq!(card.actions.len(), 2);
            assert_eq!(center.live().len(), 1, "没静默，卡要上屏");
        });
        std::fs::remove_dir_all(dir).ok();
    }

    #[gpui_kit::test]
    fn font_is_chosen_from_a_menu_and_a_palette_color_is_stored(cx: &mut gpui_kit::TestAppContext) {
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

        let (center, handle, view) = open_panel(cx, settings_path, config, &dir);

        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |settings, cx| {
                settings.select_page(APPEARANCE_PAGE_IX, cx)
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
            .clone()
            .expect("进入外观页后色盘才懒建，此时应已存在");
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

    #[test]
    fn switching_profiles_preserves_layout_and_palette() {
        let mut config = Config::default();
        config.toast.width = 417.;
        config.toast.profiles[0].dark[0] = Some("#343438".into());
        config.position = ToastPosition::TopCenter;
        choose_style(&mut config, ToastStyle::Windows10);
        assert_eq!(config.toast.width, 360.);
        assert_eq!(config.position, ToastPosition::BottomRight);
        config.toast.width = 390.;
        choose_style(&mut config, ToastStyle::MacOs);
        assert_eq!(config.position, ToastPosition::TopCenter);
        assert_eq!(config.toast.width, 417.);
        assert_eq!(config.toast.profiles[0].dark[0].as_deref(), Some("#343438"));
        let mut restored: Config =
            serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        choose_style(&mut restored, ToastStyle::Windows10);
        assert_eq!(restored.toast.width, 390.);
    }

    #[gpui_kit::test]
    fn banner_dropdowns_open_only_their_own_menu(cx: &mut TestAppContext) {
        use gpui_kit::test::TestQueryExt as _;
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.toast.backend = crate::config::ToastBackend::AppKit;
        let (_, handle, view) =
            open_panel(cx, dir.path().join("settings.json"), config, dir.path());
        cx.update_window(handle, |_, w, cx| {
            view.update(cx, |v, cx| v.select_page(NOTIFY_PAGE_IX, cx));
            w.render_frame(cx);
            w.click("dropdown-1-0-0", cx);
            w.render_frame(cx);
            assert_eq!(w.find_all_by_label("GPUI").len(), 1);
            assert_eq!(w.find_all_by_label("灵动岛（AppKit）").len(), 1);
            assert!(w.find_all_by_label("Windows 11").is_empty());
        })
        .unwrap();
        cx.simulate_keystrokes(handle, "escape");
        cx.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click("dropdown-1-0-1", cx);
            w.render_frame(cx);
            assert_eq!(w.find_all_by_label("Windows 11").len(), 1);
            assert!(w.find_all_by_label("GPUI").is_empty());
        })
        .unwrap();
        cx.simulate_keystrokes(handle, "down down enter");
        cx.update(|cx| {
            let draft = view.read(cx).draft.read(cx);
            assert_eq!(draft.toast.style, ToastStyle::Windows11);
            assert_eq!(draft.toast.backend, crate::config::ToastBackend::AppKit);
        });
    }

    #[gpui_kit::test]
    fn toast_draft_and_trial_are_isolated_until_apply(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (center, handle, view) = open_panel(
            cx,
            dir.path().join("settings.json"),
            Config::default(),
            dir.path(),
        );
        cx.update_window(handle, |_, w, cx| {
            view.update(cx, |v, cx| {
                v.select_page(NOTIFY_PAGE_IX, cx);
                v.draft.update(cx, |d, cx| {
                    choose_style(d, ToastStyle::Windows10);
                    d.toast.profiles[2].radius = Some(5.);
                    cx.notify();
                });
            });
            w.render_frame(cx);
            assert_eq!(center.read(cx).config.toast.style, ToastStyle::MacOs);
            w.click("toast-trial", cx);
            assert!(view.read(cx).trial.is_some());
            assert!(center.read(cx).history().is_empty());
            w.click("toast-cancel", cx);
            assert_eq!(view.read(cx).draft.read(cx).toast.style, ToastStyle::MacOs);
            view.read(cx).draft.clone().update(cx, |d, cx| {
                choose_style(d, ToastStyle::Windows11);
                cx.notify();
            });
            w.render_frame(cx);
            w.click("toast-apply", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(center.read(cx).config.toast.style, ToastStyle::Windows11);
            assert_eq!(center.read(cx).config.position, ToastPosition::BottomRight);
            assert!(center.read(cx).history().is_empty());
        });
    }

    /// 打开面板不预建字体菜单、色盘和工作坊；进入对应页面才初始化。
    #[gpui_kit::test]
    fn heavy_page_resources_initialize_lazily(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_center, handle, view) = open_panel(
            cx,
            dir.path().join("settings.json"),
            Config::default(),
            dir.path(),
        );
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            view.read_with(cx, |view, _| {
                assert!(view.font_names.borrow().is_none(), "打开面板不枚举本机字体");
                assert!(view.color_pickers.iter().all(Option::is_none));
                assert!(
                    view.palette_slots
                        .iter()
                        .all(|slot| slot.borrow().is_none())
                );
                assert!(view.workshop_slot.borrow().is_none());
            });

            view.update(cx, |view, cx| view.select_page(NOTIFY_PAGE_IX, cx));
            window.render_frame(cx);
            view.read_with(cx, |view, _| {
                assert!(
                    view.palette_slots
                        .iter()
                        .all(|slot| slot.borrow().is_some())
                );
                assert!(
                    view.color_pickers.iter().all(Option::is_none),
                    "外观色盘还没建"
                );
                assert!(view.font_names.borrow().is_none(), "字体列表还没枚举");
                assert!(view.workshop_slot.borrow().is_none());
            });

            view.update(cx, |view, cx| view.select_page(APPEARANCE_PAGE_IX, cx));
            window.render_frame(cx);
            view.read_with(cx, |view, _| {
                assert!(view.color_pickers.iter().all(Option::is_some));
                assert!(view.font_names.borrow().is_some(), "进外观页才枚举字体");
                assert!(view.workshop_slot.borrow().is_none());
            });

            view.update(cx, |view, cx| view.select_page(AUTOMATION_PAGE_IX, cx));
            window.render_frame(cx);
            view.read_with(cx, |view, _| {
                assert!(view.workshop_slot.borrow().is_some());
            });
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// 搜索过滤不改写原选择；清空查询回到原页，过滤结果按查询值缓存。
    #[gpui_kit::test]
    fn clearing_search_returns_to_the_selected_page(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        let dir = tempfile::tempdir().unwrap();
        let (_center, handle, view) = open_panel(
            cx,
            dir.path().join("settings.json"),
            Config::default(),
            dir.path(),
        );
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| view.select_page(NOTIFY_PAGE_IX, cx));
            window.render_frame(cx);
            view.update(cx, |view, cx| {
                view.query
                    .update(cx, |query, cx| query.set_value("字体", window, cx));
            });
            window.render_frame(cx);
            view.read_with(cx, |view, _| {
                assert_eq!(view.filter.as_ref().unwrap().query, "字体");
                assert_eq!(
                    view.filter.as_ref().unwrap().visible(),
                    vec![APPEARANCE_PAGE_IX]
                );
                assert_eq!(view.selected, NOTIFY_PAGE_IX, "过滤只影响显示，不改写选择");
            });
            let nav = |window: &mut Window| window.find_all_by_role(Role::TreeItem).len();
            assert_eq!(nav(window), 1);
            view.update(cx, |view, cx| {
                view.query.update(cx, |query, cx| query.clean(window, cx));
            });
            window.render_frame(cx);
            view.read_with(cx, |view, _| {
                assert_eq!(view.filter.as_ref().unwrap().query, "");
                assert_eq!(view.filter.as_ref().unwrap().visible().len(), 4);
                assert_eq!(
                    view.selected, NOTIFY_PAGE_IX,
                    "清空搜索回到原来的通知与横幅页"
                );
            });
            assert_eq!(nav(window), 4);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// ⌘F 把焦点交给搜索框；Esc 清空查询并恢复所有页。
    #[gpui_kit::test]
    fn cmd_f_focuses_search_and_escape_clears_it(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        let dir = tempfile::tempdir().unwrap();
        let (_center, handle, view) = open_panel(
            cx,
            dir.path().join("settings.json"),
            Config::default(),
            dir.path(),
        );
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(handle, "cmd-f");
        for key in ["f", "o", "n", "t"] {
            cx.simulate_keystrokes(handle, key);
        }
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(view.read(cx).query.read(cx).value(), "font");
            assert_eq!(window.find_all_by_role(Role::TreeItem).len(), 1);
        })
        .unwrap();
        cx.simulate_keystrokes(handle, "escape");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(view.read(cx).query.read(cx).value(), "", "Esc 清空搜索");
            assert_eq!(window.find_all_by_role(Role::TreeItem).len(), 4);
        })
        .unwrap();
    }

    /// 应用横幅草稿只合并位置与横幅字段，不覆盖编辑期间在别的页做的修改。
    #[gpui_kit::test]
    fn banner_apply_preserves_cross_page_edits(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (center, handle, view) = open_panel(
            cx,
            dir.path().join("settings.json"),
            Config::default(),
            dir.path(),
        );
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.select_page(NOTIFY_PAGE_IX, cx);
                view.draft.update(cx, |d, cx| {
                    d.toast.island_trigger_delay_ms = 400;
                    choose_style(d, ToastStyle::Windows11);
                    cx.notify();
                });
            });
            window.render_frame(cx);
            // 编辑横幅草稿期间，另一页改了主题明暗。
            center.update(cx, |center, cx| {
                let mut config = center.config.clone();
                config.theme.mode = ThemeAppearance::Dark;
                center.set_config(config, cx);
            });
            window.render_frame(cx);
            window.click("toast-apply", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let config = &center.read(cx).config;
            assert_eq!(config.toast.style, ToastStyle::Windows11, "横幅草稿生效");
            assert_eq!(config.toast.island_trigger_delay_ms, 400);
            assert_eq!(
                config.theme.mode,
                ThemeAppearance::Dark,
                "别页的修改不被旧草稿覆盖"
            );
        });
    }

    /// 连续拖色只落最后一个值。
    #[gpui_kit::test]
    fn rapid_color_changes_keep_the_last_value(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (center, handle, view) = open_panel(
            cx,
            dir.path().join("settings.json"),
            Config::default(),
            dir.path(),
        );
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| view.select_page(APPEARANCE_PAGE_IX, cx));
            window.render_frame(cx);
            let picker = view.read(cx).color_pickers[COLOR_FIELDS
                .iter()
                .position(|field| field.title == "主色")
                .unwrap()]
            .clone()
            .unwrap();
            picker.update(cx, |state, cx| {
                state.select_color(hsla(0., 1., 0.5, 1.), window, cx);
                state.select_color(hsla(1. / 3., 1., 0.5, 1.), window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(
                center.read(cx).config.theme.colors.primary.as_deref(),
                Some("#00FF00"),
                "同一帧的中间色不覆盖最后一个值"
            );
        });
    }

    /// 搜索把没有匹配行的页从侧栏拿掉，清空就回来；侧栏当前页被过滤掉时先显示第一个匹配页。
    #[gpui_kit::test]
    fn search_filters_pages_by_their_rows(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let dir = std::env::temp_dir().join(format!("nc-search-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (_center, handle, view) =
            open_panel(cx, dir.join("settings.json"), Config::default(), &dir);

        let nav = |window: &mut Window| window.find_all_by_role(Role::TreeItem).len();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(nav(window), 4, "没搜索时四页都在");

            view.update(cx, |view, cx| {
                view.query
                    .update(cx, |query, cx| query.set_value("字体", window, cx));
            });
            window.render_frame(cx);
            assert_eq!(nav(window), 1, "只有外观页有「字体」这一行");
            assert_eq!(
                window.find_by_label("字体: 跟随默认").label(),
                Some("字体: 跟随默认"),
                "当前页被过滤掉时，先显示第一个匹配的页"
            );

            view.update(cx, |view, cx| {
                view.query.update(cx, |query, cx| query.clean(window, cx));
            });
            window.render_frame(cx);
            assert_eq!(nav(window), 4, "清空搜索四页都回来");
        })
        .expect("settings window closed");
        std::fs::remove_dir_all(dir).ok();
    }
}
