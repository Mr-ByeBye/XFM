//! 仅影响 XFM 窗口内拖放. 拖动时检查卷仅用于提示, 真正执行前仍由移动计划核验.
use super::*;
use gpui::Modifiers;
use std::time::Duration;
use xfm_filesystem::MovePlan;
use xfm_platform::Platform;

pub(super) const SHORTCUT: &str = "拖放暂不支持创建快捷方式";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Intent {
    Copy,
    Move,
    Auto(Option<bool>),
    Shortcut,
}

impl Intent {
    #[cfg(target_os = "macos")]
    pub(super) fn for_drop(keys: Modifiers, same: Option<bool>) -> Self {
        match (keys.alt, keys.platform) {
            (true, true) => Self::Shortcut,
            (true, false) => Self::Copy,
            (false, true) => Self::Move,
            _ => Self::Auto(same),
        }
    }

    #[cfg(windows)]
    fn for_drop(keys: Modifiers, same: Option<bool>) -> Self {
        if keys.alt || (keys.control && keys.shift) {
            Self::Shortcut
        } else if keys.control {
            Self::Copy
        } else if keys.shift {
            Self::Move
        } else {
            Self::Auto(same)
        }
    }

    pub(super) fn badge(self, parent: &Path) -> String {
        let target = parent
            .file_name()
            .unwrap_or(parent.as_os_str())
            .to_string_lossy();
        match self {
            Self::Copy | Self::Auto(Some(false)) => {
                xfm_core::i18n::render("复制到{}", &[target.into_owned()])
            }
            Self::Move | Self::Auto(Some(true)) => {
                xfm_core::i18n::render("移动到 {}", &[target.into_owned()])
            }
            Self::Auto(None) => format!("{} {target}", xfm_core::tr("正在检查")),
            Self::Shortcut => xfm_core::tr(SHORTCUT).to_owned(),
        }
    }
}

#[derive(Default)]
struct Target {
    path: Option<PathBuf>,
    same: Option<bool>,
}

impl Target {
    fn set(&mut self, path: Option<PathBuf>) -> bool {
        if path == self.path {
            return false;
        }
        self.path = path;
        self.same = None;
        self.path.is_some()
    }

    fn complete(&mut self, path: &Path, same: bool) -> bool {
        if self.path.as_deref() != Some(path) {
            return false;
        }
        self.same = Some(same);
        true
    }

    fn hint(&self, path: &Path) -> Option<bool> {
        self.same.filter(|_| self.path.as_deref() == Some(path))
    }
}

pub(super) struct Hover {
    target: Target,
    wake: async_channel::Sender<()>,
    _task: gpui::Task<()>,
}

impl Hover {
    // 一个拖动只保留一个后台查询和一个待查目标. 不为鼠标经过的每行启动磁盘操作.
    fn new(
        sources: std::sync::Weak<Vec<PathBuf>>,
        platform: Arc<dyn Platform>,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let (wake, rx) = async_channel::bounded(1);
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |weak, cx| {
            while rx.recv().await.is_ok() {
                executor.timer(Duration::from_millis(70)).await;
                if !rx.is_empty() {
                    continue;
                }
                let Ok(Some(parent)) = weak.read_with(cx, |this, _| {
                    let active = this.file_drag.as_ref()?.active.as_ref()?;
                    active.hover.as_ref()?.target.path.clone()
                }) else {
                    continue;
                };
                let api = platform.clone();
                let Some(paths) = sources.upgrade() else {
                    return;
                };
                let (parent, same) = executor
                    .spawn(async move {
                        let same = api
                            .file_ops()
                            .is_some_and(|ops| MovePlan::same_volume_hint(ops, &paths, &parent));
                        (parent, same)
                    })
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    if let Some(active) = this
                        .file_drag
                        .as_mut()
                        .and_then(|drag| drag.active.as_mut())
                        && std::sync::Weak::ptr_eq(&Arc::downgrade(&active.paths), &sources)
                        && let Some(hover) = &mut active.hover
                        && hover.target.complete(&parent, same)
                    {
                        cx.notify();
                    }
                });
            }
        });
        Self {
            target: Target::default(),
            wake,
            _task: task,
        }
    }
}

impl ActiveDrag {
    pub(super) fn intent(&self, keys: Modifiers, path: &Path) -> Intent {
        Intent::for_drop(keys, self.hover.as_ref().and_then(|h| h.target.hint(path)))
    }
}

impl Workspace {
    pub(crate) fn probe_drop(
        &mut self,
        cursor: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .file_drag
            .as_ref()
            .filter(|_| self.operations.can_transfer())
            .and_then(|drag| self.drop_directory(drag, cursor))
            .map(|(_, path)| path);
        let Some(active) = self
            .file_drag
            .as_mut()
            .and_then(|drag| drag.active.as_mut())
        else {
            return;
        };
        if active.hover.is_none()
            && target.is_some()
            && matches!(Intent::for_drop(window.modifiers(), None), Intent::Auto(_))
        {
            active.hover = Some(Hover::new(
                Arc::downgrade(&active.paths),
                self.browser.platform.clone(),
                cx,
            ));
        }
        if let Some(hover) = &mut active.hover
            && hover.target.set(target)
        {
            let _ = hover.wake.try_send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn finder_modifiers_override_volume_and_alias_is_never_a_move() {
        for same in [None, Some(false), Some(true)] {
            let mut keys = Modifiers::default();
            assert_eq!(Intent::for_drop(keys, same), Intent::Auto(same));
            keys.shift = true;
            assert_eq!(Intent::for_drop(keys, same), Intent::Auto(same));
            keys.alt = true;
            assert_eq!(Intent::for_drop(keys, same), Intent::Copy);
            keys.platform = true;
            assert_eq!(Intent::for_drop(keys, same), Intent::Shortcut);
            keys.alt = false;
            assert_eq!(Intent::for_drop(keys, same), Intent::Move);
        }
    }

    #[cfg(windows)]
    #[test]
    fn release_keys_override_volume_and_shortcut_chords_never_move() {
        for same in [None, Some(true), Some(false)] {
            let mut keys = Modifiers::default();
            assert_eq!(Intent::for_drop(keys, same), Intent::Auto(same));
            keys.control = true;
            assert_eq!(Intent::for_drop(keys, same), Intent::Copy);
            keys.shift = true;
            assert_eq!(Intent::for_drop(keys, same), Intent::Shortcut);
            keys.control = false;
            assert_eq!(Intent::for_drop(keys, same), Intent::Move);
            keys.alt = true;
            assert_eq!(Intent::for_drop(keys, same), Intent::Shortcut);
            keys.shift = false;
            assert_eq!(Intent::for_drop(keys, same), Intent::Shortcut);
        }
    }

    #[test]
    fn late_checks_do_not_publish_on_another_folder() {
        let a = Path::new("folder-a");
        let b = Path::new("folder-b");
        let mut hover = Target::default();
        assert!(hover.set(Some(a.into())));
        assert!(hover.complete(a, true));
        assert_eq!(hover.hint(a), Some(true));
        assert!(!hover.set(Some(a.into())));
        assert_eq!(hover.hint(b), None);
        assert!(hover.set(Some(b.into())));
        assert!(!hover.complete(a, true));
        assert_eq!(hover.hint(b), None);
        assert!(hover.complete(b, false));
        assert_eq!(hover.hint(b), Some(false));
        assert!(!hover.set(None));
        assert_eq!(hover.hint(b), None);
    }
}
