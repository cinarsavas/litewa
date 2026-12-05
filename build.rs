// Embeds the LiteWA logo as the .exe icon when building for Windows (also when
// cross-compiling with MinGW). Never fails the build.
fn main() {
    println!("cargo:rerun-if-changed=assets/litewa.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // MinGW builds: link the C/C++ runtimes in, so LiteWA.exe needs no extra DLLs
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
            println!("cargo:rustc-link-arg-bins=-static");
            println!("cargo:rustc-link-arg-bins=-static-libgcc");
            println!("cargo:rustc-link-arg-bins=-static-libstdc++");
            // openh264 asks for -lstdc++, which would pick the DLL import lib: offer only the
            // static archive in a search dir that's looked at first
            let gxx = std::env::var("CXX_x86_64_pc_windows_gnu").unwrap_or_else(|_| "x86_64-w64-mingw32-g++-posix".into());
            if let Ok(o) = std::process::Command::new(&gxx).arg("-print-file-name=libstdc++.a").output() {
                let src = String::from_utf8_lossy(&o.stdout).trim().to_string();
                let dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("static-cxx");
                if std::path::Path::new(&src).is_absolute() && std::fs::create_dir_all(&dir).is_ok() && std::fs::copy(&src, dir.join("libstdc++.a")).is_ok() {
                    println!("cargo:rustc-link-search=native={}", dir.display());
                }
            }
        }
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/litewa.ico");
        res.set("ProductName", "LiteWA");
        res.set("FileDescription", "LiteWA - lightweight WhatsApp client");
        if let Err(e) = res.compile() {
            println!("cargo:warning=couldn't embed the exe icon: {e}");
        }
    }
}
