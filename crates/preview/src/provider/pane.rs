use super::*;
use xfm_core::tr;

mod network;

pub(super) enum Hold {
    Info(&'static str),

    Manual(&'static str),

    Cancelled,
}

pub(super) struct Plan {
    pub access: PreviewAccess,
    pub limit: usize,
    pub source: Option<xfm_platform::FileId>,
}

/// 只有在列表信息,类型,策略均通过且选择仍有效时才允许检查网络文件.
pub(super) fn check(
    platform: &dyn Platform,
    entry: &Entry,
    ext: &str,
    opts: &PaneOptions,
    on_network: impl FnOnce(),
    cancel: impl Fn() -> bool,
) -> Result<Plan, Hold> {
    {
        let access = scope(platform, entry).map_err(Hold::Info)?;
        let media = entry.kind == Kind::File && crate::media::playback_mime(ext).is_some();
        if media && !opts.prepare_media && access == PreviewAccess::Local {
            return Err(Hold::Info(if crate::media::is_video(ext) {
                tr("视频")
            } else {
                tr("音频")
            }));
        }
        if access == PreviewAccess::Network {
            if media && opts.prepare_media && !opts.manual {
                return Err(Hold::Manual(tr("网络位置, 仅显示已有属性")));
            }
            return network::authorize(
                platform,
                entry,
                ext,
                opts.network,
                opts.manual,
                on_network,
                cancel,
            );
        }
        Ok(Plan {
            access,
            limit: usize::MAX,
            source: None,
        })
    }
}

pub(super) fn scope(platform: &dyn Platform, entry: &Entry) -> Result<PreviewAccess, &'static str> {
    use std::path::Component;

    let attrs = entry.details.attributes.unwrap_or_default();
    if entry.symlink || attrs.link {
        return Err(tr("链接, 未访问目标"));
    }
    if attrs.offline {
        return Err(tr("离线项目, 未下载内容"));
    }
    if !matches!(entry.kind, Kind::File | Kind::Directory)
        || !entry.path.is_absolute()
        || entry.path.components().any(|part| match part {
            Component::Normal(name) => xfm_filesystem::validate_component(name).is_err(),
            Component::CurDir | Component::ParentDir => true,
            _ => false,
        })
    {
        return Err(tr("此路径不支持预览"));
    }
    // 普通 preview_access 允许读取共享并会查询其元数据. 摘要检查先排除 UNC 和
    // 映射盘, 再逐级核对本地父目录, 防止经由重解析点访问远端或云端.
    match platform.preview_summary_access(&entry.path) {
        PreviewAccess::Network => Ok(PreviewAccess::Network),
        PreviewAccess::Placeholder => Err(tr("云端占位文件, 未下载内容")),
        PreviewAccess::Link => Err(tr("链接, 未访问目标")),
        PreviewAccess::Unavailable => Err(tr("位置不可用或无权访问")),
        PreviewAccess::Local => Ok(PreviewAccess::Local),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{path::Path, sync::mpsc, thread};
    use xfm_platform::{PdfPreview, PreviewBitmap};

    struct Probe {
        ui: thread::ThreadId,
        location: PreviewAccess,
        pdf_closed: Option<mpsc::Sender<()>>,
    }

    impl Platform for Probe {
        fn places(&self) -> Vec<xfm_platform::Place> {
            unreachable!()
        }
        fn open(&self, _: &Path) -> std::io::Result<()> {
            unreachable!()
        }
        fn is_hidden(&self, _: &Path, _: Option<&std::fs::Metadata>) -> bool {
            unreachable!()
        }
        fn preview_summary_access(&self, _: &Path) -> PreviewAccess {
            assert_ne!(thread::current().id(), self.ui);
            self.location
        }
        fn preview_access(&self, _: &Path) -> PreviewAccess {
            panic!("unexpected metadata query")
        }
        fn file_ops(&self) -> Option<&dyn xfm_platform::FileOps> {
            assert_eq!(self.location, PreviewAccess::Local, "unexpected file read");
            None
        }
        fn open_pdf(&self, _: &Path) -> Option<Box<dyn PdfPreview>> {
            Some(Box::new(Pdf(self.pdf_closed.clone().unwrap())))
        }
        fn file_icon(&self, _: &xfm_platform::FileIconKind) -> Option<xfm_platform::FileIcon> {
            Some(xfm_platform::FileIcon {
                size: 1,
                bgra: vec![0; 4],
            })
        }
    }

    fn entry(name: &str) -> Entry {
        let path = Path::new(r"Z:\test").join(name);
        Entry {
            kind: Kind::File,
            name: name.into(),
            extension: path.extension().map(ToOwned::to_owned),
            path,
            symlink: false,
            hidden: false,
            size: None,
            modified: None,
            details: Default::default(),
        }
    }

    fn expect_info(rx: Receiver<Output<Arc<RgbaImage>>>, expected: &str) {
        assert!(matches!(rx.recv_blocking(), Ok(Output::Info(None, reason)) if reason == expected));
        assert!(rx.recv_blocking().is_err(), "unexpected follow-up icon");
    }

    fn expect_both(provider: &Provider<Arc<RgbaImage>>, file: Entry, expected: &str) {
        expect_info(provider.request_pane(file.clone(), 64, false), expected);
        let source = StationSource::Path(xfm_platform::FileId(1, 2));
        expect_info(
            provider.request_station_pane(file, 64, source, 0, false),
            expected,
        );
    }

    #[test]
    fn file_permission_never_grants_automatic_folder_reads() {
        let provider = Provider::start(
            Arc::new(Probe {
                ui: thread::current().id(),
                location: PreviewAccess::Network,
                pdf_closed: None,
            }),
            Arc::new,
        )
        .unwrap();
        let mut dir = entry("folder");
        dir.kind = Kind::Directory;
        for mode in [
            xfm_core::NetworkMode::Off,
            xfm_core::NetworkMode::Common,
            xfm_core::NetworkMode::All,
        ] {
            let options = PaneOptions {
                network: NetworkOptions {
                    mode,
                    prefetch: true,
                    ..Default::default()
                },
                ..Default::default()
            };
            let rx = provider.request_folder(dir.clone(), options, false);
            assert!(
                matches!(rx.recv_blocking(), Ok(Output::Network(s)) if s == tr("网络文件夹, 未自动加载图片"))
            );
            assert!(rx.recv_blocking().is_err());
        }
    }

    #[test]
    fn pane_blocks_unsafe_locations_before_all_formats_and_summaries() {
        for (location, reason) in [
            (PreviewAccess::Network, tr("网络位置, 仅显示已有属性")),
            (PreviewAccess::Link, tr("链接, 未访问目标")),
            (PreviewAccess::Placeholder, tr("云端占位文件, 未下载内容")),
            (PreviewAccess::Unavailable, tr("位置不可用或无权访问")),
        ] {
            let provider = Provider::start(
                Arc::new(Probe {
                    ui: thread::current().id(),
                    location,
                    pdf_closed: None,
                }),
                Arc::new,
            )
            .unwrap();
            let mut dir = entry("folder");
            dir.kind = Kind::Directory;
            expect_both(&provider, dir, reason);
            for name in [
                "x.exe", "x.md", "x.jpg", "x.pdf", "x.MP3", "x.mp4", "x.zip", "x.7z",
            ] {
                if location == PreviewAccess::Network
                    && matches!(name, "x.md" | "x.jpg" | "x.pdf" | "x.zip" | "x.7z")
                {
                    for station in [false, true] {
                        let request = if station {
                            // 驿站身份查询也不得先于网络权限.
                            provider.request_station_pane(
                                entry(name),
                                64,
                                StationSource::Path(xfm_platform::FileId(1, 2)),
                                0,
                                false,
                            )
                        } else {
                            provider.request_pane(entry(name), 64, false)
                        };
                        assert!(
                            matches!(request.recv_blocking(), Ok(Output::Network(s)) if s == reason)
                        );
                        assert!(request.recv_blocking().is_err());
                    }
                } else {
                    expect_both(&provider, entry(name), reason);
                }
            }
        }
    }

    #[test]
    fn pane_rejects_unsafe_names_and_attributes_without_probing_the_path() {
        let probe = Probe {
            ui: thread::current().id(),
            location: PreviewAccess::Local,
            pdf_closed: None,
        };
        for path in ["x.txt", r"Z:\NUL.txt", r"Z:\a\..\x.txt", r"Z:\x:stream"] {
            let mut item = entry("x.txt");
            item.path = path.into();
            assert_eq!(scope(&probe, &item), Err(tr("此路径不支持预览")));
        }
        let mut item = entry("x.txt");
        item.symlink = true;
        assert_eq!(scope(&probe, &item), Err(tr("链接, 未访问目标")));
        item.symlink = false;
        let attrs = xfm_core::Attributes::default();
        item.details.attributes = Some(xfm_core::Attributes {
            link: true,
            ..attrs
        });
        assert_eq!(scope(&probe, &item), Err(tr("链接, 未访问目标")));
        item.details.attributes = Some(xfm_core::Attributes {
            offline: true,
            ..attrs
        });
        assert_eq!(scope(&probe, &item), Err(tr("离线项目, 未下载内容")));
    }

    struct Pdf(mpsc::Sender<()>);
    impl Drop for Pdf {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    impl PdfPreview for Pdf {
        fn count(&self) -> u32 {
            2
        }
        fn page(&self, index: u32, _: u32) -> Option<PreviewBitmap> {
            (index < 2).then(|| PreviewBitmap {
                source: (100, 50),
                width: 2,
                height: 1,
                bgra: vec![0; 8],
            })
        }
    }

    #[test]
    fn pane_pages_cancel_even_with_old_controls_and_media_remains_silent() {
        let (send, closed) = mpsc::channel();
        let provider = Provider::start(
            Arc::new(Probe {
                ui: thread::current().id(),
                location: PreviewAccess::Local,
                pdf_closed: Some(send),
            }),
            Arc::new,
        )
        .unwrap();
        let output = provider.request_pane(entry("x.pdf"), 64, true);
        let Output::Pdf(2, controls) = output.recv_blocking().unwrap() else {
            panic!()
        };
        assert!(output.is_empty());
        for index in [1, 2, 0] {
            let request = PdfPage {
                index,
                edge: 64,
                turns: 1,
            };
            controls.send_blocking(request).unwrap();
            let Output::Page(returned, result) = output.recv_blocking().unwrap() else {
                panic!()
            };
            assert_eq!(returned, request);
            if index == 2 {
                assert!(result.is_none());
            } else {
                let (frame, source) = result.unwrap();
                assert_eq!(frame.dimensions(), (1, 2));
                assert_eq!(source, (100, 50));
            }
        }
        output.close();
        closed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(controls.is_closed());
        expect_both(&provider, entry("x.MP3"), tr("音频"));
        expect_both(&provider, entry("x.mp4"), tr("视频"));
        expect_info(
            provider.request_pane(entry("x.unknown"), 64, false),
            tr("文件信息"),
        );
    }

    #[test]
    fn station_pane_rejects_local_files_without_verified_identity() {
        let provider = Provider::start(
            Arc::new(Probe {
                ui: thread::current().id(),
                location: PreviewAccess::Local,
                pdf_closed: None,
            }),
            Arc::new,
        )
        .unwrap();
        for name in ["x.txt", "x.pdf", "x.ico", "x.zip"] {
            let source = StationSource::Path(xfm_platform::FileId(1, 2));
            expect_info(
                provider.request_station_pane(entry(name), 64, source, 16, true),
                tr("来源已变化或无法访问, 请重新核对"),
            );
        }
    }
}
