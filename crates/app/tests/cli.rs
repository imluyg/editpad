//! 真实二进制的 CLI 契约：首行输出与退出码。
//!
//! 这些用例起子进程跑 editpad 本身（不是单元夹具），钉的是“脚本能不能
//! 判断这一下成功没有”：--help/--version 必须是 0，拼错的启动开关必须
//! 非零（2026-12-10 前是打印错误后仍 exit 0）。

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_editpad"))
        .args(args)
        .output()
        .expect("spawn editpad")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn version_prints_and_exits_zero() {
    let out = run(&["--version"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = stdout(&out);
    assert!(text.starts_with("editpad "), "实际输出 {text:?}");
}

#[test]
fn help_prints_usage_and_exits_zero() {
    let out = run(&["--help"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = stdout(&out);
    assert!(text.contains("用法"), "帮助必须含用法段，实际 {text:?}");
}

#[test]
fn misspelled_launch_flag_exits_two() {
    let out = run(&["--read-onyl"]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "拼错的启动开关必须让脚本失败；stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = stdout(&out);
    assert!(text.contains("未知选项"), "实际输出 {text:?}");
}
