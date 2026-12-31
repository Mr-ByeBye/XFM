use super::Output;
use async_channel::Sender;
use std::{
    path::Path,
    time::{Duration, Instant},
};
use xfm_platform::{Platform, PlaybackState};
pub fn is_video(ext: &str) -> bool {
    matches!(
        ext,
        "avi"
            | "mkv"
            | "mp4"
            | "m4v"
            | "mov"
            | "wmv"
            | "webm"
            | "flv"
            | "m2ts"
            | "mpg"
            | "mpeg"
            | "3gp"
            | "ogv"
            | "vob"
            | "rmvb"
            | "mts"
            | "asf"
            | "m2v"
            | "f4v"
    )
}
pub fn mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "aiff" | "aif" => "audio/aiff",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wma" => "audio/x-ms-wma",
        _ => return None,
    })
}
pub fn playback_mime(ext: &str) -> Option<&'static str> {
    mime(ext).or_else(|| {
        is_video(ext).then_some(match ext {
            "webm" => "video/webm",
            "mkv" => "video/x-matroska",
            "avi" => "video/x-msvideo",
            "mov" => "video/quicktime",
            "wmv" => "video/x-ms-wmv",
            "mpeg" | "mpg" => "video/mpeg",
            "mts" | "m2ts" => "video/mp2t",
            _ => "video/mp4",
        })
    })
}

use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use xfm_platform::{MediaControl, Playback, Track, VideoFrame, VideoTarget};

pub enum Event {
    Open(Box<Track>, Arc<Controller>),
    Update(PlaybackState, Option<VideoFrame>),
}

#[derive(Default)]
struct Pending {
    action: Option<MediaControl>,
    seek: Option<f64>,
    volume: Option<f64>,
}

pub struct Controller {
    pending: Mutex<Pending>,
    wake: mpsc::SyncSender<()>,
    closed: AtomicBool,
    size: AtomicU64,
    pub shared_failed: Arc<AtomicBool>,
    pub video: bool,
}
impl Controller {
    pub fn resize(&self, width: u32, height: u32) {
        let size = (u64::from(width) << 32) | u64::from(height);
        if self.size.swap(size, Ordering::Relaxed) != size {
            let _ = self.wake.try_send(());
        }
    }
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
    }
    pub fn send(self: &Arc<Self>, cmd: MediaControl) {
        // 只有明确点击播放才切换当前音源, 准备首帧不会中断另一个窗口
        static ACTIVE: Mutex<Weak<Controller>> = Mutex::new(Weak::new());
        if matches!(cmd, MediaControl::Toggle)
            && let Ok(mut active) = ACTIVE.lock()
        {
            if let Some(old) = active.upgrade()
                && !Arc::ptr_eq(&old, self)
            {
                old.enqueue(MediaControl::Pause);
            }
            *active = Arc::downgrade(self);
        }
        self.enqueue(cmd);
    }
    fn enqueue(&self, cmd: MediaControl) {
        if let Ok(mut p) = self.pending.lock() {
            match cmd {
                MediaControl::Seek(x) => p.seek = Some(x),
                MediaControl::Volume(x) => p.volume = Some(x),
                _ => p.action = Some(cmd),
            }
        }
        let _ = self.wake.try_send(());
    }
}

pub(super) fn run<I>(
    platform: &dyn Platform,
    path: &Path,
    mime: &str,
    out: &Sender<Output<I>>,
) -> Option<()> {
    let player = platform.open_media(path, mime).ok()?;
    stream(
        player,
        mime.starts_with("video/"),
        || out.is_closed(),
        |event| out.send_blocking(Output::Media(event)).is_ok(),
    )
}

/// 本地,授权网络文件和便携设备共用同一播放循环. 不在持锁期间等待媒体或 UI
pub fn stream(
    (track, mut player): (Track, Box<dyn Playback>),
    video: bool,
    closed: impl Fn() -> bool,
    send: impl Fn(Event) -> bool,
) -> Option<()> {
    let (wake, rx) = mpsc::sync_channel(1);
    let control = Arc::new(Controller {
        pending: Mutex::default(),
        wake,
        closed: AtomicBool::new(false),
        size: AtomicU64::new((640u64 << 32) | 360),
        shared_failed: Arc::default(),
        video,
    });
    if closed() || !send(Event::Open(Box::new(track), control.clone())) {
        return Some(());
    }
    let start = Instant::now();
    let mut last = None;
    let mut framed = false;
    let mut poll_until = start + Duration::from_secs(1);
    let mut previous = None;
    let mut update = start;
    while !closed() && !control.closed.load(Ordering::Acquire) {
        let p = std::mem::take(&mut *control.pending.lock().ok()?);
        if p.seek.is_some() || p.action.is_some() {
            poll_until =
                Instant::now() + Duration::from_millis(if p.seek.is_some() { 2000 } else { 650 });
        }
        for cmd in [
            p.volume.map(MediaControl::Volume),
            p.seek.map(MediaControl::Seek),
            p.action,
        ]
        .into_iter()
        .flatten()
        {
            player.control(cmd).ok()?;
        }
        let state = player.state().ok()?;
        let size = control.size.load(Ordering::Relaxed);
        let target = VideoTarget {
            width: (size >> 32) as u32,
            height: size as u32,
            shared: !control.shared_failed.load(Ordering::Acquire),
        };
        let changed = previous != Some(target);
        previous = Some(target);
        let frame = if video
            && state.ready
            && (!framed || state.playing || changed || Instant::now() < poll_until)
        {
            player.video_frame(target).ok()?
        } else {
            None
        };
        if matches!(frame, Some(VideoFrame::Bitmap(_))) {
            control.shared_failed.store(true, Ordering::Release);
        }
        framed |= frame.is_some() || (!video && state.ready);
        if !framed && start.elapsed() > Duration::from_secs(10) {
            return None;
        }
        if frame.is_some()
            || (state.ready
                && last != Some(state)
                && (last.is_none_or(|s: PlaybackState| {
                    s.playing != state.playing || s.volume != state.volume
                }) || update.elapsed() >= Duration::from_millis(80)))
        {
            last = Some(state);
            update = Instant::now();
            if !send(Event::Update(state, frame)) {
                break;
            }
        }
        let delay = if !framed {
            12
        } else if video && (Instant::now() < poll_until || state.playing) {
            if target.shared { 7 } else { 32 }
        } else if state.playing {
            80
        } else if Instant::now() >= poll_until {
            // 暂停后仍可由播放, 拖动, 改变尺寸或关闭立即唤醒
            1000
        } else {
            250
        };
        let _ = rx.recv_timeout(Duration::from_millis(delay));
    }
    Some(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn controller() -> Arc<Controller> {
        let (wake, _) = mpsc::sync_channel(1);
        Arc::new(Controller {
            pending: Mutex::default(),
            wake,
            closed: AtomicBool::new(false),
            size: AtomicU64::new(0),
            shared_failed: Arc::default(),
            video: true,
        })
    }
    #[test]
    fn rapid_seeking_keeps_last_position_volume_and_play_intent() {
        let c = controller();
        c.send(MediaControl::Toggle);
        c.send(MediaControl::Volume(0.3));
        for i in 0..=1000 {
            c.send(MediaControl::Seek(i as f64 / 1000.));
        }
        let p = c.pending.lock().unwrap();
        assert_eq!(p.seek, Some(1.));
        assert_eq!(p.volume, Some(0.3));
        assert!(matches!(p.action, Some(MediaControl::Toggle)));
        drop(p);
        let other = controller();
        other.send(MediaControl::Volume(0.8));
        assert!(matches!(
            c.pending.lock().unwrap().action,
            Some(MediaControl::Toggle)
        ));
        other.send(MediaControl::Toggle);
        assert!(matches!(
            c.pending.lock().unwrap().action,
            Some(MediaControl::Pause)
        ));
    }

    #[test]
    fn prepared_audio_never_plays_without_user_input() {
        struct Silent;
        impl Playback for Silent {
            fn state(&mut self) -> std::io::Result<PlaybackState> {
                Ok(PlaybackState {
                    ready: true,
                    playing: false,
                    position: 0.,
                    duration: 2.,
                    volume: 0.5,
                    seekable: true,
                })
            }
            fn control(&mut self, _: MediaControl) -> std::io::Result<()> {
                panic!("no auto-play")
            }
        }
        let track = Track {
            title: String::new(),
            album: String::new(),
            artist: String::new(),
            bitrate: 0,
            cover: None,
        };
        let updates = std::cell::Cell::new(0);
        stream(
            (track, Box::new(Silent)),
            false,
            || false,
            |event| {
                if let Event::Update(state, None) = event {
                    assert!(!state.playing);
                    updates.set(updates.get() + 1);
                    return false;
                }
                true
            },
        )
        .unwrap();
        assert_eq!(updates.get(), 1)
    }

    #[test]
    fn media_routing_keeps_source_files_and_video_separate() {
        assert!(is_video("mkv"));
        assert_eq!(playback_mime("mkv"), Some("video/x-matroska"));
        assert_eq!(playback_mime("ts"), None);
        assert!(!is_video("ts"));
        assert!(mime("mkv").is_none());
        assert_eq!(mime("flac"), Some("audio/flac"));
        assert_eq!(mime("aiff"), Some("audio/aiff"));
        assert_eq!(mime("aif"), mime("aiff"));
    }
}
