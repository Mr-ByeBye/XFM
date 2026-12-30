//! 只在设置页构造展示模型. 主窗口使用相同的布局顺序, 命令匹配和原生去重规则
use super::*;
use crate::context_menu::windows::visibility as filter;
use layout::OPEN_AS;
use std::collections::HashSet;
use xfm_core::menu_apps::{Command, Target};
use xfm_platform::PinnedHandler;

mod apps;
mod arrange;
mod board;
mod customize;
mod editor;
mod inspector;
mod preview;
mod sample;
mod tree;
const EXTS: [&str; 4] = ["zip", "txt", "md", "log"];

#[derive(Default)]
pub(in crate::settings) struct State {
    narrow: bool,
    grouping: bool,
    inspecting: bool,
    expanded: HashSet<String>,
    opened: HashSet<String>,
    picked: Vec<String>,
    notice: Option<&'static str>,
    source_scroll: gpui::ScrollHandle,
    preview_scroll: gpui::ScrollHandle,
    reveal: std::cell::Cell<bool>,
    pub(super) scope: Scope,
    active: String,
    application: Option<u64>,
    example: String,
    review_hidden: bool,
    reveal_choices: bool,
    editing_type: bool,
    type_input: Option<Entity<InputState>>,
    type_events: Option<Subscription>,
    pub(super) found: Vec<PinnedHandler>,
    sample: sample::Snapshot,
    request: Option<sample::Request>,
    input: Option<Entity<InputState>>,
}
fn sample_name(ext: &str) -> String {
    format!("XFM Sample.{ext}")
}
impl State {
    pub(super) fn branch_icons(&self) -> impl Iterator<Item = xfm_platform::FileIconKind> + '_ {
        self.sample
            .entries
            .iter()
            .filter_map(|(id, _)| id.strip_prefix("branch:"))
            .filter(|s| xfm_platform::registered_menu_name(s))
            .map(|label| xfm_platform::FileIconKind::MenuBranch(label.to_owned()))
    }
    pub(super) fn reset_source_scroll(&self) {
        self.source_scroll.set_offset(gpui::point(px(0.), px(0.)));
    }
    pub(super) fn finish_grouping(&mut self) {
        self.grouping = false;
        self.picked.clear();
        self.inspecting = false;
    }
    pub(super) fn focus_group(&mut self, id: &str, create: bool) {
        self.select(if create { id } else { "open" });
        if create {
            self.opened.insert(id.to_owned());
        } else {
            self.opened.remove(id);
        }
        self.reveal.set(true);
    }
    pub(super) fn clear_tools(&mut self) {
        self.finish_grouping();
        self.review_hidden = false;
        self.editing_type = false;
    }
    fn scene(&self) -> Scope {
        match self.scope {
            Scope::All | Scope::Current => Scope::File,
            other => other,
        }
    }
    pub(super) fn extension(&self) -> &str {
        if self.example.is_empty() {
            EXTS[0]
        } else {
            &self.example
        }
    }
    fn preview_type(&mut self, ext: &str) {
        let Some(ext) = customize::single_type(ext) else {
            return;
        };
        self.example = ext;
        self.scope = Scope::File;
        self.editing_type = false;
        self.review_hidden = false;
    }
    pub(super) fn loading(&self) -> bool {
        self.request.as_ref().is_some_and(|r| r.pending)
    }
    fn sample_scope(&self) -> &str {
        match self.scene() {
            Scope::Folder => "/",
            Scope::Blank => "@",
            Scope::Drive => "#",
            _ => self.extension(),
        }
    }
    pub(super) fn select_app(&mut self, id: u64) {
        self.application = Some(id);
        self.active = format!("app:{id}");
    }
    fn select(&mut self, id: &str) {
        self.grouping = false;
        self.active = id.to_string();
        if let Some(app) = layout::program_id(id) {
            self.application = Some(app);
        }
    }
}
fn row() -> Div {
    div().flex().items_center().gap(theme::GAP).min_w_0()
}
fn stack() -> Div {
    div().flex().flex_col().min_w_0()
}
fn small(p: Palette) -> Div {
    div().text_color(p.muted).text_size(theme::SMALL_TEXT)
}
fn card(p: Palette) -> Div {
    stack()
        .bg(p.canvas)
        .border_1()
        .border_color(p.border)
        .rounded(theme::RADIUS)
        .overflow_hidden()
        .flex_shrink_0()
}
fn label(p: Palette) -> Div {
    row()
        .px(px(9.))
        .h(theme::MENU)
        .flex_shrink_0()
        .bg(p.header)
        .text_size(theme::SMALL_TEXT)
        .font_weight(FontWeight::SEMIBOLD)
}
fn heading(title: &'static str) -> Div {
    row()
        .h(px(30.))
        .flex_shrink_0()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(title)))
        .child(div().flex_1())
}
fn name(ws: &Workspace, id: &str) -> String {
    programs::command(ws, id).map_or_else(|| layout::title(id), |c| c.label().to_owned())
}
fn symbol(ws: &Workspace, id: &str, p: Palette) -> Div {
    if ws.desktop.view.hide_menu_icons {
        return div();
    }
    symbol_size(ws, id, p, 15.)
}
fn symbol_size(ws: &Workspace, id: &str, p: Palette, size: f32) -> Div {
    let d = div().size(px(size)).flex_shrink_0();
    let parent = id
        .strip_prefix("branch:")
        .or_else(|| layout::leaf_parts(id).map(|(parent, _, _, _)| parent));
    if let Some(parent) = parent.filter(|s| xfm_platform::registered_menu_name(s))
        && !ws.desktop.view.hide_menu_icons
    {
        let key = layout::provider(parent)
            .and_then(layout::source_handler)
            .map(xfm_platform::FileIconKind::MenuExtension)
            .unwrap_or_else(|| xfm_platform::FileIconKind::MenuBranch(parent.to_owned()));
        if let Some(image) = ws.shell_icons.get(&key) {
            return d.child(gpui::img(image).size(px(size)));
        }
    }
    if let Some(icon) = layout::source_handler(id).and_then(|h| programs::native::icon(ws, h)) {
        return d.child(icon.size(px(size)));
    }
    let glyph = if let Some(cmd) = programs::command(ws, id) {
        if let Some(img) = ws.shell_icons.get(&crate::icons::program_key(&cmd.program)) {
            return d.child(gpui::img(img).size(px(size)));
        }
        if cmd.template { "archive" } else { "rename" }
    } else if id == "open" {
        "file"
    } else {
        layout::glyph(id)
    };
    d.child(
        icon(glyph)
            .colored(ws.desktop.view.menu_uses_color())
            .text_color(if glyph == "menu-windows" {
                p.accent
            } else {
                p.muted
            })
            .size(px(size)),
    )
}
fn secondary(ws: &Workspace, id: &str) -> bool {
    if external(id) {
        !ws.menu_order.iter().any(|s| s == id)
    } else {
        ws.menu_secondary.iter().any(|s| s == id)
    }
}
fn external(id: &str) -> bool {
    layout::source_handler(id).is_some()
        || layout::extension_name(id).is_some()
        || layout::leaf_parts(id).is_some()
}
fn movable(id: &str) -> bool {
    id == OPEN_AS || external(id) || layout::program_id(id).is_some()
}
fn order(ws: &Workspace) -> Vec<String> {
    layout::effective_order(&ws.menu_order, programs::configured(ws))
}
fn preferred<'a>(ws: &'a Workspace, ext: &str) -> Option<&'a Command> {
    programs::configured(ws)
        .iter()
        .find(|c| c.enabled && c.opener() && c.handles(ext) && c.default_for(ext))
}
struct Model {
    all: Vec<String>,

    other: Vec<String>,
    active: String,
    hidden: HashSet<String>,
    scene: Scope,
    available_leaves: HashSet<String>,
    scoped: filter::Hidden,
}
impl Model {
    fn new(ws: &Workspace, state: &State) -> Self {
        let all = order(ws);
        let hidden = ws
            .hidden_native_menu_items
            .iter()
            .map(|s| key(s))
            .collect::<HashSet<_>>();
        let mut main = vec![];
        let mut other = vec![];
        let mut seen = HashSet::new();
        for id in &all {
            if !movable(id)
                || programs::command(ws, id).is_some_and(|c| layout::replaced_preset(c, &all))
            {
                continue;
            }
            if let Some(label) = layout::extension_name(id) {
                if layout::builtin(label) {
                    continue;
                }
                seen.insert(key(label));
            }
            if secondary(ws, id) {
                other.push(id.clone())
            } else {
                main.push(id.clone())
            }
        }
        for (id, title) in &state.sample.entries {
            if !seen.insert(key(title))
                || id == OPEN_AS
                || main.contains(id)
                || other.contains(id)
                || !layout::allowed(&hidden, title)
            {
                continue;
            }
            other.push(id.clone())
        }
        for &(id, title, h) in layout::SOURCES {
            if state.found.contains(&h)
                && !main.iter().any(|s| s == id)
                && !seen.contains(&key(title))
            {
                other.push(id.into())
            }
        }
        other.sort_by_key(|id| {
            ws.menu_secondary
                .iter()
                .position(|s| s == id)
                .unwrap_or(usize::MAX)
        });
        let active = if state.active.is_empty() {
            main.iter()
                .find(|id| layout::source_handler(id).is_some())
                .cloned()
                .unwrap_or_else(|| OPEN_AS.into())
        } else {
            state.active.clone()
        };
        let scene = state.scene();
        Self {
            all,
            other,
            active,
            hidden,
            scene,
            available_leaves: state
                .sample
                .entries
                .iter()
                .map(|(k, _)| k)
                .chain(
                    state
                        .sample
                        .children
                        .values()
                        .flatten()
                        .filter_map(|c| c.id.as_ref()),
                )
                .filter(|k| k.starts_with("leaf:") && !state.sample.locked.contains(*k))
                .cloned()
                .collect(),
            scoped: if scene == Scope::File {
                filter::Hidden::for_type(&ws.menu_hides, state.extension())
            } else {
                filter::Hidden::default()
            },
        }
    }
    fn visible(&self, ws: &Workspace, id: &str, path: &std::path::Path) -> bool {
        if id.starts_with("leaf:") {
            return self.available_leaves.contains(id)
                && !self.scoped.has(id)
                && layout::allowed(&self.hidden, &layout::title(id));
        }
        if id.starts_with("branch:") && self.scene == Scope::Blank {
            return layout::allowed(&self.hidden, &layout::title(id));
        }
        if self.scene == Scope::Drive {
            return self.scene.allows(id, false)
                && layout::allowed(&self.hidden, &layout::title(id));
        }
        if self.scoped.has(id) {
            return false;
        }
        if let Some(c) = programs::command(ws, id) {
            return c.matches(
                &[Target {
                    path,
                    folder: self.scene == Scope::Folder,
                }],
                self.scene == Scope::Blank,
            ) && !layout::replaced_preset(c, &self.all);
        }
        if layout::source_handler(id).is_some() {
            return self.scene != Scope::Blank;
        }
        if !self.scene.allows(id, false) || !layout::allowed(&self.hidden, &layout::title(id)) {
            return false;
        }
        match id {
            "reveal" => false,
            "terminal" => ws.windows_shell_terminals,
            "transfer" => ws.dual,
            "tags" => !ws.desktop.quick_tools.disable_tags,
            "collect" => !ws.desktop.view.hide_collection,
            _ => true,
        }
    }
}
impl Settings {
    pub(in crate::settings) fn prepare_menu_page(
        &mut self,
        owner: &Entity<Workspace>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 页签切换后仍按右侧可用宽度布局, 不依赖是否读取了原生菜单样例
        self.catalog.studio.narrow =
            w.viewport_size().width - Category::nav_width(w) - theme::SETTINGS_PADDING * 2.
                < px(700.);
        if self.catalog.uses_catalog() {
            self.close_menu_sample();
        } else {
            self.menu_sample(owner, w, cx);
        }
        self.program_icons(owner, cx);
    }
    pub(super) fn studio_body(
        &self,
        ws: &Workspace,
        p: Palette,
        viewport: gpui::Pixels,
        cx: &Context<Self>,
    ) -> Div {
        let state = &self.catalog.studio;
        let mut body = stack().flex_grow().flex_shrink_0();
        let model = Model::new(ws, state);
        let notice = if ws.menu_programs.is_err() {
            Some("应用配置无法读取, 已保留原文件")
        } else if ws.session_writer.is_none() {
            Some("当前会话只读, 请在主实例中设置系统集成")
        } else if ws.windows_native_menu {
            Some("第三方命令仅在 XFM 自绘菜单中显示")
        } else {
            self.catalog.programs.error().or(state.notice)
        };
        if let Some(msg) = notice {
            body = body.child(small(p).text_color(p.error).p(theme::GAP).child(tr(msg)))
        }
        // 用内部滚动承载长列表, 避免内容反向撑高整个设置页
        let panels = div().absolute().inset_0().flex().bg(p.canvas);
        let frame = div().relative().flex_grow().min_h(px(248.)).flex_shrink_0();
        body.child(frame.child(if self.catalog.apps_tab {
            panels
                .child(
                    self.app_library(ws, &model, p, cx)
                        .w(gpui::relative(0.30))
                        .min_w(px(216.))
                        .flex_shrink_0()
                        .bg(p.chrome)
                        .border_r_1()
                        .border_color(p.border),
                )
                .child(self.app_editor(ws, &model, p, cx).flex_1())
        } else {
            let stage = preview::Stage::new(ws, state, &model, state.narrow || viewport < px(950.));
            let source = if state.inspecting {
                stack()
                    .child(
                        row()
                            .h(px(35.))
                            .px(px(8.))
                            .border_b_1()
                            .border_color(p.line)
                            .child(
                                Button::new("back-to-commands")
                                    .small()
                                    .ghost()
                                    .child(button_label("back", tr("可用命令")))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.catalog.studio.inspecting = false;
                                        this.catalog.studio.grouping = false;
                                        cx.notify()
                                    })),
                            ),
                    )
                    .child(self.inspector(ws, &stage, &model, p, cx).min_h_0().flex_1())
            } else {
                self.source_board(ws, &model, p, cx)
            };
            panels
                .child(
                    source
                        .w(gpui::relative(0.455))
                        .flex_shrink_0()
                        .border_r_1()
                        .border_color(p.border),
                )
                .child(if state.review_hidden {
                    self.rule_panel(ws, p, cx).p(theme::INSET).flex_1()
                } else {
                    self.menu_tree(ws, &stage, &model, p, cx).flex_1()
                })
        }))
    }
}
