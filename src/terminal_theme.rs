//! Terminal colour themes this client can declare, from built-in palettes and Ghostty files.
//!
//! A theme reaches the terminal only through the server (`terminal.set_theme`), which applies
//! the owner's declaration and sends it back on the block's stream; the client never recolours
//! output itself. Ghostty's cursor-text and selection colours have no protocol field and are
//! drawn locally.
//!
//! A Ghostty theme file is `key = value` lines; `#` starts a comment and later lines win. The
//! keys read are `background`, `foreground`, `cursor-color`, `cursor-text`,
//! `selection-background` and `selection-foreground`, each `#rrggbb`, `rrggbb` or `#rgb`
//! (optionally quoted), and `palette = N=#rrggbb` with N from 0 to 255. Other keys, X11 colour
//! names and special values such as `cell-foreground` are ignored.
use crate::settings::{ChromeTheme, TerminalThemeChoice};
use anyhow::{Result, bail, ensure};
use rexrs::api::terminal::SetTheme;
use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// Midnight's background: the navy the Midnight chrome is drawn in.
pub const MIDNIGHT_BACKGROUND: u32 = 0x001528;

const GRUVBOX_DARK: [u32; 16] = [
    0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984, 0x928374,
    0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
];

/// A theme's colours; a colour left out is Rex's built-in one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerminalTheme {
    pub background: Option<u32>,
    pub foreground: Option<u32>,
    pub cursor: Option<u32>,
    pub cursor_text: Option<u32>,
    pub selection_background: Option<u32>,
    pub selection_foreground: Option<u32>,
    /// Changes to the 256-colour palette, by index.
    pub palette: Vec<(u8, u32)>,
    /// `dark` or `light` when the theme says so; otherwise the server judges its background.
    pub scheme: Option<&'static str>,
}

/// A terminal theme that ships with the client.
pub struct Builtin {
    /// Its id in the `terminal_theme` setting, after [`BUILTIN_PREFIX`].
    pub id: &'static str,
    pub name: &'static str,
    pub theme: fn() -> TerminalTheme,
}

/// Built-in theme ids carry this prefix; Ghostty theme names never contain a slash.
pub const BUILTIN_PREFIX: &str = "rex/";

pub const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "midnight",
        name: "Midnight",
        theme: TerminalTheme::midnight,
    },
    Builtin {
        id: "rose-pine",
        name: "Rosé Pine",
        theme: TerminalTheme::rose_pine,
    },
    Builtin {
        id: "rose-pine-moon",
        name: "Rosé Pine Moon",
        theme: TerminalTheme::rose_pine_moon,
    },
    Builtin {
        id: "gruvbox-dark",
        name: "Gruvbox Dark",
        theme: TerminalTheme::gruvbox_dark,
    },
    Builtin {
        id: "catppuccin-latte",
        name: "Catppuccin Latte",
        theme: TerminalTheme::catppuccin_latte,
    },
    Builtin {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        theme: TerminalTheme::catppuccin_mocha,
    },
];

/// The built-in theme a `named:` id refers to, if it names one.
pub fn builtin(id: &str) -> Option<&'static Builtin> {
    let id = id.strip_prefix(BUILTIN_PREFIX)?;
    BUILTINS.iter().find(|b| b.id == id)
}

/// The built-in theme paired with `chrome`: its background is the chrome's ground.
pub fn paired(chrome: ChromeTheme) -> &'static Builtin {
    let id = match chrome {
        ChromeTheme::Midnight => "rex/midnight",
        ChromeTheme::RosePine => "rex/rose-pine",
        ChromeTheme::RosePineMoon => "rex/rose-pine-moon",
        ChromeTheme::GruvboxDark => "rex/gruvbox-dark",
    };
    builtin(id).expect("every chrome palette has a paired theme")
}

impl TerminalTheme {
    /// Midnight's own: the chrome's navy behind Rex's default text, dark.
    pub fn midnight() -> Self {
        Self {
            background: Some(MIDNIGHT_BACKGROUND),
            scheme: Some("dark"),
            ..Self::default()
        }
    }

    /// Rosé Pine, as its Ghostty theme draws it.
    pub fn rose_pine() -> Self {
        Self::full(
            0x191724,
            [0xe0def4, 0xe0def4, 0x191724, 0x403d52, 0xe0def4],
            [
                0x26233a, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
                0x6e6a86, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
            ],
        )
    }

    /// Rosé Pine Moon, as its Ghostty theme draws it.
    pub fn rose_pine_moon() -> Self {
        Self::full(
            0x232136,
            [0xe0def4, 0xe0def4, 0x232136, 0x44415a, 0xe0def4],
            [
                0x393552, 0xeb6f92, 0x3e8fb0, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xea9a97, 0xe0def4,
                0x6e6a86, 0xeb6f92, 0x3e8fb0, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xea9a97, 0xe0def4,
            ],
        )
    }

    /// Gruvbox Dark's background, text, cursor and palette; selection stays the chrome's.
    pub fn gruvbox_dark() -> Self {
        Self {
            background: Some(0x282828),
            foreground: Some(0xebdbb2),
            cursor: Some(0xebdbb2),
            palette: (0..).zip(GRUVBOX_DARK).collect(),
            scheme: Some("dark"),
            ..Self::default()
        }
    }

    fn catppuccin_latte() -> Self {
        Self::bundled(
            "Catppuccin Latte",
            include_str!("../resources/themes/catppuccin-latte.conf"),
            "light",
        )
    }

    fn catppuccin_mocha() -> Self {
        Self::bundled(
            "Catppuccin Mocha",
            include_str!("../resources/themes/catppuccin-mocha.conf"),
            "dark",
        )
    }

    fn bundled(name: &str, text: &str, scheme: &'static str) -> Self {
        let mut theme = Self::parse(name, text).expect("bundled theme has valid colours");
        theme.scheme = Some(scheme);
        theme
    }

    /// A dark theme with every colour: foreground, cursor, cursor text, selection background
    /// and selection foreground, then palette colours 0–15.
    fn full(
        background: u32,
        [fg, cursor, cursor_text, sel_bg, sel_fg]: [u32; 5],
        palette: [u32; 16],
    ) -> Self {
        Self {
            background: Some(background),
            foreground: Some(fg),
            cursor: Some(cursor),
            cursor_text: Some(cursor_text),
            selection_background: Some(sel_bg),
            selection_foreground: Some(sel_fg),
            palette: (0..).zip(palette).collect(),
            scheme: Some("dark"),
        }
    }

    /// A Ghostty theme file's colours, starting from none: a colour the file doesn't set
    /// stays Rex's built-in one.
    pub fn parse(name: &str, text: &str) -> Result<Self> {
        let mut theme = Self::default();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(value);
            let slot = match key.trim() {
                "palette" => {
                    if let Some((index, color)) = value.split_once('=')
                        && let (Ok(index), Some(color)) =
                            (index.trim().parse::<u8>(), parse_hex(color.trim()))
                    {
                        theme.palette.retain(|&(i, _)| i != index);
                        theme.palette.push((index, color));
                    }
                    continue;
                }
                "background" => &mut theme.background,
                "foreground" => &mut theme.foreground,
                "cursor-color" => &mut theme.cursor,
                "cursor-text" => &mut theme.cursor_text,
                "selection-background" => &mut theme.selection_background,
                "selection-foreground" => &mut theme.selection_foreground,
                _ => continue,
            };
            if let Some(color) = parse_hex(value) {
                *slot = Some(color);
            }
        }
        ensure!(
            theme != Self::default(),
            "“{name}” has no supported colours"
        );
        theme.palette.sort_unstable_by_key(|&(i, _)| i);
        Ok(theme)
    }

    /// The `terminal.set_theme` arguments. A theme with no colours declares Rex's built-in
    /// ones.
    pub fn args(&self) -> SetTheme {
        let mut set = SetTheme::new();
        if let Some(color) = self.background {
            set = set.background(hex(color));
        }
        if let Some(color) = self.foreground {
            set = set.foreground(hex(color));
        }
        if let Some(color) = self.cursor {
            set = set.cursor(hex(color));
        }
        if !self.palette.is_empty() {
            set = set.palette(
                self.palette
                    .iter()
                    .map(|&(i, color)| format!("{i}={}", hex(color))),
            );
        }
        if let Some(scheme) = self.scheme {
            set = set.scheme(scheme);
        }
        set
    }
}

/// Projected colours for a swatch. These defaults never enter `TerminalTheme::args`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePreview {
    pub background: u32,
    pub foreground: u32,
    pub selection_background: u32,
    pub selection_foreground: u32,
    pub cursor: u32,
    pub cursor_text: u32,
    pub ansi: [u32; 8],
    pub representative: bool,
}

impl ThemePreview {
    pub fn new(
        theme: Option<&TerminalTheme>,
        background: u32,
        foreground: u32,
        selection: u32,
    ) -> Self {
        static ANSI: OnceLock<[u32; 8]> = OnceLock::new();
        let mut ansi = *ANSI.get_or_init(|| {
            let default = ghostty_vt::style::Palette::default();
            std::array::from_fn(|i| crate::terminal::rgb(default.0[i]))
        });
        let representative = theme.is_none();
        let empty = TerminalTheme::default();
        let theme = theme.unwrap_or(&empty);
        for &(index, color) in &theme.palette {
            if let Some(slot) = ansi.get_mut(usize::from(index)) {
                *slot = color;
            }
        }
        let background = theme.background.unwrap_or(background);
        let foreground = theme
            .foreground
            .unwrap_or_else(|| preview_ink(background, foreground));
        let cursor = theme
            .cursor
            .unwrap_or_else(|| preview_ink(background, foreground));
        let selection_background = theme.selection_background.unwrap_or(selection);
        Self {
            background,
            foreground,
            selection_background,
            selection_foreground: theme
                .selection_foreground
                .unwrap_or_else(|| preview_ink(selection_background, foreground)),
            cursor,
            cursor_text: theme
                .cursor_text
                .unwrap_or_else(|| preview_ink(cursor, background)),
            ansi,
            representative,
        }
    }

    pub fn dots(self) -> [u32; 4] {
        let [a, b, c, d, ..] = self.ansi;
        [a, b, c, d]
    }
}

/// Retain the preferred default ink when it meets a 4.5:1 contrast ratio.
fn preview_ink(background: u32, preferred: u32) -> u32 {
    let luminance = |color: u32| {
        let linear = |shift: u32| {
            let channel = f64::from((color >> shift) & 0xff) / 255.;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
    };
    let (bg, ink) = (luminance(background) + 0.05, luminance(preferred) + 0.05);
    if bg.max(ink) / bg.min(ink) >= 4.5 {
        preferred
    } else if bg >= 0.225 {
        0x000000
    } else {
        0xffffff
    }
}

/// Whether a colour reads as light: perceived brightness above half.
pub fn is_light(color: u32) -> bool {
    let (r, g, b) = ((color >> 16) & 0xff, (color >> 8) & 0xff, color & 0xff);
    (299 * r + 587 * g + 114 * b) / 1000 > 128
}

/// Where Ghostty themes are found, in Ghostty's order: the user's own, then Ghostty's.
#[derive(Clone)]
pub struct ThemeDirs {
    pub user: Option<PathBuf>,
    pub system: Vec<PathBuf>,
}

impl ThemeDirs {
    /// `$XDG_CONFIG_HOME/ghostty/themes` (default `~/.config`), then
    /// `$GHOSTTY_RESOURCES_DIR/themes`, then `ghostty/themes` under each `$XDG_DATA_DIRS`.
    pub fn from_env() -> Self {
        let mut dirs = Self::from_vars(|key| std::env::var_os(key));
        // Last: an explicit `GHOSTTY_RESOURCES_DIR` and the data folders come first.
        dirs.system
            .extend(crate::platform::dirs::ghostty_app_themes());
        dirs
    }

    fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Self {
        let var = |key: &str| var(key).filter(|v| !v.is_empty());
        let user = var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|config| config.join("ghostty/themes"));
        let mut system: Vec<PathBuf> = var("GHOSTTY_RESOURCES_DIR")
            .map(|dir| PathBuf::from(dir).join("themes"))
            .into_iter()
            .collect();
        let data = var("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        system.extend(
            std::env::split_paths(&data)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join("ghostty/themes")),
        );
        Self { user, system }
    }

    fn all(&self) -> impl Iterator<Item = (&Path, ThemeSource)> {
        let user = self
            .user
            .iter()
            .map(|dir| (dir.as_path(), ThemeSource::Custom));
        user.chain(
            self.system
                .iter()
                .map(|dir| (dir.as_path(), ThemeSource::Ghostty)),
        )
    }

    /// First usable file per exact name, sorted by source and case-insensitive name.
    pub fn list(&self) -> Vec<ThemeInfo> {
        let mut seen = HashSet::new();
        let mut themes = Vec::new();
        for (dir, source) in self.all() {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if seen.contains(&name) {
                    continue;
                }
                if let Some(theme) = read_candidate(&name, &entry.path()) {
                    seen.insert(name.clone());
                    let choice = TerminalThemeChoice::Named(name.clone());
                    themes.push(ThemeInfo::new(choice, name, source, Some(theme)));
                }
            }
        }
        themes.sort_unstable_by(|a, b| {
            (&a.source, &a.search_name, &a.name).cmp(&(&b.source, &b.search_name, &b.name))
        });
        themes
    }

    /// Ghostty's theme by exact file name, from the first directory with a usable palette.
    pub fn load(&self, name: &str) -> Result<TerminalTheme> {
        ensure!(valid_name(name), "“{name}” is not a theme name");
        for (dir, _) in self.all() {
            if let Ok(entries) = std::fs::read_dir(dir)
                && let Some(entry) = entries.flatten().find(|entry| entry.file_name() == name)
                && let Some(theme) = read_candidate(name, &entry.path())
            {
                return Ok(theme);
            }
        }
        bail!("Theme “{name}” has no readable palette")
    }

    /// The theme a setting declares under `chrome`: none for Follow server, no colours for
    /// Rex's defaults.
    pub fn resolve(
        &self,
        choice: &TerminalThemeChoice,
        chrome: ChromeTheme,
    ) -> Result<Option<TerminalTheme>> {
        Ok(match choice {
            TerminalThemeChoice::FollowServer => None,
            TerminalThemeChoice::RexDefault => Some(TerminalTheme::default()),
            TerminalThemeChoice::FollowChrome => Some((paired(chrome).theme)()),
            TerminalThemeChoice::Named(id) => Some(match builtin(id) {
                Some(builtin) => (builtin.theme)(),
                None => self.load(id)?,
            }),
        })
    }

    /// Resolve the row that was shown. A changed local palette needs another explicit choice.
    pub fn recheck(
        &self,
        preview: &ThemeInfo,
        chrome: ChromeTheme,
    ) -> Result<Option<TerminalTheme>> {
        let resolved = self.resolve(&preview.choice, chrome)?;
        if matches!(preview.source, ThemeSource::Custom | ThemeSource::Ghostty) {
            ensure!(
                resolved == preview.theme,
                "Theme “{}” changed on disk. Choose again.",
                preview.name
            );
        }
        Ok(resolved)
    }
}

fn read_candidate(name: &str, path: &Path) -> Option<TerminalTheme> {
    if !valid_name(name) || !path.metadata().ok()?.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    TerminalTheme::parse(name, &text).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThemeSource {
    Default,
    Builtin,
    Custom,
    Ghostty,
}

impl ThemeSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Builtin => "Built-in",
            Self::Custom => "Custom",
            Self::Ghostty => "Ghostty",
        }
    }
}

/// One theme the picker offers.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeInfo {
    pub choice: TerminalThemeChoice,
    pub name: String,
    pub source: ThemeSource,
    /// Follow chrome resolves against the current chrome when displayed or committed.
    pub theme: Option<TerminalTheme>,
    search_name: String,
}

impl ThemeInfo {
    fn new(
        choice: TerminalThemeChoice,
        name: impl Into<String>,
        source: ThemeSource,
        theme: Option<TerminalTheme>,
    ) -> Self {
        let name = name.into();
        let search_name = name.to_lowercase();
        Self {
            choice,
            name,
            source,
            theme,
            search_name,
        }
    }

    pub fn matches(&self, lower: &str) -> bool {
        self.search_name.contains(lower)
    }
}

/// The same ordered choices are available to every theme picker.
#[derive(Debug)]
pub struct ThemeCatalog {
    bundled: Vec<ThemeInfo>,
    local: Vec<ThemeInfo>,
}

impl Default for ThemeCatalog {
    fn default() -> Self {
        use TerminalThemeChoice::{FollowChrome, FollowServer, Named, RexDefault};
        use ThemeSource::{Builtin, Default};
        let mut bundled = vec![
            ThemeInfo::new(FollowServer, "Follow server", Default, None),
            ThemeInfo::new(
                RexDefault,
                "Rex default colours",
                Default,
                Some(TerminalTheme::default()),
            ),
            ThemeInfo::new(FollowChrome, "Follow chrome", Default, None),
        ];
        bundled.extend(BUILTINS.iter().map(|b| {
            let choice = Named(format!("{BUILTIN_PREFIX}{}", b.id));
            ThemeInfo::new(choice, b.name, Builtin, Some((b.theme)()))
        }));
        Self {
            bundled,
            local: Vec::new(),
        }
    }
}

impl ThemeCatalog {
    pub fn entries(&self) -> impl Iterator<Item = &ThemeInfo> {
        self.bundled.iter().chain(&self.local)
    }

    pub fn get(&self, index: usize) -> Option<&ThemeInfo> {
        self.bundled
            .get(index)
            .or_else(|| self.local.get(index.checked_sub(self.bundled.len())?))
    }

    pub fn replace_local(&mut self, local: Vec<ThemeInfo>) {
        self.local = local;
    }
}

/// A file name in a theme directory: never a path that leaves it.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\'])
}

fn parse_hex(value: &str) -> Option<u32> {
    let digits = value.strip_prefix('#').unwrap_or(value);
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        6 => u32::from_str_radix(digits, 16).ok(),
        3 => {
            let short = u32::from_str_radix(digits, 16).ok()?;
            let (r, g, b) = ((short >> 8) & 0xf, (short >> 4) & 0xf, short & 0xf);
            Some(((r * 0x11) << 16) | ((g * 0x11) << 8) | (b * 0x11))
        }
        _ => None,
    }
}

fn hex(color: u32) -> String {
    format!("#{color:06x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MOCHA: &str = "\
palette = 0=#45475a
palette = 1=#f38ba8
palette = 15=#a6adc8
background = #1e1e2e
foreground = #cdd6f4
cursor-color = #f5e0dc
cursor-text = #1e1e2e
selection-background = #f5e0dc
selection-foreground = #1e1e2e
";

    fn args(theme: &TerminalTheme) -> serde_json::Value {
        serde_json::to_value(theme.args()).unwrap()
    }

    #[test]
    fn midnight_declares_the_navy_and_dark() {
        assert_eq!(
            args(&TerminalTheme::midnight()),
            json!({"background":"#001528","scheme":"dark"})
        );
        assert_eq!(
            args(&TerminalTheme::default()),
            json!({}),
            "Rex's own colours"
        );
    }

    #[test]
    fn a_ghostty_theme_becomes_set_theme_arguments() {
        let theme = TerminalTheme::parse("Catppuccin Mocha", MOCHA).unwrap();
        assert_eq!(
            args(&theme),
            json!({
                "background":"#1e1e2e",
                "foreground":"#cdd6f4",
                "cursor":"#f5e0dc",
                "palette":["0=#45475a","1=#f38ba8","15=#a6adc8"],
            })
        );
        assert_eq!(theme.cursor_text, Some(0x1e1e2e));
        assert_eq!(
            (theme.selection_background, theme.selection_foreground),
            (Some(0xf5e0dc), Some(0x1e1e2e))
        );
    }

    #[test]
    fn ghostty_themes_never_start_from_a_builtin_theme() {
        let plain = TerminalTheme::parse("plain", "palette = 2=#00ff00\n").unwrap();
        assert_eq!(plain.background, None);
        assert_eq!(plain.scheme, None);
        assert_eq!(args(&plain), json!({"palette":["2=#00ff00"]}));
    }

    #[test]
    fn parsing_follows_ghostty_config_rules() {
        let theme = TerminalTheme::parse(
            "t",
            "# a comment\nbackground= #171219\nforeground = \"eee4ff\"\nfont-size = 13\n\
             palette = 3=#abc\npalette = 3=#010203\npalette = 300=#ffffff\npalette = 4=red\n\
             cursor-color = cell-foreground\n",
        )
        .unwrap();
        assert_eq!(theme.background, Some(0x171219));
        assert_eq!(theme.foreground, Some(0xeee4ff));
        assert_eq!(theme.palette, [(3, 0x010203)], "later lines win");
        assert_eq!(theme.cursor, None, "unreadable colours keep the default");
        assert!(TerminalTheme::parse("x", "font-size = 13\n").is_err());
        assert!(TerminalTheme::parse("x", "foreground = red\npalette = 256=#abc").is_err());
        assert_eq!(parse_hex("#abc"), Some(0xaabbcc));
    }

    #[test]
    fn a_users_theme_overrides_ghosttys_and_names_never_leave_the_directory() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (user, system) = (root.join("user"), root.join("system"));
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        std::fs::write(user.join("Shared"), "background = #ffffff\n").unwrap();
        std::fs::write(system.join("Shared"), "background = #000000\n").unwrap();
        std::fs::write(system.join("only system"), "background = #101010\n").unwrap();
        std::fs::write(system.join("broken"), "font-size = 13\n").unwrap();
        std::fs::write(root.join("outside"), "background = #123456\n").unwrap();
        let dirs = ThemeDirs {
            user: Some(user.clone()),
            system: vec![system.clone(), root.join("missing")],
        };

        assert_eq!(dirs.load("Shared").unwrap().background, Some(0xffffff));
        let list = dirs.list();
        let by_source: Vec<_> = list
            .iter()
            .map(|row| (row.name.as_str(), row.source))
            .collect();
        assert_eq!(
            by_source,
            [
                ("Shared", ThemeSource::Custom),
                ("only system", ThemeSource::Ghostty)
            ]
        );
        assert!(dirs.load("../outside").is_err());
        assert!(dirs.load("missing").is_err());
        let named = |id: &str| TerminalThemeChoice::Named(id.into());
        let dirs = |choice: &TerminalThemeChoice| dirs.resolve(choice, ChromeTheme::Midnight);
        assert_eq!(
            dirs(&named("rex/midnight")).unwrap(),
            Some(TerminalTheme::midnight())
        );
        assert!(
            dirs(&named("rex/missing")).is_err(),
            "not a built-in, and not a file name either"
        );
        assert_eq!(
            dirs(&named("Shared")).unwrap().unwrap().background,
            Some(0xffffff)
        );
        assert_eq!(dirs(&TerminalThemeChoice::FollowServer).unwrap(), None);
        assert_eq!(
            dirs(&TerminalThemeChoice::RexDefault).unwrap(),
            Some(TerminalTheme::default())
        );
    }

    #[test]
    fn scan_and_commit_use_the_first_usable_exact_name_in_source_order() {
        let folder = tempfile::tempdir().unwrap();
        let user = folder.path().join("user");
        let system = folder.path().join("system");
        let extra = folder.path().join("extra");
        for dir in [&user, &system, &extra] {
            std::fs::create_dir(dir).unwrap();
        }
        std::fs::write(user.join("shared"), [0xff]).unwrap();
        std::fs::write(user.join("Paper"), "palette = 256=#123").unwrap();
        std::fs::create_dir(user.join("ANSI only")).unwrap();
        std::fs::write(user.join("zebra"), "selection-foreground = #abcdef").unwrap();
        std::fs::write(system.join("Shared"), "background = #fefefe").unwrap();
        std::fs::write(system.join("Paper"), "foreground = #123456").unwrap();
        std::fs::write(system.join("ANSI only"), "palette = 5=#234").unwrap();
        std::fs::write(extra.join("shared"), "background = #222222").unwrap();
        let dirs = ThemeDirs {
            user: Some(user.clone()),
            system: vec![system, extra],
        };

        let found = dirs.list();
        let names: Vec<_> = found.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["zebra", "ANSI only", "Paper", "Shared", "shared"]);
        for row in &found {
            assert_eq!(dirs.load(&row.name).ok().as_ref(), row.theme.as_ref());
            assert!(dirs.recheck(row, ChromeTheme::Midnight).is_ok());
            assert!(row.matches(&row.name.to_lowercase()));
        }
        assert!(dirs.load("SHARED").is_err());
        assert_eq!(dirs.load("ANSI only").unwrap().palette, [(5, 0x223344)]);

        // The now-valid higher-priority candidate changes the chosen palette.
        std::fs::write(user.join("Paper"), "foreground = #000000").unwrap();
        let paper = found.iter().find(|row| row.name == "Paper").unwrap();
        let error = dirs.recheck(paper, ChromeTheme::Midnight).unwrap_err();
        assert!(error.to_string().contains("changed on disk"));
    }

    #[test]
    fn preview_fills_sparse_channels_without_changing_the_declaration() {
        let theme = TerminalTheme::parse(
            "partial",
            "background = #ffffff\nselection-background = #000000\npalette = 1=#aabbcc",
        )
        .unwrap();
        let preview = ThemePreview::new(Some(&theme), 0x171719, 0xeeeeee, 0x223344);
        let ansi = ghostty_vt::style::Palette::default();
        let default_ansi = |i: usize| crate::terminal::rgb(ansi.0[i]);
        assert_eq!(
            preview.dots(),
            [default_ansi(0), 0xaabbcc, default_ansi(2), default_ansi(3)]
        );
        assert_eq!(preview.ansi[7], default_ansi(7));
        assert_eq!((preview.background, preview.foreground), (0xffffff, 0));
        assert_eq!(
            (preview.selection_background, preview.selection_foreground),
            (0, 0xffffff)
        );
        assert_eq!((preview.cursor, preview.cursor_text), (0, 0xffffff));
        assert!(!preview.representative);
        assert!(ThemePreview::new(None, 0x171719, 0xeeeeee, 0x223344).representative);
        assert_eq!(
            args(&theme),
            json!({"background":"#ffffff","palette":["1=#aabbcc"]})
        );
    }

    #[test]
    fn builtins_include_the_curated_pair_with_explicit_schemes() {
        let dirs = ThemeDirs {
            user: None,
            system: Vec::new(),
        };
        let catalog = ThemeCatalog::default();
        let names: Vec<_> = catalog.entries().map(|row| row.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Follow server",
                "Rex default colours",
                "Follow chrome",
                "Midnight",
                "Rosé Pine",
                "Rosé Pine Moon",
                "Gruvbox Dark",
                "Catppuccin Latte",
                "Catppuccin Mocha",
            ]
        );
        for (id, scheme, background, selection) in [
            ("rex/catppuccin-latte", "light", 0xeff1f5, 0xd8dae1),
            ("rex/catppuccin-mocha", "dark", 0x1e1e2e, 0x353749),
        ] {
            let choice = TerminalThemeChoice::Named(id.into());
            let row = catalog.entries().find(|row| row.choice == choice).unwrap();
            assert_eq!(row.source, ThemeSource::Builtin);
            assert!(row.matches("catppuccin"));
            let theme = dirs
                .resolve(&choice, ChromeTheme::Midnight)
                .unwrap()
                .unwrap();
            assert_eq!(row.theme.as_ref(), Some(&theme));
            assert_eq!(theme.scheme, Some(scheme));
            assert_eq!(theme.background, Some(background));
            assert_eq!(theme.selection_background, Some(selection));
            assert_eq!(theme.palette.len(), 16);
        }
    }

    #[test]
    fn follow_chrome_declares_the_palettes_paired_theme() {
        let dirs = ThemeDirs {
            user: None,
            system: vec![],
        };
        for chrome in ChromeTheme::ALL {
            let builtin = paired(chrome);
            assert_eq!(builtin.name, chrome.name());
            let theme = dirs
                .resolve(&TerminalThemeChoice::FollowChrome, chrome)
                .unwrap()
                .unwrap();
            assert_eq!(theme, (builtin.theme)());
            assert_eq!(
                dirs.resolve(
                    &TerminalThemeChoice::Named(format!("{BUILTIN_PREFIX}{}", builtin.id)),
                    ChromeTheme::Midnight
                )
                .unwrap(),
                Some(theme.clone()),
                "a paired theme can be named under any chrome"
            );
            assert_eq!(args(&theme)["scheme"], "dark");
        }
        assert_eq!(
            args(&TerminalTheme::rose_pine()),
            json!({
                "background":"#191724",
                "foreground":"#e0def4",
                "cursor":"#e0def4",
                "palette":[
                    "0=#26233a","1=#eb6f92","2=#31748f","3=#f6c177","4=#9ccfd8","5=#c4a7e7",
                    "6=#ebbcba","7=#e0def4","8=#6e6a86","9=#eb6f92","10=#31748f","11=#f6c177",
                    "12=#9ccfd8","13=#c4a7e7","14=#ebbcba","15=#e0def4",
                ],
                "scheme":"dark",
            })
        );
        let gruvbox = TerminalTheme::gruvbox_dark();
        assert_eq!(
            (
                gruvbox.background,
                gruvbox.foreground,
                gruvbox.palette.len()
            ),
            (Some(0x282828), Some(0xebdbb2), 16)
        );
        assert_eq!(gruvbox.selection_background, None, "the chrome's selection");
    }

    #[test]
    fn the_user_directory_follows_xdg_config_home() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let resources = root.path().join("resources");
        let data = root.path().join("share");
        let config = root.path().join("xdg");
        // Drive-qualified absolute paths and the host's path-list separator on Windows;
        // still include a relative entry to verify it is ignored on every platform.
        let data_dirs = std::env::join_paths([data.as_path(), Path::new("relative")]).unwrap();
        let env = |config: &Path| {
            let config = config.as_os_str().to_owned();
            let home = home.as_os_str().to_owned();
            let resources = resources.as_os_str().to_owned();
            let data_dirs = data_dirs.clone();
            move |key: &str| match key {
                "XDG_CONFIG_HOME" => Some(config.clone()),
                "HOME" => Some(home.clone()),
                "GHOSTTY_RESOURCES_DIR" => Some(resources.clone()),
                "XDG_DATA_DIRS" => Some(data_dirs.clone()),
                _ => None,
            }
        };
        let dirs = ThemeDirs::from_vars(env(&config));
        assert_eq!(dirs.user, Some(config.join("ghostty/themes")));
        assert_eq!(
            dirs.system,
            [resources.join("themes"), data.join("ghostty/themes")]
        );
        assert_eq!(
            ThemeDirs::from_vars(env(Path::new(""))).user,
            Some(home.join(".config/ghostty/themes")),
            "an empty XDG_CONFIG_HOME means ~/.config"
        );
    }
}
