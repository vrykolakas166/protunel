use std::fs;
use std::path::Path;

fn main() {
    // tauri_build::build() validates every bundle.resources path exists, even
    // for a plain `cargo check`/`cargo test` that never touches the JS build
    // pipeline (scripts/build-hook-dll.mjs, build-tun.mjs). Seed empty placeholders so
    // those keep working standalone, as CLAUDE.md documents — the real files
    // overwrite these before an actual dev run or bundle.
    let resources_dir = Path::new("resources");
    for name in ["capture_hook.dll", "protunel-network-service.exe", "protunel-tun-engine.exe", "wintun.dll", "tun-licenses.txt"] {
        let file = resources_dir.join(name);
        if !file.exists() {
            fs::create_dir_all(resources_dir).expect("create resources dir");
            fs::write(&file, []).expect("seed resource placeholder");
        }
    }

    tauri_build::build()
}
