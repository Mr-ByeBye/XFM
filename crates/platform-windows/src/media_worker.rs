use std::{
    ffi::OsString,
    io::{self, ErrorKind, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc,
        mpsc::{self, SyncSender},
    },
    time::Duration,
};
use xfm_platform::{
    MediaControl, Playback, PlaybackState, PreviewBitmap, Track, VideoFrame, VideoTarget,
};

const FLAG: &str = "--xfm-private-media-worker";
fn read<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut data = [0; N];
    r.read_exact(&mut data)?;
    Ok(data)
}
fn string(r: &mut impl Read) -> io::Result<String> {
    let len = u16::from_le_bytes(read(r)?);
    let mut data = vec![0; len as usize];
    r.read_exact(&mut data)?;
    String::from_utf8(data).map_err(|_| ErrorKind::InvalidData.into())
}
fn send_text(w: &mut impl Write, s: &str) -> io::Result<()> {
    let n = s.floor_char_boundary(16384.min(s.len()));
    w.write_all(&(n as u16).to_le_bytes())?;
    w.write_all(&s.as_bytes()[..n])
}
fn send_image(w: &mut impl Write, frame: Option<PreviewBitmap>) -> io::Result<()> {
    if let Some(image) = frame {
        w.write_all(&image.width.to_le_bytes())?;
        w.write_all(&image.height.to_le_bytes())?;
        w.write_all(&image.bgra)
    } else {
        w.write_all(&0u32.to_le_bytes())
    }
}
fn image(r: &mut impl Read) -> io::Result<Option<PreviewBitmap>> {
    let width = u32::from_le_bytes(read(r)?);
    if width == 0 {
        return Ok(None);
    }
    let height = u32::from_le_bytes(read(r)?);
    if width > 1280 || height == 0 || height > 1280 {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bgra = vec![0; (width * height * 4) as usize];
    r.read_exact(&mut bgra)?;
    Ok(Some(PreviewBitmap {
        width,
        height,
        source: (width, height),
        bgra,
    }))
}

// 仅通过父进程提供的匿名管道交换路径, 控制消息和有限大小的帧. 不创建服务或临时媒体文件
fn serve(input: &mut impl Read, out: &mut impl Write) -> io::Result<()> {
    let mime = string(input)?;
    if !mime.starts_with("audio/") && !mime.starts_with("video/") {
        return Err(ErrorKind::InvalidData.into());
    }
    let len = u16::from_le_bytes(read(input)?) as usize;
    let (track, mut player) = if len == 0 {
        let device = string(input)?;
        let token = string(input)?;
        let name = string(input)?;
        let bytes = u64::from_le_bytes(read(input)?);
        let modified = u64::from_le_bytes(read(input)?);
        super::media::device(&device, &token, &name, bytes, modified, &mime)?
    } else {
        let mut name = vec![0; len * 2];
        input.read_exact(&mut name)?;
        let units = name
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect::<Vec<_>>();
        let path = PathBuf::from(OsString::from_wide(&units));
        super::media::open(&path, &mime).map_err(io::Error::other)?
    };
    for s in [track.title, track.artist, track.album] {
        send_text(out, &s)?;
    }
    out.write_all(&track.bitrate.to_le_bytes())?;
    send_image(out, track.cover)?;
    out.flush()?;
    let mut exported: Option<Arc<OwnedHandle>> = None;
    while let Ok([code]) = read(input) {
        match code {
            0 => break,
            1 => player.control(MediaControl::Toggle)?,
            7 => player.control(MediaControl::Pause)?,
            2 | 3 => {
                let f = f64::from_le_bytes(read(input)?);
                if !f.is_finite() {
                    return Err(ErrorKind::InvalidData.into());
                }
                player.control(if code == 2 {
                    MediaControl::Seek(f)
                } else {
                    MediaControl::Volume(f)
                })?;
            }
            6 => {
                let width = u32::from_le_bytes(read(input)?);
                let height = u32::from_le_bytes(read(input)?);
                let shared = read::<1>(input)? == [1];
                match player.video_frame(VideoTarget {
                    width,
                    height,
                    shared,
                })? {
                    None => out.write_all(&[0])?,
                    Some(VideoFrame::Bitmap(frame)) => {
                        exported = None;
                        out.write_all(&[1])?;
                        send_image(out, Some(frame))?;
                    }
                    Some(VideoFrame::Texture {
                        handle,
                        size,
                        source,
                        id,
                    }) => {
                        if exported
                            .as_ref()
                            .is_none_or(|old| !Arc::ptr_eq(old, &handle))
                        {
                            out.write_all(&[2])?;
                            out.write_all(&(handle.as_raw_handle() as usize as u64).to_le_bytes())?;
                            exported = Some(handle);
                        } else {
                            out.write_all(&[3])?;
                        }
                        for n in [size.0, size.1, source.0, source.1] {
                            out.write_all(&n.to_le_bytes())?;
                        }
                        out.write_all(&id.to_le_bytes())?;
                    }
                }
                out.flush()?;
            }
            5 => {
                send_image(out, player.frame()?)?;
                out.flush()?;
            }
            4 => {
                let state = player.state()?;
                out.write_all(&[
                    state.ready.into(),
                    state.playing.into(),
                    state.seekable.into(),
                ])?;
                for f in [state.position, state.duration, state.volume] {
                    out.write_all(&f.to_le_bytes())?
                }
                out.flush()?;
            }
            _ => return Err(ErrorKind::InvalidData.into()),
        }
    }
    Ok(())
}

pub fn run_if_requested() -> bool {
    if std::env::args_os().nth(1).is_none_or(|arg| arg != FLAG) {
        return false;
    }
    crate::worker_ready();
    let mut output = io::BufWriter::new(io::stdout().lock());
    if let Err(error) = serve(&mut io::stdin().lock(), &mut output) {
        eprintln!("Media: {error:?}");
        std::process::exit(2)
    }
    true
}

struct Remote {
    process: OwnedHandle,
    texture: Option<Arc<OwnedHandle>>,
    input: ChildStdin,
    output: ChildStdout,
    heartbeat: SyncSender<()>,
}
impl Drop for Remote {
    fn drop(&mut self) {
        let _ = self.input.write_all(&[0]);
    }
}

pub(super) fn open(path: &Path, mime: &str) -> io::Result<(Track, Box<dyn Playback>)> {
    launch(path, mime, None)
}
pub(super) fn device(
    id: &str,
    item: &xfm_platform::PortableEntry,
    mime: &str,
) -> io::Result<(Track, Box<dyn Playback>)> {
    launch(Path::new(""), mime, Some((id, item)))
}
// 由监护线程持有非继承作业. 主进程异常退出时, 解码器即便阻塞在驱动内也不继续播放
fn media_job(child: &std::process::Child) -> io::Result<OwnedHandle> {
    use windows::{
        Win32::{Foundation::HANDLE, System::JobObjects::*},
        core::PCWSTR,
    };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: 作业仅关联本轮创建的媒体子进程, 在发送第一条打开命令前完成
    unsafe {
        let job = OwnedHandle::from_raw_handle(CreateJobObjectW(None, PCWSTR::null())?.0);
        let handle = HANDLE(job.as_raw_handle());
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
        AssignProcessToJobObject(handle, HANDLE(child.as_raw_handle()))?;
        Ok(job)
    }
}
// WinRT 拒绝普通路径中的正斜线.只处理标准盘符与 UNC, 不改设备或扩展路径.
fn playback_path(path: &Path) -> Vec<u16> {
    use std::path::{Component, Prefix};
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if let Some(Component::Prefix(p)) = path.components().next()
        && matches!(p.kind(), Prefix::Disk(_) | Prefix::UNC(_, _))
    {
        for c in &mut name {
            if *c == u16::from(b'/') {
                *c = u16::from(b'\\');
            }
        }
    }
    name
}

#[test]
fn media_path_preserves_device_paths_and_normalizes_drive_separators() {
    let normal = |s: &str| OsString::from_wide(&playback_path(Path::new(s)));
    assert_eq!(normal(r"D:\素材/样片 1.mp4"), r"D:\素材\样片 1.mp4");
    assert_eq!(normal(r"\\nas\clips/a.mov"), r"\\nas\clips\a.mov");
    let verbatim = r"\\?\D:\foo/bar.mp4";
    assert_eq!(normal(verbatim), verbatim);
    assert!(normal("").is_empty());
}

fn launch(
    path: &Path,
    mime: &str,
    device: Option<(&str, &xfm_platform::PortableEntry)>,
) -> io::Result<(Track, Box<dyn Playback>)> {
    let name = playback_path(path);
    let len = u16::try_from(name.len()).map_err(|_| ErrorKind::InvalidInput)?;
    let mut child = Command::new(std::env::current_exe()?)
        .arg(FLAG)
        .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    // 受限宿主可能禁止嵌套作业, 此时仍保留管道断开和超时回收
    let job = media_job(&child)
        .inspect_err(|e| eprintln!("XFM media job: {e}"))
        .ok();
    let (beat, rx) = mpsc::sync_channel(1);
    let mut remote = Remote {
        process: child.as_handle().try_clone_to_owned()?,
        texture: None,
        input: child.stdin.take().ok_or(ErrorKind::BrokenPipe)?,
        output: child.stdout.take().ok_or(ErrorKind::BrokenPipe)?,
        heartbeat: beat,
    };
    std::thread::Builder::new()
        .name("xfm-media-watch".into())
        .spawn(move || {
            let _job = job;
            while rx.recv_timeout(Duration::from_secs(12)).is_ok() {}
            // 仅回收本次启动的子进程. 解码器卡住时由系统解除管道等待
            for _ in 0..10 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = child.kill();
            let _ = child.wait();
        })?;
    send_text(&mut remote.input, mime)?;
    remote.input.write_all(&len.to_le_bytes())?;
    let bytes = name
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    remote.input.write_all(&bytes)?;
    if let Some((id, item)) = device {
        for s in [id, &item.id, &item.name] {
            if s.len() > 16384 {
                return Err(ErrorKind::InvalidInput.into());
            }
            send_text(&mut remote.input, s)?
        }
        remote
            .input
            .write_all(&item.bytes.ok_or(ErrorKind::InvalidData)?.to_le_bytes())?;
        let modified = item
            .modified
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        remote.input.write_all(&modified.to_le_bytes())?;
    }
    let output = &mut remote.output;
    let track = Track {
        title: string(output)?,
        artist: string(output)?,
        album: string(output)?,
        bitrate: u32::from_le_bytes(read(output)?),
        cover: image(output)?,
    };
    Ok((track, Box::new(remote)))
}

impl Playback for Remote {
    fn video_frame(&mut self, target: VideoTarget) -> io::Result<Option<VideoFrame>> {
        use windows::Win32::{
            Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE},
            System::Threading::GetCurrentProcess,
        };
        let mut packet = [0u8; 10];
        packet[0] = 6;
        packet[1..5].copy_from_slice(&target.width.to_le_bytes());
        packet[5..9].copy_from_slice(&target.height.to_le_bytes());
        packet[9] = u8::from(target.shared);
        self.input.write_all(&packet)?;
        let out = &mut self.output;
        match read::<1>(out)?[0] {
            0 => return Ok(None),
            1 => {
                self.texture = None;
                return Ok(image(out)?.map(VideoFrame::Bitmap));
            }
            2 if target.shared => {
                let raw = u64::from_le_bytes(read(out)?);
                if raw == 0 || raw > isize::MAX as u64 {
                    return Err(ErrorKind::InvalidData.into());
                }
                let mut copy = HANDLE::default();
                // SAFETY: 从本次启动的媒体子进程复制非继承句柄, 生产者持有至下次请求
                // 主进程仅使用新句柄, 从不直接解引用或关闭管道传入的数值
                self.texture = Some(unsafe {
                    DuplicateHandle(
                        HANDLE(self.process.as_raw_handle()),
                        HANDLE(raw as _),
                        GetCurrentProcess(),
                        &mut copy,
                        0,
                        false,
                        DUPLICATE_SAME_ACCESS,
                    )?;
                    Arc::new(OwnedHandle::from_raw_handle(copy.0))
                });
            }
            3 if target.shared => (),
            _ => return Err(ErrorKind::InvalidData.into()),
        }
        let mut n = || read(out).map(u32::from_le_bytes);
        let size = (n()?, n()?);
        let source = (n()?, n()?);
        if size.0 == 0
            || size.1 == 0
            || size.0 > 4096
            || size.1 > 4096
            || source.0 == 0
            || source.1 == 0
        {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(Some(VideoFrame::Texture {
            handle: self.texture.clone().ok_or(ErrorKind::InvalidData)?,
            size,
            source,
            id: u64::from_le_bytes(read(out)?),
        }))
    }
    fn frame(&mut self) -> io::Result<Option<PreviewBitmap>> {
        self.input.write_all(&[5])?;
        image(&mut self.output)
    }
    fn state(&mut self) -> io::Result<PlaybackState> {
        let _ = self.heartbeat.try_send(());
        self.input.write_all(&[4])?;
        let output = &mut self.output;
        let [ready, playing, seekable] = read(output)?;
        Ok(PlaybackState {
            ready: ready != 0,
            playing: playing != 0,
            seekable: seekable != 0,
            position: f64::from_le_bytes(read(output)?),
            duration: f64::from_le_bytes(read(output)?),
            volume: f64::from_le_bytes(read(output)?),
        })
    }
    fn control(&mut self, cmd: MediaControl) -> io::Result<()> {
        match cmd {
            MediaControl::Toggle => self.input.write_all(&[1]),
            MediaControl::Pause => self.input.write_all(&[7]),
            MediaControl::Seek(f) | MediaControl::Volume(f) => {
                self.input
                    .write_all(&[if matches!(cmd, MediaControl::Seek(_)) {
                        2
                    } else {
                        3
                    }])?;
                self.input.write_all(&f.to_le_bytes())
            }
        }
    }
}
