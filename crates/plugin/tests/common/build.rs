//! Builds a plug-in from its folder, for the tests and for `pack_plugin`.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The package. The folder has `plugin.json`, and either `Cargo.toml` or `module.wasm`.
pub fn build(folder: &Path) -> Result<Vec<u8>, String> {
    let read = |path: PathBuf| std::fs::read(&path).map_err(|e| format!("{path:?}: {}", e.kind()));
    let manifest = read(folder.join("plugin.json"))?;
    let module = match folder.join("Cargo.toml").exists() {
        true => cargo(folder)?,
        false => folder.join("module.wasm"),
    };
    let text = |name: &str| std::fs::read(folder.join(name)).ok();
    let (licence, readme) = (text("LICENSE.txt"), text("README.txt"));
    let packed = viewer_plugin::pack(
        &manifest,
        &read(module)?,
        licence.as_deref(),
        readme.as_deref(),
    );
    packed.map_err(|e| e.to_string())
}

fn cargo(folder: &Path) -> Result<PathBuf, String> {
    let folder = std::path::absolute(folder).map_err(|e| e.to_string())?;
    let target = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
    let target =
        target.unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let target = std::path::absolute(target.join("plugins")).map_err(|e| e.to_string())?;
    let kind = "wasm32-unknown-unknown";
    let cargo = Command::new("cargo")
        .args(["build", "--release", "--locked", "--target", kind])
        .arg("--target-dir")
        .arg(&target)
        .current_dir(&folder)
        // The one of rust-toolchain.toml beside the plug-ins, which has the target.
        .env_remove("RUSTUP_TOOLCHAIN")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    if !cargo.success() {
        return Err(format!("cargo ended with {cargo}"));
    }
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let name = format!("{}.wasm", name.replace('-', "_"));
    Ok(target.join(kind).join("release").join(name))
}
