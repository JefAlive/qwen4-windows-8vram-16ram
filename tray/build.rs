use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/qwen.ico");
    println!("cargo:rerun-if-changed=assets/qwen.rc");
    println!("cargo:rerun-if-changed=assets/qwen.manifest");

    if env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let res_path = out_dir.join("qwen.res");

    let candidates: Vec<String> = env::var("RC")
        .ok()
        .into_iter()
        .chain(["llvm-rc".to_string(), "rc".to_string(), "rc.exe".to_string()])
        .collect();

    for name in &candidates {
        let status = Command::new(name)
            .current_dir(manifest_dir.join("assets"))
            .arg("/fo")
            .arg(&res_path)
            .arg("qwen.rc")
            .status();
        if let Ok(s) = status {
            if s.success() {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
                return;
            }
        }
    }

    println!("cargo:warning=nao foi possivel compilar o icone do .exe (instale llvm-rc ou rc.exe)");
}
