//! 横幅窗口的根视图。

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::{ElementExt as _, Root, ToastMotion, ToastStack, ToastStackState};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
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

/// 由投递和原地更新维护的不可变快照。动效只保留引用，不复制正文和动作。
#[derive(Debug)]
pub(crate) struct BannerView {
    center: WeakEntity<NotificationCenter>,
    item: Rc<CardPayload>,
    copy: ToastCopy,
    overflow: Option<(f32, usize, bool)>,
    first_frame: Cell<Option<Instant>>,
}
impl BannerView {
    pub(crate) fn new(center: WeakEntity<NotificationCenter>, item: &CardPayload) -> Self {
        Self {
            center,
            item: Rc::new(item.clone()),
            copy: toast_copy(item),
            overflow: None,
            first_frame: Cell::new(None),
        }
    }
    pub(crate) fn set_item(&mut self, item: &CardPayload) {
        self.item = Rc::new(item.clone());
        self.copy = toast_copy(item);
        self.overflow = None;
    }
}
impl Render for BannerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(actor) = self.center.upgrade() else {
            return div().into_any_element();
        };
        let center = actor.read(cx);
        let Some(live) = center
            .live()
            .iter()
            .rev()
            .find(|c| c.item.id == self.item.id)
        else {
            return div().into_any_element();
        };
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
        let body_lines = center.config.toast.body_max_lines;
        let width = style.text_width(center.config.toast.width);
        let full_text = !captured
            && match self.overflow {
                Some((w, lines, result)) if w == width && lines == body_lines => result,
                _ => {
                    let result = crate::card::body_overflows(&self.copy.body, width, body_lines);
                    self.overflow = Some((width, body_lines, result));
                    result
                }
            };
        let stack_count = if center.expanded_stack {
            0
        } else {
            center.live().len()
        };
        BannerCard {
            style,
            item,
            prepared: (!captured).then_some(&self.copy),
            body_lines,
            center: Some(&self.center),
            allow_tap: !captured,
            full_text,
            stack_count,
            countdown: if center.expanded_stack {
                None
            } else {
                countdown(live, cx.background_executor().now())
            },
            content: if captured {
                None
            } else {
                center.toast_content(item, &self.center, cx)
            },
            opacity: 1.,
        }
        .render(cx)
        .into_any_element()
    }
}

struct FrontBanner {
    item: Rc<CardPayload>,
    copy: ToastCopy,
    opacity: f32,
    horizontal: bool,
    height: Rc<Cell<Pixels>>,
    /// 短距离入场和退场共用的有向位移。
    travel: Pixels,
    countdown: Option<f32>,
    offset: Pixels,
}

struct ExitBanner {
    banner: FrontBanner,
    started: Instant,
}

/// Windows 角落从侧面滑入，居中横幅与 macOS 沿垂直方向移动。
pub(crate) fn entry_vector(kind: crate::config::ToastStyle, position: ToastPosition) -> (f32, f32) {
    let (x, y) = position.normalized();
    if matches!(
        kind,
        crate::config::ToastStyle::Windows10 | crate::config::ToastStyle::Windows11
    ) && x != 0.5
    {
        ((2. * x - 1.) * 32., 0.)
    } else {
        (0., (2. * y - 1.) * 22.)
    }
}
pub(crate) fn enter_progress(elapsed: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / ENTER_SETTLE.as_secs_f32()).min(1.);
    1. - (1. - t).powi(3)
}

/// 退场时间进度。位移与透明度都使用二次缓动。
fn exit_progress(elapsed: Duration) -> f32 {
    (elapsed.as_secs_f32() / EXIT_DURATION.as_secs_f32()).min(1.)
}

fn countdown(card: &LiveCard, now: Instant) -> Option<f32> {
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
        let theme = cx.theme();
        let style = crate::card::BannerStyle::resolve(&center.config.toast, theme);
        let position = center.config.position;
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
        if reduce_motion || captured {
            self.exiting.clear();
        } else if self.front.as_ref().is_some_and(|front| {
            latest.is_none_or(|latest| latest.item.id != front.item.id)
                && !center.is_live(front.item.id)
        }) {
            // 连着收掉几张时前一张可能还没缩完：各走各的，不让后一张把它顶没。
            if let Some(banner) = self.front.take() {
                self.exiting.push(ExitBanner {
                    banner,
                    started: now,
                });
            }
        }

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
            let clock = &card.view.read(cx).first_frame;
            let started = clock.get().unwrap_or_else(|| {
                let start = if self.exiting.is_empty() {
                    now
                } else {
                    card.shown_at
                };
                clock.set(Some(start));
                start
            });
            let elapsed = now.saturating_duration_since(started);
            let entering = !reduce_motion && elapsed < ENTER_SETTLE;
            // 保留实测高度，退场从当前帧的位置接续。
            let continuing = self.front.as_ref().filter(|front| front.item.id == item.id);
            let height =
                continuing.map_or_else(|| Rc::new(Cell::new(px(0.))), |front| front.height.clone());
            let (dx, dy) = entry_vector(style.kind, position);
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
                        .border_color(theme.border)
                        .into_any_element()
                };
                stack = stack.item(ElementId::Uuid(older_card.item.id), element);
            }

            let enter = if reduce_motion {
                1.
            } else {
                enter_progress(elapsed)
            };
            let offset = px(f32::from(travel) * (1. - enter));
            let fraction = countdown(card, now);
            next_frame |= entering;
            let opacity = 0.24 + 0.76 * enter;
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
                copy: if captured {
                    toast_copy(item)
                } else {
                    card.view.read(cx).copy.clone()
                },
                opacity,
                horizontal,
                height: height.clone(),
                travel,
                countdown: fraction,
                offset,
            });
            let front_bounds = front_bounds.clone();
            let weak = self.center.clone();
            let id = item.id;
            stack = stack.item(
                ElementId::Uuid(item.id),
                banner.on_prepaint(move |bounds, window, cx| {
                    front_bounds.set(bounds);
                    if height.replace(bounds.size.height) != bounds.size.height {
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
        if latest.is_some() {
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
            let from = f32::from(banner.offset);
            let offset = px(from + (f32::from(banner.travel) - from) * t * t);
            let card = BannerCard {
                style,
                prepared: Some(&banner.copy),
                item: &banner.item,
                body_lines,
                center: None,
                content: center.toast_content(&banner.item, &WeakEntity::new_invalid(), cx),
                countdown: banner.countdown,
                allow_tap: false,
                full_text: false,
                stack_count: 0,
                opacity: banner.opacity * (1. - t * t),
            }
            .render(cx)
            .min_h(banner.height.get());
            root = root.child(anchor(
                div().child(
                    card.top(if banner.horizontal { px(0.) } else { offset })
                        .left(if banner.horizontal { offset } else { px(0.) })
                        .child(div().absolute().size_full().top_0().left_0().occlude()),
                ),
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
        for ms in 0..=300 {
            let next = enter_progress(Duration::from_millis(ms));
            assert!((last..=1.).contains(&next));
            last = next;
        }
        assert_eq!(enter_progress(ENTER_SETTLE), 1.);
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
}
