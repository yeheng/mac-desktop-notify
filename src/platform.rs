/// 测试里记下「切了哪个应用 / 放了哪声 /  自启开关」。线程局部：
/// 每个测试创建独立的 actor，测试之间互不串。
#[cfg(test)]
pub mod test_recorder {
    use std::cell::RefCell;

    thread_local! {
        static FOCUSED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static SOUNDS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static LOGIN_ITEMS: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };

    }

    pub fn record_focus(bundle_id: &str) {
        FOCUSED.with(|focused| focused.borrow_mut().push(bundle_id.to_owned()));
    }

    /// 取走本线程记下的调用（顺手清空）。
    pub fn take_focused() -> Vec<String> {
        FOCUSED.with(|focused| std::mem::take(&mut *focused.borrow_mut()))
    }

    pub fn record_sound(name: &str) {
        SOUNDS.with(|sounds| sounds.borrow_mut().push(name.to_owned()));
    }

    pub fn take_sounds() -> Vec<String> {
        SOUNDS.with(|sounds| std::mem::take(&mut *sounds.borrow_mut()))
    }

    pub fn record_login_item(enabled: bool) {
        LOGIN_ITEMS.with(|items| items.borrow_mut().push(enabled));
    }

    pub fn take_login_items() -> Vec<bool> {
        LOGIN_ITEMS.with(|items| std::mem::take(&mut *items.borrow_mut()))
    }
}
