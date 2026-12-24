//! 仅显式启用 perf-probe 的测试构建使用, 两个平台复用同一组真实窗口操作
use super::{PaneId, Workspace, tools::ToolPage};
use gpui::{Context, Window};
use std::{path::PathBuf, time::Duration};
use xfm_filesystem::Operation;

pub(super) fn start(root: PathBuf, w: &mut Window, cx: &mut Context<Workspace>) {
    #[cfg(target_os = "macos")]
    if std::env::var_os("XFM_DOCK_PROBE").is_some() {
        dock(root, w, cx);
        return;
    }
    if std::env::var_os("XFM_BOOK_PROBE").is_some() {
        book_probe(root, w, cx);
        return;
    }
    if std::env::var_os("XFM_STATION_PROBE").is_some() {
        super::collection::station_probe(root, w, cx);
        return;
    }
    cx.spawn_in(w, async move |weak, cx| {
        let source = root.join("source");
        let file = source.join("sample1.txt");
        let id = PaneId::Left;
        let rounds = std::env::var("XFM_PROBE_ROUNDS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, 100);
        for round in 1..=rounds {
            for (stage, delay) in [
                ("idle", 2000),
                ("search", 1500),
                ("preview", 1500),
                ("terminal", 1500),
                ("queue", 1500),
                ("drained", 300),
                ("done", 2000),
            ] {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                if stage == "drained" {
                    for _ in 0..300 {
                        if weak
                            .update_in(cx, |this, _, _| this.operations.can_drag())
                            .unwrap_or(true)
                        {
                            break;
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                    }
                }
                let ok = weak.update_in(cx, |this, w, cx| -> Option<()> {
                    let tab = this.pane(id).tab();
                    if tab.path() != source {
                        return None;
                    }
                    match stage {
                        "idle" => {
                            tab.listing.as_ref()?.row_for(&file)?;
                        }
                        "search" => {
                            this.search_mode(id, crate::search::Scope::Tree, false, w, cx);
                            this.update_filter(id, "sample1", w, cx);
                        }
                        "preview" => {
                            if !tab.search.started()
                                || tab.search.busy()
                                || tab.search.error.is_some()
                                || tab.listing.as_ref()?.paths().count() != 112
                            {
                                return None;
                            }
                            this.close_filter(id, w, cx);
                            this.pane(id).list_focus.focus(w);
                            let tab = this.panes[id.index()].tab_mut();
                            let list = tab.listing.as_ref()?;
                            tab.selection.select(
                                list.paths(),
                                list.row_for(&file)?,
                                xfm_core::SelectionMode::Replace,
                            );
                            this.toggle_preview(w, cx);
                        }
                        "terminal" => {
                            this.preview_handle.as_ref()?;
                            this.close_preview(cx);
                            this.desktop.terminal_close = xfm_core::TerminalClose::EndCurrent;
                            this.open_console(w, cx);
                        }
                        "queue" => {
                            if !this.has_active_console() {
                                return None;
                            }
                            this.close_tool_panel(
                                ToolPage::Terminal(this.tools.terminal()?),
                                w,
                                cx,
                            );
                            this.start_file_task(
                                Operation::Copy {
                                    // 首轮复制目录, 后续轮次用不同文件, 避免弹出覆盖确认
                                    sources: vec![if round == 1 {
                                        source.clone()
                                    } else {
                                        source.join(format!("sample{round}.txt"))
                                    }],
                                    parent: root.join("target"),
                                },
                                "测试复制".into(),
                                w,
                                cx,
                            );
                        }
                        _ => {
                            if !this.operations.can_drag()
                                || this.has_active_console()
                                || this.preview_handle.is_some()
                                || tab.search.active()
                            {
                                return None;
                            }
                        }
                    }
                    Some(())
                });
                if !matches!(ok, Ok(Some(()))) {
                    eprintln!("XFM_PHASE failed {stage}");
                    return;
                }
                eprintln!("XFM_PHASE {stage}");
            }
            if rounds > 1 {
                eprintln!("XFM_ROUND {round}");
            }
        }
        #[cfg(target_os = "macos")]
        if std::env::var_os("XFM_CHECK_ENGINES").is_some() {
            use xfm_core::MacPreviewEngine::{Smart, System, Xfm};
            let fits = weak
                .update_in(cx, |_, w, _| {
                    ["IMG_1606.MP4", "IMG_1606_zimu.mp4", "东方城幼儿园1.mp4"]
                        .iter()
                        .all(|s| {
                            crate::file_list::fitting_label(w, s, gpui::px(475.)).is_some()
                                && crate::file_list::fitting_label(w, s, gpui::px(20.)).is_none()
                        })
                })
                .unwrap_or(false);
            if !fits {
                eprintln!("XFM_ENGINE failed compact names");
                return;
            }
            eprintln!("XFM_ENGINE compact names wide and narrow verified");
            for (mode, dark) in [
                (super::Appearance::Dark, true),
                (super::Appearance::Light, false),
            ] {
                let _ = weak.update_in(cx, |this, w, cx| {
                    this.set_appearance(mode, w, cx);
                    this.toggle_mac_pin(w, cx);
                });
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                let ok = weak
                    .update_in(cx, |this, w, _| {
                        this.mac_pinned == dark
                            && this.mac_window_action(
                                w,
                                xfm_platform::MacWindowAction::CheckCaption { dark, pinned: dark },
                            )
                    })
                    .unwrap_or(false);
                if !ok {
                    eprintln!("XFM_ENGINE failed caption dark={dark}");
                    return;
                }
            }
            let _ = weak.update_in(cx, |this, w, cx| {
                this.set_appearance(super::Appearance::System, w, cx)
            });
            eprintln!("XFM_ENGINE caption dark light pin verified");
            let photo = source.join("camera.JPG");
            let jpg = std::env::var_os("XFM_CHECK_JPEG").is_some();
            let photos = [(Smart, "photo-24mp", &photo), (Xfm, "photo-24mp", &photo)];
            let text = [
                (Smart, "text", &file),
                (System, "quick-look", &file),
                (Xfm, "text", &file),
            ];
            for (engine, expected, target) in photos.into_iter().filter(|_| jpg).chain(text) {
                let started = std::time::Instant::now();
                let opened = weak.update_in(cx, |this, win, cx| -> Option<()> {
                    this.desktop.preview.mac_engine = engine;
                    this.pane(id).list_focus.focus(win);
                    let tab = this.panes[id.index()].tab_mut();
                    let list = tab.listing.as_ref()?;
                    tab.selection.select(
                        list.paths(),
                        list.row_for(target)?,
                        xfm_core::SelectionMode::Replace,
                    );
                    if !this.toolbar_settings.preview_pane.visible {
                        this.toggle_preview_pane(win, cx);
                    }
                    cx.notify();
                    Some(())
                });
                if !matches!(opened, Ok(Some(()))) {
                    eprintln!("XFM_ENGINE failed select");
                    return;
                }
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                    let ready = weak.update_in(cx, |this, _, cx| {
                        this.pane_preview_item(cx).is_some_and(|p| {
                            p.pane_file().path == *target && p.probe_content() == expected
                        })
                    });
                    if matches!(ready, Ok(true)) {
                        eprintln!(
                            "XFM_ENGINE {engine:?} {expected} ready_ms={}",
                            started.elapsed().as_millis()
                        );
                        break;
                    }
                    if started.elapsed() > Duration::from_secs(6) {
                        eprintln!("XFM_ENGINE failed {engine:?}");
                        return;
                    }
                }
            }
            let result = weak.update_in(cx, |this, win, cx| {
                this.toggle_preview_pane(win, cx);
                this.desktop.preview.mac_engine = System;
                this.pane(id).list_focus.focus(win);
                this.toggle_preview(win, cx);
                this.quick_look.running() && this.preview_handle.is_none()
            });
            cx.background_executor()
                .timer(Duration::from_millis(600))
                .await;
            let closed = weak.update_in(cx, |this, _, cx| {
                let active = this.quick_look.running();
                this.close_preview(cx);
                active && !this.quick_look.running()
            });
            if matches!((result, closed), (Ok(true), Ok(true))) {
                eprintln!("XFM_ENGINE done");
            } else {
                eprintln!("XFM_ENGINE failed external");
            }
        }
    })
    .detach();
}

// 由测试脚本从 Launch Services 向独立应用发送重新打开事件
#[cfg(target_os = "macos")]
fn dock(root: PathBuf, w: &mut Window, cx: &mut Context<Workspace>) {
    use xfm_platform::MacWindowAction::IsVisible;
    cx.spawn_in(w, async move |weak, cx| {
        let source = root.join("source");
        cx.background_executor().timer(Duration::from_secs(1)).await;
        let Ok(tab) = weak.update_in(cx, |this, w, cx| {
            this.desktop.tray_icon = true;
            this.desktop.close_to_tray = true;
            this.sync_tray(w, cx);
            this.pane(PaneId::Left).tab().id
        }) else {
            return;
        };
        for round in 1..=2 {
            cx.background_executor()
                .timer(Duration::from_millis(600))
                .await;
            let hidden = weak.update_in(cx, |this, w, cx| {
                this.mac_window_action(w, IsVisible)
                    && !this.request_close(w, cx)
                    && !this.mac_window_action(w, IsVisible)
            });
            if !matches!(hidden, Ok(true)) {
                eprintln!("XFM_DOCK failed hide {round}");
                return;
            }
            eprintln!("XFM_DOCK hidden {round}");
            let mut restored = false;
            for _ in 0..100 {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if matches!(
                    weak.update_in(cx, |this, w, _| {
                        let current = this.pane(PaneId::Left).tab();
                        current.id == tab
                            && current.path() == source
                            && this.mac_window_action(w, IsVisible)
                    }),
                    Ok(true)
                ) {
                    restored = true;
                    break;
                }
            }
            if !restored {
                eprintln!("XFM_DOCK failed restore {round}");
                return;
            }
            eprintln!("XFM_DOCK restored {round}");
        }
        for (name, original) in [("external space #1", false), ("source", true)] {
            let path = root.join(name);
            let mut seen = false;
            for _ in 0..100 {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if matches!(
                    weak.update_in(cx, |this, _, _| {
                        let pane = this.pane(PaneId::Left);
                        pane.tab().path() == path
                            && (pane.tab().id == tab) == original
                            && pane.tabs.len() == 2
                            && (!original
                                || pane.tab().selection.contains(&path.join("selected #1.txt")))
                    }),
                    Ok(true)
                ) {
                    seen = true;
                    break;
                }
            }
            if !seen {
                eprintln!("XFM_DOCK failed external folder or reuse");
                return;
            }
            if !original {
                eprintln!("XFM_DOCK folder opened");
            }
        }
        eprintln!("XFM_DOCK passed");
    })
    .detach();
}

// 每次只完成一次真实窗口查询后退出.脚本使用不同配置轮换进程,正常构建不包含此入口.

fn book_probe(root: PathBuf, w: &mut Window, cx: &mut Context<Workspace>) {
    cx.spawn_in(w, async move |weak, cx| {
        let target = root.join("source").join("sample.epub");
        let id = PaneId::Left;
        let full = std::env::var_os("XFM_BOOK_FULL_PROBE").is_some();
        let stages: &[&str] = if full {
            &[
                "select",
                "pane",
                "fullscreen",
                "turn",
                "escape",
                "returned",
                "reopen",
                "f11",
                "restored",
            ]
        } else {
            &[
                "select",
                "pane",
                "standalone",
                "turn",
                "search",
                "found",
                "done",
            ]
        };
        for &stage in stages {
            cx.background_executor()
                .timer(Duration::from_millis(1000))
                .await;
            // 后台隐藏窗口可能不收到系统重绘通知. 在读取布局之前主动推进测试窗口的绘制
            for _ in 0..4 {
                let _ = weak.update_in(cx, |ws, win, cx| {
                    win.defer(cx, |w, cx| {
                        w.refresh();
                        w.draw(cx).clear();
                    });
                    if let Some(handle) = ws.preview_handle {
                        cx.defer(move |cx| {
                            let _ = gpui::AnyWindowHandle::from(handle).update(cx, |_, w, cx| {
                                w.refresh();
                                w.draw(cx).clear();
                            });
                        });
                    }
                });
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            let ok = weak.update_in(cx, |ws, win, cx| -> Option<()> {
                match stage {
                    "select" => {
                        ws.pane(id).list_focus.focus(win);
                        let tab = ws.panes[id.index()].tab_mut();
                        let list = tab.listing.as_ref()?;
                        tab.selection.select(
                            list.paths(),
                            list.row_for(&target)?,
                            xfm_core::SelectionMode::Replace,
                        );
                        if !ws.toolbar_settings.preview_pane.visible {
                            ws.toggle_preview_pane(win, cx);
                        }
                        cx.notify();
                    }
                    "pane" => {
                        let Some(v) = ws.pane_preview_item(cx) else {
                            eprintln!(
                                "XFM_BOOK pane missing visible={}",
                                ws.toolbar_settings.preview_pane.visible
                            );
                            return None;
                        };
                        eprintln!("XFM_BOOK pane content={}", v.probe_content());
                        if v.pane_file().path != target || !v.check_book(0) {
                            return None;
                        }
                        if full {
                            v.focus_book_probe(win);
                            win.defer(cx, |w, cx| {
                                if let Ok(k) = gpui::Keystroke::parse("f11") {
                                    w.dispatch_keystroke(k, cx);
                                }
                            });
                        } else {
                            ws.pop_preview(win, cx);
                        }
                    }
                    "fullscreen" | "escape" | "f11" => {
                        if win.is_fullscreen() || !ws.toolbar_settings.preview_pane.visible {
                            return None;
                        }
                        let h = ws.preview_handle?;
                        h.update(cx, |root, w, cx| {
                            let view = root
                                .view()
                                .clone()
                                .downcast::<crate::preview::Preview>()
                                .ok()?;
                            eprintln!("XFM_BOOK child_fullscreen={}", w.is_fullscreen());
                            if !w.is_fullscreen()
                                || !view.read(cx).check_book(usize::from(stage != "fullscreen"))
                            {
                                return None;
                            }
                            if stage != "fullscreen" {
                                w.defer(cx, move |w, cx| {
                                    if let Ok(k) = gpui::Keystroke::parse(stage) {
                                        w.dispatch_keystroke(k, cx);
                                    }
                                });
                            }
                            Some(())
                        })
                        .ok()??;
                    }
                    "returned" | "restored" | "reopen" => {
                        let v = ws.pane_preview_item(cx)?;
                        if win.is_fullscreen()
                            || !v.check_book(1)
                            || ws.preview_handle.is_some_and(|h| h.read(cx).is_ok())
                        {
                            return None;
                        }
                        if stage == "reopen" {
                            v.focus_book_probe(win);
                            win.defer(cx, |w, cx| {
                                if let Ok(k) = gpui::Keystroke::parse("f11") {
                                    w.dispatch_keystroke(k, cx);
                                }
                            });
                        }
                    }
                    "done" => {
                        let h = ws.preview_handle?;
                        if !h
                            .read(cx)
                            .ok()?
                            .view()
                            .clone()
                            .downcast::<crate::preview::Preview>()
                            .ok()?
                            .read(cx)
                            .check_book(0)
                        {
                            return None;
                        }
                        ws.close_preview(cx);
                    }
                    _ => {
                        let handle = ws.preview_handle?;
                        handle
                            .update(cx, |root, w, cx| {
                                let viewer = root
                                    .view()
                                    .clone()
                                    .downcast::<crate::preview::Preview>()
                                    .ok()?;
                                viewer.update(cx, |v, cx| v.probe_book(stage, w, cx).then_some(()))
                            })
                            .ok()??;
                    }
                }
                Some(())
            });
            if !matches!(ok, Ok(Some(()))) {
                eprintln!("XFM_BOOK failed {stage}");
                return;
            }
            eprintln!("XFM_BOOK {stage}");
        }
    })
    .detach();
}
