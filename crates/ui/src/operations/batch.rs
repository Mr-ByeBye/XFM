mod items;
mod tree;
use xfm_filesystem::{BatchRange, BatchScope};
mod view;
use super::*;
use gpui::{AnyWindowHandle, App, Task, TitlebarOptions, WeakEntity, WindowOptions, size};
use gpui_component::Root;
use items::{ListAction, Picks};
use std::sync::Arc;
use xfm_core::rename::{Case, Mode, Preset, Rule};
use xfm_filesystem::{BatchPlan, BatchSelection, BatchSnapshot, BatchSort, TaskControl};
use xfm_platform::Platform;

impl Workspace {
    pub(crate) fn open_batch(
        &mut self,
        paths: Vec<PathBuf>,
        numbered: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        let main_handle = crate::title_bar::native_handle(window);
        let owner = cx.weak_entity();
        let parent = window.window_handle();
        cx.defer(move |cx| {
            let Some(main) = owner.upgrade() else { return };
            if main.read(cx).privacy.active() {
                return;
            }
            #[cfg(windows)]
            let main_platform = main.read(cx).browser.platform.clone();
            let existing = main.read(cx).operations.batch;
            let mut paths = paths;
            if let Some(h) = existing
                && h.update(cx, |root, w, cx| {
                    if let Ok(view) = root.view().clone().downcast::<Batch>() {
                        let pending = std::mem::take(&mut paths);
                        w.defer(cx, move |w, cx| {
                            view.update(cx, |this, cx| this.append(pending, w, cx))
                        });
                        #[cfg(windows)]
                        if let (Some(main), Some(target)) =
                            (main_handle, crate::title_bar::native_handle(w))
                        {
                            main_platform.present_settings(main, target);
                        }
                    }
                    w.activate_window()
                })
                .is_ok()
            {
                return;
            }
            let platform = main.read(cx).browser.platform.clone();
            let presets = main.read(cx).rename_presets.clone();
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(xfm_core::tr("批量重命名 - XFM").into()),
                    ..Default::default()
                }),
                window_bounds: Some(crate::session::child_bounds(
                    main.read(cx),
                    "batch",
                    size(px(990.), px(655.)),
                    cx,
                )),
                window_min_size: Some(size(px(780.), px(455.))),
                ..Default::default()
            };
            let result = cx.open_window(options, move |window, cx| {
                #[cfg(windows)]
                crate::file_drag::setup_window(window, platform.as_ref());
                #[cfg(windows)]
                if let (Some(main), Some(target)) =
                    (main_handle, crate::title_bar::native_handle(window))
                {
                    platform.present_settings(main, target);
                }
                let view = cx.new(|cx| {
                    let mut subscriptions = vec![crate::session::track_child(
                        "batch",
                        owner.clone(),
                        parent,
                        window,
                        cx,
                    )];
                    subscriptions.push(items::append_shortcut(owner.clone(), parent, cx));
                    let preset_search = cx.new(|cx| {
                        InputState::new(window, cx).placeholder(xfm_core::tr("搜索预设"))
                    });
                    subscriptions.push(cx.subscribe(
                        &preset_search,
                        |_: &mut Batch, _, event, cx| {
                            if matches!(event, InputEvent::Change) {
                                cx.notify()
                            }
                        },
                    ));
                    let fields = Field::all()
                        .iter()
                        .map(|&(field, hint)| {
                            let input = cx.new(|cx| {
                                let state = InputState::new(window, cx).placeholder(hint);
                                if field == Field::List {
                                    state.multi_line(true).rows(3).soft_wrap(false)
                                } else {
                                    state
                                }
                            });
                            subscriptions.push(cx.subscribe_in(
                                &input,
                                window,
                                move |this: &mut Batch, _, event, w, cx| {
                                    if matches!(event, InputEvent::Change) {
                                        this.schedule(cx)
                                    } else if field == Field::Base
                                        && this.rule.mode == Mode::Numbered
                                    {
                                        match event {
                                            InputEvent::PressEnter { secondary: false } => {
                                                this.confirm_numbered(w, cx)
                                            }
                                            InputEvent::Blur => this.confirmation = None,
                                            _ => {}
                                        }
                                    }
                                },
                            ));
                            input
                        })
                        .collect();
                    Batch {
                        location: items::location(&paths),
                        start: paths.first().and_then(|p| p.parent()).map(Path::to_owned),
                        scroll: Default::default(),
                        preset_scroll: Default::default(),
                        error_scroll: Default::default(),
                        menu: None,
                        picks: Picks::default(),
                        list_focus: cx.focus_handle(),
                        previous: None,
                        #[cfg(windows)]
                        drop_ready: Default::default(),
                        owner,
                        parent,
                        platform,
                        selection: BatchSelection {
                            order: (0..paths.len()).collect(),
                            ..Default::default()
                        },
                        tree: tree::Tree {
                            roots: paths.clone(),
                            ..Default::default()
                        },
                        paths: Arc::new(paths),
                        presets,
                        preset_search,
                        fields,
                        _subscriptions: subscriptions,
                        rule: Rule::default(),
                        active: None,
                        filter: Filter::All,
                        visible: vec![],
                        snapshot: None,
                        plan: None,
                        task: None,
                        confirmation: None,
                        control: Arc::default(),
                        running: false,
                        message: None,
                        failed: None,
                        collapsed: false,
                    }
                });
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    weak.upgrade().is_none_or(|v| !v.read(cx).running)
                });
                view.update(cx, |this, cx| {
                    #[cfg(windows)]
                    this.receive(window, cx);
                    let mut rule = Rule::default();
                    if numbered {
                        rule.mode = Mode::Numbered;
                    }
                    this.load(rule, None, window, cx);
                    this.capture(cx);
                });
                cx.new(|cx| Root::new(view, window, cx))
            });
            main.update(cx, |this, cx| match result {
                Ok(h) => this.operations.batch = Some(h),
                Err(e) => this.shell_menu_feedback(
                    &xfm_core::i18n::render("无法打开批量重命名: {e}", &[format!("{}", e)]),
                    cx,
                ),
            });
        });
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Field {
    Find,
    Replace,
    Template,
    Start,
    Step,
    Prefix,
    Suffix,
    Left,
    Right,
    List,
    Base,
}
impl Field {
    fn all() -> [(Self, &'static str); 11] {
        [
            (Self::Find, xfm_core::tr("要查找的文字")),
            (Self::Replace, xfm_core::tr("留空删除匹配内容")),
            (Self::Template, xfm_core::tr("例如 旅行_{n:3}")),
            (Self::Start, xfm_core::tr("起始")),
            (Self::Step, xfm_core::tr("步长")),
            (Self::Prefix, xfm_core::tr("添加前缀")),
            (Self::Suffix, xfm_core::tr("添加后缀")),
            (Self::Left, "0"),
            (Self::Right, "0"),
            (
                Self::List,
                xfm_core::tr("在这里粘贴新名称, 每行一个, 按勾选顺序对应"),
            ),
            (Self::Base, xfm_core::tr("输入名称, 按 Enter 执行编号")),
        ]
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Changes,
    Errors,
}
struct Batch {
    owner: WeakEntity<Workspace>,
    parent: AnyWindowHandle,
    platform: Arc<dyn Platform>,
    paths: Arc<Vec<PathBuf>>,
    tree: tree::Tree,
    location: String,
    start: Option<PathBuf>,
    scroll: gpui::UniformListScrollHandle,
    preset_scroll: gpui::ScrollHandle,
    error_scroll: gpui::ScrollHandle,
    menu: Option<Subscription>,
    picks: Picks,
    list_focus: gpui::FocusHandle,
    previous: Option<Arc<BatchSnapshot>>,
    #[cfg(windows)]
    drop_ready: std::rc::Rc<std::cell::Cell<bool>>,
    presets: Vec<Preset>,
    preset_search: Entity<InputState>,
    active: Option<String>,
    fields: Vec<Entity<InputState>>,
    _subscriptions: Vec<Subscription>,
    rule: Rule,
    selection: BatchSelection,
    filter: Filter,
    visible: Vec<usize>,
    snapshot: Option<Arc<BatchSnapshot>>,
    plan: Option<Arc<BatchPlan>>,
    task: Option<Task<()>>,
    confirmation: Option<Task<()>>,
    control: Arc<TaskControl>,
    running: bool,
    message: Option<String>,
    failed: Option<String>,
    collapsed: bool,
}
impl Drop for Batch {
    fn drop(&mut self) {
        self.control.cancel()
    }
}
impl Batch {
    fn field(&self, f: Field) -> &Entity<InputState> {
        &self.fields[f as usize]
    }
    fn load(
        &mut self,
        r: Rule,
        active: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active = active;
        for (input, value) in self.fields.iter().zip([
            r.find.clone(),
            r.replacement.clone(),
            r.template.clone(),
            r.start.to_string(),
            r.step.to_string(),
            r.prefix.clone(),
            r.suffix.clone(),
            r.cut_start.to_string(),
            r.cut_end.to_string(),
            String::new(),
            if r.mode == Mode::Numbered {
                r.prefix.clone()
            } else {
                String::new()
            },
        ]) {
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        self.rule = r;
        self.selection.manual.clear();
        self.focus(window, cx);
        self.schedule(cx);
    }
    fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let f = match self.rule.mode {
            Mode::Numbered => Field::Base,
            Mode::Replace => Field::Find,
            Mode::Text => Field::Prefix,
            Mode::Template => Field::Template,
            Mode::List => Field::List,
        };
        self.field(f).update(cx, |s, cx| s.focus(window, cx));
    }
    fn read_rule(&self, cx: &App) -> Result<Rule, String> {
        // 预设只保存当前模式字段, 不把其他页面的草稿一并写入会话
        let mut rule = Rule {
            mode: self.rule.mode,
            protect: self.rule.protect,
            ..Rule::default()
        };
        let value = |f| self.field(f).read(cx).value().to_string();
        let number = |f| {
            value(f)
                .parse::<u32>()
                .map_err(|_| xfm_core::tr("请输入有效的非负整数").to_string())
        };
        if rule.mode == Mode::Replace {
            rule.find = value(Field::Find);
            rule.replacement = value(Field::Replace);
            rule.regex = self.rule.regex;
            rule.all = self.rule.all;
            rule.sensitive = self.rule.sensitive;
        }
        if rule.mode == Mode::Numbered {
            rule.prefix = value(Field::Base);
            rule.include_parent = self.rule.include_parent;
            rule.number_width = self.rule.number_width;
            rule.start = number(Field::Start)?;
            rule.step = number(Field::Step)?;
        }
        if rule.mode == Mode::Template {
            rule.template = value(Field::Template);
            rule.start = number(Field::Start)?;
            rule.step = number(Field::Step)?;
        }
        if rule.mode == Mode::Text {
            rule.prefix = value(Field::Prefix);
            rule.suffix = value(Field::Suffix);
            rule.trim = self.rule.trim;
            rule.collapse = self.rule.collapse;
            rule.case = self.rule.case;
            rule.cut_start = number(Field::Left)?;
            rule.cut_end = number(Field::Right)?;
        }
        Ok(rule)
    }
    fn capture(&mut self, cx: &mut Context<Self>) {
        self.confirmation = None;
        self.control.cancel();
        self.control = Arc::default();
        self.task = None;
        self.plan = None;
        self.message = None;
        if self.snapshot.is_some() {
            self.previous = self.snapshot.take();
        }
        self.refilter();
        cx.notify();
        if self.tree.roots.is_empty() {
            self.paths = Arc::default();
            self.selection = BatchSelection::default();
            self.tree.nodes.clear();
            self.tree.files = 0;
            self.tree.folders = 0;
            self.tree.skipped = 0;
            self.tree.removed.clear();
            self.location.clear();
            self.previous = None;
            return;
        }
        let previous = self.previous.clone();
        let range = BatchRange {
            roots: self.tree.roots.clone(),
            depth: self.tree.depth,
            scope: self.tree.scope,
            removed: self.tree.removed.clone(),
        };
        let platform = self.platform.clone();
        let control = self.control.clone();
        let work = cx.background_spawn(async move {
            let ops = platform
                .file_ops()
                .ok_or(xfm_core::tr("无法读取文件系统"))?;
            range
                .read(ops, &control, previous.as_deref())
                .map_err(|e| e.to_string())
        });
        self.task = Some(cx.spawn(async move |weak, cx| {
            let result = work.await;
            let _ = weak.update(cx, |this, cx| match result {
                Ok(snapshot) => {
                    this.install(snapshot);
                    this.schedule(cx);
                }
                Err(e) => {
                    this.message = Some(e);
                    cx.notify();
                }
            });
        }));
    }
    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.confirmation = None;
        if self.running || self.failed.is_some() {
            return;
        }
        cx.notify();
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        self.control.cancel();
        self.control = Arc::default();
        self.task = None;
        self.plan = None;
        self.message = None;
        self.refilter();
        let r = match self.read_rule(cx) {
            Ok(r) => r,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        if r.mode == Mode::Numbered && !r.include_parent && r.prefix.trim().is_empty() {
            return;
        }
        let list = if r.mode == Mode::List {
            self.field(Field::List).read(cx).value().to_string()
        } else {
            String::new()
        };
        let control = self.control.clone();
        let platform = self.platform.clone();
        let selection = self.selection.clone();
        let executor = cx.background_executor().clone();
        self.task = Some(cx.spawn(async move |weak, cx| {
            executor.timer(Duration::from_millis(125)).await;
            let result = executor
                .spawn(async move {
                    let ops = platform
                        .file_ops()
                        .ok_or(xfm_core::tr("无法读取文件系统"))?;
                    snapshot.preview(ops, &r, &list, &selection, &control)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(plan) => this.plan = Some(Arc::new(plan)),
                    Err(e) => this.message = Some(e),
                }
                this.refilter();
                cx.notify();
            });
        }));
    }
    fn sort_rows(&mut self, how: BatchSort, cx: &mut Context<Self>) {
        self.confirmation = None;
        if self.running {
            return;
        }
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        let mut order = self.selection.order.clone();
        self.plan = None;
        self.message = None;
        self.control.cancel();
        let sort = cx.background_spawn(async move {
            snapshot.sort(&mut order, how);
            order
        });
        self.task = Some(cx.spawn(async move |weak, cx| {
            let order = sort.await;
            let _ = weak.update(cx, |this, cx| {
                this.selection.order = order;
                this.tree.arrange(&mut this.selection.order, |_| {});
                this.schedule(cx)
            });
        }));
        cx.notify();
    }
    fn confirm_numbered(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.plan.is_some() {
            self.execute(w, cx);
            return;
        }
        // 输入后立刻按 Enter 可能早于后台预演. 改动选区, 草稿或焦点时取消本次确认
        if self.running
            || self.snapshot.is_none()
            || self.message.is_some()
            || (!self.rule.include_parent
                && self.field(Field::Base).read(cx).value().trim().is_empty())
        {
            return;
        }
        let executor = cx.background_executor().clone();
        self.confirmation = Some(cx.spawn_in(w, async move |weak, cx| {
            for _ in 0..40 {
                executor.timer(Duration::from_millis(25)).await;
                if !weak
                    .update_in(cx, |this, w, cx| {
                        if !w.is_window_active() || this.running || this.message.is_some() {
                            return false;
                        }
                        if this.plan.is_some() {
                            this.execute(w, cx);
                            return false;
                        }
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
    }
    fn execute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self
            .plan
            .clone()
            .filter(|p| p.errors() == 0 && p.count() > 0 && !self.running)
        else {
            return;
        };
        if self.tree.scope != BatchScope::Selected {
            let weak = cx.weak_entity();
            let count = plan.count();
            let folders = plan
                .rows()
                .iter()
                .zip(&self.tree.nodes)
                .filter(|(row, node)| row.changed && node.folder)
                .count();
            let text = xfm_core::i18n::render(
                "将重命名 {} 个文件和 {} 个文件夹, 包含折叠项",
                &[(count - folders).to_string(), folders.to_string()],
            );
            let drag =
                crate::operations::dialog_drag::DialogDrag::named("recursive-rename", true, cx);
            window.open_dialog(cx, move |d, w, _| {
                let weak = weak.clone();
                let plan = plan.clone();
                drag.standard(d, w, xfm_core::tr("确认递归重命名"), 480., 176.)
                    .confirm()
                    .child(text.clone())
                    .button_props(
                        gpui_component::dialog::DialogButtonProps::default()
                            .ok_text(xfm_core::tr("执行重命名"))
                            .cancel_text(xfm_core::tr("取消")),
                    )
                    .on_ok(move |_, w, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if this
                                .plan
                                .as_ref()
                                .is_some_and(|current| Arc::ptr_eq(current, &plan))
                                && !this.running
                            {
                                this.run_plan(plan.clone(), w, cx)
                            }
                        });
                        true
                    })
            });
            return;
        }
        self.run_plan(plan, window, cx);
    }
    fn run_plan(&mut self, plan: Arc<BatchPlan>, window: &mut Window, cx: &mut Context<Self>) {
        let control = Arc::new(TaskControl::default());
        let ready = self
            .owner
            .update(cx, |main, cx| {
                if !main.operations.can_rename()
                    || main.operations.edit.is_some()
                    || main.privacy.active()
                {
                    return None;
                }
                control.watch_paths(main.marks.paths());
                main.operations.batch_running = true;
                main.operations.batch_dirs = self
                    .paths
                    .iter()
                    .filter_map(|p| p.parent().map(Path::to_owned))
                    .collect();
                if main.operations.running.is_none() {
                    main.operations.message = None;
                }
                cx.notify();
                Some((main.file_target(), main.operations.reserved_transfers()))
            })
            .ok()
            .flatten();
        let Some((target, jobs)) = ready else {
            self.message = Some(xfm_core::tr("请先完成主窗口中的文件操作").into());
            cx.notify();
            return;
        };
        self.running = true;
        self.control = control;
        cx.notify();
        let control = self.control.clone();
        let platform = self.platform.clone();
        let work = cx.background_spawn(async move {
            let ops = platform
                .file_ops()
                .ok_or(xfm_core::tr("无法访问文件系统"))?;
            if !jobs.is_empty() {
                let guard = super::parallel_rename::Protected::new(jobs);
                for (source, target) in plan.rename_paths() {
                    guard.check(source, &target).map_err(|e| e.to_string())?;
                }
            }
            plan.execute(ops, &control)
        });
        let executor = cx.background_executor().clone();
        self.task = Some(cx.spawn(async move |weak, cx| {
            loop {
                executor.timer(Duration::from_millis(120)).await;
                if !weak
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.running
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
        cx.spawn_in(window, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.running = false;
                this.task = None;
                let _ = this.parent.update(cx, |_, main_win, cx| {
                    let _ = this.owner.update(cx, |main, cx| {
                        let batch = this.control.take_undo();
                        let committed = result.as_ref().copied().unwrap_or(batch.committed);
                        let warning = main.operations.history.record(
                            xfm_core::tr("批量重命名").into(),
                            batch,
                            committed,
                        );
                        main.update_marks(this.control.take_changes(), main_win, cx);
                        main.operations.batch_running = false;
                        main.operations.batch_dirs.clear();
                        let notice = match &result {
                            Ok(n) => FileNotice::finished(xfm_core::i18n::render(
                                "已重命名 {n} 项",
                                &[format!("{}", n)],
                            )),
                            Err(error) => FileNotice::error(
                                xfm_core::tr("批量重命名未完成, 请查看重命名窗口").into(),
                                format!("{} | {error}", xfm_core::tr("批量重命名未完成")),
                            ),
                        };
                        main.pane_feedback(
                            target,
                            notice
                                .with_history_warning(warning)
                                .with_action(xfm_core::tr("批量重命名")),
                            cx,
                        );
                        main.refresh_renamed(&this.paths, main_win, cx);
                        main.next_transfer(main_win, cx);
                        cx.notify();
                    });
                });
                match result {
                    Ok(_) => window.remove_window(),
                    Err(e) => {
                        this.failed = Some(e);
                        cx.notify()
                    }
                }
            });
        })
        .detach();
    }
}
