//! Native engines only: never execute npm shell shims during discovery.
use super::{Provider, SearchPaths, login_env};
use std::path::{Path, PathBuf};

fn versioned(root: &Path, executable: &str) -> Vec<PathBuf> {
    let mut entries: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            metadata
                .is_dir()
                .then(|| (metadata.modified().ok(), entry.path().join(executable)))
        })
        .collect();
    // Desktop version directory names can be hashes, not sortable versions.
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    entries.into_iter().map(|(_, path)| path).collect()
}

pub(super) fn extend(paths: &mut SearchPaths) {
    let local = login_env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let prefix = login_env::var_os("NPM_CONFIG_PREFIX").map(PathBuf::from);
    extend_at(paths, local.as_deref(), prefix.as_deref());
}

fn extend_at(paths: &mut SearchPaths, local: Option<&Path>, prefix: Option<&Path>) {
    if let Some(local) = local {
        paths
            .desktop_candidates
            .push((Provider::Codex, local.join("OpenAI/Codex/bin/codex.exe")));
        paths.desktop_candidates.extend(
            versioned(&local.join("OpenAI/Codex/bin"), "codex.exe")
                .into_iter()
                .map(|path| (Provider::Codex, path)),
        );
    }
    if let Some(prefix) = prefix {
        paths.install_dirs.push(prefix.to_path_buf());
    }
    // npm places a .cmd shim at the prefix; resolve its known native package instead.
    let roots: Vec<_> = paths
        .path
        .iter()
        .chain(&paths.install_dirs)
        .cloned()
        .collect();
    for root in roots {
        let modules = root.join("node_modules");
        for (arch, triple) in [
            ("x64", "x86_64-pc-windows-msvc"),
            ("arm64", "aarch64-pc-windows-msvc"),
        ] {
            // Probe only this machine's architecture.
            if (arch == "x64" && !cfg!(target_arch = "x86_64"))
                || (arch == "arm64" && !cfg!(target_arch = "aarch64"))
            {
                continue;
            }
            for package in ["codex".to_owned(), format!("codex-win32-{arch}")] {
                paths.install_dirs.push(
                    modules
                        .join("@openai")
                        .join(package)
                        .join("vendor")
                        .join(triple)
                        .join("codex"),
                );
            }
        }
        paths
            .install_dirs
            .push(modules.join("@anthropic-ai/claude-code"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_discovery_without_path_includes_versioned_engine() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("OpenAI/Codex/bin");
        std::fs::create_dir_all(bin.join("incomplete")).unwrap();
        std::fs::create_dir_all(bin.join("engine 中文")).unwrap();
        let executable = bin.join("engine 中文/codex.exe");
        std::fs::write(&executable, b"fixture").unwrap();
        let mut paths = SearchPaths::default();
        extend_at(&mut paths, Some(dir.path()), None);
        assert!(
            paths
                .desktop_candidates
                .contains(&(Provider::Codex, executable))
        );
        assert!(paths.path.is_empty());
    }

    #[test]
    fn npm_native_candidates_include_custom_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = SearchPaths::default();
        extend_at(&mut paths, None, Some(dir.path()));
        let triple = if cfg!(target_arch = "aarch64") {
            "aarch64-pc-windows-msvc"
        } else {
            "x86_64-pc-windows-msvc"
        };
        assert!(
            paths.install_dirs.contains(
                &dir.path()
                    .join(format!("node_modules/@openai/codex/vendor/{triple}/codex"))
            )
        );
    }
}
