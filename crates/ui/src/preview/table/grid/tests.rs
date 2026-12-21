use super::*;
use xfm_preview::table::{MAX_COL, MAX_ROW};

fn grid(sheet: Sheet) -> Grid {
    let mut g = Grid::new(Arc::new(sheet), View::default());
    g.area.set(Bounds::new(
        point(px(230.), px(59.)),
        size(px(365.), px(458.)),
    ));
    g.resized();
    g
}

fn sheet(rows: usize, cols: usize) -> Sheet {
    Sheet {
        rows,
        cols,
        ..Default::default()
    }
}

#[test]
fn small_and_empty_tables_do_not_select_phantom_cells() {
    for (rows, cols) in [(0, 0), (1, 1), (3, 2)] {
        let mut g = grid(sheet(rows, cols));
        let f = g.frame();
        assert!(f.x.thumb().is_none() && f.y.thumb().is_none());
        let last = g.sheet.size();
        let hit = f.rect(&g.layout, last, last).center();
        g.down(hit, false);
        assert_eq!(g.state.cursor, last);
        assert_eq!(g.state.anchor, last);
        g.down(f.body.bottom_right() - point(px(2.), px(1.)), false);
        assert!(g.drag.get().is_none());
        assert_eq!(g.state.cursor, last);
    }
}

#[test]
fn million_row_table_stays_sparse_with_exact_sheet_boundaries() {
    let mut s = sheet(MAX_ROW, MAX_COL);
    s.widths.insert(MAX_COL, 164.);
    s.heights.insert(MAX_ROW, 44.);
    let mut g = grid(s);
    g.state.cursor = (MAX_ROW, MAX_COL);
    g.ensure_visible();
    let f = g.frame();
    assert!(g.layout.y.visible(f.y).len() < 25);
    assert!(g.layout.x.visible(f.x).len() < 6);
    let rect = f.rect(&g.layout, g.state.cursor, g.state.cursor);
    assert_eq!(rect.size, size(px(164.), px(44.)));
    assert_eq!(rect.bottom_right(), f.body.bottom_right());
    assert_eq!(f.cell(&g.layout, rect.center()), Some(g.state.cursor));
    let at = f.body.center();
    let before = f.cell(&g.layout, at);
    g.zoom_at(2.3, at);
    assert_eq!(g.frame().cell(&g.layout, at), before);
}

#[test]
fn variable_dimensions_hidden_runs_and_merge_hit_testing() {
    let mut s = sheet(10_000, 10);
    s.hidden_rows.extend(2..=9998);
    s.hidden_cols.extend([1, 3, 4, 7, 8, 9, 10]);
    s.heights.insert(2, 100.);
    s.heights.insert(9999, 48.);
    s.widths.insert(2, 60.);
    s.widths.insert(6, 96.);
    s.merges.push(((9999, 5), (10_000, 6)));
    let mut g = grid(s);
    let f = g.frame();
    assert_eq!(g.layout.y.visible(f.y), [1, 9999, 10_000]);
    assert_eq!(g.layout.x.visible(f.x), [2, 5, 6]);
    assert_eq!(g.state.cursor, (1, 2));
    let target = (9999, 6);
    let rect = f.rect(&g.layout, target, target);
    assert_eq!(rect.size, size(px(96.), px(48.)));
    g.down(rect.center(), false);
    assert_eq!(g.state.cursor, (9999, 5));
    let first = f.rect(&g.layout, (1, 2), (1, 2));
    g.motion(Drag::Cells, first.center());
    assert_eq!(g.state.anchor, (9999, 5));
    assert_eq!(g.state.cursor, (1, 2));
    g.down(point(first.center().x, f.body.top() - px(3.)), false);
    assert_eq!(g.state.anchor, (1, 2));
    assert_eq!(g.state.cursor, (10_000, 2));
    g.down(point(f.body.left() - px(4.), rect.center().y), false);
    assert_eq!(g.state.anchor, (9999, 2));
    assert_eq!(g.state.cursor, (9999, 6));
}

#[test]
fn scrollbar_drag_and_saved_position_take_precedence_over_offscreen_cursor() {
    let mut g = grid(sheet(300, 100));
    g.state.cursor = (200, 98);
    g.ensure_visible();
    let f = g.frame();
    let (x, len) = f.x.thumb().unwrap();
    let (y, height) = f.y.thumb().unwrap();
    let h = point(px(x + len / 2.), f.body.bottom() + px(3.));
    let v = point(f.body.right() + px(3.), px(y + height / 2.));
    for hit in [h, v] {
        g.down(hit, false);
        let kind = g.drag.get().unwrap();
        g.motion(kind, f.area.origin);
    }
    assert_eq!((g.state.x, g.state.y), (0., 0.));
    let mut restored = Grid::new(g.sheet.clone(), g.state.clone());
    restored.area.set(f.area);
    restored.resized();
    assert_eq!(restored.state, g.state);
    restored.ensure_visible();
    assert!(restored.state.x > 0. && restored.state.y > 0.);
}

#[test]
fn first_paint_and_resized_zoom_handle_deferred_reveal() {
    let pos = (520, 27);
    let mut g = Grid::new(
        Arc::new(sheet(700, 40)),
        View {
            cursor: pos,
            anchor: pos,
            ..Default::default()
        },
    );
    g.ensure_visible();
    g.area
        .set(Bounds::new(Point::default(), size(px(340.), px(200.))));
    g.resized();
    let f = g.frame();
    assert!(f.body.contains(&f.rect(&g.layout, pos, pos).center()));
    g.zoom(0.);
    assert_eq!(g.state.zoom, 0.5);
    g.zoom(15.);
    assert_eq!(g.state.zoom, 3.);
}

#[test]
fn zoomed_cell_visible_in_window_stays_visible_when_docked() {
    let mut g = grid(sheet(520, 27));
    let window = Bounds::new(Point::default(), size(px(850.), px(581.)));
    g.area.set(window);
    let pos = (4, 6);
    let at = g.frame().rect(&g.layout, pos, pos).center();
    g.down(at, false);
    g.zoom_at(1.1, at);
    assert_eq!(g.state.cursor, pos);
    assert!(!g.state.scrolled);
    let mut docked = Grid::new(g.sheet.clone(), g.state);
    docked.area.set(Bounds::new(
        point(px(1080.), px(133.)),
        size(px(360.), px(600.)),
    ));
    docked.resized();
    let f = docked.frame();
    let rect = f.rect(&docked.layout, pos, pos);
    assert_eq!(rect, rect.intersect(&f.body));
}

#[test]
fn completely_hidden_sheet_has_no_visible_cells() {
    let mut s = sheet(3, 2);
    s.hidden_rows.extend([1, 2, 3]);
    let mut g = grid(s);
    let f = g.frame();
    assert!(g.layout.y.visible(f.y).is_empty());
    g.down(f.body.center(), false);
    assert!(g.drag.get().is_none());
}

#[test]
fn header_selection_survives_merged_titles_and_docking() {
    use super::super::selection;
    let mut s = sheet(520, 27);
    s.merges
        .extend([((1, 1), (1, 6)), ((2, 1), (5, 1)), ((520, 24), (520, 27))]);
    for c in 1..=6 {
        s.widths.insert(c, 42.);
    }
    let mut g = grid(s);
    let f = g.frame();
    let hit = f.rect(&g.layout, (4, 3), (4, 3)).center();
    g.down(point(hit.x, f.body.top() - px(4.)), false);
    let restored = Grid::new(g.sheet.clone(), g.state.clone());
    let range = selection(&restored.sheet, &restored.state);
    assert_eq!(range, ((1, 3), (520, 3)));
    assert_eq!(
        restored.sheet.tsv(range.0, range.1).unwrap().text,
        "\r\n".repeat(519)
    );
    g.down(point(f.body.left() - px(3.), hit.y), false);
    assert_eq!(selection(&g.sheet, &g.state), ((4, 1), (4, 27)));
    g.down(hit, false);
    g.motion(Drag::Cells, f.rect(&g.layout, (1, 2), (1, 2)).center());
    assert_eq!(selection(&g.sheet, &g.state), ((1, 1), (4, 6)));
    assert_eq!(g.visible_bounds(), Some(((1, 1), (520, 27))));
}

#[test]
fn merged_multiline_text_does_not_expand_the_first_of_five_rows() {
    let mut s = sheet(5, 2);
    for row in 1..=5 {
        s.heights.insert(row, 45.);
    }
    s.merges.push(((1, 1), (5, 1)));
    s.cells.insert(
        (1, 1),
        xfm_preview::table::Cell {
            text: "A\nB\nC\nD\nE\nF\nG".into(),
            ..Default::default()
        },
    );
    let g = grid(s);
    assert_eq!(g.layout.y.start(2), 45.);
    assert_eq!(g.layout.y.end, 225.);
}

#[test]
fn manual_breaks_expand_only_their_own_row() {
    let mut s = sheet(3, 2);
    s.heights.insert(1, 18.);
    s.heights.insert(2, 90.);
    for (pos, text) in [((1, 1), "甲\r\n\r\n乙"), ((1, 2), "a\nb"), ((2, 1), "x\ny")] {
        s.cells.insert(
            pos,
            xfm_preview::table::Cell {
                text: text.into(),
                ..Default::default()
            },
        );
    }
    let g = grid(s);
    let y = &g.layout.y;
    assert_eq!(y.at(59.), Some(1));
    assert_eq!(y.start(2), 62.);
    assert_eq!(y.start(3), 152.);
}
