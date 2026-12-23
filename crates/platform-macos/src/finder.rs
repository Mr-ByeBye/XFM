use super::*;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSColor, NSColorSpace, NSSharingServicePicker};
use objc2_foundation::{NSDictionary, NSNumber, NSRect, NSRectEdge, NSSize, NSString};

// 属性窗口后台读取元数据, 不解析或覆写 Finder 的私有扩展属性
pub(super) fn tags(path: &Path) -> Option<(Vec<String>, Option<u32>)> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.is_symlink() {
        return None;
    }
    autoreleasepool(|_| {
        let url = file_url(path, meta.is_dir()).ok()?;
        let mut names = None;
        let mut color = None;
        // 仅使用 Foundation 公开键, 取回的对象逐项检查类型
        unsafe {
            url.getResourceValue_forKey_error(&mut names, objc2_foundation::NSURLTagNamesKey)
                .ok()?;
            let _ =
                url.getResourceValue_forKey_error(&mut color, objc2_foundation::NSURLLabelColorKey);
        }
        let names = names?
            .downcast::<NSArray>()
            .ok()?
            .to_vec()
            .into_iter()
            .filter_map(|name| name.downcast::<NSString>().ok().map(|s| s.to_string()))
            .collect::<Vec<_>>();
        let color = color
            .and_then(|c| c.downcast::<NSColor>().ok())
            .and_then(|c| c.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()))
            .map(|c| {
                [c.redComponent(), c.greenComponent(), c.blueComponent()]
                    .into_iter()
                    .fold(0u32, |rgb, v| {
                        (rgb << 8) | (v.clamp(0., 1.) * 255.).round() as u32
                    })
            });
        (!names.is_empty() || color.is_some()).then_some((names, color))
    })
}

pub(super) fn announce(message: &str, urgent: bool) {
    use objc2_app_kit::{
        NSAccessibilityAnnouncementKey, NSAccessibilityAnnouncementRequestedNotification,
        NSAccessibilityPostNotificationWithUserInfo, NSAccessibilityPriorityKey,
        NSAccessibilityPriorityLevel,
    };
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    if message.is_empty() || !NSWorkspace::sharedWorkspace().isVoiceOverEnabled() {
        return;
    }
    let Some(window) = NSApplication::sharedApplication(main).keyWindow() else {
        return;
    };
    let priority = if urgent {
        NSAccessibilityPriorityLevel::High
    } else {
        NSAccessibilityPriorityLevel::Medium
    };
    let text = NSString::from_str(message);
    let level = NSNumber::new_isize(priority.0);
    // 窗口和公告字典在同步通知期间存活, 值类型分别为 NSString 和 NSNumber
    unsafe {
        let info = NSDictionary::<NSString, AnyObject>::from_slices(
            &[NSAccessibilityAnnouncementKey, NSAccessibilityPriorityKey],
            &[&*text, &*level],
        );
        NSAccessibilityPostNotificationWithUserInfo(
            &window,
            NSAccessibilityAnnouncementRequestedNotification,
            Some(&info),
        );
    }
}

pub(super) unsafe fn share(
    view: std::ptr::NonNull<std::ffi::c_void>,
    paths: &[PathBuf],
) -> io::Result<()> {
    let _main = MainThreadMarker::new().ok_or(io::ErrorKind::InvalidInput)?;
    if paths.is_empty() || paths.iter().any(|p| !p.is_absolute()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // 持有主线程传入的活动视图, 仅传递本地文件 URL, 分享目标由用户在系统面板选择
    let view = unsafe { Retained::retain(view.cast::<NSView>().as_ptr()) }
        .ok_or(io::ErrorKind::InvalidInput)?;
    let window = view.window().ok_or(io::ErrorKind::NotConnected)?;
    let urls = paths
        .iter()
        .map(|p| file_url(p, false).map(|url| url.into_super().into_super()))
        .collect::<io::Result<Vec<Retained<AnyObject>>>>()?;
    let items = NSArray::from_retained_slice(&urls);
    // 数组元素均为实现分享协议的 NSURL
    let picker =
        unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
    let point = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
    picker.showRelativeToRect_ofView_preferredEdge(
        NSRect::new(point, NSSize::new(1., 1.)),
        &view,
        NSRectEdge::MaxY,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_multiple_finder_tags_without_changing_the_file() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!(
            "xfm-tags-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut file = std::fs::File::create_new(&path).unwrap();
        file.write_all(b"sample").unwrap();
        drop(file);
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let fixture = Fixture(path);
        autoreleasepool(|_| {
            let url = file_url(&fixture.0, false).unwrap();
            let names = NSArray::from_retained_slice(&[
                NSString::from_str("XFM-A"),
                NSString::from_str("XFM-B"),
            ]);
            // 仅在本次独占创建的临时文件上写入两个系统标签
            unsafe {
                url.setResourceValue_forKey_error(Some(&names), objc2_foundation::NSURLTagNamesKey)
            }
            .unwrap();
        });
        let (mut names, _) = tags(&fixture.0).unwrap();
        names.sort();
        assert_eq!(names, ["XFM-A", "XFM-B"]);
        assert_eq!(std::fs::read(&fixture.0).unwrap(), b"sample");
    }
}
