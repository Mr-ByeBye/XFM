//! 目录图片,缩略图和单图共享现有 Provider 的有界队列和取消机制.
//! 目录授权不修改普通文件的自动预览策略, 切换目录必须重新判定.
use super::*;
use crate::album::{self, Album};
use xfm_core::tr;
use xfm_filesystem::preview::{Summary, summary};

impl<I: Clone + Send + 'static> Provider<I> {
    pub fn request_folder(
        &self,
        entry: Entry,
        options: PaneOptions,
        automatic: bool,
    ) -> Receiver<Output<I>> {
        let hidden = options.show_hidden;
        self.enqueue(entry, 0, Target::Album(options, automatic), 0, hidden)
    }

    pub fn request_photo(
        &self,
        album: Arc<Album>,
        index: usize,
        edge: u32,
        icon_size: u32,
        embedded: bool,
    ) -> Option<Receiver<Output<I>>> {
        let entry = album.images.get(index)?.clone();
        let opts = embedded.then(|| PaneOptions {
            manual: true,
            ..Default::default()
        });
        Some(self.enqueue(
            entry,
            edge,
            Target::Photo(album, index, opts),
            icon_size,
            false,
        ))
    }
}

impl<I> Request<I> {
    pub(super) fn album(&self, platform: &dyn Platform, options: &PaneOptions, automatic: bool) {
        let cancel = || self.out.is_closed();
        let send = |value| {
            let _ = self.out.send_blocking(value);
        };
        let expected = match &options.station {
            Some(StationSource::Path(id)) => Some(*id),
            Some(StationSource::Clipboard(_)) => {
                return send(Output::Info(None, tr("此路径不支持预览")));
            }
            None => None,
        };
        let remote = match pane::scope(platform, &self.file) {
            Ok(access) => access == PreviewAccess::Network,
            Err(reason) => return send(Output::Info(None, reason)),
        };
        if remote {
            if !automatic && !options.manual {
                return send(Output::Network(tr("网络文件夹, 未自动加载图片")));
            }
            send(Output::NetworkSource);
            if !options.manual {
                let start = std::time::Instant::now();
                let delay = Duration::from_millis(u64::from(options.network.delay_ms.min(800)));
                while let Some(left) = delay.checked_sub(start.elapsed()) {
                    if cancel() {
                        return;
                    }
                    std::thread::sleep(left.min(Duration::from_millis(12)));
                }
            }
        }
        // 本地目录保留原有可展开的摘要. 与图片清单共用目录身份, 用户可随时切回目录树.
        let tree = if remote {
            None
        } else {
            match summary(platform, &self.file, expected, options.show_hidden, cancel) {
                Ok(tree @ Summary::Folder { .. }) => Some(tree),
                Ok(Summary::Status(reason)) => return send(Output::Info(None, reason)),
                _ => return send(Output::Info(None, tr("无法读取预览, 请检查来源和读取权限"))),
            }
        };
        let identity = match &tree {
            Some(Summary::Folder { id, .. }) => Some(*id),
            _ => expected,
        };
        // 混合目录先交付树. 切到照片墙才构建完整清单
        if !options.restore_album
            && let Some(Summary::Folder {
                id, items, more, ..
            }) = &tree
            && items
                .iter()
                .any(|e| e.kind == Kind::File && !album::local_media(&e.path))
        {
            let id = *id;
            let probe = *more
                || items
                    .iter()
                    .any(|e| e.kind == Kind::File && album::local_media(&e.path));
            if let Some(value) = tree {
                send(Output::Summary(value));
            }
            if probe
                && !cancel()
                && let Ok(first) = xfm_filesystem::preview::album::first_media(
                    platform,
                    &self.file,
                    id,
                    options.show_hidden,
                    cancel,
                    album::local_media,
                )
                && !first.images.is_empty()
                && !cancel()
            {
                send(Output::Album(Arc::new(first), None));
            }
            return;
        }
        let result = album::scan(
            platform,
            &self.file,
            identity,
            options.show_hidden,
            remote,
            cancel,
        );
        if cancel() {
            return;
        }
        match result {
            Ok(list) if !list.images.is_empty() => send(Output::Album(Arc::new(list), tree)),
            Ok(list) => {
                if let Some(tree) = tree {
                    send(Output::Summary(tree));
                } else {
                    let label = if list.truncated {
                        "已达枚举上限, 仅显示部分图片"
                    } else {
                        "当前文件夹没有可预览的图片"
                    };
                    send(Output::Info(None, tr(label)));
                }
            }
            Err(reason) => send(Output::Info(None, tr(reason))),
        }
    }
}
