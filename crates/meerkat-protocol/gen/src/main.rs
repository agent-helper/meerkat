//! Regenerates the prost types from `proto/meerkat/v1/*.proto` without `protoc`.
//!
//! Usage: `meerkat-protocol-gen [OUT_DIR]` (default `crates/meerkat-protocol/src/gen`).
//! Output is formatted with prettyplease so it is deterministic and passes `cargo fmt`.

use std::path::{Path, PathBuf};

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let proto_dir = root.join("proto");
    let out_dir = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("crates/meerkat-protocol/src/gen"));

    let mut protos: Vec<PathBuf> = std::fs::read_dir(proto_dir.join("meerkat/v1"))
        .expect("read proto/meerkat/v1")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "proto"))
        .collect();
    protos.sort();

    let fds = protox::compile(&protos, [&proto_dir]).expect("compile protos");
    let mut config = prost_build::Config::new();
    config.out_dir(&out_dir);
    std::fs::create_dir_all(&out_dir).expect("create out dir");
    config.compile_fds(fds).expect("generate Rust");

    for entry in std::fs::read_dir(&out_dir).expect("read out dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().is_some_and(|e| e == "rs") && path.file_name().unwrap() != "mod.rs" {
            let source = std::fs::read_to_string(&path).expect("read generated");
            let file = syn::parse_file(&source).expect("parse generated");
            std::fs::write(&path, prettyplease::unparse(&file)).expect("write formatted");
        }
    }
}
