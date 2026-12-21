//! 图片视口和信息区由同一份尺寸决定.切换到 1:1 或手动缩放不会改变分栏方向.
use super::*;
use gpui::Size;

pub(super) const SIDE_WIDTH: Pixels = px(284.);
pub(super) const LINE: Pixels = px(21.);
pub(super) const PAD: Pixels = px(5.);
const NARROW: Pixels = px(560.);
const SINGLE_LINE: Pixels = px(800.);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Dock {
    Right,
    Bottom(Pixels),
}

impl Dock {
    pub(super) fn picture(self, mut area: Size<Pixels>) -> Size<Pixels> {
        match self {
            Self::Right => area.width -= SIDE_WIDTH,
            Self::Bottom(h) => area.height -= h,
        }
        area
    }
}

pub(in crate::preview) fn fit(view: Size<Pixels>, (w, h): (u32, u32), dpi: f32) -> f32 {
    ((f32::from(view.width) - 16.).max(1.) / w.max(1) as f32)
        .min((f32::from(view.height) - 16.).max(1.) / h.max(1) as f32)
        .min(1. / dpi)
}

pub(super) fn line(key: &str, width: Pixels) -> usize {
    if width >= SINGLE_LINE {
        return 0;
    }
    match key {
        "相机" | "镜头" => 0,
        "拍摄时间" | "EXIF 方向" if width < NARROW => 2,
        "拍摄时间" => 0,
        _ => 1,
    }
}

fn lines(data: &PhotoInfo, width: Pixels) -> usize {
    let mut used = [false; 3];
    for (key, _) in fields(data) {
        used[line(key, width)] = true;
    }
    used.into_iter().filter(|v| *v).count()
}

pub(super) fn choose(
    area: Size<Pixels>,
    source: (u32, u32),
    dpi: f32,
    full: bool,
    data: Option<&PhotoInfo>,
) -> Option<Dock> {
    if area.width <= px(0.) || area.height <= px(0.) {
        return None;
    }
    let height = if full {
        px(308.)
    } else {
        let count = lines(data?, area.width);
        if count == 0 {
            return None;
        }
        LINE * count as f32 + PAD * 2. + px(1.)
    };
    let bottom = Dock::Bottom(height.min(px((f32::from(area.height) * 0.45).floor())));
    // 横图的自动摘要保留在底部, 避免窗口略微变宽就让整张图突然向左跳.
    // 竖图和手动详情仅在侧栏确实能保留更大画面时分栏.
    let side = (full || source.0 <= source.1)
        && area.width >= px(680.)
        && fit(Dock::Right.picture(area), source, dpi) > fit(bottom.picture(area), source, dpi);
    Some(if side { Dock::Right } else { bottom })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PhotoInfo {
        PhotoInfo {
            camera: Some("C".into()),
            exposure: Some("1/200 s".into()),
            taken: Some("2026-12-20".into()),
            ..Default::default()
        }
    }

    #[test]
    fn fixed_pane_uses_vertical_space_without_shrinking_landscape_photo() {
        let area = size(px(360.), px(572.));
        let image = (1080, 720);
        let dock = choose(area, image, 1., false, Some(&sample())).unwrap();
        assert_eq!(dock, Dock::Bottom(px(74.)));
        let picture = dock.picture(area);
        assert_eq!(picture.height, px(498.));
        assert_eq!(fit(picture, image, 1.), fit(area, image, 1.));
        assert_eq!(choose(area, image, 1., false, None), None);
        assert_eq!(
            choose(area, image, 1., false, Some(&PhotoInfo::default())),
            None
        );
    }

    #[test]
    fn wide_window_spends_spare_width_on_portraits_and_preserves_zoom_space() {
        let area = size(px(850.), px(568.));
        let data = sample();
        assert_eq!(
            choose(area, (1080, 720), 1., false, Some(&data)),
            Some(Dock::Bottom(px(32.)))
        );
        for full in [false, true] {
            let dock = choose(area, (720, 1080), 1., full, Some(&data)).unwrap();
            assert_eq!(dock, Dock::Right);
            assert_eq!(dock.picture(area), size(px(566.), px(568.)));
        }
        assert_eq!(
            choose(area, (340, 210), 2., false, Some(&data)),
            Some(Dock::Bottom(px(32.)))
        );
    }

    #[test]
    fn landscape_caption_compacts_without_switching_sides_when_resizing() {
        for (width, height) in [
            (559., 74.),
            (560., 53.),
            (799., 53.),
            (800., 32.),
            (1280., 32.),
        ] {
            let area = size(px(width), px(500.));
            assert_eq!(
                choose(area, (1080, 720), 1., false, Some(&sample())),
                Some(Dock::Bottom(px(height)))
            );
        }
    }

    #[test]
    fn missing_fields_do_not_create_blank_rows_and_small_windows_keep_room_for_image() {
        let iso = PhotoInfo {
            iso: Some("100".into()),
            ..Default::default()
        };
        assert_eq!(
            choose(size(px(330.), px(500.)), (320, 240), 1., false, Some(&iso)),
            Some(Dock::Bottom(px(32.)))
        );
        for width in [240., 360., 559., 560., 680., 850., 1920.] {
            for height in [94., 160., 400., 900.] {
                for full in [false, true] {
                    let area = size(px(width), px(height));
                    let source = (3031, 2187);
                    let dock = choose(area, source, 1.5, full, Some(&sample())).unwrap();
                    let image = dock.picture(area);
                    assert!(image.width > px(0.) && image.height >= area.height * 0.55);
                    let scale = fit(image, source, 1.5);
                    assert!(px(scale * source.0 as f32) < image.width);
                    assert!(px(scale * source.1 as f32) < image.height);
                }
            }
        }
    }
}
