use super::*;
use std::collections::HashSet;
use xfm_core::tr;

pub(super) fn location(paths: &[PathBuf]) -> String {
    let dir = paths.first().and_then(|p| p.parent());
    if paths.iter().all(|p| p.parent() == dir) {
        dir.map(|p| p.display().to_string()).unwrap_or_default()
    } else {
        tr("多个目录, 悬停查看完整路径").into()
    }
}

#[derive(Default)]
pub(super) struct Picks {
    pub(super) rows: HashSet<usize>,
    anchor: Option<usize>,
}

impl Picks {
    pub(super) fn restrict(&mut self, visible: &[usize]) {
        let visible: HashSet<_> = visible.iter().copied().collect();
        self.rows.retain(|i| visible.contains(i));
        self.anchor = self.anchor.filter(|i| visible.contains(i));
    }

    pub(super) fn select(&mut self, i: usize, ctrl: bool, shift: bool, visible: &[usize]) {
        if !ctrl {
            self.rows.clear();
        }
        if shift
            && let Some(anchor) = self.anchor
            && let Some(a) = visible.iter().position(|&n| n == anchor)
            && let Some(b) = visible.iter().position(|&n| n == i)
        {
            self.rows.extend(&visible[a.min(b)..=a.max(b)]);
        } else {
            self.anchor = Some(i);
            if !self.rows.insert(i) {
                self.rows.remove(&i);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ListAction {
    Files,
    Folders,
    Remove,
    Clear,
    Up,
    Down,
    Toggle,
    All,
}
impl ListAction {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Files => tr("添加文件"),
            Self::Folders => tr("添加文件夹"),
            Self::Remove => tr("从列表移除"),
            Self::Clear => tr("清空列表"),
            Self::Up => tr("上移"),
            Self::Down => tr("下移"),
            Self::Toggle => tr("切换勾选"),
            Self::All => tr("全选"),
        }
    }
}

// 行号是快照内部索引, 与显示顺序分开. 删除后同时重映射手动命名, 排除项和排序
#[cfg(test)]
fn remove(paths: &mut Vec<PathBuf>, selection: &mut BatchSelection, rows: &HashSet<usize>) {
    let mut map = vec![None; paths.len()];
    let mut next = 0;
    for (i, slot) in map.iter_mut().enumerate() {
        if !rows.contains(&i) {
            *slot = Some(next);
            next += 1;
        }
    }
    let mut iter = map.iter();
    paths.retain(|_| iter.next().is_some_and(Option::is_some));
    selection.order = selection.order.iter().filter_map(|&i| map[i]).collect();
    selection.manual = selection
        .manual
        .drain()
        .filter_map(|(i, name)| Some((map[i]?, name)))
        .collect();
    selection.excluded = selection.excluded.drain().filter_map(|i| map[i]).collect();
}

fn move_rows(order: &mut [usize], rows: &HashSet<usize>, up: bool) {
    for step in 1..order.len() {
        let i = if up { step } else { order.len() - step };
        if rows.contains(&order[i]) == up && rows.contains(&order[i - 1]) != up {
            order.swap(i, i - 1);
        }
    }
}

fn unique(paths: &[PathBuf], incoming: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen: HashSet<_> = paths.iter().cloned().collect();
    incoming
        .into_iter()
        .filter(|p| {
            p.is_absolute()
                && p.file_name().is_some()
                && !p.components().any(|c| c == std::path::Component::ParentDir)
                && seen.insert(p.clone())
        })
        .collect()
}

// GPUI 先解析快捷键再派发普通按键事件. 订阅只存活于批量窗口, 仅接管父窗口文件列表的默认 F6
pub(super) fn append_shortcut(
    owner: WeakEntity<Workspace>,
    parent: AnyWindowHandle,
    cx: &mut Context<Batch>,
) -> Subscription {
    cx.intercept_keystrokes(move |event, w, cx| {
        let m = event.keystroke.modifiers;
        if w.window_handle() != parent
            || event.keystroke.key != "f6"
            || m.control
            || m.alt
            || m.platform
            || m.shift
            || w.has_active_dialog(cx)
        {
            return;
        }
        let _ = owner.update(cx, |main, cx| {
            let pane = main.file_target();
            #[cfg(windows)]
            if main.menus.showing() {
                return;
            }
            if main.privacy.active()
                || main.desktop.shortcuts.values().any(|key| key == "f6")
                || main.desktop.shortcuts.contains_key("SwitchPane")
                || main.workspaces.saved.iter().any(|ws| ws.shortcut == "f6")
                || !main.pane(pane).list_focus.is_focused(w)
                || !main.can_file_command(pane, FileCommand::BatchRename, None)
            {
                return;
            }
            cx.stop_propagation();
            w.prevent_default();
            main.file_command(pane, FileCommand::BatchRename, None, w, cx);
        });
    })
}

impl Batch {
    pub(super) fn editable(&self, w: &mut Window, cx: &mut App) -> bool {
        !self.running
            && self.failed.is_none()
            && !w.has_active_dialog(cx)
            && self
                .owner
                .upgrade()
                .is_some_and(|owner| !owner.read(cx).privacy.active())
    }
    pub(super) fn append(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        if !self.editable(w, cx) || paths.is_empty() {
            return;
        }
        let new = unique(&self.tree.roots, paths);
        if new.is_empty() {
            return;
        }
        self.filter = Filter::All;
        for path in &new {
            self.tree.removed.retain(|p| !p.starts_with(path));
        }
        self.tree.roots.extend(new);
        self.scroll
            .scroll_to_item(self.visible.len(), ScrollStrategy::Center);
        self.list_focus.focus(w);
        self.capture(cx);
    }

    pub(super) fn action(&mut self, cmd: ListAction, w: &mut Window, cx: &mut Context<Self>) {
        use ListAction::*;
        if !self.editable(w, cx) {
            return;
        }
        self.list_focus.focus(w);
        match cmd {
            Files | Folders => self.pick(cmd == Folders, w, cx),
            All => {
                self.picks.rows = self.visible.iter().copied().collect();
                self.picks.anchor = self.visible.first().copied();
                cx.notify();
            }
            Clear | Remove => {
                if cmd == Clear {
                    self.tree.roots.clear();
                } else {
                    if self.picks.rows.is_empty() || self.snapshot.is_none() {
                        return;
                    }
                    let removed = self.tree.indices(&self.selection, &self.picks.rows);
                    for i in removed {
                        self.tree.removed.insert(self.paths[i].clone());
                    }
                    self.tree
                        .roots
                        .retain(|path| !self.tree.removed.contains(path));
                }
                self.picks = Picks::default();
                self.location = location(&self.paths);
                self.capture(cx);
            }
            Up | Down | Toggle => {
                let rows = &self.picks.rows;
                if rows.is_empty() {
                    return;
                }
                if self.snapshot.is_none() {
                    return;
                }
                if cmd == Toggle {
                    let rows = self.tree.indices(&self.selection, rows);
                    let include = rows.iter().any(|i| {
                        !self.tree.nodes[*i].context && self.selection.excluded.contains(i)
                    });
                    self.set_checked(rows, include);
                } else {
                    self.tree.arrange(&mut self.selection.order, |group| {
                        move_rows(group, rows, cmd == Up)
                    });
                }
                self.refilter();
                self.schedule(cx);
            }
        }
    }

    pub(super) fn key(&mut self, e: &gpui::KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        use ListAction::*;
        if !self.editable(w, cx) {
            return;
        }
        let k = &e.keystroke;
        let m = k.modifiers;
        if m.shift
            || (m.platform && (!cfg!(target_os = "macos") || m.control))
            || (m.function && !cfg!(target_os = "macos"))
        {
            return;
        }
        let cmd = match (m.control || m.platform, m.alt, k.key.as_str()) {
            (true, false, "o") => Files,
            _ if !self.list_focus.is_focused(w) => return,
            (true, false, "a") => All,
            (false, false, "delete") => Remove,
            #[cfg(target_os = "macos")]
            (false, false, "backspace") => Remove,
            (false, false, "space") => Toggle,
            (false, true, "up") => Up,
            (false, true, "down") => Down,
            _ => return,
        };
        cx.stop_propagation();
        w.prevent_default();
        if !e.is_held || matches!(cmd, Up | Down) {
            self.action(cmd, w, cx);
        }
    }

    #[cfg(windows)]
    fn pick(&mut self, folders: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = crate::title_bar::native_handle(w) else {
            return;
        };
        let platform = self.platform.clone();
        let start = self.start.clone();
        // 等 GPUI 释放窗口借用再进入系统模态消息循环
        cx.spawn_in(w, async move |weak, cx| {
            let result = platform.pick_paths(owner, start.as_deref(), folders);
            let _ = weak.update_in(cx, |this, w, cx| match result {
                Ok(paths) => this.append(paths, w, cx),
                Err(err) => {
                    this.message = Some(err.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    #[cfg(target_os = "macos")]
    fn pick(&mut self, folders: bool, w: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths_in(
            self.start.clone(),
            gpui::PathPromptOptions {
                files: !folders,
                directories: folders,
                multiple: true,
                prompt: None,
            },
        );
        cx.spawn_in(w, async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = picker.await {
                let _ = weak.update_in(cx, |this, w, cx| this.append(paths, w, cx));
            }
        })
        .detach();
    }

    #[cfg(windows)]
    pub(super) fn receive(&self, w: &mut Window, cx: &mut Context<Self>) {
        use xfm_platform::{DropEvent, DropFiles, DropKind};
        let Some(handle) = crate::title_bar::native_handle(w) else {
            return;
        };
        let (tx, rx) = async_channel::bounded(4);
        let ready = self.drop_ready.clone();
        // 拖入只接收实际路径, 不执行粘贴或传输. OLE 回调结束后再更新窗口
        let receiver = Box::new(move |_: i32, _: i32, event| {
            ready.get()
                && match event {
                    DropEvent::Hover(DropKind::Paths) => true,
                    DropEvent::Drop(DropFiles::Paths(paths)) => tx.try_send(paths).is_ok(),
                    _ => false,
                }
        });
        if let Err(e) = self.platform.receive_files(handle, receiver) {
            eprintln!("无法注册批量重命名拖放: {e}");
            return;
        }
        cx.spawn_in(w, async move |weak, cx| {
            while let Ok(paths) = rx.recv().await {
                if weak
                    .update_in(cx, |this, w, cx| this.append(paths, w, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_shift_selection_and_group_reordering_follow_visible_rows() {
        let mut picks = Picks::default();
        let mut order = [2, 0, 4, 3, 1];
        picks.select(0, false, false, &order);
        picks.select(4, false, true, &order);
        picks.select(1, true, false, &order);
        assert_eq!(picks.rows, HashSet::from([0, 4, 1]));
        move_rows(&mut order, &picks.rows, true);
        assert_eq!(order, [0, 4, 2, 1, 3]);
        move_rows(&mut order, &picks.rows, false);
        assert_eq!(order, [2, 0, 4, 3, 1]);
        picks.restrict(&[2, 1]);
        assert_eq!(picks.rows, HashSet::from([1]));
    }

    #[test]
    fn removal_reindexes_manual_names_exclusions_and_display_order() {
        let mut paths = vec!["a".into(), "b".into(), "c".into(), "d".into()];
        let mut selection = BatchSelection {
            order: vec![3, 1, 2, 0],
            excluded: [0, 2].into(),
            manual: [(1, "gone".into()), (3, "kept".into())].into(),
        };
        remove(&mut paths, &mut selection, &[0, 1].into());
        assert_eq!(paths, [PathBuf::from("c"), PathBuf::from("d")]);
        assert_eq!(selection.order, [1, 0]);
        assert_eq!(selection.manual, [(1, "kept".into())].into());
        assert_eq!(selection.excluded, [0].into());
    }

    #[test]
    fn appending_preserves_order_and_distinguishes_same_name_in_another_directory() {
        let root = std::env::temp_dir();
        let a = root.join("first").join("x.jpg");
        let b = root.join("second").join("x.jpg");
        let c = root.join("dir");
        assert_eq!(
            unique(
                std::slice::from_ref(&a),
                vec![
                    b.clone(),
                    a.clone(),
                    b.clone(),
                    c.clone(),
                    PathBuf::from("relative")
                ]
            ),
            [b, c]
        );
    }
}
