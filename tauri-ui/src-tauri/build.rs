use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    // The release workflow builds the headless Python bridge first and drops it
    // here.  `include_bytes!` needs a file in OUT_DIR even for source builds
    // that do not ship the bridge, so generate an empty placeholder and let the
    // runtime fall back to a companion art.exe / Python checkout.
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let source = manifest.join("binaries").join("art-bridge.exe");
    let target = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("art-bridge.exe");
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-changed=build.rs");

    if source.is_file() {
        fs::copy(&source, &target).expect("copy bundled art-bridge.exe");
    } else {
        fs::write(&target, b"").expect("write empty bridge placeholder");
    }

    let bytes = fs::read(&target).unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in &bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    println!("cargo:rustc-env=ART_BRIDGE_HASH={hash:016x}");

    tauri_build::build()
}
