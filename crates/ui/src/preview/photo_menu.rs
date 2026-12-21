//! 瀑布流菜单针对鼠标下的照片或当前选中的一组文件, 不修改外层目录的选区或拿它执行复制.
//! 单图和网格复用同一组命令, 菜单打开与异步读取完成时均核对当前预览.
use super::*;
use futures_lite::future;
use gpui::Focusable;
use gpui_component::menu::{ContextMenuExt, PopupMenuItem};
use std::{path::PathBuf, time::Duration};
use xfm_core::tr;
#[cfg(windows)]
use xfm_platform::FileDialog;
use xfm_platform::Platform;
use xfm_preview::album::actions::Source;

const CHANGED: &str = "图片来源已变化, 请重新加载";
const COPY_ERROR: &str = "无法写入系统剪贴板";
const IMAGE_ERROR: &str = "无法复制图片内容, 请尝试复制文件";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Open,
    #[cfg(windows)]
    OpenWith,
    Reveal,
    File,
    Image,
    Path,
    #[cfg(windows)]
    Properties,
}

impl Action {
    fn default_copy(original: bool) -> Self {
        if original { Self::File } else { Self::Image }
    }

    fn writes_clipboard(self) -> bool {
        matches!(self, Self::Image | Self::File | Self::Path)
    }
}

enum Ready {
    File(PathBuf),
    Pixels(clip::Bitmap, bool),
}

struct Frame {
    image: Arc<RenderImage>,
    source: (u32, u32),
}

impl Frame {
    fn prepare(&self, platform: &dyn Platform) -> Result<Ready, &'static str> {
        let size = self.image.size(0);
        let (w, h) = (size.width.0 as u32, size.height.0 as u32);
        let data = self.image.as_bytes(0).ok_or(IMAGE_ERROR)?;
        clip::prepare(platform, w, h, data)
            .map(|bitmap| Ready::Pixels(bitmap, (w, h) != self.source))
            .map_err(|_| IMAGE_ERROR)
    }
}

fn prepare(
    platform: &dyn Platform,
    action: Action,
    target: Option<Source>,
    frame: Option<Frame>,
    cancel: impl Fn() -> bool,
) -> Result<Ready, &'static str> {
    let Some(target) = target else {
        // 文件驿站中尚未保存的剪贴板图片没有磁盘路径.
        return frame.ok_or(CHANGED)?.prepare(platform);
    };
    let pixels = action == Action::Image && frame.is_none();
    let decoded = target.prepare(platform, pixels, &cancel)?;
    if cancel() {
        return Err(CHANGED);
    }
    if let Some((image, source)) = decoded {
        let (w, h) = image.dimensions();
        return clip::prepare(platform, w, h, image.as_raw())
            .map(|bitmap| Ready::Pixels(bitmap, (w, h) != source))
            .map_err(|_| IMAGE_ERROR);
    }
    if let Some(frame) = frame {
        return frame.prepare(platform);
    }
    Ok(Ready::File(target.entry.path))
}

impl Preview {
    pub(super) fn photo_source(&self, index: Option<usize>) -> Option<Source> {
        if self.device_file() {
            return None;
        }
        if let Some(wall) = &self.wall {
            let i = index.or(wall.single)?;
            return Some(Source {
                entry: wall.album.images.get(i)?.clone(),
                remote: wall.album.remote,
                child: Some((wall.album.clone(), i)),
                expected: None,
            });
        }
        if index.is_some() || !xfm_preview::is_image(&self.entry) {
            return None;
        }
        let expected = match self.origin {
            Origin::Station(StationSource::Clipboard(_)) => return None,
            Origin::Station(StationSource::Path(id)) => Some(id),
            Origin::List(..) => None,
        };
        Some(Source {
            entry: self.entry.clone(),
            remote: self.network.remote,
            child: None,
            expected,
        })
    }

    fn menu_allowed(&self, index: Option<usize>, cx: &gpui::App) -> bool {
        let active = match index {
            Some(i) => self
                .wall
                .as_ref()
                .is_some_and(|wall| wall.grid() && i < wall.album.images.len()),
            None => {
                self.image.is_some()
                    && self.source.is_some()
                    && xfm_preview::is_image(self.displayed_entry())
            }
        };
        active
            && !self.dock_confirm
            && self
                .owner
                .read_with(cx, |owner, _| {
                    !owner.privacy.active() && owner.file_drag.is_none()
                })
                .unwrap_or(false)
    }

    pub(super) fn photo_menu(index: Option<usize>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let viewer = cx.weak_entity();
        div()
            .absolute()
            .inset_0()
            .context_menu(move |mut menu, win, cx| {
                if win.has_active_dialog(cx) {
                    return menu;
                }
                let focus = menu.focus_handle(cx);
                let Ok(Some((serial, clipboard, previous))) = viewer.update(cx, |view, cx| {
                    if !view.picture_bounds(win).contains(&win.mouse_position())
                        || !view.menu_allowed(index, cx)
                    {
                        return None;
                    }
                    if let Some(wall) = &mut view.wall {
                        wall.menu_focus = Some(focus.clone());
                    }
                    Some((
                        view.serial,
                        matches!(view.origin, Origin::Station(StationSource::Clipboard(_))),
                        view.focus.clone(),
                    ))
                }) else {
                    return menu;
                };
                let ico = viewer
                    .read_with(cx, |v, _| {
                        let e = v.displayed_entry();
                        if index.is_none()
                            && e.extension
                                .as_ref()
                                .is_some_and(|x| x.eq_ignore_ascii_case("ico"))
                        {
                            v.source.map(|(w, h)| w.max(h))
                        } else {
                            None
                        }
                    })
                    .ok()
                    .flatten();
                menu = menu.action_context(previous);
                focus.focus(win);
                if let Some(edge) = ico {
                    menu = Self::png_items(menu, viewer.clone(), serial, edge);
                }
                let video = index.is_some_and(|i| {
                    viewer
                        .read_with(cx, |v, _| {
                            v.wall
                                .as_ref()
                                .and_then(|wall| wall.album.images.get(i))
                                .is_some_and(xfm_preview::album::video)
                        })
                        .unwrap_or(false)
                });
                let multi = index.is_some_and(|i| {
                    viewer
                        .read_with(cx, |v, _| {
                            v.wall.as_ref().is_some_and(|wall| {
                                wall.picks.set.contains(&i) && wall.picks.set.len() > 1
                            })
                        })
                        .unwrap_or(false)
                });
                for (label, action) in [
                    ("打开", Action::Open),
                    #[cfg(windows)]
                    ("打开方式", Action::OpenWith),
                    ("打开所在文件夹并选中", Action::Reveal),
                    ("复制图片文件", Action::File),
                    ("复制图像像素", Action::Image),
                    ("复制完整路径", Action::Path),
                    #[cfg(windows)]
                    ("属性", Action::Properties),
                ] {
                    if video && action != Action::File {
                        continue;
                    }
                    if (clipboard || viewer.read_with(cx, |v, _| v.device_file()).unwrap_or(true))
                        && action != Action::Image
                    {
                        continue;
                    }
                    if matches!(action, Action::File | Action::Path) {
                        menu = menu.separator();
                    }
                    let label = if multi && action == Action::File {
                        "复制选中项目"
                    } else if video {
                        "复制文件"
                    } else {
                        label
                    };
                    let viewer = viewer.clone();
                    menu = menu.item(PopupMenuItem::new(tr(label)).on_click(move |_, win, cx| {
                        let _ = viewer.update(cx, |this, cx| {
                            if this.serial != serial
                                || win.has_active_dialog(cx)
                                || !this.menu_allowed(index, cx)
                            {
                                this.flash(tr(CHANGED), cx);
                                return;
                            }
                            if (multi || video) && action == Action::File {
                                this.export_photos(index, false, win, cx);
                                return;
                            }
                            this.photo_action(index, action, win, cx);
                        });
                    }));
                }
                menu
            })
    }

    fn current_frame(&self, target: Option<&Source>) -> Option<Frame> {
        let image = self.image.clone()?;
        let source = self.source?;
        let size = image.size(0);
        // 动图复制当前帧, 图标复制选中的尺寸. 其余静态图较大时重新解码.
        if let Some(target) = target
            && (size.width.0 as u32, size.height.0 as u32) != source
            && !target.entry.extension.as_ref().is_some_and(|e| {
                ["gif", "webp", "ico"]
                    .iter()
                    .any(|s| e.eq_ignore_ascii_case(s))
            })
        {
            return None;
        }
        Some(Frame { image, source })
    }

    pub(super) fn copy_original(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.photo_action(None, Action::File, win, cx)
    }
    pub(super) fn copy_image(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let action = Action::default_copy(self.photo_source(None).is_some());
        self.photo_action(None, action, win, cx)
    }
    fn photo_action(
        &mut self,
        index: Option<usize>,
        action: Action,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(platform) = self
            .owner
            .read_with(cx, |owner, _| owner.browser.platform.clone())
        else {
            return;
        };
        let target = self.photo_source(index);
        let hidden = target.as_ref().is_some_and(|t| t.entry.hidden);
        let frame = if action == Action::Image && index.is_none() {
            self.current_frame(target.as_ref())
        } else {
            None
        };
        let sequence = action
            .writes_clipboard()
            .then(|| clip::sequence(&*platform))
            .flatten();
        let serial = self.serial;
        if action == Action::Image {
            self.flash(tr("正在复制"), cx);
        }
        let deadline = cx.background_executor().timer(Duration::from_secs(12));
        self.photo_task = Some(cx.spawn_in(win, async move |weak, cx| {
            let (tx, rx) = async_channel::bounded::<()>(1);
            let worker = platform.clone();
            let work = cx.background_spawn(async move {
                prepare(&*worker, action, target, frame, || tx.is_closed())
            });
            let ready = future::or(work, async {
                deadline.await;
                Err("预览超时, 请检查文件或网络连接后重试")
            })
            .await;
            drop(rx);
            let _ = weak.update_in(cx, |this, win, cx| {
                if this.serial != serial
                    || win.has_active_dialog(cx)
                    || !this.menu_allowed(index, cx)
                {
                    return;
                }
                let ready = match ready {
                    Ok(ready) => ready,
                    Err(reason) => return this.flash(tr(reason), cx),
                };
                if let Ready::File(path) = &ready
                    && action == Action::Reveal
                {
                    this.reveal_photo(path.clone(), hidden, win, cx);
                    return;
                }
                let Some(hwnd) = clip::owner(win) else {
                    return this.flash(tr("无法获取窗口"), cx);
                };
                if let Ready::File(path) = &ready
                    && !action.writes_clipboard()
                {
                    this.shell_photo(platform, hwnd, action, path.clone(), win, cx);
                    return;
                }
                if sequence.is_some() && sequence != clip::sequence(&*platform) {
                    return this.flash(tr("剪贴板已变化, 未覆盖"), cx);
                }
                let scaled = matches!(ready, Ready::Pixels(_, true));
                let result = match ready {
                    Ready::Pixels(image, _) => clip::publish(image, hwnd, cx),
                    Ready::File(path) if action == Action::Path => {
                        clip::path(&*platform, hwnd, &path, cx)
                    }
                    Ready::File(path) if action == Action::File => {
                        clip::files(&*platform, hwnd, &path).map(|_| ())
                    }
                    _ => return this.flash(tr(IMAGE_ERROR), cx),
                };
                this.flash(
                    tr(match result {
                        Err(_) => COPY_ERROR,
                        Ok(()) if scaled => "已复制缩放后的图片",
                        Ok(()) => "已复制",
                    }),
                    cx,
                );
            });
        }));
    }

    fn shell_photo(
        &mut self,
        platform: Arc<dyn Platform>,
        _hwnd: clip::Owner,
        action: Action,
        path: PathBuf,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let serial = self.serial;
        self.photo_task = Some(cx.spawn_in(win, async move |weak, cx| {
            let result = cx
                .background_spawn(async move {
                    #[cfg(not(windows))]
                    {
                        let _ = action;
                        platform.open(&path)
                    }
                    #[cfg(windows)]
                    match action {
                        Action::OpenWith => {
                            platform.file_dialog(_hwnd, &path, FileDialog::OpenWith)
                        }
                        Action::Properties => {
                            platform.file_dialog(_hwnd, &path, FileDialog::Properties)
                        }
                        _ => platform.open(&path),
                    }
                })
                .await;
            if result.is_err() {
                let _ = weak.update(cx, |this, cx| {
                    if serial == this.serial {
                        this.flash(tr("无法打开文件"), cx);
                    }
                });
            }
        }));
    }

    fn reveal_photo(
        &mut self,
        path: PathBuf,
        hidden: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = self.owner.clone();
        let origin = self.origin.clone();
        let reveal = move |window: &mut Window, app: &mut gpui::App| {
            owner
                .update(app, |main, cx| {
                    if main.privacy.active()
                        || window.has_active_dialog(cx)
                        || main.file_drag.is_some()
                        || !main.operations.can_drag()
                    {
                        return false;
                    }
                    let Some(parent) = path.parent() else {
                        return false;
                    };
                    let source = match origin {
                        Origin::List(id, tab)
                            if id != PaneId::Results
                                && (id == PaneId::Left || main.dual)
                                && main.pane(id).tab().id == tab =>
                        {
                            Some(id)
                        }
                        _ => None,
                    };
                    let id = source.unwrap_or(main.active);
                    let tab = main.pane(id).tab();
                    if hidden && !tab.sort.show_hidden {
                        // 必须在读目标目录之前启用隐藏项, 否则第一批结果没有待选行.
                        // 新标签继承来源排序, 原标签的隐藏项偏好保持不变.
                        main.new_tab_at(id, tab.path().to_owned(), window, cx);
                        main.panes[id.index()].tab_mut().sort.show_hidden = true;
                        main.navigate(id, parent.to_owned(), window, cx);
                    } else if source.is_none()
                        || tab.locked
                        || tab.search.active()
                        || tab.navigation.pending().is_some()
                        || main.keep_locked_preview()
                    {
                        main.new_tab_at(id, parent.to_owned(), window, cx);
                        if main.pane(id).tab().navigation.pending().is_none() {
                            main.request_directory(id, xfm_core::Intent::Refresh, window, cx);
                        }
                    } else {
                        main.navigate(id, parent.to_owned(), window, cx);
                    }
                    main.panes[id.index()].tab_mut().reveal = Some(path);
                    window.activate_window();
                    cx.notify();
                    true
                })
                .unwrap_or(false)
        };
        if self.pane.is_some() {
            if !reveal(win, cx) {
                self.flash(tr("预览来源已变化"), cx);
            }
        } else if self
            .parent
            .update(cx, |_, w, cx| reveal(w, cx))
            .unwrap_or(false)
        {
            win.remove_window();
        } else {
            self.flash(tr("预览来源已变化"), cx);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{fs, time::SystemTime};
    use xfm_platform_windows::Windows;

    #[test]
    fn jpg_copy_preserves_original_bytes_in_album_and_single_view() {
        assert!(Action::default_copy(false) == Action::Image);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("照片 001.jpg");
        image::RgbImage::new(320, 177).save(&path).unwrap();
        let bytes = fs::read(&path).unwrap();
        let folder = Entry {
            path: dir.path().into(),
            name: "Album".into(),
            extension: None,
            kind: xfm_core::Kind::Directory,
            size: None,
            modified: None,
            symlink: false,
            hidden: false,
            details: Default::default(),
        };
        let album = Arc::new(
            xfm_preview::album::scan(&Windows, &folder, None, false, false, || false).unwrap(),
        );
        for grid in [true, false] {
            let item = Source {
                entry: album.images[0].clone(),
                child: grid.then(|| (album.clone(), 0)),
                remote: false,
                expected: None,
            };
            let result = prepare(
                &Windows,
                Action::default_copy(true),
                Some(item),
                None,
                || false,
            )
            .unwrap();
            let Ready::File(original) = result else {
                panic!("expected original JPEG")
            };
            assert_eq!(original, path);
            let paste = dir.path().join(if grid { "grid" } else { "single" });
            fs::create_dir(&paste).unwrap();
            let dest = paste.join(original.file_name().unwrap());
            fs::copy(original, &dest).unwrap();
            assert_eq!(fs::read(dest).unwrap(), bytes);
        }
    }

    #[test]
    fn copy_reads_the_original_and_rejects_stale_or_cancelled_sources() {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap();
        let dir = std::env::temp_dir().join(format!(
            "xfm-photo-{}-{}",
            std::process::id(),
            stamp.as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("相片 1.png");
        image::RgbaImage::new(1800, 320).save(&file).unwrap();
        let folder = Entry {
            name: dir.file_name().unwrap().to_owned(),
            path: dir.clone(),
            extension: None,
            kind: xfm_core::Kind::Directory,
            size: None,
            modified: None,
            symlink: false,
            hidden: false,
            details: Default::default(),
        };
        let album = Arc::new(
            xfm_preview::album::scan(&Windows, &folder, None, false, false, || false).unwrap(),
        );
        let source = |grid: bool| Source {
            entry: album.images[0].clone(),
            child: grid.then(|| (album.clone(), 0)),
            remote: false,
            expected: None,
        };
        // 仅准备内存块, 不向系统剪贴板发布内容.
        for grid in [true, false] {
            let item = source(grid);
            let (pixels, size) = item.prepare(&Windows, true, || false).unwrap().unwrap();
            assert_eq!(size, (1800, 320));
            assert_eq!(size, pixels.dimensions());
            assert!(item.prepare(&Windows, true, || true).is_err());
            assert!(matches!(
                prepare(&Windows, Action::Image, Some(item), None, || false),
                Ok(Ready::Pixels(_, false))
            ));
            assert!(matches!(
                prepare(&Windows, Action::File, Some(source(grid)), None, || false),
                Ok(Ready::File(path)) if path == file
            ));
        }
        fs::write(&file, b"changed").unwrap();
        for grid in [true, false] {
            assert!(source(grid).prepare(&Windows, false, || false).is_err());
        }
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
