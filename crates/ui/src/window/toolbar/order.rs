//! 主窗口编辑和设置页共用一份顺序.沿用原配置中的 gap,额外间隔各有独立的拖放 ID.
use super::*;

// 分界和命令一起移动,保存, 旧版会像其他未知 ID 一样忽略它.
pub(crate) const ROW_BREAK: &str = "row-break";
const BREAK_ITEM: Item = item(ROW_BREAK, "", "第二行起点");

// 固定标识避免从会话泄露静态字符串.可在每个按钮之间及两端同时放置间隔.
const GAPS: &[&str] = &[
    "gap", "gap-2", "gap-3", "gap-4", "gap-5", "gap-6", "gap-7", "gap-8", "gap-9", "gap-10",
    "gap-11", "gap-12", "gap-13", "gap-14", "gap-15", "gap-16", "gap-17", "gap-18", "gap-19",
    "gap-20", "gap-21", "gap-22", "gap-23", "gap-24", "gap-25", "gap-26", "gap-27", "gap-28",
    "gap-29", "gap-30", "gap-31", "gap-32",
];

// 前三个 ID 沿用旧版的默认分隔线. 新增时优先复用已隐藏的分隔线.
const SEPARATORS: &[&str] = &[
    "sep1", "sep2", "sep3", "sep4", "sep5", "sep6", "sep7", "sep8", "sep9", "sep10", "sep11",
    "sep12", "sep13", "sep14", "sep15", "sep16", "sep17", "sep18", "sep19", "sep20", "sep21",
    "sep22", "sep23", "sep24", "sep25", "sep26", "sep27", "sep28", "sep29", "sep30", "sep31",
    "sep32",
];

pub(crate) fn is_separator(id: &str) -> bool {
    id.starts_with("sep") && SEPARATORS.contains(&id)
}

fn separator_item(id: &'static str) -> Item {
    ITEMS
        .iter()
        .find(|it| it.id == id)
        .copied()
        .unwrap_or_else(|| item(id, "", "分隔线"))
}

pub(crate) fn is_gap(id: &str) -> bool {
    id == "gap" || id.starts_with("gap-") && GAPS.contains(&id)
}

fn gap_item(id: &'static str) -> Item {
    item(id, "", "弹性间隔")
}

pub(crate) fn ordered(opts: &ToolbarSettings) -> Vec<Item> {
    sequence(opts)
        .into_iter()
        .filter(|it| cfg!(target_os = "macos") || it.id != "mac-window-pin")
        .map(Item::localized)
        .collect()
}

// 修改时保留隐藏项和另一平台的有效命令, 仅在显示时过滤.
fn sequence(opts: &ToolbarSettings) -> Vec<Item> {
    if opts.order.is_empty() {
        return ITEMS.to_vec();
    }
    // 顺序可能来自旧版,其它平台或损坏的配置.只接收已知且唯一的 ID.
    let mut items = Vec::with_capacity(ITEMS.len());
    for id in &opts.order {
        let entry = match id.as_str() {
            ROW_BREAK => Some(BREAK_ITEM),
            id if id.starts_with("sep") => SEPARATORS
                .iter()
                .find(|s| **s == id)
                .map(|s| separator_item(s)),
            #[cfg(not(target_os = "macos"))]
            "mac-window-pin" => Some(item("mac-window-pin", "pushpin", "窗口置顶")),
            _ => ITEMS
                .iter()
                .find(|it| it.id == id)
                .copied()
                .or_else(|| GAPS.iter().find(|gap| **gap == id).map(|id| gap_item(id))),
        };
        if let Some(it) = entry
            && !items.contains(&it)
        {
            items.push(it);
        }
    }
    // 补齐旧版缺失的命令时, 保留用户有意留空的第二行.
    let empty_second = items.last() == Some(&BREAK_ITEM);
    if empty_second {
        items.pop();
    }
    let has_gap = items.iter().any(|it| is_gap(it.id));
    for it in ITEMS {
        // 删除最后一个间隔用原有 hidden 集合记录,兼容未包含间隔的旧版顺序.
        if it.id == "gap" && (has_gap || opts.hidden.contains("gap")) {
            continue;
        }
        if !items.contains(it) {
            items.push(*it);
        }
    }
    for (new, anchor) in [
        ("batch-rename", "rename"),
        ("search-box", "gap"),
        ("preview-pane", "sidebar"),
        ("workspace-new", "stacked"),
        ("link-browse", "stacked"),
        ("compare-panes", "link-browse"),
        ("columns", "display"),
        ("tree", "columns"),
        #[cfg(target_os = "macos")]
        ("mac-window-pin", "display"),
    ] {
        if !opts.order.iter().any(|id| id == new)
            && let Some(index) = items.iter().position(|it| it.id == new)
        {
            let item = items.remove(index);
            let pos = items
                .iter()
                .position(|it| {
                    if anchor == "gap" {
                        is_gap(it.id)
                    } else {
                        it.id == anchor
                    }
                })
                .map_or(items.len(), |pos| pos + 1);
            items.insert(pos, item);
        }
    }
    if empty_second {
        items.push(BREAK_ITEM);
    }
    items
}

fn save(opts: &mut ToolbarSettings, items: Vec<Item>) {
    opts.order = items.into_iter().map(|it| it.id.to_owned()).collect();
}

pub(crate) fn is_fixed(opts: &ToolbarSettings) -> bool {
    opts.order.iter().any(|id| id == ROW_BREAK)
}

pub(crate) fn fix_rows(opts: &mut ToolbarSettings, before: Option<&str>) {
    let mut items = sequence(opts);
    items.retain(|it| it.id != ROW_BREAK);
    let index = if let Some(id) = before {
        let Some(index) = items.iter().position(|it| it.id == id) else {
            return;
        };
        index
    } else {
        items.len()
    };
    items.insert(index, BREAK_ITEM);
    save(opts, items);
}

pub(crate) fn auto_rows(opts: &mut ToolbarSettings) {
    opts.order.retain(|id| id != ROW_BREAK);
}

pub(super) fn place_at_edge(opts: &mut ToolbarSettings, source: &str, row: usize, end: bool) {
    if row > 1 || source == ROW_BREAK || !is_fixed(opts) {
        return;
    }
    let mut items = sequence(opts);
    let Some(index) = items.iter().position(|it| it.id == source) else {
        return;
    };
    let moved = items.remove(index);
    // 先取出源项目, 再根据分界确定落点.第一行末尾与第二行开头相邻但不等价.
    let Some(split) = items.iter().position(|it| it.id == ROW_BREAK) else {
        return;
    };
    let index = match (row, end) {
        (0, false) => 0,
        (0, true) => split,
        (1, false) => split + 1,
        _ => items.len(),
    };
    items.insert(index, moved);
    save(opts, items);
}

fn available(items: &[Item]) -> Option<&'static str> {
    GAPS.iter()
        .copied()
        .find(|id| !items.iter().any(|item| item.id == *id))
}
pub(crate) fn can_add_gap(opts: &ToolbarSettings) -> bool {
    // 只有完全没有间隔时才可能补入默认间隔, 此时也仍然可以新增.
    opts.order.len() < GAPS.len()
        || GAPS
            .iter()
            .any(|id| !opts.order.iter().any(|item| item == id))
}

fn free_separator(opts: &ToolbarSettings) -> Option<&'static str> {
    SEPARATORS
        .iter()
        .copied()
        .find(|id| opts.hidden.contains(*id))
        .or_else(|| {
            SEPARATORS[3..]
                .iter()
                .copied()
                .find(|id| !opts.order.iter().any(|item| item == id))
        })
}

pub(crate) fn can_add_separator(opts: &ToolbarSettings) -> bool {
    free_separator(opts).is_some()
}

pub(crate) fn insert_separator(
    opts: &mut ToolbarSettings,
    target: &str,
    after: bool,
) -> Option<&'static str> {
    let id = free_separator(opts)?;
    let mut items = sequence(opts);
    items.retain(|it| it.id != id);
    let index = insertion_index(&items, target, after)?;
    items.insert(index, separator_item(id));
    opts.hidden.remove(id);
    save(opts, items);
    Some(id)
}

fn insertion_index(items: &[Item], target: &str, after: bool) -> Option<usize> {
    if target.is_empty() {
        Some(items.len())
    } else {
        Some(items.iter().position(|it| it.id == target)? + usize::from(after))
    }
}

pub(crate) fn insert_gap(
    opts: &mut ToolbarSettings,
    target: &str,
    after: bool,
) -> Option<&'static str> {
    let mut items = sequence(opts);
    let id = available(&items)?;
    let index = insertion_index(&items, target, after)?;
    items.insert(index, gap_item(id));
    opts.hidden.remove("gap");
    save(opts, items);
    Some(id)
}
pub(crate) fn remove_gap(opts: &mut ToolbarSettings, id: &str) {
    let mut items = sequence(opts);
    if !is_gap(id) || !items.iter().any(|it| it.id == id) {
        return;
    }
    items.retain(|it| it.id != id);
    if !items.iter().any(|it| is_gap(it.id)) {
        opts.hidden.insert("gap".into());
    }
    save(opts, items);
}

pub(crate) fn reposition(opts: &mut ToolbarSettings, id: &str, target: &str, after: bool) {
    if id == target {
        return;
    }
    let mut items = sequence(opts);
    let Some(from) = items.iter().position(|it| it.id == id) else {
        return;
    };
    let it = items.remove(from);
    let Some(to) = items.iter().position(|it| it.id == target) else {
        return;
    };
    items.insert(to + usize::from(after), it);
    save(opts, items);
}

pub(crate) fn reset(opts: &mut ToolbarSettings) {
    opts.order.clear();
    opts.show_columns = false;
    opts.show_tree = false;
    opts.hidden.clear();
    opts.pinned_tools.clear();
    opts.search_width = ToolbarSettings::default().search_width;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(opts: &ToolbarSettings) -> Vec<&'static str> {
        ordered(opts).into_iter().map(|it| it.id).collect()
    }

    #[test]
    fn hidden_separator_can_be_reinserted_without_resetting_the_layout() {
        let mut opts = ToolbarSettings::default();
        opts.hidden.extend(["sep1".into(), "copy".into()]);
        let before = opts.clone();
        assert_eq!(insert_separator(&mut opts, "not-a-command", true), None);
        assert_eq!(opts, before);
        assert_eq!(insert_separator(&mut opts, "back", true), Some("sep1"));
        assert!(!opts.hidden.contains("sep1"));
        assert!(opts.hidden.contains("copy"));
        assert!(ids(&opts).starts_with(&["back", "sep1", "forward"]));
        assert_eq!(ids(&opts).iter().filter(|id| **id == "sep1").count(), 1);
        assert_eq!(
            insert_separator(&mut opts, "search-box", false),
            Some("sep4")
        );
        assert!(
            ids(&opts)
                .windows(3)
                .any(|w| w == ["gap", "sep4", "search-box"])
        );
        reset(&mut opts);
        assert_eq!(ordered(&opts), ITEMS);
    }

    #[test]
    fn new_separators_respect_row_edges_and_auto_wrap() {
        let mut opts = ToolbarSettings::default();
        Edit::new(&opts, Some("search-box")).place(
            &mut opts,
            Drag::NewSeparator,
            Target::Edge(1, false),
        );
        Edit::new(&opts, None).place(&mut opts, Drag::NewSeparator, Target::Edge(0, true));
        assert!(
            ids(&opts)
                .windows(5)
                .any(|w| w == ["gap", "sep5", ROW_BREAK, "sep4", "search-box"])
        );
        opts.hidden.insert("sep4".into());
        Edit::new(&opts, None).place(&mut opts, Drag::NewSeparator, Target::At("settings", true));
        assert!(ids(&opts).ends_with(&["settings", "sep4"]));
        assert_eq!(ids(&opts).iter().filter(|id| **id == "sep4").count(), 1);
    }

    #[test]
    fn separator_ids_are_bounded_and_independent_of_gaps() {
        let mut opts = ToolbarSettings::default();
        for id in &SEPARATORS[3..] {
            assert_eq!(insert_separator(&mut opts, "", true), Some(*id));
        }
        assert!(!can_add_separator(&opts));
        assert!(can_add_gap(&opts));
        let before = opts.clone();
        Edit::new(&opts, Some("gap")).place(&mut opts, Drag::NewSeparator, Target::Edge(1, false));
        assert_eq!(opts, before);
        opts.hidden.insert("sep32".into());
        assert_eq!(insert_separator(&mut opts, "", true), Some("sep32"));
        opts.order
            .extend(["sep32".into(), "sep33".into(), "sep0".into()]);
        assert_eq!(
            ids(&opts).iter().filter(|id| is_separator(id)).count(),
            SEPARATORS.len()
        );
        assert_eq!(ids(&opts).len(), ITEMS.len() + SEPARATORS.len() - 3);
    }

    #[test]
    fn explicit_boundary_survives_search_and_gap_moves() {
        let mut opts = ToolbarSettings::default();
        assert!(!is_fixed(&opts));
        fix_rows(&mut opts, Some("gap"));
        reposition(&mut opts, "search-box", "gap", false);
        let moved = ids(&opts);
        assert!(
            moved
                .windows(3)
                .any(|w| w == [ROW_BREAK, "search-box", "gap"])
        );
        remove_gap(&mut opts, "gap");
        assert!(is_fixed(&opts));
        assert!(
            ids(&opts)
                .windows(2)
                .any(|w| w == [ROW_BREAK, "search-box"])
        );
        fix_rows(&mut opts, Some("display"));
        assert!(ids(&opts).windows(2).any(|w| w == [ROW_BREAK, "display"]));
        reposition(&mut opts, ROW_BREAK, "display", true);
        assert!(ids(&opts).windows(2).any(|w| w == ["display", ROW_BREAK]));
        let mut expected = ids(&opts);
        expected.retain(|id| *id != ROW_BREAK);
        auto_rows(&mut opts);
        assert!(!is_fixed(&opts));
        assert_eq!(ids(&opts), expected);
    }

    #[test]
    fn row_edges_are_unambiguous_even_in_an_empty_row() {
        let mut opts = ToolbarSettings::default();
        fix_rows(&mut opts, None);
        assert_eq!(ids(&opts).last(), Some(&ROW_BREAK));
        place_at_edge(&mut opts, "search-box", 1, false);
        Edit::new(&opts, None).place(&mut opts, Drag::NewGap, Target::Edge(1, true));
        assert!(ids(&opts).ends_with(&[ROW_BREAK, "search-box", "gap-2"]));
        place_at_edge(&mut opts, "gap-2", 0, true);
        assert!(ids(&opts).ends_with(&["gap-2", ROW_BREAK, "search-box"]));
        fix_rows(&mut opts, Some("back"));
        assert_eq!(ids(&opts)[0], ROW_BREAK);
        place_at_edge(&mut opts, "search-box", 0, false);
        place_at_edge(&mut opts, "back", 1, true);
        assert!(ids(&opts).starts_with(&["search-box", ROW_BREAK, "forward"]));
        assert_eq!(ids(&opts).last(), Some(&"back"));
        reset(&mut opts);
        assert!(!is_fixed(&opts));
        assert_eq!(ordered(&opts), ITEMS);
    }

    #[test]
    fn partial_settings_keep_one_boundary_and_hidden_entries() {
        let mut opts = ToolbarSettings {
            order: ["up", "back", ROW_BREAK, ROW_BREAK, "unknown"]
                .map(String::from)
                .into(),
            ..Default::default()
        };
        opts.hidden.insert("back".into());
        assert_eq!(ids(&opts).last(), Some(&ROW_BREAK));
        let before = opts.clone();
        place_at_edge(&mut opts, ROW_BREAK, 0, false);
        Edit::new(&opts, None).place(&mut opts, Drag::NewGap, Target::Edge(2, true));
        fix_rows(&mut opts, Some("unknown"));
        assert_eq!(opts, before);
        place_at_edge(&mut opts, "up", 1, false);
        assert_eq!(opts.order.iter().filter(|id| *id == ROW_BREAK).count(), 1);
        assert!(ids(&opts).ends_with(&[ROW_BREAK, "up"]));
        assert_eq!(ids(&opts)[0], "back");
        assert!(opts.hidden.contains("back"));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn editing_locally_keeps_other_platform_commands_out_of_view() {
        let mut opts = ToolbarSettings {
            order: ["back", ROW_BREAK, "mac-window-pin", "display"]
                .map(String::from)
                .into(),
            ..Default::default()
        };
        assert!(!ids(&opts).contains(&"mac-window-pin"));
        place_at_edge(&mut opts, "search-box", 1, false);
        let saved: Vec<_> = opts.order.iter().map(String::as_str).collect();
        assert!(saved.starts_with(&["back", ROW_BREAK, "search-box", "mac-window-pin", "display"]));
        assert!(ids(&opts).starts_with(&["back", ROW_BREAK, "search-box", "display"]));
    }

    #[test]
    fn gaps_move_independently_and_the_last_one_stays_removed() {
        let mut opts = ToolbarSettings::default();
        let extra = insert_gap(&mut opts, "delete", false).unwrap();
        let tail = insert_gap(&mut opts, "settings", true).unwrap();
        assert_ne!(extra, tail);
        let initial = ids(&opts);
        assert_eq!(initial.last(), Some(&tail));
        assert!(initial.windows(2).any(|p| p == [extra, "delete"]));
        reposition(&mut opts, extra, "search-box", true);
        assert!(ids(&opts).windows(2).any(|p| p == ["search-box", extra]));
        remove_gap(&mut opts, "gap");
        assert_eq!(ids(&opts).iter().filter(|id| is_gap(id)).count(), 2);
        remove_gap(&mut opts, extra);
        remove_gap(&mut opts, tail);
        let saved = opts.clone();
        assert!(!ids(&saved).iter().any(|id| is_gap(id)));
        assert_eq!(insert_gap(&mut opts, "", true), Some("gap"));
        assert_eq!(ids(&opts).last(), Some(&"gap"));
        reset(&mut opts);
        assert_eq!(ordered(&opts), ITEMS);
    }

    #[test]
    fn damaged_ids_cannot_create_duplicate_commands_or_unbounded_gaps() {
        let mut opts = ToolbarSettings {
            order: vec![
                "gap-3".into(),
                "gap-3".into(),
                "gap-999999".into(),
                "back".into(),
                "back".into(),
            ],
            ..Default::default()
        };
        assert_eq!(ordered(&opts).len(), ITEMS.len());
        let unchanged = opts.clone();
        remove_gap(&mut opts, "back");
        assert_eq!(insert_gap(&mut opts, "unknown", false), None);
        assert_eq!(opts, unchanged);
        for _ in 1..GAPS.len() {
            assert!(insert_gap(&mut opts, "back", true).is_some());
        }
        assert!(!can_add_gap(&opts));
        assert_eq!(insert_gap(&mut opts, "back", true), None);
        assert_eq!(ordered(&opts).len(), ITEMS.len() - 1 + GAPS.len());
    }
}
