use super::{Deserialize, Serialize, ViewOptions};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub enum SidebarMode {
    Single,
    Double,
    Auto,
    Cloud,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct SidebarLayout {
    pub favorites: SidebarMode,
    pub common: SidebarMode,
    pub tags: SidebarMode,
    pub network: SidebarMode,
    pub auto_drives: bool,
    pub min_width: u16,
    pub counts: bool,
    pub colors: bool,
    pub tips: bool,
}

impl Default for SidebarLayout {
    fn default() -> Self {
        use SidebarMode::*;
        Self {
            favorites: Single,
            common: Auto,
            tags: Cloud,
            network: Auto,
            auto_drives: false,
            min_width: 100,
            counts: true,
            colors: true,
            tips: true,
        }
    }
}

impl ViewOptions {
    pub fn sidebar_mode(&self, key: &str) -> SidebarMode {
        use SidebarMode::*;
        let layout = &self.sidebar_layout;
        match key {
            "favorites" => layout.favorites,
            "common" => layout.common,
            "tags" => layout.tags,
            "network" => layout.network,
            "volumes" if self.compact_drives && !self.drive_one_line => {
                if layout.auto_drives {
                    Auto
                } else {
                    Double
                }
            }
            _ => Single,
        }
    }

    pub fn set_sidebar_mode(&mut self, key: &str, mode: SidebarMode) {
        use SidebarMode::*;
        if mode == Cloud && key != "tags" {
            return;
        }
        let layout = &mut self.sidebar_layout;
        match key {
            "favorites" => layout.favorites = mode,
            "common" => layout.common = mode,
            "tags" => layout.tags = mode,
            "network" => layout.network = mode,
            "volumes" => {
                self.compact_drives = mode != Single;
                layout.auto_drives = mode == Auto;
                if self.compact_drives {
                    self.drive_one_line = false;
                }
            }
            _ => {}
        }
    }

    pub fn sidebar_columns(&self, key: &str, width: f32, capacity: bool) -> usize {
        let floor = if key != "volumes" {
            76.
        } else if capacity && self.capacity_total == Some(true) && !self.capacity_percent {
            130.
        } else {
            95.
        };
        match self.sidebar_mode(key) {
            SidebarMode::Double if width >= floor * 2. => 2,
            SidebarMode::Auto => {
                let min = f32::from(self.sidebar_layout.min_width.clamp(80, 140)).max(floor);
                ((width / min) as usize).clamp(1, 3)
            }
            _ => 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SidebarMode::*, *};
    #[test]
    fn sidebar_layout_round_trip_and_capacity_limits() {
        let mut v: ViewOptions =
            serde_json::from_str(r#"{"compact_drives":false,"drive_one_line":true}"#).unwrap();
        assert_eq!(v.sidebar_mode("volumes"), Single);
        assert_eq!(v.sidebar_mode("tags"), Cloud);
        assert_eq!(v.sidebar_columns("favorites", 500., true), 1);
        for (w, n) in [(199., 1), (200., 2), (299., 2), (300., 3), (520., 3)] {
            assert_eq!(v.sidebar_columns("common", w, true), n);
        }
        v.set_sidebar_mode("favorites", Double);
        v.set_sidebar_mode("network", Single);
        v.set_sidebar_mode("tags", Auto);
        v.set_sidebar_mode("volumes", Auto);
        v.sidebar_layout.counts = false;
        v.sidebar_layout.min_width = 80;
        assert!(!v.drive_one_line);
        assert_eq!(v.sidebar_columns("favorites", 500., true), 2);
        assert_eq!(v.sidebar_columns("network", 500., true), 1);
        assert_eq!(v.sidebar_columns("tags", 240., true), 3);
        v.capacity_total = Some(true);
        v.capacity_percent = false;
        assert_eq!(v.sidebar_columns("volumes", 259., true), 1);
        assert_eq!(v.sidebar_columns("volumes", 390., true), 3);
        let saved = serde_json::to_string(&v).unwrap();
        assert_eq!(serde_json::from_str::<ViewOptions>(&saved).unwrap(), v);
    }
    #[test]
    fn favorite_drag_uses_paths_and_preserves_intermediate_order() {
        let mut list = super::super::FavoriteList::default();
        for name in ["a", "b", "c"] {
            list.add(name.into(), name.into());
        }
        assert!(list.move_to("a".as_ref(), "c".as_ref()));
        assert!(!list.move_to("c".as_ref(), "missing".as_ref()));
        assert_eq!(
            list.items()
                .iter()
                .map(|i| i.name.as_str())
                .collect::<Vec<_>>(),
            ["b", "c", "a"]
        );
    }
}
