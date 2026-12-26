//! Linker settings. Bytewatch has no build dependencies.

fn main() {
    const ICON: &str = "packaging/windows/icon.res";
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={ICON}");
    let variable = |key: &str| std::env::var(key).unwrap_or_default();
    if variable("CARGO_CFG_TARGET_OS") == "windows" && variable("CARGO_CFG_TARGET_ENV") == "msvc" {
        // Load system libraries from System32 only, never from the program's folder.
        println!("cargo::rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        println!("cargo::rustc-link-arg-bins={}/{ICON}", variable("CARGO_MANIFEST_DIR"));
    }
}
