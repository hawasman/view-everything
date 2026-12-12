//! Windows only: embeds the app icon in `view-everything.exe` (#80) and gives it an 8 MiB
//! main-thread stack, as Linux and macOS give it.
//!
//! Windows gives the main thread 1 MiB. Rune's start-up is stack-hungry, not deeply recursive:
//! in a debug build `rune::tooling::headless::run_headless_pool` alone takes a ~711 KiB frame and
//! wgpu's adapter enumeration below it ~120 KiB more, so `--snap` overflowed on windows-latest
//! (#141). The windowed path runs the same Rune setup, so the binary gets the larger stack, not
//! just the headless run. This is a Rune limitation worked around here, not in the fork.

fn main() {
    const STACK: u32 = 8 * 1024 * 1024;
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../packaging/windows/view-everything.rc");
    println!("cargo:rerun-if-changed=../../packaging/icons/view-everything.ico");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os == "windows" {
        let arg = if env == "msvc" {
            format!("/STACK:{STACK}")
        } else {
            format!("-Wl,--stack,{STACK}")
        };
        println!("cargo:rustc-link-arg-bin=view-everything={arg}");
        embed_resource::compile("../../packaging/windows/view-everything.rc", embed_resource::NONE)
            .manifest_required()
            .expect("embed the app icon resource");
    }
}
