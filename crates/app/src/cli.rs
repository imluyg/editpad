//! 启动期命令行解析（issue #8）。
//!
//! 单遍扫描取代原先 `parse_cli_option` + `parse_cli_file_args` 两遍：两个函数
//! 各写一遍 `--` 语义，新开关再加一遍就会分叉成三份「`--` 之后是什么」。
//!
//! 契约（与 P103 既有用例同口径，只是入口合一）：
//! * 第 0 个参数是程序自身路径，跳过；
//! * `--` 之后全部视为文件路径（让以 `-` 开头的合法文件名也能打开）；
//! * `--help` / `-h`、`--version` / `-V` 在扫描期识别，**先出现的优先**；
//! * `--read-only` / `--new-instance` / `--single-file` 进启动计划；
//! * 其余以 `-` 开头的参数按未知选项忽略（双击文件时资源管理器可能夹带
//!   别的开关；这条契约钉在 `tests/file.rs` 的既有用例里）。
//!
//! ⚠️ 三个**新**开关的前缀另有兜底：拼错的 `--read-*` / `--new-*` /
//! `--single-*` 记进 [`Cli::unknown_mode_flag`]，由 `main` 弹提示并退出。
//! 静默忽略的后果是把这次启动退化成「普通启动」——文件会被转发进已运行窗口
//! 并以**可写**状态打开，对文件管理器的 View 预设是最坏的失败形态。
//! 这条只收紧三个新前缀，其余未知选项照旧忽略。
//!
//! 路径用 `args_os` 全程不经 UTF-8 转换，非 Unicode 文件名（GBK 等）无损打开。

use std::ffi::OsString;
use std::path::PathBuf;

/// 启动期就要处理的命令行选项（与待开文件互斥）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CliOption {
    Help,
    Version,
}

/// 启动模式（issue #8）。三个开关任一出现 ⇒ **Secondary** 窗口：
/// 独立窗口、不取互斥体、不轮询第二实例的转发、不读/写会话、不落盘设置。
///
/// 一句话规则：**显式启动模式 = 独立窗口；普通文件参数 = 沿用单实例转发。**
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LaunchPlan {
    /// `--read-only`：窗口级默认只读（页内 `Ctrl+R` 仍可逐页解锁）。
    pub(crate) read_only: bool,
    /// `--new-instance`：即使已有窗口在跑也另开一个独立窗口。
    pub(crate) new_instance: bool,
    /// `--single-file`：单文件窗口（不渲染标签条，打开即替换）。
    pub(crate) single_file: bool,
}

impl LaunchPlan {
    /// 显式启动模式 = Secondary。普通 `editpad [文件...]` 仍是 Primary。
    pub(crate) fn is_secondary(&self) -> bool {
        self.read_only || self.new_instance || self.single_file
    }

    /// 只有 Primary 取单实例互斥体（Secondary 不取，因而不会转发给任何人，
    /// 也不会退出——这正是 issue 要的「强制新窗口」）。
    pub(crate) fn takes_instance_mutex(&self) -> bool {
        !self.is_secondary()
    }

    /// 只有 Primary 轮询第二实例的转发批次。Secondary 不轮询还维持了
    /// 「只有互斥体持有者才收转发」的不变量，避免多实例抢文件。
    pub(crate) fn polls_pending_open(&self) -> bool {
        !self.is_secondary()
    }

    /// 只有 Primary 恢复/写入会话快照。Secondary 不读也不写（不污染 Primary 的
    /// 会话，代价是它自己的未命名页崩前内容不进快照——写进帮助/README）。
    pub(crate) fn restores_session(&self) -> bool {
        !self.is_secondary()
    }

    /// 只有 Primary 落盘设置。Secondary 若写，会用启动时读到的旧快照覆盖
    /// Primary 期间改过的字段（last-wins lost update）。
    pub(crate) fn persists_settings(&self) -> bool {
        !self.is_secondary()
    }
}

/// 一次启动的全部命令行信息。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Cli {
    /// `--help` / `--version`；None = 正常启动。
    pub(crate) option: Option<CliOption>,
    /// 启动模式（见 [`LaunchPlan`]）。
    pub(crate) plan: LaunchPlan,
    /// 待打开文件（`args_os` 原样，不做 UTF-8 转换）。
    pub(crate) files: Vec<PathBuf>,
    /// 拼错的启动开关（只认 `--read-*` / `--new-*` / `--single-*` 三个前缀）。
    /// Some = `main` 弹提示并退出，不打开任何窗口。
    pub(crate) unknown_mode_flag: Option<String>,
}

/// 单遍扫描 `argv`（含第 0 个程序路径）。
///
/// 纯函数：不做 IO，也不读环境。`main` 与用例共用这一份扫描。
pub(crate) fn parse_cli<I>(args: I) -> Cli
where
    I: IntoIterator<Item = OsString>,
{
    let mut cli = Cli::default();
    // 与旧 `parse_cli_file_args` 同口径：`--` 之后连 `--help` 也是文件名
    let mut options_done = false;
    for arg in args.into_iter().skip(1) {
        if options_done {
            cli.files.push(PathBuf::from(arg));
            continue;
        }
        let lossy = arg.to_string_lossy();
        if lossy == "--" {
            options_done = true;
        } else if lossy.starts_with('-') {
            // 选项分支：这里只读 `lossy`，不移动 `arg`（下面文件分支才移动）
            match lossy.as_ref() {
                // 先出现的优先：`--version --help` 报版本，与旧实现同序
                "--help" | "-h" => cli.option = cli.option.or(Some(CliOption::Help)),
                "--version" | "-V" => cli.option = cli.option.or(Some(CliOption::Version)),
                "--read-only" => cli.plan.read_only = true,
                "--new-instance" => cli.plan.new_instance = true,
                "--single-file" => cli.plan.single_file = true,
                other => {
                    // 既有契约：未知选项忽略。三个新开关的前缀例外——拼错要出声。
                    if cli.unknown_mode_flag.is_none() && is_mode_flag_prefix(other) {
                        cli.unknown_mode_flag = Some(other.to_owned());
                    }
                }
            }
        } else if !lossy.is_empty() {
            cli.files.push(PathBuf::from(arg));
        }
    }
    cli
}

/// 是否是三个启动开关的「像但不认识」形态（`--read-onyl` 之类）。
///
/// 只按前缀认，不看具体拼写：`--read-only=x` 这类带值的写法也会落到这里，
/// 提示里会把原串原样回显，用户一眼能看出自己敲的是哪个。
fn is_mode_flag_prefix(flag: &str) -> bool {
    flag.starts_with("--read-") || flag.starts_with("--new-") || flag.starts_with("--single-")
}
