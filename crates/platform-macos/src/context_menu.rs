use std::{cell::Cell, ffi::c_void, io, ptr::NonNull};

use objc2::rc::{Retained, autoreleasepool};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSMenu, NSMenuItem, NSView};
use objc2_foundation::{NSObject, NSPoint, NSString};
use xfm_platform::MacMenuItem;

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
        for item in items {
            match item {
                MacMenuItem::Separator => menu.addItem(&NSMenuItem::separatorItem(main)),
                MacMenuItem::Command { id, title, enabled } => {
                    menu.addItem(&menu_item(main, &receiver, *id, title, *enabled));
                }
                MacMenuItem::Submenu { title, items } => {
                    let parent = NSMenuItem::new(main);
                    parent.setTitle(&NSString::from_str(title));
                    let submenu = NSMenu::new(main);
                    submenu.setAutoenablesItems(false);
                    submenu.setShowsStateColumn(false);
                    for (id, title) in items {
                        submenu.addItem(&menu_item(main, &receiver, *id, title, true));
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
