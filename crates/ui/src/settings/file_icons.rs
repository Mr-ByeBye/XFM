use super::*;
use gpui_component::input::{Input, InputEvent};
use xfm_core::NativeIconExtensions;

pub(super) struct Editor {
    input: Entity<InputState>,
    invalid: bool,
    _subscription: Subscription,
}

impl Editor {
    pub(super) fn new(
        value: String,
        recent: bool,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(value)
                .placeholder(if recent { "exe, lnk, tmp" } else { "" })
                .validate(|text, _| text.len() <= 8192)
        });
        let subscription =
            cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                if matches!(event, InputEvent::Focus) {
                    return;
                }
                let text = input.read(cx).value();
                let parsed = NativeIconExtensions::parse(&text);
                let editor = if recent {
                    &mut this.recent_exclusions
                } else {
                    &mut this.file_icons
                };
                if parsed.is_none() != editor.invalid {
                    editor.invalid = parsed.is_none();
                    cx.notify();
                }
                let Some(value) = parsed else { return };
                // 输入中不改写文本和光标,回车或离开输入框时再显示规范格式.
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    let normalized = value.text();
                    if text.as_ref() != normalized {
                        input.update(cx, |field, cx| field.set_value(normalized, window, cx));
                    }
                }
                if let Some(owner) = this.owner.upgrade() {
                    if recent {
                        if owner.read(cx).desktop.dashboard.exclusions.as_ref() != Some(&value) {
                            this.apply(Change::RecentExclusions(value), window, cx)
                        }
                    } else if owner.read(cx).desktop.view.native_icon_extensions != value {
                        this.apply(Change::NativeIconExtensions(value), window, cx)
                    }
                }
            });
        Self {
            input,
            invalid: false,
            _subscription: subscription,
        }
    }

    pub(super) fn clear(&self, w: &mut Window, cx: &mut Context<Settings>) {
        self.input.update(cx, |i, cx| i.set_value("", w, cx));
    }
    pub(super) fn exclusions_row(&self, p: Palette) -> Div {
        setting_row(
            xfm_core::tr("后缀排除模式"),
            xfm_core::tr(if self.invalid {
                "请输入有效的扩展名, 最多 64 个"
            } else {
                "用半角逗号或分号分隔, 例如 exe, lnk, tmp"
            }),
            p,
            Input::new(&self.input).small().w(px(220.)),
        )
    }
    pub(super) fn restore(&self, window: &mut Window, cx: &mut Context<Settings>) {
        self.input.update(cx, |field, cx| {
            field.set_value(NativeIconExtensions::default().text(), window, cx);
        });
    }

    pub(super) fn row(&self, p: Palette) -> Div {
        let hint = if self.invalid {
            xfm_core::tr("请输入有效的扩展名, 最多 64 个")
        } else {
            xfm_core::tr("多个扩展名用逗号分隔, 留空可取消例外")
        };
        setting_row(
            xfm_core::tr("使用系统图标的扩展名"),
            hint,
            p,
            Input::new(&self.input).small().w(px(208.)),
        )
    }
}
