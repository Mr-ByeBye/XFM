use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSApplication, NSEventMask, NSEventType, NSImage, NSStatusBar, NSStatusBarButton, NSStatusItem,
    NSVariableStatusItemLength, NSView,
};
use objc2_foundation::{NSObject, NSString};
use xfm_platform::{MacMenuItem, MacStatusAction, MacStatusItem};

type Notify = Box<dyn Fn(MacStatusAction)>;

define_class!(
    // 主线程专属的 target-action 接收器, 只投递消息, 不在 AppKit 回调中重入 GPUI
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Notify]
    struct XfmStatusReceiver;

    impl XfmStatusReceiver {
        #[unsafe(method(xfmStatusClick:))]
        fn click(&self, sender: &NSStatusBarButton) {
            let app = NSApplication::sharedApplication(self.mtm());
            if app.currentEvent().is_some_and(|e| e.r#type() == NSEventType::RightMouseUp) {
                let view: &NSView = sender;
                let items = [
                    MacMenuItem::Command { system: false, id: 0, title: xfm_core::tr("显示 XFM").into(), enabled: true },
                    MacMenuItem::Separator,
                    MacMenuItem::Command { system: false, id: 1, title: xfm_core::tr("退出 XFM").into(), enabled: true }
                ];
                // sender 是当前主线程事件的按钮, 原生菜单追踪期间另持有该视图
                let action = unsafe {
                    super::context_menu::show(
                        std::ptr::NonNull::from(view).cast(),
                        (0., view.bounds().size.height),
                        &items,
                        None,
                        std::rc::Rc::new(|_|None),
                    )
                };
                match action {
                    Ok(Some(0)) => (self.ivars())(MacStatusAction::Restore),
                    Ok(Some(1)) => (self.ivars())(MacStatusAction::Quit),
                    Err(error) => eprintln!("菜单栏操作失败: {error}"),
                    _ => {}
                }
            } else {
                (self.ivars())(MacStatusAction::Restore);
            }
        }
    }
);

struct Status {
    item: Retained<NSStatusItem>,
    receiver: Retained<XfmStatusReceiver>,
}
impl MacStatusItem for Status {
    fn visible(&self) -> bool {
        self.item.isVisible()
    }
}
impl Drop for Status {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

pub(super) fn create(notify: Notify) -> Option<Box<dyn MacStatusItem>> {
    let main = MainThreadMarker::new()?;
    let receiver = XfmStatusReceiver::alloc(main).set_ivars(notify);
    // NSObject 的 init 不要求额外参数, 状态项和回调对象由主窗口共同持有
    let receiver: Retained<XfmStatusReceiver> = unsafe { msg_send![super(receiver), init] };
    let status = Status {
        item: NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength),
        receiver,
    };
    let button = status.item.button(main)?;
    let title = NSString::from_str("XFM");
    if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("folder.fill"),
        Some(&title),
    ) {
        button.setImage(Some(&image));
    } else {
        button.setTitle(&title);
    }
    button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
    // AppKit 弱引用目标, Status 在移除按钮后才释放接收器
    unsafe {
        button.setTarget(Some(&*status.receiver));
        button.setAction(Some(sel!(xfmStatusClick:)));
    }
    Some(Box::new(status))
}
