use super::{key, layout};
use std::collections::HashSet;
use xfm_core::tr;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) enum Scope {
    #[default]
    All,
    Current,
    File,
    Folder,
    Blank,
    Drive,
}
impl Scope {
    #[cfg(target_os = "macos")]
    pub(super) const VALUES: [Self; 5] = [
        Self::All,
        Self::Current,
        Self::File,
        Self::Folder,
        Self::Blank,
    ];
    #[cfg(windows)]
    pub(super) const VALUES: [Self; 6] = [
        Self::All,
        Self::Current,
        Self::File,
        Self::Folder,
        Self::Blank,
        Self::Drive,
    ];
    pub(super) fn label(self) -> &'static str {
        tr(match self {
            Self::All => "全部",
            Self::Current => "当前选区",
            Self::File => "文件",
            Self::Folder => "文件夹",
            Self::Blank => "空白处",
            Self::Drive => "磁盘",
        })
    }
    fn allows(self, id: &str, multi: bool) -> bool {
        if matches!(id, "more" | "win:inline") {
            return cfg!(windows);
        }
        if self == Self::All || id == "|" {
            return true;
        }
        if self == Self::Drive {
            return matches!(id, "open" | "tab" | "other" | "native" | "analyze-space");
        }
        let blank = self == Self::Blank;
        match id {
            #[cfg(target_os = "macos")]
            "mac-open-with" => !multi && self == Self::File,
            #[cfg(target_os = "macos")]
            "mac-hidden" | "mac-scroll" | "mac-sidebar" => blank,
            #[cfg(target_os = "macos")]
            "mac-finder" | "paste" | "refresh" | "properties" => true,
            #[cfg(target_os = "macos")]
            "other" | "tab" => !multi && (blank || self == Self::Folder),
            "open" | "rename" | "favorite" => !multi && (!blank || id == "favorite"),
            #[cfg(windows)]
            "other" | "tab" => !multi && self == Self::Folder,
            "sort" | "view" | "folder" | "create" => blank,
            #[cfg(windows)]
            "refresh" => blank,
            #[cfg(windows)]
            "paste" => blank || (!multi && self == Self::Folder),
            "analyze-space" => blank || (!multi && self == Self::Folder),
            "file-checksum" => self == Self::File,
            "path" | "native" => true,
            "terminal" => !multi,
            _ => !blank,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Origin {
    #[default]
    All,
    #[cfg(windows)]
    Program(&'static str),
    #[cfg(windows)]
    Windows,
    #[cfg(target_os = "macos")]
    Mac,
    #[cfg(target_os = "macos")]
    OpenWith,
    Xfm,
}

impl Origin {
    #[cfg(windows)]
    fn provider(label: &str) -> Option<&'static str> {
        // 文件名模板不包含程序身份, 不根据后缀或当前安装的程序推测来源
        if xfm_platform::archive_template(label).is_some() {
            return None;
        }
        xfm_platform::PinnedHandler::for_label(label).and_then(layout::source_id)
    }

    #[cfg(windows)]
    fn for_id(id: &str) -> Self {
        if let Some(label) = layout::extension_name(id) {
            Self::provider(label).map_or(Self::Windows, Self::Program)
        } else if let Some(source) = layout::source_handler(id).and_then(layout::source_id) {
            Self::Program(source)
        } else if matches!(id, "more" | "win:inline" | "native") {
            Self::Windows
        } else {
            Self::Xfm
        }
    }

    #[cfg(target_os = "macos")]
    fn for_id(id: &str) -> Self {
        if layout::extension_name(id).is_some() {
            Self::OpenWith
        } else if layout::glyph(id) == "menu-mac" {
            Self::Mac
        } else {
            Self::Xfm
        }
    }

    pub fn title(self) -> String {
        match self {
            Self::All => tr("全部").into(),
            Self::Xfm => "XFM".into(),
            #[cfg(windows)]
            Self::Windows => "Windows".into(),
            #[cfg(windows)]
            Self::Program(id) => layout::title(id),
            #[cfg(target_os = "macos")]
            Self::Mac => "macOS".into(),
            #[cfg(target_os = "macos")]
            Self::OpenWith => tr("打开方式").into(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Source {
    Heading(Origin),
    Item(usize),
}

pub(super) struct Plan {
    pub ids: Vec<String>,
    pub visible: Vec<usize>,
    pub off: HashSet<String>,
    pub(super) implicit: HashSet<String>,
    pub sources: Vec<Source>,
    pub origins: Vec<Origin>,
}
impl Plan {
    pub fn new(
        saved: &[String],
        hidden: &[String],
        names: &[String],
        scope: Scope,
        multi: bool,
        query: &str,
    ) -> Self {
        let mut ids = layout::order(saved);
        let mut existing: HashSet<_> = ids
            .iter()
            .filter_map(|s| layout::extension_name(s).map(key))
            .collect();
        let mut available = HashSet::new();
        let mut extra = Vec::new();
        for label in names {
            let k = key(label);
            available.insert(k.clone());
            if existing.insert(k) {
                extra.push(layout::extension_id(label))
            }
        }
        let off = hidden.iter().map(|s| key(s)).collect::<HashSet<_>>();
        if scope == Scope::All {
            let builtins = layout::builtin_keys().collect::<HashSet<_>>();
            for label in hidden {
                let k = key(label);
                if !label.starts_with("XFM - ") && !builtins.contains(&k) && existing.insert(k) {
                    extra.push(layout::extension_id(label));
                }
            }
        }
        #[cfg(windows)]
        let providers = {
            let mut found = names
                .iter()
                .filter_map(|name| Origin::provider(name))
                .collect::<std::collections::BTreeSet<_>>();
            if scope == Scope::All {
                found.extend(
                    ids.iter()
                        .filter_map(|id| layout::extension_name(id).and_then(Origin::provider)),
                );
            }
            for &source in &found {
                if !ids.iter().any(|id| id == source) {
                    extra.push(source.into());
                }
            }
            found
        };
        let implicit = extra.iter().cloned().collect();
        let index = ids
            .iter()
            .position(|s| matches!(s.as_str(), "more" | "win:inline" | "mac-open-with"))
            .unwrap_or(ids.len());
        ids.splice(index..index, extra);
        let query = query.trim().to_lowercase();
        let visible = ids
            .iter()
            .enumerate()
            .filter_map(|(i, id)| {
                let applies = match layout::extension_name(id) {
                    Some(name) => scope == Scope::All || available.contains(&key(name)),
                    #[cfg(windows)]
                    None if id.starts_with("source:") => {
                        scope == Scope::All
                            || matches!(scope, Scope::File | Scope::Folder)
                                && providers.contains(id.as_str())
                    }
                    None => scope.allows(id, multi),
                };
                if !applies
                    || (!query.is_empty()
                        && (id == "|" || !layout::title(id).to_lowercase().contains(&query)))
                {
                    return None;
                }
                Some(i)
            })
            .collect();
        Self {
            ids,
            visible,
            off,
            implicit,
            sources: Vec::new(),
            origins: Vec::new(),
        }
    }
    #[cfg(windows)]
    pub fn sample_submenus(&mut self, submenus: &HashSet<String>) {
        // 只给新采样项标注子菜单, 保留旧固定项的顺序, 标识和分组
        if submenus.is_empty() {
            return;
        }
        for id in &mut self.ids {
            if let Some(name) = id.strip_prefix("ext:")
                && self.implicit.contains(id)
                && submenus.contains(&key(name))
            {
                self.implicit.remove(id);
                *id = format!("branch:{name}");
                self.implicit.insert(id.clone());
            }
        }
    }

    pub fn implicit(&self, index: usize) -> bool {
        self.ids
            .get(index)
            .is_some_and(|id| self.implicit.contains(id))
    }

    pub fn split_sources(&mut self, filter: Origin, search: &str) {
        // 搜索只过滤左侧, 右侧保留完整的落点, 可把匹配项拖到任意命令旁边
        let search = search.trim().to_lowercase();
        let mut rows = Vec::with_capacity(self.visible.len());
        self.origins = vec![Origin::All, Origin::Xfm];
        #[cfg(windows)]
        self.origins.push(Origin::Windows);
        for &index in &self.visible {
            let id = &self.ids[index];
            if id == "|" {
                continue;
            }
            let origin = Origin::for_id(id);
            if !self.origins.contains(&origin) {
                self.origins.push(origin);
            }
            if (filter == Origin::All || filter == origin)
                && (search.is_empty()
                    || layout::title(id).to_lowercase().contains(&search)
                    || origin.title().to_lowercase().contains(&search))
            {
                rows.push((origin, index));
            }
        }
        rows.sort_unstable_by_key(|&(origin, index)| {
            (
                origin,
                !self.ids[index].starts_with("source:"),
                &self.ids[index],
            )
        });
        let mut previous = None;
        for (origin, index) in rows {
            if filter == Origin::All
                && Some(origin) != previous
                && !self.ids[index].starts_with("source:")
            {
                self.sources.push(Source::Heading(origin));
            }
            previous = Some(origin);
            self.sources.push(Source::Item(index));
        }
        self.visible
            .retain(|&index| !self.implicit.contains(&self.ids[index]));
    }

    pub fn can_move(&self, index: usize) -> bool {
        self.visible.contains(&index)
            || self
                .sources
                .iter()
                .any(|entry| matches!(entry, Source::Item(i) if *i == index))
    }

    #[cfg(windows)]
    pub fn set_inline(&mut self, inline: bool) -> bool {
        let (from, to) = if inline {
            ("more", "win:inline")
        } else {
            ("win:inline", "more")
        };
        let Some(index) = self.ids.iter().position(|id| id == from) else {
            return false;
        };
        self.ids[index] = to.into();
        true
    }

    pub fn hidden(&self, id: &str) -> bool {
        #[cfg(windows)]
        if id.starts_with("source:") {
            return false;
        }
        let name = label(id);
        self.off.contains(&key(&name)) || self.off.contains(&key(&format!("XFM - {name}")))
    }
    // 采样项只在用户明确选择后写入布局, 其余命令仍由本次选区决定
    pub fn save(mut self, changed: &str) -> Option<Vec<String>> {
        self.ids
            .retain(|id| id == changed || !self.implicit.contains(id));
        (self.ids.len() <= layout::LIMIT && self.ids.iter().all(|s| s.len() <= 512))
            .then_some(self.ids)
    }
}
pub(super) fn label(id: &str) -> String {
    layout::extension_name(id).map_or_else(|| layout::title(id), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_apps_are_separate_from_system_actions_and_pin_before_open_with() {
        let names = ["Viewer", "TextEdit"].map(String::from);
        let mut plan = Plan::new(&[], &[], &names, Scope::File, false, "");
        plan.split_sources(Origin::OpenWith, "text");
        let [Source::Item(index)] = plan.sources.as_slice() else {
            panic!("expected one matching app")
        };
        assert!(plan.implicit(*index) && plan.can_move(*index));
        assert_eq!(plan.ids[*index], "ext:TextEdit");
        assert!(
            plan.visible
                .iter()
                .all(|&i| !plan.implicit(i) && plan.ids[i] != "more")
        );
        assert!(plan.visible.iter().any(|&i| plan.ids[i] == "mac-open-with"));
        let saved = plan.save("ext:TextEdit").unwrap();
        let at = saved.iter().position(|id| id == "ext:TextEdit").unwrap();
        assert_eq!(saved[at + 1], "mac-open-with");
        assert!(!saved.iter().any(|id| id == "ext:Viewer"));
        let mut restored = Plan::new(&saved, &["TextEdit".into()], &[], Scope::All, false, "");
        restored.split_sources(Origin::Mac, "");
        assert!(restored.hidden("ext:TextEdit"));
        assert!(
            restored
                .visible
                .iter()
                .any(|&i| restored.ids[i] == "ext:TextEdit")
        );
        assert!(
            restored
                .sources
                .iter()
                .any(|row| matches!(row, Source::Item(i) if restored.ids[*i] == "mac-share"))
        );
        assert_eq!(restored.save("").unwrap(), saved);
    }

    #[test]
    fn grouping_one_item_keeps_neighboring_items_implicit() {
        let plan = Plan::new(
            &[],
            &[],
            &["One".into(), "Two".into(), "Three".into()],
            Scope::All,
            false,
            "",
        );
        let saved = plan.save("ext:Two").unwrap();
        assert_eq!(
            saved
                .iter()
                .filter(|id| id.starts_with("ext:"))
                .collect::<Vec<_>>(),
            ["ext:Two"]
        );
    }
    #[test]
    fn reorder_is_shared_without_copying_the_sample_catalog() {
        let mut p = Plan::new(
            &[],
            &[],
            &["First".into(), "Second".into()],
            Scope::All,
            false,
            "",
        );
        let index = p.ids.iter().position(|id| id == "ext:Second").unwrap();
        let moved = p.ids.remove(index);
        p.ids.insert(0, moved.clone());
        let order = p.save(&moved).unwrap();
        assert_eq!(order[0], "ext:Second");
        assert!(!order.iter().any(|s| s == "ext:First"));
        let file = Plan::new(&order, &[], &["Second".into()], Scope::File, false, "");
        assert_eq!(file.visible.first(), Some(&0));
        let blank = Plan::new(&order, &[], &[], Scope::Blank, false, "");
        assert!(!blank.visible.contains(&0));
    }
    #[test]
    #[cfg(windows)]
    fn hidden_commands_remain_editable_and_archive_rows_are_unique() {
        let saved = ["ext:压缩为\"文件名.zip\"".into(), "more".into()];
        let hidden = ["压缩为\"文件名.zip\"".into(), "Other".into()];
        let p = Plan::new(
            &saved,
            &hidden,
            &["压缩为\"foo.zip\"".into()],
            Scope::All,
            false,
            "",
        );
        assert_eq!(p.ids.iter().filter(|id| id.starts_with("ext:")).count(), 2);
        assert!(p.hidden(&p.ids[0]));
        assert!(p.hidden("ext:Other"));
        assert!(p.visible.iter().any(|i| p.ids[*i] == "more"));
    }

    #[cfg(windows)]
    #[test]
    fn sampled_submenus_are_lazy_and_keep_legacy_pins_by_canonical_name() {
        let names = ["Photo tools...", "Single action", "Send to"].map(String::from);
        let branches = HashSet::from([key("Photo tools"), key("Send to")]);
        let mut plan = Plan::new(&[], &["photo tools".into()], &names, Scope::File, false, "");
        plan.sample_submenus(&branches);
        plan.split_sources(Origin::Windows, "photo");
        let [Source::Item(i)] = plan.sources.as_slice() else {
            panic!("expected one matching submenu");
        };
        let branch = "branch:Photo tools...";
        assert_eq!(plan.ids[*i], branch);
        assert!(plan.implicit(*i) && plan.can_move(*i));
        assert!(plan.hidden(branch));
        assert!(plan.ids.iter().any(|id| id == "ext:Single action"));
        assert!(plan.ids.iter().any(|id| id == "branch:Send to"));
        let saved = plan.save(branch).unwrap();
        assert_eq!(
            saved
                .iter()
                .filter_map(|id| layout::extension_name(id))
                .collect::<Vec<_>>(),
            ["Photo tools..."]
        );
        for pin in [branch, "ext:Photo tools"] {
            let order = [pin, "more"].map(String::from);
            let mut restored = Plan::new(&order, &[], &names, Scope::File, false, "");
            restored.sample_submenus(&branches);
            restored.split_sources(Origin::Windows, "");
            assert_eq!(restored.ids[0], pin);
            assert!(!restored.implicit(0));
            assert_eq!(
                restored
                    .ids
                    .iter()
                    .filter(|id| layout::extension_name(id)
                        .is_some_and(|name| key(name) == key("photo tools")))
                    .count(),
                1
            );
            assert_eq!(restored.save("").unwrap(), layout::order(&order));
        }
    }

    #[cfg(windows)]
    #[test]
    fn programs_and_individual_commands_are_independent_pins() {
        let labels = ["Bandizip", "7-Zip", "Add with WinRAR", "Other", "Send to"].map(String::from);
        let mut plan = Plan::new(&[], &[], &labels, Scope::All, false, "");
        plan.split_sources(Origin::All, "");
        assert!(plan.visible.iter().all(|&i| !plan.implicit(i)));
        for id in [
            "source:bandizip",
            "source:7zip",
            "source:winrar",
            "ext:Other",
            "ext:Send to",
        ] {
            let i = plan.ids.iter().position(|item| item == id).unwrap();
            assert!(plan.implicit(i) && plan.can_move(i));
        }
        assert_eq!(
            plan.ids
                .iter()
                .filter(|id| id.starts_with("source:"))
                .count(),
            3
        );
        let saved = plan.save("source:winrar").unwrap();
        let position = saved.iter().position(|id| id == "source:winrar").unwrap();
        assert_eq!(saved[position + 1], "more");
        assert!(!saved.iter().any(|id| id.starts_with("ext:")));

        let mut pinned = Plan::new(&saved, &[], &labels, Scope::All, false, "");
        pinned.split_sources(Origin::Program("source:winrar"), "add");
        assert!(
            matches!(pinned.sources.as_slice(), [Source::Item(i)] if pinned.ids[*i] == "ext:Add with WinRAR")
        );
        assert!(pinned.visible.iter().any(|&i| pinned.ids[i] == "open"));
        let both = pinned.save("ext:Add with WinRAR").unwrap();
        assert_eq!(
            &both[position..position + 3],
            ["source:winrar", "ext:Add with WinRAR", "more"]
        );
        let mut unpinned = Plan::new(&both, &[], &labels, Scope::All, false, "");
        unpinned.ids.remove(position);
        let result = unpinned.save("").unwrap();
        assert_eq!(
            &result[position..position + 2],
            ["ext:Add with WinRAR", "more"]
        );
    }

    #[cfg(windows)]
    #[test]
    fn templates_without_provider_identity_and_unknown_apps_stay_under_windows() {
        let labels = ["Compress to \"Bandizip.zip\"", "Custom action"].map(String::from);
        let mut plan = Plan::new(&[], &[], &labels, Scope::File, false, "");
        plan.split_sources(Origin::Windows, "");
        assert!(!plan.ids.iter().any(|id| id.starts_with("source:")));
        assert_eq!(
            plan.sources
                .iter()
                .filter(|row| matches!(row, Source::Item(i) if plan.ids[*i].starts_with("ext:")))
                .count(),
            2
        );
        assert!(
            plan.save("ext:Custom action")
                .unwrap()
                .iter()
                .all(|id| !id.contains("Bandizip"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn inline_switch_preserves_location_and_does_not_pin_samples() {
        let saved = ["native", "more", "ext:Custom", "open"].map(String::from);
        let names = ["7-Zip", "Custom"].map(String::from);
        let mut plan = Plan::new(&saved, &[], &names, Scope::Drive, false, "");
        plan.split_sources(Origin::Xfm, "no match");
        assert!(plan.sources.is_empty());
        assert!(plan.visible.iter().any(|&i| plan.ids[i] == "native"));
        assert!(plan.visible.iter().any(|&i| plan.ids[i] == "more"));
        assert!(plan.set_inline(true));
        let flat = plan.save("").unwrap();
        assert_eq!(&flat[..4], ["native", "win:inline", "ext:Custom", "open"]);
        assert!(!flat.iter().any(|id| id == "more"));
        let mut restored = Plan::new(&flat, &[], &names, Scope::Blank, false, "");
        assert!(restored.set_inline(false));
        assert_eq!(restored.save("").unwrap(), layout::order(&saved));
    }

    #[cfg(windows)]
    #[test]
    fn saved_program_is_editable_without_sample_and_distinct_from_a_hidden_command() {
        let saved = ["source:7zip", "more"].map(String::from);
        let hidden = ["7-Zip"].map(String::from);
        let mut plan = Plan::new(&saved, &hidden, &[], Scope::All, false, "");
        plan.split_sources(Origin::All, "");
        assert!(plan.visible.contains(&0));
        assert!(!plan.hidden("source:7zip"));
        assert!(plan.hidden("ext:7-Zip"));
        assert_eq!(plan.save("").unwrap(), layout::order(&saved));
        let file = Plan::new(&saved, &hidden, &[], Scope::File, false, "");
        assert!(!file.visible.contains(&0));
        for scope in [Scope::Drive, Scope::Blank] {
            let mut plan = Plan::new(&saved, &[], &["7-Zip".into()], scope, false, "");
            plan.split_sources(Origin::All, "");
            assert!(!plan.can_move(0));
            let command = plan.ids.iter().position(|id| id == "ext:7-Zip").unwrap();
            assert!(plan.can_move(command));
            assert_eq!(plan.save("").unwrap(), layout::order(&saved));
        }
    }
}
