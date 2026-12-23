use super::{Deserialize, PathBuf, Serialize, native_path};
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub enum HomeSection {
    Pairs,
    Workspaces,
    Directories,
    Files,
    Places,
}
impl HomeSection {
    pub const ALL: [Self; 5] = [
        Self::Pairs,
        Self::Workspaces,
        Self::Directories,
        Self::Files,
        Self::Places,
    ];
}
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub enum HomeTarget {
    Folder(#[serde(with = "native_path")] PathBuf),
    Bucket(String),
}
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct FolderPair {
    pub name: String,
    pub left: HomeTarget,
    pub right: HomeTarget,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct HomePath(#[serde(with = "native_path")] pub PathBuf);
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct DashboardPreferences {
    pub exclusive: bool,
    pub enabled: bool,
    pub order: Vec<HomeSection>,
    pub hidden: Vec<HomeSection>,
    pub collapsed: Vec<HomeSection>,
    pub limits: [usize; 5],
    #[serde(skip)]
    pub suffix: Option<String>,
    pub exclusions: Option<super::NativeIconExtensions>,
    pub remember_dirs: bool,
    pub pairs: Vec<FolderPair>,
    pub pins: Vec<HomePath>,
    pub visits: Vec<HomePath>,
}
impl Default for DashboardPreferences {
    fn default() -> Self {
        Self {
            exclusive: false,
            enabled: true,
            order: HomeSection::ALL.to_vec(),
            hidden: vec![],
            collapsed: vec![],
            limits: [6, 6, 8, 12, 12],
            suffix: None,
            exclusions: None,
            remember_dirs: false,
            pairs: vec![],
            pins: vec![],
            visits: vec![],
        }
    }
}
impl DashboardPreferences {
    pub fn excluded(&self, path: &std::path::Path) -> bool {
        self.exclusions
            .as_ref()
            .is_some_and(|list| path.extension().is_some_and(|ext| list.contains(ext)))
    }
    pub fn is_visible(&self, section: HomeSection) -> bool {
        self.enabled
            && (section != HomeSection::Directories || self.remember_dirs)
            && !self.hidden.contains(&section)
    }
    pub const LIMITS: [usize; 6] = [3, 6, 8, 12, 24, 32];
    pub fn move_section(&mut self, s: HomeSection, delta: isize) {
        let mut order = self.sections();
        if let Some(i) = order.iter().position(|v| *v == s) {
            let j = i.saturating_add_signed(delta).min(order.len() - 1);
            order.swap(i, j);
            self.order = order;
        }
    }
    pub fn reset_layout(&mut self) {
        let d = Self::default();
        self.order = d.order;
        self.hidden = d.hidden;
        self.collapsed = d.collapsed;
        self.limits = d.limits;
        self.suffix = None;
    }
    pub fn sections(&self) -> Vec<HomeSection> {
        let mut sections = Vec::new();
        for s in self.order.iter().copied().chain(HomeSection::ALL) {
            if !sections.contains(&s) {
                sections.push(s)
            }
        }
        sections
    }
    pub fn visit(&mut self, path: PathBuf) {
        if path.is_absolute() {
            self.visits.retain(|v| v.0 != path);
            self.visits.insert(0, HomePath(path));
            self.visits.truncate(32);
        }
    }
}
#[test]
fn recent_exclusions_are_optional_and_filter_is_temporary() {
    let mut home: DashboardPreferences = serde_json::from_str(r#"{"filter":3}"#).unwrap();
    assert!(!home.excluded(std::path::Path::new("App.exe")));
    home.exclusions = super::NativeIconExtensions::parse(".exe, lnk; tmp");
    home.suffix = Some("ico".into());
    let saved = serde_json::to_string(&home).unwrap();
    let restored: DashboardPreferences = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored.suffix, None);
    for name in ["App.EXE", "shortcut.lnk", "file.Tmp"] {
        assert!(restored.excluded(std::path::Path::new(name)));
    }
    for name in ["file.tmp.ico", "README", ".exe"] {
        assert!(!restored.excluded(std::path::Path::new(name)));
    }
}
#[test]
fn bounded_home_history_and_partial_layout() {
    let mut home = DashboardPreferences {
        order: vec![HomeSection::Files; 2],
        ..Default::default()
    };
    assert_eq!(home.sections().len(), 5);
    assert_eq!(home.sections()[0], HomeSection::Files);
    let root = std::env::temp_dir();
    for n in 0..40 {
        home.visit(root.join(n.to_string()))
    }
    home.visit(root.join("33"));
    home.visit(PathBuf::from("relative"));
    assert_eq!(home.visits[0].0, root.join("33"));
    assert_eq!(home.visits.len(), 32);
    assert_eq!(
        home.visits
            .iter()
            .filter(|v| v.0 == root.join("33"))
            .count(),
        1
    );
    assert_eq!(
        serde_json::from_str::<DashboardPreferences>(&serde_json::to_string(&home).unwrap())
            .unwrap(),
        home
    );
}
