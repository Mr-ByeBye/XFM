use super::*;
mod view;
use crate::{marks::tags::marker, theme};
use gpui::{App, Div, Entity, Render, Subscription, WeakEntity, div, px};
use gpui_component::{
    Selectable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use xfm_core::{SearchCriteria as Criteria, tr};

const KINDS: [&str; 9] = [
    "", "folder", "file", "image", "document", "pdf", "audio", "video", "archive",
];
const UNITS: [&str; 4] = ["MiB", "KiB", "GiB", "B"];
const SCOPES: [Scope; 2] = [Scope::Tree, Scope::List];
fn expression(c: &Criteria) -> Result<String, &'static str> {
    let error = tr("请检查搜索条件");
    let kind = *KINDS.get(c.kind).ok_or(error)?;
    let unit = *UNITS.get(c.units).ok_or(error)?;
    if c.scope >= SCOPES.len() || c.comparison > 2 || c.any > 1 || c.period > 5 {
        return Err(error);
    }
    let mut parts = Vec::new();
    let quoted = |key: &str, v: &str| -> Result<String, &'static str> {
        if v.contains('"') || v.chars().any(char::is_control) {
            return Err(tr("条件中不能包含双引号或换行"));
        }
        Ok(format!("{key}:\"{v}\""))
    };
    if !c.name.is_empty() {
        let key = match (c.regex, c.exact) {
            (true, true) => "rxfull",
            (true, false) => "rx",
            (false, true) => "equals",
            _ => "name",
        };
        parts.push(quoted(key, &c.name)?);
    }
    if kind == "pdf" {
        parts.push("ext:pdf".into());
    } else if !kind.is_empty() {
        parts.push(format!("type:{kind}"));
    }
    if !c.extensions.is_empty() {
        let exts = c
            .extensions
            .split([',', ';', ' '])
            .map(|s| s.trim().trim_start_matches("*.").trim_start_matches('.'))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        if exts.is_empty() {
            return Err(error);
        }
        parts.push(quoted("ext", &exts.join(","))?);
    }
    if !c.content.is_empty() {
        parts.push(quoted("content", &c.content)?);
    }
    if !c.low.is_empty() || c.comparison == 2 && !c.high.is_empty() {
        let bytes = |s: &str| {
            s.parse::<f64>()
                .ok()
                .filter(|v| {
                    v.is_finite() && *v >= 0. && s.chars().all(|c| c.is_ascii_digit() || c == '.')
                })
                .ok_or(tr("请输入有效的文件大小"))
        };
        let low = bytes(&c.low)?;
        if c.comparison == 2 {
            if low > bytes(&c.high)? {
                return Err(tr("上限不能小于下限"));
            }
            parts.push(format!("size:{}{unit}..{}{unit}", c.low, c.high));
        } else {
            parts.push(format!(
                "size:{}{}{unit}",
                if c.comparison == 0 { ">" } else { "<" },
                c.low
            ));
        }
    }
    match c.period {
        0 => {}
        1 => parts.push("dm:today".into()),
        2 => parts.push(format!(
            "dm:{}",
            chrono::Local::now().date_naive().pred_opt().ok_or(error)?
        )),
        3 => parts.push("dm:7d".into()),
        4 => parts.push("dm:30d".into()),
        _ => {
            let date = |s: &str| {
                chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                    .map_err(|_| tr("日期格式为 YYYY-MM-DD"))
            };
            let from = if c.from.is_empty() {
                date("0001-01-01")?
            } else {
                date(&c.from)?
            };
            let to = if c.to.is_empty() {
                date("9999-12-31")?
            } else {
                date(&c.to)?
            };
            if from > to || c.from.is_empty() && c.to.is_empty() {
                return Err(tr("请检查日期范围"));
            }
            parts.push(format!("dm:{from}..{to}"));
        }
    }
    if c.any == 1 && !c.tags.is_empty() {
        parts.push(quoted("tag", &c.tags.join(","))?);
    } else {
        for tag in &c.tags {
            parts.push(quoted("tag", tag)?);
        }
    }
    let query = parts.join(" ");
    if query.is_empty() {
        return Err(tr("请至少填写一个搜索条件"));
    }
    if query.len() > 2048 || parts.len() > 64 {
        return Err(error);
    }
    Ok(query)
}

impl Workspace {
    pub(crate) fn search_tag(&mut self, name: &str, w: &mut Window, cx: &mut Context<Self>) {
        let criteria = Criteria {
            scope: 0,
            tags: vec![name.to_owned()],
            hidden: self.pane(self.active).tab().sort.show_hidden,
            ..Default::default()
        };
        match expression(&criteria) {
            Ok(text) => self.run_criteria(criteria, text, w, cx),
            Err(error) => self.shell_menu_feedback(error, cx),
        }
    }
    fn run_criteria(&mut self, c: Criteria, text: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        if self.pane(self.active).tab().virtual_location() {
            self.shell_menu_feedback(tr("请先进入磁盘或目录再搜索"), cx);
            return;
        }
        let scope = SCOPES[c.scope];
        let id = self.search_target();
        if id == PaneId::Results {
            self.bind_result_root();
        }
        if self.pane(id).tab().search.quick.is_some() {
            self.reset_search(id, w, cx);
        }
        let search = &mut self.panes[id.index()].tab_mut().search;
        search.completed = None;
        search.exact = false;
        search.case_sensitive = c.sensitive;
        search.query = text;
        search.scope = scope;
        search.regex = false;
        search.criteria = Some(c);
        self.panes[id.index()].sync_filter(w, cx);
        self.start_search(id, w, cx);
        cx.notify();
    }
    fn advanced_target(&self) -> SearchTarget {
        let target = self.search_target();
        let tab = self.pane(target).tab();
        let active = self.pane(self.active).tab();
        SearchTarget {
            pane: self.active,
            active: active.id,
            directory: active.path().to_owned(),
            search: target,
            tab: tab.id,
            root: tab.path().to_owned(),
        }
    }
    pub(crate) fn advanced_search(&self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_active_dialog(cx) || self.privacy.active() {
            return;
        }
        let pane = self.pane(self.search_target());
        let tab = pane.tab();
        let mut criteria = tab.search.criteria.clone().unwrap_or_else(|| Criteria {
            name: tab.search.query.clone(),
            hidden: tab.sort.show_hidden,
            exact: tab.search.exact,
            sensitive: tab.search.case_sensitive,
            regex: tab.search.regex,
            scope: SCOPES
                .iter()
                .position(|&s| s == tab.search.scope)
                .unwrap_or_default(),
            ..Default::default()
        });
        if self.desktop.quick_tools.disable_tags {
            criteria.tags.clear();
        }
        let target = self.advanced_target();
        let labels = SCOPES.map(|s| s.label(false, false));
        let owner = cx.weak_entity();
        let parent = w.window_handle();
        crate::tool_window::open(
            "advanced-search",
            "高级搜索",
            [600., 415.],
            [525., 360.],
            w,
            cx,
            move |w, cx| {
                let view = cx.new(|cx| {
                    let mut watch = Vec::new();
                    let fields = values(&criteria)
                        .into_iter()
                        .zip([
                            tr("输入部分或完整名称"),
                            tr("扩展名, 如 pdf, docx"),
                            tr("输入要查找的文本"),
                            tr("不限"),
                            tr("上限"),
                            "YYYY-MM-DD",
                            "YYYY-MM-DD",
                        ])
                        .map(|(value, hint)| {
                            let input = cx.new(|cx| {
                                InputState::new(w, cx)
                                    .default_value(value)
                                    .placeholder(hint)
                            });
                            watch.push(cx.subscribe_in(
                                &input,
                                w,
                                |this: &mut Form, _, ev: &InputEvent, w, cx| match ev {
                                    InputEvent::PressEnter { secondary: false } => {
                                        this.submit(false, w, cx)
                                    }
                                    InputEvent::Change => {
                                        this.error = None;
                                        cx.notify();
                                    }
                                    _ => {}
                                },
                            ));
                            input
                        })
                        .collect();
                    Form {
                        target,
                        parent,
                        owner,
                        fields,
                        _watch: watch,
                        c: criteria,
                        labels,
                        error: None,
                        show_saved: false,
                    }
                });
                let focus = view.read(cx).fields[0].clone();
                focus.update(cx, |s, cx| s.focus(w, cx));
                view
            },
        );
    }
}
fn values(c: &Criteria) -> [String; 7] {
    [
        c.name.clone(),
        c.extensions.clone(),
        c.content.clone(),
        c.low.clone(),
        c.high.clone(),
        c.from.clone(),
        c.to.clone(),
    ]
}
#[derive(PartialEq, Eq)]
struct SearchTarget {
    pane: PaneId,
    active: usize,
    directory: std::path::PathBuf,
    search: PaneId,
    tab: usize,
    root: std::path::PathBuf,
}
struct Form {
    target: SearchTarget,
    parent: gpui::AnyWindowHandle,
    owner: WeakEntity<Workspace>,
    fields: Vec<Entity<InputState>>,
    c: Criteria,
    labels: [&'static str; 2],
    error: Option<&'static str>,
    show_saved: bool,
    _watch: Vec<Subscription>,
}
impl Form {
    fn read(&self, cx: &App) -> Criteria {
        let field = |i: usize| self.fields[i].read(cx).value().trim().to_owned();
        Criteria {
            name: field(0),
            extensions: field(1),
            content: field(2),
            low: field(3),
            high: field(4),
            from: field(5),
            to: field(6),
            ..self.c.clone()
        }
    }
    fn load(&mut self, mut criteria: Criteria, w: &mut Window, cx: &mut Context<Self>) {
        if criteria.scope >= SCOPES.len() {
            criteria.scope = 0;
        }
        for (input, value) in self.fields.iter().zip(values(&criteria)) {
            input.update(cx, |s, cx| s.set_value(value, w, cx));
        }
        self.c = criteria;
        self.error = None;
        self.show_saved = false;
        cx.notify();
    }
    fn submit(&mut self, save: bool, w: &mut Window, cx: &mut Context<Self>) {
        let mut criteria = self.read(cx);
        if self
            .owner
            .upgrade()
            .is_some_and(|o| o.read(cx).desktop.quick_tools.disable_tags)
        {
            criteria.tags.clear();
        }
        let query = match expression(&criteria) {
            Ok(s) => s,
            Err(err) => {
                self.error = Some(err);
                cx.notify();
                return;
            }
        };
        if save {
            let _ = self.parent.update(cx, |_, w, cx| {
                let _ = self.owner.update(cx, |main, cx| {
                    let saved = &mut main.desktop.quick_tools.searches;
                    saved.retain(|(_, c)| c != &criteria);
                    saved.insert(0, (query, criteria));
                    main.remember(w);
                    cx.notify();
                });
            });
            self.show_saved = true;
            cx.notify();
        } else {
            let Some(owner) = self.owner.upgrade() else {
                return;
            };
            let main = owner.read(cx);
            if self.target != main.advanced_target()
                || main.pane(main.active).tab().navigation.pending().is_some()
            {
                self.error = Some(tr("搜索位置已改变, 请返回原目录或重新打开高级搜索"));
                cx.notify();
                return;
            }
            let _ = self.parent.update(cx, |_, parent, cx| {
                if parent.has_active_dialog(cx) {
                    return;
                }
                let _ = self.owner.update(cx, |main, cx| {
                    if !main.privacy.active() {
                        w.remove_window();
                        parent.activate_window();
                        main.run_criteria(criteria, query, parent, cx);
                    }
                });
            });
        }
    }
    fn menu(
        &self,
        id: &'static str,
        labels: Vec<&'static str>,
        field: fn(&mut Criteria) -> &mut usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let current = *field(&mut self.c.clone());
        let weak = cx.weak_entity();
        Button::new(id)
            .small()
            .label(labels.get(current).copied().unwrap_or("-"))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopLeft, move |menu, _, _| {
                labels.iter().enumerate().fold(menu, |m, (i, &label)| {
                    let weak = weak.clone();
                    m.item(PopupMenuItem::new(label).checked(i == current).on_click(
                        move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                *field(&mut this.c) = i;
                                this.error = None;
                                cx.notify();
                            });
                        },
                    ))
                })
            })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combined_conditions_and_invalid_ranges() {
        let mut c = Criteria {
            name: "file name".into(),
            extensions: "*.jpg, .png".into(),
            low: "0.5".into(),
            high: "12".into(),
            comparison: 2,
            tags: vec!["todo".into(), "my tag".into()],
            ..Default::default()
        };
        assert_eq!(
            expression(&c).unwrap(),
            "name:\"file name\" ext:\"jpg,png\" size:0.5MiB..12MiB tag:\"todo\" tag:\"my tag\""
        );
        c.any = 1;
        c.regex = true;
        assert!(expression(&c).unwrap().ends_with("tag:\"todo,my tag\""));
        c.high = "0".into();
        assert!(expression(&c).is_err());
        c.high = "20".into();
        c.scope = 2;
        c.content = "abc".into();
        assert!(expression(&c).is_err());
    }
}
