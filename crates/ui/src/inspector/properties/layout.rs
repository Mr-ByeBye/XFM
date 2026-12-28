use super::*;

pub(super) const ROW: f32 = 31.;
pub(super) const GROUP: f32 = 24.;
const AUTO_MAX: f32 = 600.;
const DEFAULT_WIDTH: f32 = 536.;

fn bounded(view: Size<Pixels>, desired: Size<Pixels>, chrome: Pixels) -> Size<Pixels> {
    let max_w = (view.width - px(32.)).max(px(250.));
    let max_h = (view.height - px(48.)).max(chrome + px(30.));
    size(
        desired.width.clamp(px(420.).min(max_w), max_w),
        desired.height.clamp((chrome + px(94.)).min(max_h), max_h),
    )
}

fn auto_size(content: Pixels, chrome: Pixels) -> Size<Pixels> {
    size(px(DEFAULT_WIDTH), (content + chrome).min(px(AUTO_MAX)))
}

impl Properties {
    // 原生标题栏不占客户区, 内容区域包含上下留白和按钮栏
    pub(super) fn chrome(&self) -> Pixels {
        px(2. + 28. + 50. + if self.paths.len() > 1 { 1. } else { 32. } + 3. * 8. + 37.)
    }
    fn preferred_height(&self) -> Pixels {
        let multi = self.paths.len() > 1;
        let lines = |section| {
            self.fields(section)
                .iter()
                .map(|(key, _)| if key.is_empty() { GROUP } else { ROW })
                .sum::<f32>()
        };
        let mut general = lines(Section::General);
        general += self.editor.height();
        if self.drive.as_ref().is_some_and(|d| d.space.is_some()) {
            general += ROW;
        }
        if self.busy {
            general += ROW;
        }
        let mut content = general.max(if multi { 3. * ROW } else { 6. * ROW });
        if !multi {
            content = content.max(lines(Section::Details));
        }
        if !self.error.is_empty() {
            content += ROW;
        }
        if self.checks.is_some() {
            content = content.max(248.);
        }
        px(content + 8.)
    }

    pub(super) fn fit_contents(&self, w: &mut Window, cx: &App) {
        if let Some(display) = w.display(cx) {
            let chrome = self.chrome();
            w.resize(bounded(
                display.bounds().size,
                auto_size(self.preferred_height(), chrome),
                chrome,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AUTO_MAX, ROW, auto_size, bounded, px, size};

    #[test]
    fn media_fits_until_auto_cap_then_can_be_enlarged() {
        let chrome = px(213.);
        let view = size(px(1240.), px(900.));
        let ten = auto_size(px(10. * ROW + 8.), chrome);
        assert!(ten.height >= chrome + px(310.));
        let many = auto_size(px(20. * ROW), chrome);
        assert_eq!(many.height, px(AUTO_MAX));
        let dragged = bounded(view, size(px(740.), px(800.)), chrome);
        assert_eq!(dragged.height, px(800.));
        let small = bounded(size(px(390.), px(420.)), dragged, chrome);
        assert_eq!(small, size(px(358.), px(372.)));
    }
}
