use std::{cell::Cell, ffi::c_void, io, ptr::NonNull};

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSColor, NSImage, NSImageSymbolConfiguration, NSMenu, NSMenuDelegate, NSMenuItem, NSView,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSString};
use xfm_platform::{MacMenuItem, MacSubmenuLoader};

define_class!(
    // NSObject 没有额外的子类约束.AppKit 在主线程调用此对象.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<Option<usize>>]
    struct MenuSelection;

    impl MenuSelection {
        #[unsafe(method(xfmChoose:))]
        fn choose(&self, item: &NSMenuItem) {
            self.ivars().set(usize::try_from(item.tag()).ok());
        }
    }
);

struct ApplicationState {
    receiver: Retained<MenuSelection>,
    load: MacSubmenuLoader,
    image: Option<Retained<NSImage>>,
    filled: Cell<bool>,
}

define_class!(
    // AppKit 在主线程即将展示子菜单时才请求内容. 不改父菜单或已显示的行
    #[unsafe(super = NSObject)]
    #[name = "XFMApplicationMenuDelegate"]
    #[thread_kind = MainThreadOnly]
    #[ivars = ApplicationState]
    struct ApplicationDelegate;

    unsafe impl NSObjectProtocol for ApplicationDelegate {}
    unsafe impl NSMenuDelegate for ApplicationDelegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn update(&self, menu: &NSMenu) {
            let state = self.ivars();
            if state.filled.replace(true) {
                return;
            }
            let choices = (state.load)();
            if choices.is_empty() {
                menu.addItem(&menu_item(
                    self.mtm(),
                    &state.receiver,
                    0,
                    xfm_core::tr("暂无可用项"),
                    false,
                ));
                return;
            }
            for (id, label) in choices {
                let row = menu_item(self.mtm(), &state.receiver, id, &label, true);
                row.setImage(state.image.as_deref());
                menu.addItem(&row);
            }
        }
    }
);

fn command_symbol(color: bool) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("command"),
        Some(&NSString::from_str("macOS")),
    )?;
    if color && objc2::available!(macos = 12.0) {
        let config = NSImageSymbolConfiguration::configurationWithHierarchicalColor(
            &NSColor::controlAccentColor(),
        );
        if let Some(tinted) = image.imageWithSymbolConfiguration(&config) {
            return Some(tinted);
        }
    }
    Some(image)
}

fn menu_item(
    main: MainThreadMarker,
    selection: &MenuSelection,
    id: usize,
    title: &str,
    enabled: bool,
) -> Retained<NSMenuItem> {
    // 本菜单追踪期间 selection 保持有效,选择器签名为 AppKit 的 target-action.
    unsafe {
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(main),
            &NSString::from_str(title),
            Some(sel!(xfmChoose:)),
            &NSString::new(),
        );
        item.setTarget(Some(selection));
        item.setTag(id as isize);
        item.setEnabled(enabled);
        item
    }
}

pub(super) unsafe fn show(
    view: NonNull<c_void>,
    point: (f64, f64),
    items: &[MacMenuItem],
    color_icons: Option<bool>,
) -> io::Result<Option<usize>> {
    let main = MainThreadMarker::new()
        .ok_or_else(|| io::Error::other(xfm_core::tr("原生菜单需要主线程")))?;
    autoreleasepool(|_| {
        // 调用方提供仍存活的 GPUI 内容视图.持有引用可跨越原生菜单的嵌套事件循环.
        let view = unsafe { Retained::retain(view.cast::<NSView>().as_ptr()) }
            .ok_or_else(|| io::Error::other(xfm_core::tr("找不到 AppKit 内容视图")))?;
        if view.window().is_none() {
            return Ok(None);
        }
        let receiver = MenuSelection::alloc(main).set_ivars(Cell::new(None));
        let receiver: Retained<MenuSelection> = unsafe { msg_send![super(receiver), init] };
        let menu = NSMenu::new(main);
        menu.setAutoenablesItems(false);
        menu.setShowsStateColumn(false);
        // 同一次弹出共用一张系统符号图, 让 AppKit 负责缩放, 高亮和深浅色外观
        let symbol = std::cell::OnceCell::new();
        // NSMenu 弱引用 delegate, 同步追踪结束前必须保留所有子菜单的接收器
        let mut delegates = Vec::new();
        let mark = |item: &NSMenuItem, system: bool| {
            if system && let Some(color) = color_icons {
                let image = symbol.get_or_init(|| command_symbol(color));
                item.setImage(image.as_deref());
            }
        };
        for item in items {
            match item {
                MacMenuItem::Separator => menu.addItem(&NSMenuItem::separatorItem(main)),
                MacMenuItem::ApplicationSubmenu { title, load } => {
                    let parent = NSMenuItem::new(main);
                    mark(&parent, true);
                    parent.setTitle(&NSString::from_str(title));
                    let submenu = NSMenu::new(main);
                    submenu.setAutoenablesItems(false);
                    submenu.setShowsStateColumn(false);
                    let delegate = ApplicationDelegate::alloc(main).set_ivars(ApplicationState {
                        receiver: receiver.clone(),
                        image: symbol.get().cloned().flatten(),
                        load: load.clone(),
                        filled: Cell::new(false),
                    });
                    // 标准 NSObject 初始化, 无额外参数, delegate 只访问本次菜单的状态
                    let delegate: Retained<ApplicationDelegate> =
                        unsafe { msg_send![super(delegate), init] };
                    submenu.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                    delegates.push(delegate);
                    parent.setSubmenu(Some(&submenu));
                    menu.addItem(&parent);
                }
                MacMenuItem::Command {
                    id,
                    title,
                    enabled,
                    system,
                } => {
                    let row = menu_item(main, &receiver, *id, title, *enabled);
                    mark(&row, *system);
                    menu.addItem(&row);
                }
                MacMenuItem::Submenu {
                    title,
                    items,
                    system,
                } => {
                    let parent = NSMenuItem::new(main);
                    mark(&parent, *system);
                    parent.setTitle(&NSString::from_str(title));
                    let submenu = NSMenu::new(main);
                    submenu.setAutoenablesItems(false);
                    submenu.setShowsStateColumn(false);
                    for (id, title) in items {
                        let child = menu_item(main, &receiver, *id, title, true);
                        mark(&child, *system);
                        submenu.addItem(&child);
                    }
                    parent.setSubmenu(Some(&submenu));
                    menu.addItem(&parent);
                }
            }
        }
        let bounds = view.bounds();
        let offset_y = if view.isFlipped() {
            point.1
        } else {
            bounds.size.height - point.1
        };
        let origin = NSPoint::new(bounds.origin.x + point.0, bounds.origin.y + offset_y);
        menu.popUpMenuPositioningItem_atLocation_inView(None, origin, Some(&view));
        Ok(receiver.ivars().get())
    })
}
