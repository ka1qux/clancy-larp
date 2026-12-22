//! The launcher's icon (`assets/clancy.ico`, the brand kit's) in its executable, for Explorer,
//! shortcuts and the taskbar: `assets/clancy-icon.res`, a resource file made from the icon's
//! images (a test, `iconres`, checks it is the icon's), handed to the linker, which takes `.res`
//! files as they are. Kept made rather than made here, so that this script only names a file.

fn main() {
    println!("cargo:rerun-if-changed=assets/clancy-icon.res");
    let windows_msvc = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if windows_msvc {
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
        println!("cargo:rustc-link-arg-bins={dir}\\assets\\clancy-icon.res");
        // DXGI loaded only when the window is drawn by Direct3D 12 (`startfail`, from Windows'
        // own folder): an OpenGL window, as every launcher before 2.0 had, loads nothing more.
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:dxgi.dll");
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
    }
}
