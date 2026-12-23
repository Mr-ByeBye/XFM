//! 每个弹窗最多抢先查询一个可识别的处理器, 其余项由普通会话优先回传.
//! 两个 STA 的编号互不通用. 快速路径既不复用旧命令, 也不在失败后重放点击.
use super::*;
use xfm_platform::PinnedHandler;

pub(super) const QUICK: u32 = 0x2_0000;
pub(super) fn is_quick(id: u32) -> bool {
    (QUICK..2 * QUICK).contains(&id)
}

pub(super) struct Quick {
    send: mpsc::SyncSender<u32>,
    cancel: Option<Arc<AtomicBool>>,
}

impl Drop for Quick {
    fn drop(&mut self) {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Release);
        }
    }
}

impl Quick {
    pub(super) fn expand(&self, id: u32) -> bool {
        self.send.try_send(id - QUICK).is_ok()
    }
    pub(super) fn invoke(&mut self, id: u32) -> bool {
        if !self.expand(id) {
            return false;
        }
        // 已提交的外部命令继续走宿主的授权握手, 菜单析构不能撤销它.
        self.cancel.take();
        true
    }
}

impl Popup {
    // 完整结果与提前展开交错时, 保留正在使用的有效子菜单. 处理器未能
    // 单独填充的动态菜单由普通会话接管, 旧的子项编号绝不跨会话使用.
    pub(super) fn reconcile_priority(&mut self, w: &Window) {
        let Some(n) = self
            .levels
            .iter()
            .position(|l| is_quick(l.id))
            .and_then(|n| n.checked_sub(1))
        else {
            return;
        };
        let child = self.levels[n + 1].id;
        let selected = self.levels[n].selected;
        let branch = selected.filter(|i| {
            self.rows(self.levels[n].id)
                .get(*i)
                .is_some_and(|r| r.enabled && matches!(r.action, Action::Branch(_)))
        });
        if branch.is_some()
            && self
                .branches
                .get(&child)
                .is_some_and(|rows| rows.iter().any(|r| r.enabled))
        {
            return;
        }
        self.finish_priority();
        if let Some(i) = branch {
            self.select(n, i, true, w);
        }
    }
    pub(in crate::context_menu) fn finish_priority(&mut self) {
        self.quick = None;
        if let Some(n) = self
            .levels
            .iter()
            .position(|l| is_quick(l.id))
            .and_then(|n| n.checked_sub(1))
        {
            self.levels.truncate(n + 1);
            self.hover_task = None;
            self.hover = None;
            self.levels[n].selected = None;
        }
        self.branches.retain(|id, _| !is_quick(*id));
        for row in self.pins_mut() {
            if matches!(row.action,Action::Shell(id)|Action::Branch(id) if is_quick(id)) {
                row.action = Action::Waiting;
                row.enabled = false;
            }
        }
        self.refresh_groups();
    }
}

impl Workspace {
    pub(super) fn start_priority(
        &mut self,
        source: PinnedHandler,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.menus.generation;
        let Some(p) = self.menus.open.as_mut() else {
            return;
        };
        if p.paths.len() > 64 {
            return;
        }
        let (send, choice) = mpsc::sync_channel(12);
        let (tx, rx) = async_channel::bounded(16);
        let cancel = Arc::new(AtomicBool::new(false));
        let bridge = ShellBridge {
            priority: Some(source),
            pins: Vec::new(),
            choice,
            rows: Box::new(move |parent, rows| tx.try_send((parent, rows)).is_ok()),
        };
        p.quick = Some(Quick {
            send,
            cancel: Some(cancel.clone()),
        });
        let req = ShellInteraction {
            bridge: Some(bridge),
            cancel,
            extended: p.extended,
        };
        let (pane, at, hit) = (p.pane, p.at, p.hit.clone());
        if !self.open_shell_menu(pane, at, MenuTarget::Listing(hit.as_ref()), req, w, cx) {
            if let Some(p) = self.menus.open.as_mut() {
                p.finish_priority()
            }
            return;
        }
        cx.spawn_in(w, async move |weak, cx| {
            while let Ok((parent, mut rows)) = rx.recv().await {
                let keep = weak.update_in(cx, |ws, w, cx| {
                    if ws.menus.generation != generation {
                        return false;
                    }
                    let Some(p) = ws.menus.open.as_mut() else {
                        return false;
                    };
                    if p.quick.is_none() {
                        return false;
                    }
                    if parent == 0 {
                        if p.complete {
                            p.finish_priority();
                            return false;
                        }
                        rows.retain(|r| PinnedHandler::for_label(&r.label) == Some(source));
                    }
                    if rows.iter().all(|r| r.label.is_empty()) {
                        if parent == 0 {
                            p.finish_priority();
                            return false;
                        }
                        // 等完整会话确认, 不展示暂时的空菜单.
                        if !p.complete && !p.failed {
                            return true;
                        }
                    }
                    for row in &mut rows {
                        if row.id == 0 || row.id >= QUICK {
                            return false;
                        }
                        row.id += QUICK;
                    }
                    p.receive(
                        if parent == 0 {
                            xfm_platform::EARLY_PINS
                        } else {
                            parent + QUICK
                        },
                        rows,
                    );
                    p.resize(w);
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfm_platform::PinnedHandler::*;

    #[test]
    fn unknown_pins_never_select_a_provider_by_partial_brand_name() {
        assert_eq!(PinnedHandler::for_label("发送到(&N)"), Some(SendTo));
        assert_eq!(
            PinnedHandler::for_label("新建压缩包(Bandizip)..."),
            Some(Bandizip)
        );
        assert_eq!(PinnedHandler::for_label("7-Zip"), Some(SevenZip));
        assert_eq!(PinnedHandler::for_label("WinRAR"), Some(WinRar));
        assert_eq!(PinnedHandler::for_label("MyWinRarTool"), None);
        assert_eq!(PinnedHandler::for_label("创建快捷方式"), None);
    }

    #[test]
    fn leaving_priority_menu_cancels_uncommitted_work_only() {
        for selected in [false, true] {
            let (send, receive) = mpsc::sync_channel(1);
            let flag = Arc::new(AtomicBool::new(false));
            let mut quick = Quick {
                send,
                cancel: Some(flag.clone()),
            };
            assert!(quick.expand(QUICK + 0x10008));
            assert_eq!(receive.recv().unwrap(), 0x10008);
            if selected {
                assert!(quick.invoke(QUICK + 9));
                assert_eq!(receive.recv().unwrap(), 9);
            }
            drop(quick);
            assert_eq!(flag.load(Ordering::Acquire), !selected);
        }
    }

    #[test]
    fn a_full_command_queue_never_disarms_cancellation() {
        let (send, _receive) = mpsc::sync_channel(1);
        let flag = Arc::new(AtomicBool::new(false));
        let mut quick = Quick {
            send,
            cancel: Some(flag.clone()),
        };
        assert!(quick.expand(QUICK + 0x10003));
        assert!(!quick.invoke(QUICK + 1));
        drop(quick);
        assert!(flag.load(Ordering::Acquire));
    }
}
