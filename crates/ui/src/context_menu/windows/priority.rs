//! 菜单只在右键按下或实际展开时查询. 编号只在本次弹窗对应的宿主中有效
use super::*;
use xfm_platform::PinnedHandler;

pub(super) const QUICK: u32 = 0x2_0000;
const REGISTERED: u32 = 4;
pub(super) const LEAF: u32 = QUICK * (REGISTERED + layout::LIMIT as u32);
pub(super) const SOURCES: usize = 3;
pub(super) const END: u32 = LEAF + QUICK * SOURCES as u32;

pub(super) fn leaf(id: u32) -> bool {
    (LEAF..END).contains(&id)
}

pub(super) fn is_quick(id: u32) -> bool {
    (QUICK..END).contains(&id)
}
pub(super) fn base(id: u32) -> u32 {
    id / QUICK * QUICK
}
pub(super) fn source(base: u32) -> Option<PinnedHandler> {
    match base / QUICK {
        1 => Some(PinnedHandler::Bandizip),
        2 => Some(PinnedHandler::SevenZip),
        3 => Some(PinnedHandler::WinRar),
        n if n >= REGISTERED && base < LEAF => {
            Some(PinnedHandler::Registered((n - REGISTERED) as u16))
        }
        _ => None,
    }
}
pub(super) fn slot(source: PinnedHandler) -> Option<u32> {
    match source {
        PinnedHandler::Bandizip => Some(QUICK),
        PinnedHandler::SevenZip => Some(2 * QUICK),
        PinnedHandler::WinRar => Some(3 * QUICK),
        PinnedHandler::Registered(index) if usize::from(index) < layout::LIMIT => {
            Some((REGISTERED + u32::from(index)) * QUICK)
        }
        PinnedHandler::Registered(_) | PinnedHandler::SendTo => None,
    }
}

// 仅使用同一层明确固定的提供者作为候选. 模板本身不含软件名称,
// 混合来源, 未知来源和单独的模板都交给 Shell 做一次完整查询
pub(super) fn plan<'a>(
    ids: impl Iterator<Item = &'a str>,
    direct: bool,
    scope: layout::PinScope,
) -> Option<u32> {
    let mut route = None;
    let mut template = false;
    for id in ids {
        if id == "win:inline" {
            return Some(0);
        }
        let Some(name) = id.strip_prefix("ext:") else {
            continue;
        };
        if !matches!(scope.action(id), Some(Action::Waiting)) {
            continue;
        }
        if !direct {
            return Some(0);
        }
        if xfm_platform::archive_template(name).is_some() {
            template = true;
            continue;
        }
        let Some(handler) = PinnedHandler::for_label(name).and_then(slot) else {
            return Some(0);
        };
        if route.is_some_and(|r| r != handler) {
            return Some(0);
        }
        route = Some(handler);
    }
    route.or(template.then_some(0))
}

pub(super) struct Session {
    pub send: mpsc::SyncSender<u32>,
    pub cancel: Arc<AtomicBool>,
    pub ready: bool,
}
impl Drop for Session {
    fn drop(&mut self) {
        // 已返回的会话断开命令通道即可, 允许监督线程短暂复用空闲宿主
        if !self.ready {
            self.cancel.store(true, Ordering::Release);
        }
    }
}

impl Session {
    pub(super) fn dispatch(&self, id: u32) -> bool {
        let raw = id % QUICK;
        raw != 0 && self.ready && self.send.try_send(raw).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfm_platform::PinnedHandler::*;
    #[test]
    fn named_cascades_have_distinct_bounded_sessions() {
        for n in [0, 1, layout::LIMIT as u16 - 1] {
            let route = slot(Registered(n)).unwrap();
            assert!(route > slot(WinRar).unwrap() && route + QUICK <= END);
            assert_eq!(source(route), Some(Registered(n)));
            assert_eq!(base(route + 0x10003), route);
        }
        assert_eq!(source(END), None);
        assert!(leaf(LEAF) && leaf(END - 1) && !leaf(END) && !leaf(LEAF - 1));
        assert_eq!(source(LEAF), None);
        assert_eq!(slot(Registered(u16::MAX)), None);
    }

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
    fn redundant_windows_pins_never_start_or_widen_a_selection_query() {
        let plan =
            |ids: &[&str]| super::plan(ids.iter().copied(), true, layout::PinScope::Selection);
        let props = format!("ext:{}(&R)", layout::title("properties"));
        let copy = format!("ext:{}", layout::title("copy"));
        assert_eq!(plan(&["more", &props, "properties"]), None);
        assert_eq!(plan(&[&copy, &props, "ext:7-Zip"]), slot(SevenZip));
        assert_eq!(plan(&[&props, "ext:Other"]), Some(0));
        assert_eq!(plan(&[&props, "win:inline"]), Some(0));
        for scope in [layout::PinScope::Drive, layout::PinScope::Background] {
            assert_eq!(
                super::plan([props.as_str()].into_iter(), false, scope),
                None
            );
        }
        assert_eq!(
            super::plan([copy.as_str()].into_iter(), false, layout::PinScope::Drive),
            Some(0)
        );
    }

    #[test]
    fn plans_only_query_visible_sources() {
        let plan =
            |ids: &[&str]| super::plan(ids.iter().copied(), true, layout::PinScope::Selection);
        assert_eq!(plan(&["open", "source:7zip", "more", "native"]), None);
        assert_eq!(plan(&["win:inline"]), Some(0));
        assert_eq!(plan(&["ext:Other"]), Some(0));
        assert_eq!(plan(&["ext:7-Zip", "ext:WinRAR"]), Some(0));
        assert_eq!(plan(&["ext:发送到"]), Some(0));
        let zip = "ext:压缩为\"文件名.zip\"";
        assert_eq!(plan(&[zip]), Some(0));
        for (name, handler) in [
            ("ext:Bandizip", Bandizip),
            ("ext:7-Zip", SevenZip),
            ("ext:WinRAR", WinRar),
        ] {
            assert_eq!(plan(&[zip, name, name]), slot(handler));
            assert_eq!(
                super::plan([name].into_iter(), false, layout::PinScope::Selection),
                Some(0)
            );
            assert_eq!(slot(handler).and_then(source), Some(handler));
        }
    }
    #[test]
    fn a_session_cannot_send_a_command_before_binding_or_replay_on_a_full_queue() {
        let (send, rx) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let mut session = Session {
            send,
            cancel: cancel.clone(),
            ready: false,
        };
        assert!(!session.dispatch(QUICK + 7));
        session.ready = true;
        assert!(!session.dispatch(QUICK));
        assert!(session.dispatch(QUICK * 2 + 0x10003));
        assert!(!session.dispatch(QUICK * 2 + 5));
        assert_eq!(rx.try_recv().unwrap(), 0x10003);
        drop(session);
        assert!(!cancel.load(Ordering::Acquire));
        let (send, _) = mpsc::sync_channel(1);
        drop(Session {
            send,
            cancel: cancel.clone(),
            ready: false,
        });
        assert!(cancel.load(Ordering::Acquire));
    }
}
