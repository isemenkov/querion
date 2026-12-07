use querion_config::Editing;

/// The config values the editor follows, set by the app.
#[derive(Debug)]
pub(crate) struct Settings {
    editing: Editing,
    primary_selection: bool,
    dashboard_on_last_close: bool,
    /// Cells between tab stops.
    tab_width: usize,
    /// The theme in use, and every theme `:theme` can switch to.
    theme_name: String,
    theme_names: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            editing: Editing {
                auto_pairs: true,
                soft_wrap: false,
                auto_format: false,
            },
            primary_selection: true,
            dashboard_on_last_close: true,
            tab_width: 4,
            theme_name: String::new(),
            theme_names: Vec::new(),
        }
    }
}

impl Settings {
    pub(crate) const fn auto_pairs(&self) -> bool {
        self.editing.auto_pairs
    }

    pub(crate) const fn set_auto_pairs(&mut self, on: bool) {
        self.editing.auto_pairs = on;
    }

    pub(crate) const fn soft_wrap(&self) -> bool {
        self.editing.soft_wrap
    }

    /// Whether the value changed.
    pub(crate) const fn set_soft_wrap(&mut self, on: bool) -> bool {
        let changed = self.editing.soft_wrap != on;
        self.editing.soft_wrap = on;
        changed
    }

    pub(crate) const fn auto_format(&self) -> bool {
        self.editing.auto_format
    }

    pub(crate) const fn set_auto_format(&mut self, on: bool) {
        self.editing.auto_format = on;
    }

    pub(crate) const fn primary_selection(&self) -> bool {
        self.primary_selection
    }

    pub(crate) const fn set_primary_selection(&mut self, on: bool) {
        self.primary_selection = on;
    }

    pub(crate) const fn dashboard_on_last_close(&self) -> bool {
        self.dashboard_on_last_close
    }

    pub(crate) const fn set_dashboard_on_last_close(&mut self, on: bool) {
        self.dashboard_on_last_close = on;
    }

    pub(crate) const fn tab_width(&self) -> usize {
        self.tab_width
    }

    pub(crate) fn theme_name(&self) -> &str {
        &self.theme_name
    }

    pub(crate) fn set_theme_name(&mut self, name: String) {
        self.theme_name = name;
    }

    pub(crate) fn theme_names(&self) -> &[String] {
        &self.theme_names
    }

    pub(crate) fn set_theme_names(&mut self, names: Vec<String>) {
        self.theme_names = names;
    }
}
