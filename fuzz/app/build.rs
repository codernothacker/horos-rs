//! Takes the list of modules from `main.rs` of the program, so that it is always the same.

use std::{env, fs, path::Path};

fn main() {
    let source =
        Path::new(&env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../crates/app/src");
    let main = source.join("main.rs");
    println!("cargo::rerun-if-changed={}", main.display());
    let text = fs::read_to_string(&main).unwrap();
    let mut out = String::new();
    let mut before = "";
    for line in text.lines() {
        let name = line.strip_prefix("mod ").and_then(|l| l.strip_suffix(';'));
        if let Some(name) = name.filter(|_| before != "#[cfg(test)]") {
            let file = source.join(format!("{name}.rs"));
            let folder = source.join(name).join("mod.rs");
            let path = if file.exists() { file } else { folder };
            out += &format!("#[path = {path:?}]\nmod {name};\n");
        }
        before = line;
    }
    let target = Path::new(&env::var_os("OUT_DIR").unwrap()).join("modules.rs");
    fs::write(target, out).unwrap();
}
