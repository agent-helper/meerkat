//! Release tooling: `keygen`, `manifest`, `sign`, `verify`. See `meerkat_release::tool`.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match meerkat_release::tool::run(&args, &|name| std::env::var(name).ok()) {
        Ok(out) => print!("{out}"),
        Err(err) => {
            eprintln!("meerkat-release: {err}");
            std::process::exit(1);
        }
    }
}
