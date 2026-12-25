//! - Embeds the icons: writes a sorted table of `include_bytes!` for assets/icons.
//! - Windows: embeds the icon, version and manifest.
//! - Linux: gpui links `-lxkbcommon-x11`, which needs the unversioned `.so` from the -dev
//!   package. If only the runtime library (`.so.0`) is installed, link against it via a
//!   symlink in OUT_DIR so the build works without root.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    embed_icons(&out);
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => windows_resources(&out),
        #[cfg(unix)]
        Ok("linux") => link_xkbcommon(&out),
        _ => {}
    }
}

fn embed_icons(out: &Path) {
    let dir = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir")).join("assets/icons");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("assets/icons")
        .filter_map(|e| Some(e.ok()?.file_name().to_str()?.strip_suffix(".svg")?.to_string()))
        .collect();
    names.sort_unstable();
    let mut code = String::from("static ICONS: &[(&str, &[u8])] = &[\n");
    for n in &names {
        code += &format!("    ({n:?}, include_bytes!({:?})),\n", dir.join(format!("{n}.svg")));
    }
    code += "];\n";
    std::fs::write(out.join("icons.rs"), code).expect("write icons.rs");
}

fn windows_resources(out: &Path) {
    let root = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir")).join("../..");
    let icon = root.join("assets/accela.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed=windows.manifest");
    let version = env!("CARGO_PKG_VERSION");
    let numbers = version.split(['.', '-']).take(3).collect::<Vec<_>>().join(",");
    // Resource scripts take C string escapes.
    let quote = |p: &Path| p.display().to_string().replace('\\', "\\\\");
    let manifest = std::path::absolute("windows.manifest").expect("manifest path");
    let rc = format!(
        r#"1 ICON "{icon}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileDescription", "accela"
      VALUE "ProductName", "accela"
      VALUE "OriginalFilename", "accela.exe"
      VALUE "LegalCopyright", "MIT License"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        icon = quote(&icon),
        manifest = quote(&manifest),
    );
    let file = out.join("accela.rc");
    std::fs::write(&file, rc).expect("write accela.rc");
    embed_resource::compile(&file, embed_resource::NONE).manifest_required().expect("compile resources");
}

#[cfg(unix)]
fn link_xkbcommon(out: &Path) {
    let dirs = ["/usr/lib/x86_64-linux-gnu", "/usr/lib64", "/usr/lib", "/usr/lib/aarch64-linux-gnu"];
    if dirs.iter().any(|d| Path::new(d).join("libxkbcommon-x11.so").exists()) {
        return;
    }
    let Some(runtime) = dirs.iter().map(|d| Path::new(d).join("libxkbcommon-x11.so.0")).find(|p| p.exists()) else {
        println!("cargo:warning=libxkbcommon-x11 not found; install libxkbcommon-x11-dev");
        return;
    };
    let link = out.join("libxkbcommon-x11.so");
    let _ = std::fs::remove_file(&link);
    if std::os::unix::fs::symlink(&runtime, &link).is_ok() {
        println!("cargo:rustc-link-search=native={}", out.display());
    }
}
