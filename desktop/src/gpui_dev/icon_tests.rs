use super::WorkspaceAssets;
use gpui_kit::{AssetSource, SvgRenderer, assets::IconName as Catalog};
use proc_macro2::{TokenStream, TokenTree};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

fn collect_references(tokens: TokenStream, file: &Path, used: &mut BTreeMap<String, String>) {
    let tokens: Vec<_> = tokens.into_iter().collect();
    for (i, token) in tokens.iter().enumerate() {
        if let TokenTree::Group(group) = token {
            collect_references(group.stream(), file, used);
        }
        let [
            TokenTree::Ident(ty),
            TokenTree::Punct(first),
            TokenTree::Punct(second),
            TokenTree::Ident(name),
            ..,
        ] = &tokens[i..]
        else {
            continue;
        };
        if ty == "IconName" && first.as_char() == ':' && second.as_char() == ':' {
            used.entry(name.to_string())
                .or_insert_with(|| format!("{}:{}", file.display(), name.span().start().line));
        }
    }
}

fn scan_sources(root: &Path, dir: &Path, used: &mut BTreeMap<String, String>) {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            scan_sources(root, &path, used);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let source = fs::read_to_string(&path).unwrap();
            let tokens = source
                .parse()
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            collect_references(tokens, path.strip_prefix(root).unwrap(), used);
        }
    }
}

#[test]
fn workspace_icons_are_available_to_the_svg_renderer() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut used = BTreeMap::new();
    scan_sources(root, &root.join("src"), &mut used);
    assert!(!used.is_empty(), "no desktop icon references found");

    let catalog: BTreeMap<_, _> = Catalog::ALL
        .iter()
        .map(|icon| (format!("{icon:?}"), icon.path()))
        .collect();
    let renderer = SvgRenderer::new(Arc::new(WorkspaceAssets));
    let mut errors = Vec::new();
    for (name, location) in used {
        let path = catalog
            .get(&name)
            .unwrap_or_else(|| panic!("{location}: unknown icon {name}"));
        match WorkspaceAssets.load(path) {
            Ok(Some(bytes)) if renderer.parse_svg(&bytes).is_ok() => {}
            Ok(Some(_)) => errors.push(format!("{location}: invalid SVG at {path}")),
            Ok(None) => errors.push(format!(
                "{location}: missing {path}; add {name} to WorkspaceIcons"
            )),
            Err(error) => errors.push(format!("{location}: could not load {path}: {error}")),
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
