#![cfg(target_os = "macos")]

use std::{
    ffi::{CStr, CString, OsStr},
    fs::Metadata,
    io,
    mem::MaybeUninit,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
};

use objc2::{
    AnyThread, ClassType, MainThreadMarker,
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_app_kit::{NSApplication, NSImage, NSPasteboard, NSView, NSWorkspace};
use objc2_foundation::{
    NSArray, NSData, NSFileManager, NSSearchPathDirectory as Directory,
    NSSearchPathDomainMask as Domain, NSURL, NSVolumeEnumerationOptions,
};
use xfm_platform::{Place, PlaceKind, Platform};

pub struct Mac;

mod bucket_key;
mod caption;
mod cloud;
mod console;
mod context_menu;
mod drag;
mod file_ops;
mod file_services;
mod finder;
mod icons;
mod image_io;
mod incoming;
mod integration;
mod menu_actions;
mod preview;
#[path = "mounts.rs"]
mod search;
mod status;
mod trash;
mod volumes;
mod windows;
pub use windows::{launch_window, receive_tab};

pub fn set_app_icon(png: &[u8]) {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    autoreleasepool(|_| {
        let data = NSData::with_bytes(png);
        let Some(icon) = NSImage::initWithData(NSImage::alloc(), &data) else {
            eprintln!("无法读取 XFM Dock 图标");
            return;
        };
        let app = NSApplication::sharedApplication(main_thread);
        // 当前位于主线程,传入非空 NSImage,AppKit 会持有图标.
        unsafe { app.setApplicationIconImage(Some(&icon)) };
    });
}

impl Platform for Mac {
    fn bucket_key(&self, id: &str) -> io::Result<Vec<u8>> {
        bucket_key::get(id)
    }

    fn set_bucket_key(&self, id: &str, data: Option<&[u8]>) -> io::Result<()> {
        bucket_key::set(id, data)
    }

    fn cloud_roots(&self) -> io::Result<Vec<xfm_platform::CloudRoot>> {
        cloud::roots()
    }

    fn cloud_identity(&self, path: &Path) -> io::Result<String> {
        cloud::identity(path)
    }

    fn explore_directory(&self, path: &Path) -> io::Result<()> {
        run_open(
            Command::new("/usr/bin/open")
                .arg("-b")
                .arg("com.apple.finder")
                .arg(path),
        )
    }

    fn folder_handler(
        &self,
        change: Option<(xfm_platform::FolderHandler, bool)>,
    ) -> io::Result<xfm_platform::FolderHandler> {
        autoreleasepool(|_| integration::handler(change))
    }
    fn external_target(&self, url: &str) -> io::Result<xfm_platform::ExternalTarget> {
        autoreleasepool(|_| integration::target(url))
    }
    fn console(
        &self,
        dir: &Path,
        kind: xfm_platform::TerminalKind,
        cols: u16,
        rows: u16,
    ) -> io::Result<xfm_platform::ConsoleSession> {
        console::start(dir, kind, cols, rows)
    }

    fn search_boundaries(&self) -> io::Result<std::collections::HashSet<PathBuf>> {
        search::boundaries()
    }
    fn search_volume(&self, root: &Path) -> Option<String> {
        search::identity(root)
    }
    fn decode_preview(&self, data: &[u8], edge: u32) -> Option<xfm_platform::PreviewBitmap> {
        image_io::bytes(data, edge)
    }
    fn decode_large_preview(
        &self,
        file: &std::fs::File,
        kind: xfm_platform::LargeImageFormat,
        edge: u32,
    ) -> Option<xfm_platform::PreviewBitmap> {
        image_io::file(file, kind, edge)
    }
    fn preview_summary_access(&self, path: &Path) -> xfm_platform::PreviewAccess {
        preview::checked_access(path)
    }
    fn preview_access(&self, path: &Path) -> xfm_platform::PreviewAccess {
        preview::entry_access(path)
    }
    fn preview_attributes_allowed(&self, mode: u32) -> bool {
        matches!(
            (mode as libc::mode_t) & libc::S_IFMT,
            libc::S_IFREG | libc::S_IFDIR
        )
    }
    unsafe fn mac_embed_preview(
        &self,
        view: std::ptr::NonNull<std::ffi::c_void>,
        path: &Path,
        footer: f64,
    ) -> io::Result<Box<dyn xfm_platform::MacPreviewView>> {
        let _main = MainThreadMarker::new()
            .ok_or_else(|| io::Error::other(xfm_core::tr("预览需要主线程")))?;
        // GPUI 从主线程当前窗口借出内容视图, 不保留其裸指针
        let parent = unsafe { view.cast::<NSView>().as_ref() };
        preview::embed(parent, path, footer)
    }
    fn mac_quick_look(
        &self,
        path: &Path,
        cancelled: &dyn Fn() -> bool,
        started: &dyn Fn(),
    ) -> io::Result<()> {
        preview::quick_look(path, cancelled, started)
    }

    fn volume_space(&self, root: &Path) -> Option<xfm_platform::VolumeSpace> {
        let path = CString::new(root.as_os_str().as_bytes()).ok()?;
        let mut stats = MaybeUninit::<libc::statfs>::uninit();
        // 在后台读取卷统计信息, 仅在系统调用成功后访问已填充的结构
        if unsafe { libc::statfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
            return None;
        }
        let stats = unsafe { stats.assume_init() };
        let block = u64::from(stats.f_bsize);
        let total = stats.f_blocks.checked_mul(block)?;
        let available = stats.f_bavail.checked_mul(block)?;
        (total > 0 && available <= total).then_some(xfm_platform::VolumeSpace { total, available })
    }

    fn mac_status_item(
        &self,
        notify: Box<dyn Fn(xfm_platform::MacStatusAction)>,
    ) -> Option<Box<dyn xfm_platform::MacStatusItem>> {
        status::create(notify)
    }

    fn mac_appearance(&self, dark: Option<bool>) {
        caption::appearance(dark);
    }

    unsafe fn mac_window_action(
        &self,
        view: std::ptr::NonNull<std::ffi::c_void>,
        action: xfm_platform::MacWindowAction,
    ) -> bool {
        if MainThreadMarker::new().is_none() {
            return false;
        }
        // 只在同步调用内访问 GPUI 主线程借出的内容视图
        let view = unsafe { view.cast::<NSView>().as_ref() };
        let Some(window) = view.window() else {
            return false;
        };
        match action {
            xfm_platform::MacWindowAction::InstallPin(notify) => caption::install(&window, notify),
            xfm_platform::MacWindowAction::CheckCaption { dark, pinned } => {
                return caption::matches(&window, dark, pinned);
            }
            xfm_platform::MacWindowAction::Pin(pin) => return caption::pin(&window, pin),
            xfm_platform::MacWindowAction::Hide => window.orderOut(None),
            xfm_platform::MacWindowAction::IsVisible => {
                return window.isVisible() && !window.isMiniaturized();
            }
            xfm_platform::MacWindowAction::RestoreFromDock => {
                if window.isMiniaturized() {
                    window.deminiaturize(None);
                }
                window.makeKeyAndOrderFront(None);
            }
        }
        true
    }

    unsafe fn mac_drag_files(
        &self,
        view: std::ptr::NonNull<std::ffi::c_void>,
        paths: &[PathBuf],
        directories: &[bool],
        leader: usize,
    ) -> io::Result<()> {
        unsafe { drag::start(view, paths, directories, leader) }
    }

    unsafe fn mac_drag_promises(
        &self,
        view: std::ptr::NonNull<std::ffi::c_void>,
        items: Vec<xfm_platform::MacPromise>,
    ) -> io::Result<()> {
        // 调用者保证 view 仍在本次主线程拖动回调中有效.
        unsafe { drag::promises(view, items) }
    }

    unsafe fn mac_context_menu(
        &self,
        view: std::ptr::NonNull<std::ffi::c_void>,
        point: (f64, f64),
        items: &[xfm_platform::MacMenuItem],
        color_icons: Option<bool>,
        provider: xfm_platform::MacMenuProvider,
    ) -> io::Result<Option<usize>> {
        unsafe { context_menu::show(view, point, items, color_icons, provider) }
    }

    unsafe fn mac_window_directory(
        &self,
        view: std::ptr::NonNull<std::ffi::c_void>,
        directory: Option<&Path>,
    ) {
        if MainThreadMarker::new().is_none() {
            return;
        }
        autoreleasepool(|_| {
            // 从 GPUI 借用有主线程生命周期的 NSView,只在此次调用使用.
            let view = unsafe { view.cast::<NSView>().as_ref() };
            if let Some(window) = view.window() {
                let url = directory.and_then(|path| file_url(path, true).ok());
                window.setRepresentedURL(url.as_deref());
            }
        });
    }

    fn file_icon(&self, kind: &xfm_platform::FileIconKind) -> Option<xfm_platform::FileIcon> {
        icons::file_icon(kind)
    }

    fn mac_clipboard_sequence(&self) -> Option<u32> {
        autoreleasepool(|_| u32::try_from(NSPasteboard::generalPasteboard().changeCount()).ok())
    }

    fn mac_copy_files(&self, paths: &[PathBuf]) -> io::Result<()> {
        autoreleasepool(|_| {
            let mut objects = Vec::with_capacity(paths.len());
            for path in paths {
                objects.push(ProtocolObject::from_retained(file_url(path, false)?));
            }
            let pasteboard = NSPasteboard::generalPasteboard();
            pasteboard.clearContents();
            if pasteboard.writeObjects(&NSArray::from_retained_slice(&objects)) {
                Ok(())
            } else {
                Err(io::Error::other(xfm_core::tr("无法写入系统文件剪贴板")))
            }
        })
    }

    fn mac_incoming(&self) -> io::Result<xfm_platform::MacIncoming> {
        incoming::read()
    }
    fn mac_paste_files(&self) -> Vec<PathBuf> {
        autoreleasepool(|_| {
            let pasteboard = NSPasteboard::generalPasteboard();
            let classes = NSArray::from_slice(&[NSURL::class()]);
            // 仅请求 NSURL 类,且只接受剪贴板里的本地文件 URL.
            unsafe { pasteboard.readObjectsForClasses_options(&classes, None) }
                .map(|objects| {
                    objects
                        .to_vec()
                        .into_iter()
                        .filter_map(|object| object.downcast::<NSURL>().ok())
                        .filter(|url| url.isFileURL())
                        .map(|url| url_path(&url))
                        .filter(|path| path.is_absolute())
                        .collect()
                })
                .unwrap_or_default()
        })
    }

    fn default_program(&self, path: &Path) -> Option<String> {
        autoreleasepool(|_| {
            let url = file_url(path, false).ok()?;
            let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url)?;
            Some(url_path(&app).file_stem()?.to_string_lossy().into_owned())
        })
    }

    fn mac_file_services(&self) -> Vec<(String, PathBuf)> {
        file_services::discover()
    }

    fn mac_perform_service(&self, id: &str, paths: &[PathBuf]) -> io::Result<()> {
        file_services::perform(id, paths)
    }

    fn mac_create_alias(&self, path: &Path) -> io::Result<PathBuf> {
        menu_actions::alias(path)
    }

    unsafe fn mac_services(
        &self,
        view: std::ptr::NonNull<std::ffi::c_void>,
        paths: &[PathBuf],
    ) -> io::Result<()> {
        // 入口保证 NSView 在本次同步菜单调用期间有效
        unsafe { menu_actions::services(view, paths) }
    }

    fn mac_shortcuts(&self) -> io::Result<Vec<(String, String)>> {
        menu_actions::shortcuts()
    }

    fn mac_run_shortcut(&self, id: &str, paths: &[PathBuf]) -> io::Result<()> {
        menu_actions::run_shortcut(id, paths)
    }

    fn mac_open_with_apps(&self, path: &Path) -> Vec<(String, PathBuf)> {
        autoreleasepool(|_| {
            let Ok(url) = file_url(path, false) else {
                return Vec::new();
            };
            let mut apps = NSWorkspace::sharedWorkspace()
                .URLsForApplicationsToOpenURL(&url)
                .to_vec()
                .into_iter()
                .filter_map(|url| {
                    let app = url_path(&url);
                    let name = app.file_stem()?.to_string_lossy().into_owned();
                    Some((name, app))
                })
                .collect::<Vec<_>>();
            apps.sort_unstable();
            apps.dedup();
            apps
        })
    }

    fn mac_open_with(&self, path: &Path, application: &Path) -> io::Result<()> {
        run_open(
            Command::new("/usr/bin/open")
                .arg("-a")
                .arg(application)
                .arg(path),
        )
    }

    fn mac_open_terminal(&self, directory: &Path) -> io::Result<()> {
        run_open(
            Command::new("/usr/bin/open")
                .args(["-b", "com.apple.Terminal"])
                .arg(directory),
        )
    }

    fn mac_info(&self, path: &Path) -> io::Result<()> {
        // 仅在用户主动打开简介时请求 Finder. 文件路径独立传入, 不参与构造脚本
        if !path.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        run_open(
            Command::new("/usr/bin/osascript")
                .args([
                    "-e",
                    "on run argv",
                    "-e",
                    "set selectedItem to POSIX file (item 1 of argv)",
                    "-e",
                    r#"tell application "Finder" to open information window of selectedItem"#,
                    "-e",
                    "end run",
                ])
                .arg(path),
        )
    }
    fn mac_volume_info(&self, path: &Path) -> (String, String) {
        let label =
            autoreleasepool(|_| file_url(path, true).ok().and_then(|url| volume_name(&url)))
                .unwrap_or_default();
        let mut info = MaybeUninit::<libc::statfs>::uninit();
        let mut fs = String::new();
        if let Ok(p) = CString::new(path.as_os_str().as_bytes()) {
            // 路径在调用期间有效, 仅在成功后读取结构内定长的文件系统名称
            if unsafe { libc::statfs(p.as_ptr(), info.as_mut_ptr()) } == 0 {
                let data = unsafe { info.assume_init() }.f_fstypename;
                fs = data
                    .iter()
                    .take_while(|c| **c != 0)
                    .map(|&c| (c as u8) as char)
                    .collect();
            }
        }
        (fs, label)
    }
    fn property_fields(&self, path: &Path) -> Vec<(&'static str, String)> {
        self.shortcut_target(path)
            .map(|dest| vec![("目标", dest)])
            .unwrap_or_default()
    }
    fn mac_finder_tags(&self, path: &Path) -> Option<(Vec<String>, Option<u32>)> {
        finder::tags(path)
    }
    fn double_click_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs_f64(objc2_app_kit::NSEvent::doubleClickInterval())
    }
    fn mac_drop_modifiers(&self) -> Option<(bool, bool)> {
        use objc2_app_kit::{NSEvent, NSEventModifierFlags as Flags};
        MainThreadMarker::new()?;
        let flags = NSEvent::modifierFlags_class();
        Some((
            flags.contains(Flags::Command),
            flags.contains(Flags::Option),
        ))
    }

    fn mac_announce(&self, message: &str, urgent: bool) {
        finder::announce(message, urgent)
    }
    unsafe fn mac_share(
        &self,
        view: std::ptr::NonNull<std::ffi::c_void>,
        paths: &[PathBuf],
    ) -> io::Result<()> {
        // 调用方保证当前 AppKit 视图仍有效
        unsafe { finder::share(view, paths) }
    }
    fn mac_reveal(&self, paths: &[PathBuf]) -> io::Result<()> {
        run_open(Command::new("/usr/bin/open").arg("-R").args(paths))
    }

    fn file_ops(&self) -> Option<&dyn xfm_platform::FileOps> {
        Some(self)
    }

    fn config_directory(&self) -> Option<PathBuf> {
        autoreleasepool(|_| {
            NSFileManager::defaultManager()
                .URLsForDirectory_inDomains(
                    Directory::ApplicationSupportDirectory,
                    Domain::UserDomainMask,
                )
                .firstObject()
                .map(|url| url_path(&url).join("XFM"))
        })
    }

    fn ui_language(&self) -> String {
        autoreleasepool(|_| {
            objc2_foundation::NSLocale::preferredLanguages()
                .firstObject()
                .map(|s| s.to_string())
                .unwrap_or_default()
        })
    }
    fn usb_token(&self, root: &Path) -> Option<String> {
        volumes::token(root)
    }
    fn eject_usb(&self, root: &Path, token: &str) -> io::Result<()> {
        if self.usb_token(root).as_deref() != Some(token) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        run_open(Command::new("/usr/sbin/diskutil").arg("eject").arg(root))
    }
    fn create_shortcuts(&self, paths: &[PathBuf], parent: &Path) -> io::Result<()> {
        let parent = std::fs::canonicalize(parent)?;
        for source in paths {
            autoreleasepool(|_| volumes::alias(source, &parent))?;
        }
        Ok(())
    }
    fn open_with_program(
        &self,
        program: &Path,
        stamp: xfm_platform::FileStamp,
        paths: &[PathBuf],
    ) -> io::Result<()> {
        use xfm_platform::FileOps;
        if !program.is_absolute()
            || !self.is_application(program)
            || stamp.kind != xfm_platform::ObjectKind::Directory
            || self.inspect(program)?.stamp != stamp
            || paths.is_empty()
            || paths.iter().any(|p| !p.is_absolute() || p == program)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        run_open(
            Command::new("/usr/bin/open")
                .arg("-a")
                .arg(program)
                .args(paths),
        )
    }
    fn detach_tab(&self, path: &Path, state: Vec<u8>) -> io::Result<()> {
        windows::detach(path, &state)
    }
    fn mac_tab_ready(&self) {
        windows::ready()
    }
    fn mac_transfer_notice(&self, _warning: bool) {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).requestUserAttention(
                objc2_app_kit::NSRequestUserAttentionType::InformationalRequest,
            );
        }
    }
    fn cloud_status(&self, path: &Path) -> Option<xfm_platform::CloudStatus> {
        use std::os::macos::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path).ok()?;
        if meta.is_symlink() {
            return None;
        }
        if meta.st_flags() & 0x4000_0000 != 0 {
            return Some(xfm_platform::CloudStatus::OnlineOnly);
        }
        autoreleasepool(|_| {
            use objc2_foundation::*;
            let url = file_url(path, meta.is_dir()).ok()?;
            let mut value = None;
            // 系统提供的只读元数据键. 不打开文件数据, 不触发下载
            unsafe {
                url.getResourceValue_forKey_error(
                    &mut value,
                    NSURLUbiquitousItemDownloadingStatusKey,
                )
            }
            .ok()?;
            let status = value?.downcast::<NSString>().ok()?;
            // 这三个状态常量由 Foundation 持有
            unsafe {
                if &*status == NSURLUbiquitousItemDownloadingStatusCurrent {
                    Some(xfm_platform::CloudStatus::Synced)
                } else if &*status == NSURLUbiquitousItemDownloadingStatusNotDownloaded {
                    Some(xfm_platform::CloudStatus::OnlineOnly)
                } else if &*status == NSURLUbiquitousItemDownloadingStatusDownloaded {
                    Some(xfm_platform::CloudStatus::Partial)
                } else {
                    None
                }
            }
        })
    }
    fn shortcut_target(&self, path: &Path) -> Option<String> {
        volumes::shortcut(path)
    }
    fn bin_items(&self) -> io::Result<Vec<xfm_platform::BinItem>> {
        trash::items()
    }
    fn restore_bin(
        &self,
        items: &[xfm_platform::BinItem],
        stop: &std::sync::atomic::AtomicBool,
    ) -> (usize, io::Result<()>) {
        trash::restore(items, stop)
    }
    fn system_bin(&self) -> io::Result<()> {
        run_open(Command::new("/usr/bin/open").arg("trash://"))
    }
    fn server_shares(&self, host: &str) -> io::Result<Vec<PathBuf>> {
        if !host.is_empty() {
            if !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
                || host == ".."
                || host.len() > 253
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            run_open(Command::new("/usr/bin/open").arg(format!("smb://{host}")))?;
        }
        Ok(self
            .places()
            .into_iter()
            .filter(|v| v.drive_kind == Some(xfm_platform::DriveKind::Network))
            .map(|v| v.path)
            .collect())
    }

    fn mount_points(&self) -> Option<Vec<PathBuf>> {
        let mut paths: Vec<_> = search::boundaries().ok()?.into_iter().collect();
        paths.sort_unstable();
        Some(paths)
    }

    fn places(&self) -> Vec<Place> {
        // Foundation 对象只在调用线程的 autorelease pool 内使用,返回 Rust 拥有的路径.
        autoreleasepool(|_| {
            let manager = NSFileManager::defaultManager();
            let mounts = search::mounts().unwrap_or_default();
            let mut places = vec![Place {
                drive_kind: None,
                kind: PlaceKind::Home,
                volume_name: None,
                path: url_path(&manager.homeDirectoryForCurrentUser()),
            }];
            for (kind, folder, domain) in [
                (
                    PlaceKind::Desktop,
                    Directory::DesktopDirectory,
                    Domain::UserDomainMask,
                ),
                (
                    PlaceKind::Documents,
                    Directory::DocumentDirectory,
                    Domain::UserDomainMask,
                ),
                (
                    PlaceKind::Downloads,
                    Directory::DownloadsDirectory,
                    Domain::UserDomainMask,
                ),
                (
                    PlaceKind::Pictures,
                    Directory::PicturesDirectory,
                    Domain::UserDomainMask,
                ),
                (
                    PlaceKind::Music,
                    Directory::MusicDirectory,
                    Domain::UserDomainMask,
                ),
                (
                    PlaceKind::Videos,
                    Directory::MoviesDirectory,
                    Domain::UserDomainMask,
                ),
                (
                    PlaceKind::Applications,
                    Directory::ApplicationDirectory,
                    Domain::LocalDomainMask,
                ),
            ] {
                if let Some(url) = manager
                    .URLsForDirectory_inDomains(folder, domain)
                    .firstObject()
                {
                    let path = url_path(&url);
                    if matches!(kind, PlaceKind::Music | PlaceKind::Videos) && !path.is_dir() {
                        continue;
                    }
                    places.push(Place {
                        drive_kind: None,
                        volume_name: None,
                        kind,
                        path,
                    });
                }
            }
            if let Some(volumes) = manager.mountedVolumeURLsIncludingResourceValuesForKeys_options(
                None,
                NSVolumeEnumerationOptions::SkipHiddenVolumes,
            ) {
                places.extend(volumes.to_vec().into_iter().map(|url| Place {
                    drive_kind: volumes::kind(&url, &mounts),
                    kind: PlaceKind::Volume,
                    volume_name: volume_name(&url),
                    path: url_path(&url),
                }));
            }
            if !places.iter().any(|place| place.path == Path::new("/")) {
                places.push(Place {
                    drive_kind: Some(xfm_platform::DriveKind::Fixed),
                    kind: PlaceKind::Volume,
                    volume_name: file_url(Path::new("/"), true)
                        .ok()
                        .and_then(|url| volume_name(&url)),
                    path: "/".into(),
                });
            }
            places
        })
    }

    fn open(&self, path: &Path) -> io::Result<()> {
        // Launch Services 通过 open 处理文件和 .app.原生路径作为独立参数传递.
        run_open(Command::new("/usr/bin/open").arg(path))
    }

    fn is_hidden(&self, path: &Path, meta: Option<&Metadata>) -> bool {
        if path
            .file_name()
            .is_some_and(|name| name.as_bytes().starts_with(b"."))
        {
            return true;
        }
        use std::os::macos::fs::MetadataExt;
        // 搜索已经取得该条目的原生元数据,不再为隐藏位重复执行 lstat.
        meta.is_some_and(|info| info.st_flags() & libc::UF_HIDDEN != 0)
    }

    fn is_application(&self, path: &Path) -> bool {
        path.extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
    }
}

fn volume_name(url: &NSURL) -> Option<String> {
    let mut value = None;
    // 挂载点 URL 和输出槽在调用期间有效, 只在当前自动释放池中读取系统卷名
    unsafe { url.getResourceValue_forKey_error(&mut value, objc2_foundation::NSURLVolumeNameKey) }
        .ok()?;
    let name = value?
        .downcast::<objc2_foundation::NSString>()
        .ok()?
        .to_string();
    (!name.trim().is_empty() && name != "/").then_some(name)
}

fn url_path(url: &NSURL) -> PathBuf {
    // 这些 NSURL 由 FileManager 返回,均为文件 URL.指针在 URL 存活期间有效,立即复制.
    let bytes = unsafe { CStr::from_ptr(url.fileSystemRepresentation().as_ptr()) }.to_bytes();
    PathBuf::from(OsStr::from_bytes(bytes))
}

fn file_url(path: &Path, directory: bool) -> io::Result<Retained<NSURL>> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // NSURL 在调用内读取仍有效的 NUL 结尾原生路径.
    Ok(unsafe {
        NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(
            std::ptr::NonNull::new_unchecked(path.as_ptr().cast_mut()),
            directory,
            None,
        )
    })
}

fn run_open(command: &mut Command) -> io::Result<()> {
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(xfm_core::i18n::render(
            "Launch Services 无法打开 ({status})",
            &[format!("{}", status)],
        )))
    }
}
