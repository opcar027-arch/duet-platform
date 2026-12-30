use std::env;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let blood_dist = manifest_dir
        .join("../../../blood-core/dist")
        .canonicalize()
        .expect("blood-core/dist must exist; run blood build first");

    println!("cargo:rerun-if-changed={}", blood_dist.join("libduet_blood.a").display());
    println!("cargo:rerun-if-changed={}", manifest_dir.join("../../../blood-core/lib.blood").display());

    println!("cargo:rustc-link-search=native={}", blood_dist.display());
    println!("cargo:rustc-link-lib=static=duet_blood");
    println!("cargo:rustc-link-lib=pthread");
    println!("cargo:rustc-link-lib=dl");
    println!("cargo:rustc-link-lib=m");
}
