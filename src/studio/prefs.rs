//! Preferences, stored where earlier versions of Studio kept them.
use std::path::{Path, PathBuf};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

const KEY: &str = r"Software\CleanPDF\Studio";
pub const QUICK: [&str; 5] = ["Open", "Save as", "Undo", "Redo", "Find"];
pub const QUICK_LIMIT: usize = 8;
const RECENT: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Density {
    Compact,
    Standard,
    Large,
}
impl Density {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::Large];
    pub fn name(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Standard => "Standard",
            Self::Large => "Large",
        }
    }
    pub fn icon(self) -> f32 {
        match self {
            Self::Compact => 16.,
            Self::Standard => 19.,
            Self::Large => 23.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    Watermark,
    Edit,
    Repeats,
    Layers,
    Pages,
    Review,
    Files,
}
impl Tab {
    pub const ALL: [Self; 7] = [
        Self::Watermark,
        Self::Edit,
        Self::Repeats,
        Self::Layers,
        Self::Pages,
        Self::Review,
        Self::Files,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Watermark => "Watermark",
            Self::Edit => "Edit",
            Self::Repeats => "Repeats",
            Self::Layers => "Layers",
            Self::Pages => "Pages",
            Self::Review => "Review",
            Self::Files => "Files",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Panel {
    /// Shown when two or more files are open.
    Auto,
    Show,
    Hide,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub dark: bool,
    pub density: Density,
    pub start: Tab,
    pub quick: Vec<String>,
    pub recent: Vec<PathBuf>,
    pub folder: PathBuf,
    pub panel: Panel,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            dark: false,
            density: Density::Standard,
            start: Tab::Watermark,
            quick: QUICK.map(String::from).to_vec(),
            recent: Vec::new(),
            folder: std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_default(),
            panel: Panel::Auto,
        }
    }
}

fn strings(json: &str) -> Option<Vec<String>> {
    serde_json::from_str(json).ok()
}

impl Prefs {
    pub fn load() -> Self {
        let mut p = Self::default();
        let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(KEY) else {
            return p;
        };
        let get = |name: &str| key.get_value::<String, _>(name).ok();
        p.dark = get("theme").as_deref() == Some("Dark");
        if let Some(v) = get("density") {
            p.density = Density::ALL
                .into_iter()
                .find(|d| d.name() == v)
                .unwrap_or(p.density);
        }
        if let Some(v) = get("start") {
            p.start = Tab::ALL
                .into_iter()
                .find(|t| t.name() == v)
                .unwrap_or(p.start);
        }
        if let Some(mut quick) = get("quick").as_deref().and_then(strings) {
            quick.truncate(QUICK_LIMIT);
            p.quick = quick;
        }
        if let Some(recent) = get("recent").as_deref().and_then(strings) {
            p.recent = recent.into_iter().map(PathBuf::from).collect();
        }
        if let Some(folder) = get("folder") {
            p.folder = folder.into();
        }
        p.panel = match get("documentsPanel").as_deref() {
            Some("show") => Panel::Show,
            Some("hide") => Panel::Hide,
            _ => Panel::Auto,
        };
        p
    }

    pub fn save(&self) -> std::io::Result<()> {
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(KEY)?;
        let recent: Vec<_> = self.recent.iter().map(|p| p.to_string_lossy()).collect();
        let panel = match self.panel {
            Panel::Auto => "auto",
            Panel::Show => "show",
            Panel::Hide => "hide",
        };
        for (name, value) in [
            ("theme", if self.dark { "Dark" } else { "Light" }.to_owned()),
            ("density", self.density.name().into()),
            ("start", self.start.name().into()),
            ("quick", serde_json::to_string(&self.quick)?),
            ("recent", serde_json::to_string(&recent)?),
            ("folder", self.folder.to_string_lossy().into_owned()),
            ("documentsPanel", panel.into()),
        ] {
            key.set_value(name, &value)?;
        }
        Ok(())
    }

    pub fn remember(&mut self, path: &Path) {
        if let Some(folder) = path.parent() {
            self.folder = folder.to_owned();
        }
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_owned());
        self.recent.truncate(RECENT);
    }
}
