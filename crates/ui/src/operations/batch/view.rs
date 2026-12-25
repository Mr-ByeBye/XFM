mod presets;
mod range;
use super::*;
use crate::{icons::icon, theme::Palette};
use gpui::{ClickEvent, FontWeight, Render, uniform_list};
use gpui_component::{
    Selectable,
    menu::{ContextMenuExt, DropdownMenu, PopupMenuItem},
    scroll::{Scrollbar, ScrollbarShow},
    tooltip::Tooltip,
};
use std::ops::Range;
use xfm_core::rename::NumberWidth;

fn line() -> Div {
    div().flex().items_center().gap(theme::GAP).flex_shrink_0()
}
fn cell() -> Div {
    div().min_w_0().flex_1().truncate().pr(theme::GAP)
}
fn button(id: &'static str, label: &'static str) -> Button {
    Button::new(id).label(label).small()
}
fn text_input(input: &Entity<InputState>) -> Div {
    div().flex_1().min_w_0().child(Input::new(input).small())
}

#[derive(Clone, Copy)]
struct PresetIndex(usize);
#[derive(Clone, Copy)]
enum Edit {
    Name(usize),
    NewPreset,
    RenamePreset,
}
struct Ghost(String, Palette);
impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(self.1.selected)
            .text_color(self.1.text)
            .text_size(theme::BODY_TEXT)
            .px(theme::INSET)
            .py(theme::GAP)
            .child(self.0.clone())
    }
}
impl Batch {
    fn check(
        &self,
        label: &'static str,
        flag: fn(&mut Rule) -> &mut bool,
        cx: &mut Context<Self>,
    ) -> Checkbox {
        Checkbox::new(label)
            .label(label)
            .checked(*flag(&mut self.rule.clone()))
            .on_click(cx.listener(move |this, v: &bool, _, cx| {
                *flag(&mut this.rule) = *v;
                this.schedule(cx)
            }))
    }
    fn editor(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut modes = line()
            .child(
                button("toggle-presets", xfm_core::tr("预设"))
                    .ghost()
                    .selected(!self.collapsed)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.collapsed = !this.collapsed;
                        cx.notify()
                    })),
            )
            .child(div().w(px(1.)).h(px(16.)).bg(p.border));
        for (m, label) in [
            (Mode::Numbered, xfm_core::tr("快速编号")),
            (Mode::Replace, xfm_core::tr("查找替换")),
            (Mode::Template, xfm_core::tr("命名模板")),
            (Mode::Text, xfm_core::tr("修改文本")),
            (Mode::List, xfm_core::tr("按行命名")),
        ] {
            modes = modes.child(
                button(label, label)
                    .ghost()
                    .selected(self.rule.mode == m)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if this.rule.mode != m {
                            this.active = None;
                        }
                        this.rule.mode = m;
                        this.focus(w, cx);
                        this.schedule(cx)
                    })),
            );
        }
        modes = modes.child(div().flex_1()).child(
            button("reset", xfm_core::tr("重置"))
                .ghost()
                .on_click(cx.listener(|this, _, w, cx| {
                    this.selection.order = (0..this.paths.len()).collect();
                    this.filter = Filter::All;
                    this.load(Rule::default(), None, w, cx)
                })),
        );
        let mut form = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(9.))
            .px(theme::INSET)
            .py(px(10.))
            .child(modes);
        let mut opts = line().gap(theme::INSET);
        if self.rule.mode != Mode::Text || self.rule.case != Case::Extension {
            opts = opts.child(self.check(xfm_core::tr("保留扩展名"), |r| &mut r.protect, cx))
        }
        let pair = |label: &'static str, f| {
            line()
                .child(div().w(px(48.)).text_color(p.muted).child(label))
                .child(text_input(self.field(f)))
        };
        let number = |label: &'static str, f| {
            line()
                .child(label)
                .child(div().w(px(66.)).child(Input::new(self.field(f)).small()))
        };
        match self.rule.mode {
            Mode::Numbered => {
                form = form.child(
                    line()
                        .child(
                            pair(xfm_core::tr("名称"), Field::Base)
                                .flex_1()
                                .min_w_0()
                                .flex_shrink(),
                        )
                        .child(self.check(
                            xfm_core::tr("加上父目录名"),
                            |r| &mut r.include_parent,
                            cx,
                        )),
                );
                let widths = [
                    xfm_core::tr("括号编号"),
                    xfm_core::tr("不补零"),
                    xfm_core::tr("2 位 (01)"),
                    xfm_core::tr("3 位 (001)"),
                    xfm_core::tr("4 位 (0001)"),
                    xfm_core::tr("5 位 (00001)"),
                    xfm_core::tr("6 位 (000001)"),
                ];
                let width = self.rule.number_width as usize;
                let weak = cx.weak_entity();
                let digits = button(
                    "numbered-width",
                    widths.get(width).copied().unwrap_or(widths[0]),
                )
                .dropdown_caret(true)
                .dropdown_menu_with_anchor(
                    gpui::Corner::TopLeft,
                    move |menu, _, _| {
                        widths.iter().enumerate().fold(menu, |menu, (i, &label)| {
                            let weak = weak.clone();
                            menu.item(PopupMenuItem::new(label).checked(width == i).on_click(
                                move |_, _, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        this.rule.number_width = i as u8;
                                        this.schedule(cx)
                                    });
                                },
                            ))
                        })
                    },
                );
                opts = opts
                    .child(digits)
                    .child(number(xfm_core::tr("起始"), Field::Start))
                    .child(number(xfm_core::tr("步长"), Field::Step));
            }
            Mode::Replace => {
                form = form
                    .child(pair(xfm_core::tr("查找"), Field::Find))
                    .child(pair(xfm_core::tr("替换为"), Field::Replace));
                // 提示只占剩余宽度, 行高由复选框决定, 切换正则时预览列表也保持原位
                opts = opts
                    .child(self.check(xfm_core::tr("区分大小写"), |r| &mut r.sensitive, cx))
                    .child(self.check(xfm_core::tr("替换全部"), |r| &mut r.all, cx))
                    .child(self.check(xfm_core::tr("正则表达式"), |r| &mut r.regex, cx))
                    .child(
                        cell()
                            .line_height(gpui::relative(1.))
                            .text_color(p.muted)
                            .child(if self.rule.regex {
                                xfm_core::tr("捕获组用 $1, $2")
                            } else {
                                ""
                            }),
                    );
            }
            Mode::Template => {
                form = form.child(pair(xfm_core::tr("模板"), Field::Template));
                let mut vars = line().gap(px(2.));
                for (token, label) in [
                    ("{name}", xfm_core::tr("原名")),
                    ("{n:3}", xfm_core::tr("序号")),
                    ("{parent}", xfm_core::tr("父目录")),
                    ("{date}", xfm_core::tr("日期")),
                    ("{time}", xfm_core::tr("时间")),
                    ("{created}", xfm_core::tr("创建日期")),
                    ("{modified}", xfm_core::tr("修改日期")),
                    ("{ext}", xfm_core::tr("扩展名")),
                ] {
                    vars = vars.child(
                        button(token, label)
                            .compact()
                            .ghost()
                            .disabled(token == "{ext}" && self.rule.protect)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.field(Field::Template).update(cx, |s, cx| {
                                    s.replace(token, w, cx);
                                    s.focus(w, cx)
                                });
                                this.schedule(cx)
                            })),
                    );
                }
                form = form.child(vars);
                let current = NumberWidth::first(&self.field(Field::Template).read(cx).value());
                let label = match current {
                    None => xfm_core::tr("插入序号").to_owned(),
                    Some(NumberWidth::Auto) => xfm_core::tr("自动位数").to_owned(),
                    Some(NumberWidth::Fixed(1)) => xfm_core::tr("不补零").to_owned(),
                    Some(NumberWidth::Fixed(n)) => {
                        xfm_core::i18n::render("{n} 位", &[format!("{}", n)])
                    }
                };
                let weak = cx.weak_entity();
                let widths = Button::new("digits")
                    .small()
                    .dropdown_caret(true)
                    .w(px(110.))
                    .label(label)
                    .dropdown_menu_with_anchor(gpui::Corner::TopLeft, move |menu, _, _| {
                        use NumberWidth::{Auto, Fixed};
                        [
                            (Auto, xfm_core::tr("自动位数")),
                            (Fixed(1), xfm_core::tr("不补零")),
                            (Fixed(2), xfm_core::tr("2 位 (01)")),
                            (Fixed(3), xfm_core::tr("3 位 (001)")),
                            (Fixed(4), xfm_core::tr("4 位 (0001)")),
                            (Fixed(5), xfm_core::tr("5 位 (00001)")),
                            (Fixed(6), xfm_core::tr("6 位 (000001)")),
                        ]
                        .into_iter()
                        .fold(menu, |menu, (width, title)| {
                            let weak = weak.clone();
                            menu.item(
                                PopupMenuItem::new(title)
                                    .checked(current == Some(width))
                                    .on_click(move |_, w, cx| {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.field(Field::Template).update(cx, |s, cx| {
                                                let text = s.value();
                                                if NumberWidth::first(&text).is_some() {
                                                    s.set_value(width.rewrite(&text), w, cx)
                                                } else {
                                                    s.replace(width.token(), w, cx)
                                                }
                                                s.focus(w, cx)
                                            });
                                            this.schedule(cx);
                                        });
                                    }),
                            )
                        })
                    });
                let count = self.paths.len() - self.selection.excluded.len();
                let example = match (current, self.read_rule(cx)) {
                    (Some(width), Ok(rule)) if rule.step != 0 => width.sample(&rule, count),
                    _ => String::new(),
                };
                opts = opts
                    .child(number(xfm_core::tr("起始"), Field::Start))
                    .child(number(xfm_core::tr("步长"), Field::Step))
                    .child(widths)
                    .child(cell().text_color(p.muted).child(example));
            }
            Mode::Text => {
                form = form.child(
                    line()
                        .child(text_input(self.field(Field::Prefix)))
                        .child(text_input(self.field(Field::Suffix))),
                );
                let mut cases = line().gap(px(2.));
                for (case, label) in [
                    (Case::Keep, xfm_core::tr("保持原样")),
                    (Case::Upper, xfm_core::tr("大写")),
                    (Case::Lower, xfm_core::tr("小写")),
                    (Case::Words, xfm_core::tr("单词首字母大写")),
                    (Case::Extension, xfm_core::tr("扩展名小写")),
                ] {
                    cases = cases.child(
                        button(label, label)
                            .ghost()
                            .selected(self.rule.case == case)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rule.case = case;
                                this.schedule(cx)
                            })),
                    );
                }
                form = form.child(cases);
                opts = opts
                    .child(number(xfm_core::tr("去前"), Field::Left))
                    .child(number(xfm_core::tr("去后"), Field::Right))
                    .child(self.check(xfm_core::tr("首尾去空格"), |r| &mut r.trim, cx))
                    .child(self.check(xfm_core::tr("合并空格"), |r| &mut r.collapse, cx));
            }
            Mode::List => {
                form = form.child(Input::new(self.field(Field::List)).small().h(px(76.)));
                opts = opts.child(div().text_color(p.muted).child(if self.rule.protect {
                    xfm_core::tr("每行一个新名称, 不含扩展名")
                } else {
                    xfm_core::tr("每行一个完整新名称, 包含扩展名")
                }))
            }
        }
        form.child(opts)
    }
}

impl Batch {
    fn preview(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut filters = line()
            .px(theme::INSET)
            .h(px(36.))
            .border_t_1()
            .border_color(p.border)
            .bg(p.chrome);
        for (filter, label) in [
            (Filter::All, xfm_core::tr("全部")),
            (Filter::Changes, xfm_core::tr("有变化")),
            (Filter::Errors, xfm_core::tr("有问题")),
        ] {
            filters = filters.child(
                button(label, label)
                    .ghost()
                    .selected(self.filter == filter)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = filter;
                        this.refilter();
                        cx.notify()
                    })),
            );
        }
        let weak = cx.weak_entity();
        let sort = button("sort", xfm_core::tr("排序"))
            .ghost()
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopLeft, move |menu, _, _| {
                [
                    (xfm_core::tr("原始顺序"), BatchSort::Original),
                    (xfm_core::tr("按文件名"), BatchSort::Name),
                    (xfm_core::tr("按创建时间"), BatchSort::Created),
                    (xfm_core::tr("按修改时间"), BatchSort::Modified),
                    (xfm_core::tr("反转顺序"), BatchSort::Reverse),
                ]
                .into_iter()
                .fold(menu, |menu, (title, how)| {
                    let weak = weak.clone();
                    menu.item(PopupMenuItem::new(title).on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| this.sort_rows(how, cx));
                    }))
                })
            });
        filters = filters
            .child(sort)
            .child(div().flex_1())
            .when(!self.selection.manual.is_empty(), |d| {
                d.child(
                    button("undo-manual", xfm_core::tr("清除手改")).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.selection.manual.clear();
                            this.schedule(cx)
                        },
                    )),
                )
            })
            .child(
                div()
                    .text_color(p.muted)
                    .min_w_0()
                    .truncate()
                    .child(xfm_core::tr("拖入追加, 拖动排序, 双击新名称编辑")),
            );
        let head = line()
            .bg(p.header)
            .text_color(p.muted)
            .h(theme::MENU)
            .px(theme::INSET)
            .child(
                Checkbox::new("all")
                    .checked(
                        self.tree.eligible() > 0
                            && self.selection.excluded.len()
                                == self.paths.len() - self.tree.eligible(),
                    )
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.set_checked(0..this.paths.len(), *checked);
                        this.schedule(cx)
                    })),
            )
            .child(div().w(px(62.)).child(xfm_core::tr("序号")))
            .child(cell().child(xfm_core::tr("原文件名")))
            .child(cell().child(xfm_core::tr("新文件名")))
            .child(div().w(px(126.)).child(xfm_core::tr("状态")));
        let list = uniform_list(
            "batch-preview",
            self.visible.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|idx| {
                        let i = *this.visible.get(idx)?;
                        let path = this.paths.get(i)?;
                        let original = path.file_name()?.to_string_lossy().into_owned();
                        let row = this.plan.as_ref().and_then(|plan| plan.rows().get(i));
                        let excluded = this.selection.excluded.contains(&i);
                        let mut name: String = if excluded {
                            "-".into()
                        } else {
                            row.map(|r| r.name.clone()).unwrap_or_default()
                        };
                        let owner = cx.weak_entity();
                        let (mut color, status) = if excluded {
                            (p.muted, xfm_core::tr("已跳过"))
                        } else if let Some(r) = row {
                            if let Some(e) = &r.issue {
                                (p.error, e.as_str())
                            } else if !r.changed {
                                (p.muted, xfm_core::tr("未变化"))
                            } else if this.selection.manual.contains_key(&i) {
                                (p.accent, xfm_core::tr("手动修改"))
                            } else {
                                (p.accent, xfm_core::tr("待修改"))
                            }
                        } else {
                            (p.muted, "")
                        };
                        let node = this.tree.nodes[i];
                        let summary = this.tree.summary[i];
                        let branch = summary.end > summary.start + 1;
                        let folded =
                            branch && this.filter == Filter::All && this.tree.folded.contains(&i);
                        let mut status = status.to_owned();
                        if node.context {
                            status = xfm_core::tr("仅分组").into();
                            name.clear();
                        }
                        let ordinal = if folded && summary.total > 1 {
                            format!("{}-{}", summary.first, summary.first + summary.total - 1)
                        } else if !node.context || (folded && summary.total > 0) {
                            summary.first.to_string()
                        } else {
                            String::new()
                        };
                        if folded {
                            if let (Some((a, b)), Some(plan)) = (summary.sample, &this.plan) {
                                name = if a == b {
                                    plan.rows()[a].name.clone()
                                } else {
                                    format!("{} ... {}", plan.rows()[a].name, plan.rows()[b].name)
                                };
                            }
                            color = if summary.errors > 0 {
                                p.error
                            } else {
                                p.accent
                            };
                            status = xfm_core::i18n::render(
                                "修改 {} / 问题 {}",
                                &[summary.changed.to_string(), summary.errors.to_string()],
                            );
                        }
                        let tooltip = format!("{}\n{}\n{}", path.display(), name, status);
                        let ghost = original.clone();
                        let old = cell()
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .when(node.depth > 0, |d| {
                                d.child(div().flex_none().w(px(14. * node.depth.min(9) as f32)))
                            })
                            .when(excluded && !node.context, |d| d.text_color(p.muted))
                            .when(branch, |d| {
                                d.child(
                                    div()
                                        .id(("fold", i))
                                        .cursor_pointer()
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| this.fold(i, cx)),
                                        )
                                        .child(
                                            icon(if folded { "chevron" } else { "down" })
                                                .monochrome(true)
                                                .text_color(p.muted)
                                                .size(px(14.)),
                                        ),
                                )
                            })
                            .when(!branch && this.tree.scope != BatchScope::Selected, |d| {
                                d.child(div().w(px(14.)))
                            })
                            .child(
                                icon(if node.folder { "folder" } else { "file" })
                                    .size(px(15.))
                                    .text_color(if node.folder {
                                        gpui::rgb(0xe4a327).into()
                                    } else {
                                        p.muted
                                    }),
                            )
                            .child(div().min_w_0().truncate().child(original))
                            .when(branch, |d| {
                                d.child(
                                    div()
                                        .text_color(p.muted)
                                        .text_size(px(11.))
                                        .child(format!("{}/{}", summary.checked, summary.total)),
                                )
                            });
                        let new = cell()
                            .id(("new", i))
                            .text_color(color)
                            .child(name)
                            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                                if e.click_count() == 2 && folded {
                                    this.fold(i, cx)
                                } else if e.click_count() == 2 && !excluded {
                                    this.prompt(Edit::Name(i), w, cx)
                                }
                            }));
                        Some(
                            line()
                                .id(("batch-row", i))
                                .w_full()
                                .h(theme::MENU)
                                .px(theme::INSET)
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(move |this, e: &gpui::MouseDownEvent, w, cx| {
                                        this.list_focus.focus(w);
                                        this.picks.select(
                                            i,
                                            e.modifiers.control || e.modifiers.platform,
                                            e.modifiers.shift,
                                            &this.visible,
                                        );
                                        cx.notify();
                                    }),
                                )
                                .bg(if this.picks.rows.contains(&i) {
                                    p.selected
                                } else if idx % 2 == 0 {
                                    p.canvas
                                } else {
                                    p.alternate
                                })
                                .when(!this.picks.rows.contains(&i), |d| {
                                    d.hover(move |d| d.bg(p.hover))
                                })
                                .when(this.menu.is_none(), |d| {
                                    d.tooltip(move |w, cx| {
                                        Tooltip::new(tooltip.clone()).build(w, cx)
                                    })
                                })
                                .child(
                                    Checkbox::new(("check", i))
                                        .checked(
                                            summary.total > 0 && summary.checked == summary.total,
                                        )
                                        .disabled(summary.total == 0)
                                        .on_click(cx.listener(move |this, v: &bool, _, cx| {
                                            let ids = this.selection.order
                                                [summary.start..summary.end]
                                                .to_vec();
                                            this.set_checked(ids, *v);
                                            this.schedule(cx)
                                        })),
                                )
                                .child(
                                    div()
                                        .w(px(62.))
                                        .text_color(p.muted)
                                        .truncate()
                                        .child(ordinal),
                                )
                                .child(old)
                                .child(new)
                                .child(
                                    div()
                                        .w(px(126.))
                                        .truncate()
                                        .text_color(color)
                                        .child(status.to_owned()),
                                )
                                .on_drag(i, move |_, _, _, cx| cx.new(|_| Ghost(ghost.clone(), p)))
                                .drag_over::<usize>(move |s, _, _, _| {
                                    s.border_t_2().border_color(p.accent)
                                })
                                .on_drop(cx.listener(move |this, from: &usize, _, cx| {
                                    this.tree.arrange(&mut this.selection.order, |order| {
                                        if let (Some(a), Some(b)) = (
                                            order.iter().position(|n| n == from),
                                            order.iter().position(|n| *n == i),
                                        ) {
                                            let item = order.remove(a);
                                            order.insert(b, item);
                                        }
                                    });
                                    this.schedule(cx)
                                }))
                                .context_menu(move |menu, w, cx| {
                                    let popup = cx.entity();
                                    let _ = owner.update(cx, |this, cx| {
                                        this.menu = Some(cx.subscribe(
                                            &popup,
                                            |this, _, _: &gpui::DismissEvent, cx| {
                                                this.menu = None;
                                                cx.notify();
                                            },
                                        ));
                                        cx.notify();
                                        if !this.picks.rows.contains(&i) {
                                            this.picks.select(i, false, false, &this.visible);
                                            cx.notify();
                                        }
                                        this.list_focus.focus(w);
                                    });
                                    use ListAction::*;
                                    [Toggle, Remove, Up, Down, All, Files, Folders, Clear]
                                        .into_iter()
                                        .fold(menu, |menu, cmd| {
                                            let weak = owner.clone();
                                            menu.item(PopupMenuItem::new(cmd.label()).on_click(
                                                move |_, w, cx| {
                                                    let _ = weak.update(cx, |this, cx| {
                                                        this.action(cmd, w, cx)
                                                    });
                                                },
                                            ))
                                        })
                                }),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .flex_1()
        .min_h_0()
        .w_full();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(filters)
            .child(head)
            .child(
                div()
                    .id("batch-items")
                    .relative()
                    .track_focus(&self.list_focus)
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .flex_1()
                    .child(list)
                    .child(div().absolute().inset_0().child(
                        Scrollbar::vertical(&self.scroll).scrollbar_show(ScrollbarShow::Always),
                    )),
            )
    }
}
impl Render for Batch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(windows)]
        self.drop_ready.set(self.editable(window, cx));
        let p = Palette::new(gpui_component::Theme::global(cx).is_dark());
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.canvas)
            .text_color(p.text)
            .font_family(theme::FONT)
            .text_size(theme::BODY_TEXT);
        if self
            .owner
            .upgrade()
            .is_none_or(|owner| owner.read(cx).privacy.active())
        {
            return root
                .items_center()
                .justify_center()
                .child(xfm_core::tr("请先返回 XFM 主窗口验证密码"));
        }
        if self.running {
            let progress = self.control.progress();
            let total = progress.total_files.unwrap_or(0) / 2;
            let done = progress.processed_files;
            let text = if done < total {
                xfm_core::i18n::render(
                    "正在暂存 {done} / {total}",
                    &[format!("{}", done), format!("{}", total)],
                )
            } else {
                xfm_core::i18n::render(
                    "正在重命名 {} / {total}",
                    &[format!("{}", done - total), format!("{}", total)],
                )
            };
            return root
                .items_center()
                .justify_center()
                .gap(theme::INSET)
                .child(text)
                .child(
                    button("cancel", xfm_core::tr("取消并尝试还原"))
                        .on_click(cx.listener(|this, _, _, _| this.control.cancel())),
                );
        }
        if let Some(error) = &self.failed {
            return root
                .p(theme::SETTINGS_PADDING)
                .gap(theme::INSET)
                .child(
                    div()
                        .text_color(p.error)
                        .child(xfm_core::tr("批量重命名未完成")),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("error-detail")
                                .size_full()
                                .pr(px(12.))
                                .track_scroll(&self.error_scroll)
                                .overflow_y_scroll()
                                .child(error.clone()),
                        )
                        .child(
                            div().absolute().inset_0().child(
                                Scrollbar::vertical(&self.error_scroll)
                                    .scrollbar_show(ScrollbarShow::Always),
                            ),
                        ),
                )
                .child(
                    line()
                        .child(
                            button("copy", xfm_core::tr("复制详情")).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Some(e) = &this.failed {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            e.clone(),
                                        ))
                                    }
                                },
                            )),
                        )
                        .child(
                            button("close", xfm_core::tr("关闭"))
                                .on_click(|_, w, _| w.remove_window()),
                        ),
                );
        }
        let total = self.tree.roots.len();
        let top = line()
            .h(px(36.))
            .px(theme::INSET)
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.border)
            .child(icon("batch-rename").size(px(16.)).text_color(p.accent))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(xfm_core::i18n::render(
                        "已加入 {total} 项",
                        &[format!("{}", total)],
                    )),
            )
            .child(cell().text_color(p.muted).child(self.location.clone()));
        let mut top = top;
        use ListAction::*;
        for (id, cmd) in [
            ("add-files", Files),
            ("add-folders", Folders),
            ("remove-rows", Remove),
            ("clear-rows", Clear),
            ("move-up", Up),
            ("move-down", Down),
        ] {
            let disabled = match cmd {
                Remove | Up | Down => self.picks.rows.is_empty(),
                Clear => total == 0,
                _ => false,
            };
            top = top.child(
                button(id, cmd.label())
                    .ghost()
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, w, cx| this.action(cmd, w, cx))),
            );
        }
        let root = root.capture_key_down(cx.listener(Self::key));
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .when(!self.collapsed, |d| d.child(self.sidebar(p, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(self.editor(p, cx))
                    .child(self.range_bar(p, cx))
                    .child(self.preview(p, cx)),
            );
        let count = self.plan.as_ref().map_or(0, |p| p.count());
        let errors = self.plan.as_ref().map_or(0, |p| p.errors());
        let status = self.message.clone().unwrap_or_else(|| {
            if total == 0 {
                xfm_core::tr("添加文件或文件夹, 也可以直接拖入").into()
            } else if self.snapshot.is_none() {
                xfm_core::tr("正在读取原项目").into()
            } else if self.rule.mode == Mode::Numbered
                && !self.rule.include_parent
                && self.field(Field::Base).read(cx).value().trim().is_empty()
            {
                xfm_core::tr("输入名称, 按 Enter 执行编号").into()
            } else if self.plan.is_none() {
                xfm_core::tr("正在检查新名称").into()
            } else {
                xfm_core::i18n::render(
                    "勾选 {} | 修改 {count} | 问题 {errors}",
                    &[
                        format!("{}", self.paths.len() - self.selection.excluded.len()),
                        format!("{}", count),
                        format!("{}", errors),
                    ],
                )
            }
        });
        let status = if self.snapshot.is_some() {
            format!(
                "{} | {status}",
                xfm_core::i18n::render(
                    "共 {} 项 ({} 文件, {} 文件夹)",
                    &[
                        self.tree.eligible().to_string(),
                        self.tree.files.to_string(),
                        self.tree.folders.to_string()
                    ]
                )
            )
        } else {
            status
        };
        let footer = line()
            .h(px(50.))
            .bg(p.chrome)
            .px(theme::INSET)
            .border_t_1()
            .border_color(p.border)
            .child(
                cell()
                    .id("summary")
                    .text_color(if errors > 0 || self.message.is_some() {
                        p.error
                    } else {
                        p.muted
                    })
                    .child(status.clone())
                    .tooltip(move |w, cx| Tooltip::new(status.clone()).build(w, cx)),
            )
            .child(
                Button::new("save")
                    .min_w(px(114.))
                    .label(if self.active.is_some() {
                        xfm_core::tr("另存为预设")
                    } else {
                        xfm_core::tr("保存预设")
                    })
                    .disabled(self.rule.mode == Mode::List || self.plan.is_none())
                    .on_click(cx.listener(|this, _, w, cx| this.prompt(Edit::NewPreset, w, cx))),
            )
            .child(
                Button::new("close")
                    .label(xfm_core::tr("取消"))
                    .on_click(|_, w, _| w.remove_window()),
            )
            .child(
                Button::new("apply")
                    .label(format!("{} ({count})", xfm_core::tr("执行重命名")))
                    .primary()
                    .disabled(count == 0 || errors > 0)
                    .on_click(cx.listener(|this, _, w, cx| this.execute(w, cx))),
            );
        #[cfg(target_os = "macos")]
        let body = body.id("batch-file-drop").on_drop(cx.listener(
            |this, files: &gpui::ExternalPaths, w, cx| {
                cx.stop_propagation();
                this.append(files.paths().to_vec(), w, cx);
            },
        ));
        root.child(top)
            .child(body)
            .child(footer)
            .children(Root::render_dialog_layer(window, cx))
    }
}
