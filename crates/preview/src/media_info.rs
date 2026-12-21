//! 音视频信息由同一可执行文件的短生命周期子进程读取.
//! 只向界面传递受限的技术参数, 不回传文件路径或原始标签.
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    path::Path,
    sync::{Weak, mpsc},
    time::{Duration, Instant},
};
use vuio_media_info::{ContainerFormat, MediaReport};

const FLAG: &str = "--xfm-media-info";
const LIMIT: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize, Debug)]
pub struct Report {
    pub summary: Vec<String>,
    pub groups: Vec<Group>,
    pub full: String,
}
#[derive(Serialize, Deserialize, Debug)]
pub struct Group {
    pub name: String,
    pub fields: Vec<(String, String)>,
}
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(512)
        .collect::<String>()
        .trim()
        .to_owned()
}
fn rate(b: u64) -> String {
    if b >= 1_000_000 {
        format!("{:.2} Mbps", b as f64 / 1e6)
    } else {
        format!("{:.1} kbps", b as f64 / 1000.)
    }
}
impl Group {
    fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            fields: Vec::new(),
        }
    }
    fn add(&mut self, key: &str, value: impl AsRef<str>) {
        let value = clean(value.as_ref());
        if !value.is_empty() && !matches!(value.as_str(), "Unknown" | "Unspecified" | "und") {
            self.fields.push((key.into(), value));
        }
    }
    fn opt(&mut self, key: &str, value: Option<&str>) {
        if let Some(v) = value {
            self.add(key, v);
        }
    }
    pub fn text(&self) -> String {
        let mut s = self.name.clone();
        for (k, v) in &self.fields {
            s.push_str(&format!("\r\n{k:<32} : {v}"))
        }
        s
    }
}
fn clock(ms: f64) -> String {
    let ms = ms.round() as u64;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3600000,
        ms / 60000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn project(m: MediaReport) -> Option<Report> {
    let audio_only = m.videos.is_empty();
    if m.track_count() > 256 || m.menus.iter().map(|m| m.chapters.len()).sum::<usize>() > 4096 {
        return None;
    }
    let mut summary = Vec::new();
    if let Some(video) = m.videos.first() {
        summary.push(video.format.display_name().to_string());
        if let Some(profile) = &video.format_profile {
            summary[0].push(' ');
            summary[0].push_str(&clean(profile));
        }
        if video.width > 0 && video.height > 0 {
            summary.push(format!("{} × {}", video.width, video.height));
        }
        if let Some(fps) = video.frame_rate.filter(|v| v.is_finite() && *v > 0.) {
            summary.push(format!(
                "{} FPS",
                format!("{fps:.3}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
            ));
        }
        if let Some(hdr) = &video.hdr_format {
            summary.push(clean(hdr));
        }
    } else {
        let audio = m.audios.first()?;
        let mut codec = audio.format.display_name().to_owned();
        if let Some(p) = audio.format_profile.as_deref()
            && !p.is_empty()
            && !codec.contains(p)
        {
            codec.push(' ');
            codec.push_str(&clean(p));
        }
        summary.push(codec);
        if audio.sampling_rate > 0 {
            summary.push(format!("{} kHz", audio.sampling_rate as f64 / 1000.));
        }
        if let Some(depth) = audio.bit_depth.filter(|v| *v > 0) {
            summary.push(format!("{depth} bit"));
        }
        if audio.channels > 0 {
            summary.push(format!("{} ch", audio.channels));
        }
    }
    let mut g = Group::new("General");
    g.add("Format", m.general.format.display_name());
    g.opt("Format profile", m.general.format_profile.as_deref());
    g.opt("Codec ID", m.general.codec_id.as_deref());
    g.add("File size", format!("{} B", m.general.file_size));
    if let Some(d) = m.general.duration_ms.filter(|d| d.is_finite() && *d > 0.) {
        g.add("Duration", clock(d));
    }
    if let Some(b) = m.general.overall_bitrate.filter(|b| *b > 0) {
        g.add("Overall bit rate", rate(b));
        if !audio_only {
            summary.push(rate(b));
        }
    }
    if let Some(a) = m.audios.first()
        && audio_only
    {
        if let Some(rate_bps) = a
            .bit_rate
            .filter(|v| *v > 0)
            .or(m.general.overall_bitrate.filter(|v| *v > 0))
        {
            summary.push(rate(rate_bps));
        }
    } else if let Some(a) = m.audios.first() {
        let mut name = a.format.display_name().to_string();
        if let Some(layout) = &a.channel_layout {
            name.push(' ');
            name.push_str(layout.display_name());
        }
        summary.push(name);
    }
    let mut groups = vec![g];
    let mkv = matches!(
        m.general.format,
        ContainerFormat::Matroska | ContainerFormat::WebM
    );
    let flags = |g: &mut Group, default, forced| {
        if mkv {
            g.add("Default", if default { "Yes" } else { "No" });
            g.add("Forced", if forced { "Yes" } else { "No" });
        }
    };
    for (i, v) in m.videos.iter().enumerate() {
        let mut g = Group::new(&format!("Video #{}", i + 1));
        g.add("Format", v.format.display_name());
        g.opt("Format profile", v.format_profile.as_deref());
        g.opt("Level", v.format_level.as_deref());
        g.opt("Codec ID", v.codec_id.as_deref());
        if v.width > 0 && v.height > 0 {
            g.add("Resolution", format!("{} × {}", v.width, v.height));
        }
        if let Some(rot) = v.rotation.filter(|v| *v != 0.) {
            g.add("Rotation", format!("{rot}°"));
        }
        if let Some(d) = v.duration_ms.filter(|d| d.is_finite() && *d > 0.) {
            g.add("Duration", clock(d));
        }
        if let Some(r) = v.frame_rate.filter(|v| v.is_finite() && *v > 0.) {
            g.add("Frame rate", format!("{r:.3} FPS"));
        }
        if let Some(mode) = v.frame_rate_mode {
            g.add("Frame rate mode", mode.display_name());
        }
        if let Some(n) = v.frame_count.filter(|n| *n > 0) {
            g.add("Frame count", n.to_string());
        }
        if let Some(b) = v.bit_rate.filter(|b| *b > 0) {
            let key = if v.extra.contains_key("BitRate_Estimated") {
                "Estimated bit rate"
            } else {
                "Bit rate"
            };
            g.add(key, rate(b));
        }
        if v.bit_depth > 0 {
            g.add("Bit depth", format!("{} bit", v.bit_depth));
        }
        g.opt("HDR format", v.hdr_format.as_deref());
        if let Some(dv) = &v.dolby_vision {
            g.add(
                "Dolby Vision",
                format!("{} · Level {}", dv.profile.display_name(), dv.level),
            );
        }
        g.opt("Color space", v.color_space.as_deref());
        if let Some(c) = v.chroma_subsampling {
            g.add("Chroma subsampling", c.display_name());
        }
        if let Some(c) = v.color_range {
            g.add("Color range", c.display_name());
        }
        if let Some(c) = v.color_primaries {
            g.add("Color primaries", c.display_name());
        }
        if let Some(c) = v.transfer_characteristics {
            g.add("Transfer", c.display_name());
        }
        if let Some(c) = v.matrix_coefficients {
            g.add("Matrix", c.display_name());
        }
        g.opt("Scan type", v.scan_type.as_deref());
        g.opt("Language", v.language.as_deref());
        flags(&mut g, v.default_flag, v.forced_flag);
        groups.push(g);
    }
    for (i, a) in m.audios.iter().enumerate() {
        let mut g = Group::new(&format!("Audio #{}", i + 1));
        g.add("Format", a.format.display_name());
        g.opt("Format profile", a.format_profile.as_deref());
        g.opt("Codec ID", a.codec_id.as_deref());
        if a.channels > 0 {
            g.add("Channels", a.channels.to_string());
        }
        if let Some(l) = &a.channel_layout {
            g.add("Channel layout", l.display_name());
        }
        if a.sampling_rate > 0 {
            g.add("Sampling rate", format!("{} Hz", a.sampling_rate));
        }
        if let Some(b) = a.bit_rate.filter(|b| *b > 0) {
            g.add("Bit rate", rate(b));
        }
        if let Some(d) = a.bit_depth.filter(|d| *d > 0) {
            g.add("Bit depth", format!("{d} bit"));
        }
        if let Some(d) = a.duration_ms.filter(|v| v.is_finite() && *v > 0.) {
            g.add("Duration", clock(d));
        }
        g.opt("Language", a.language.as_deref());
        flags(&mut g, a.default_flag, a.forced_flag);
        groups.push(g);
    }
    for (i, t) in m.texts.iter().enumerate() {
        let mut g = Group::new(&format!("Text #{}", i + 1));
        g.add("Format", t.format.display_name());
        g.opt("Codec ID", t.codec_id.as_deref());
        g.opt("Language", t.language.as_deref());
        flags(&mut g, t.default_flag, t.forced_flag);
        groups.push(g);
    }
    for menu in &m.menus {
        let mut g = Group::new("Menu");
        for c in &menu.chapters {
            g.add(&clock(c.timestamp_ms), &c.title);
        }
        if !g.fields.is_empty() {
            groups.push(g);
        }
    }
    let full = groups
        .iter()
        .map(Group::text)
        .collect::<Vec<_>>()
        .join("\r\n\r\n");
    Some(Report {
        summary,
        groups,
        full,
    })
}

// 持有只共享读取的句柄, 解析时不允许覆盖或截短底层映射文件.
#[cfg(windows)]
fn inspect(path: &Path) -> Option<Report> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const OFFLINE_OR_LINK: u32 = 0x1000 | 0x400 | 0x40000 | 0x400000;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !path.is_absolute() || !meta.is_file() || meta.file_attributes() & OFFLINE_OR_LINK != 0 {
        return None;
    }
    let guard = std::fs::File::options()
        .read(true)
        .share_mode(1)
        .open(path)
        .ok()?;
    let before = guard.metadata().ok()?;
    if before.len() == 0 || before.file_attributes() & OFFLINE_OR_LINK != 0 {
        return None;
    }
    project(vuio_media_info::inspect(path).ok()?)
}
#[cfg(target_os = "macos")]
fn inspect(path: &Path) -> Option<Report> {
    use std::os::macos::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !path.is_absolute()
        || !meta.is_file()
        || meta.len() == 0
        || meta.st_flags() & 0x4000_0000 != 0
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(std::ffi::OsStr::new("icloud")))
    {
        return None;
    }
    project(vuio_media_info::inspect(path).ok()?)
}

#[cfg(unix)]
fn input_path(input: impl Read) -> Option<std::ffi::OsString> {
    use std::os::unix::ffi::OsStringExt;
    let mut bytes = Vec::new();
    input.take(65537).read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty() && bytes.len() <= 65536 && !bytes.contains(&0))
        .then(|| std::ffi::OsString::from_vec(bytes))
}

// 与播放器一样, 只通过父进程的管道传递文件名, 保留非 UTF-8 路径.
#[cfg(windows)]
fn input_path(mut input: impl Read) -> Option<std::ffi::OsString> {
    use std::os::windows::ffi::OsStringExt;
    let mut bytes = Vec::new();
    input.by_ref().take(65537).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() > 65536 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect();
    (!units.contains(&0)).then(|| std::ffi::OsString::from_wide(&units))
}

pub fn run_if_requested(ready: fn()) -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(FLAG)) {
        return false;
    }
    ready();
    if let Some(path) = input_path(io::stdin().lock())
        && let Some(report) = inspect(Path::new(&path))
        && let Ok(data) = serde_json::to_vec(&report)
        && data.len() as u64 <= LIMIT
    {
        let _ = io::stdout().lock().write_all(&data);
    }
    true
}

// 一个进程只接收一个路径.未使用时, Drop 关闭 stdin, 子进程读到 EOF 即退出.
pub struct Standby(Option<std::process::Child>);
#[cfg(unix)]
impl Drop for Standby {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            // 关闭管道后在后台回收已退出的子进程, 不阻塞 AppKit 主线程.
            drop(child.stdin.take());
            let _ = std::thread::Builder::new()
                .name("xfm-info-reap".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}

pub fn prepare() -> Option<Standby> {
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut command = Command::new(std::env::current_exe().ok()?);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let child = command
        .arg(FLAG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    Some(Standby(Some(child)))
}

pub fn read(path: &Path, cancel: Weak<()>, standby: Option<Standby>) -> Option<Report> {
    if cancel.strong_count() == 0 {
        return None;
    }
    #[cfg(unix)]
    let name = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec();
    #[cfg(windows)]
    use std::os::windows::ffi::OsStrExt;
    #[cfg(windows)]
    let name: Vec<_> = path
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut child = standby
        .and_then(|mut s| s.0.take())
        .and_then(|mut child| matches!(child.try_wait(), Ok(None)).then_some(child))
        .or_else(|| prepare().and_then(|mut s| s.0.take()))?;
    let (send, recv) = mpsc::sync_channel(1);
    let pipe = child.stdout.take()?;
    let mut input = child.stdin.take()?;
    let reader = std::thread::Builder::new()
        .name("xfm-media-info".into())
        .spawn(move || {
            if input.write_all(&name).is_err() {
                return;
            }
            drop(input);
            let mut data = Vec::new();
            if pipe.take(LIMIT + 1).read_to_end(&mut data).is_ok() && data.len() as u64 <= LIMIT {
                let _ = send.send(data);
            }
        });
    let started = Instant::now();
    let bytes = loop {
        if cancel.strong_count() == 0 || started.elapsed() > Duration::from_secs(8) {
            break None;
        }
        match recv.recv_timeout(Duration::from_millis(20)) {
            Ok(data) => break Some(data),
            Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    };
    if bytes.is_none() {
        let _ = child.kill();
    }
    let status = child.wait().ok()?;
    if let Ok(thread) = reader {
        let _ = thread.join();
    }
    if !status.success() || cancel.strong_count() == 0 {
        return None;
    }
    serde_json::from_slice(&bytes?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(unix)]
    fn path_pipe_preserves_unix_filename_bytes_and_rejects_invalid_inputs() {
        use std::os::unix::ffi::OsStrExt;
        let raw = b"/tmp/test-\xff.wav";
        assert_eq!(input_path(&raw[..]).unwrap().as_bytes(), raw);
        for bad in [vec![], vec![1, 0], vec![1; 65537]] {
            assert!(input_path(&bad[..]).is_none());
        }
    }

    #[test]
    #[cfg(windows)]
    fn path_pipe_rejects_incomplete_invalid_or_oversized_inputs() {
        use std::os::windows::ffi::OsStrExt;
        let raw = [0x42, 0, 0, 0xd8];
        let value = input_path(raw.as_slice()).unwrap();
        assert_eq!(value.encode_wide().collect::<Vec<_>>(), [66, 0xd800]);
        for bad in [vec![], vec![1], vec![0, 0], vec![1; 65538]] {
            assert!(input_path(&bad[..]).is_none());
        }
    }
    #[test]
    fn audio_summary_uses_real_fields_without_requiring_video() {
        let mut m = MediaReport::new();
        m.general.artist = Some("private artist".into());
        m.audios.push(vuio_media_info::AudioTrack {
            format: vuio_media_info::AudioCodec::FLAC,
            sampling_rate: 44100,
            bit_depth: Some(24),
            channels: 2,
            ..Default::default()
        });
        let r = project(m).unwrap();
        assert_eq!(r.summary, ["FLAC", "44.1 kHz", "24 bit", "2 ch"]);
        assert_eq!(r.groups[1].name, "Audio #1");
        assert!(!r.full.contains("Video") && !r.full.contains("private"));
    }
    #[test]
    fn projection_excludes_private_tags_and_unknowns() {
        let mut m = MediaReport::new();
        m.general.file_path = Some("private-path".into());
        m.general.artist = Some("private-artist".into());
        assert!(project(m.clone()).is_none());
        m.videos.push(Default::default());
        m.audios.push(Default::default());
        let data = project(m).unwrap();
        assert!(!data.full.contains("private"));
        assert!(!data.full.contains("Channels"));
        assert!(!data.full.contains("Bit depth"));
        assert!(!data.full.contains("Default"));
        assert_eq!(clean("first\r\nsecond"), "firstsecond");
        assert_eq!(clock(3083.4), "00:00:03.083");
    }
}
