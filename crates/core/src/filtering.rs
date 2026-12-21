use std::ffi::OsStr;

use unicase::UniCase;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct NameFilter(String);

impl NameFilter {
    pub fn new(query: &str) -> Self {
        Self(UniCase::new(query).to_folded_case())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn matches(&self, name: &OsStr) -> bool {
        self.is_empty()
            || UniCase::new(name.to_string_lossy().as_ref())
                .to_folded_case()
                .contains(&self.0)
    }
}
