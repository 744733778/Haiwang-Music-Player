//! 把 icon.ico 编成 Windows 资源并链接进 exe，否则资源管理器/任务栏里
//! 只有随包附带的 icon.png，EXE 本身显示默认空白图标。
//! 交叉编译时用 llvm-mingw 自带的 windres / llvm-rc，找不到则跳过（不破坏 Linux 构建）。
use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    println!("cargo:rerun-if-changed=resources.rc");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res = out_dir.join("app.res");

    // 按目标架构挑 windres，避免 x86_64 链接到 aarch64 资源
    let candidates = [
        ("x86_64-w64-mingw32-windres", "windres"),
        ("windres", "windres"),
        ("llvm-rc", "llvm-rc"),
    ];
    let mut ok = false;
    for (tool, kind) in candidates {
        let mut cmd = if kind == "windres" {
            let mut c = Command::new(tool);
            c.args(["-i", "resources.rc", "-O", "coff", "-o"]);
            c.arg(&res);
            c
        } else {
            let mut c = Command::new(tool);
            c.args(["/FO"]);
            c.arg(&res);
            c.arg("resources.rc");
            c
        };
        match cmd.status() {
            Ok(s) if s.success() => {
                ok = true;
                break;
            }
            _ => continue,
        }
    }
    if ok {
        println!("cargo:rustc-link-arg={}", res.display());
    } else {
        println!("cargo:warning=未找到 windres/llvm-rc，跳过 EXE 图标资源嵌入");
    }
}
