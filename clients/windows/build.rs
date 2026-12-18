//! Embeds an application manifest in the tray app so its controls use the
//! current Windows look (Common Controls 6) instead of the Windows 95 one.
//! Linker arguments only: no build dependency, nothing generated.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    if windows && msvc {
        println!("cargo:rustc-link-arg-bin=windive-tray=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=windive-tray=/MANIFESTDEPENDENCY:type='win32' \
             name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' \
             publicKeyToken='6595b64144ccf1df' language='*'"
        );
    }
}
