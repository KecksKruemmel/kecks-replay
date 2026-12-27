use std::path::Path;

fn main() {
    let exe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/release/kecks-replay.exe");
    println!("cargo:rerun-if-changed={}", exe.display());
    println!("cargo:rerun-if-changed=../assets/setup.rc");
    println!("cargo:rerun-if-changed=../assets/kecks-replay.ico");
    assert!(exe.exists(), "Erst `cargo build --release -p kecks-replay`, das Setup bettet das fertige Programm ein.");
    println!("cargo:rustc-env=KECKS_REPLAY_EXE={}", exe.display());
    embed_resource::compile("../assets/setup.rc", embed_resource::NONE).manifest_required().unwrap();
}
