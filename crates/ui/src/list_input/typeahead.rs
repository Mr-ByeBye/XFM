//! 列表内按名称定位, 只访问当前视图的行, 不启动搜索或读取磁盘
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use gpui::{Context, KeyDownEvent, Keystroke, ScrollStrategy, Window};
use gpui_component::WindowExt;
use xfm_core::SelectionMode;

use crate::{tab::DirectoryTab, window::Workspace};

pub(crate) struct NamePrefix {
    text: String,
    last: Instant,
    tab: usize,
    snapshot: Weak<()>,
    row: usize,
}

fn typed_character(key: &Keystroke) -> Option<char> {
    let m = key.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    // 采用当前键盘布局生成的字符, 不把快捷键,空格预览或组合输入当作文件名
    let [byte] = key.key_char.as_deref()?.as_bytes() else {
        return None;
    };
    byte.is_ascii_graphic()
        .then(|| char::from(byte.to_ascii_lowercase()))
}

fn select_prefix(
    tab: &mut DirectoryTab,
    pending: &mut Option<NamePrefix>,
    ch: char,
    now: Instant,
) -> bool {
    let Some(list) = &tab.listing else {
        return false;
    };
    if tab.preview.is_some() || tab.navigation.pending().is_some() || list.order.is_empty() {
        return false;
    }
    let current = tab.selection.cursor().and_then(|path| list.row_for(path));
    // 新标签可能共享原目录快照, 刷新后的同一行也可能已经换了文件
    let previous = pending.take().filter(|p| {
        p.tab == tab.id
            && p.snapshot.ptr_eq(&Arc::downgrade(&list.snapshot))
            && Some(p.row) == current
            && tab.selection.len() == 1
            && now.duration_since(p.last) < Duration::from_secs(1)
    });
    let mut text = previous.map_or_else(String::new, |p| p.text);
    // 重复首字母只移动光标, 不把 "E E d" 累积成 "eed"
    let cycle = text.as_bytes() == [ch as u8];
    let start = if text.is_empty() || cycle {
        current.map_or(0, |row| row + 1)
    } else {
        current.unwrap_or(0)
    };
    if !cycle {
        text.push(ch);
    }
    let Some(row) = (start..list.order.len()).chain(0..start).find(|&row| {
        let name = &list.by_index(list.order[row]).name;
        name.as_encoded_bytes()
            .get(..text.len())
            .is_some_and(|bytes| bytes.eq_ignore_ascii_case(text.as_bytes()))
    }) else {
        return false;
    };
    *pending = Some(NamePrefix {
        text,
        last: now,
        tab: tab.id,
        snapshot: Arc::downgrade(&list.snapshot),
        row,
    });
    tab.selection
        .select(list.paths(), row, SelectionMode::Replace);
    tab.scroll
        .scroll_to_item(tab.line_for(row), ScrollStrategy::Center);
    true
}

impl Workspace {
    pub(crate) fn type_to_select(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ch) = typed_character(&event.keystroke) else {
            return;
        };
        let id = self.file_target();
        let pane = self.pane(id);
        if !pane.list_focus.is_focused(window)
            || self.operations.inline_rename(id, pane.tab().id).is_some()
            || self.file_drag.is_some()
            || self.tab_drag.is_some()
            || self.marquee.is_some()
            || window.has_active_dialog(cx)
        {
            return;
        }
        if select_prefix(
            self.panes[id.index()].tab_mut(),
            &mut self.name_prefix,
            ch,
            Instant::now(),
        ) {
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::Listing;
    use std::path::Path;
    use xfm_core::{Directory, Entry, Kind};

    fn sample() -> DirectoryTab {
        let mut tab = DirectoryTab::new(0, "sample".into());
        let entries = ["A", "D", "E", "Echo", "editor", "E项目", "9.txt"].map(|name| Entry {
            name: name.into(),
            path: name.into(),
            extension: None,
            kind: if name.ends_with(".txt") {
                Kind::File
            } else {
                Kind::Directory
            },
            hidden: false,
            symlink: false,
            size: None,
            modified: None,
            details: Default::default(),
        });
        tab.listing = Some(Listing::new(
            Directory {
                entries: entries.into(),
                skipped: 0,
            },
            tab.sort,
        ));
        tab
    }

    #[test]
    fn typing_cycles_in_display_order_then_extends_the_last_letter() {
        let mut tab = sample();
        // 行顺序与底层目录不同, 部分条目已被筛选掉
        tab.listing.as_mut().unwrap().order = Arc::from([0, 5, 4, 2, 6]);
        let mut prefix = None;
        let now = Instant::now();
        for (ch, name) in [
            ('e', "E项目"),
            ('e', "editor"),
            ('e', "E"),
            ('e', "E项目"),
            ('d', "editor"),
        ] {
            assert!(select_prefix(&mut tab, &mut prefix, ch, now));
            assert_eq!(tab.selection.single_path(), Some(Path::new(name)));
        }
        assert!(!select_prefix(&mut tab, &mut prefix, 'x', now));
        assert_eq!(tab.selection.single_path(), Some(Path::new("editor")));
        assert!(select_prefix(&mut tab, &mut prefix, '9', now));
        assert_eq!(tab.selection.single_path(), Some(Path::new("9.txt")));
        assert!(!tab.search.active());
    }

    #[test]
    fn pause_or_new_tab_or_replaced_listing_starts_a_new_prefix() {
        for change in 0..3 {
            let mut tab = sample();
            let mut prefix = None;
            let mut now = Instant::now();
            assert!(select_prefix(&mut tab, &mut prefix, 'e', now));
            assert_eq!(tab.selection.single_path(), Some(Path::new("E")));
            match change {
                0 => now += Duration::from_secs(1),
                1 => tab.id += 1,
                _ => tab.listing = sample().listing,
            }
            assert!(select_prefix(&mut tab, &mut prefix, 'd', now));
            assert_eq!(tab.selection.single_path(), Some(Path::new("D")));
            tab.preview = sample().listing.map(Into::into);
            assert!(!select_prefix(&mut tab, &mut prefix, 'a', now));
            assert_eq!(tab.selection.single_path(), Some(Path::new("D")));
        }
    }

    #[test]
    fn only_plain_printable_keys_are_used_for_names() {
        let mut key = Keystroke::parse("shift-e").unwrap();
        key.key_char = Some("E".into());
        assert_eq!(typed_character(&key), Some('e'));
        for chord in ["ctrl-e", "alt-e", "cmd-e", "fn-e"] {
            let mut key = Keystroke::parse(chord).unwrap();
            key.key_char = Some("e".into());
            assert_eq!(typed_character(&key), None);
        }
        for text in [" ", "\r", "ed", ""] {
            key.key_char = Some(text.into());
            assert_eq!(typed_character(&key), None);
        }
        assert_eq!(typed_character(&Keystroke::parse("f2").unwrap()), None);
    }
}
