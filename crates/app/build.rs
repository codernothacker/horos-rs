//! Icon and version information of the exe on Windows, with the names that the installer uses.

#[path = "src/icon.rs"]
mod icon;

use std::path::Path;

const PRODUCT: &str = "../../packaging/windows/product.json";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed={PRODUCT}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let text = std::fs::read(PRODUCT).unwrap_or_else(|e| panic!("{PRODUCT}: {e}"));
    let product: serde_json::Value = serde_json::from_slice(&text).expect("JSON");
    let name = |key: &str| {
        let value = product[key].as_str();
        value.unwrap_or_else(|| panic!("{PRODUCT} has no {key}"))
    };
    let folder = std::env::var("OUT_DIR").expect("set by cargo");
    let file = Path::new(&folder).join("program.ico");
    std::fs::write(&file, ico(&[16, 20, 24, 32, 40, 48, 64, 256])).expect("the icon is written");
    winresource::WindowsResource::new()
        .set_icon(file.to_str().expect("a path in Unicode"))
        .set_language(0x0409)
        // Windows shows the description as the name of the program.
        .set("FileDescription", name("name"))
        .set("ProductName", name("name"))
        .set("CompanyName", name("publisher"))
        .set("OriginalFilename", name("exe"))
        .set("Comments", "Not for diagnostic use")
        .set(
            "LegalCopyright",
            "Free software under the GNU Lesser General Public License, version 3",
        )
        .compile()
        .expect("the resource compiler of the Windows SDK runs");
}

/// An icon file with uncompressed pictures of these sizes.
fn ico(sizes: &[u32]) -> Vec<u8> {
    let mut file = Vec::new();
    let mut pictures = Vec::new();
    file.extend([0, 0, 1, 0]);
    file.extend((sizes.len() as u16).to_le_bytes());
    let begin = 6 + 16 * sizes.len();
    for &size in sizes {
        let at = begin + pictures.len();
        // A header with twice the height, the pixels, and a mask with one bit for each.
        let mask = size.div_ceil(32) * 4 * size;
        for value in [40, size, 2 * size] {
            pictures.extend(value.to_le_bytes());
        }
        pictures.extend([1, 0, 32, 0]);
        pictures.extend([0; 24]);
        let rgba = icon::rgba(size);
        // From the last row to the first.
        for row in rgba.chunks_exact(4 * size as usize).rev() {
            for p in row.as_chunks::<4>().0 {
                pictures.extend([p[2], p[1], p[0], p[3]]);
            }
        }
        pictures.extend(vec![0; mask as usize]);
        let length = begin + pictures.len() - at;
        // 0 stands for 256.
        file.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        file.extend((length as u32).to_le_bytes());
        file.extend((at as u32).to_le_bytes());
    }
    file.extend(pictures);
    file
}
