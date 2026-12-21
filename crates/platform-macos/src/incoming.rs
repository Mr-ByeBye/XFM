//! 只在落下时从拖放粘贴板取得文件承诺. 每项由系统异步交给私有暂存目录
use super::*;
use objc2_app_kit::{NSFilePromiseReceiver, NSPasteboardNameDrag};
use objc2_foundation::{NSDictionary, NSError, NSOperationQueue};
use std::{ptr::NonNull, sync::OnceLock};

pub(super) fn read() -> io::Result<xfm_platform::MacIncoming> {
    let _thread = MainThreadMarker::new().ok_or(io::ErrorKind::Other)?;
    // AppKit 提供常量和只读类型白名单. retain 接收对象, 不保留原粘贴板
    let board = NSPasteboard::pasteboardWithName(unsafe { NSPasteboardNameDrag });
    let classes = NSArray::from_slice(&[NSFilePromiseReceiver::class()]);
    let objects = unsafe { board.readObjectsForClasses_options(&classes, None) }
        .ok_or(io::ErrorKind::InvalidInput)?;
    if objects.is_empty() || objects.len() > 64 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let receivers = objects
        .to_vec()
        .into_iter()
        .map(|v| {
            v.downcast::<NSFilePromiseReceiver>()
                .map_err(|_| io::ErrorKind::InvalidData)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let count = receivers
        .iter()
        .map(|r| r.fileTypes().len().max(1))
        .sum::<usize>();
    if count > 64 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Box::new(move |dir, send| {
        static QUEUE: OnceLock<Retained<NSOperationQueue>> = OnceLock::new();
        let queue = QUEUE.get_or_init(|| {
            let q = NSOperationQueue::new();
            q.setMaxConcurrentOperationCount(2);
            q
        });
        let target = file_url(dir, true)?;
        let options = NSDictionary::new();
        for receiver in receivers {
            let submit = send.clone();
            let reader = block2::RcBlock::new(move |item: NonNull<NSURL>, error: *mut NSError| {
                // URL 仅在回调内借用, 非文件 URL 和部分失败均不提交
                let url = unsafe { item.as_ref() };
                if error.is_null() && url.isFileURL() {
                    submit(Ok(url_path(url)))
                } else {
                    submit(Err(io::ErrorKind::InvalidData.into()))
                }
            });
            // 使用空选项和独立有界队列, AppKit 复制 block. 回调仅发送 Rust 路径
            unsafe {
                receiver.receivePromisedFilesAtDestination_options_operationQueue_reader(
                    &target, &options, queue, &reader,
                )
            }
        }
        Ok(count)
    }))
}
