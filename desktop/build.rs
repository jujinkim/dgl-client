fn main() {
    // Cargo stores the fourth app version component as SemVer build metadata.
    let (release, revision) = env!("CARGO_PKG_VERSION")
        .split_once('+')
        .expect("expected major.minor.patch+revision");
    assert!(revision.parse::<u32>().is_ok_and(|n| n <= 99_999));
    assert!(
        release
            .split('.')
            .all(|n| n.parse::<u32>().is_ok_and(|n| n <= 99))
    );
    println!("cargo:rustc-env=DGL_APP_VERSION={release}.{revision}");

    println!("cargo:rerun-if-changed=resources/windows/app.rc");
    println!("cargo:rerun-if-changed=resources/windows/dgl.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // GPUI 0.2.2 loads resource ID 1 from the executable for its windows.
        embed_resource::compile_for(
            "resources/windows/app.rc",
            ["dgl-desktop"],
            embed_resource::NONE,
        )
        .manifest_required()
        .expect("compile the DGL Windows app icon");
    }
    println!("cargo:rerun-if-changed=src/notifications/macos.m");
    println!("cargo:rerun-if-changed=src/file_picker/macos.m");
    println!("cargo:rerun-if-changed=src/files/drag/macos.m");
    println!("cargo:rerun-if-changed=src/appearance/macos.m");
    println!("cargo:rerun-if-changed=src/native_tooltips/macos.m");
    println!("cargo:rerun-if-changed=src/terminal/fonts/macos.m");
    println!("cargo:rerun-if-changed=src/power/macos.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/notifications/macos.m")
            .file("src/file_picker/macos.m")
            .file("src/files/drag/macos.m")
            .file("src/appearance/macos.m")
            .file("src/native_tooltips/macos.m")
            .file("src/terminal/fonts/macos.m")
            .file("src/power/macos.m")
            .flag("-fobjc-arc")
            .compile("dgl_notifications");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=UserNotifications");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=CoreText");
    }
}
