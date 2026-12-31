use super::{Path, PathBuf, ViewOptions, native_path};
use serde::{Deserialize, Serialize};

/// 保留 vertical_tabs 的读写兼容性, 只为双层布局增加标志
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabLayout {
    Line,
    Tree,
    Levels,
}

impl ViewOptions {
    pub fn tab_layout(&self) -> TabLayout {
        if self.vertical_tabs {
            TabLayout::Tree
        } else if self.level_tabs {
            TabLayout::Levels
        } else {
            TabLayout::Line
        }
    }
    pub fn set_tab_layout(&mut self, layout: TabLayout) {
        self.vertical_tabs = layout == TabLayout::Tree;
        self.level_tabs = layout == TabLayout::Levels;
    }
}

#[derive(Default, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenLocation {
    /// 加号沿用自定义主目录或当前目录, 双击跟随加号, Win+E 跟随此电脑
    #[default]
    Inherit,
    Current,
    Home,
    Dashboard,
    Directory(#[serde(with = "native_path")] PathBuf),
    #[cfg(windows)]
    Computer,
    #[cfg(windows)]
    Activate,
}

impl OpenLocation {
    pub fn path<'a>(&'a self, home: &'a Path, dashboard: bool) -> Option<&'a Path> {
        match self {
            Self::Dashboard if dashboard => Some(Path::new(crate::DASHBOARD)),
            Self::Home | Self::Dashboard => Some(home),
            Self::Directory(path) if path.is_absolute() => Some(path),
            #[cfg(windows)]
            Self::Computer => Some(Path::new(crate::COMPUTER)),
            _ => None,
        }
    }
}

#[derive(Default, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct TabOpening {
    pub plus: OpenLocation,
    pub double_click: OpenLocation,
    pub adjacent: bool,
}

impl TabOpening {
    pub fn target<'a>(
        &'a self,
        double_click: bool,
        current: &'a Path,
        custom_home: Option<&'a Path>,
        system_home: &'a Path,
        dashboard: bool,
    ) -> &'a Path {
        let choice = if double_click && self.double_click != OpenLocation::Inherit {
            &self.double_click
        } else {
            &self.plus
        };
        if *choice == OpenLocation::Inherit {
            return custom_home.unwrap_or(current);
        }
        choice
            .path(custom_home.unwrap_or(system_home), dashboard)
            .unwrap_or(current)
    }
}

#[cfg(windows)]
impl super::ExternalFolders {
    pub fn entry(&self, win_e: bool) -> &OpenLocation {
        if win_e && self.win_e_target != OpenLocation::Inherit {
            &self.win_e_target
        } else if self.computer_target != OpenLocation::Inherit {
            &self.computer_target
        } else if self.computer_tab {
            &OpenLocation::Computer
        } else {
            &OpenLocation::Activate
        }
    }
}

#[cfg(windows)]
#[derive(Default, Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveLabel {
    #[default]
    Letter,
    Volume,
    LetterFirst,
    VolumeFirst,
}

#[cfg(windows)]
impl DriveLabel {
    pub fn display(self, letter: char, name: &str) -> String {
        let name = name.trim();
        if name.is_empty() {
            return format!("{letter}:");
        }
        match self {
            Self::Letter => format!("{letter}:"),
            Self::Volume => name.to_owned(),
            Self::LetterFirst => format!("{letter}: {name}"),
            Self::VolumeFirst => format!("{name} ({letter}:)"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_preferences_and_all_layouts_round_trip() {
        let mut v: ViewOptions = serde_json::from_str(r#"{"vertical_tabs":true}"#).unwrap();
        assert_eq!(v.tab_layout(), TabLayout::Tree);
        assert!(v.ghost_crumbs);
        assert!(!v.tab_opening.adjacent);
        for layout in [TabLayout::Line, TabLayout::Levels, TabLayout::Tree] {
            v.set_tab_layout(layout);
            let restored: ViewOptions =
                serde_json::from_slice(&serde_json::to_vec(&v).unwrap()).unwrap();
            assert_eq!(restored.tab_layout(), layout);
        }
    }
    #[test]
    fn plus_and_double_click_resolve_only_their_own_defaults() {
        let mut o = TabOpening::default();
        let current = Path::new("current");
        let custom = Path::new("custom");
        let root = Path::new("home");
        assert_eq!(o.target(false, current, None, root, true), current);
        assert_eq!(o.target(true, current, Some(custom), root, true), custom);
        o.plus = OpenLocation::Dashboard;
        assert!(crate::is_dashboard(
            o.target(true, current, None, root, true)
        ));
        assert_eq!(o.target(true, current, None, root, false), root);
        o.double_click = OpenLocation::Current;
        assert_eq!(o.target(true, current, Some(custom), root, true), current);
        assert!(crate::is_dashboard(
            o.target(false, current, None, root, true)
        ));
        o.double_click = OpenLocation::Directory(std::env::temp_dir());
        assert_eq!(
            o.target(true, current, None, root, true),
            std::env::temp_dir()
        );
    }
    #[cfg(windows)]
    #[test]
    fn external_defaults_preserve_old_choice_until_overridden() {
        let mut o = super::super::ExternalFolders::default();
        assert_eq!(o.entry(true), &OpenLocation::Activate);
        o.computer_tab = true;
        assert_eq!(o.entry(true), &OpenLocation::Computer);
        o.win_e_target = OpenLocation::Home;
        o.computer_target = OpenLocation::Dashboard;
        assert_eq!(o.entry(true), &OpenLocation::Home);
        assert_eq!(o.entry(false), &OpenLocation::Dashboard);
        assert_eq!(DriveLabel::Volume.display('D', " "), "D:");
        assert_eq!(DriveLabel::VolumeFirst.display('D', "Demo"), "Demo (D:)");
        assert_eq!(DriveLabel::LetterFirst.display('D', "Demo"), "D: Demo");
    }
}
