fn main() {
    #[cfg(target_os = "macos")]
    link_clang_runtime();
    tauri_build::build()
}

/// whisper.cpp's Metal code uses `@available`, whose helper lives in clang's runtime. rustc doesn't link that.
#[cfg(target_os = "macos")]
fn link_clang_runtime() {
    let Ok(out) = std::process::Command::new("clang").arg("--print-runtime-dir").output() else { return };
    let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if std::path::Path::new(&dir).join("libclang_rt.osx.a").exists() {
        println!("cargo:rustc-link-search=native={dir}");
        println!("cargo:rustc-link-lib=static=clang_rt.osx");
    } else {
        println!("cargo:warning=libclang_rt.osx.a not found in {dir}");
    }
}
