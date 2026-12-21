use std::{
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Media::{
        Core::MediaSource,
        Playback::{MediaPlaybackState, MediaPlayer},
    },
    Storage::{
        FileProperties::{ThumbnailMode, ThumbnailOptions},
        StorageFile,
        Streams::{DataReader, IRandomAccessStream},
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, Interface, Result},
};
use xfm_platform::{MediaControl, Playback, PlaybackState, PreviewBitmap, Track};

// 运行时和对象由同一条预览工作线程独占, 不将原生对象传入 UI
pub(super) struct Runtime(std::marker::PhantomData<std::rc::Rc<()>>);
impl Runtime {
    pub(super) fn new() -> Result<Self> {
        // 仅在后台线程初始化 MTA, 成功后由 Drop 配对释放
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        Ok(Self(std::marker::PhantomData))
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        // Runtime 是持有者的最后一个字段, 释放时同线程 WinRT 对象已销毁
        unsafe { RoUninitialize() }
    }
}
pub(super) fn preview_file(path: &Path) -> Result<StorageFile> {
    if !super::preview::access(path).readable() {
        return Err(windows::core::Error::from(
            windows::Win32::Foundation::E_ACCESSDENIED,
        ));
    }
    StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.get()
}
pub(super) fn bytes(stream: &IRandomAccessStream, limit: u64) -> Option<Vec<u8>> {
    let len = stream.Size().ok()?;
    if len == 0 || len > limit {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    let load: windows_future::IAsyncOperation<u32> =
        reader.LoadAsync(len as u32).ok()?.cast().ok()?;
    if load.get().ok()? != len as u32 {
        return None;
    }
    let mut data = vec![0; len as usize];
    reader.ReadBytes(&mut data).ok()?;
    Some(data)
}
fn cover(file: &StorageFile) -> Option<PreviewBitmap> {
    let thumb = file
        .GetThumbnailAsync(
            ThumbnailMode::MusicView,
            384,
            ThumbnailOptions::ResizeThumbnail,
        )
        .ok()?
        .get()
        .ok()?;
    let data = bytes(&thumb.cast().ok()?, 4 * 1024 * 1024)?;
    super::preview::decode(&data, 384)
}

struct Player {
    inner: MediaPlayer,
    failed: Arc<AtomicBool>,
    token: i64,
    surface: Option<video::Surface>,
    _session: Option<Box<dyn std::any::Any>>,
    _runtime: Runtime,
}
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.inner.RemoveMediaFailed(self.token);
        let _ = self.inner.Pause();
        let _ = self.inner.Close();
    }
}

pub(super) fn open(path: &Path, mime: &str) -> Result<(Track, Box<dyn Playback>)> {
    let runtime = Runtime::new()?;
    let file = preview_file(path)?;
    let stream: IRandomAccessStream = file.OpenReadAsync()?.get()?.cast()?;
    play(runtime, Some(file), stream, None, mime)
}
mod native;
mod video;
pub(super) fn device(
    id: &str,
    token: &str,
    name: &str,
    len: u64,
    modified: u64,
    mime: &str,
) -> io::Result<(Track, Box<dyn Playback>)> {
    let runtime = Runtime::new()?;
    let (session, stream) = super::portable::media_stream(id, token, name, len, modified)?;
    Ok(play(runtime, None, stream, Some(Box::new(session)), mime)?)
}
fn play(
    runtime: Runtime,
    file: Option<StorageFile>,
    stream: IRandomAccessStream,
    mut session: Option<Box<dyn std::any::Any>>,
    mime: &str,
) -> Result<(Track, Box<dyn Playback>)> {
    if mime.starts_with("video/") {
        if let Ok(player) = native::Native::open(&stream, mime, &mut session)
            .inspect_err(|e| eprintln!("MF unavailable: {e:?}"))
        {
            return Ok((
                Track {
                    title: String::new(),
                    artist: String::new(),
                    album: String::new(),
                    bitrate: 0,
                    cover: None,
                },
                Box::new(player),
            ));
        }
        stream.Seek(0)?;
    }
    let source = MediaSource::CreateFromStream(&stream, &HSTRING::from(mime))?;
    let inner = MediaPlayer::new()?;
    if mime.starts_with("video/") {
        inner.SetIsVideoFrameServerEnabled(true)?;
    }
    inner.SetAutoPlay(false)?;
    inner.SetVolume(0.5)?;
    inner.CommandManager()?.SetIsEnabled(false)?;
    let failed = Arc::new(AtomicBool::new(false));
    let flag = failed.clone();
    let token = inner.MediaFailed(&TypedEventHandler::new(move |_, _| {
        flag.store(true, Ordering::Release);
        Ok(())
    }))?;
    let player = Player {
        inner,
        token,
        failed,
        surface: None,
        _session: session,
        _runtime: runtime,
    };
    player.inner.SetSource(&source)?;
    let mut track = Track {
        title: String::new(),
        artist: String::new(),
        album: String::new(),
        bitrate: 0,
        cover: None,
    };

    if let Some(file) = file {
        if let Ok(music) = file
            .Properties()
            .and_then(|p| p.GetMusicPropertiesAsync())
            .and_then(|task| task.get())
        {
            track.title = music.Title().unwrap_or_default().to_string_lossy();
            track.artist = music.Artist().unwrap_or_default().to_string_lossy();
            track.album = music.Album().unwrap_or_default().to_string_lossy();
            track.bitrate = music.Bitrate().unwrap_or_default();
        }
        track.cover = cover(&file);
    }
    Ok((track, Box::new(player)))
}
impl Player {
    fn get_state(&self) -> Result<PlaybackState> {
        let session = self.inner.PlaybackSession()?;
        let state = session.PlaybackState()?;
        let ready = matches!(
            state,
            MediaPlaybackState::Playing | MediaPlaybackState::Paused
        );
        Ok(PlaybackState {
            ready,
            playing: state == MediaPlaybackState::Playing,
            position: session.Position()?.Duration.max(0) as f64 / 1e7,
            duration: session.NaturalDuration()?.Duration.max(0) as f64 / 1e7,
            seekable: session.CanSeek()?,
            volume: self.inner.Volume()?,
        })
    }
    fn apply(&self, cmd: MediaControl) -> Result<()> {
        let session = self.inner.PlaybackSession()?;
        match cmd {
            MediaControl::Toggle if session.PlaybackState()? == MediaPlaybackState::Playing => {
                self.inner.Pause()
            }
            MediaControl::Toggle => self.inner.Play(),
            MediaControl::Pause => self.inner.Pause(),
            MediaControl::Seek(f) if f.is_finite() && session.CanSeek()? => {
                let total = session.NaturalDuration()?.Duration;
                if total > 0 {
                    session.SetPosition(TimeSpan {
                        Duration: (f.clamp(0., 1.) * total as f64) as i64,
                    })?;
                }
                Ok(())
            }
            MediaControl::Volume(f) if f.is_finite() => self.inner.SetVolume(f.clamp(0., 1.)),
            _ => Ok(()),
        }
    }
}
impl Playback for Player {
    fn frame(&mut self) -> io::Result<Option<PreviewBitmap>> {
        if self.surface.is_none() {
            self.surface = video::Surface::new(&self.inner)?
        }
        self.surface
            .as_ref()
            .map(|s| s.capture(&self.inner).map_err(io::Error::other))
            .transpose()
    }
    fn state(&mut self) -> io::Result<PlaybackState> {
        if self.failed.load(Ordering::Acquire) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.get_state().map_err(io::Error::other)
    }
    fn control(&mut self, c: MediaControl) -> io::Result<()> {
        self.apply(c).map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn silent_wav_opens_seeks_and_releases() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("预览样本.wav");
        let mut wav = b"RIFF".to_vec();
        wav.extend(32036u32.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend([1, 0, 1, 0]);
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend(32000u32.to_le_bytes());
        wav.resize(32044, 0);
        use std::io::Write;
        std::fs::File::create_new(&path)
            .unwrap()
            .write_all(&wav)
            .unwrap();
        let result = open(&path, "audio/wav");
        let (_, mut p) = result.unwrap();
        for _ in 0..150 {
            if p.state().unwrap().ready {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let state = p.state().unwrap();
        assert!(state.ready && !state.playing && (state.duration - 2.).abs() < 0.01);
        p.control(MediaControl::Volume(0.)).unwrap();
        p.control(MediaControl::Seek(0.5)).unwrap();
        p.control(MediaControl::Toggle).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(180));
        let state = p.state().unwrap();
        assert!(state.playing && state.position > 0.95 && state.volume == 0.);
        p.control(MediaControl::Toggle).unwrap();
        drop(p);
        std::fs::remove_file(path).unwrap();
    }
}
