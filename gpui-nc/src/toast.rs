//! 横幅窗口的根视图。
//!
//! 卡片本身由 gpui-component 的 `NotificationList` 画在 Base Root 的
//! deferred 层——这里一个像素都不画。根视图只做三件事：
//! 1. 把 Root 表面的主题底色抹成透明（横幅是透明的 PopUp 窗口）；
//! 2. 跟随系统亮暗外观；
//! 3. 用**窗口级**鼠标事件告诉 actor「指针在窗口里」——不能用在卡片上挂
//!    `on_hover`：卡片 `occlude()`，鼠标移到卡片上时底下的元素会收到
//!    「离开」，栈就会在指针还在时缩回去。

use gpui_kit::base::Root;
use gpui_kit::{
    component::{button::Button, ActiveTheme as _, Sizable as _, Theme},
    prelude::FluentBuilder as _,
    *,
};

use crate::center::{
    Command, NotificationCenter, TOAST_EXPANDED_H, TOAST_HIDDEN_H, TOAST_MARGIN, TOAST_PILL_STRIP,
    TOAST_WIDTH,
};
use crate::config::ToastPosition;

pub struct ToastRoot {
    center: WeakEntity<NotificationCenter>,
    _appearance: Subscription,
}

impl ToastRoot {
    pub fn new(
        center: WeakEntity<NotificationCenter>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Self {
        let appearance = window.observe_window_appearance(|window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
        });
        Self {
            center,
            _appearance: appearance,
        }
    }
}

impl Render for ToastRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Root 表面默认是主题底色；横幅的底是窗口自己的毛玻璃材质，这里抹掉。
        Root::update(window, cx, |root, _, _| {
            root.style().background = Some(transparent_black().into());
        });

        let enter = self.center.clone();
        let exit = self.center.clone();
        let theme = cx.theme().clone();
        eprintln!("[toast] viewport={:?} visual={:?} fully_visible={:?} margins_top={:?} hover={:?}", window.viewport_size(), window.visual_viewport_bounds(), window.fully_visible_bounds(), theme.notification.margins.top, self.center.upgrade().is_some_and(|c| c.read(cx).stack_hovered()));

        // 「全部清除」药丸：栈顶那一条（`TOAST_PILL_STRIP`）里，只在指针停在
        // 窗口内且有卡时出现——与 macOS 通知横幅的 Clear All 同款位置。
        let pill = self
            .center
            .upgrade()
            .filter(|center| {
                let center = center.read(cx);
                center.stack_hovered() && !center.live().is_empty()
            })
            .map(|center| {
                Button::new("clear-all")
                    .small()
                    .label("全部清除")
                    .bg(theme.muted.opacity(0.7))
                    .text_color(theme.foreground.opacity(0.85))
                    .rounded_full()
                    .on_click(move |_, _, cx| {
                        center.update(cx, |center, cx| {
                            center.handle_command(Command::Clear(None), cx)
                        });
                    })
            });

        div()
            .size_full()
            .when_some(pill, |this, pill| {
                this.child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .left(px(4.))
                        .h(px(TOAST_PILL_STRIP - 4.))
                        .flex()
                        .items_center()
                        .child(pill),
                )
            })
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _cx| {
                        // 鼠标事件只派发给指针所在的窗口，所以「有移动」=「在窗口内」，
                        // `MouseExitEvent` = 离开窗口。
                        window.on_mouse_event(move |_: &MouseMoveEvent, _, _, cx| {
                            let _ =
                                enter.update(cx, |center, cx| center.set_stack_hovered(true, cx));
                        });
                        window.on_mouse_event(move |_: &MouseExitEvent, _, _, cx| {
                            let _ =
                                exit.update(cx, |center, cx| center.set_stack_hovered(false, cx));
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}

/// 横幅窗口的初始几何：贴主屏可见区（去掉菜单栏/Dock）的锚点角落，留 8px。
///
/// gpui 不能编程移动窗口，所以高度档位只能往下长：顶部锚点用隐藏线起步，
/// 底部锚点常驻展开高（否则缩高会让栈底上浮）。
pub fn toast_window_bounds(position: ToastPosition, visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let width = px(TOAST_WIDTH);
    let margin = px(TOAST_MARGIN);
    let height = px(if position.is_bottom() {
        TOAST_EXPANDED_H
    } else {
        TOAST_HIDDEN_H
    });
    let (fx, fy) = position.normalized();
    // 归一化锚点 → 边缘；水平方向居中时 fx = 0.5。
    let inset = if fx == 0.0 {
        margin
    } else if fx == 1.0 {
        visible.size.width - width - margin
    } else {
        (visible.size.width - width) / 2.0
    };
    let x = visible.origin.x + inset;
    let y = visible.origin.y
        + if fy == 1.0 {
            visible.size.height - height - margin
        } else {
            margin
        };
    Bounds {
        origin: point(x, y),
        size: size(width, height),
    }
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
    fn top_right_sits_below_menu_bar_with_margin() {
        let bounds = toast_window_bounds(ToastPosition::TopRight, visible());
        assert_eq!(bounds.origin.x, px(1440.0 - TOAST_WIDTH - TOAST_MARGIN));
        assert_eq!(bounds.origin.y, px(25.0 + TOAST_MARGIN));
        assert_eq!(bounds.size.height, px(TOAST_HIDDEN_H));
    }

    #[::core::prelude::v1::test]
    fn bottom_anchor_keeps_expanded_height() {
        let bounds = toast_window_bounds(ToastPosition::BottomLeft, visible());
        assert_eq!(bounds.origin.x, px(TOAST_MARGIN));
        assert_eq!(bounds.size.height, px(TOAST_EXPANDED_H));
        assert_eq!(bounds.origin.y, px(900.0 - TOAST_EXPANDED_H - TOAST_MARGIN));
    }

    #[::core::prelude::v1::test]
    fn top_center_is_centered() {
        let bounds = toast_window_bounds(ToastPosition::TopCenter, visible());
        assert_eq!(bounds.origin.x, px((1440.0 - TOAST_WIDTH) / 2.0));
    }
}
