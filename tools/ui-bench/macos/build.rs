fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/driver.m");
        println!("cargo:rustc-link-lib=framework=Cocoa");
        cc::Build::new()
            .file("src/driver.m")
            .flag("-fobjc-arc")
            .compile("driver");
    }
}
