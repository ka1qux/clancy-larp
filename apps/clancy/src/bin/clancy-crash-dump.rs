//! `clancy-crash-dump.exe`: writes the crash dump of the `clancy.exe` that crashed and started it
//! (`clancy_loader::crashdump`). A program of its own, beside `clancy.exe`, so that it imports
//! only Windows' known DLLs: a mod in `bin` (`dxgi.dll`, `version.dll`, `winmm.dll`) is loaded
//! into `clancy.exe` and never into it. Not for running by hand: it dumps only the process that
//! started it and handed it a handle to itself.

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    std::process::exit(clancy_loader::crashdump::helper(&args));
}
