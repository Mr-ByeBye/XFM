#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use gpui::{Application, TitlebarOptions, WindowOptions, px, size};
use xfm_ui::WindowSession;

#[cfg(windows)]
mod launch;
#[cfg(target_os = "macos")]
mod mac_launch;

fn create_application() -> Application {
    let app = Application::new();
    // macOS 关闭到菜单栏后仍有隐藏的主窗口, Dock 再次启动时复用原窗口
    #[cfg(any(target_os = "macos", test))]
    app.on_reopen(xfm_ui::reopen);
    app
}

fn main() {
    // 父进程保留管道写端直至退出, 避免新进程提前抢占配置锁或收到旧窗口激活请求
    if std::env::args_os().nth(1).as_deref() == Some("--xfm-restart-wait".as_ref()) {
        use std::io::Read;
        if !matches!(std::io::stdin().read(&mut [0u8; 1]), Ok(0)) {
            return;
        }
    }
    if let Some(code) = xfm_filesystem::remote::run_askpass() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    if xfm_preview::media_info::run_if_requested(xfm_platform_windows::worker_ready) {
        return;
    }
    #[cfg(target_os = "macos")]
    if xfm_preview::media_info::run_if_requested(|| {}) {
        return;
    }
    let started = std::time::Instant::now();
    #[cfg(windows)]
    if let Some(code) = xfm_platform_windows::open_worker::run_if_requested() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    if xfm_platform_windows::interaction::run_if_requested(gpui::run_picker)
        || xfm_platform_windows::run_menu_host()
        || xfm_platform_windows::shell_worker::run_if_requested()
        || xfm_platform_windows::media_worker::run_if_requested()
    {
        return;
    }
    // 旧窗口可能在程序替换后请求已移除的子进程, 不把内部参数当成文件路径或打开新窗口
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg.as_encoded_bytes().starts_with(b"--xfm-private-"))
    {
        std::process::exit(2);
    }
    #[cfg(windows)]
    gpui_component::input::InputState::install_paste_reader(
        xfm_platform_windows::interaction::text_sequence,
        xfm_platform_windows::interaction::read_text,
    );
    #[cfg(windows)]
    gpui::install_picker(xfm_platform_windows::interaction::picker);
    #[cfg(windows)]
    let platform: std::sync::Arc<dyn xfm_platform::Platform> =
        std::sync::Arc::new(xfm_platform_windows::Windows);
    #[cfg(target_os = "macos")]
    let platform: std::sync::Arc<dyn xfm_platform::Platform> =
        std::sync::Arc::new(xfm_platform_macos::Mac);
    let home = std::env::home_dir()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| std::path::PathBuf::from(std::path::MAIN_SEPARATOR_STR));
    #[cfg(not(windows))]
    let initial_path = std::env::args_os()
        .nth(1)
        .filter(|arg| arg != "--xfm-restart-wait")
        .map(std::path::PathBuf::from)
        .map(|path| {
            std::env::current_dir().map_or_else(|_| home.join(&path), |cwd| cwd.join(&path))
        });
    let measure = std::env::var_os("XFM_BROWSE_PROBE").is_some();
    #[cfg(windows)]
    let gate = if !measure && std::env::var_os("XFM_SESSION_DIR").is_none() {
        let Ok(gate) = xfm_platform_windows::ProfileGate::acquire() else {
            xfm_platform_windows::profile_error("配置正在使用, 请稍后重试");
            return;
        };
        Some(gate)
    } else {
        None
    };
    let session = if measure {
        WindowSession {
            access: std::env::var_os("XFM_SESSION_DIR").as_deref().map(|p| {
                xfm_filesystem::app_lock::AppLock::primary_profile(std::path::Path::new(p))
            }),
            ..Default::default()
        }
    } else {
        let explicit = std::env::var_os("XFM_SESSION_DIR").map(std::path::PathBuf::from);
        #[cfg(windows)]
        let Some(profile) = xfm_filesystem::profile::Profile::resolve(
            platform.config_directory(),
            std::env::current_exe()
                .ok()
                .and_then(|p| Some(p.parent()?.join("config"))),
            explicit,
        ) else {
            xfm_platform_windows::profile_error("无法确定配置目录");
            return;
        };
        #[cfg(windows)]
        let root = Some(profile.root.clone());
        #[cfg(not(windows))]
        let root = explicit.or_else(|| platform.config_directory());
        match root.as_deref().map(xfm_filesystem::SessionStore::open) {
            Some(Ok((store, load))) => WindowSession {
                initial_read: None,
                #[cfg(windows)]
                access: None,
                #[cfg(windows)]
                computer: false,
                navigation: None,
                transfer: None,
                secondary: None,
                #[cfg(windows)]
                profile,
                #[cfg(not(windows))]
                access: {
                    let (root, owner) = store.instance_profile();
                    let Ok(access) = xfm_filesystem::app_lock::AppLock::open(root, owner) else {
                        eprintln!("此配置正在使用或无法取得访问锁, 请返回 XFM 主窗口");
                        return;
                    };
                    Some(access)
                },
                store: Some(store),
                load,
            },
            _ => {
                let mut session = WindowSession::default();
                // 会话写锁打不开时仍须检查同一配置目录的启动密码
                #[cfg(windows)]
                {
                    session.profile = profile;
                }
                if let Some(dir) = root {
                    session.access = Some(xfm_filesystem::app_lock::AppLock::primary_profile(&dir));
                }
                session.load.warning = Some(xfm_core::tr("无法打开配置目录, 本次更改不会保存"));
                session
            }
        }
    };
    #[cfg(windows)]
    let Some(launch::Launch {
        session,
        initial_path,
        hidden,
    }) = launch::prepare(session, measure)
    else {
        return;
    };
    #[cfg(not(windows))]
    let hidden = false;
    #[cfg(windows)]
    drop(gate);
    #[cfg(windows)]
    let (mut session, cleanup) = {
        let mut session = session;
        let mut cleanup = None;
        if let Some(store) = session.store.as_ref().filter(|s| s.writable()) {
            match xfm_filesystem::update::startup(store.instance_profile().0) {
                Ok(Some(plan)) if plan.restart => {
                    drop(session);
                    if let Err(error) = plan.relaunch() {
                        eprintln!("XFM update: {error}");
                    }
                    return;
                }
                Ok(plan) => cleanup = plan,
                Err(_) => {
                    session.load.warning = Some(xfm_core::tr("更新未安装, 请检查更新包和目录权限"))
                }
            }
        }
        (session, cleanup)
    };
    #[cfg(windows)]
    let instance = session.store.as_ref().map(|store| {
        let (root, owns_lock) = store.instance_profile();
        let instance = xfm_platform_windows::Instance::for_profile(root);
        (instance, owns_lock, root.to_owned())
    });
    let language = xfm_core::i18n::init(
        &session.load.session.desktop.language,
        session.store.as_ref().map(|s| s.instance_profile().0),
        session.store.as_ref().is_some_and(|s| s.writable()),
        &platform.ui_language(),
    );
    #[cfg(windows)]
    let profile = session.profile.clone();
    let restore_generation = (!measure
        && session.load.session.desktop.view.restore_windows
        && session
            .access
            .as_ref()
            .is_some_and(|a| !a.enabled() && a.primary()))
    .then_some(session.load.session.desktop.view.window_generation);
    #[cfg(target_os = "macos")]
    let Some((mut session, initial_path)) = mac_launch::prepare(session, initial_path, measure)
    else {
        return;
    };
    #[cfg(target_os = "macos")]
    let restore = restore_generation.and_then(|g| {
        session
            .store
            .as_ref()
            .filter(|s| s.writable())
            .map(|s| (s.instance_profile().0.to_owned(), g))
    });
    let skip_prefetch = measure && std::env::var_os("XFM_BROWSE_NO_PREFETCH").is_some();
    if !hidden && !skip_prefetch {
        session.prepare_read(platform.clone(), &home, initial_path.as_deref());
    }
    let app = create_application().with_assets(xfm_ui::XfmAssets);
    #[cfg(target_os = "macos")]
    let receive = xfm_ui::register_open_urls(&app, platform.clone());
    #[cfg(windows)]
    let writes = xfm_ui::ExitWrites::default();
    #[cfg(windows)]
    let pending_writes = writes.clone();
    app.run(move |cx| {
        #[cfg(windows)]
        cx.set_global(pending_writes);
        #[cfg(target_os = "macos")]
        xfm_platform_macos::set_app_icon(include_bytes!("../../../assets/icons/xfm.png"));
        xfm_ui::init(cx);
        gpui::Window::set_content_zoom(
            session.load.session.desktop.view.zoom_percent() as f32 / 100.,
            cx,
        );
        gpui_component::set_locale(language);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = xfm_ui::window_bounds(session.load.session.window, cx);
        let result = cx.open_window(
            WindowOptions {
                focus: !hidden,
                // Windows 在创建原生窗口时就能收到点击, 等 GPUI 建好首帧命中区域再显示
                show: !hidden && !cfg!(windows),
                titlebar: Some(TitlebarOptions {
                    title: Some("XFM".into()),
                    appears_transparent: cfg!(windows),
                    ..Default::default()
                }),
                window_bounds: Some(bounds),
                window_min_size: Some(size(px(900.0), px(560.0))),
                ..Default::default()
            },
            move |window, cx| {
                #[cfg(windows)]
                if let Some(plan) = cleanup {
                    window.on_next_frame(move |_, cx| {
                        cx.background_executor()
                            .spawn(async move {
                                if let Err(error) = plan.finish() {
                                    eprintln!("XFM update cleanup: {error}");
                                }
                            })
                            .detach();
                    });
                }
                if measure {
                    window.on_next_frame(move |_, _| {
                        eprintln!("XFM_START first_frame_ms={}", started.elapsed().as_millis());
                    });
                }
                if measure {
                    eprintln!("XFM_START root_ms={}", started.elapsed().as_millis());
                }
                #[cfg(target_os = "macos")]
                if let Some((root, generation)) = restore {
                    window.on_next_frame(move |_, cx| {
                        cx.background_executor()
                            .spawn(async move { mac_launch::restore(root, generation) })
                            .detach();
                    });
                }
                let app_root =
                    xfm_ui::new_root(platform, home, initial_path, measure, session, window, cx);
                #[cfg(windows)]
                if let Some((instance, true, root)) = instance
                    && let Some(hwnd) = xfm_ui::native_handle(window)
                {
                    if !measure {
                        xfm_platform_windows::diagnostics::monitor(hwnd, &root);
                        if let Some(generation) = restore_generation {
                            let dir = root.clone();
                            let restore = move |cx: &mut gpui::App| {
                                cx.background_executor()
                                    .spawn(async move {
                                        let Ok(app) = std::env::current_exe() else {
                                            return;
                                        };
                                        for n in
                                            xfm_filesystem::WindowSlot::pending(&dir, generation)
                                        {
                                            if let Err(e) = std::process::Command::new(&app)
                                                .arg("--restore-window")
                                                .arg(n.to_string())
                                                .spawn()
                                            {
                                                eprintln!("XFM restore: {e}");
                                            }
                                        }
                                    })
                                    .detach();
                            };
                            if hidden {
                                // 登录时不弹出副窗口. 第一次真实激活主窗口后只恢复一次.
                                let mut pending = Some(restore);
                                app_root.update(cx, |_, cx| {
                                    cx.observe_window_activation(window, move |_, win, cx| {
                                        if win.is_window_active()
                                            && let Some(show) = pending.take()
                                        {
                                            show(cx);
                                        }
                                    })
                                    .detach();
                                });
                            } else {
                                window.on_next_frame(move |_, cx| restore(cx));
                            }
                        }
                        if std::env::var_os("XFM_SESSION_DIR").is_none() {
                            window.on_next_frame(|_, cx| {
                                cx.background_executor()
                                    .spawn(async {
                                        xfm_platform_windows::interaction::refresh_jump_list();
                                    })
                                    .detach();
                            });
                        }
                    }
                    if let Err(err) = instance.register(hwnd) {
                        eprintln!("无法注册 XFM 窗口: {err}");
                    }
                }
                app_root
            },
        );
        #[cfg(target_os = "macos")]
        receive(cx);
        match result {
            #[cfg(windows)]
            Ok(handle) if !hidden => {
                use xfm_platform::Platform;
                if let Err(error) = handle.update(cx, |_, window, _| {
                    if let Some(hwnd) = xfm_ui::native_handle(window) {
                        xfm_platform_windows::Windows.restore_window(hwnd);
                    } else {
                        window.activate_window();
                    }
                }) {
                    eprintln!("XFM window: {error:#}");
                }
            }
            #[cfg(not(windows))]
            Ok(_) if !hidden => cx.activate(true),
            Ok(_) => {}
            Err(error) => {
                eprintln!("XFM 窗口创建失败: {error:#}");
                std::process::exit(1);
            }
        }
    });
    #[cfg(windows)]
    {
        writes.finish();
        xfm_platform_windows::release_temporary_exports();
        if profile.requested() {
            let result = xfm_platform_windows::ProfileGate::acquire().and_then(|_gate| {
                profile
                    .after_shutdown(&xfm_platform_windows::Windows)
                    .unwrap_or(Ok(()))
            });
            if let Err(e) = result {
                xfm_platform_windows::profile_error(&format!(
                    "{}\n{e}",
                    xfm_core::tr("配置迁移失败, 请检查目录和备份")
                ));
            }
            if let Err(e) =
                std::env::current_exe().and_then(|exe| std::process::Command::new(exe).spawn())
            {
                xfm_platform_windows::profile_error(&format!(
                    "{}\n{e}",
                    xfm_core::tr("请手动重新启动 XFM")
                ));
            }
        }
    }
}
