fn main() {
    println!("cargo:rerun-if-changed=src/appkit_toast.m");
    let mut build = cc::Build::new();
    // Match Rust's arm64 baseline so new AppKit classes remain weak imports.
    if std::env::var_os("MACOSX_DEPLOYMENT_TARGET").is_none() {
        build.flag("-mmacosx-version-min=11.0");
    }
    build
        .file("src/appkit_toast.m")
        .flag("-fobjc-arc")
        .compile("mdn_toast");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=QuartzCore");
}
