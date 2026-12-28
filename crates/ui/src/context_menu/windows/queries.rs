//! 每次弹窗只保存本次选区的会话. 不同来源不能交换命令编号, 子菜单按实际展开加载
use super::*;
use std::io::ErrorKind;
use xfm_platform::ShellRow;

impl Popup {
    pub(super) fn configure_routes(&mut self, root: Option<u32>, direct: bool) {
        if let Some(route) = root {
            self.routes.insert(ROOT, route);
        }
        for group in pins::GROUP..pins::GROUP + self.group_count {
            if let Some(route) = priority::plan(
                self.rows(group).iter().filter_map(|r| r.binding.as_deref()),
                direct,
                layout::PinScope::new(self.drive, self.paths.is_empty()),
            ) {
                // 已请求完整菜单时复用同一份结果
                self.routes
                    .insert(group, if root == Some(0) { 0 } else { route });
            }
        }
        for (index, row) in self.root.iter_mut().enumerate() {
            let Some(label) = row
                .binding
                .as_deref()
                .and_then(|id| id.strip_prefix("branch:"))
            else {
                continue;
            };
            let branch = pins::CASCADE + index as u32;
            let handler = xfm_platform::PinnedHandler::for_label(label)
                .filter(|_| direct && root != Some(0))
                .and_then(priority::slot)
                .unwrap_or(0);
            row.action = Action::Branch(branch);
            row.enabled = true;
            self.routes.insert(branch, handler);
        }
        self.refresh_groups();
    }

    pub(super) fn dispatch(&self, id: u32) -> bool {
        self.sessions
            .get(&priority::base(id))
            .is_some_and(|q| q.dispatch(id))
    }

    pub(super) fn resolved(&self, id: u32) -> u32 {
        self.redirects.get(&id).copied().unwrap_or(id)
    }
    pub(super) fn waiting(&self, id: u32) -> bool {
        let id = self.resolved(id);
        self.routes.contains_key(&id) || (id < priority::END && !self.branches.contains_key(&id))
    }

    // 超过等待上限时, 将尚未返回的动态项保留在子菜单内, 不再改写首层
    fn fold_slow(&mut self, route: u32) {
        if self.routes.get(&ROOT) != Some(&route) {
            return;
        }
        self.routes.remove(&ROOT);
        self.inline = false;
        if !self
            .root
            .iter()
            .any(|r| matches!(r.action, Action::Branch(id) if id==route))
        {
            let label = priority::source(route)
                .and_then(layout::source_id)
                .unwrap_or("more");
            let mut row = Row::new(layout::title(label), Action::Branch(route));
            row.icon = "menu-windows";
            let index = self
                .root
                .iter()
                .position(|r| matches!(r.action, Action::Waiting))
                .unwrap_or(self.root.len());
            self.root.insert(index, row);
        }
    }

    fn arrived(&mut self, route: u32, parent: u32, mut rows: Vec<ShellRow>) {
        if parent == xfm_platform::SHELL_READING {
            self.fold_slow(route);
            self.issue = Some(tr("Windows 菜单加载较慢, 部分扩展可能未响应"));
            return;
        }
        if parent >= QUICK
            || rows
                .iter()
                .any(|r| r.id >= QUICK || (!r.label.is_empty() && r.id == 0))
        {
            self.fail_query(route, ErrorKind::InvalidData);
            return;
        }
        if parent == 0 {
            if let Some(session) = self.sessions.get_mut(&route) {
                session.ready = true;
            }
            if self.routes.get(&ROOT) == Some(&route) {
                self.feedback = None;
            }
            self.issue = None;
        }
        for row in &mut rows {
            row.id += route;
        }
        self.receive(route + parent, rows);
    }

    fn fail_query(&mut self, route: u32, kind: ErrorKind) {
        let message = match kind {
            ErrorKind::TimedOut => tr("读取扩展超时, 点击重试"),
            ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset => {
                tr("菜单进程已断开, 点击重试")
            }
            _ => tr("无法读取扩展, 点击重试"),
        };
        if let Some(session) = self.sessions.remove(&route) {
            session.cancel.store(true, Ordering::Release);
        }
        if kind == ErrorKind::Unsupported && route != 0 && !self.branches.contains_key(&route) {
            // 已屏蔽, 未安装或本次没有可用命令. 不替换成其他软件的同名操作
            self.receive(route, Vec::new());
            return;
        }
        self.fold_slow(route);
        let affected = |action: Action| matches!(action, Action::Shell(id)|Action::Branch(id) if id>route && id<route+QUICK);
        // 已展示的行只失效, 从不让另一条命令替换它
        for row in self
            .root
            .iter_mut()
            .chain(self.branches.values_mut().flatten())
        {
            if affected(row.action) {
                row.enabled = false;
            }
        }
        let retry = || vec![Row::new(message, Action::Retry)];
        for (&id, &base) in &self.routes {
            if base == route {
                self.branches.insert(id, retry());
            }
        }
        self.routes.retain(|_, r| *r != route);
        for id in self
            .requested
            .iter()
            .copied()
            .filter(|id| priority::base(*id) == route)
        {
            self.branches.entry(id).or_insert_with(retry);
        }
        self.branches.entry(route).or_insert_with(retry);
        self.issue = Some(if kind == ErrorKind::TimedOut {
            tr("Windows 菜单加载超时, 部分扩展可能未响应")
        } else {
            tr("无法读取 Windows 菜单扩展")
        });
    }
}

impl Workspace {
    pub(super) fn attach_query(&mut self, query: press::Query, w: &Window, cx: &mut Context<Self>) {
        let generation = self.menus.generation;
        let press::Query {
            route,
            send,
            rx,
            cancel,
            error,
        } = query;
        let Some(p) = self.menus.open.as_mut() else {
            cancel.store(true, Ordering::Release);
            return;
        };
        if let Some(kind) = error {
            p.fail_query(route, kind);
            return;
        }
        p.sessions.insert(
            route,
            priority::Session {
                send,
                cancel: cancel.clone(),
                ready: false,
            },
        );
        while let Ok((parent, items)) = rx.try_recv() {
            p.arrived(route, parent, items);
        }
        if p.routes.get(&ROOT) == Some(&route) {
            p.feedback = Some(cx.spawn_in(w, async move |weak, cx| {
                gpui::Timer::after(std::time::Duration::from_millis(650)).await;
                let _ = weak.update(cx, |ws, cx| {
                    if ws.menus.generation == generation
                        && let Some(p) = ws.menus.open.as_mut()
                    {
                        p.fold_slow(route);
                        cx.notify();
                    }
                });
            }));
        }
        cx.spawn_in(w, async move |weak, cx| {
            while let Ok((parent, items)) = rx.recv().await {
                let keep = weak.update_in(cx, |ws, w, cx| {
                    if ws.menus.generation != generation || cancel.load(Ordering::Acquire) {
                        return false;
                    }
                    let Some(p) = ws.menus.open.as_mut() else {
                        return false;
                    };
                    p.arrived(route, parent, items);
                    if p.keyboard
                        && let Some(n) = p.levels.len().checked_sub(1)
                        && n > 0
                        && p.levels[n].selected.is_none()
                        && !p.waiting(p.levels[n].id)
                    {
                        p.step(n, "home", w);
                    }
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn prepare_extensions(&mut self, w: &Window, cx: &mut Context<Self>) {
        let Some(p) = self.menus.open.as_ref() else {
            return;
        };
        if p.pending.0.is_some()
            || p.sessions.contains_key(&0)
            || !p.waiting(0)
            || p.extended
            || p.drive
            || p.tree
            || p.keyboard
            || p.edit.is_some()
            || p.paths.len() != 1
            || p.hit
                .as_ref()
                .is_none_or(|e| e.symlink || e.details.attributes.is_some_and(|a| a.offline))
            || self.privacy.active()
            || !w.is_window_active()
            || !self.local_menu_list(p.pane)
            || !p.valid(self)
        {
            return;
        }
        let (pane, at, hit) = (p.pane, p.at, p.hit.clone());
        let query = self.query_menu(
            pane,
            at,
            MenuTarget::Listing(hit.as_ref()),
            (false, 0),
            w,
            cx,
        );
        if let Some(p) = self.menus.open.as_mut() {
            p.pending.0 = Some(query);
        } else {
            query.cancel.store(true, Ordering::Release);
        }
    }

    // 仅由已经打开的层接收命令, 展开时再次校验选区
    pub(super) fn request_branch(&mut self, w: &Window, cx: &mut Context<Self>) {
        let Some(p) = self.menus.open.as_ref() else {
            return;
        };
        let Some(id) = p.levels.last().map(|l| l.id) else {
            return;
        };
        if id == ROOT || !p.waiting(id) {
            return;
        }
        let id = p.resolved(id);
        let route = p
            .routes
            .get(&id)
            .copied()
            .unwrap_or_else(|| priority::base(id));
        if id < priority::END && id != route {
            let Some(p) = self.menus.open.as_mut() else {
                return;
            };
            if p.requested.insert(id) && !p.dispatch(id) {
                p.branches.insert(
                    id,
                    vec![Row::new(tr("无法读取扩展, 点击重试"), Action::Retry)],
                );
            }
            return;
        }
        if p.sessions.contains_key(&route) {
            return;
        }
        if !p.valid(self) || self.privacy.active() {
            self.menus.reset();
            return;
        }
        let (pane, at, hit, extended) = (p.pane, p.at, p.hit.clone(), p.extended);
        let drive = p.drive.then(|| p.paths[0].clone());
        if route == 0
            && let Some(query) = self.menus.open.as_mut().and_then(|p| p.pending.0.take())
        {
            self.attach_query(query, w, cx);
            return;
        }
        let target = drive
            .as_deref()
            .map_or(MenuTarget::Listing(hit.as_ref()), MenuTarget::Drive);
        let query = self.query_menu(pane, at, target, (extended, route), w, cx);
        self.attach_query(query, w, cx);
    }

    pub(in crate::context_menu) fn menu_error(
        &mut self,
        route: Option<u32>,
        kind: ErrorKind,
        cx: &mut Context<Self>,
    ) {
        if let Some(route) = route {
            if let Some(pressed) = self.menus.press.as_mut() {
                pressed.query.error = Some(kind);
                return;
            }
            if let Some(p) = self.menus.open.as_mut() {
                if route == 0
                    && let Some(query) = &mut p.pending.0
                {
                    query.error = Some(kind);
                    return;
                }
                p.fail_query(route, kind);
                cx.notify();
                return;
            }
        }
        self.shell_menu_feedback(
            if kind == ErrorKind::TimedOut {
                tr("Windows 菜单加载超时, 请重试")
            } else {
                tr("Windows 右键菜单不可用")
            },
            cx,
        )
    }
}
