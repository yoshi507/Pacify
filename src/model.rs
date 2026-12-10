//! Data model shared by every package-manager adapter.
//! Mirrors `pacify/model.py` from the Python version.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Package {
    pub manager: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub installed: bool,
    pub download_url: Option<String>,
    pub source: Option<String>,
    pub icon_url: Option<String>,
    pub screenshots: Vec<String>,
    pub reviews: Vec<String>,
    pub homepage: Option<String>,
    pub license: Option<String>,
}

impl Package {
    pub fn new(manager: &str, name: impl Into<String>) -> Self {
        Self {
            manager: manager.to_string(),
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }

    pub fn installed(mut self, installed: bool) -> Self {
        self.installed = installed;
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Update {
    pub manager: String,
    pub name: String,
    pub current_version: String,
    pub new_version: String,
}

impl Update {
    pub fn new(
        manager: &str,
        name: impl Into<String>,
        current_version: impl Into<String>,
        new_version: impl Into<String>,
    ) -> Self {
        Self {
            manager: manager.to_string(),
            name: name.into(),
            current_version: current_version.into(),
            new_version: new_version.into(),
        }
    }
}
