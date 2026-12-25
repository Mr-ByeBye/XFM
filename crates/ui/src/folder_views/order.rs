use super::*;
use crate::tab::Listing;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use xfm_core::FolderOptions;

pub(crate) fn detected_view(path: &Path, n: usize) -> DirectoryView {
    let mut r = FolderRule {
        view: DirectoryView {
            path: path.into(),
            mode: 0,
            icon_size: 0,
            photo_group: 0,
            key: Name,
            descending: false,
            extra: Default::default(),
            columns: vec![],
        },
        options: Default::default(),
        scope: ViewScope::Here,
        label: String::new(),
    };
    preset(&mut r, n, true);
    r.view
}
impl Listing {
    pub(crate) fn folder_order(
        mut self,
        opts: Option<&FolderOptions>,
        previous: Option<&Listing>,
    ) -> Self {
        if self.branches.is_some() {
            return self;
        }
        let entries = &self.directory.entries;
        let extra = self.sort.extra;
        let prev =
            previous.filter(|p| extra.append_new && p.sort == self.sort && p.branches.is_none());
        let manual = opts.filter(|o| extra.manual && !o.manual.is_empty());
        if manual.is_none() && prev.is_none() && opts.is_none_or(|o| !o.has_filters()) {
            return self;
        }
        // 外部导入的失效表达式不应让整个目录消失
        let filter = opts
            .filter(|o| o.has_filters())
            .and_then(|o| o.compile_filters().ok());
        let mut order = self
            .normal_order
            .iter()
            .copied()
            .filter(|&i| filter.as_ref().is_none_or(|o| o.accepts(&entries[i])))
            .collect::<Vec<_>>();
        if let Some(opts) = manual {
            let pos: HashMap<_, _> = opts
                .manual
                .iter()
                .enumerate()
                .map(|(i, s)| (s.as_str(), i))
                .collect();
            order.sort_by_key(|&i| {
                entries[i]
                    .name
                    .to_str()
                    .and_then(|s| pos.get(s))
                    .copied()
                    .unwrap_or(usize::MAX)
            });
        } else if let Some(old) = prev {
            let pos: HashMap<_, _> = old.paths().enumerate().map(|(i, p)| (p, i)).collect();
            order.sort_by_key(|&i| {
                pos.get(entries[i].path.as_path())
                    .copied()
                    .unwrap_or(usize::MAX)
            });
        }
        if extra.group.is_some() {
            order.sort_by_cached_key(|&i| extra.group_rank(&entries[i]))
        }
        self.normal_order = order.into();
        self.order = self.normal_order.clone();
        self
    }
}
impl Workspace {
    pub(crate) fn manual_reorder(
        &mut self,
        id: PaneId,
        cursor: gpui::Point<gpui::Pixels>,
        paths: &[PathBuf],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let tab = self.pane(id).tab();
        if !tab.sort.extra.manual || id == PaneId::Results {
            return false;
        }
        let Some(bounds) = self.list_bounds[id.index()]
            .get()
            .filter(|b| b.contains(&cursor))
        else {
            return false;
        };
        if !self.folder_eligible(id) || tab.tree_active() || tab.columns_active() {
            return true;
        }
        let Some(list) = tab.visible() else {
            return true;
        };
        let scroll = tab.scroll.0.borrow().base_handle.clone();
        let row = tab.hit_index(
            cursor.x - bounds.left(),
            cursor.y - bounds.top() - scroll.offset().y,
        );
        let paths: std::collections::HashSet<_> = paths.iter().map(|p| p.as_path()).collect();
        if list
            .entry(row)
            .is_some_and(|e| paths.contains(e.path.as_path()))
        {
            return true;
        }
        let mut names = vec![];
        let mut moved = vec![];
        let mut at = 0;
        for (i, p) in list.paths().enumerate() {
            let Some(s) = p.file_name().and_then(|s| s.to_str()) else {
                return true;
            };
            if paths.contains(p) {
                moved.push(s.to_owned())
            } else {
                names.push(s.to_owned());
                if i < row {
                    at += 1
                }
            }
        }
        if moved.len() != paths.len() {
            return true;
        }
        names.splice(at..at, moved);
        let mut rule = self.capture_folder(id);
        rule.options.manual = names;
        self.install_folder(id, rule, w, cx);
        true
    }
}

#[test]
fn rules_preserve_source_rows_and_append_new_entries() {
    use xfm_core::{Directory, Entry, Sort};
    let build = |names: &[&str], sort| {
        Listing::new(
            Directory {
                entries: names
                    .iter()
                    .map(|s| Entry {
                        path: PathBuf::from(s),
                        name: (*s).into(),
                        extension: None,
                        kind: xfm_core::Kind::File,
                        details: Default::default(),
                        symlink: false,
                        hidden: false,
                        size: None,
                        modified: None,
                    })
                    .collect(),
                skipped: 0,
            },
            sort,
        )
    };
    let options = FolderOptions {
        manual: vec!["b".into(), "a".into()],
        exclude: "x".into(),
        ..Default::default()
    };
    let mut sort = Sort::default();
    sort.extra.manual = true;
    let list = build(&["a", "b", "c", "x"], sort).folder_order(Some(&options), None);
    assert_eq!(&*list.order, &[1, 0, 2]);
    assert_eq!(list.directory.entries.len(), 4);
    sort.extra.manual = false;
    sort.extra.append_new = true;
    let prior = build(&["c", "b"], sort);
    let next = build(&["c", "a", "b"], sort).folder_order(None, Some(&prior));
    assert_eq!(&*next.order, &[2, 0, 1]);
}
#[test]
fn old_general_preset_inherits_tags_once_and_keeps_user_rules() {
    let mut old = FolderRule {
        scope: ViewScope::Here,
        label: tr("常规").into(),
        options: FolderOptions {
            tag_column: Some(false),
            ..Default::default()
        },
        view: detected_view(&std::env::temp_dir(), 0),
    };
    let mut prefs = xfm_core::FolderViews {
        tag_column_migrated: false,
        ..Default::default()
    };
    prefs.rules.push(old.clone());
    old.view.columns.pop();
    prefs.rules.push(old.clone());
    old.options.tag_column = Some(true);
    prefs.rules.push(old);
    upgrade_preset_tags(&mut prefs);
    assert_eq!(prefs.rules[0].options.tag_column, None);
    assert_eq!(prefs.rules[1].options.tag_column, Some(false));
    assert_eq!(prefs.rules[2].options.tag_column, Some(true));
    prefs.rules[0].options.tag_column = Some(false);
    upgrade_preset_tags(&mut prefs);
    assert_eq!(prefs.rules[0].options.tag_column, Some(false));
}

#[test]
fn preset_columns_have_sources_on_this_platform() {
    for &(label, keys) in PRESETS {
        assert!(
            keys.iter().all(|k| column_groups()
                .iter()
                .any(|g| column_choices(g, "", true).any(|choice| choice == *k))),
            "{label}"
        );
    }
    assert!(!portable_column(Signer) && !portable_column(Rating));
    assert!(portable_column(Title) && portable_column(Dimensions));
}

#[test]
fn presets_separate_columns_from_full_view() {
    let path = std::env::temp_dir();
    for i in 0..PRESETS.len() {
        let mut r = FolderRule {
            scope: ViewScope::Here,
            options: FolderOptions {
                include: "*.txt".to_owned(),
                ..Default::default()
            },
            label: String::new(),
            view: detected_view(&path, 1),
        };
        preset(&mut r, i, false);
        assert_eq!(r.view.key, Modified);
        assert_eq!(r.options.tag_column, None);
        assert_eq!(r.options.include, "*.txt");
        assert_eq!(r.view.columns.first().unwrap().key, Name);
        preset(&mut r, i, true);
        assert!(r.options.include.is_empty());
        assert_eq!(r.view, detected_view(&path, i));
        assert_eq!(r.options.tag_column, None);
    }
}
