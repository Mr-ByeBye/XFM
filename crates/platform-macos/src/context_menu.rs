use std::{cell::Cell, ffi::c_void, io, ptr::NonNull};

use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSColor, NSImage, NSImageSymbolConfiguration, NSMenu, NSMenuDelegate, NSMenuItem, NSView,
};
use objc2_foundation::{NSData, NSOperationQueue, NSSize};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSString};
use std::path::PathBuf;
use xfm_platform::{MacMenuItem, MacMenuProvider, MacSubmenuLoader};

type IconList = std::collections::VecDeque<(PathBuf, Option<Retained<NSImage>>)>;
thread_local! {
    // AppKit 只在主线程读写此缓存. 同一路径并发请求共用一个后台工作项
    static ICONS:std::cell::RefCell<IconList>=const{std::cell::RefCell::new(std::collections::VecDeque::new())};
    static QUEUE:Retained<NSOperationQueue>={
        let queue=NSOperationQueue::new();
        queue.setMaxConcurrentOperationCount(1);
        queue
    };
}
fn cached_icon(path: PathBuf) -> Option<Retained<NSImage>> {
    ICONS.with_borrow_mut(|items| {
        if let Some((_, image)) = items.iter().find(|(p, _)| p == &path) {
            return image.clone();
        }
        if items.len() >= 96 {
            items.pop_front();
        }
        items.push_back((path.clone(), None));
        let work = block2::RcBlock::new(move || {
            let bytes = super::icons::menu_bitmap(&path);
            let path = path.clone();
            let done = block2::RcBlock::new(move || {
                let Some(data) = bytes.as_ref() else { return };
                let Some(image) =
                    NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(data))
                else {
                    return;
                };
                image.setSize(NSSize::new(16., 16.));
                ICONS.with_borrow_mut(|items| {
                    if let Some(slot) = items.iter_mut().find(|(p, _)| p == &path) {
                        slot.1 = Some(image)
                    }
                });
            });
            // 队列复制 block, 仅路径与小尺寸位图字节跨线程
            unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&done) }
        });
        // 串行队列复制 block, 不持有菜单和窗口指针
        QUEUE.with(|q| unsafe { q.addOperationWithBlock(&work) });
        None
    })
}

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
    provider: Option<MacMenuProvider>,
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
                let image = state
                    .provider
                    .as_ref()
                    .and_then(|get| get(id))
                    .and_then(cached_icon);
                row.setImage(image.as_deref().or(state.image.as_deref()));
                menu.addItem(&row);
            }
        }
    }
);

fn menu_symbol(color: bool, name: &str) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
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
    provider: MacMenuProvider,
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
        let nested = std::cell::OnceCell::new();
        // NSMenu 弱引用 delegate, 同步追踪结束前必须保留所有子菜单的接收器
        let mut delegates = Vec::new();
        let mark = |item: &NSMenuItem, system: bool, path: Option<PathBuf>| {
            if color_icons.is_some()
                && let Some(image) = path.and_then(cached_icon)
            {
                item.setImage(Some(&image));
                return;
            }
            if system && let Some(color) = color_icons {
                let image = symbol.get_or_init(|| menu_symbol(color, "command"));
                item.setImage(image.as_deref());
            }
        };
        let mark_parent = |parent: &NSMenuItem, system: bool, path: Option<PathBuf>| {
            if let Some(color) = color_icons {
                if let Some(image) = path.and_then(cached_icon) {
                    parent.setImage(Some(&image));
                } else if system {
                    let image = nested.get_or_init(|| menu_symbol(color, "list.bullet.indent"));
                    parent.setImage(image.as_deref());
                }
            }
        };
        for item in items {
            match item {
                MacMenuItem::Separator => menu.addItem(&NSMenuItem::separatorItem(main)),
                MacMenuItem::ApplicationSubmenu { title, load } => {
                    let parent = NSMenuItem::new(main);
                    mark_parent(&parent, true, None);
                    parent.setTitle(&NSString::from_str(title));
                    let submenu = NSMenu::new(main);
                    submenu.setAutoenablesItems(false);
                    submenu.setShowsStateColumn(false);
                    let delegate = ApplicationDelegate::alloc(main).set_ivars(ApplicationState {
                        receiver: receiver.clone(),
                        image: color_icons.and_then(|color| {
                            symbol.get_or_init(|| menu_symbol(color, "command")).clone()
                        }),
                        load: load.clone(),
                        provider: color_icons.map(|_| provider.clone()),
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
                    mark(&row, *system, provider(*id));
                    menu.addItem(&row);
                }
                MacMenuItem::Submenu {
                    title,
                    items,
                    system,
                } => {
                    let parent = NSMenuItem::new(main);
                    let common = items
                        .first()
                        .and_then(|(id, _)| provider(*id))
                        .filter(|path| {
                            items
                                .iter()
                                .all(|(id, _)| provider(*id).as_ref() == Some(path))
                        });
                    mark_parent(&parent, *system, common);
                    parent.setTitle(&NSString::from_str(title));
                    let submenu = NSMenu::new(main);
                    submenu.setAutoenablesItems(false);
                    submenu.setShowsStateColumn(false);
                    for (id, title) in items {
                        let child = menu_item(main, &receiver, *id, title, true);
                        mark(&child, *system, provider(*id));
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
