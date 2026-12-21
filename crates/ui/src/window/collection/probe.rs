//! 仅用于隔离的 perf-probe 构建, 不访问系统剪贴板
use super::*;
use std::time::Duration;

pub(in crate::window) fn station_probe(root: PathBuf, w: &mut Window, cx: &mut Context<Workspace>) {
    cx.spawn_in(w, async move |weak, cx| {
        let source = root.join("source");
        let paths = (0..10)
            .map(|n| {
                source.join(if n == 1 {
                    "1.pdf".into()
                } else {
                    format!("{n}.txt")
                })
            })
            .collect::<Vec<_>>();
        for stage in [
            "collect", "preview", "text", "pdf", "next", "subset", "mixed", "done", "replaced",
            "blocked",
        ] {
            cx.background_executor()
                .timer(Duration::from_millis(900))
                .await;
            let ok = weak.update_in(cx, |this, w, cx| -> Option<()> {
                if this.collection_busy() || this.collection.checking {
                    return None;
                }
                match stage {
                    "collect" => {
                        this.desktop.view.set_station_visible(true);
                        this.desktop.view.set_station_expanded(true);
                        this.collect_paths(paths.clone(), w, cx);
                    }
                    "preview" => {
                        if this.collection.items.len() != 10
                            || this
                                .collection
                                .items
                                .iter()
                                .any(|i| i.state != State::Ready)
                        {
                            return None;
                        }
                        this.collection.select(0, false, false);
                        this.focus_station(w);
                        this.toggle_preview(w, cx);
                    }
                    "text" | "pdf" | "next" => {
                        let handle = this.preview_handle?;
                        let content = handle
                            .read(cx)
                            .ok()?
                            .view()
                            .clone()
                            .downcast::<crate::preview::Preview>()
                            .ok()?
                            .read(cx)
                            .probe_content();
                        eprintln!("XFM_STATION {stage} {content}");
                        if stage != "pdf" && content != "text" {
                            return None;
                        }
                        #[cfg(target_os = "macos")]
                        if stage == "pdf" && content != "quick-look" {
                            return None;
                        }
                        let key = if stage == "next" { "space" } else { "right" };
                        // 窗口键盘处理会回到 Workspace, 等当前借用释放
                        cx.defer(move |cx| {
                            let _ = gpui::AnyWindowHandle::from(handle).update(cx, |_, win, cx| {
                                if let Ok(key) = gpui::Keystroke::parse(key) {
                                    win.dispatch_keystroke(key, cx);
                                }
                            });
                        });
                    }
                    "subset" => {
                        if this
                            .preview_handle
                            .is_some_and(|h| h.update(cx, |_, _, _| ()).is_ok())
                            || this.collection.anchor != Some(2)
                        {
                            return None;
                        }
                        this.collection.select_marquee(3..6, false);
                        this.export_station(root.join("target"), "txt", w, cx);
                    }
                    "mixed" => {
                        eprintln!("XFM_STATION subset {}", this.collection.note);
                        if this.collection.note != "本次已复制 3 项" {
                            return None;
                        }
                        for v in [b"fragment A", b"fragment B"] {
                            this.collection.add_clip(v.to_vec(), "txt", None);
                        }
                        this.collection.select_marquee(7..12, false);
                        // 同目录文件不能复制到自身, 片段可保存
                        this.export_station(source.clone(), "txt", w, cx);
                    }
                    "replaced" => {
                        this.collection.select(1, false, false);
                        this.focus_station(w);
                        this.toggle_preview(w, cx);
                    }
                    "blocked" => {
                        let content = this
                            .preview_handle?
                            .read(cx)
                            .ok()?
                            .view()
                            .clone()
                            .downcast::<crate::preview::Preview>()
                            .ok()?
                            .read(cx)
                            .probe_content();
                        eprintln!("XFM_STATION replacement {content}");
                        if content != "来源已变化或无法访问, 请重新核对" {
                            return None;
                        }
                        this.close_preview(cx);
                    }
                    _ => {
                        eprintln!("XFM_STATION mixed {}", this.collection.note);
                        if !this
                            .collection
                            .note
                            .starts_with("已保存 2 项剪贴板内容, 3 项文件未复制")
                            || this.collection.selected.len() != 3
                        {
                            return None;
                        }
                    }
                }
                Some(())
            });
            if !matches!(ok, Ok(Some(()))) {
                eprintln!("XFM_STATION failed {stage}");
                return;
            }
        }
        eprintln!("XFM_STATION passed");
    })
    .detach();
}
