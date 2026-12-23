//! 状态属于主窗口. 关闭设置后可继续检测, 退出或恢复默认设置时取消独立扫描.
use super::*;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use xfm_core::tr;
use xfm_platform::{MenuFinding, MenuReport};

#[derive(Default)]
pub(crate) struct MenuHealth {
    pub(crate) blocked: BTreeMap<String, String>,
    pub(crate) checked: bool,
    task: Option<Arc<AtomicBool>>,
    report: Option<MenuReport>,
    before: Option<u32>,
    progress: (usize, usize),
    failed: bool,
}
impl MenuHealth {
    pub(crate) fn new(blocked: BTreeMap<String, String>, checked: bool) -> Self {
        let mut state = Self::default();
        state.blocked = blocked;
        state.checked = checked;
        state
    }
    pub(crate) fn recent_slow(&self) -> String {
        let Some(report) = &self.report else {
            return String::new();
        };
        report
            .extensions
            .iter()
            .filter(|e| {
                matches!(e.finding, MenuFinding::Slow | MenuFinding::TimedOut)
                    && !self.blocked.contains_key(&e.id)
            })
            .take(2)
            .map(|e| {
                format!(
                    "\n{}: {} ({})",
                    tr("上次检测"),
                    e.name
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(36)
                        .collect::<String>(),
                    badge(e.finding)
                )
            })
            .collect()
    }
    // 诊断结果只对本次磁盘菜单临时生效. Shift 可重试慢扩展, 仍尊重用户明确屏蔽的项目
    pub(crate) fn drive_filters(&self, extended: bool) -> Vec<String> {
        let mut ids = self.ids();
        if !extended && let Some(report) = &self.report {
            ids.extend(
                report
                    .extensions
                    .iter()
                    .filter(|e| matches!(e.finding, MenuFinding::Slow | MenuFinding::TimedOut))
                    .map(|e| e.id.clone()),
            );
            ids.sort_unstable();
            ids.dedup();
        }
        ids
    }
    pub(crate) fn ids(&self) -> Vec<String> {
        self.blocked.keys().cloned().collect()
    }
    pub(super) fn running(&self) -> bool {
        self.task.is_some()
    }
}
impl Drop for MenuHealth {
    fn drop(&mut self) {
        if let Some(cancel) = &self.task {
            cancel.store(true, Ordering::Release)
        }
    }
}
enum Update {
    Progress(usize, usize),
    Done(std::io::Result<MenuReport>),
}

impl Workspace {
    pub(super) fn reset_menu_health(&mut self) {
        self.menu_health = MenuHealth::default();
        self.menus.reset();
        self.browser.platform.reset_menu_host();
    }
    pub(super) fn block_extension(
        &mut self,
        id: String,
        name: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let h = &mut self.menu_health;
        if h.running() {
            return;
        }
        if let Some(name) = name {
            if !h.report.as_ref().is_some_and(|report| {
                report
                    .extensions
                    .iter()
                    .any(|r| r.id == id && r.name == name)
            }) {
                return;
            }
            h.blocked.insert(id, name);
        } else if h.blocked.remove(&id).is_none() {
            return;
        }
        h.before = h.report.take().and_then(|r| r.warm_ms);
        self.menus.reset();
        self.browser.platform.reset_menu_host();
        self.toggle_diagnosis(w, cx);
    }
    pub(super) fn toggle_diagnosis(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(task) = &self.menu_health.task {
            task.store(true, Ordering::Release);
            return;
        }
        if self.privacy.active() {
            return;
        }
        let h = &mut self.menu_health;
        let blocked = h.ids();
        if h.report.is_some() {
            h.before = None
        }
        h.progress = (0, 0);
        h.failed = false;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker = cancel.clone();
        let platform = self.browser.platform.clone();
        // 每次检测最多 32 个候选. 小进度消息有界, 同一时刻只有一项检测.
        let (tx, rx) = async_channel::bounded(36);
        if std::thread::Builder::new()
            .name("xfm-menu-check".into())
            .spawn(move || {
                let result = platform.diagnose_menu(blocked, &worker, &|at, total| {
                    let _ = tx.try_send(Update::Progress(at, total));
                });
                let _ = tx.try_send(Update::Done(result));
            })
            .is_err()
        {
            h.failed = true;
            return;
        }
        h.task = Some(cancel.clone());
        cx.spawn_in(w, async move |weak, cx| {
            loop {
                let msg = rx.recv().await;
                let keep = weak.update_in(cx, |ws, w, cx| {
                    let h = &mut ws.menu_health;
                    if !h
                        .task
                        .as_ref()
                        .is_some_and(|token| Arc::ptr_eq(token, &cancel))
                    {
                        return false;
                    }
                    if let Ok(Update::Progress(at, total)) = msg {
                        h.progress = (at, total);
                        cx.notify();
                        return true;
                    }
                    h.task = None;
                    if !cancel.load(Ordering::Acquire) {
                        if let Ok(Update::Done(Ok(report))) = msg {
                            h.report = Some(report);
                            h.checked = true;
                            ws.remember(w)
                        } else {
                            h.failed = true
                        }
                    }
                    cx.notify();
                    false
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

fn ms(n: Option<u32>) -> String {
    n.map_or_else(|| "--".to_owned(), |v| format!("{v} ms"))
}
fn badge(f: MenuFinding) -> &'static str {
    match f {
        MenuFinding::Normal => tr("正常"),
        MenuFinding::Cold => tr("首次较慢"),
        MenuFinding::Slow => tr("重复加载慢"),
        MenuFinding::TimedOut => tr("疑似超时"),
        MenuFinding::Failed => tr("疑似加载失败"),
        MenuFinding::Uncertain => tr("待确认"),
    }
}

// 展开命令明细可能改变子树的最小内容宽度. 右侧操作区固定, 文字只在剩余宽度内换行.
fn health_row(
    title: impl Into<SharedString>,
    hint: &'static str,
    p: Palette,
    action: impl IntoElement,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(theme::INSET)
        .p(theme::INSET)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .whitespace_normal()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .child(
                    div()
                        .whitespace_normal()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(hint),
                ),
        )
        .child(div().flex_none().child(action))
}
impl Settings {
    pub(super) fn menu_health(&self, ws: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let h = &ws.menu_health;
        let busy = h.running();
        let mut body = div().flex().flex_col().min_w_0();
        let headline = if busy {
            let (at, total) = h.progress;
            if total == 0 {
                tr("正在准备样本...").to_owned()
            } else {
                format!("{}  {}/{}", tr("正在检测"), at + 1, total)
            }
        } else if h.failed {
            tr("检测失败, 请重试").to_owned()
        } else if let Some(r) = &h.report {
            format!(
                "{}  {}     {}  {}{}",
                tr("首次"),
                ms(r.first_ms),
                tr("再次"),
                ms(r.warm_ms),
                h.before
                    .map_or_else(String::new, |n| format!("    ({} {} ms)", tr("调整前"), n))
            )
        } else {
            tr("检测 Windows 右键扩展").to_owned()
        };
        let hint = if h.report.is_some() {
            tr("显示文件夹菜单的加载时间, 屏蔽仅在 XFM 生效")
        } else {
            tr("使用临时样本, 不执行菜单命令, 同时适用于原生和自绘菜单")
        };
        body = body.child(health_row(
            headline,
            hint,
            p,
            Button::new("inspect-extensions")
                .small()
                .outline()
                .label(if busy {
                    tr("取消")
                } else if h.checked || h.failed {
                    tr("重新检测")
                } else {
                    tr("开始检测")
                })
                .on_click(cx.listener(|this, _, w, cx| {
                    this.catalog.decision = None;
                    this.catalog.detail = None;
                    this.apply(Change::DiagnoseMenu, w, cx)
                })),
        ));
        let note = |text: &'static str| {
            div()
                .px(theme::INSET)
                .pb(theme::INSET)
                .whitespace_normal()
                .text_size(theme::SMALL_TEXT)
                .text_color(p.muted)
                .child(text)
        };
        if busy {
            let (at, total) = h.progress;
            if total > 0 {
                body = body.child(
                    div().h(px(2.)).bg(p.line).child(
                        div()
                            .h_full()
                            .bg(p.accent)
                            .w(gpui::relative((at + 1) as f32 / total as f32)),
                    ),
                )
            }
        }
        let (slow, failed) = ws.browser.platform.menu_incidents();
        if slow > 0 || failed > 0 {
            body = body.child(
                div()
                    .px(theme::INSET)
                    .pb(theme::INSET)
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .child(format!(
                        "{}  {}     {}  {}",
                        tr("本次运行加载超过 1 秒"),
                        slow,
                        tr("读取失败"),
                        failed
                    )),
            );
        }
        if let Some(report) = &h.report {
            if report.incomplete {
                body = body.child(note(tr("部分样本超时或未完成, 无法确认全部扩展")))
            } else if report.extensions.is_empty() {
                body = body.child(note(tr("未发现其他可独立检测的第三方扩展")))
            }
        }
        for (idx, (id, name)) in h.blocked.iter().enumerate() {
            let id = id.clone();
            body = body.child(divider(p)).child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .px(theme::INSET)
                    .py(theme::GAP)
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(
                        div()
                            .text_color(p.muted)
                            .text_size(theme::SMALL_TEXT)
                            .child(tr("已屏蔽")),
                    )
                    .child(
                        Button::new(("unblock-menu", idx))
                            .small()
                            .outline()
                            .label(tr("恢复"))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.catalog.detail = None;
                                this.catalog.decision = None;
                                this.apply(Change::MenuBlock(id.clone(), None), w, cx)
                            })),
                    ),
            );
        }
        let Some(report) = &h.report else { return body };
        for (i, r) in report.extensions.iter().enumerate() {
            let confirm = self.catalog.decision.as_ref() == Some(&r.id);
            let expanded = confirm || self.catalog.detail.as_ref() == Some(&r.id);
            let id = r.id.clone();
            let label = r.name.clone();
            let key = id.clone();
            let color = match r.finding {
                MenuFinding::Normal | MenuFinding::Uncertain => p.muted,
                MenuFinding::Cold => p.accent,
                _ => p.error,
            };
            let impact = r
                .impact_ms
                .map_or_else(String::new, |v| format!("  ~{v} ms"));
            body = body.child(divider(p)).child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .px(theme::INSET)
                    .py(theme::GAP)
                    .child(
                        div()
                            .id(("menu-health-details", i))
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(theme::GAP)
                            .cursor_pointer()
                            .hover(|d| d.text_color(p.accent))
                            .child(icon(if expanded { "down" } else { "forward" }))
                            .child(div().min_w_0().truncate().child(label.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.catalog.decision = None;
                                this.catalog.detail = (!expanded).then(|| key.clone());
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_color(color)
                            .text_size(theme::SMALL_TEXT)
                            .child(format!("{}{impact}", badge(r.finding))),
                    )
                    .child(
                        Button::new(("block-menu", i))
                            .small()
                            .outline()
                            .label(if confirm { tr("取消") } else { tr("屏蔽") })
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.catalog.decision = (!confirm).then(|| id.clone());
                                this.catalog.detail = None;
                                cx.notify();
                            })),
                    ),
            );
            if expanded {
                let text = if r.commands.is_empty() {
                    tr("未能确定受影响命令").to_owned()
                } else {
                    r.commands.join("  |  ")
                };
                body = body.child(
                    div()
                        .px(theme::INSET)
                        .pb(theme::INSET)
                        .flex()
                        .flex_col()
                        .gap(theme::GAP)
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(
                            div()
                                .whitespace_normal()
                                .child(format!("{}  {text}", tr("受影响命令"))),
                        )
                        .child(div().truncate().child(r.id.clone())),
                );
                if confirm {
                    let id = r.id.clone();
                    body = body.child(health_row(
                        tr("屏蔽整个扩展?"),
                        tr("同一扩展的其他命令也可能消失, 包括压缩包粘贴, 可随时恢复"),
                        p,
                        Button::new(("verify-block", i))
                            .small()
                            .primary()
                            .label(tr("确认屏蔽"))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.catalog.decision = None;
                                this.catalog.detail = None;
                                this.apply(
                                    Change::MenuBlock(id.clone(), Some(label.clone())),
                                    w,
                                    cx,
                                )
                            })),
                    ));
                }
            }
        }
        if !report.extensions.is_empty() && self.catalog.decision.is_none() {
            body = body.child(note(tr(
                "展开查看受影响命令, 估算值为样本中排除该扩展后的最大耗时差",
            )))
        }
        body
    }
}

#[cfg(test)]
mod drive_tests {
    use super::*;

    #[test]
    fn drive_filter_respects_explicit_blocks_and_only_skips_confirmed_delays() {
        let mut health = MenuHealth::new(BTreeMap::from([("blocked".into(), "name".into())]), true);
        let mut report = MenuReport::default();
        for (id, finding) in [
            ("slow", MenuFinding::Slow),
            ("timeout", MenuFinding::TimedOut),
            ("cold", MenuFinding::Cold),
            ("unknown", MenuFinding::Uncertain),
            ("blocked", MenuFinding::Slow),
        ] {
            report.extensions.push(xfm_platform::MenuExtension {
                id: id.into(),
                name: id.into(),
                commands: vec![],
                finding,
                impact_ms: None,
            });
        }
        health.report = Some(report);
        assert_eq!(health.drive_filters(false), ["blocked", "slow", "timeout"]);
        assert_eq!(health.drive_filters(true), ["blocked"]);
        assert_eq!(health.ids(), ["blocked"]);
    }
}
