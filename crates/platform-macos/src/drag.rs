use std::{ffi::c_void, io, path::PathBuf, ptr::NonNull};

use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingFormation, NSDraggingItem,
    NSDraggingSession, NSDraggingSource, NSEventType, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};

mod provider;

pub(super) unsafe fn promises(
    view: NonNull<c_void>,
    items: Vec<xfm_platform::MacPromise>,
) -> io::Result<()> {
    let main =
        MainThreadMarker::new().ok_or_else(|| io::Error::other(xfm_core::tr("拖拽需要主线程")))?;
    let event = NSApplication::sharedApplication(main)
        .currentEvent()
        .filter(|e| e.r#type() == NSEventType::LeftMouseDragged)
        .ok_or(io::ErrorKind::Interrupted)?;
    if items.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // 只在当前主线程事件内借用窗口, 不传递给延迟写入回调.
    let view = unsafe { view.cast::<NSView>().as_ref() };
    let point = view.convertPoint_fromView(event.locationInWindow(), None);
    let mut writers = Vec::with_capacity(items.len());
    for (i, promise) in items.into_iter().enumerate() {
        let folder = promise.folder;
        let writer = provider::new(promise);
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&*writer),
        );
        let frame = NSRect::new(
            NSPoint::new(point.x + 10., point.y - 10. + i.min(5) as f64 * 3.),
            NSSize::new(22., 22.),
        );
        // 只取系统内存中的通用图标, 不查询尚未生成的文件.
        if i < 6
            && let Some(icon) = objc2_app_kit::NSImage::imageNamed(unsafe {
                if folder {
                    objc2_app_kit::NSImageNameFolder
                } else {
                    objc2_app_kit::NSImageNameMultipleDocuments
                }
            })
        {
            // NSImage 是 AppKit 支持的拖动内容, 在创建会话前由 item 持有.
            unsafe { item.setDraggingFrame_contents(frame, Some(&icon)) };
        } else {
            item.setDraggingFrame(frame);
        }
        writers.push(item);
    }
    begin(view, &event, &writers, 0, main);
    Ok(())
}

define_class!(
    // AppKit 在主线程向源对象查询拖拽效果.源对象没有可变状态.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    struct FileDragSource;

    unsafe impl NSObjectProtocol for FileDragSource {}

    unsafe impl NSDraggingSource for FileDragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn drag_mask(&self, _: &NSDraggingSession, _: NSDraggingContext) -> NSDragOperation {
            NSDragOperation::Copy
        }
    }
);

pub(super) unsafe fn start(
    view: NonNull<c_void>,
    paths: &[PathBuf],
    directories: &[bool],
    leader: usize,
) -> io::Result<()> {
    let main =
        MainThreadMarker::new().ok_or_else(|| io::Error::other(xfm_core::tr("拖拽需要主线程")))?;
    let Some(event) = NSApplication::sharedApplication(main).currentEvent() else {
        return Ok(());
    };
    if leader >= paths.len()
        || paths.len() != directories.len()
        || event.r#type() != NSEventType::LeftMouseDragged
    {
        return Ok(());
    }
    // GPUI 传入当前左键拖动事件对应的活跃窗口视图.
    let view = unsafe { view.cast::<NSView>().as_ref() };
    let point = view.convertPoint_fromView(event.locationInWindow(), None);
    let count = paths.len().min(8);
    let first = leader.saturating_sub(count / 2).min(paths.len() - count);
    let direction = if view.isFlipped() { 1. } else { -1. };
    let workspace = NSWorkspace::sharedWorkspace();
    let mut items = Vec::with_capacity(paths.len());
    for (index, path) in paths.iter().enumerate() {
        let url = super::file_url(path, directories[index])?;
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&*url),
        );
        // 每个 URL 都有合法的起始区域.只为鼠标附近的项目读取图标,投放保留完整选区.
        let visible = (first..first + count).contains(&index);
        let row = if visible {
            index as f64 - leader as f64
        } else {
            0.
        };
        let frame = NSRect::new(
            NSPoint::new(point.x + 12., point.y - 10. + direction * 22. * row),
            NSSize::new(20., 20.),
        );
        if visible {
            let icon = workspace.iconForFile(&NSString::from_str(&path.to_string_lossy()));
            // AppKit 拖拽图片接口接受 NSImage,并在会话中持有它.
            unsafe { item.setDraggingFrame_contents(frame, Some(&icon)) };
        } else {
            item.setDraggingFrame(frame);
        }
        items.push(item);
    }
    begin(view, &event, &items, leader, main);
    Ok(())
}

fn begin(
    view: &NSView,
    event: &objc2_app_kit::NSEvent,
    items: &[Retained<NSDraggingItem>],
    leader: usize,
    main: MainThreadMarker,
) {
    // AppKit 在主线程创建并持有源对象, 不将 NSView 交给后台任务.
    let source: Retained<FileDragSource> =
        unsafe { msg_send![super(FileDragSource::alloc(main).set_ivars(())), init] };
    let session = view.beginDraggingSessionWithItems_event_source(
        &NSArray::from_retained_slice(items),
        event,
        ProtocolObject::from_ref(&*source),
    );
    session.setDraggingLeaderIndex(leader as isize);
    session.setDraggingFormation(NSDraggingFormation::None);
}
