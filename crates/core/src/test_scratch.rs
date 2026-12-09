//! 测试落盘目录的统一入口（仅测试构建）。
//!
//! 为什么落在工作区根的 target/test-scratch，而不是 CARGO_MANIFEST_DIR/target：
//! cargo clean 只清工作区根 target，crate 内 target 会永久残留——2026-12-10
//! 实测两个 crate 内 target 共 513.5MB，全是历次测试夹具。放根 target 后
//! cargo clean 能一并回收，CI 也能在 test 之后断言它没长胖。
//!
//! 目录名带 PID：Windows 会复用 PID，所以 dir 先删同名旧目录再建；同一进程
//! 内不同 tag 互不相干，测试并行安全。

use std::path::{Path, PathBuf};

/// 工作区根下的测试落盘根；CARGO_TARGET_DIR 有值时跟随它（相对路径按工作区
/// 根解析）。
pub(crate) fn root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    // 先 canonicalize 掉 `../..`：extended-length 路径（`\\?\`）里带 `..`
    // 会被 Windows 判成 InvalidFilename（saver 的 255 分量用例实测）。
    let workspace = std::fs::canonicalize(manifest.join("../.."))
        .map(plain_path)
        .unwrap_or_else(|_| manifest.join("../.."));
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => {
            let dir = PathBuf::from(dir);
            let base = if dir.is_absolute() {
                dir
            } else {
                workspace.join(dir)
            };
            base.join("test-scratch")
        }
        None => workspace.join("target/test-scratch"),
    }
}

/// canonicalize 在 Windows 上返回 `\\?\` 前缀；测试路径要拼给带
/// `\\?\` 的 extended-length 用例，再叠一层就成 InvalidFilename，故先剥掉。
fn plain_path(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

/// 只清理并返回路径，不创建。给「故意把路径占成文件」的失败用例用。
pub(crate) fn path(tag: &str) -> PathBuf {
    let dir = root().join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&dir);
    dir
}

/// 清理后建好目录。
pub(crate) fn dir(tag: &str) -> PathBuf {
    let dir = path(tag);
    std::fs::create_dir_all(&dir).expect("测试落盘目录应可创建");
    dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn scratch_root_is_named_test_scratch_and_outside_the_crate() {
        let root = root();
        assert_eq!(root.file_name(), Some(OsStr::new("test-scratch")));
        assert!(!root.starts_with(env!("CARGO_MANIFEST_DIR")));
    }

    #[test]
    fn path_cleans_a_file_squatting_on_the_directory_name() {
        // 与 snapshot 的「用普通文件冒充快照目录」夹具同形：path 必须能把它清掉。
        let dir = path("squatter");
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::fs::write(&dir, "").unwrap();
        let again = path("squatter");
        assert!(!again.exists(), "旧文件名必须被清掉");
        assert!(!again.is_dir());
    }
}
