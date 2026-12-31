use super::*;

const KEYS: [Option<SortKey>; 7] = [
    None,
    Some(Kind),
    Some(Name),
    Some(Size),
    Some(Modified),
    Some(Created),
    Some(Accessed),
];

impl Form {
    pub(super) fn group_page(&self, ws: &Workspace, p: theme::Palette, cx: &Context<Self>) -> Div {
        let o = self.rule.view.extra;
        let label = |k: Option<SortKey>| k.map_or(tr("不分组"), column_label);
        let by = self.menu(
            "group-key",
            label(o.group).into(),
            KEYS.map(|k| label(k).to_owned()).to_vec(),
            |f, i, _, _| {
                let o = &mut f.rule.view.extra;
                o.group = KEYS[i];
                if o.group.is_some() {
                    o.manual = false
                }
            },
            cx,
        );
        let mut choices = section(p, "分组方式").child(setting_row(
            tr("分组依据"),
            tr("同类项目放在一起, 组内沿用排序页的设置"),
            p,
            by,
        ));
        let Some(key) = o.group else {
            let mut examples = section(p, "常用分组");
            for (i, (k, desc)) in [
                (Kind, "按扩展名归类, 例如 JPG, PDF, ZIP"),
                (Modified, "按天或按月查看最近改动"),
                (Size, "按大小区间查找大文件"),
                (Name, "按名称首字符归类"),
            ]
            .into_iter()
            .enumerate()
            {
                if i > 0 {
                    examples = examples.child(divider(p))
                }
                examples = examples.child(setting_row(
                    column_label(k),
                    tr(desc),
                    p,
                    btn(("try-group", i), tr("使用"))
                        .outline()
                        .on_click(cx.listener(move |f, _, _, cx| {
                            f.rule.view.extra.group = Some(k);
                            f.rule.view.extra.manual = false;
                            cx.notify()
                        })),
                ));
            }
            return stack()
                .child(choices)
                .child(examples)
                .when(o.manual, |d| d.child(hint(p, "启用分组会关闭手动排序")));
        };
        let date = matches!(key, Modified | Created | Accessed);
        let direction = if date {
            ["最新在前", "最早在前"]
        } else {
            ["升序", "降序"]
        };
        choices = choices.child(divider(p)).child(setting_row(
            tr("组的顺序"),
            "",
            p,
            self.menu(
                "group-direction",
                tr(direction[usize::from(o.group_reverse)]).into(),
                direction.map(|s| tr(s).to_owned()).to_vec(),
                |f, i, _, _| f.rule.view.extra.group_reverse = i == 1,
                cx,
            ),
        ));
        if date {
            choices = choices.child(divider(p)).child(setting_row(
                tr("日期间隔"),
                "",
                p,
                self.menu(
                    "group-interval",
                    tr(if o.group_month { "按月" } else { "按天" }).into(),
                    ["按天", "按月"].map(|s| tr(s).to_owned()).to_vec(),
                    |f, i, _, _| f.rule.view.extra.group_month = i == 1,
                    cx,
                ),
            ));
        }
        let forced = matches!(key, Kind | Size);
        choices = choices.child(divider(p)).child(setting_row(
            tr("文件夹单独分组"),
            if forced {
                tr("按类型或大小分组时, 文件夹固定单独显示")
            } else {
                ""
            },
            p,
            Switch::new("group-folders")
                .small()
                .checked(forced || o.group_folders)
                .disabled(forced)
                .on_click(cx.listener(|f, b: &bool, _, cx| {
                    f.rule.view.extra.group_folders = *b;
                    cx.notify()
                })),
        ));
        let mut sample = section(p, "分组预览");
        let mode = Display::restored(&self.rule.view);
        if !mode.details() && mode.preset() != Display::List {
            sample = sample.child(setting_row(
                tr("当前视图只调整顺序"),
                tr("详情, 详情+缩略图和列表显示组名"),
                p,
                btn("details", tr("切换到详情"))
                    .outline()
                    .on_click(cx.listener(|f, _, _, cx| {
                        f.rule.view.mode = 0;
                        f.rule.view.icon_size = 0;
                        cx.notify()
                    })),
            ));
        }
        let entries = ws
            .panes
            .iter()
            .take(2)
            .flat_map(|pane| &pane.tabs)
            .find(|t| t.path() == self.rule.view.path && !t.search.active())
            .and_then(|t| t.listing.as_ref());
        if let Some(list) = entries {
            // 只对已经加载的可见项目取样, 不遍历磁盘或读取元数据
            let mut groups = std::collections::BTreeMap::new();
            for &i in list.order.iter().take(256) {
                let e = &list.directory.entries[i];
                if let Some(rank) = o.group_rank(e) {
                    let candidate = e.name();
                    let (count, name) = groups.entry(rank).or_insert((0, candidate));
                    *count += 1;
                    if candidate < *name {
                        *name = candidate
                    }
                }
            }
            if groups.is_empty() {
                sample = sample.child(hint(p, "当前没有可预览的项目"))
            }
            for (rank, (count, name)) in groups.into_iter().take(6) {
                sample = sample.child(
                    row()
                        .py_2()
                        .px(theme::INSET)
                        .border_b_1()
                        .border_color(p.line)
                        .child(
                            div()
                                .w(px(130.))
                                .truncate()
                                .text_color(p.accent)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(crate::file_list::group_title(rank, o.group_month)),
                        )
                        .child(
                            div()
                                .w(px(55.))
                                .text_color(p.muted)
                                .child(count.to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .child(name.to_string_lossy().into_owned()),
                        ),
                );
            }
            sample = sample.child(hint(
                p,
                "取当前列表前 256 项, 最多展示 6 组, 每组显示数量和一个示例",
            ))
        } else {
            sample = sample.child(hint(p, "打开此文件夹后可预览分组"))
        }
        stack().child(choices).child(sample)
    }
}
