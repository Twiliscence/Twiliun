//! Windows 執行檔的圖示。icon.res 由 assets/brand/logo-a.png 縮成各尺寸後打包。

fn main() {
    println!("cargo:rerun-if-changed=assets/brand/icon.res");
    let env = |name| std::env::var(name).unwrap_or_default();
    // GNU 工具鏈的連結器不吃 .res，那種建置沒有圖示
    if env("CARGO_CFG_TARGET_OS") == "windows" && env("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!(
            "cargo:rustc-link-arg-bins={}/assets/brand/icon.res",
            env("CARGO_MANIFEST_DIR")
        );
    }
}
