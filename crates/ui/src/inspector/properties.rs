use super::*;
mod edit;
mod layout;

type Fields = Vec<(&'static str, String)>;
struct Volume {
    fs: String,
    name: String,
    space: Option<xfm_platform::VolumeSpace>,
}
fn volume(api: &dyn Platform, path: &Path) -> Volume {
    #[cfg(windows)]
    {
        let drive = api.drive_info(path);
        Volume {
            fs: drive.file_system,
            name: drive.label,
            space: drive.space,
        }
    }
    #[cfg(not(windows))]
    {
        let (fs, name) = api.mac_volume_info(path);
        Volume {
            fs,
            name,
            space: api.volume_space(path),
        }
    }
}
fn kind(path: &Path, info: &inspect::Info) -> String {
    if info.link {
        return tr("链接或离线项目").into();
    }
    #[cfg(target_os = "macos")]
    if info.folder
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
    {
        return tr("应用程序").into();
    }
    if info.folder {
        return tr("文件夹").into();
    }
    match path
        .extension()
        .and_then(|v| v.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("lnk") => tr("快捷方式").into(),
        Some("exe") => tr("应用程序").into(),
        Some(ext) if !ext.is_empty() => format!("{} {}", ext.to_uppercase(), tr("文件")),
        _ => tr("文件").into(),
    }
}
fn attributes(info: &inspect::Info) -> String {
    let mut list = Vec::new();
    if info.readonly {
        list.push(tr("只读"))
    }
    if info.hidden {
        list.push(tr("隐藏"))
    }
    if let Some(a) = info.attributes {
        #[cfg(target_os = "macos")]
        if a & inspect::attributes::LOCKED != 0 {
            list.push(tr("已锁定"))
        }
        #[cfg(windows)]
        for (mask, key) in [
            (4, "系统"),
            (32, "存档"),
            (512, "稀疏文件"),
            (1024, "重解析点"),
            (2048, "已压缩"),
            (4096, "脱机"),
            (16384, "已加密"),
        ] {
            if a & mask != 0 {
                list.push(tr(key))
            }
        }
    }
    if list.is_empty() {
        tr("常规").to_owned()
    } else {
        list.join(" / ")
    }
}
fn image_fields(api: &dyn Platform, path: &Path, token: std::sync::Weak<()>) -> Option<Fields> {
    use image::ImageDecoder;
    let ops = api.file_ops()?;
    let mut file = ops.open_source(path).ok()?;
    let mut fields = Vec::new();
    let reader = image::ImageReader::new(std::io::BufReader::new(&mut file))
        .with_guessed_format()
        .ok()?;
    if let Ok(decoder) = reader.into_decoder() {
        let (w, h) = decoder.dimensions();
        fields.push(("分辨率", format!("{w} × {h}")));
        fields.push((
            "位深度",
            format!("{} bit", decoder.original_color_type().bits_per_pixel()),
        ));
    }
    if let Some(exif) = xfm_preview::album::read_photo_info(&mut file, || token.strong_count() == 0)
    {
        for (key, value) in [
            ("拍摄时间", exif.taken),
            ("相机", exif.camera),
            ("镜头", exif.lens),
            ("曝光时间", exif.exposure),
            ("光圈", exif.aperture),
            ("ISO", exif.iso),
            ("焦距", exif.focal_length),
        ] {
            if let Some(s) = value {
                fields.push((key, s))
            }
        }
    }
    Some(fields)
}
fn additional(api: &dyn Platform, path: &Path, token: std::sync::Weak<()>) -> Fields {
    if api.preview_access(path) != xfm_platform::PreviewAccess::Local {
        return vec![];
    }
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "avif" => {
            image_fields(api, path, token).unwrap_or_default()
        }
        "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" | "wma" | "mp4" | "avi" | "mkv"
        | "mov" | "webm" | "m4v" | "wmv" | "ts" | "mpg" | "mpeg" | "flv" => {
            let mut fields = Vec::new();
            if let Some(data) = xfm_preview::media_info::read(path, token, None) {
                let grouped = data
                    .groups
                    .iter()
                    .filter(|g| g.name.starts_with("Audio #") || g.name.starts_with("Video #"))
                    .count()
                    > 1;
                for (i, group) in data.groups.into_iter().enumerate() {
                    let mut heading = if grouped {
                        group
                            .name
                            .strip_prefix("Audio ")
                            .map(|n| format!("{} {n}", tr("音频")))
                            .or_else(|| {
                                group
                                    .name
                                    .strip_prefix("Video ")
                                    .map(|n| format!("{} {n}", tr("视频")))
                            })
                    } else {
                        None
                    };
                    for (key, val) in group.fields {
                        let name = match key.as_str() {
                            "Format" if i == 0 => "封装格式",
                            "Format" => "编码格式",
                            "Duration" if i == 0 => "时长",
                            "Overall bit rate" => "总码率",
                            "Bit rate" => "码率",
                            "Resolution" => "分辨率",
                            "Sampling rate" => "采样率",
                            "Channels" => "声道",
                            "Frame rate" => "帧率",
                            _ => continue,
                        };
                        if let Some(group) = heading.take() {
                            fields.push(("", group));
                        }
                        fields.push((name, val));
                    }
                }
            }
            fields
        }
        _ => api.property_fields(path),
    }
}
fn common_parent(paths: &[PathBuf]) -> Option<PathBuf> {
    let mut parent = paths.first()?.parent()?;
    for path in &paths[1..] {
        let next = path.parent()?;
        while !next.starts_with(parent) {
            parent = parent.parent()?
        }
    }
    Some(parent.into())
}

pub(super) fn reveal_in_tab(
    ws: &mut Workspace,
    target: PathBuf,
    hidden: bool,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(parent) = target.parent() else {
        return;
    };
    let id = ws.active;
    let source = ws.pane(id).tab();
    if hidden && !source.sort.show_hidden {
        // 仅让新标签显示隐藏文件, 不改来源标签的筛选偏好.
        let current = source.path().to_owned();
        let intent = if current == parent {
            xfm_core::Intent::Refresh
        } else {
            xfm_core::Intent::Open(parent.to_owned())
        };
        ws.new_tab_at(id, current, w, cx);
        ws.panes[id.index()].tab_mut().sort.show_hidden = true;
        ws.request_directory(id, intent, w, cx);
    } else {
        ws.new_tab_at(id, parent.to_owned(), w, cx);
    }
    // 同路径新标签可能直接复用目录列表, 此时没有后续读取事件来消费 reveal.
    let tab = ws.panes[id.index()].tab_mut();
    if tab.navigation.pending().is_some_and(|r| r.path == parent) {
        tab.reveal = Some(target);
    } else if tab.path() != parent || !tab.select_revealed(target) {
        tab.show_error(id, tr("未找到目标文件或文件已被筛选").into(), cx);
    }
    cx.notify();
}
fn size_text(n: u64) -> String {
    if n < 1024 {
        format!("{n} {}", tr("字节"))
    } else {
        format!("{}  ({n} {})", format_size(n), tr("字节"))
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Section {
    General,
    Details,
    Hashes,
}
pub(super) struct Properties {
    editor: edit::Editor,
    main: AnyWindowHandle,
    api: Arc<dyn Platform>,
    owner: WeakEntity<Workspace>,
    paths: Arc<Vec<PathBuf>>,
    parent: Option<PathBuf>,
    info: Option<inspect::Info>,
    drive: Option<Volume>,
    native: Option<Arc<RenderImage>>,
    extras: Fields,
    token: Arc<()>,
    stop: Arc<AtomicBool>,
    totals: Option<inspect::Totals>,
    error: String,
    busy: bool,
    reading: bool,
    section: Section,
    checks: Option<Entity<checks::Checks>>,
    expanded: Option<usize>,
    copied: Option<usize>,
    scroll: ScrollHandle,
}
impl Drop for Properties {
    fn drop(&mut self) {
        self.editor.cancel();
        self.stop.store(true, Ordering::Release)
    }
}
pub(super) fn create(
    api: Arc<dyn Platform>,
    paths: Vec<PathBuf>,
    hash: bool,
    owner: WeakEntity<Workspace>,
    main: AnyWindowHandle,
    w: &mut Window,
    cx: &mut App,
) -> Entity<Properties> {
    let paths = Arc::new(paths);
    let parent = common_parent(&paths);
    cx.new(|cx| {
        let mut v = Properties {
            editor: edit::Editor::default(),
            main,
            api,
            paths,
            parent,
            owner,
            info: None,
            drive: None,
            native: None,
            extras: vec![],
            token: Arc::new(()),
            stop: Arc::default(),
            totals: None,
            error: String::new(),
            busy: false,
            reading: false,
            section: Section::General,
            checks: None,
            expanded: None,
            copied: None,
            scroll: ScrollHandle::default(),
        };
        v.load(cx);
        if !crate::tab::volume_root(&v.paths[0]) {
            v.read_attributes(cx);
        }
        if hash {
            v.select(Section::Hashes, w, cx)
        }
        v
    })
}
impl Properties {
    fn select(&mut self, section: Section, w: &mut Window, cx: &mut Context<Self>) {
        if self.editor.locked() {
            return;
        }
        self.section = section;
        self.copied = None;
        self.expanded = None;
        self.scroll.set_offset(Point::default());
        if section == Section::Hashes && self.checks.is_none() {
            self.checks = Some(checks::create(
                self.api.clone(),
                self.paths.clone(),
                self.owner.clone(),
                w,
                cx,
            ));
        }
        cx.notify()
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        if self.paths.len() > 1 {
            self.aggregate(cx);
            return;
        }
        let api = self.api.clone();
        let path = self.paths[0].clone();
        let disk = crate::tab::volume_root(&path);
        self.busy = true;
        let job = cx.background_spawn(async move {
            let basic = inspect::info(api.as_ref(), &path)?;
            let vol = disk.then(|| volume(api.as_ref(), &path));
            Ok::<_, io::Error>((basic, vol))
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |v, cx| {
                v.busy = false;
                match result {
                    Err(e) => v.error = e.to_string(),
                    Ok((info, drive)) => {
                        if info.folder && !disk {
                            v.aggregate(cx)
                        }
                        if !info.link {
                            v.enrich(&info, cx);
                        }
                        v.drive = drive;
                        v.info = Some(info);
                    }
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn enrich(&mut self, info: &inspect::Info, cx: &mut Context<Self>) {
        let api = self.api.clone();
        let path = self.paths[0].clone();
        let key = xfm_platform::FileIconKind::Preview {
            path: path.clone(),
            pixels: 48,
            modified: info.modified,
            bytes: info.bytes,
            image: xfm_platform::PreviewImage::SystemIcon,
        };
        let job = cx.background_spawn(async move {
            let icon = crate::icons::file::native(api.as_ref(), &key)?;
            let pixels = image::RgbaImage::from_raw(icon.size, icon.size, icon.bgra)?;
            Some(crate::preview::render(pixels))
        });
        cx.spawn(async move |weak, cx| {
            if let Some(native) = job.await {
                let _ = weak.update(cx, |v, cx| {
                    v.native = Some(native);
                    cx.notify()
                });
            }
        })
        .detach();
        if info.folder {
            return;
        }
        let api = self.api.clone();
        self.reading = true;
        let token = Arc::downgrade(&self.token);
        let job = cx.background_spawn(async move { additional(api.as_ref(), &path, token) });
        cx.spawn(async move |weak, cx| {
            let fields = job.await;
            let _ = weak.update(cx, |v, cx| {
                v.reading = false;
                v.extras = fields;
                cx.notify()
            });
        })
        .detach();
    }
    fn aggregate(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        let (tx, rx) = async_channel::bounded(2);
        let api = self.api.clone();
        let paths = self.paths.clone();
        let stop = self.stop.clone();
        cx.background_spawn(async move {
            let result = inspect::aggregate(api.as_ref(), &paths, &stop, |data| {
                let _ = tx.try_send((Ok(data), false));
            });
            let _ = tx.send_blocking((result, true));
        })
        .detach();
        cx.spawn(async move |weak, cx| {
            while let Ok((result, done)) = rx.recv().await {
                if weak
                    .update(cx, |v, cx| {
                        v.busy = !done;
                        match result {
                            Ok(data) => v.totals = Some(data),
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                                v.error = tr("已取消, 仅显示已统计部分").into()
                            }
                            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                                v.error = tr("仅支持本地目录统计").into()
                            }
                            Err(e) => v.error = e.to_string(),
                        }
                        cx.notify()
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }
    fn fields(&self, section: Section) -> Fields {
        let mut fields = Vec::new();
        let path = &self.paths[0];
        let multi = self.paths.len() > 1;
        if section == Section::Details {
            fields.extend(self.extras.iter().cloned());
            fields.push(("完整路径", path.display().to_string()));
            if let Some(info) = &self.info {
                fields.push(("文件属性", attributes(info)));
                if let Some(attrs) = info.attributes {
                    fields.push(("属性标记", format!("0x{attrs:08X}")))
                }
            }
            return fields;
        }
        if let Some(drive) = &self.drive {
            if !drive.name.is_empty() {
                fields.push(("卷标", drive.name.clone()))
            }
            fields.push(("文件系统", drive.fs.clone()));
            if let Some(s) = &drive.space {
                fields.push(("总容量", size_text(s.total)));
                fields.push(("已用空间", size_text(s.total.saturating_sub(s.available))));
                fields.push(("可用空间", size_text(s.available)));
            } else {
                fields.push(("总容量", tr("不可用").into()))
            }
            return fields;
        }
        if let Some(parent) = &self.parent {
            fields.push((
                if multi {
                    "共同位置"
                } else {
                    "所在位置"
                },
                parent.display().to_string(),
            ));
        } else if multi {
            fields.push(("共同位置", tr("多个位置").into()))
        }
        if let Some(t) = self.totals {
            fields.push(("逻辑大小", size_text(t.bytes)));
            fields.push(("包含", details_count(t)));
            let missing = skipped(t);
            if !missing.is_empty() {
                fields.push(("统计限制", missing))
            }
        }
        if let Some(info) = &self.info {
            if let Some(n) = info.bytes {
                fields.push(("大小", size_text(n)));
                if let Some(n) = self.editor.allocated() {
                    fields.push(("占用空间", size_text(n)));
                }
            }
            if self.extras.iter().any(|(key, _)| *key == "目标")
                || path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            {
                fields.extend(self.extras.iter().cloned());
            }
            fields.extend([
                ("创建时间", date(info.created)),
                ("修改时间", date(info.modified)),
                ("访问时间", date(info.accessed)),
            ]);

            if self.editor.unavailable() {
                fields.push(("文件属性", attributes(info)));
            }
        }
        fields
    }
    fn row(
        &self,
        index: usize,
        key: &'static str,
        text: String,
        p: Palette,
        long: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let expanded = self.expanded == Some(index);
        let data = text.clone();
        let copied = self.copied == Some(index);
        div()
            .id(("prop-row", index))
            .group("prop-row")
            .flex()
            .items_center()
            .min_h(px(layout::ROW))
            .gap_2()
            .px(px(5.))
            .rounded_sm()
            .hover(move |d| d.bg(p.hover))
            .child(
                div()
                    .w(px(80.))
                    .flex_none()
                    .text_color(p.muted)
                    .child(tr(key)),
            )
            .child(
                div()
                    .id(("prop-field", index))
                    .flex_1()
                    .min_w_0()
                    .when(long, |d| d.cursor_pointer())
                    .when(!expanded, |d| d.truncate())
                    .child(if text.is_empty() { "-".into() } else { text })
                    .when(long && !expanded, |d| {
                        d.tooltip(|w, cx| Tooltip::new(tr("单击展开完整内容")).build(w, cx))
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if long || expanded {
                            v.expanded = (!expanded).then_some(index);
                            cx.notify()
                        }
                    })),
            )
            .child(
                div()
                    .id(("copy-field", index))
                    .size(px(22.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(if copied { p.accent } else { p.muted })
                    .when(!copied, |b| {
                        b.opacity(0.5).group_hover("prop-row", |b| b.opacity(1.))
                    })
                    .child(icon(if copied { "check" } else { "copy" }).size(px(14.)))
                    .tooltip(move |w, cx| {
                        Tooltip::new(tr(if copied { "已复制" } else { "复制" })).build(w, cx)
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        copy(data.clone(), cx);
                        v.copied = Some(index);
                        cx.notify()
                    })),
            )
    }
}
impl Render for Properties {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let path = &self.paths[0];
        let multi = self.paths.len() > 1;
        let folder = self.info.as_ref().is_some_and(|s| s.folder);
        let heading = if multi {
            format!("{} {}", self.paths.len(), tr("个选中项目"))
        } else {
            basename(path)
        };
        let subtitle = if multi {
            let mut names = self
                .paths
                .iter()
                .take(4)
                .map(|p| basename(p))
                .collect::<Vec<_>>()
                .join(", ");
            if self.paths.len() > 4 {
                names.push_str("...")
            }
            names
        } else if self.drive.is_some() {
            tr("磁盘").into()
        } else {
            self.info
                .as_ref()
                .map_or_else(|| path.display().to_string(), |v| kind(path, v))
        };
        let image = if let Some(img_data) = &self.native {
            img(img_data.clone()).size(px(40.)).into_any_element()
        } else {
            icon(if multi {
                "copy"
            } else if self.drive.is_some() {
                "disk"
            } else if folder {
                "folder"
            } else {
                "file"
            })
            .size(px(37.))
            .text_color(if folder { p.folder } else { p.muted })
            .into_any_element()
        };
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .px_1()
            .h(px(50.))
            .child(image)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(heading),
                    )
                    .child(div().truncate().text_color(p.muted).child(subtitle)),
            );
        let header = self.header_actions(header, cx).on_mouse_down(
            MouseButton::Left,
            cx.listener(|v, e: &MouseDownEvent, w, cx| {
                if e.click_count == 2 {
                    v.fit_contents(w, cx);
                }
            }),
        );
        let mut tabs = div().flex().gap_4().border_b_1().border_color(p.border);
        let available = [
            (Section::General, "常规", true),
            (Section::Details, "详细信息", !multi),
            (
                Section::Hashes,
                "校验值",
                self.checks.is_some() || self.info.as_ref().is_some_and(|i| i.bytes.is_some()),
            ),
        ];
        for (index, (tab, title, show)) in available.into_iter().enumerate() {
            if !show {
                continue;
            }
            let selected = self.section == tab;
            tabs = tabs.child(
                div()
                    .id(("property-tab", index))
                    .flex()
                    .items_center()
                    .px_1()
                    .h(px(32.))
                    .cursor_pointer()
                    .border_b_2()
                    .border_color(if selected {
                        p.accent
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(if selected { p.accent } else { p.muted })
                    .hover(move |d| d.text_color(p.text))
                    .child(tr(title))
                    .on_click(cx.listener(move |v, _, w, cx| v.select(tab, w, cx))),
            );
        }
        let frame = w.viewport_size();
        let height = frame.height - self.chrome();
        let mut body = div()
            .id("property-fields")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .h(height)
            .pt_1()
            .flex_none();
        if self.section == Section::Hashes {
            body = body.children(self.checks.clone());
        } else {
            // 留出边框, 两侧留白, 行内边距, 字段名, 两个间距和复制按钮.
            let available = frame.width - px(2. + 36. + 10. + 80. + 16. + 22.);
            let mut style = w.text_style();
            style.font_family = theme::FONT.into();
            for (i, (label, value)) in self.fields(self.section).into_iter().enumerate() {
                body = if label.is_empty() {
                    body.child(
                        div()
                            .h(px(layout::GROUP))
                            .px(px(5.))
                            .flex()
                            .items_center()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent)
                            .child(value),
                    )
                } else {
                    let long = value.contains(['\n', '\r'])
                        || w.text_system()
                            .shape_line(
                                value.clone().into(),
                                px(13.),
                                &[style.to_run(value.len())],
                                None,
                            )
                            .width
                            > available;
                    body.child(self.row(i, label, value, p, long, cx))
                };
            }
            if self.section == Section::General && self.editor.visible() {
                body = body.child(self.edit_rows(p, cx));
            }
            if self.section == Section::General
                && let Some(space) = self.drive.as_ref().and_then(|d| d.space.as_ref())
            {
                body = body.child(div().pt_3().px_1().child(meter(
                    space.total.saturating_sub(space.available) as f32 / space.total.max(1) as f32,
                    p,
                )));
            }
            if self.busy || self.reading && self.section == Section::Details {
                body = body.child(
                    div()
                        .p_1()
                        .text_color(p.muted)
                        .child(tr(if multi || folder {
                            "正在统计..."
                        } else {
                            "正在读取..."
                        })),
                );
            }
            if !self.error.is_empty() {
                body = body.child(div().p_1().text_color(p.error).child(self.error.clone()))
            }
        }
        if let Some(summary) = self.editor.confirmation(p) {
            body = div()
                .id("property-confirm")
                .track_scroll(&self.scroll)
                .overflow_y_scroll()
                .h(height)
                .flex_none()
                .child(summary);
        }
        let mut footer = div()
            .h(px(37.))
            .flex()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(p.border)
            .pt_3();
        let allow_actions = self.editor.allow_actions();

        if folder && allow_actions {
            let path = path.clone();
            footer = footer.child(button("open-usage", "空间分析").on_click(cx.listener(
                move |v, _, w, cx| {
                    let _ = v.main.update(cx, |_, parent, cx| {
                        if parent.has_active_dialog(cx) {
                            return;
                        }
                        w.remove_window();
                        let w = parent;
                        w.activate_window();
                        let _ = v
                            .owner
                            .update(cx, |ws, cx| ws.open_usage(path.clone(), w, cx));
                    });
                },
            )));
        }
        #[cfg(target_os = "macos")]
        if !multi && allow_actions {
            footer = footer.child(button("mac-info", "简介与标签...").on_click(cx.listener(
                |v, _, _, cx| {
                    let api = v.api.clone();
                    let path = v.paths[0].clone();
                    let task = cx.background_spawn(async move { api.mac_info(&path) });
                    cx.spawn(async move |weak, cx| {
                        if task.await.is_err() {
                            let _ = weak.update(cx, |v, cx| {
                                v.error = tr("无法打开简介, 请检查 Finder 自动化权限").into();
                                cx.notify()
                            });
                        }
                    })
                    .detach()
                },
            )));
        }
        if (folder || multi) && self.busy && allow_actions {
            footer = footer.child(
                button("stop-stats", "停止统计")
                    .ghost()
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.stop.store(true, Ordering::Release);
                        cx.notify()
                    })),
            );
        }
        if allow_actions
            && let Some((_, target)) = self.extras.iter().find(|(key, _)| *key == "目标")
            && Path::new(target).parent().is_some_and(Path::is_absolute)
        {
            let target = PathBuf::from(target);
            footer = footer.child(button("reveal", "打开目标位置").on_click(cx.listener(
                move |v, _, w, cx| {
                    let _ = v.main.update(cx, |_, parent, cx| {
                        if parent.has_active_dialog(cx) {
                            return;
                        }
                        w.remove_window();
                        let w = parent;
                        w.activate_window();
                        let _ = v
                            .owner
                            .update(cx, |ws, cx| reveal_in_tab(ws, target.clone(), false, w, cx));
                    });
                },
            )));
        }
        let footer = self.edit_footer(footer, cx);

        div()
            .relative()
            .px(px(4.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_color(p.text)
            .text_size(px(13.))
            .child(header)
            .child(if multi {
                div().h(px(1.)).bg(p.border)
            } else {
                tabs
            })
            .child(
                div()
                    .relative()
                    .h(height)
                    .child(body)
                    .child(gpui_component::scroll::Scrollbar::vertical(&self.scroll)),
            )
            .child(footer)
    }
}
#[cfg(test)]
mod tests {
    use super::{PathBuf, common_parent};
    #[test]
    fn uses_whole_directory_names_for_multiple_selection() {
        let paths = [
            PathBuf::from("work/books/1.txt"),
            PathBuf::from("work/book/2.txt"),
        ];
        assert_eq!(common_parent(&paths), Some(PathBuf::from("work")));
    }
}
