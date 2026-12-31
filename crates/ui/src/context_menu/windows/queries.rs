//! 每次弹窗只保存本次选区的会话. 不同来源不能交换命令编号, 子菜单按实际展开加载
use super::*;
use std::io::ErrorKind;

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
            if let Some(id) = native::slot(row) {
                // 默认走完整菜单, 仅在用户接近固定入口时尝试独立级联
                self.routes.insert(id, 0);
                continue;
            }
            let Some(label) = row
                .binding
                .as_deref()
                .and_then(|id| id.strip_prefix("branch:"))
            else {
                continue;
            };
            // 普通分支只把显示名称交给宿主. 不用名称中的品牌猜测处理器
            let branch = u16::try_from(index)
                .ok()
                .filter(|_| {
                    direct
                        && root != Some(0)
                        && layout::provider(label).is_none()
                        && xfm_platform::PinnedHandler::for_label(label).is_none()
                        && xfm_platform::registered_menu_name(label)
                })
                .and_then(|i| priority::slot(xfm_platform::PinnedHandler::Registered(i)))
                .unwrap_or(pins::CASCADE + index as u32);
            row.action = Action::Branch(branch);
            row.enabled = true;
            self.routes.insert(branch, 0);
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
        for link in &mut self.shortcuts {
            link.full = None;
        }
        self.inline = false;
        let route = if priority::leaf(route) { 0 } else { route };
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

    fn arrived(
        &mut self,
        route: u32,
        reply: press::Reply,
        cache: &mut std::collections::BTreeMap<String, u64>,
    ) {
        let press::Reply {
            parent,
            items: mut rows,
            in_flight,
        } = reply;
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

            self.issue = None;
        }
        for row in &mut rows {
            row.id += route;
        }
        if priority::leaf(route) {
            if self.routes.get(&ROOT) == Some(&priority::LEAF) {
                self.bind_shortcuts(route, parent, &rows, cache);
                self.receive_leaves(route, parent);
            }
            return;
        }
        if route == 0 && self.routes.get(&ROOT) == Some(&0) {
            self.bind_shortcuts(route, parent, &rows, cache);
        }
        if route == 0 && (parent == 0 || self.native.is_some()) {
            self.receive_native(parent, rows, in_flight);
            return;
        }
        if parent == 0 && self.routes.get(&ROOT) == Some(&route) {
            self.feedback = None;
        }
        self.receive(route + parent, rows, &[]);
        if parent == 0 && is_quick(route) && self.routes.get(&route) == Some(&route) {
            self.routes.remove(&route);
        }
    }

    fn fail_query(&mut self, route: u32, kind: ErrorKind) {
        if route == 0 {
            self.native = None;
        }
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
        // 尚未交付任何命令时才允许回退. 在同一弹窗最多尝试一次定向级联
        if is_quick(route)
            && self.routes.get(&route) == Some(&route)
            && matches!(kind, ErrorKind::Unsupported | ErrorKind::WouldBlock)
        {
            self.routes.insert(route, 0);
            return;
        }
        if kind == ErrorKind::Unsupported && route != 0 && !self.branches.contains_key(&route) {
            // 已屏蔽, 未安装或本次没有可用命令. 不替换成其他软件的同名操作
            self.receive(route, Vec::new(), &[]);
            return;
        }
        self.fold_slow(if priority::leaf(route) {
            priority::LEAF
        } else {
            route
        });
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
                if id == OPEN_WITH {
                    self.branches.entry(id).or_default().extend(retry());
                    continue;
                }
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
        if route == 0
            && let Some(mut local) = self.branches.remove(&SECONDARY)
        {
            local.extend(retry());
            self.branches.insert(0, local);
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
            cx.notify();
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
        while let Ok(reply) = rx.try_recv() {
            p.arrived(route, reply, &mut self.menu_origins);
        }
        if p.routes.get(&ROOT) == Some(&route) {
            // 已固定单项依赖真实返回结果. 给冷启动的扩展一次完整查询机会, 超时仍不重排
            let limit = if p.shortcuts.is_empty() { 650 } else { 1300 };
            p.feedback = Some(cx.spawn_in(w, async move |weak, cx| {
                gpui::Timer::after(std::time::Duration::from_millis(limit)).await;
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
            while let Ok(reply) = rx.recv().await {
                let keep = weak.update_in(cx, |ws, w, cx| {
                    if ws.menus.generation != generation || cancel.load(Ordering::Acquire) {
                        return false;
                    }
                    let Some(p) = ws.menus.open.as_mut() else {
                        return false;
                    };
                    p.arrived(route, reply, &mut ws.menu_origins);
                    if route == 0 && p.native.is_some() && p.issue.is_none() {
                        return true;
                    }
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

    // 只为已固定且尚未发起完整查询的单个本地文件尝试原生级联
    // 定向散项和整组同时存在时仍由原布局统一绑定, 不混用两份命令表
    fn try_cascade(&mut self, target: u32, w: &Window, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.menus.open.as_ref() else {
            return false;
        };
        if !is_quick(target)
            || priority::base(target) != target
            || p.routes.get(&target) != Some(&0)
            || p.requested.contains(&target)
            || p.sessions.contains_key(&target)
            || p.routes.values().any(|&base| base == target)
            || p.sessions.contains_key(&0)
            || p.pending.0.is_some()
            || p.extended
            || p.tree
            || p.drive
            || p.inline
            || p.paths.len() != 1
            || p.hit.as_ref().is_none_or(|e| {
                e.kind != Kind::File
                    || e.symlink
                    || e.details.attributes().is_some_and(|a| a.offline)
            })
            || !self.local_menu_list(p.pane)
        {
            return false;
        }
        let (pane, at, hit) = (p.pane, p.at, p.hit.clone());
        let Some(p) = self.menus.open.as_mut() else {
            return false;
        };
        p.requested.insert(target);
        p.routes.insert(target, target);
        let query = self.query_menu(
            pane,
            at,
            MenuTarget::Listing(hit.as_ref()),
            (false, target, None),
            w,
            cx,
        );
        self.attach_query(query, w, cx);
        true
    }

    pub(super) fn prepare_extensions(&mut self, target: u32, w: &Window, cx: &mut Context<Self>) {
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
                .is_none_or(|e| e.symlink || e.details.attributes().is_some_and(|a| a.offline))
            || self.privacy.active()
            || !w.is_window_active()
            || !self.local_menu_list(p.pane)
            || !p.valid(self)
        {
            return;
        }
        if is_quick(target) {
            self.try_cascade(target, w, cx);
            return;
        }
        let (pane, at, hit) = (p.pane, p.at, p.hit.clone());
        let query = self.query_menu(
            pane,
            at,
            MenuTarget::Listing(hit.as_ref()),
            (false, 0, None),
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
        self.request_menu_rows(id, w, cx);
    }

    pub(super) fn request_menu_rows(&mut self, id: u32, w: &Window, cx: &mut Context<Self>) {
        let Some(p) = self.menus.open.as_ref() else {
            return;
        };
        let id = p.resolved(id);
        let route = p
            .routes
            .get(&id)
            .copied()
            .unwrap_or_else(|| priority::base(id));
        // 提供者占位编号本身不是 Shell 的子菜单命令. 先请求映射的根菜单再解析
        if id < priority::END && id != route && !p.routes.contains_key(&id) {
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
        if is_quick(id) && route == 0 && self.try_cascade(id, w, cx) {
            return;
        }
        // 指针已越过固定入口, 未完成的定向请求让位给同一选区的完整菜单
        if route == 0
            && let Some(p) = self.menus.open.as_mut()
        {
            for (&slot, base) in &mut p.routes {
                if is_quick(slot) && *base == slot {
                    p.sessions.remove(&slot);
                    *base = 0;
                }
            }
        }
        if route == 0
            && let Some(query) = self.menus.open.as_mut().and_then(|p| p.pending.0.take())
        {
            self.attach_query(query, w, cx);
            return;
        }
        let target = drive
            .as_deref()
            .map_or(MenuTarget::Listing(hit.as_ref()), MenuTarget::Drive);
        let query = self.query_menu(pane, at, target, (extended, route, None), w, cx);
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
                if let Some(query) = pressed.queries.iter_mut().find(|q| q.route == route) {
                    query.error = Some(kind)
                }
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
