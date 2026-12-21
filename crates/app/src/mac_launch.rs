//! 只接收原生路径和固定命令. 拆窗状态来自父进程匿名套接字, 不读取外部快照文件
use super::WindowSession;
use std::{ffi::OsString, path::PathBuf};
use xfm_filesystem::WindowSlot;
use xfm_platform::ExternalTarget;
fn navigation(args: &[OsString]) -> Option<ExternalTarget> {
    let verb = args.first()?.to_str()?;
    match args {
        [_] => match verb {
            "home" => Some(ExternalTarget::Home),
            "trash" => Some(ExternalTarget::Trash),
            _ => None,
        },
        [_, arg] if arg.len() <= 32768 => {
            let path = PathBuf::from(arg);
            if !path.is_absolute() {
                return None;
            }
            match verb {
                "open" => Some(ExternalTarget::Navigate(path)),
                "tab" => Some(ExternalTarget::Tab(path)),
                "reveal" if path.file_name().is_some() => Some(ExternalTarget::Reveal(path)),
                _ => None,
            }
        }
        _ => None,
    }
}
pub(super) fn prepare(
    mut session: WindowSession,
    initial: Option<PathBuf>,
    measure: bool,
) -> Option<(WindowSession, Option<PathBuf>)> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if measure || args.is_empty() {
        return Some((session, initial));
    }
    let action = args[0].to_str().unwrap_or_default();
    if !matches!(action, "--xfm-v1" | "--restore-window" | "--detach-tab") {
        return Some((session, initial));
    }
    let store = session.store.as_ref()?;
    let (root, owner) = store.instance_profile();
    if session.access.as_ref().is_none_or(|a| a.enabled()) {
        return None;
    }
    if action == "--xfm-v1" {
        let Some(command) = navigation(&args[1..]) else {
            std::process::exit(2)
        };
        session.navigation = Some(command);
        return Some((session, None));
    }
    if owner || args.len() != 2 {
        return None;
    }
    let state = &mut session.load.session;
    if action == "--restore-window" {
        if !state.desktop.view.restore_windows {
            return None;
        }
        session.secondary =
            Some(WindowSlot::restore(root, args[1].to_str()?.parse().ok()?, state).ok()?);
    } else {
        let transfer = xfm_platform_macos::receive_tab(PathBuf::from(&args[1]).as_path()).ok()?;
        if state.desktop.view.restore_windows {
            session.secondary =
                Some(WindowSlot::create(root, state.desktop.view.window_generation).ok()?);
        }
        state.dual = false;
        state.active = 0;
        state.panes = Default::default();
        state.panes[0].tabs.push(transfer.tab.clone());
        state
            .desktop
            .view
            .save_directory_view(transfer.view.clone());
        session.transfer = Some(Box::new(transfer));
    }
    session.load.warning = None;
    Some((session, None))
}
pub(super) fn restore(root: PathBuf, generation: u64) {
    let Ok(app) = std::env::current_exe() else {
        return;
    };
    for n in WindowSlot::pending(&root, generation) {
        if let Err(e) = xfm_platform_macos::launch_window(
            std::process::Command::new(&app)
                .arg("--restore-window")
                .arg(n.to_string()),
        ) {
            eprintln!("XFM restore: {e}")
        }
    }
}
#[test]
fn mac_navigation_only_accepts_bounded_local_paths() {
    let parse = |verb: &str, path: &str| navigation(&[verb.into(), path.into()]);
    assert_eq!(
        parse("tab", "/tmp/a b"),
        Some(ExternalTarget::Tab("/tmp/a b".into()))
    );
    assert!(parse("reveal", "../relative").is_none());
    assert!(parse("run", "/tmp/run").is_none());
    assert!(parse("open", "https://host").is_none());
}
