//! What a runtime picked in this machine's file panel stands for: the desktop app of an
//! Agent bundles its CLI, which is the executable meant. Only for the local Host, whose
//! files these are; the Host's own detection keeps its own list of the same bundles.

use meerkat_protocol::view::Provider;
use std::path::{Path, PathBuf};

/// The CLIs macOS desktop apps bundle, relative to the folder holding the app.
fn bundled(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Codex => &[
            "Codex.app/Contents/Resources/codex",
            "Codex.app/Contents/Resources/codex-cli/bin/codex",
            "ChatGPT.app/Contents/Resources/codex-cli/bin/codex",
            "ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
        ],
        Provider::Antigravity => &[],
        Provider::Claude => &[
            "Claude.app/Contents/Resources/claude",
            "Claude.app/Contents/Resources/claude-code/claude",
            "Claude.app/Contents/Resources/claude-code/bin/claude",
        ],
    }
}

/// The `provider` CLI bundled in the desktop app at `app`, wherever the app is, when the
/// app itself was picked as the executable.
pub(crate) fn bundled_executable(provider: Provider, app: &Path) -> Option<PathBuf> {
    let (root, name) = (app.parent()?, app.file_name()?);
    bundled(provider)
        .iter()
        .filter(|relative| Path::new(relative).starts_with(name))
        .map(|relative| root.join(relative))
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    #[test]
    fn a_picked_desktop_app_stands_for_its_bundled_cli_anywhere() {
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join("Downloads/ChatGPT.app");
        assert_eq!(bundled_executable(Provider::Codex, &app), None);
        let nested = app.join("Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex");
        file(&nested);
        assert_eq!(bundled_executable(Provider::Codex, &app), Some(nested));
        let first = app.join("Contents/Resources/codex-cli/bin/codex");
        file(&first);
        assert_eq!(bundled_executable(Provider::Codex, &app), Some(first));
        // Only the provider's own app, and only an app folder by its name.
        assert_eq!(bundled_executable(Provider::Claude, &app), None);
        let renamed = d.path().join("Downloads/ChatGPT copy.app");
        std::fs::rename(&app, &renamed).unwrap();
        assert_eq!(bundled_executable(Provider::Codex, &renamed), None);
        // A file that is not an app is the executable itself.
        assert_eq!(
            bundled_executable(Provider::Codex, &d.path().join("codex")),
            None
        );
    }
}
