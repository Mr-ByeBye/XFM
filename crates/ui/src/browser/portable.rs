//! 便携设备通常没有盘符, 也不参与磁盘容量,文件移动和搜索索引
use super::*;
use xfm_platform::PortableDevice;

#[derive(Default)]
pub(super) struct Monitor {
    epoch: usize,
    last: Option<Instant>,
    retry: bool,
    pending: bool,
    manual: bool,
    failures: u8,
    connected: bool,
}

impl Monitor {
    fn due(&mut self, epoch: usize, now: Instant, activated: bool) -> bool {
        if self.pending {
            return false;
        }
        let changed = self.epoch != epoch;
        let interval = if self.connected {
            2
        } else if self.retry || self.failures > 0 {
            4
        } else if activated {
            6
        } else {
            16
        };
        if !changed
            && self
                .last
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(interval))
        {
            return false;
        }
        // 设备接口和 Shell 名称可能稍晚于 USB 通知就绪
        self.retry = changed;
        self.epoch = epoch;
        true
    }
}

fn reconcile(
    devices: &mut Vec<PortableDevice>,
    result: std::io::Result<Vec<PortableDevice>>,
) -> std::io::Result<bool> {
    let mut next = result?;
    next.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    next.dedup_by(|a, b| a.id == b.id);
    next.sort_by(|a, b| a.name.cmp(&b.name));
    if *devices == next {
        return Ok(false);
    }
    *devices = next;
    Ok(true)
}

impl Workspace {
    pub(super) fn watch_portable_devices(&mut self, cx: &mut Context<Self>) {
        self.check_portable_devices(false, cx);
        // 驱动可能漏发通知. 已连接时仅复核设备清单, 从不轮询设备内容
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                if weak
                    .update(cx, |this, cx| {
                        this.check_portable_devices(false, cx);
                        if !this.privacy.active()
                            && this.desktop.view.drive_label != xfm_core::DriveLabel::Letter
                            && this.browser.drives.label_epoch
                                != this.browser.platform.device_epoch()
                        {
                            this.refresh_drive_labels(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn check_portable_devices(&mut self, activated: bool, cx: &mut Context<Self>) {
        if !self.privacy.active()
            && !self.browser.measure_initial
            && self.browser.devices.due(
                self.browser.platform.device_epoch(),
                Instant::now(),
                activated,
            )
        {
            self.refresh_portable_devices(false, cx);
        }
    }

    pub(crate) fn refresh_portable_devices(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.privacy.active() || self.browser.measure_initial {
            return;
        }
        let state = &mut self.browser.devices;
        state.manual |= manual;
        if state.pending {
            return;
        }
        state.pending = true;
        state.last = Some(Instant::now());
        let api = self.browser.platform.clone();
        let epoch = api.device_epoch();
        let task = cx.background_spawn(async move { api.portable_devices() });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ =
                weak.update(cx, |this, cx| {
                    let state = &mut this.browser.devices;
                    state.pending = false;
                    let manual = std::mem::take(&mut state.manual);
                    if this.privacy.active() {
                        state.last = None;
                        return;
                    }
                    // 通知先于旧清单返回时不能把已拔出的设备重新挂回去.
                    if epoch != this.browser.platform.device_epoch() {
                        state.last = None;
                        this.refresh_portable_devices(manual, cx);
                        return;
                    }
                    state.failures = if result.is_err() {
                        state.failures.saturating_add(1)
                    } else {
                        0
                    };
                    if result.is_err() && (manual || (state.connected && state.failures == 3)) {
                        this.shell_menu_feedback(
                            xfm_core::tr("未能刷新便携设备, 请检查设备连接后重试"),
                            cx,
                        );
                    }
                    let clear = this.browser.devices.failures >= 3;
                    if let Ok(true) = reconcile(
                        &mut this.browser.portable,
                        if clear { Ok(Vec::new()) } else { result },
                    ) {
                        this.browser.devices.connected = !this.browser.portable.is_empty();
                        for tab in this.panes.iter_mut().flat_map(|p| &mut p.tabs) {
                            if tab.selected_portable.as_ref().is_some_and(|id| {
                                !this.browser.portable.iter().any(|d| &d.id == id)
                            }) {
                                tab.selected_portable = None;
                            }
                            if tab.portable.as_ref().is_some_and(|page| {
                                !this.browser.portable.iter().any(|d| d.id == page.id())
                            }) {
                                tab.portable = None;
                            }
                        }
                        cx.notify();
                    }
                });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotplug_rechecks_once_without_any_drive_letter_change() {
        let mut monitor = Monitor::default();
        let t = Instant::now();
        assert!(monitor.due(0, t, false));
        monitor.last = Some(t);
        assert!(!monitor.due(0, t, true));
        monitor.pending = true;
        assert!(!monitor.due(1, t, false));
        monitor.pending = false;
        assert!(monitor.due(1, t, false));
        assert!(!monitor.due(1, t + Duration::from_secs(2), false));
        assert!(monitor.due(1, t + Duration::from_secs(4), false));
        assert!(!monitor.due(1, t + Duration::from_secs(8), false));
        assert!(monitor.due(1, t + Duration::from_secs(60), false));
    }

    #[test]
    fn connected_poll_catches_a_missed_event_without_busy_looping() {
        let now = Instant::now();
        let mut m = Monitor {
            last: Some(now),
            connected: true,
            ..Default::default()
        };
        assert!(!m.due(0, now + Duration::from_secs(1), false));
        assert!(m.due(0, now + Duration::from_secs(2), false));
        m.pending = true;
        assert!(!m.due(0, now + Duration::from_secs(6), false));
    }

    #[test]
    fn no_drive_path_needed_for_attach_duplicate_name_refresh_and_unplug() {
        let tablet = |id: &str| PortableDevice {
            id: id.into(),
            name: "拯救者平板 Y700".into(),
        };
        let mut list = Vec::new();
        assert!(reconcile(&mut list, Ok(vec![tablet("a"), tablet("b"), tablet("a")])).unwrap());
        assert_eq!(list.len(), 2);
        assert!(!reconcile(&mut list, Ok(vec![tablet("b"), tablet("a")])).unwrap());
        assert!(reconcile(&mut list, Err(std::io::ErrorKind::TimedOut.into())).is_err());
        assert_eq!(list.len(), 2);
        assert!(reconcile(&mut list, Ok(vec![tablet("a")])).unwrap());
        assert!(reconcile(&mut list, Ok(vec![])).unwrap());
        assert!(list.is_empty());
    }
}
