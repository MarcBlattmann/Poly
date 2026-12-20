//! `msvcp140_1.dll`'s entry point (ADR 0199).

fn main() {
    println!("cargo:rustc-link-arg=/ENTRY:msvcp140_1_main");
}
