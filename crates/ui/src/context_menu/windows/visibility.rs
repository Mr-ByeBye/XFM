//! 规则只作用于 XFM 的文件菜单. 原生级联保留真实 Shell 编号和完整的下级命令
use super::*;
use xfm_core::MenuHides;
use xfm_platform::menu_label_key;

// 非扩展名键, 旧版读取时忽略. 每个受限的菜单项只记一个允许的文件类型
pub(crate) const ONLY: &str = "!only";
pub(crate) const ALL_FILES: &str = "*";
pub(crate) const SYSTEM_CHOICES: &str = "opener:windows";
pub(crate) const MANAGE: &str = "opener:manage";

pub(crate) fn choice(label: &str) -> String {
    format!("choice:{}", menu_label_key(label))
}

pub(crate) fn shell_id(name: &str, branch: bool, verb: &str) -> String {
    if verb == "openas" || layout::open_with_label(name) {
        layout::OPEN_AS.into()
    } else if let Some(provider) = layout::provider(name).filter(|_| branch) {
        provider.into()
    } else if branch {
        format!("branch:{name}")
    } else {
        layout::extension_id(name)
    }
}

// 只复制本次选区命中的标识, 不把整个会话或配置带进异步子菜单
pub(super) fn selection(rules: &MenuHides, paths: &[std::path::PathBuf]) -> Hidden {
    if rules.is_empty() {
        return Hidden::default();
    }
    let ext = paths
        .first()
        .and_then(|path| path.extension()?.to_str())
        .unwrap_or_default();
    let same_type = !ext.is_empty()
        && paths.iter().skip(1).all(|path| {
            path.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(ext))
        });
    Hidden::for_type(
        rules,
        &if same_type {
            ext.to_ascii_lowercase()
        } else {
            String::new()
        },
    )
}
#[derive(Default)]
pub(crate) struct Hidden(Box<[String]>);

impl Hidden {
    pub(crate) fn for_type(rules: &MenuHides, ext: &str) -> Self {
        if rules.is_empty() {
            return Self::default();
        }
        let all = rules.get(ALL_FILES);
        let specific = (!ext.is_empty()).then(|| rules.get(ext)).flatten();
        let mut ids: Vec<_> = all
            .into_iter()
            .chain(specific)
            .flat_map(|m| m.keys().cloned())
            .collect();
        if let Some(only) = rules.get(ONLY) {
            ids.extend(
                only.iter()
                    .filter(|(_, allowed)| ext.is_empty() || !allowed.eq_ignore_ascii_case(ext))
                    .map(|(id, _)| id.clone()),
            );
        }
        ids.sort_unstable();
        Self(ids.into_boxed_slice())
    }

    pub(crate) fn has(&self, id: &str) -> bool {
        !self.0.is_empty() && self.0.binary_search_by(|k| k.as_str().cmp(id)).is_ok()
    }

    pub(crate) fn choice_visible(&self, label: &str) -> bool {
        self.0.is_empty() || !self.has(&choice(label))
    }

    pub(super) fn filter_shell(&self, rows: &mut Vec<Row>) {
        if self.0.is_empty() {
            return;
        }
        rows.retain(|r| {
            if r.line() {
                return true;
            }
            let id = shell_id(&r.label, matches!(r.action, Action::Branch(_)), &r.verb);
            !(self.has(&id) || id == layout::OPEN_AS && self.has(SYSTEM_CHOICES))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_to_type_without_overriding_other_hidden_items() {
        let rules = MenuHides::from([
            (
                ONLY.into(),
                [("source:bandizip".into(), "zip".into())].into(),
            ),
            (ALL_FILES.into(), [("app:5".into(), "Editor".into())].into()),
        ]);
        for (ext, hidden) in [("zip", false), ("ZIP", false), ("md", true), ("", true)] {
            let selection = Hidden::for_type(&rules, ext);
            assert_eq!(selection.has("source:bandizip"), hidden);
            assert!(selection.has("app:5"));
        }
    }
    #[test]
    fn scoped_openers_are_distinct_from_providers_and_shortcuts() {
        let rules = MenuHides::from([
            (ALL_FILES.into(), [(MANAGE.into(), "manage".into())].into()),
            (
                "zip".into(),
                [
                    (choice("Bandizip"), "Bandizip".into()),
                    (choice("Choose another app..."), "app".into()),
                ]
                .into(),
            ),
        ]);
        let zip = Hidden::for_type(&rules, "zip");
        assert!(zip.has(MANAGE));
        assert!(!zip.choice_visible("BANDIZIP"));
        assert!(!zip.choice_visible("Choose another app"));
        assert!(!zip.has("source:bandizip"));
        assert!(!zip.has("app:1"));
        let txt = Hidden::for_type(&rules, "txt");
        assert!(txt.choice_visible("Bandizip"));
        assert!(txt.has(MANAGE));
        assert!(Hidden::for_type(&rules, "").choice_visible("Bandizip"));
    }
    #[test]
    fn system_choices_can_be_suppressed_without_hiding_the_local_entry() {
        let rules = MenuHides::from([(
            "zip".into(),
            [(SYSTEM_CHOICES.into(), "Windows".into())].into(),
        )]);
        let filter = Hidden::for_type(&rules, "zip");
        assert!(!filter.has(layout::OPEN_AS));
        let mut rows = vec![
            Row::new("Open with", Action::Branch(11)),
            Row::new("Bandizip", Action::Branch(12)),
        ];
        filter.filter_shell(&mut rows);
        assert_eq!(rows.len(), 1);
        assert!(matches!(rows[0].action, Action::Branch(12)));
    }
    #[test]
    fn hidden_root_cannot_return_through_the_shell() {
        let rules = MenuHides::from([(
            "zip".into(),
            [
                (layout::OPEN_AS.into(), "Open with".into()),
                ("source:bandizip".into(), "Bandizip".into()),
            ]
            .into(),
        )]);
        let mut rows = vec![
            Row::new("Open with", Action::Branch(11)),
            Row::new("Bandizip", Action::Branch(12)),
            Row::new("Extract all", Action::Shell(99)),
        ];
        Hidden::for_type(&rules, "zip").filter_shell(&mut rows);
        assert_eq!(rows.len(), 1);
        assert!(matches!(rows[0].action, Action::Shell(99)));
    }
}
