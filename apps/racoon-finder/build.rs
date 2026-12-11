//! Gives the app's Windows executable its resources: the icon `installer/icons/app.ico` (drawn by
//! `scripts/make-icons.py`), which Explorer, the Start menu, the taskbar and the Apps list show,
//! and the version information, whose description is the name Task Manager shows.
//!
//! Only when a Windows host builds for Windows with the MSVC toolchain, as CI and the demo
//! packages do: the resource compiler (`rc.exe`) comes with the Windows SDK that the toolchain
//! links against. Any other build leaves the resources out and changes nothing else; a Windows
//! host building for another Windows toolchain says so in a warning. Leaving them out is right
//! for the development container's clippy for the Windows targets: it runs on Linux, where
//! neither `rc.exe` nor the SDK is, and only checks the code, which does not need the resources.

/// The icon, from this crate's folder.
const ICON: &str = "../../installer/icons/app.ico";

fn main() {
    println!("cargo:rerun-if-changed={ICON}");
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    if env("CARGO_CFG_TARGET_OS") == "windows" && env("CARGO_CFG_TARGET_ENV") == "msvc" {
        windows_resources(&env("CARGO_MANIFEST_DIR"));
    } else if cfg!(windows) && env("CARGO_CFG_TARGET_OS") == "windows" {
        // A Windows host building for another Windows toolchain (GNU, say) would otherwise ship
        // an executable without its icon, without a word.
        println!(
            "cargo:warning=no icon or version resource: only an MSVC build embeds them (build.rs)"
        );
    }
}

/// Compiles the icon and the version information into a resource and links it into the
/// executable. The file and product versions are the package's, which `winresource` puts in.
#[cfg(windows)]
fn windows_resources(crate_dir: &str) {
    // The path with Windows' separators, for rc.exe.
    let mut icon = std::path::PathBuf::from(crate_dir);
    icon.extend(ICON.split('/'));
    let name = rf_core::identity::DISPLAY_NAME;
    let mut resources = winresource::WindowsResource::new();
    resources
        .set_icon(icon.to_str().expect("the icon's path is UTF-8"))
        .set("FileDescription", name)
        .set("ProductName", name);
    resources
        .compile()
        .expect("compile the icon and version resource with rc.exe of the Windows SDK");
}

/// Another host builds the executable without the resources (see the note at the top).
#[cfg(not(windows))]
fn windows_resources(_crate_dir: &str) {}
