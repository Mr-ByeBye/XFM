use super::*;

pub(super) const ARROW_WIDTH: f32 = 18.;

fn extra_width(item: Item) -> f32 {
    if item.id == "compare-panes" {
        ARROW_WIDTH
    } else {
        0.
    }
}

pub(in crate::window) fn button_size(icon: u16) -> (f32, f32) {
    match icon {
        16 => (24., 24.),
        24 => (31., 34.),
        28 => (35., 36.),
        32 => (39., 38.),
        _ => (27., 30.),
    }
}

pub(super) struct Slot {
    pub item: Item,
    pub left: bool,
    pub label: bool,
    pub(super) width: f32,
}

pub(super) struct Layout {
    slots: Vec<Slot>,
    split: usize,
    pub gap: f32,
    // 在编辑时临时隐藏搜索框之前, 记住屏幕上的自动分界.
    pub auto_wrap: Option<&'static str>,
}

impl Layout {
    pub(super) fn new(
        opts: &ToolbarSettings,
        dual: bool,
        editing: bool,
        reveal_search: bool,
        width: f32,
        label_cost: impl Fn(Item) -> f32,
    ) -> Self {
        let icon = opts.icon_size();
        let (button, _) = button_size(icon);
        let gap = if icon == 32 { 2. } else { 4. };
        let mut left = true;
        let mut slots = Vec::with_capacity(ITEMS.len());
        let mut temporary_search = None;
        let mut fixed_split = None;
        for item in ordered(opts) {
            if !dual && matches!(item.id, "link-browse" | "compare-panes") {
                continue;
            }
            if item.id == ROW_BREAK {
                fixed_split = Some(slots.len());
                continue;
            }
            if item.hidden(opts) {
                if item.id != "search-box" || !reveal_search {
                    continue;
                }
                temporary_search = Some(slots.len());
            }
            let label = !item.symbol.is_empty()
                && item.id != "search-box"
                && if left {
                    opts.left_labels
                } else {
                    opts.right_labels
                };
            let width = match item.id {
                id if is_gap(id) => f32::from(theme::INSET),
                // 搜索框在首选宽度和最小宽度之间由 flex 收缩
                "search-box" => f32::from(theme::SEARCH_MIN),
                _ if item.symbol.is_empty() => 9., // 分隔线 1 + 两侧各 4
                _ if label => f32::from(icon) + label_cost(item),
                _ => button,
            } + extra_width(item);
            slots.push(Slot {
                item,
                left,
                label,
                width,
            });
            if is_gap(item.id) {
                left = false;
            }
        }
        let available = width - f32::from(theme::INSET) * 2.;
        let mut layout = Self {
            split: slots.len(),
            slots,
            gap,
            auto_wrap: None,
        };
        layout.fit(available, button, editing, fixed_split);
        // 快捷键临时唤出的隐藏搜索栏也参与分行.编辑时只移走该项,
        // 其余按钮留在原行, 用户仍可从恢复菜单重新启用搜索栏.
        if editing && let Some(index) = temporary_search {
            layout.slots.remove(index);
            if index < layout.split {
                layout.split -= 1;
            }
            if layout.split == 0 && fixed_split.is_none() {
                layout.split = layout.slots.len();
            }
        }
        layout
    }

    fn fit(&mut self, available: f32, button: f32, editing: bool, fixed_split: Option<usize>) {
        let gap = self.gap;
        let width = |slots: &[Slot], icons_only: bool| {
            slots
                .iter()
                .map(|s| {
                    gap + if icons_only && s.label {
                        button + extra_width(s.item)
                    } else {
                        s.width
                    }
                })
                .sum::<f32>()
                - gap
        };
        if let Some(split) = fixed_split {
            self.split = split;
        } else if width(&self.slots, false) <= available {
            return;
        } else if let Some(split) = (1..self.slots.len()).min_by_key(|&at| {
            // 自动模式优先在默认间隔处分行, 再考虑其它间隔和两行宽度.
            let (a, b) = self.slots.split_at(at);
            let widest = |icons| width(a, icons).max(width(b, icons));
            let full = widest(false);
            (
                widest(true) > available,
                full > available,
                full <= available && b[0].item.id != "gap",
                full <= available && !is_gap(b[0].item.id),
                full.ceil() as u32,
            )
        }) {
            self.split = split;
            self.auto_wrap = Some(self.slots[split].item.id);
        }
        // 两种模式的分行相同.极窄时编辑仍保留启用的文字,各行可独立滚动.
        if editing {
            return;
        }
        let (first, second) = self.slots.split_at_mut(self.split);
        for row in [first, second] {
            // 两行仍放不下时先收起最长的文字, 只影响本帧, 保留图标和提示
            let mut excess = width(row, false) - available;
            while excess > 0. {
                let Some(slot) = row
                    .iter_mut()
                    .filter(|s| s.label)
                    .max_by_key(|s| s.width as u32)
                else {
                    break;
                };
                slot.label = false;
                let compact = button + extra_width(slot.item);
                excess -= slot.width - compact;
                slot.width = compact;
            }
            // Mac 额外的置顶按钮可能让固定行在收完文字后仍放不下, 优先收紧间距
            #[cfg(target_os = "macos")]
            if excess > 0. && row.len() > 1 {
                let shrink = (excess / (row.len() - 1) as f32).ceil();
                self.gap = self.gap.min((gap - shrink).max(1.));
            }
        }
    }

    pub(super) fn rows(&self) -> [&[Slot]; 2] {
        let (first, second) = self.slots.split_at(self.split);
        [first, second]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_fits(layout: &Layout, width: f32) {
        for row in layout.rows() {
            let used = row.iter().map(|s| s.width + layout.gap).sum::<f32>() - layout.gap;
            assert!(used + f32::from(theme::INSET) * 2. <= width);
        }
    }

    #[test]
    fn legacy_group_button_does_not_displace_other_tools() {
        let opts = ToolbarSettings {
            order: ["up", "tab-groups", "back", "gap", "settings"]
                .map(String::from)
                .into(),
            ..Default::default()
        };
        let items = ordered(&opts);
        assert_eq!(items[0].id, "up");
        assert_eq!(items[1].id, "back");
        assert!(!items.iter().any(|it| it.id == "tab-groups"));
        for editing in [false, true] {
            let layout = Layout::new(&opts, true, editing, false, 1600., |_| 56.);
            assert!(
                !layout
                    .slots
                    .iter()
                    .any(|s| s.item.id == "tab-groups" || s.label)
            );
        }
    }

    #[test]
    fn dual_actions_are_contextual_and_reserve_the_menu_target() {
        let opts = ToolbarSettings::default();
        for editing in [false, true] {
            for dual in [false, true] {
                let layout = Layout::new(&opts, dual, editing, false, 2400., |_| 56.);
                let ids: Vec<_> = layout.slots.iter().map(|s| s.item.id).collect();
                let pos = ids.iter().position(|&id| id == "stacked").unwrap();
                if dual {
                    assert_eq!(&ids[pos + 1..pos + 3], &["link-browse", "compare-panes"]);
                    assert_eq!(
                        layout.slots[pos + 2].width,
                        button_size(opts.icon_size()).0 + ARROW_WIDTH
                    );
                } else {
                    assert!(!ids.contains(&"link-browse") && !ids.contains(&"compare-panes"));
                }
            }
        }
    }

    #[test]
    fn dropping_search_at_start_of_second_row_keeps_it_there() {
        let mut opts = ToolbarSettings {
            left_labels: true,
            right_labels: true,
            icon_size: Some(24),
            ..Default::default()
        };
        let draw = |prefs: &ToolbarSettings, editing, width| {
            Layout::new(prefs, true, editing, false, width, |_| 56.)
        };
        let before = draw(&opts, true, 1521.);
        let target = before.rows()[1][0].item.id;
        assert_eq!(target, "gap");
        let search = before.rows()[1][1].item;
        assert_eq!(search.id, "search-box");
        Edit::new(&opts, before.auto_wrap).place(
            &mut opts,
            Drag::Existing(search),
            Target::At(target, false),
        );
        for width in [900., 1521., 2600.] {
            for editing in [false, true] {
                let after = draw(&opts, editing, width);
                assert_eq!(after.rows()[1][0].item.id, "search-box");
                assert_eq!(after.rows()[1][1].item.id, "gap");
            }
        }
        auto_rows(&mut opts);
        assert!(draw(&opts, false, 2600.).rows()[1].is_empty());
    }

    #[test]
    fn scaled_window_wraps_at_spacer_and_restores_one_row() {
        let opts = ToolbarSettings {
            left_labels: true,
            right_labels: true,
            icon_size: Some(16),
            ..Default::default()
        };
        let cost = |item: Item| if item.id == "terminal" { 154. } else { 56. };
        let width = 2552. / 2.;
        let layout = Layout::new(&opts, true, false, false, width, cost);
        assert_fits(&layout, width);
        let [first, second] = layout.rows();
        assert!(first.iter().all(|s| s.left));
        assert_eq!(second[0].item.id, "gap");
        assert_eq!(second[1].item.id, "search-box");
        assert_eq!(second.last().unwrap().item.id, "settings");
        assert!(
            layout
                .slots
                .iter()
                .filter(|s| !s.item.symbol.is_empty() && s.item.id != "search-box")
                .all(|s| s.label)
        );
        assert!(Layout::new(&opts, true, false, false, 2552., cost).rows()[1].is_empty());
        assert!(
            Layout::new(&ToolbarSettings::default(), true, false, false, width, cost).rows()[1]
                .is_empty()
        );
    }

    #[test]
    fn adding_preview_to_a_custom_two_row_layout_keeps_existing_buttons() {
        let mut order: Vec<_> = ITEMS
            .iter()
            .filter(|it| it.id != "preview-pane")
            .map(|it| it.id.to_owned())
            .collect();
        let gap = order.iter().position(|id| id == "gap").unwrap();
        order.insert(gap, ROW_BREAK.into());
        order.swap(0, 3);
        let mut opts = ToolbarSettings {
            order,
            show_columns: true,
            show_tree: true,
            pinned_tools: ["sidebar", "command-palette", "file-tags"]
                .map(String::from)
                .into(),
            left_labels: true,
            right_labels: true,
            ..Default::default()
        };
        opts.hidden.insert("hidden".into());
        for size in ToolbarSettings::ICON_SIZES {
            opts.set_icon_size(size);
            let layout = Layout::new(&opts, true, false, false, 900., |_| 96.);
            assert_fits(&layout, 900.);
            #[cfg(target_os = "macos")]
            if size == 32 {
                assert_eq!(layout.gap, 1.);
                let wide = Layout::new(&opts, true, false, false, 1120., |_| 96.);
                assert_eq!(wide.gap, 2.);
                assert_fits(&wide, 1120.);
            }
            let [first, second] = layout.rows();
            assert_eq!(first[0].item.id, "refresh");
            assert_eq!(second[0].item.id, "gap");
            assert!(
                second
                    .windows(2)
                    .any(|pair| pair[0].item.id == "sidebar" && pair[1].item.id == "preview-pane")
            );
            assert!(
                layout
                    .slots
                    .iter()
                    .map(|slot| slot.item.id)
                    .filter(|id| *id != "preview-pane")
                    .eq(opts
                        .order
                        .iter()
                        .map(String::as_str)
                        .filter(|id| *id != ROW_BREAK && *id != "hidden"))
            );
        }
    }

    #[test]
    fn narrow_windows_preserve_custom_order_and_sides() {
        for icon in ToolbarSettings::ICON_SIZES {
            for left_labels in [false, true] {
                for right_labels in [false, true] {
                    let opts = ToolbarSettings {
                        show_columns: true,
                        show_tree: true,
                        pinned_tools: ["sidebar", "command-palette", "file-tags"]
                            .map(String::from)
                            .into(),
                        left_labels,
                        right_labels,
                        icon_size: Some(icon),
                        order: vec![
                            "settings".into(),
                            "search-box".into(),
                            "up".into(),
                            "gap".into(),
                        ],
                        search_width: theme::SEARCH_MAX,
                        ..Default::default()
                    };
                    let layout = Layout::new(&opts, true, false, false, 900., |_| 146.);
                    assert_fits(&layout, 900.);
                    assert!(layout.slots.iter().map(|s| s.item).eq(ordered(&opts)));
                    for slot in layout.slots.iter().filter(|s| s.label) {
                        assert!(if slot.left { left_labels } else { right_labels });
                    }
                }
            }
        }
    }

    #[test]
    fn edit_keeps_row_breaks_labels_and_order_across_widths() {
        let mut opts = ToolbarSettings {
            left_labels: true,
            right_labels: true,
            icon_size: Some(16),
            ..Default::default()
        };
        let id = insert_gap(&mut opts, "terminal", false).unwrap();
        for width in [830., 1276., 2400.] {
            let get = |edit| {
                Layout::new(&opts, true, edit, false, width, |it| {
                    if it.id == "terminal" { 154. } else { 56. }
                })
            };
            let normal = get(false);
            let edit = get(true);
            assert_eq!(normal.split, edit.split);
            assert!(
                normal
                    .slots
                    .iter()
                    .map(|s| s.item)
                    .eq(edit.slots.iter().map(|s| s.item))
            );
            assert!(
                edit.slots
                    .iter()
                    .filter(|s| !s.item.symbol.is_empty() && s.item.id != "search-box")
                    .all(|s| s.label)
            );
            if width == 1276. {
                assert!(edit.rows()[0].iter().any(|s| s.item.id == id));
                assert_eq!(edit.rows()[1][0].item.id, "gap");
            }
        }
    }

    #[test]
    fn labels_follow_the_first_spacer_in_both_modes() {
        let mut opts = ToolbarSettings {
            left_labels: false,
            right_labels: true,
            ..Default::default()
        };
        let first = insert_gap(&mut opts, "forward", false).unwrap();
        for editing in [false, true] {
            let layout = Layout::new(&opts, true, editing, false, 2600., |_| 50.);
            assert!(!layout.slots[0].label);
            assert_eq!(layout.slots[1].item.id, first);
            assert!(layout.slots[2].label);
        }
        remove_gap(&mut opts, first);
        remove_gap(&mut opts, "gap");
        assert!(
            Layout::new(&opts, true, true, false, 2600., |_| 50.)
                .slots
                .iter()
                .all(|s| s.left && !s.label)
        );
    }

    #[test]
    fn temporary_search_keeps_the_same_wrap_without_exposing_hidden_item_in_editor() {
        let mut opts = ToolbarSettings::default();
        opts.hidden.insert("search-box".into());
        // macOS 多一个置顶按钮, 以各平台隐藏搜索框后恰好能排成一行的宽度为边界
        let base = Layout::new(&opts, true, false, false, f32::INFINITY, |_| 0.);
        let one_row = base.slots.iter().map(|s| s.width + base.gap).sum::<f32>() - base.gap
            + 2. * f32::from(theme::INSET);
        for at_start in [false, true] {
            if at_start {
                reposition(&mut opts, "search-box", "back", false);
            }
            for reveal in [false, true] {
                let normal = Layout::new(&opts, true, false, reveal, one_row, |_| 0.);
                let edit = Layout::new(&opts, true, true, reveal, one_row, |_| 0.);
                assert_eq!(
                    normal.slots.iter().any(|s| s.item.id == "search-box"),
                    reveal
                );
                assert!(edit.slots.iter().all(|s| s.item.id != "search-box"));
                assert_eq!(normal.rows()[1].is_empty(), !reveal);
                for (source, edited) in normal.rows().into_iter().zip(edit.rows()) {
                    assert!(
                        source
                            .iter()
                            .map(|s| s.item.id)
                            .filter(|id| *id != "search-box")
                            .eq(edited.iter().map(|s| s.item.id))
                    );
                }
            }
        }
    }
}
