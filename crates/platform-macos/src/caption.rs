use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    NSAutoresizingMaskOptions, NSButton, NSFloatingWindowLevel, NSImage, NSNormalWindowLevel,
    NSView, NSWindow, NSWindowButton,
};
use objc2_foundation::{NSOperationQueue, NSPoint, NSRect, NSSize, NSString};

pub(super) fn appearance(dark: Option<bool>) {
    // setAppearance 同步触发 GPUI 的外观回调.退出当前 GPUI 更新后再在主队列执行.
    let block = block2::RcBlock::new(move || {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(main);
        // AppKit 常量在进程内有效.跟随系统时清除应用级覆盖, 子窗口自动继承.
        let value = dark.and_then(|d| {
            NSAppearance::appearanceNamed(unsafe {
                if d {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                }
            })
        });
        if app.appearance() != value {
            app.setAppearance(value.as_deref());
        }
    });
    // 队列复制 block, 捕获值仅为可跨线程的模式枚举.
    unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&block) }
}

define_class!(
    // AppKit 持有按钮, 只向窗口发送切换请求, 不在 target-action 里重入 GPUI.
    #[unsafe(super = NSButton)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Box<dyn Fn()>]
    struct XfmCaptionPin;
    impl XfmCaptionPin {
        #[unsafe(method(xfmTogglePin:))]
        fn toggle(&self, _: &NSButton) { (self.ivars())(); }
    }
);

fn update(button: &NSButton, pinned: bool) {
    let hint = NSString::from_str(xfm_core::tr(if pinned {
        "取消置顶"
    } else {
        "窗口置顶"
    }));
    button.setToolTip(Some(&hint));
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(if pinned { "pin.fill" } else { "pin" }),
        Some(&hint),
    );
    button.setImage(image.as_deref());
    if image.is_none() {
        button.setTitle(&hint);
        button.sizeToFit();
    }
}

// 仅使用原生标题栏.若系统只提供窄按钮组, 保留工具栏入口, 不向内容视图覆盖按钮.
fn bar(window: &NSWindow) -> Option<Retained<NSView>> {
    let close = window.standardWindowButton(NSWindowButton::CloseButton)?;
    // AppKit 主线程同步读取父视图.每次先取得强引用再访问, 不保存系统视图的裸指针.
    let mut view = unsafe { close.superview() }?;
    loop {
        let size = view.bounds().size;
        if size.height > 80. {
            return None;
        }
        if size.width >= 180. && size.height >= 20. {
            return Some(view);
        }
        view = unsafe { view.superview() }?;
    }
}

fn button(window: &NSWindow) -> Option<Retained<XfmCaptionPin>> {
    bar(window)?
        .subviews()
        .to_vec()
        .into_iter()
        .find_map(|view| view.downcast::<XfmCaptionPin>().ok())
}

pub(super) fn install(window: &NSWindow, notify: Box<dyn Fn()>) {
    let Some(bar) = bar(window) else { return };
    let main = window.mtm();
    let size = bar.bounds().size;
    let frame = NSRect::new(
        NSPoint::new(size.width - 36., (size.height - 20.) / 2.),
        NSSize::new(28., 20.),
    );
    let alloc = XfmCaptionPin::alloc(main).set_ivars(notify);
    // 只在主线程初始化按钮, 弱 target 是按钮自身, 由标题栏父视图保留.
    let button: Retained<XfmCaptionPin> = unsafe { msg_send![super(alloc), initWithFrame: frame] };
    button.setBordered(false);
    button.setTitle(&NSString::from_str(""));
    unsafe {
        button.setTarget(Some(&button));
        button.setAction(Some(sel!(xfmTogglePin:)));
    }
    update(&button, window.level() == NSFloatingWindowLevel);
    // 不给窗口添加额外的布局控制器, 保持 Quick Look 嵌入时原有的窗口布局.
    button.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewMinXMargin
            | NSAutoresizingMaskOptions::ViewMinYMargin
            | NSAutoresizingMaskOptions::ViewMaxYMargin,
    );
    bar.addSubview(&button);
}

pub(super) fn matches(window: &NSWindow, dark: bool, pinned: bool) -> bool {
    use objc2_app_kit::NSAppearanceCustomization;
    // AppKit 提供的只读常量在进程内有效, 检查实际窗口而非应用设置值.
    let (night, day) = unsafe { (NSAppearanceNameDarkAqua, NSAppearanceNameAqua) };
    let names = objc2_foundation::NSArray::from_slice(&[night, day]);
    let appearance = window
        .effectiveAppearance()
        .bestMatchFromAppearancesWithNames(&names);
    appearance.as_deref() == Some(if dark { night } else { day })
        && window.level()
            == if pinned {
                NSFloatingWindowLevel
            } else {
                NSNormalWindowLevel
            }
        && button(window).is_some_and(|b| !b.isHidden() && b.frame().size.width > 0.)
}

pub(super) fn pin(window: &NSWindow, pinned: bool) -> bool {
    let level = if pinned {
        NSFloatingWindowLevel
    } else {
        NSNormalWindowLevel
    };
    window.setLevel(level);
    let actual = window.level();
    if let Some(button) = button(window) {
        update(&button, actual == NSFloatingWindowLevel);
    }
    actual == level
}
