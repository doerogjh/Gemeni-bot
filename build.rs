//! Build script: embeds the `web/` PWA into the binary.
//!
//! * Computes a deterministic build hash (FNV-1a over every asset path + content).
//! * Substitutes `__BUILD__` (hash) and `__ASSETS__` (JSON list of asset URLs) in text assets,
//!   so the Service Worker cache name and asset URLs change automatically on every UI change.
//! * Generates `$OUT_DIR/assets.rs` with a static table of `(url, bytes, mime)`.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    println!("cargo:rerun-if-changed=web");
    println!("cargo:rerun-if-changed=build.rs");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let web_dir = manifest_dir.join("web");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let out_web = out_dir.join("web");

    let mut files = Vec::new();
    collect(&web_dir, &mut files);
    files.sort();

    // Deterministic FNV-1a 64-bit hash of all assets
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    let mut entries = Vec::new();
    for file in &files {
        let rel = file
            .strip_prefix(&web_dir)
            .expect("asset inside web dir")
            .to_string_lossy()
            .replace('\\', "/");
        let bytes = fs::read(file).expect("read asset");
        feed(rel.as_bytes());
        feed(&bytes);
        entries.push((rel, bytes));
    }
    let build_id = format!("{:016x}", hash)[..12].to_string();

    let asset_urls: Vec<String> = entries
        .iter()
        .filter(|(rel, _)| rel != "sw.js")
        .map(|(rel, _)| {
            if rel == "index.html" {
                "/".to_string()
            } else {
                format!("/{}", rel)
            }
        })
        .collect();
    let assets_json = format!(
        "[{}]",
        asset_urls
            .iter()
            .map(|u| format!("\"{}\"", u))
            .collect::<Vec<_>>()
            .join(",")
    );

    let mut table = String::from("pub static ASSETS: &[(&str, &[u8], &str)] = &[\n");
    for (rel, bytes) in &entries {
        let mime = mime_for(rel);
        let is_text = mime.starts_with("text/")
            || mime.starts_with("application/javascript")
            || mime.starts_with("application/manifest+json")
            || mime.starts_with("application/json")
            || mime.starts_with("image/svg+xml");

        let include_path = if is_text {
            let text = String::from_utf8_lossy(bytes)
                .replace("__BUILD__", &build_id)
                .replace("__ASSETS__", &assets_json);
            let target = out_web.join(rel);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).expect("create out dir");
            }
            fs::write(&target, text).expect("write processed asset");
            target
        } else {
            web_dir.join(rel)
        };

        let url = format!("/{}", rel);
        table.push_str(&format!(
            "    ({:?}, include_bytes!({:?}), {:?}),\n",
            url,
            include_path.to_string_lossy(),
            mime
        ));
    }
    table.push_str("];\n");
    table.push_str(&format!("pub const BUILD_ID: &str = {:?};\n", build_id));

    fs::write(out_dir.join("assets.rs"), table).expect("write assets.rs");
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn mime_for(rel: &str) -> &'static str {
    let ext = rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "json" => {
            if rel.ends_with("manifest.json") {
                "application/manifest+json; charset=utf-8"
            } else {
                "application/json; charset=utf-8"
            }
        }
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
