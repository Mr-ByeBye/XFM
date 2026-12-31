//! 在原生 ARM64 测试进程内核对 ImageIO, 不依赖用户照片或桌面权限.
use super::*;
use image::{ExtendedColorType, ImageEncoder, codecs::jpeg::JpegEncoder};
use std::{
    fs,
    io::{Seek, SeekFrom},
    path::Path,
};
use xfm_platform::{LargeImageFormat, Platform};
use xfm_platform_macos::Mac;

fn photo(path: &Path, w: u32, h: u32, noisy: bool) {
    let mut state = 1234u32;
    let data = (0..w * h)
        .map(|i| {
            if !noisy {
                return if i / w < h / 2 { 230 } else { 20 };
            }
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect::<Vec<u8>>();
    let mut output = std::io::BufWriter::new(fs::File::create_new(path).unwrap());
    let mut jpeg = JpegEncoder::new_with_quality(&mut output, 30);
    jpeg.set_exif_metadata(
        b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
    )
    .unwrap();
    jpeg.write_image(&data, w, h, ExtendedColorType::L8)
        .unwrap();
    std::io::Write::flush(&mut output).unwrap();
}

fn request(path: &Path, pane: bool, edge: u32) -> (Arc<RgbaImage>, (u32, u32)) {
    let mut entry = tests::entry("JPG");
    entry.path = path.to_owned();
    entry.label =
        xfm_core::EntryLabel::custom(path.file_name().unwrap().to_owned(), Some("JPG".into()));
    entry.size = Some(fs::metadata(path).unwrap().len());
    let provider = Provider::start(Arc::new(Mac), Arc::new).unwrap();
    let out = if pane {
        provider.request_pane(entry, edge, false)
    } else {
        provider.request(entry, edge, None, false)
    };
    match out.recv_blocking().unwrap() {
        Output::Frame { image, source, .. } => (image, source),
        Output::Info(_, why) => panic!("ImageIO preview failed: {why}"),
        _ => panic!("expected a still image"),
    }
}

#[test]
fn native_scaling_checks_color_rotation_and_handle_identity() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("旋转.JPG");
    photo(&path, 960, 640, false);
    for pane in [false, true] {
        let (image, source) = request(&path, pane, 240);
        assert_eq!(source, (640, 960));
        assert_eq!(image.dimensions(), (160, 240));
        assert!(image.get_pixel(10, 20)[0] < 50 && image.get_pixel(140, 20)[0] > 200);
    }
    let mut file = fs::File::open(&path).unwrap();
    file.seek(SeekFrom::Start(5)).unwrap();
    fs::rename(&path, path.with_extension("original")).unwrap();
    fs::write(&path, b"replacement").unwrap();
    let image = Mac
        .decode_large_preview(&file, LargeImageFormat::Jpeg, 240)
        .unwrap();
    assert_eq!(image.source, (960, 640));
    assert_eq!(file.stream_position().unwrap(), 5);
    assert!(
        Mac.decode_large_preview(&file, LargeImageFormat::Png, 240)
            .is_none()
    );
    assert!(Mac.decode_preview(b"invalid", 240).is_none());
    let mut data = Cursor::new(Vec::new());
    let png = RgbaImage::from_pixel(16, 16, image::Rgba([240, 0, 40, 128]));
    png.write_to(&mut data, ImageFormat::Png).unwrap();
    assert!(Mac.decode_preview(data.get_ref(), 0).is_none());
    assert!(Mac.decode_preview(data.get_ref(), 4097).is_none());
    let b = Mac.decode_preview(data.get_ref(), 8).unwrap();
    assert_eq!((b.width, b.height), (8, 8));
    let [blue, green, red, alpha] = b.bgra.as_chunks::<4>().0[0];
    assert!(
        blue.abs_diff(40) <= 3 && green <= 3 && red.abs_diff(240) <= 3 && alpha.abs_diff(128) <= 1
    );
}

#[test]
#[cfg_attr(debug_assertions, ignore = "大图与内存测量在 Release 运行")]
fn camera_photo_24mp() {
    // 由父测试生成样本.子进程峰值不包含编码样本的开销.
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("_YY_3667.JPG");
    photo(&path, 6000, 4000, true);
    let len = fs::metadata(&path).unwrap().len();
    assert!((128 * 1024..32 * 1024 * 1024).contains(&len));
    if let Some(target) = std::env::var_os("XFM_EXPORT_TEST_JPEG") {
        // 仅写入构建脚本专用的新文件, 不替换已有内容.
        let mut output = fs::File::create_new(target).unwrap();
        std::io::copy(&mut fs::File::open(&path).unwrap(), &mut output).unwrap();
    }
    for mode in ["window", "pane", "file"] {
        let output = std::process::Command::new("/usr/bin/time")
            .arg("-l")
            .arg(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "provider::image_io_tests::measure_photo",
                "--nocapture",
            ])
            .env("XFM_TEST_PHOTO", &path)
            .env("XFM_TEST_PHOTO_KIND", mode)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.contains("XFM_IMAGEIO"),
            "{stdout}\n{stderr}"
        );
        eprintln!(
            "{} {}",
            stdout.lines().find(|l| l.contains("XFM_IMAGEIO")).unwrap(),
            stderr
                .lines()
                .find(|l| l.contains("maximum resident"))
                .unwrap_or("RSS unavailable")
                .trim()
        );
    }
}

#[test]
#[ignore = "由 camera_photo_24mp 在隔离进程中调用"]
fn measure_photo() {
    let Some(input) = std::env::var_os("XFM_TEST_PHOTO") else {
        return;
    };
    let path = Path::new(&input);
    let len = fs::metadata(path).unwrap().len();
    let mode = std::env::var("XFM_TEST_PHOTO_KIND").unwrap();
    let mut timings = Vec::new();
    for _ in 0..5 {
        let start = std::time::Instant::now();
        let (image, source) = if mode == "file" {
            let mut file = fs::File::open(path).unwrap();
            let (pixels, source) =
                crate::album::decode(&Mac, &mut file, len as usize, "jpg", 2048, &|| false)
                    .unwrap();
            (Arc::new(pixels), source)
        } else {
            request(path, mode == "pane", 2048)
        };
        timings.push(start.elapsed().as_micros());
        assert_eq!(source, (4000, 6000));
        assert_eq!(image.height(), 2048);
        assert!(image.width().abs_diff(1365) <= 1);
    }
    println!("XFM_IMAGEIO mode={mode} jpeg_bytes={len} micros={timings:?}");
}
