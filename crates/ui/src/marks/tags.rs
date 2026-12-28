use super::*;
use gpui::{Entity, Render, Subscription, WeakEntity};
use gpui_component::Disableable;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
};
use xfm_core::{TagDisplay, tr};

pub(crate) const DISPLAY_CHOICES: [(&str, TagDisplay); 5] = [
    ("色点", TagDisplay::Dots),
    ("标签图标", TagDisplay::Icons),
    ("名称后标签", TagDisplay::Badges),
    ("独立列", TagDisplay::Column),
    ("隐藏", TagDisplay::Hidden),
];

fn parse(raw: &str) -> Option<Vec<String>> {
    let mut result = Vec::new();
    for token in raw
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if token.chars().count() > 40 || token.contains('"') || token.chars().any(char::is_control)
        {
            return None;
        }
        if !result
            .iter()
            .any(|v: &String| v.to_lowercase() == token.to_lowercase())
        {
            result.push(token.to_owned());
            if result.len() > 16 {
                return None;
            }
        }
    }
    Some(result)
}

fn change(old: &[String], names: &[String], add: bool) -> Option<Arc<[String]>> {
    let mut tags = old.to_vec();
    for name in names {
        if let Some(i) = tags
            .iter()
            .position(|s| s.to_lowercase() == name.to_lowercase())
        {
            if !add {
                tags.remove(i);
            }
        } else if add {
            tags.push(name.clone());
        }
    }
    (!add || tags.len() <= 16).then(|| tags.into())
}

impl Marks {
    pub(crate) fn tags(&self) -> xfm_filesystem::search::Tags {
        self.items
            .iter()
            .filter(|(_, m)| !m.tags.is_empty())
            .map(|(path, m)| (path.clone(), m.tags.clone()))
            .collect()
    }
}

const COLORS: [u32; 8] = [
    0xef5059, 0xf18a25, 0xe8b524, 0x1baa7a, 0x14afbc, 0x3684ee, 0x9764f4, 0xe25eac,
];
pub(crate) fn hue(index: u8) -> gpui::Hsla {
    gpui::rgb(COLORS[index as usize % COLORS.len()]).into()
}
pub(crate) fn dot(index: u8) -> gpui::Div {
    div()
        .flex_none()
        .size(px(10.))
        .rounded_full()
        .bg(hue(index))
}
const ICON_SIZE: f32 = 14.;
pub(crate) const MARKER_GAP: f32 = 3.;
pub(crate) const DOT_SIZE: f32 = 8.;

pub(crate) fn marker(index: u8, style: TagDisplay, dot_size: f32) -> gpui::Div {
    if style == TagDisplay::Icons {
        // 复用底栏实心图案的透明蒙版, 标签颜色独立于工具栏配色
        div().flex_none().size(px(ICON_SIZE)).child(
            gpui::svg()
                .path("xfm/color/tag.svg")
                .size_full()
                .text_color(hue(index)),
        )
    } else {
        dot(index).size(px(dot_size))
    }
}

pub(crate) fn visible_markers(style: TagDisplay, count: usize) -> usize {
    match style {
        TagDisplay::Icons if count > 3 => 2,
        _ => count.min(4),
    }
}

pub(crate) fn marker_width(style: TagDisplay, count: usize) -> f32 {
    let visible = visible_markers(style, count);
    let size = if style == TagDisplay::Icons {
        ICON_SIZE
    } else {
        DOT_SIZE
    };
    let overflow = if count > visible {
        MARKER_GAP + 22.
    } else {
        0.
    };
    size * visible as f32 + MARKER_GAP * visible.saturating_sub(1) as f32 + overflow
}

pub(crate) fn has(tags: &[String], name: &str) -> bool {
    let lower = name.to_lowercase();
    tags.iter().any(|n| n.to_lowercase() == lower)
}

mod revision;
use revision::{Batch, Revision};

struct Editor {
    main: gpui::AnyWindowHandle,
    owner: WeakEntity<Workspace>,
    paths: Arc<Vec<PathBuf>>,
    field: Entity<InputState>,
    _watch: Subscription,
    error: Option<String>,
    color: u8,
    editing: Option<String>,
    scroll: gpui::ScrollHandle,
    deleting: bool,
    batch: Option<Batch>,
}
impl Workspace {
    pub(crate) fn refresh_tag_display(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        use crate::window::PaneId;
        use xfm_core::SortKey;
        let off = self.desktop.quick_tools.disable_tags;
        if off {
            self.marks.pending = None;
            self.marks.hover = None;
            self.marks.brush = None;
            self.marks.targets.borrow_mut().clear();
        }
        let column = self.desktop.quick_tools.display() == TagDisplay::Column;
        for id in [PaneId::Left, PaneId::Right, PaneId::Results] {
            let pane = &mut self.panes[id.index()];
            let resort = !column && pane.tab().sort.key == SortKey::Tags;
            let mut clear = false;
            for (i, tab) in pane.tabs.iter_mut().enumerate() {
                if !column && tab.sort.key == SortKey::Tags {
                    tab.sort.select_key(SortKey::Name, false);
                }
                if off
                    && tab.search.query.contains("tag:")
                    && !tab.search.regex
                    && !tab.search.exact
                {
                    if pane.current == i {
                        clear = true;
                    } else {
                        tab.reset_query(id);
                    }
                }
            }
            if clear {
                self.reset_search(id, w, cx);
            }
            if resort {
                self.sort_changed(id, w, cx);
            }
        }
        cx.notify();
    }
    pub(crate) fn catalog_tags(&self) -> Vec<(String, u8, usize)> {
        let mut seen = HashSet::new();
        let mut tags = Vec::new();
        for (name, color) in &self.desktop.quick_tools.tags {
            let key = name.to_lowercase();
            if seen.insert(key.clone()) {
                tags.push((
                    name.clone(),
                    *color,
                    self.marks.counts.get(&key).map_or(0, |s| s.1),
                ));
            }
        }
        for (key, (name, count)) in &self.marks.counts {
            if !seen.contains(key) {
                tags.push((name.clone(), 5, *count));
            }
        }
        tags
    }
    pub(crate) fn tag_color(&self, name: &str) -> u8 {
        self.desktop
            .quick_tools
            .tags
            .iter()
            .find(|(n, _)| n == name || n.to_lowercase() == name.to_lowercase())
            .map_or(5, |s| s.1)
    }
    pub(crate) fn edit_selected_tags(&self, w: &mut Window, cx: &mut Context<Self>) {
        let tab = self.pane(self.file_target()).tab();
        let paths = if tab.virtual_location() || tab.navigation.pending().is_some() {
            Vec::new()
        } else {
            tab.visible_selection()
                .paths()
                .map(Path::to_owned)
                .collect()
        };
        self.edit_tags(Arc::new(paths), w, cx)
    }
    pub(crate) fn edit_tags(
        &self,
        paths: Arc<Vec<PathBuf>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tag_editor(paths, None, w, cx);
    }
    pub(super) fn tag_editor(
        &self,
        paths: Arc<Vec<PathBuf>>,
        edit: Option<(String, u8)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.desktop.quick_tools.disable_tags || self.privacy.active() || w.has_active_dialog(cx)
        {
            return;
        }
        let owner = cx.weak_entity();
        let main = w.window_handle();
        let title = if paths.is_empty() {
            "管理文件标签"
        } else {
            "文件标签"
        };
        crate::tool_window::open(
            "file-tags",
            title,
            [590., 383.],
            [510., 325.],
            w,
            cx,
            move |w, cx| {
                let field = cx.new(|cx| InputState::new(w, cx).placeholder(tr("搜索或新建标签")));
                let panel = cx.new(|cx| {
                    let watch = cx.subscribe_in(
                        &field,
                        w,
                        |this: &mut Editor, _, ev: &InputEvent, w, cx| match ev {
                            InputEvent::Change => {
                                this.error = None;
                                this.deleting = false;
                                if this.batch.is_some() {
                                    this.scroll.set_offset(Default::default());
                                }
                                cx.notify();
                            }
                            InputEvent::PressEnter { secondary: false } => this.save(w, cx),
                            _ => {}
                        },
                    );
                    Editor {
                        main,
                        owner,
                        paths,
                        field: field.clone(),
                        _watch: watch,
                        error: None,
                        color: 5,
                        editing: None,
                        scroll: Default::default(),
                        deleting: false,
                        batch: None,
                    }
                });
                if let Some((name, color)) = edit {
                    panel.update(cx, |editor, cx| editor.begin_edit(&name, color, w, cx));
                }
                field.update(cx, |s, cx| s.focus(w, cx));
                panel
            },
        );
    }
    fn changed_tags(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.remember(w);
        if self
            .panes
            .iter()
            .flat_map(|p| &p.tabs)
            .any(|t| t.sort.key == xfm_core::SortKey::Tags)
        {
            self.reorder_marks(cx);
        }
        for id in [
            crate::window::PaneId::Left,
            crate::window::PaneId::Right,
            crate::window::PaneId::Results,
        ] {
            if self.pane(id).tab().search.query.contains("tag:") {
                self.start_search(id, w, cx);
            }
        }
        cx.notify();
    }
    pub(crate) fn mark_paths(
        &mut self,
        paths: &[PathBuf],
        names: &[String],
        add: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.desktop.quick_tools.disable_tags || self.privacy.active() {
            return false;
        }
        let mut updates = Vec::with_capacity(paths.len());
        for path in paths {
            let mut mark = self.marks.get(path);
            let Some(tags) = change(&mark.tags, names, add) else {
                self.shell_menu_feedback(
                    tr("每项最多 16 个标签, 每个 1 到 40 个字符, 不含双引号"),
                    cx,
                );
                return false;
            };
            mark.tags = tags;
            updates.push((path.clone(), mark));
        }
        // 移除最后一个旧版标记后也保留标签定义, 仅全局删除才移除定义
        if !add
            && names.iter().any(|n| {
                !self
                    .desktop
                    .quick_tools
                    .tags
                    .iter()
                    .any(|(s, _)| s.to_lowercase() == n.to_lowercase())
            })
        {
            self.desktop.quick_tools.tags = self
                .catalog_tags()
                .into_iter()
                .map(|(n, c, _)| (n, c))
                .collect();
        }
        if add {
            for name in names {
                if !self
                    .desktop
                    .quick_tools
                    .tags
                    .iter()
                    .any(|(s, _)| s.to_lowercase() == name.to_lowercase())
                {
                    self.desktop.quick_tools.tags.push((name.clone(), 5));
                }
            }
        }
        for (path, mark) in updates {
            self.marks.set(path, mark);
        }
        self.changed_tags(w, cx);
        true
    }
    fn revise_tags(&mut self, change: Revision<'_>, w: &mut Window, cx: &mut Context<Self>) {
        if self.desktop.quick_tools.disable_tags || self.privacy.active() {
            return;
        }
        self.desktop.quick_tools.tags = self
            .catalog_tags()
            .into_iter()
            .map(|(n, c, _)| (n, c))
            .collect();
        self.marks.revise(&mut self.desktop.quick_tools, change);
        self.changed_tags(w, cx);
    }
}
impl Editor {
    fn begin_edit(&mut self, name: &str, color: u8, w: &mut Window, cx: &mut Context<Self>) {
        self.deleting = false;
        self.error = None;
        self.editing = Some(name.to_owned());
        self.color = color;
        w.refresh();
        self.field.update(cx, |s, cx| {
            s.set_value(name.to_owned(), w, cx);
            s.focus(w, cx)
        });
        cx.notify();
    }
    fn reset(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.editing = None;
        self.scroll.set_offset(Default::default());
        w.refresh();
        self.deleting = false;
        self.field.update(cx, |s, cx| {
            s.set_value("", w, cx);
            s.focus(w, cx)
        });
        cx.notify();
    }
    fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.deleting || self.batch.is_some() || self.field.read(cx).value().trim().is_empty() {
            return;
        }
        let Some(names) = parse(&self.field.read(cx).value())
            .filter(|n| !n.is_empty() && (self.editing.is_none() || n.len() == 1))
        else {
            self.error = Some(tr("每项最多 16 个标签, 每个 1 到 40 个字符, 不含双引号").to_owned());
            cx.notify();
            return;
        };
        let result = crate::tool_window::with_main(self.main, &self.owner, cx, |ws, w, cx| {
            if ws.desktop.quick_tools.disable_tags || ws.privacy.active() {
                return false;
            }
            let labels = ws.catalog_tags();
            if let Some(old) = self.editing.as_deref() {
                if labels
                    .iter()
                    .any(|(n, _, _)| n != old && n.to_lowercase() == names[0].to_lowercase())
                {
                    return false;
                }
                ws.revise_tags(
                    Revision::Rename(old.to_lowercase(), &names[0], self.color),
                    w,
                    cx,
                );
                return true;
            }
            let mut names = names;
            for name in &mut names {
                if let Some((canonical, _, _)) = labels
                    .iter()
                    .find(|(s, _, _)| s.to_lowercase() == name.to_lowercase())
                {
                    if self.paths.is_empty() {
                        return false;
                    }
                    name.clone_from(canonical);
                }
            }
            if !self.paths.is_empty() && !ws.mark_paths(&self.paths, &names, true, w, cx) {
                return false;
            }
            for name in names {
                if !labels
                    .iter()
                    .any(|(n, _, _)| n.to_lowercase() == name.to_lowercase())
                {
                    let defs = &mut ws.desktop.quick_tools.tags;
                    if let Some((_, c)) = defs.iter_mut().find(|(n, _)| n == &name) {
                        *c = self.color;
                    } else {
                        defs.push((name, self.color));
                    }
                }
            }
            ws.remember(w);
            cx.notify();
            true
        });
        if matches!(result, Some(true)) {
            self.reset(w, cx);
        } else {
            self.error = Some(tr("标签名称重复或超过数量限制").to_owned());
            cx.notify();
        }
    }
}
mod panel;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tag_icons_leave_room_for_overflow_in_the_name_column() {
        let style = TagDisplay::Icons;
        assert_eq!(marker_width(style, 0), 0.);
        assert_eq!(marker_width(style, 1), ICON_SIZE);
        assert_eq!(visible_markers(style, 3), 3);
        for n in 4..=16 {
            assert_eq!(visible_markers(style, n), 2);
            assert!(marker_width(style, n) <= 56.);
        }
        assert_eq!(visible_markers(TagDisplay::Dots, 4), 4);
        assert_eq!(visible_markers(TagDisplay::Dots, 16), 4);
    }

    #[test]
    fn merge_keeps_unrelated_tags_and_rejects_overflow() {
        let old = parse("blue, Green, BLUE").unwrap();
        assert_eq!(old, ["blue", "Green"]);
        let tags = change(&old, &parse("green,Read later").unwrap(), true).unwrap();
        assert_eq!(tags.as_ref(), ["blue", "Green", "Read later"]);
        assert_eq!(
            change(&tags, &["BLUE".into()], false).unwrap().as_ref(),
            ["Green", "Read later"]
        );
        assert!(parse("bad\"").is_none());
        assert!(change(&vec!["x".into(); 16], &["y".into()], true).is_none());
    }
}
