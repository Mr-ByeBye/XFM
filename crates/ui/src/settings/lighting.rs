use super::*;
mod zone;
use crate::window::daylight::{Daylight, daylight};
use gpui_component::{
    input::{Input, InputEvent},
    slider::{Slider, SliderEvent, SliderState, SliderValue},
};
use xfm_core::{PaneGlow, PaneHighlight, ThemeCycle, ThemeSchedule, tr};

pub(super) struct Editor {
    selection: std::cell::Cell<Option<i16>>,
    popup: Option<zone::Popup>,
    levels: [Entity<SliderState>; 2],
    fields: [Entity<InputState>; 5],
    _levels: [Subscription; 2],
    _fields: [Subscription; 5],
}

fn time(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

fn offset_text(minutes: i16) -> String {
    let n = minutes.unsigned_abs();
    format!(
        "{}{:02}:{:02}",
        if minutes < 0 { "-" } else { "+" },
        n / 60,
        n % 60
    )
}

fn parse_offset(text: &str) -> Option<Option<i16>> {
    let text = text.trim();
    if text.is_empty() {
        return Some(None);
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let mut value = if let Some((h, fraction)) = unsigned.split_once('.') {
        if h.len() > 2 || !h.bytes().all(|v| v.is_ascii_digit()) {
            return None;
        }
        let minutes = match fraction {
            "0" | "00" => 0,
            "25" => 15,
            "5" | "50" => 30,
            "75" => 45,
            _ => return None,
        };
        h.parse::<i16>().ok()? * 60 + minutes
    } else if unsigned.contains(':') {
        backup::parse_time(unsigned, true)? as i16
    } else if unsigned.len() <= 2 && unsigned.bytes().all(|c| c.is_ascii_digit()) {
        unsigned.parse::<i16>().ok()? * 60
    } else {
        return None;
    };
    if text.starts_with('-') {
        value = -value;
    }
    (-720..=840).contains(&value).then_some(Some(value))
}

fn values(plan: ThemeSchedule) -> [String; 5] {
    let [lat, lon] = plan
        .location
        .map(|v| v.map(|n| format!("{:.1}", f32::from(n) / 10.)))
        .unwrap_or_default();
    [time(plan.light), time(plan.dark), lat, lon, String::new()]
}

fn coordinate(text: &str, limit: f64) -> Option<i16> {
    let value = text.trim().parse::<f64>().ok()?;
    (value.abs() <= limit).then(|| (value * 10.).round() as i16)
}

impl Editor {
    pub(super) fn new(
        glow: PaneGlow,
        plan: ThemeSchedule,
        w: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Self {
        let levels = [glow.light, glow.dark].map(|level| {
            cx.new(|_| {
                SliderState::new()
                    .min(0.)
                    .max(100.)
                    .step(1.)
                    .default_value(f32::from(level.min(100)))
            })
        });
        let changes = std::array::from_fn(|i| {
            cx.subscribe_in(&levels[i], w, move |this, _, event, _, cx| {
                if let SliderEvent::Change(SliderValue::Single(value)) = event {
                    let owner = this.owner.clone();
                    // 拖动只更新对应的亮度和预览, 避免重新加载整页设置
                    let _ = this.owner_window.update(cx, |_, main, cx| {
                        let _ = owner.update(cx, |ws, cx| {
                            let glow = &mut ws.desktop.view.pane_glow;
                            let level = if i == 0 {
                                &mut glow.light
                            } else {
                                &mut glow.dark
                            };
                            if *level != *value as u8 {
                                *level = *value as u8;
                                ws.remember(main);
                                cx.notify();
                            }
                        });
                    });
                }
            })
        });
        let mut inputs = values(plan);
        let fields = std::array::from_fn(|i| {
            let value = std::mem::take(&mut inputs[i]);
            cx.new(|cx| {
                InputState::new(w, cx)
                    .default_value(value)
                    .placeholder(if i == 4 { "UTC" } else { "" })
            })
        });
        let edits = std::array::from_fn(|i| {
            let field = &fields[i];
            cx.subscribe_in(field, w, move |this, _, event, w, cx| match event {
                _ if i == 4 => this.zone_event(event, w, cx),
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.save_schedule(w, cx),
                _ => {}
            })
        });
        Self {
            selection: std::cell::Cell::new(plan.utc_minutes),
            popup: None,
            levels,
            fields,
            _levels: changes,
            _fields: edits,
        }
    }

    pub(super) fn restore(&self, w: &mut Window, cx: &mut Context<Settings>) {
        let glow = PaneGlow::default();
        for (slider, value) in self.levels.iter().zip([glow.light, glow.dark]) {
            slider.update(cx, |s, cx| s.set_value(f32::from(value), w, cx));
        }
        self.reset_fields(ThemeSchedule::default(), w, cx);
    }

    fn reset_fields(&self, plan: ThemeSchedule, w: &mut Window, cx: &mut Context<Settings>) {
        self.selection.set(plan.utc_minutes);
        for (field, text) in self.fields.iter().zip(values(plan)) {
            field.update(cx, |s, cx| s.set_value(text, w, cx));
        }
    }

    fn draft(&self, mut plan: ThemeSchedule, cx: &Context<Settings>) -> Option<ThemeSchedule> {
        let value = |i: usize| self.fields[i].read(cx).value();
        plan.utc_minutes = self.selection.get();
        match plan.mode {
            ThemeCycle::Clock => {
                plan.light = backup::parse_time(&value(0), true)?;
                plan.dark = backup::parse_time(&value(1), true)?;
                if plan.light == plan.dark {
                    return None;
                }
            }
            ThemeCycle::Solar => {
                let (lat, lon) = (value(2), value(3));
                plan.location = if lat.trim().is_empty() && lon.trim().is_empty() {
                    None
                } else {
                    Some([coordinate(&lat, 90.)?, coordinate(&lon, 180.)?])
                };
            }
            ThemeCycle::Manual => return None,
        }
        Some(plan)
    }
}

impl Settings {
    fn save_schedule(&self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let plan = owner.read(cx).desktop.view.theme_schedule;
        if let Some(updated) = self.lighting.draft(plan, cx) {
            self.lighting.reset_fields(updated, w, cx);
            if updated != plan {
                self.apply(Change::ThemeSchedule(updated), w, cx);
            }
        }
    }

    pub(super) fn lighting_rows(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let plan = main.desktop.view.theme_schedule;
        let glow = main.desktop.view.pane_glow;
        let appearances = [Appearance::System, Appearance::Light, Appearance::Dark];
        let selected = match plan.mode {
            ThemeCycle::Manual => appearances.iter().position(|item| *item == main.appearance),
            ThemeCycle::Clock => Some(3),
            ThemeCycle::Solar => Some(4),
        };
        let radios = RadioGroup::horizontal("window-appearance")
            .children(
                appearances
                    .map(|a| a.label())
                    .into_iter()
                    .chain([tr("定时"), tr("日出日落")])
                    .map(|name| Radio::new(name).small().label(name)),
            )
            .selected_index(selected)
            .on_click(cx.listener(move |this, index, w, cx| {
                if Some(*index) == selected {
                    return;
                }
                this.lighting.reset_fields(plan, w, cx);
                if let Some(&value) = appearances.get(*index) {
                    this.apply(Change::Appearance(value), w, cx);
                } else {
                    let mode = if *index == 3 {
                        ThemeCycle::Clock
                    } else {
                        ThemeCycle::Solar
                    };
                    this.apply(Change::ThemeSchedule(ThemeSchedule { mode, ..plan }), w, cx);
                }
            }));
        div()
            .child(setting_row_content(
                tr("窗口外观"),
                tr("应用于 XFM 的所有窗口"),
                p,
                div().flex_none().max_w_full().min_w_0().child(radios),
            ))
            .when(plan.mode != ThemeCycle::Manual, |rows| {
                rows.child(divider(p)).child(self.schedule_row(plan, p, cx))
            })
            .child(divider(p))
            .child(setting_row(
                tr("活动分栏高亮"),
                tr("在左右或上下双栏中标出当前分栏"),
                p,
                Switch::new("pane-glow")
                    .small()
                    .checked(glow.enabled)
                    .on_click(cx.listener(|this, checked, w, cx| {
                        this.apply(Change::PaneGlow(*checked), w, cx)
                    })),
            ))
            .when(glow.enabled, |rows| {
                let styles = [PaneHighlight::United, PaneHighlight::Glow];
                let options = RadioGroup::horizontal("pane-highlight-style")
                    .children(
                        [tr("连体标签"), tr("边框发光")]
                            .map(|name| Radio::new(name).small().label(name)),
                    )
                    .selected_index(styles.iter().position(|s| *s == glow.style))
                    .on_click(cx.listener(move |this, index, w, cx| {
                        if let Some(&style) = styles.get(*index)
                            && style != glow.style
                        {
                            this.apply(Change::PaneHighlight(style), w, cx);
                        }
                    }));
                rows.child(divider(p)).child(setting_row_content(
                    tr("高亮方式"),
                    "",
                    p,
                    div().flex_none().max_w_full().min_w_0().child(options),
                ))
            })
            .when(glow.enabled && glow.style == PaneHighlight::Glow, |rows| {
                let sliders = div()
                    .flex_none()
                    .max_w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(16.))
                    .children(
                        [tr("浅色"), tr("深色")]
                            .into_iter()
                            .zip(&self.lighting.levels)
                            .map(|(name, state)| {
                                let level = state.read(cx).value().start() as u8;
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(name)
                                    .child(
                                        div()
                                            .w(px(116.))
                                            .child(Slider::new(state).horizontal().bg(p.accent)),
                                    )
                                    .child(
                                        div()
                                            .w(px(38.))
                                            .text_right()
                                            .font(theme::numeric_font())
                                            .child(format!("{level}%")),
                                    )
                            }),
                    );
                rows.child(divider(p))
                    .child(setting_row_content(tr("发光亮度"), "", p, sliders))
            })
    }

    fn schedule_row(&self, plan: ThemeSchedule, p: Palette, cx: &Context<Self>) -> Div {
        let draft = self.lighting.draft(plan, cx);
        let solar = plan.mode == ThemeCycle::Solar;
        let (label, hint, fields) = if solar {
            let hint = if draft.is_none() {
                tr("纬度范围 -90 到 90, 经度范围 -180 到 180").to_owned()
            } else if draft != Some(plan) {
                tr("保留 1 位小数").to_owned()
            } else {
                match daylight(plan, &chrono::Local::now()) {
                    Some(Daylight::Hours(start, end)) => format!(
                        "{} {} / {} {}",
                        tr("日出"),
                        time(start),
                        tr("日落"),
                        time(end)
                    ),
                    Some(Daylight::PolarDay) => tr("今天为极昼, 全天浅色").to_owned(),
                    Some(Daylight::PolarNight) => tr("今天为极夜, 全天深色").to_owned(),
                    None => tr("保留 1 位小数").to_owned(),
                }
            };
            (tr("日出日落"), hint, [(2, tr("纬度")), (3, tr("经度"))])
        } else {
            let hint = if draft.is_some() {
                ""
            } else {
                tr("请输入两个不同的时间, 格式为 HH:MM")
            };
            (
                tr("开始时间"),
                hint.to_owned(),
                [(0, tr("浅色")), (1, tr("深色"))],
            )
        };
        let zone = self.zone_picker(p, cx);
        let controls = div()
            .flex_none()
            .max_w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(5.))
            .children(fields.map(|(i, name)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(name)
                    .child(Input::new(&self.lighting.fields[i]).small().w(px(64.)))
            }))
            .child(zone)
            .child(
                Button::new("apply-schedule")
                    .small()
                    .label(tr("应用"))
                    .disabled(draft.is_none_or(|value| value == plan))
                    .on_click(cx.listener(|this, _, w, cx| this.save_schedule(w, cx))),
            );
        setting_row_content(label, hint, p, controls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offset_input() {
        for v in [-720, -210, 0, 345, 480, 840] {
            assert_eq!(parse_offset(&offset_text(v)), Some(Some(v)));
        }
        assert_eq!(parse_offset(""), Some(None));
        for bad in ["14:01", "-12:01", "-1:60", "abc", "++1"] {
            assert_eq!(parse_offset(bad), None);
        }
    }
    #[test]
    fn approximate_coordinates_are_bounded() {
        assert_eq!(coordinate(" 30.72 ", 90.), Some(307));
        assert_eq!(coordinate("-179.95", 180.), Some(-1800));
        for bad in ["NaN", "inf", "-90.1", "91", ""] {
            assert_eq!(coordinate(bad, 90.), None);
        }
    }
}
