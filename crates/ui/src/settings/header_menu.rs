use super::*;

impl Settings {
    pub(super) fn header_settings(&self) -> Div {
        div().size_full().children(self.header_form.clone())
    }
}
