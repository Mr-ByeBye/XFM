//! 只在当前连接内保留有限的导航历史. 返回首页即释放连接和凭据.
use super::*;
use gpui_component::menu::PopupMenuItem;
use gpui_component::tooltip::Tooltip;

#[derive(Clone)]
enum Target {
    Prefix(String),
}

#[derive(Default)]
pub(super) struct Trail {
    back: VecDeque<Target>,
    forward: VecDeque<Target>,
}

impl Trail {
    fn push(&mut self, from: Target) {
        self.forward.clear();
        if self.back.len() == 64 {
            self.back.pop_front();
        }
        self.back.push_back(from);
    }

    fn step(&mut self, from: Target, forward: bool) -> Option<Target> {
        let (src, dst) = if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        let to = src.pop_back()?;
        dst.push_back(from);
        Some(to)
    }
}

impl Page {
    pub(crate) fn is_child(&self) -> bool {
        self.bucket.is_some() || !matches!(self.source, Source::Home)
    }

    pub(crate) fn can_forward(&self) -> bool {
        !self.trail.forward.is_empty()
    }

    fn current(&self) -> Option<Target> {
        if let Some(b) = &self.bucket {
            let p = b.connection.profile();
            if b.connection.multi_bucket() && !b.connection.is_bucket_list() {
                return Some(Target::Prefix(format!("{}/{}", p.bucket, b.prefix)));
            }
            return Some(Target::Prefix(b.prefix.clone()));
        }
        None
    }

    fn parent(&self) -> Option<Target> {
        if let Some(b) = &self.bucket {
            if b.connection.multi_bucket() {
                return self.ancestor(1);
            }
            return b.parent().map(Target::Prefix);
        }
        None
    }

    // 固定前缀和用户填写的 WebDAV/SFTP 起始地址作为一个根节点, 不能越级.
    fn crumbs(&self, profiles: &[xfm_core::BucketProfile]) -> Vec<String> {
        if let Some(b) = &self.bucket {
            let p = b.connection.profile();
            let login = b.display_profile(profiles);
            let root = if b.connection.is_files()
                || b.connection.multi_bucket()
                || login.label != p.bucket
            {
                login.label.clone()
            } else {
                let service = if p.r2 { "R2" } else { "S3" };
                format!(
                    "{service} / {}{}",
                    p.bucket,
                    if p.prefix.is_empty() {
                        String::new()
                    } else {
                        format!("/{}", p.prefix.trim_end_matches('/'))
                    }
                )
            };
            let mut names = vec![root];
            if b.connection.multi_bucket() && !p.bucket.is_empty() {
                names.push(p.bucket.clone());
            }
            if let Some(relative) = b.prefix.strip_prefix(&p.prefix) {
                names.extend(relative.split_terminator('/').map(str::to_owned));
            }
            return names;
        }

        match &self.source {
            Source::Home => Vec::new(),
            Source::Server(host) if cfg!(target_os = "macos") => vec![format!("smb://{host}")],
            Source::Server(host) => vec![format!(r"\\{host}")],
            Source::Cache(path) => vec![format!("{} - {}", tr("离线清单 (只读)"), path.display())],
        }
    }

    pub(crate) fn tab_name(&self, profiles: &[xfm_core::BucketProfile]) -> Option<String> {
        if let Some(panel) = &self.bucket {
            let connection = &panel.connection;
            let profile = connection.profile();
            // 只显示连接根以下的最后一级, 不泄露固定前缀或完整服务地址
            if let Some(name) = panel
                .prefix
                .strip_prefix(&profile.prefix)
                .and_then(|relative| relative.rsplit('/').find(|part| !part.is_empty()))
            {
                return Some(name.to_owned());
            }
            if connection.multi_bucket() && !profile.bucket.is_empty() {
                return Some(profile.bucket.clone());
            }
            let label = &panel.display_profile(profiles).label;
            return Some(if label.is_empty() {
                profile.bucket.clone()
            } else {
                label.clone()
            })
            .filter(|name| !name.is_empty());
        }
        match &self.source {
            Source::Home => None,
            Source::Server(host) => Some(host.clone()),
            Source::Cache(path) => Some(format!(
                "{} - {}",
                tr("离线清单 (只读)"),
                crate::tab::path_title(path)
            )),
        }
    }

    pub(crate) fn caption(&self, profiles: &[xfm_core::BucketProfile]) -> String {
        let mut title = tr("网络位置").to_owned();
        for part in self.crumbs(profiles) {
            title.push_str(" > ");
            title.push_str(&part);
        }
        title
    }

    fn ancestor(&self, levels: usize) -> Option<Target> {
        match self.current()? {
            Target::Prefix(mut path) => {
                let base = &self.bucket.as_ref()?.connection.profile().prefix;
                for _ in 0..levels {
                    let parent = path.strip_suffix('/')?.rfind('/').map_or(0, |n| n + 1);
                    if parent < base.len() {
                        return None;
                    }
                    path.truncate(parent);
                }
                Some(Target::Prefix(path))
            }
        }
    }
}

impl Workspace {
    fn follow_network(&mut self, id: PaneId, to: Target, record: bool, cx: &mut Context<Self>) {
        if self.privacy.active() || !xfm_core::is_network(self.pane(id).tab().path()) {
            return;
        }
        let page = &mut self.panes[id.index()].tab_mut().network;
        if record && let Some(from) = page.current() {
            page.trail.push(from);
        }
        let trail = std::mem::take(&mut page.trail);
        match to {
            Target::Prefix(prefix) => {
                let Some(b) = &page.bucket else { return };
                let (conn, prefix) = if b.connection.multi_bucket() {
                    let (name, relative) = prefix.split_once('/').unwrap_or(("", ""));
                    let Ok(conn) = b.connection.at_bucket(name) else {
                        return;
                    };
                    (conn, relative.to_owned())
                } else {
                    (b.connection.clone(), prefix)
                };
                self.list_bucket(id, conn, prefix, false, cx);
            }
        }
        self.panes[id.index()].tab_mut().network.trail = trail;
    }

    pub(super) fn enter_prefix(&mut self, id: PaneId, path: String, cx: &mut Context<Self>) {
        let Some(b) = &self.pane(id).tab().network.bucket else {
            return;
        };
        let path = if b.connection.multi_bucket() && !b.connection.is_bucket_list() {
            format!("{}/{}", b.connection.profile().bucket, path)
        } else {
            path
        };
        self.follow_network(id, Target::Prefix(path), true, cx)
    }

    pub(super) fn reload_network_child(&mut self, id: PaneId, cx: &mut Context<Self>) -> bool {
        let page = &self.pane(id).tab().network;
        let Some(target) = page.current() else {
            return false;
        };
        if !page.bucket.as_ref().is_some_and(|p| p.loading.is_some()) {
            self.follow_network(id, target, false, cx);
        }
        true
    }

    fn disconnect_network(&mut self, id: PaneId, cx: &mut Context<Self>) {
        self.panes[id.index()].tab_mut().network = Page::default();
        cx.notify()
    }

    pub(crate) fn network_step(
        &mut self,
        id: PaneId,
        forward: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let tab = self.pane(id).tab();
        if !xfm_core::is_network(tab.path()) || !tab.network.is_child() {
            return false;
        }
        if self.privacy.active() {
            return true;
        }
        self.activate_pane(id, w, cx);
        self.pane(id).list_focus.focus(w);
        let page = &mut self.panes[id.index()].tab_mut().network;
        if let Some(from) = page.current()
            && let Some(to) = page.trail.step(from, forward)
        {
            self.follow_network(id, to, false, cx);
        } else if !forward {
            self.disconnect_network(id, cx);
        }
        true
    }

    pub(crate) fn network_up(&mut self, id: PaneId, cx: &mut Context<Self>) -> bool {
        let tab = self.pane(id).tab();
        if !xfm_core::is_network(tab.path()) {
            return false;
        }
        if self.privacy.active() {
            return true;
        }
        if let Some(to) = tab.network.parent() {
            self.follow_network(id, to, true, cx);
        } else if tab.network.is_child() {
            self.disconnect_network(id, cx);
        }
        true
    }

    fn select_crumb(
        &mut self,
        id: PaneId,
        serial: usize,
        levels: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.pane(id).tab();
        if self.privacy.active() || tab.id != serial || !xfm_core::is_network(tab.path()) {
            return;
        }
        self.activate_pane(id, w, cx);
        self.pane(id).list_focus.focus(w);
        if let Some(n) = levels {
            if n > 0
                && let Some(to) = self.pane(id).tab().network.ancestor(n)
            {
                self.follow_network(id, to, true, cx);
            }
        } else if self.pane(id).tab().network.is_child() {
            self.disconnect_network(id, cx);
        }
    }

    pub(crate) fn network_path_bar(
        &self,
        id: PaneId,
        bar: Div,
        width: f32,
        cx: &Context<Self>,
    ) -> Div {
        let tab = self.pane(id).tab();
        let page = &tab.network;
        let serial = tab.id;
        let p = self.palette;
        let names = page.crumbs(&self.desktop.bucket_profiles);
        let n = names.len();
        let short = width < 240. && n > 0;
        let mut row = div()
            .flex()
            .min_w_0()
            .items_center()
            .overflow_hidden()
            .child(
                Button::new(("network-root", id.index()))
                    .ghost()
                    .compact()
                    .xsmall()
                    .child(icon("database").size(px(14.)))
                    .when(!short, |d| d.child(tr("网络位置")))
                    .tooltip(tr("网络位置"))
                    .on_click(
                        cx.listener(move |ws, _, w, cx| ws.select_crumb(id, serial, None, w, cx)),
                    ),
            );
        let available = width - if short { 48. } else { 99. };
        let start = first_visible(&names, available);
        if start > 0 {
            let owner = cx.weak_entity();
            let hidden = names[..start].to_vec();
            row = row.child(
                tool(("network-parents", id.index()), "down", None)
                    .xsmall()
                    .dropdown_menu(move |menu, _, _| {
                        hidden.iter().enumerate().fold(menu, |menu, (i, label)| {
                            let owner = owner.clone();
                            menu.item(PopupMenuItem::new(label.clone()).on_click(
                                move |_, w, cx| {
                                    let _ = owner.update(cx, |ws, cx| {
                                        ws.select_crumb(id, serial, Some(n - 1 - i), w, cx)
                                    });
                                },
                            ))
                        })
                    }),
            );
        }
        for (i, name) in names.into_iter().enumerate().skip(start) {
            let tip = name.clone();
            row = row
                .child(icon("chevron").size(px(11.)).text_color(p.muted))
                .child(
                    div()
                        .id(("network-path", i))
                        .min_w_0()
                        .px_1()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .hover(move |d| d.bg(p.hover))
                        .when(i + 1 == n, |d| d.text_color(p.accent))
                        .child(div().truncate().child(name))
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .on_click(cx.listener(move |ws, _, w, cx| {
                            ws.select_crumb(id, serial, Some(n - 1 - i), w, cx)
                        })),
                );
        }
        bar.child(row).child(
            div()
                .id(("network-edit", id.index()))
                .flex_1()
                .min_w(px(14.))
                .h_full()
                .cursor_text()
                .on_click(cx.listener(move |ws, _, w, cx| ws.edit_address(id, w, cx))),
        )
    }
}

fn first_visible(names: &[String], mut width: f32) -> usize {
    let mut i = names.len();
    for label in names.iter().rev() {
        width -= 25.
            + label
                .chars()
                .map(|c| if c.is_ascii() { 7.5 } else { 14. })
                .sum::<f32>();
        if width < 0. && i < names.len() {
            break;
        }
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bucket_history_keeps_names_out_of_object_prefixes() {
        use xfm_filesystem::remote::object::Connection;
        let root = Connection::new(
            xfm_core::BucketProfile {
                endpoint: "https://store.example.org".into(),
                label: "storage".into(),
                region: "auto".into(),
                ..Default::default()
            },
            "test".into(),
            "test".into(),
            String::new(),
        )
        .unwrap();
        let mut page = bucket::test_page(root.clone(), Default::default());
        assert!(page.parent().is_none());
        assert_eq!(page.crumbs(&[]), ["storage"]);
        assert_eq!(Page::default().tab_name(&[]), None);
        assert_eq!(page.tab_name(&[]).as_deref(), Some("storage"));
        page.bucket.as_mut().unwrap().connection = root.at_bucket("webbak").unwrap();
        assert_eq!(page.tab_name(&[]).as_deref(), Some("webbak"));
        assert_eq!(page.sidebar_connection(), Some(root.profile().id.as_str()));
        page.bucket.as_mut().unwrap().prefix = "1/20250605/".into();
        assert_eq!(page.tab_name(&[]).as_deref(), Some("20250605"));
        page.bucket.as_mut().unwrap().prefix.clear();
        page.bucket.as_mut().unwrap().connection = root.at_bucket("photos").unwrap();
        assert!(matches!(page.parent(),Some(Target::Prefix(p)) if p.is_empty()));
        page.bucket.as_mut().unwrap().prefix = "2026/".into();
        assert_eq!(page.crumbs(&[]), ["storage", "photos", "2026"]);
        let mut saved = root.profile().clone();
        saved.label = "My R2".into();
        assert_eq!(page.tab_name(&[]).as_deref(), Some("2026"));
        assert_eq!(
            page.crumbs(std::slice::from_ref(&saved)),
            ["My R2", "photos", "2026"]
        );
        assert_eq!(
            page.caption(&[saved]),
            format!("{} > My R2 > photos > 2026", tr("网络位置"))
        );
        assert!(matches!(page.current(),Some(Target::Prefix(p)) if p=="photos/2026/"));
        assert!(matches!(page.parent(),Some(Target::Prefix(p)) if p=="photos/"));
        assert!(matches!(page.ancestor(2),Some(Target::Prefix(p)) if p.is_empty()));
    }
    #[test]
    fn file_services_follow_connection_names_without_exposing_start_paths() {
        use xfm_filesystem::remote::{Location, object::Connection};
        for (address, label) in [
            ("https://dav.example.org/dav/", "坚果云"),
            ("sftp://ssh.example.org:2222/private/", "VPS"),
        ] {
            let loc = Location::parse(address, "test", String::new()).unwrap();
            let c = Connection::named_files(loc, label, false).unwrap();
            let mut saved = c.profile().clone();
            let mut page = bucket::test_page(c, Default::default());
            assert_eq!(page.crumbs(&[]), [label]);
            assert!(page.parent().is_none());
            saved.label = "Work".into();
            let profiles = std::slice::from_ref(&saved);
            assert_eq!(page.tab_name(profiles).as_deref(), Some("Work"));
            page.bucket.as_mut().unwrap().prefix = "docs/2026/".into();
            assert_eq!(page.crumbs(profiles), ["Work", "docs", "2026"]);
            assert_eq!(
                page.caption(profiles),
                format!("{} > Work > docs > 2026", tr("网络位置"))
            );
            assert!(matches!(page.ancestor(2), Some(Target::Prefix(p)) if p.is_empty()));
            assert_eq!(
                page.bucket.as_ref().unwrap().connection.profile().endpoint,
                address
            );
        }
    }
    #[test]
    fn custom_single_bucket_name_keeps_fixed_prefix_as_root() {
        let c = xfm_filesystem::remote::object::Connection::new(
            xfm_core::BucketProfile {
                endpoint: "https://store.example.org".into(),
                region: "auto".into(),
                bucket: "photos".into(),
                prefix: "private/".into(),
                label: "Album".into(),
                ..Default::default()
            },
            "test".into(),
            "test".into(),
            String::new(),
        )
        .unwrap();
        let mut saved = c.profile().clone();
        let mut page = bucket::test_page(c, Default::default());
        page.bucket.as_mut().unwrap().prefix = "private/".into();
        assert!(page.parent().is_none());
        assert_eq!(page.crumbs(&[]), ["Album"]);
        saved.label = "Family".into();
        assert_eq!(
            page.tab_name(std::slice::from_ref(&saved)).as_deref(),
            Some("Family")
        );
        page.bucket.as_mut().unwrap().prefix = "private/2026/".into();
        assert_eq!(page.crumbs(&[saved]), ["Family", "2026"]);
        assert!(matches!(page.parent(),Some(Target::Prefix(p)) if p=="private/"));
    }
    #[test]
    fn path_collapses_from_the_left_and_keeps_leaf() {
        let path = vec!["bucket".into(), "目录".into(), "leaf".into()];
        assert_eq!(first_visible(&path, 10.), 2);
        assert_eq!(first_visible(&path, 136.), 1);
        assert_eq!(first_visible(&path, 480.), 0);
        assert_eq!(first_visible(&[], 20.), 0);
    }
    #[test]
    fn bounded_history_forgets_forward_after_a_new_branch() {
        let mut trail = Trail::default();
        let target = |n: usize| Target::Prefix(format!("p{n}/"));
        for i in 0..90 {
            trail.push(target(i));
        }
        assert_eq!(trail.back.len(), 64);
        assert!(matches!(trail.step(target(90),false),Some(Target::Prefix(s)) if s=="p89/"));
        assert!(matches!(trail.step(target(89),true),Some(Target::Prefix(s)) if s=="p90/"));
        trail.step(target(90), false);
        trail.push(target(89));
        assert!(trail.forward.is_empty());
    }
}
