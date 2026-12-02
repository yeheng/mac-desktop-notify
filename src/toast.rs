//! 横幅窗口的根视图。
//!
//! 卡片由 gpui-kit 的 `Notification` 画在 Root 的 deferred 层，这里不自绘卡片。
//! 根视图只做三件事：
//! 1. 把 Root 表面的主题底色抹成透明（横幅是透明的 PopUp 窗口）；
//! 2. 跟随系统亮暗外观；
//! 3. 用**窗口级**鼠标事件告诉 actor「指针在窗口里」——不能用在卡片上挂
//!    `on_hover`：卡片 `occlude()`，鼠标移到卡片上时底下的元素会收到
//!    「离开」，栈就会在指针还在时缩回去。

use gpui_kit::base::Root;
use gpui_kit::{component::ActiveTheme as _, *};

use crate::center::{NotificationCenter, TOAST_HIDDEN_H, refresh_appearance};
use crate::config::{ToastPosition, ToastSettings};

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
        let center_for_appearance = center.clone();
        let appearance = window.observe_window_appearance(move |window, cx| {
            let Some(center) = center_for_appearance.upgrade() else {
                return;
            };
            let config = center.read(cx).config.clone();
            refresh_appearance(&config, Some(window), cx);
        });
        Self {
            center,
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

        let enter = self.center.clone();
        let exit = self.center.clone();
        let theme = cx.theme().clone();
        eprintln!(
            "[toast] viewport={:?} visual={:?} fully_visible={:?} margins_top={:?} hover={:?}",
            window.viewport_size(),
            window.visual_viewport_bounds(),
            window.fully_visible_bounds(),
            theme.notification.margins.top,
            self.center
                .upgrade()
                .is_some_and(|c| c.read(cx).stack_hovered())
        );

        div().size_full().child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _cx| {
                    // 鼠标事件只派发给指针所在的窗口，所以「有移动」=「在窗口内」，
                    // `MouseExitEvent` = 离开窗口。
                    window.on_mouse_event(move |_: &MouseMoveEvent, _, _, cx| {
                        let _ = enter.update(cx, |center, cx| center.set_stack_hovered(true, cx));
                    });
                    window.on_mouse_event(move |_: &MouseExitEvent, _, _, cx| {
                        let _ = exit.update(cx, |center, cx| center.set_stack_hovered(false, cx));
                    });
                },
            )
            .absolute()
            .size_full(),
        )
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

/// 横幅窗口的初始几何：贴主屏可见区（去掉菜单栏/Dock）的锚点角落，留 8px。
///
/// gpui 不能编程移动窗口，高度只能从原点往下长。顶部锚点从隐藏线起步，
/// 之后按 pending 卡片展开高度往下加。底部锚点一开始就用屏幕可见高，
/// 否则缩高会让栈底上浮。
pub fn toast_window_bounds(
    position: ToastPosition,
    visible: Bounds<Pixels>,
    toast: &ToastSettings,
) -> Bounds<Pixels> {
    let width = px(toast.width);
    let margin = px(toast.margin);
    let height = if position.is_bottom() {
        (visible.size.height - margin * 2.0).max(px(TOAST_HIDDEN_H))
    } else {
        px(TOAST_HIDDEN_H)
    };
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
    fn top_right_sits_below_menu_bar_with_margin() {
        let toast = ToastSettings::default();
        let bounds = toast_window_bounds(ToastPosition::TopRight, visible(), &toast);
        assert_eq!(bounds.origin.x, px(1440.0 - toast.width - toast.margin));
        assert_eq!(bounds.origin.y, px(25.0 + toast.margin));
        assert_eq!(bounds.size.height, px(TOAST_HIDDEN_H));
    }

    #[::core::prelude::v1::test]
    fn bottom_anchor_uses_visible_screen_height() {
        let toast = ToastSettings::default();
        let bounds = toast_window_bounds(ToastPosition::BottomLeft, visible(), &toast);
        assert_eq!(bounds.origin.x, px(toast.margin));
        assert_eq!(bounds.size.height, px(900.0 - 25.0 - toast.margin * 2.0));
        assert_eq!(
            bounds.origin.y,
            px(900.0 - (900.0 - 25.0 - toast.margin * 2.0) - toast.margin)
        );
    }

    #[::core::prelude::v1::test]
    fn top_center_is_centered() {
        let toast = ToastSettings::default();
        let bounds = toast_window_bounds(ToastPosition::TopCenter, visible(), &toast);
        assert_eq!(bounds.origin.x, px((1440.0 - toast.width) / 2.0));
    }
}
