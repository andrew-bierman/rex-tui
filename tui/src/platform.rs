use std::process::{Child, Command, Stdio};

pub(crate) const LINKS_SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos"));

const LINK_OPENER_PROGRAM: &str = if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

#[derive(Default)]
pub(crate) struct LinkOpener(Vec<Child>);

impl LinkOpener {
    pub(crate) fn reap(&mut self) -> bool {
        let mut failed = false;
        self.0.retain_mut(|child| match child.try_wait() {
            Ok(None) => true,
            Ok(Some(status)) if status.success() => false,
            _ => {
                failed = true;
                false
            }
        });
        failed
    }

    pub(crate) fn open(&mut self, uri: &str) -> Result<(), &'static str> {
        if !LINKS_SUPPORTED || !crate::pane_links::web_url(uri) {
            return Err("Only HTTP and HTTPS pane links can be opened on Linux and macOS");
        }
        self.reap();
        if self.0.len() == 4 {
            return Err("The desktop link opener is busy");
        }
        let child = Command::new(LINK_OPENER_PROGRAM)
            .arg(uri)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Could not start the desktop link opener")?;
        self.0.push(child);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_supported_matches_unix_desktop_targets() {
        assert_eq!(
            LINKS_SUPPORTED,
            cfg!(any(target_os = "linux", target_os = "macos"))
        );
    }

    #[test]
    fn link_opener_rejects_non_http_schemes_and_reaps_cleanly() {
        let mut opener = LinkOpener::default();
        assert!(!opener.reap());
        for bad in [
            "file:///etc/passwd",
            "ftp://example.com/file",
            "javascript:alert(1)",
            "https://",
            "",
        ] {
            assert!(opener.open(bad).is_err(), "expected rejection for {bad:?}");
        }
        assert!(!opener.reap());
    }
}
