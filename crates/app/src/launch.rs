use std::path::{Path, PathBuf};
use xfm_ui::WindowSession;

pub(super) struct Launch {
    pub session: WindowSession,
    pub initial_path: Option<PathBuf>,
    pub hidden: bool,
}

fn excluded(path: &Path, base: &Path) -> bool {
    if !base.is_absolute() {
        return false;
    }
    let mut path = path.components();
    base.components().all(|component| {
        let Some(next) = path.next() else { return false };
        let (x, y) = (next.as_os_str(), component.as_os_str());
        x.eq_ignore_ascii_case(y)
            || matches!((x.to_str(), y.to_str()), (Some(a), Some(b)) if a.to_lowercase() == b.to_lowercase())
    })
}

pub(super) fn prepare(mut session: WindowSession, measure: bool) -> Option<Launch> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next().filter(|s| s != "--xfm-restart-wait");
    if first.as_deref() == Some("--xfm-v1".as_ref()) {
        let Some(command) = xfm_platform_windows::Instance::navigation(&args.collect::<Vec<_>>())
        else {
            std::process::exit(2);
        };
        let Some(store) = &session.store else {
            std::process::exit(3)
        };
        let (root, owner) = store.instance_profile();
        if !owner {
            // 有界等待一次, 对方超时后不另开窗口重放相同请求
            if xfm_platform_windows::Instance::for_profile(root).activate_existing(
                true,
                Some(command),
                false,
            ) {
                return None;
            }
            std::process::exit(3);
        }
        let access = xfm_filesystem::app_lock::AppLock::primary_profile(root);
        if access.enabled() && command.explicit_path() {
            std::process::exit(3);
        }
        session.access = Some(access);
        session.navigation = Some(command);
        return Some(Launch {
            session,
            initial_path: None,
            hidden: false,
        });
    }
    if first.as_deref() == Some("--restore-window".as_ref()) {
        let index = args.next()?.to_str()?.parse::<u8>().ok()?;
        let (root, owner) = session.store.as_ref()?.instance_profile();
        if owner || args.next().is_some() || !session.load.session.desktop.view.restore_windows {
            return None;
        }
        session.access = Some(xfm_filesystem::app_lock::AppLock::open(root, false).ok()?);
        session.secondary =
            Some(xfm_filesystem::WindowSlot::restore(root, index, &mut session.load.session).ok()?);
        session.load.warning = None;
        return Some(Launch {
            session,
            initial_path: None,
            hidden: false,
        });
    }
    let login = first.as_deref() == Some("--login".as_ref());
    let except = first.as_deref() == Some("--except".as_ref());
    let detached = first.as_deref() == Some("--detach-tab".as_ref());
    let shell = detached || except || first.as_deref() == Some("--open".as_ref());
    let win_e = first.as_deref() == Some("--win-e".as_ref());
    let computer = first.as_deref() == Some("--this-pc".as_ref()) || win_e;
    session.computer = computer;
    if win_e {
        session.navigation = Some(xfm_platform::ExternalTarget::WinE);
    }
    let path = if login || computer {
        None
    } else if shell {
        Some(args.next()?)
    } else {
        first
    };
    let initial_path = path.map(|s| std::path::absolute(&s).unwrap_or_else(|_| s.into()));
    let desktop = &session.load.session.desktop;
    let opts = &desktop.view.external;
    if except
        && let Some(path) = initial_path.as_deref()
        && (session.load.warning.is_some()
            && session
                .store
                .as_ref()
                .is_none_or(|s| s.instance_profile().1)
            || opts.exclusions.iter().any(|dir| excluded(path, &dir.0)))
    {
        match xfm_platform_windows::open_in_explorer(path) {
            Ok(()) => return None,
            Err(_) => {
                session.load.warning = Some(xfm_core::tr("无法启动资源管理器, 已使用 XFM 打开"))
            }
        }
    }
    let hidden = login && !measure && opts.start_hidden && desktop.tray_icon;
    if let Some(store) = session.store.as_ref() {
        let (root, owner) = store.instance_profile();
        // 密码开启时只允许主窗口展示内容, 即使偏好允许新实例也不另开
        session.access = xfm_filesystem::app_lock::AppLock::open(root, owner).ok();
        if !owner {
            let reuse = session.access.is_none()
                || login
                // 此电脑只唤起主窗口或在其中打开标签, 不沿用普通文件夹的新窗口偏好
                || computer
                || if initial_path.is_some() {
                    !detached && !opts.new_window
                } else {
                    !desktop.view.allow_multiple
                };
            if reuse
                && xfm_platform_windows::Instance::for_profile(root).activate_existing(
                    true,
                    if win_e {
                        Some(xfm_platform::ExternalTarget::WinE)
                    } else if computer {
                        Some(xfm_platform::ExternalTarget::Computer)
                    } else {
                        initial_path
                            .clone()
                            .map(xfm_platform::ExternalTarget::Folder)
                    },
                    login,
                )
            {
                return None;
            }
            if login || session.access.is_none() {
                return None;
            }
            if desktop.view.restore_windows {
                match xfm_filesystem::WindowSlot::create(root, desktop.view.window_generation) {
                    Ok(slot) => {
                        session.secondary = Some(slot);
                        session.load.warning = None;
                    }
                    Err(_) => {
                        session.load.warning =
                            Some(xfm_core::tr("无法保存此窗口, 请检查配置目录或窗口数量"))
                    }
                }
            }
            // 独立窗口不复刻主窗口的全部标签页, 也不争用会话写锁
            if computer || initial_path.is_some() {
                session.load.session.panes = Default::default();
                session.load.session.active = 0;
            }
        }
    }
    let mut initial_path = initial_path;
    if detached && args.next().as_deref() == Some("--state".as_ref()) {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .take(xfm_core::TabTransfer::MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        let transfer = xfm_core::TabTransfer::decode(&bytes, initial_path.as_deref()?)?;
        let state = &mut session.load.session;
        state.dual = false;
        state.active = 0;
        state.panes = Default::default();
        state.panes[0].tabs.push(transfer.tab.clone());
        state
            .desktop
            .view
            .save_directory_view(transfer.view.clone());
        session.transfer = Some(Box::new(transfer));
        initial_path = None;
    }
    Some(Launch {
        session,
        initial_path,
        hidden,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exclusions_respect_components() {
        let base = Path::new(r"C:\Work\样本");
        assert!(excluded(Path::new(r"c:\WORK\样本\子目录"), base));
        assert!(excluded(base, base));
        assert!(!excluded(Path::new(r"C:\Work\样本2"), base));
        assert!(!excluded(base, Path::new("")));
    }
}
