fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=native/macos");
    println!("cargo:rustc-link-lib=framework=UserNotifications");
    println!("cargo:rustc-link-lib=framework=ServiceManagement");
    println!("cargo:rerun-if-changed=src/appkit_toast.m");
    let mut build = cc::Build::new();
    // Match Rust's arm64 baseline so new AppKit classes remain weak imports.
    if std::env::var_os("MACOSX_DEPLOYMENT_TARGET").is_none() {
        build.flag("-mmacosx-version-min=11.0");
    }
    build
        .file("native/macos/App.m")
        .file("native/macos/Window.m")
        .file("native/macos/HistoryWindow.m")
        .file("native/macos/SettingsWindow.m")
        .file("native/macos/HistoryCell.m")
        .flag("-fobjc-arc")
        .compile("mdn_appkit");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=QuartzCore");
}
