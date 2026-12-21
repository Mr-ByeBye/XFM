//! 每个顶层项目一个文件承诺, Finder 接收后才在共享队列中生成内容.
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::OnceLock,
};

use objc2::{
    AnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::ProtocolObject,
};
use objc2_app_kit::{NSFilePromiseProvider, NSFilePromiseProviderDelegate};
use objc2_foundation::{NSError, NSObject, NSObjectProtocol, NSOperationQueue, NSString, NSURL};
use xfm_platform::MacPromise;

define_class!(
    // 不持有视图或 GPUI 实体.文件名查询在主线程, 生成内容在后台队列.
    #[unsafe(super = NSObject)]
    #[name = "XFMFilePromiseDelegate"]
    #[ivars = MacPromise]
    struct Writer;

    unsafe impl NSObjectProtocol for Writer {}
    unsafe impl NSFilePromiseProviderDelegate for Writer {
        #[unsafe(method_id(filePromiseProvider:fileNameForType:))]
        fn name(&self, _: &NSFilePromiseProvider, _: &NSString) -> Retained<NSString> {
            NSString::from_str(&self.ivars().name)
        }

        #[unsafe(method_id(operationQueueForFilePromiseProvider:))]
        fn queue(&self, _: &NSFilePromiseProvider) -> Retained<NSOperationQueue> {
            static QUEUE: OnceLock<Retained<NSOperationQueue>> = OnceLock::new();
            QUEUE
                .get_or_init(|| {
                    let queue = NSOperationQueue::new();
                    // 压缩包解码工作区较大, 一次只展开一个根项目.
                    queue.setMaxConcurrentOperationCount(1);
                    queue
                })
                .clone()
        }

        #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
        fn write(
            &self,
            _: &NSFilePromiseProvider,
            url: &NSURL,
            done: &block2::DynBlock<dyn Fn(*mut NSError)>,
        ) {
            // 不允许 Rust 展开越过 Objective-C 边界, 所有路径都恰好回调一次.
            let result = catch_unwind(AssertUnwindSafe(|| {
                if !url.isFileURL() {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                (self.ivars().write)(&crate::url_path(url))
            }))
            .unwrap_or_else(|_| Err(io::ErrorKind::Other.into()));
            if let Err(err) = result {
                let code = err.raw_os_error().unwrap_or(libc::EIO);
                // 使用系统 POSIX 错误域, 无额外用户信息.错误对象保持至同步回调结束.
                let failure = unsafe {
                    NSError::errorWithDomain_code_userInfo(
                        &NSString::from_str("NSPOSIXErrorDomain"),
                        code as isize,
                        None,
                    )
                };
                done.call((Retained::as_ptr(&failure).cast_mut(),));
            } else {
                done.call((ptr::null_mut(),));
            }
        }
    }
);

pub(super) fn new(item: MacPromise) -> Retained<NSFilePromiseProvider> {
    let uti = if item.folder {
        "public.folder"
    } else if item.name.ends_with(".png") {
        "public.png"
    } else if item.name.ends_with(".txt") {
        "public.plain-text"
    } else {
        "public.data"
    };
    // NSObject 的 init 在当前线程初始化, ivars 仅包含不可变的 Send + Sync 数据.
    let writer: Retained<Writer> =
        unsafe { msg_send![super(Writer::alloc().set_ivars(item)), init] };
    let provider = NSFilePromiseProvider::initWithFileType_delegate(
        NSFilePromiseProvider::alloc(),
        &NSString::from_str(uti),
        ProtocolObject::from_ref(&*writer),
    );
    // delegate 是弱引用.userInfo 由同一 provider 强持有, writer 不反向引用 provider.
    unsafe { provider.setUserInfo(Some(&writer)) };
    provider
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delegate_lives_with_provider_and_reports_write_failure_once() {
        use std::{cell::Cell, rc::Rc};
        objc2::rc::autoreleasepool(|_| {
            let provider = new(MacPromise {
                name: "item.txt".into(),
                folder: false,
                write: Box::new(|_| Err(io::ErrorKind::AlreadyExists.into())),
            });
            let target = crate::file_url(&std::env::temp_dir().join("item.txt"), false).unwrap();
            let outcome = Rc::new(Cell::new((0, false)));
            let state = outcome.clone();
            let completion = block2::StackBlock::new(move |error: *mut NSError| {
                state.set((state.get().0 + 1, !error.is_null()));
            });
            let delegate = provider.delegate().unwrap();
            delegate.filePromiseProvider_writePromiseToURL_completionHandler(
                &provider,
                &target,
                &completion,
            );
            assert_eq!(outcome.get(), (1, true));
        });
    }
}
