use super::*;
const FIELDS: [usize; 4] = [1, 2, 5, 6];
const ATTRS: [&str; 8] = [
    "只读",
    "隐藏",
    "系统",
    "存档",
    "已压缩",
    "已加密",
    "链接",
    "离线",
];
const WILD: [(&str, &str); 3] = [
    ("*", "任意多个字符"),
    ("?", "任意单个字符"),
    (", ", "多个条件任选其一"),
];
const REGEX: [(&str, &str); 9] = [
    ("^", "开头"),
    ("$", "结尾"),
    (".", "任意单个字符"),
    (".*", "任意多个字符"),
    (r"\d+", "一个或多个数字"),
    (r"\.", "英文句点"),
    ("|", "或"),
    ("[a-z]", "小写字母"),
    ("(?i)", "忽略大小写"),
];
impl Form {
    pub(super) fn validate_filters(
        &mut self,
        r: &FolderRule,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Err(i) = r.options.compile_filters() else {
            return true;
        };
        self.pending = None;
        self.page = 4;
        self.saving_template = false;
        self.error = Some(tr("正则表达式无效或过于复杂"));
        self.scroll[2].set_offset(Default::default());
        self.fields[FIELDS[i]].update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
        false
    }
    fn filter_field(&self, i: usize, p: theme::Palette, cx: &Context<Self>) -> Div {
        let is_regex = self.rule.options.regex[i];
        let weak = cx.weak_entity();
        let field = self.fields[FIELDS[i]].clone();
        let insert = btn(("symbol", i), tr("插入"))
            .ghost()
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopLeft, move |mut m, _, _| {
                let choices: &[(&str, &str)] = if is_regex { &REGEX } else { &WILD };
                for &(token, desc) in choices {
                    let field = field.clone();
                    let weak = weak.clone();
                    m = m.item(
                        PopupMenuItem::new(format!("{token}    {}", tr(desc))).on_click(
                            move |_, w, cx| {
                                field.update(cx, |s, cx| {
                                    s.focus(w, cx);
                                    s.insert(token, w, cx)
                                });
                                let _ = weak.update(cx, |_, cx| cx.notify());
                            },
                        ),
                    )
                }
                m
            });
        let mask = self.rule.options.attributes[i];
        let weak = cx.weak_entity();
        let attr = btn(
            ("attr", i),
            if mask == 0 {
                tr("属性").to_owned()
            } else {
                format!("{} ({})", tr("属性"), mask.count_ones())
            },
        )
        .ghost()
        .dropdown_caret(true)
        .dropdown_menu_with_anchor(gpui::Corner::TopLeft, move |mut m, _, _| {
            for (bit, label) in ATTRS.into_iter().enumerate() {
                let weak = weak.clone();
                m = m.item(
                    PopupMenuItem::new(tr(label))
                        .checked(mask & (1 << bit) != 0)
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |f, cx| {
                                f.rule.options.attributes[i] ^= 1 << bit;
                                cx.notify()
                            });
                        }),
                )
            }
            m
        });
        let mut field = stack()
            .flex_1()
            .p_2()
            .gap_1()
            .child(
                row()
                    .flex_wrap()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(tr(if i < 2 {
                                "文件名"
                            } else {
                                "文件夹名称"
                            })),
                    )
                    .child(insert),
            )
            .child(Input::new(&self.fields[FIELDS[i]]).small().h(px(69.)))
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .child(
                        Checkbox::new(("regex", i))
                            .checked(is_regex)
                            .label(tr("正则表达式"))
                            .on_click(cx.listener(move |f, v: &bool, _, cx| {
                                f.rule.options.regex[i] = *v;
                                f.error = None;
                                cx.notify()
                            })),
                    )
                    .child(attr),
            );
        if mask != 0 {
            field = field.child(
                div()
                    .text_color(p.accent)
                    .text_size(theme::SMALL_TEXT)
                    .child(
                        ATTRS
                            .into_iter()
                            .enumerate()
                            .filter(|(b, _)| mask & (1 << b) != 0)
                            .map(|(_, s)| tr(s))
                            .collect::<Vec<_>>()
                            .join(", "),
                    ),
            )
        }
        field
    }
    pub(super) fn filters(&self, p: theme::Palette, cx: &Context<Self>) -> Div {
        let mut page = stack();
        for (i, (title, desc)) in [
            ("显示筛选", "只显示匹配项, 留空则不限制"),
            ("隐藏筛选", "隐藏匹配项, 优先于显示筛选"),
        ]
        .into_iter()
        .enumerate()
        {
            page = page.child(
                section(p, title).child(hint(p, desc)).child(
                    div()
                        .flex()
                        .child(self.filter_field(i, p, cx))
                        .child(div().w(px(1.)).bg(p.border))
                        .child(self.filter_field(i + 2, p, cx)),
                ),
            );
        }
        page.child(hint(
            p,
            "通配符用逗号或换行分隔, 如 *.jpg, *.png. 正则表达式用 | 表示或",
        ))
        .child(hint(
            p,
            "勾选多个属性时匹配任一属性, 填写名称时还须匹配名称",
        ))
    }
}
