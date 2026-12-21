//! 横幅窗口的根视图。

use gpui_kit::component::Disableable as _;
use gpui_kit::prelude::FluentBuilder;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::{ElementExt as _, Root, ToastMotion, ToastStack, ToastStackState};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::*;

use crate::card::{BannerCard, BannerStyle, ToastCopy, toast_copy};
use crate::center::{
    LiveCard, NotificationCenter, TOAST_HIDDEN_H, VISIBLE_STACK, refresh_appearance,
};
use crate::config::{ToastPosition, ToastSettings};
use crate::model::CardPayload;

const ENTER_SETTLE: Duration = Duration::from_millis(210);
const EXIT_DURATION: Duration = Duration::from_millis(175);
const STACK_RESPONSE: Duration = Duration::from_millis(175);
/// 入场起点透明度。从透明淡入，避免首帧闪出一张半透明的卡。
const ENTER_START_OPACITY: f32 = 0.;
const MAC_ENTER: Duration = Duration::from_millis(420);
const SIDE_SLIDE: f32 = 32.;

/// 由投递和原地更新维护的不可变快照。动效只保留引用，不复制正文和动作。
#[derive(Debug)]
pub(crate) struct BannerView {
    center: WeakEntity<NotificationCenter>,
    item: Rc<CardPayload>,
    pub(crate) copy: ToastCopy,
    draft: Option<Entity<InputState>>,
    showed_choices: bool,
    first_frame: Cell<Option<Instant>>,
    /// 最后一次在屏上看到时冻结的倒计时进度。退场后卡片已不在 live 里，
    /// 这个视图还能按冻结内容重绘一次并被缓存复用。
    countdown: Cell<Option<f32>>,
}
impl BannerView {
    pub(crate) fn new(center: WeakEntity<NotificationCenter>, item: &CardPayload) -> Self {
        Self {
            center,
            item: Rc::new(item.clone()),
            copy: toast_copy(item),
            draft: None,
            showed_choices: false,
            first_frame: Cell::new(None),
            countdown: Cell::new(None),
        }
    }
    /// Both renderers share a clock so an uncovered card never re-enters as new.
    pub(crate) fn begin_presentation(&self, now: Instant) -> (Instant, bool) {
        if let Some(started) = self.first_frame.get() {
            return (started, false);
        }
        self.first_frame.set(Some(now));
        (now, true)
    }

    pub(crate) fn set_item(&mut self, item: &CardPayload) {
        self.item = Rc::new(item.clone());
        self.copy = toast_copy(item);
    }

    pub(crate) fn has_draft(&self, cx: &App) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|d| !d.read(cx).value().is_empty())
    }
}
impl Render for BannerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(actor) = self.center.upgrade() else {
            return div().into_any_element();
        };
        let form = {
            let c = actor.read(cx);
            c.island_page
                .as_ref()
                .filter(|p| p.front() == Some(self.item.id) && !c.redact_for_capture())
                .map(|p| (p.token, p.choices(c, &self.item)))
        };
        let form = if actor.read(cx).is_live(self.item.id) {
            self.showed_choices = form.is_some();
            form
        } else if self.showed_choices && !actor.read(cx).redact_for_capture() {
            let page = crate::appkit_toast::island::Page::detail((*self.item).clone());
            Some((page.token, page.choices(actor.read(cx), &self.item)))
        } else {
            None
        };
        if form.as_ref().is_some_and(|(_, f)| f.comment) {
            self.draft.get_or_insert_with(|| {
                cx.new(|cx| InputState::new(window, cx).placeholder("选填"))
            });
        } else {
            self.draft = None;
        }
        let center = actor.read(cx);
        // 卡片已经离开 live（退场中）：按冻结内容画一张不可交互的副本，
        // 外层负责位移和透明度，这一份可以被 GPUI 缓存住，不必每帧重建正文。
        let live = center
            .live()
            .iter()
            .rev()
            .find(|c| c.item.id == self.item.id);
        let frozen = live.is_none();
        let captured = center.redact_for_capture();
        let mut hidden;
        let item = if captured {
            hidden = (*self.item).clone();
            crate::center::redact(&mut hidden);
            &hidden
        } else {
            &*self.item
        };
        let style = BannerStyle::resolve(&center.config.toast, cx.theme());
        let detailed =
            form.is_some() || center.toast_menu == Some(item.id) || center.expanded_stack;
        let body_lines = if detailed {
            center.config.toast.body_max_lines.max(12)
        } else {
            center.config.toast.body_max_lines
        };
        let stack_count = if frozen || center.expanded_stack {
            0
        } else {
            center.live().len()
        };
        let countdown = if frozen {
            self.countdown.get()
        } else {
            let value = if center.expanded_stack {
                None
            } else {
                live.and_then(|card| countdown(card, cx.background_executor().now()))
            };
            self.countdown.set(value);
            value
        };
        let content_center = if frozen {
            WeakEntity::new_invalid()
        } else {
            self.center.clone()
        };
        BannerCard {
            style,
            item,
            prepared: (!captured).then_some(&self.copy),
            body_lines,
            center: (!frozen && !captured).then_some(&self.center),
            allow_tap: !captured && !frozen,
            full_text: detailed,
            stack_count,
            countdown,
            content: if captured || !detailed {
                None
            } else {
                let status = center.toast_content(item, &content_center, style, cx);
                if let Some((token, form)) = form.filter(|(_, f)| !f.buttons.is_empty()) {
                    use crate::appkit_toast::island;
                    let mut row = h_flex()
                        .flex_wrap()
                        .gap_1()
                        .max_h(px(240.))
                        .id("toast-choices")
                        .overflow_y_scroll();
                    let button = |tag: i32, label: String| {
                        let draft = self.draft.clone();
                        let weak = content_center.clone();
                        Button::new(ElementId::NamedInteger("choice".into(), tag as u64))
                            .small()
                            .label(label)
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let text = draft
                                    .as_ref()
                                    .map(|d| d.read(cx).value().to_string())
                                    .unwrap_or_default();
                                let _ = weak.update(cx, |c, cx| {
                                    island::handle(c, token, tag, None, text, cx)
                                });
                            })
                    };
                    for (tag, label) in form.buttons {
                        let selected = form.selected == Some(tag);
                        row = row.child(
                            button(
                                tag,
                                if selected {
                                    format!("✓ {label}")
                                } else {
                                    label
                                },
                            )
                            .when(selected, |b| b.primary()),
                        );
                    }
                    let mut column = v_flex().gap_2().children(status).child(row);
                    if let Some(input) = &self.draft {
                        column = column.child(
                            h_flex()
                                .gap_2()
                                .child("批注")
                                .child(div().flex_1().child(Input::new(input).small())),
                        );
                    }
                    if let Some(label) = form.confirm {
                        column = column.child(
                            h_flex()
                                .gap_2()
                                .child(button(crate::appkit_toast::EXPAND, "取消".into()).ghost())
                                .child(
                                    button(island::CONFIRM, label)
                                        .flex_1()
                                        .when(form.danger, |b| b.danger())
                                        .when(!form.danger, |b| b.primary())
                                        .disabled(form.selected.is_none()),
                                ),
                        );
                    }
                    Some(column.into_any_element())
                } else {
                    status
                }
            },
            opacity: 1.,
        }
        .render(cx)
        .into_any_element()
    }
}

struct FrontBanner {
    item: Rc<CardPayload>,
    /// 退场副本用同一个视图缓存重画，不逐帧重建正文和按钮。
    view: Entity<BannerView>,
    opacity: f32,
    horizontal: bool,
    height: Rc<Cell<Pixels>>,
    /// 短距离入场和退场共用的有向位移。
    travel: Pixels,
    offset: Pixels,
}

struct ExitBanner {
    banner: FrontBanner,
    started: Instant,
}

/// 入场方向：Windows 角落和 macOS 右上角从侧面滑入，其余位置沿垂直方向移动。
pub(crate) fn entry_vector(
    kind: crate::config::ToastStyle,
    position: ToastPosition,
    width: f32,
) -> (f32, f32) {
    let (x, y) = position.normalized();
    if matches!(
        kind,
        crate::config::ToastStyle::Windows10 | crate::config::ToastStyle::Windows11
    ) && x != 0.5
    {
        ((2. * x - 1.) * SIDE_SLIDE, 0.)
    } else if kind == crate::config::ToastStyle::MacOs && position == ToastPosition::TopRight {
        // 系统横幅从屏幕右边缘滑入：起点在右，向左减速到位。
        (width, 0.)
    } else {
        (0., (2. * y - 1.) * 22.)
    }
}
pub(crate) fn enter_duration(settings: &ToastSettings, position: ToastPosition) -> Duration {
    if settings.style == crate::config::ToastStyle::MacOs && position == ToastPosition::TopRight {
        MAC_ENTER
    } else {
        ENTER_SETTLE
    }
}

pub(crate) fn enter_progress(elapsed: Duration, duration: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / duration.as_secs_f32()).min(1.);
    1. - (1. - t).powi(3)
}

/// 入场透明度：从起点淡入到 1。
pub(crate) fn enter_opacity(progress: f32) -> f32 {
    ENTER_START_OPACITY + (1. - ENTER_START_OPACITY) * progress.clamp(0., 1.)
}

/// 入场位移：进度 0 时在起点，1 时到位。
fn entry_offset(travel: Pixels, enter: f32) -> Pixels {
    px(f32::from(travel) * (1. - enter))
}

/// 退场位移从当前所在位置接续，二次加速缩回起点；入場中途被打断也不跳变。
fn exit_offset(offset: Pixels, travel: Pixels, t: f32) -> Pixels {
    px(f32::from(offset) + (f32::from(travel) - f32::from(offset)) * t * t)
}

fn exit_opacity(opacity: f32, t: f32) -> f32 {
    opacity * (1. - t * t)
}

/// 退场时间进度。位移与透明度都使用二次缓动。
fn exit_progress(elapsed: Duration) -> f32 {
    (elapsed.as_secs_f32() / EXIT_DURATION.as_secs_f32()).min(1.)
}

pub(crate) fn countdown(card: &LiveCard, now: Instant) -> Option<f32> {
    if card.hold_until.is_some()
        || card
            .item
            .island
            .as_ref()
            .is_some_and(|status| status.progress.is_some())
    {
        return None;
    }
    let budget = card.policy.budget?;
    let remaining = card
        .deadline
        .map_or(card.remaining?, |end| end.saturating_duration_since(now));
    Some((remaining.as_secs_f32() / budget.as_secs_f32()).clamp(0., 1.))
}

pub struct ToastRoot {
    center: WeakEntity<NotificationCenter>,
    stack: ToastStackState,
    expanded: ListState,
    expanded_ids: Vec<uuid::Uuid>,
    focus: FocusHandle,
    front: Option<FrontBanner>,
    exiting: Vec<ExitBanner>,
    _appearance: Subscription,
}

impl ToastRoot {
    pub fn new(
        center: WeakEntity<NotificationCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let center_for_appearance = center.clone();
        let appearance = window.observe_window_appearance(move |window, cx| {
            let Some(center) = center_for_appearance.upgrade() else {
                return;
            };
            let config = center.read(cx).config.clone();
            refresh_appearance(&config, Some(window), cx);
        });
        // 透明窗口默认带 AppKit 矩形阴影，只在建窗时关一次；贴合窗口时不再重复设。
        disable_window_shadow(window);
        Self {
            center,
            stack: ToastStackState::default(),
            expanded: ListState::new(0, ListAlignment::Top, px(80.)),
            expanded_ids: vec![],
            focus: cx.focus_handle(),
            front: None,
            exiting: Vec::new(),
            _appearance: appearance,
        }
    }
}

impl Render for ToastRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Root 表面默认是主题底色。窗口本身保持透明，这里再抹掉，避免卡片后面再垫一块 panel。
        Root::update(window, cx, |root, _, _| {
            root.style().background = Some(transparent_black().into());
        });

        let Some(actor) = self.center.upgrade() else {
            return div();
        };
        let center = actor.read(cx);
        if center.uses_appkit() {
            self.front = None;
            self.exiting.clear();
            self.expanded_ids.clear();
            return div();
        }
        let theme = cx.theme();
        let style = crate::card::BannerStyle::resolve(&center.config.toast, theme);
        let position = center.config.toast_position();
        let bottom = position.is_bottom();
        let inset = center
            .config
            .toast
            .corner_clearance(f32::from(theme.radius_lg));
        let margin = center.config.toast.margin;
        let body_lines = center.config.toast.body_max_lines;
        let now = cx.background_executor().now();
        let reduce_motion = cx.reduce_motion();

        let latest = center.live().last();
        let captured = center.redact_for_capture();

        if center.expanded_stack {
            if self.expanded_ids.is_empty() {
                let focus = self.focus.clone();
                window.on_next_frame(move |window, cx| window.focus(&focus, cx));
            }
            self.front = None;
            self.exiting.clear();
            if let Some(latest) = latest {
                latest.view.read(cx).first_frame.set(Some(latest.shown_at));
            }
            let ids: Vec<_> = center
                .live()
                .iter()
                .rev()
                .map(|c| c.item.id)
                .filter(|id| !center.pending_toasts.contains(id))
                .collect();
            if self.expanded_ids != ids {
                let top = self.expanded.logical_scroll_top();
                let prepend = self.expanded_ids.first() != ids.first();
                self.expanded.reset_with_uniform_height(ids.len(), px(114.));
                if !prepend && top.item_ix < ids.len() {
                    self.expanded.scroll_to(top);
                }
                self.expanded_ids = ids;
            }
            let pending = center.pending_toasts.len();
            let close = self.center.clone();
            let more = self.center.clone();
            let escape = self.center.clone();
            let weak = self.center.clone();
            let count = self.expanded_ids.len();
            let rows = list(self.expanded.clone(), move |i, _, cx| {
                let Some(entity) = weak.upgrade() else {
                    return div().into_any_element();
                };
                let center = entity.read(cx);
                let Some(live) = center
                    .live()
                    .iter()
                    .rev()
                    .nth(center.pending_toasts.len() + i)
                else {
                    return div().into_any_element();
                };
                div()
                    .id(ElementId::Uuid(live.item.id))
                    .w_full()
                    .pb_2()
                    .child(live.view.clone())
                    .into_any_element()
            })
            .flex_1()
            .min_h_0()
            .w_full();
            let bar = h_flex()
                .w_full()
                .flex_wrap()
                .flex_shrink_0()
                .gap_1()
                .p_1()
                .bg(style.background)
                .border_1()
                .border_color(style.border)
                .rounded(px(style.radius.min(10.)))
                .child(
                    Button::new("toast-collapse")
                        .small()
                        .ghost()
                        .label(format!("收起 {count} 条"))
                        .on_click(move |_, _, cx| {
                            let _ = close.update(cx, |c, cx| c.set_expanded(false, cx));
                        }),
                )
                .children((pending > 0).then(|| {
                    Button::new("toast-new")
                        .small()
                        .primary()
                        .label(format!("新消息 {pending}"))
                        .on_click(move |_, _, cx| {
                            let _ = more.update(cx, |c, cx| c.set_expanded(true, cx));
                        })
                }))
                .child(div().flex_1())
                .child(
                    Button::new("stack-history")
                        .small()
                        .ghost()
                        .label("全部历史")
                        .on_click(|_, window, cx| {
                            crate::app::show_notification_history(None, window, cx)
                        }),
                );
            let height = (window.viewport_size().height - px(margin * 2.))
                .max(px(1.))
                .min(px(90. + 160. * count as f32));
            let panel = v_flex()
                .id("expanded-toasts")
                .track_focus(&self.focus)
                .on_key_down(move |event, _, cx| {
                    if event.keystroke.key == "escape" {
                        let _ = escape.update(cx, |c, cx| c.set_expanded(false, cx));
                    }
                })
                .absolute()
                .left_0()
                .right_0()
                .h(height)
                .gap_2()
                .child(bar)
                .child(rows);
            return div().size_full().child(if bottom {
                panel.bottom(px(margin))
            } else {
                panel.top(px(margin))
            });
        }
        self.expanded_ids.clear();
        let has_latest = latest.is_some();
        if reduce_motion || captured {
            self.exiting.clear();
        }
        // 连着收掉几张时前一张可能还没缩完：各走各的，不让后一张把它顶没。
        // 先把前卡摘出来，等本帧读完 actor 再把它的视图缓存失效并转入退场。
        let retiring_front = if !reduce_motion
            && !captured
            && self.front.as_ref().is_some_and(|front| {
                latest.is_none_or(|latest| latest.item.id != front.item.id)
                    && !center.is_live(front.item.id)
            }) {
            self.front.take()
        } else {
            None
        };

        let mut next_frame = false;
        let front_bounds = Rc::new(Cell::new(Bounds::default()));
        let mut stack = ToastStack::new("toast-stack", self.stack.clone())
            .motion(ToastMotion {
                duration: STACK_RESPONSE,
                collapsed_visible: VISIBLE_STACK,
                ..ToastMotion::sonner()
            })
            .placement(theme.notification.placement)
            .w_full();
        if let Some(card) = latest {
            let mut redacted;
            let item = if captured {
                redacted = card.item.clone();
                crate::center::redact(&mut redacted);
                &redacted
            } else {
                &card.item
            };
            // 寿命从收到通知时起算。动效从首次可绘制帧起算，避免长帧吞掉入场。
            // 无论屏上有没有正在退场的旧卡，新卡的第一帧都从此刻开始计时；
            // 用 shown_at 会让它带着一段已经过去的时间出生，直接跳到入场中段。
            let (started, _) = card.view.read(cx).begin_presentation(now);
            let elapsed = now.saturating_duration_since(started);
            let duration = enter_duration(&center.config.toast, position);
            let entering = !reduce_motion && elapsed < duration;
            // 保留实测高度，退场从当前帧的位置接续。
            let continuing = self.front.as_ref().filter(|front| front.item.id == item.id);
            let height =
                continuing.map_or_else(|| Rc::new(Cell::new(px(0.))), |front| front.height.clone());
            let (dx, dy) = entry_vector(style.kind, position, center.config.toast.width);
            let horizontal = dx != 0.;
            let travel = px(dx + dy);
            let start = center.live().len().saturating_sub(VISIBLE_STACK);
            let older = &center.live()[start..center.live().len() - 1];
            // 新卡还在往下滑时，紧挨着它那张仍是完整内容——否则上一张的字会先
            // 变成空壳，再等新卡盖上来。落定后它只露底下一条 peek，那时再换空壳。
            let keep_content = entering && !captured;
            for (index, older_card) in older.iter().enumerate() {
                let behind_front = index + 1 == older.len();
                let element = if keep_content && behind_front {
                    BannerCard {
                        style,
                        prepared: Some(&older_card.view.read(cx).copy),
                        item: &older_card.item,
                        body_lines,
                        content: center.toast_content(
                            &older_card.item,
                            &WeakEntity::new_invalid(),
                            style,
                            cx,
                        ),
                        center: None,
                        countdown: countdown(older_card, now),
                        allow_tap: false,
                        full_text: false,
                        stack_count: 0,
                        opacity: 1.,
                    }
                    .render(cx)
                    .into_any_element()
                } else {
                    div()
                        .id("notification")
                        .test_support()
                        .h(height.get().max(px(40.)))
                        .rounded(px(style.radius))
                        .bg(style.background)
                        .border_1()
                        .border_color(style.border)
                        .into_any_element()
                };
                stack = stack.item(ElementId::Uuid(older_card.item.id), element);
            }

            let enter = if reduce_motion {
                1.
            } else {
                enter_progress(elapsed, duration)
            };
            let offset = entry_offset(travel, enter);
            next_frame |= entering;
            let opacity = enter_opacity(enter);
            crate::trace::event(
                "render",
                format_args!(
                    "card={} live={} entering={} entering_ms={:.1} offset_x={:.2} offset_y={:.2} opacity={:.3}",
                    crate::trace::card_seq(item.id),
                    center.live().len(),
                    entering,
                    elapsed.as_secs_f32() * 1000.0,
                    f32::from(if horizontal { offset } else { px(0.) }),
                    f32::from(if horizontal { px(0.) } else { offset }),
                    opacity
                ),
            );
            let view = card.view.clone();
            let content =
                if !entering && !self.exiting.is_empty() && height.get() > px(0.) && !captured {
                    view.cached(StyleRefinement::default().w_full().h(height.get()))
                        .into_any_element()
                } else {
                    view.into_any_element()
                };
            let banner = div()
                .relative()
                .w_full()
                .opacity(opacity)
                .top(if horizontal { px(0.) } else { offset })
                .left(if horizontal { offset } else { px(0.) })
                .child(content);

            self.front = Some(FrontBanner {
                item: if captured {
                    Rc::new(item.clone())
                } else {
                    card.view.read(cx).item.clone()
                },
                view: card.view.clone(),
                opacity,
                horizontal,
                height: height.clone(),
                travel,
                offset,
            });
            let front_bounds = front_bounds.clone();
            let weak = self.center.clone();
            let id = item.id;
            let trace_card = crate::trace::card_seq(id);
            stack = stack.item(
                ElementId::Uuid(item.id),
                banner.on_prepaint(move |bounds, window, cx| {
                    front_bounds.set(bounds);
                    if height.replace(bounds.size.height) != bounds.size.height {
                        crate::trace::event(
                            "prepaint",
                            format_args!(
                                "card={trace_card} height={:.1} width={:.1}",
                                f32::from(bounds.size.height),
                                f32::from(bounds.size.width)
                            ),
                        );
                        if !bottom {
                            let measured = f32::from(bounds.size.height);
                            cx.defer(move |cx| {
                                let _ = weak
                                    .update(cx, |c, cx| c.record_toast_height(id, measured, cx));
                            });
                        }
                        window.request_animation_frame();
                    }
                }),
            );
        } else {
            self.front = None;
        }
        if let Some(banner) = retiring_front {
            // 让视图缓存失效一次：下一帧会按「已离开 live」的冻结内容重画，
            // 之后整个退场期间都复用这份布局，不逐帧重建正文和按钮。
            banner.view.update(cx, |_, cx| cx.notify());
            self.exiting.push(ExitBanner {
                banner,
                started: now,
            });
        }

        // 窗口顶到可见区边缘，卡片离边的 margin 在这里留，再留圆角 clearance。
        let anchor_inset = margin + inset;
        let anchor = |element: Div| {
            let element = element.absolute().left_0().right_0();
            if bottom {
                element.bottom(px(anchor_inset))
            } else {
                element.top(px(anchor_inset))
            }
        };
        let mut root = div().size_full();
        if has_latest {
            let enter = self.center.clone();
            let exit = self.center.clone();
            root = root.child(
                anchor(div()).child(stack).child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                                if phase.capture() {
                                    let hovered = front_bounds.get().contains(&event.position);
                                    let _ = enter.update(cx, |center, cx| {
                                        center.set_stack_hovered(hovered, cx)
                                    });
                                }
                            });
                            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                                if phase.bubble() {
                                    let _ = exit.update(cx, |center, cx| {
                                        center.set_stack_hovered(false, cx)
                                    });
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                ),
            );
        }

        self.exiting
            .retain(|exit| now.saturating_duration_since(exit.started) < EXIT_DURATION);
        for exit in &self.exiting {
            let t = exit_progress(now.saturating_duration_since(exit.started));
            let banner = &exit.banner;
            // 从当前所在位置缩回到边缘后面：入场中途被收掉也是连贯的一笔。
            let offset = exit_offset(banner.offset, banner.travel, t);
            let mut style = StyleRefinement::default().w_full();
            if banner.height.get() > px(0.) {
                style = style.h(banner.height.get());
            }
            let card = banner.view.clone().cached(style).into_any_element();
            root = root.child(anchor(
                div()
                    .opacity(exit_opacity(banner.opacity, t))
                    .child(
                        div()
                            .relative()
                            .top(if banner.horizontal { px(0.) } else { offset })
                            .left(if banner.horizontal { offset } else { px(0.) })
                            .child(card),
                    )
                    .child(div().absolute().size_full().top_0().left_0().occlude()),
            ));
        }
        next_frame |= !self.exiting.is_empty();
        if next_frame {
            window.request_animation_frame();
        }
        root
    }
}

/// 主屏可见区：菜单栏和 Dock 不算在内。
pub fn primary_visible_bounds(cx: &App) -> Bounds<Pixels> {
    cx.primary_display()
        .map(|display| display.visible_bounds())
        .unwrap_or_else(|| Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(1280.), px(800.)),
        })
}

/// 横幅窗口选项：透明的 PopUp 面板——macOS 上是 `NonactivatingPanel` +
/// `NSPopUpWindowLevel`，点它不抢当前应用焦点，全屏空间也可见。
///
/// 不给 titlebar：gpui 默认的 Titled|FullSizeContentView 不带任何红绿灯。
pub fn toast_window_options(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    }
}

/// 横幅窗口的初始几何：贴主屏可见区（去掉菜单栏/Dock）的锚点角落。
///
/// 窗口本身顶到可见区边缘——上沿贴菜单栏下沿，下沿贴 Dock 上沿——卡片离边
/// 的 `margin` 由视图里的锚点留。这样卡片入场时是从菜单栏后面滑出来的，
/// 退场缩回去也是缩进菜单栏；窗口要是先离边一段距离，卡片就只能从一条悬空
/// 的裁切线里冒出来。
///
/// gpui 不能编程移动窗口，高度只能从原点往下长。顶部锚点从隐藏线起步，
/// 之后按层叠堆露出的高度往下加（最多三层，一条 peek）。底部锚点一开始
/// 就用整个可见区高，否则缩高会让栈底上浮。
pub fn toast_window_bounds(
    position: ToastPosition,
    visible: Bounds<Pixels>,
    toast: &ToastSettings,
) -> Bounds<Pixels> {
    let width = px(toast.width);
    let margin = px(toast.margin);
    let height = if position.is_bottom() {
        visible.size.height.max(px(TOAST_HIDDEN_H))
    } else {
        px(TOAST_HIDDEN_H)
    };
    let (fx, _) = position.normalized();
    // 归一化锚点 → 边缘；水平方向居中时 fx = 0.5。
    let inset = if fx == 0.0 {
        margin
    } else if fx == 1.0 {
        visible.size.width - width - margin
    } else {
        (visible.size.width - width) / 2.0
    };
    let x = visible.origin.x + inset;
    Bounds {
        origin: point(x, visible.origin.y),
        size: size(width, height),
    }
}

/// 关掉 NSWindow 的矩形阴影。透明窗口默认 `hasShadow`，会沿窗口边界画一圈，
/// 看起来像卡片后面还垫着一块 panel。卡片自己的阴影是组件画的，不受影响。
pub fn disable_window_shadow(window: &Window) {
    #[cfg(target_os = "macos")]
    macos_disable_window_shadow(window);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

#[cfg(target_os = "macos")]
fn macos_disable_window_shadow(window: &Window) {
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };
    let view = unsafe { &*appkit.ns_view.as_ptr().cast::<AnyObject>() };
    let ns_window: *mut AnyObject = unsafe { objc2::msg_send![view, window] };
    if ns_window.is_null() {
        return;
    }
    let ns_window = unsafe { &*ns_window };
    let _: () = unsafe { objc2::msg_send![ns_window, setHasShadow: false] };
}

#[cfg(test)]
mod tests {
    use super::*;
    // gpui_kit::* 带来了自己的 `test` 宏；把它请回 prelude 的那个，避免宏递归。
    #[allow(unused_imports)]
    use ::core::prelude::v1::test;

    fn visible() -> Bounds<Pixels> {
        Bounds {
            origin: point(px(0.), px(25.)),
            size: size(px(1440.), px(900. - 25.)),
        }
    }

    #[::core::prelude::v1::test]
    fn top_right_touches_the_menu_bar_edge() {
        let toast = ToastSettings::default();
        let bounds = toast_window_bounds(ToastPosition::TopRight, visible(), &toast);
        assert_eq!(bounds.origin.x, px(1440.0 - toast.width - toast.margin));
        assert_eq!(
            bounds.origin.y,
            px(25.0),
            "窗口顶到菜单栏下沿，卡片离边的 margin 由视图锚点留"
        );
        assert_eq!(bounds.size.height, px(TOAST_HIDDEN_H));
    }

    #[::core::prelude::v1::test]
    fn bottom_anchor_spans_the_visible_screen_height() {
        let toast = ToastSettings::default();
        let bounds = toast_window_bounds(ToastPosition::BottomLeft, visible(), &toast);
        assert_eq!(bounds.origin.x, px(toast.margin));
        assert_eq!(bounds.origin.y, px(25.0));
        assert_eq!(
            bounds.size.height,
            px(900.0 - 25.0),
            "从可见区上沿一直到 Dock 上沿，卡片贴着窗口底部"
        );
    }

    #[::core::prelude::v1::test]
    fn enter_eases_out_without_overshoot() {
        let mut last = 0.;
        for ms in 0..=420 {
            let next = enter_progress(Duration::from_millis(ms), MAC_ENTER);
            assert!((last..=1.).contains(&next));
            last = next;
        }
        assert_eq!(enter_progress(MAC_ENTER, MAC_ENTER), 1.);
    }

    #[::core::prelude::v1::test]
    fn exit_progress_is_linear_and_clamps() {
        assert_eq!(exit_progress(Duration::ZERO), 0.);
        assert_eq!(exit_progress(EXIT_DURATION / 2), 0.5);
        assert_eq!(exit_progress(EXIT_DURATION), 1.);
        assert_eq!(exit_progress(Duration::from_secs(5)), 1.);
    }

    #[::core::prelude::v1::test]
    fn top_center_is_centered() {
        let toast = ToastSettings::default();
        let bounds = toast_window_bounds(ToastPosition::TopCenter, visible(), &toast);
        assert_eq!(bounds.origin.x, px((1440.0 - toast.width) / 2.0));
    }

    #[::core::prelude::v1::test]
    fn macos_top_right_slides_in_from_the_right_edge() {
        use crate::config::ToastStyle;
        assert_eq!(
            entry_vector(ToastStyle::MacOs, ToastPosition::TopRight, 356.),
            (356., 0.),
            "系统默认横幅从右边缘向左滑入"
        );
        assert_eq!(
            entry_vector(ToastStyle::MacOs, ToastPosition::TopCenter, 356.),
            (0., -22.),
            "顶部居中仍沿垂直方向"
        );
        assert_eq!(
            entry_vector(ToastStyle::Legacy, ToastPosition::TopRight, 356.),
            (0., -22.),
            "Legacy 保持原有方向"
        );
        assert_eq!(
            entry_vector(ToastStyle::Windows11, ToastPosition::BottomRight, 356.),
            (SIDE_SLIDE, 0.)
        );
    }

    #[::core::prelude::v1::test]
    fn entry_trajectory_endpoints_and_monotonic_progress() {
        let travel = px(SIDE_SLIDE);
        assert_eq!(
            entry_offset(travel, enter_progress(Duration::ZERO, MAC_ENTER)),
            travel
        );
        assert_eq!(
            entry_offset(travel, enter_progress(MAC_ENTER, MAC_ENTER)),
            px(0.)
        );
        let start_opacity = enter_opacity(enter_progress(Duration::ZERO, MAC_ENTER));
        assert_eq!(start_opacity, ENTER_START_OPACITY);
        assert_eq!(enter_opacity(enter_progress(MAC_ENTER, MAC_ENTER)), 1.);

        let mut previous_offset = f32::from(travel);
        let mut previous_opacity = start_opacity;
        for ms in 0..=420 {
            let enter = enter_progress(Duration::from_millis(ms), MAC_ENTER);
            let offset = f32::from(entry_offset(travel, enter));
            let opacity = enter_opacity(enter);
            assert!((0. ..=f32::from(travel)).contains(&offset));
            assert!(offset <= previous_offset, "位移只能往落点走");
            assert!(opacity >= previous_opacity, "透明度只增不减");
            assert!((0. ..=1.).contains(&opacity));
            previous_offset = offset;
            previous_opacity = opacity;
        }
        assert_eq!(previous_offset, 0.);
        assert_eq!(previous_opacity, 1.);
    }

    #[::core::prelude::v1::test]
    fn interrupted_exit_continues_from_the_current_frame() {
        let travel = px(SIDE_SLIDE);
        let mid = enter_progress(Duration::from_millis(70), MAC_ENTER);
        let offset = entry_offset(travel, mid);
        let opacity = enter_opacity(mid);
        assert!(f32::from(offset) > 0., "入场中途还在路上");

        assert_eq!(exit_offset(offset, travel, 0.), offset, "打断瞬间位置不跳");
        assert_eq!(exit_opacity(opacity, 0.), opacity, "打断瞬间透明度不跳");
        assert_eq!(exit_offset(offset, travel, 1.), travel);
        assert_eq!(exit_opacity(opacity, 1.), 0.);

        let mut previous_offset = f32::from(offset);
        let mut previous_opacity = opacity;
        for ms in 0..=200 {
            let t = exit_progress(Duration::from_millis(ms));
            let next_offset = f32::from(exit_offset(offset, travel, t));
            let next_opacity = exit_opacity(opacity, t);
            assert!(next_offset >= previous_offset, "退出位移单调回到起点");
            assert!(next_opacity <= previous_opacity, "退出透明度单调到 0");
            previous_offset = next_offset;
            previous_opacity = next_opacity;
        }
        assert_eq!(previous_offset, f32::from(travel));
        assert_eq!(previous_opacity, 0.);
    }

    /// 屏上正有旧卡退场时，新卡仍从自己首次渲染的那一刻开始入场，
    /// 不能借用更早的 shown_at 导致开场被跳过。
    #[gpui_kit::test]
    fn new_card_starts_entering_at_its_first_frame_even_while_another_exits(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::test::TestWindowExt as _;
        let dir = std::env::temp_dir().join(format!("gpui-nc-toast-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let center = cx.update(|cx| {
            gpui_kit::init(cx);
            let config = crate::config::Config {
                http_enabled: false,
                socket_enabled: false,
                ..crate::config::Config::default()
            };
            let store =
                crate::history_store::NotificationHistoryStore::new(dir.join("history.json"));
            let scripts =
                std::sync::Arc::new(crate::script::ScriptEngine::new(dir.join("scripts")));
            cx.new(|cx| {
                NotificationCenter::new(
                    cx,
                    config,
                    std::sync::Arc::new(crate::hub::Hub::new()),
                    store,
                    dir.join("settings.json"),
                    scripts,
                )
            })
        });
        let weak = center.downgrade();
        let (handle, _) = cx.update(|cx| {
            gpui_kit::open_window(
                toast_window_options(Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(382.), px(2.)),
                }),
                cx,
                move |window, cx| cx.new(|cx| ToastRoot::new(weak, window, cx)),
            )
            .expect("open toast window")
        });
        center.update(cx, |center, cx| center.attach_toast_window(handle, cx));
        cx.run_until_parked();

        let first = center.update(cx, |center, cx| {
            let card = CardPayload::minimal("先来");
            let id = card.id;
            center.handle_command(crate::center::Command::Deliver(Box::new(card), None), cx);
            id
        });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
        })
        .expect("window");
        // 整宽滑入到关闭键可见后再点击，此时仍未落位。
        cx.background_executor.advance_clock(MAC_ENTER * 3 / 4);
        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            center.update(cx, |c, cx| c.set_stack_hovered(true, cx));
            window.render_frame(cx);
            window.click(SharedString::from(format!("toast-close-{first}")), cx);
            window.render_frame(cx);
        })
        .expect("window");
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert!(center.live().is_empty());
        });

        cx.background_executor
            .advance_clock(Duration::from_millis(16));
        let second = center.update(cx, |center, cx| {
            let card = CardPayload::minimal("后来");
            let id = card.id;
            center.handle_command(crate::center::Command::Deliver(Box::new(card), None), cx);
            id
        });
        cx.run_until_parked();
        // 模拟「投递后隔了一段时间才首次真正渲染」：把首帧时钟清空，并把
        // 寿命起点拨到过去；此时退场卡还在屏上。
        cx.background_executor
            .advance_clock(Duration::from_millis(16));
        center.update(cx, |center, cx| {
            let live = center.live_mut().last_mut().expect("second card live");
            live.shown_at -= Duration::from_millis(100);
            let view = live.view.clone();
            view.update(cx, |view, _| view.first_frame.set(None));
        });
        cx.background_executor
            .advance_clock(Duration::from_millis(16));
        let render_now = cx.background_executor.now();
        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
        })
        .expect("window");
        cx.update(|cx| {
            let center = center.read(cx);
            let live = center
                .live()
                .iter()
                .find(|card| card.item.id == second)
                .unwrap();
            assert_eq!(
                live.view.read(cx).first_frame.get(),
                Some(render_now),
                "首帧时钟必须取首次渲染时刻，而不是更早的 shown_at"
            );
            assert!(live.shown_at < render_now);
        });
        std::fs::remove_dir_all(dir).ok();
    }
}
