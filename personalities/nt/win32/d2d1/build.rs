//! `d2d1.dll`'s entry point is its `DllMain` (`d2d1_main`).

fn main() {
    println!("cargo:rustc-link-arg=/ENTRY:d2d1_main");
}
