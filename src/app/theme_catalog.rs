//! The on-demand catalogue shared by the terminal theme pickers.
use super::{
    panel::PanelKind,
    term::TermColors,
    theme::palette_of,
    themes_view::ThemeLibrary,
    workspace::{ThemeSlot, Workspace},
};
use rex_rune::{
    settings::TerminalThemeChoice,
    terminal_theme::{TerminalTheme, ThemeCatalog, ThemeInfo, ThemePreview, paired},
};
use rune::Tx;

#[derive(Default)]
pub struct ThemeScan {
    pub catalog: ThemeCatalog,
    pub(super) library: ThemeLibrary,
    generation: u64,
    pending: Option<u64>,
}

impl ThemeScan {
    pub(super) fn begin(&mut self, refresh: bool) -> Option<u64> {
        if self.pending.is_some() && !refresh {
            return None;
        }
        self.generation += 1;
        self.pending = Some(self.generation);
        self.catalog.replace_local(Vec::new());
        self.pending
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    fn complete(&mut self, generation: u64, local: Vec<ThemeInfo>) -> bool {
        if self.pending != Some(generation) {
            return false;
        }
        self.catalog.replace_local(local);
        self.pending = None;
        true
    }
}

impl Workspace {
    /// Call on opening a picker. An open that overlaps a scan uses its completion.
    /// Pass `refresh` after a stale choice to supersede even a pending scan.
    pub(super) fn scan_themes(&mut self, refresh: bool, tx: &mut Tx) {
        let Some(generation) = self.theme_scan.begin(refresh) else {
            return;
        };
        #[cfg(not(test))]
        {
            let dirs = self.theme_dirs.clone();
            let handle = self.handle.clone();
            if let Err(error) =
                std::thread::Builder::new()
                    .name("rex-themes".into())
                    .spawn(move || {
                        let local = dirs.list();
                        handle.update_if(move |s, tx| s.themes_scanned(generation, local, tx));
                    })
            {
                self.themes_scanned(generation, Vec::new(), tx);
                self.notify(format!("Could not scan terminal themes: {error}"));
            }
        }
        #[cfg(test)]
        self.themes_scanned(generation, self.theme_dirs.list(), tx);
    }

    pub(super) fn themes_scanned(
        &mut self,
        generation: u64,
        local: Vec<ThemeInfo>,
        tx: &mut Tx,
    ) -> bool {
        if !self.theme_scan.complete(generation, local) {
            return false;
        }
        match self.panel.as_ref().map(|p| &p.kind) {
            Some(PanelKind::Themes(_)) => self.restore_row_selection(),
            Some(PanelKind::ThemeLibrary(_)) => self.rebuild_theme_rows(false, tx),
            _ => {}
        }
        true
    }

    pub(super) fn compact_theme_slot(&self) -> ThemeSlot {
        if self.settings.light_theme.is_some() || self.settings.dark_theme.is_some() {
            self.active_theme_slot()
        } else {
            ThemeSlot::Default
        }
    }

    pub(super) fn open_compact_themes(&mut self, tx: &mut Tx) {
        let slot = self.compact_theme_slot();
        self.scan_themes(false, tx);
        let title = format!("Terminal theme · {}", slot.label());
        self.open_panel(
            PanelKind::Themes(slot),
            &title,
            &[("", "Filter themes…", "")],
        );
        let current = self.entries().iter().position(|entry| entry.current);
        self.select_row(current.unwrap_or(0));
        let panel = self.panel.as_mut().unwrap();
        panel.reveal = current.is_some();
        if current.is_none()
            && self.theme_scan.pending()
            && let Some(choice) = slot.choice(&self.settings)
        {
            // Enter must wait for the saved theme if the user hasn't moved the highlight.
            panel.row = Some((0, String::from(choice.clone())));
        }
    }

    pub(super) fn choose_theme(&mut self, slot: ThemeSlot, row: ThemeInfo, tx: &mut Tx) {
        let Some(PanelKind::Themes(target) | PanelKind::ThemeLibrary(target)) =
            self.panel.as_ref().map(|panel| &panel.kind)
        else {
            return;
        };
        if *target != slot {
            return;
        }
        match self.theme_dirs.recheck(&row, self.settings.chrome_theme) {
            Ok(theme) => {
                self.save_theme_slot(slot, Some(row.choice), theme);
                self.cancel_panel(tx);
            }
            Err(error) => {
                if let Some(panel) = &mut self.panel {
                    panel.error = Some(format!("{error} The list is refreshing."));
                }
                self.scan_themes(true, tx);
                self.rebuild_theme_rows(false, tx);
            }
        }
    }

    pub(super) fn theme_preview(&self, row: &ThemeInfo) -> ThemePreview {
        let chrome = self.settings.chrome_theme;
        let current;
        let theme = if row.choice == TerminalThemeChoice::FollowChrome {
            current = (paired(chrome).theme)();
            Some(&current)
        } else {
            row.theme.as_ref()
        };
        self.preview_theme_colors(theme)
    }

    pub(super) fn preview_theme_colors(&self, theme: Option<&TerminalTheme>) -> ThemePreview {
        let palette = palette_of(self.settings.chrome_theme);
        let defaults = TermColors::of(None, palette);
        ThemePreview::new(
            theme,
            defaults.background,
            palette.ink,
            defaults.selection_bg,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rex_rune::terminal_theme::{ThemeDirs, ThemeSource};

    #[test]
    fn theme_scan_reuses_pending_work_and_ignores_old_completions() {
        let root = tempfile::tempdir().unwrap();
        let dirs = ThemeDirs {
            user: Some(root.path().to_owned()),
            system: vec![],
        };
        std::fs::write(root.path().join("Old"), "foreground = #ffffff").unwrap();
        let mut scan = ThemeScan::default();
        let first = scan.begin(false).unwrap();
        assert!(scan.begin(false).is_none());
        assert!(
            scan.catalog
                .entries()
                .all(|row| row.source <= ThemeSource::Builtin)
        );
        let old = dirs.list();

        std::fs::remove_file(root.path().join("Old")).unwrap();
        std::fs::write(root.path().join("New"), "selection-foreground = #ffffff").unwrap();
        let refresh = scan.begin(true).unwrap();
        assert!(scan.complete(refresh, dirs.list()));
        assert!(!scan.complete(first, old));
        assert_eq!(scan.catalog.entries().last().unwrap().name, "New");

        let reopened = scan.begin(false).unwrap();
        assert_ne!(reopened, refresh);
        assert!(
            scan.catalog
                .entries()
                .all(|row| row.source <= ThemeSource::Builtin)
        );
        assert!(scan.complete(reopened, dirs.list()));
    }
}
