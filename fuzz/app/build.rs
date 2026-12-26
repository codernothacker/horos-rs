//! Takes the list of modules from `main.rs` of the program, so that it is always the same.

use std::{env, fs, path::Path};

fn main() {
    let source =
        Path::new(&env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../crates/app/src");
    let main = source.join("main.rs");
    println!("cargo::rerun-if-changed={}", main.display());
    let text = fs::read_to_string(&main).unwrap();
    let mut names = Vec::new();
    let mut before = "";
    for line in text.lines() {
        let name = line.strip_prefix("mod ").and_then(|l| l.strip_suffix(';'));
        if let Some(name) = name.filter(|_| before != "#[cfg(test)]") {
            names.push(name);
        }
        before = line;
    }
    // In a module with the folder of the program, because a file with a path of its own looks
    // for its own modules beside it and not in its folder.
    let modules: String = names.iter().map(|n| format!("pub mod {n};\n")).collect();
    let names = names.join(", ");
    let out =
        format!("#[path = {source:?}]\nmod program {{\n{modules}}}\nuse program::{{{names}}};\n");
    let target = Path::new(&env::var_os("OUT_DIR").unwrap()).join("modules.rs");
    fs::write(target, out).unwrap();
}
