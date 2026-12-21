use super::*;

fn viewer(pages: u32) -> Pdf {
    let mut doc = Pdf::new(pages, async_channel::bounded(1).0, Position::default());
    doc.width = 526.;
    doc.height = 620.;
    doc
}

fn page(index: u32, natural: (u32, u32)) -> Page {
    Page {
        request: PdfPage {
            index,
            edge: PDF_MAX_EDGE,
            turns: 0,
        },
        image: None,
        natural: Some(natural),
    }
}

#[test]
fn mixed_pages_scroll_continuously_in_both_directions() {
    let mut doc = viewer(3);
    doc.cache.extend([
        page(0, (100, 200)),
        page(1, (200, 100)),
        page(2, (200, 100)),
    ]);
    let first = doc.slot(0);
    assert_eq!((first.width, first.height), (500., 1000.));
    doc.scroll(888., true);
    let slots = doc.visible();
    assert_eq!(slots.len(), 3);
    assert_eq!(slots[1].top, slots[0].top + 1000. + GAP);
    assert_eq!(slots[1].height, 250.);
    doc.scroll(130., true);
    assert_eq!(doc.position.page, 1);
    assert!((doc.visible()[0].top - (GAP - 10.)).abs() < 0.001);
    doc.scroll(-1018., true);
    assert_eq!(doc.position.page, 0);
    assert_eq!(doc.position.fraction, 0.);
    doc.position.single = true;
    doc.scroll(888., true);
    assert_eq!(doc.visible().len(), 1);
    assert_eq!(doc.position.page, 0);
    doc.scroll(50., true);
    assert_eq!(doc.position.page, 1);
    doc.scroll(-50., true);
    assert_eq!(doc.position.page, 0);
    assert!((doc.visible()[0].top + 1000. + GAP - doc.height).abs() < 0.001);
}

#[test]
fn zoom_keeps_point_under_cursor_and_position_scales_between_views() {
    let mut doc = viewer(200);
    doc.cache.push(page(100, (400, 800)));
    doc.jump(100);
    doc.scroll(120., true);
    let before = doc.visible()[0];
    doc.zoom_at(1.2, 132., 256.);
    let after = doc.visible()[0];
    assert!(((132. - before.left) * 1.2 - (132. - after.left)).abs() < 0.001);
    assert!(((256. - before.top) * 1.2 - (256. - after.top)).abs() < 0.001);
    doc.position.zoom = Zoom::Width;
    doc.position.turns = 1;
    let mut restored = Pdf::new(200, async_channel::bounded(1).0, doc.position);
    restored.width = 326.;
    restored.height = 300.;
    restored.cache.push(page(100, (400, 800)));
    let slot = restored.visible()[0];
    assert_eq!(slot.index, 100);
    assert_eq!(slot.width, 300.);
    assert_eq!(slot.height, 150.);
    assert!(((GAP - slot.top) / slot.span - doc.position.fraction).abs() < 0.001);
    restored.position.zoom = Zoom::Exact(1.);
    assert_eq!(restored.slot(100).width, 800.);
    restored.position.zoom = Zoom::Fit;
    assert!(restored.slot(100).height <= restored.height - 2. * GAP);
}

#[test]
fn huge_file_bounds_slots_pixels_and_requests_even_for_thin_pages() {
    let (tx, rx) = async_channel::bounded(1);
    let mut doc = viewer(u32::MAX);
    doc.tx = tx;
    doc.jump(4_000_000_000);
    doc.width = 4000.;
    doc.height = 3000.;
    doc.dpi = 2.;
    doc.cache.push(page(doc.position.page, (6400, 10)));
    let visible = doc.visible();
    let requests = doc.plan(&visible);
    assert!(visible.len() > 1);
    assert!(requests.len() <= MAX_PAGES);
    assert!(requests.iter().all(|r| r.edge <= PDF_MAX_EDGE));
    assert!(requests.iter().map(|r| r.edge * r.edge).sum::<u32>() <= MAX_PIXELS);
    doc.request(&visible);
    let first = rx.try_recv().unwrap();
    assert_eq!(first.index, 4_000_000_001);
    doc.request(&visible);
    assert!(rx.is_empty());
    doc.jump(u32::MAX);
    doc.scroll(500., true);
    assert_eq!(doc.position.page, u32::MAX - 1);
}

#[test]
fn eviction_limits_actual_rasters_and_keeps_current_page() {
    let mut doc = viewer(100);
    let frame = render(image::RgbaImage::new(PDF_MAX_EDGE, PDF_MAX_EDGE));
    for index in 0..15 {
        let mut cached = page(index, (100, 100));
        cached.image = Some(frame.clone());
        doc.cache.push(cached);
    }
    let mut removed = 0;
    doc.evict(&doc.plan(&doc.visible()), |_| removed += 1);
    assert_eq!(removed, 11);
    assert!(doc.page(0).is_some());
    assert_eq!(doc.cache.iter().map(Page::pixels).sum::<u32>(), MAX_PIXELS);
    for index in 20..40 {
        doc.cache.push(page(index, (100, 100)));
    }
    doc.evict(&doc.plan(&doc.visible()), |_| {});
    assert_eq!(doc.cache.len(), MAX_PAGES);
}
