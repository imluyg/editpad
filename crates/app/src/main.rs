// P24：发布版隐藏随 GUI 一起弹出的控制台黑窗（Windows 子系统属性）；
// 调试构建保留控制台，便于直接 cargo run 看日志输出。
#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

//! Editpad —— 轻量文本编辑器。
//!
//! M2 里程碑：自绘虚拟化编辑器接管渲染，ropey Document 成为唯一数据源。
//!
//! * 渲染只为可见行排版（见 editor.rs）——50MB 与 5KB 的每帧成本相同；
//! * 键盘编辑在应用层订阅统一分发；鼠标与输入法在控件层处理；
//! * 撤销/重做基于 rope 的廉价结构共享快照。

mod cli;
mod cli_io;
mod diagnostics;
mod editor;
mod file_history;
#[cfg(test)]
mod test_scratch;

// 启动期命令行：解析、启动模式与帮助文案都在 `cli` 模块（issue #8 起单遍扫描）。
// 这里再导出一次，让 `update` / `view` / 测试经 `use super::*` 直接可用。
pub(crate) use cli::{parse_cli, CliOption, LaunchPlan};

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};

use iced::futures::SinkExt;
use iced::keyboard::{self, key::Named};
// Phase 2b：以下两组为各子模块（load/find_scan/.../settings_ui/update/view/tests）
// 经 `use super::*` 消费的共享导入枢纽——main.rs 自身不再直接使用，故显式
// pub(crate) 再导出（子模块的 unqualified 引用经由 glob 链解析）。
pub(crate) use iced::widget::{
    button, checkbox, container, mouse_area, opaque, progress_bar, row, rule, scrollable, text,
    text_input, Stack,
};
pub(crate) use iced::{
    border::Radius, stream, window, Alignment, Background, Border, Color, Element, Fill, Font,
    Padding, Point, Shadow, Subscription, Task, Theme,
};
pub(crate) use std::rc::Rc;

use editor::{
    BlankKind, CaseKind, EditOp, EditorHandle, FindHitTable, Motion, SortOrder, TabSpaceKind,
    ToolKind, TrimMode,
};

fn main() -> iced::Result {
    // `--help` / `--version` 必须在单实例判定与 iced 初始化之前处理：
    // 两者都有副作用（迁移遗留数据 / 建窗），而用户此刻并不想开窗口。
    // 修前这两个选项被当「未知选项」静默忽略，`editpad --help` 的结果是
    // 打开一个空白窗口——正是用户第一反应会试的入口。
    //
    // issue #8：解析改成**单遍**（`cli::parse_cli`）——选项、启动模式、文件
    // 三件事一次扫完，不再各写一遍 `--` 语义。启动计划在互斥判定之前定下来：
    // 显式模式 = Secondary，连互斥体都不取（见 `LaunchPlan`）。
    let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let cli = parse_cli(argv);
    if let Some(opt) = cli.option {
        emit_cli_text(match opt {
            CliOption::Help => HELP_TEXT,
            CliOption::Version => VERSION_LINE,
        });
        return Ok(());
    }
    // 拼错的启动开关不许静默忽略：忽略 = 退化成普通启动，把文件以**可写**
    // 状态转发进已运行窗口。对文件管理器的 View 预设这是最坏的失败形态，
    // 所以这里在单实例判定之前就把话说清楚并退出。
    if let Some(flag) = &cli.unknown_mode_flag {
        // 用法错误必须让脚本能看见：退出码 2（而不是“打印一句然后 0”）。
        // 终端里先写父控制台；无控制台时消息框关掉后再退出 2。
        emit_cli_text(&unknown_mode_flag_message(flag));
        std::process::exit(2);
    }
    let plan = cli.plan;
    // P103：命令行参数 = 待打开文件。资源管理器「双击文件」/右键
    // 「打开方式」/多选右键「打开」都会把文件路径作为 argv 传给本程序
    // （拖动进窗口走 FileDropped 事件，是另一条路）。必须在单实例
    // 判定之前解析——第二实例要靠它决定「转发」还是「弹提示」
    let cli_files = cli.files;
    // 单实例互斥：同一份拷贝（同 exe 位置 → 同实例键）只允许一个进程。
    // 有待开文件的第二实例把路径**转发**给已运行实例（握手文件 + 轮询，
    // 在新标签页打开）后静默退出；裸启动的第二实例才弹提示。
    // 拦截必须先于任何 iced/配置初始化——配置加载会触发遗留数据迁移
    // 等副作用，绝不与已运行实例并发。
    // 显式启动模式（Secondary）整段跳过：它不取互斥体、不转发，直接建窗。
    if plan.takes_instance_mutex() && !single_instance::acquire_single_instance() {
        if cli_files.is_empty() {
            single_instance::notify_already_running();
        } else if !single_instance::forward_pending_open(&cli_files) {
            // M7：转发没写成（实例目录不可写、磁盘满、同名残骸占位）时不许一声不响地
            // 退出——用户双击了文件却什么都没发生，唯一的解释通道就是那个提示框。
            // 也不在这里"自己开一份"：拦截点必须早于任何配置初始化，与已运行实例并发
            // 跑迁移等副作用才是更大的坑（本函数开头那句）。
            single_instance::notify_already_running();
        }
        return Ok(());
    }
    // 诊断日志放在实例数据目录：单实例判定之后才初始化，避免第二实例
    // 与迁移/日志初始化并发；release 隐藏控制台，panic 与启动/退出至少留痕。
    let log_dir = editpad_core::logs_dir();
    diagnostics::init(log_dir.as_deref());
    diagnostics::install_panic_hook();
    diagnostics::log(diagnostics::Event::AppStarted);
    // iced 0.14：第一个参数是 boot 函数（返回初始状态），title/theme/subscription 走 builder
    // 第 76 轮（用户点单）：窗口标题栏图标 = 应用自定义 Logo（P71 四档
    // ICO 的 48px 条目；解析失败回退 exe 资源图标，见 window_title_icon）
    // P102：窗口几何记忆——按上次关闭的位置/尺寸建窗（缺省回退
    // 默认尺寸居中；配置损坏等异常均回退，不影响启动）
    let geometry = editpad_core::Settings::load();
    let (window_size, window_position) = restore_window_geometry(&geometry);
    // Secondary 错开 Primary 约 40px，避免两个窗口完全重合；读几何、不写几何
    // （几何落盘在 `persist_settings` 的 Secondary 闸上）。没有具体坐标时保持
    // 居中——按监视器算中心要等建窗，v1 不做。
    let window_position = if plan.is_secondary() {
        offset_secondary_position(window_position)
    } else {
        window_position
    };
    // boot 函数不收参数，用闭包捕获启动计划与文件清单传入——boot 仅在事件循环
    // 启动时调用一次，clone 开销可忽略。
    let result = iced::application(
        move || Editpad::new(plan, cli_files.clone()),
        Editpad::update,
        Editpad::view,
    )
    .title(Editpad::title)
    .theme(Editpad::theme)
    .subscription(Editpad::subscription)
    .window(window::Settings {
        icon: window_title_icon(),
        size: window_size,
        min_size: Some(iced::Size::new(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)),
        position: window_position,
        ..window::Settings::default()
    })
    // 关闭请求必须以事件流转到 subscription（exit_on_close_request 默认 true，
    // 不显式关掉的话点 X 会直接退进程，永远轮不到未保存确认）
    .exit_on_close_request(false)
    .run();
    diagnostics::log(diagnostics::Event::AppExited { ok: result.is_ok() });
    result
}

/// `--version` 输出（单行）。
const VERSION_LINE: &str = concat!("editpad ", env!("CARGO_PKG_VERSION"));

/// `--help` 输出。版本号经 `concat!` 编进常量，零运行时开销。
const HELP_TEXT: &str = concat!(
    "editpad ",
    env!("CARGO_PKG_VERSION"),
    " —— 轻量文本编辑器\n",
    "\n",
    "用法:\n",
    "  editpad                 启动（恢复上次会话）\n",
    "  editpad <文件>...       打开一个或多个文件（逐个开成标签页）\n",
    "\n",
    "选项:\n",
    "  -h, --help              显示本帮助后退出\n",
    "  -V, --version           显示版本号后退出\n",
    "      --read-only         只读窗口：打开的文件默认锁定（Ctrl+R 逐页解锁）\n",
    "      --new-instance      另开一个独立窗口，不并入已运行实例\n",
    "      --single-file       单文件窗口（不显示标签栏，打开即替换）\n",
    "      --                  其后全部按文件路径处理（含以 - 开头的文件名）\n",
    "\n",
    "说明:\n",
    "  资源管理器双击文件、右键「打开方式」、多选打开，都会把路径作为命令行\n",
    "  参数传入。同一份拷贝同时只运行一个实例，第二实例带文件参数时会把路径\n",
    "  转发给已运行的窗口后自行退出。\n",
    "  三个启动开关任一出现 = 独立窗口：不取实例互斥、不接收转发、不读写\n",
    "  会话快照、不保存设置。--read-only 的锁是窗口级默认值，不是文件锁。\n",
);

/// `--read-*` / `--new-*` / `--single-*` 里不认识的形态：说清楚并退出。
///
/// 为什么出声：静默忽略 = 退化成普通启动，文件会被转发进已运行窗口并以
/// **可写**状态打开（issue #8 的 View 预设最怕这个）。
fn unknown_mode_flag_message(flag: &str) -> String {
    format!(
        "未知选项：{flag}\n\n启动开关只有三个：\n  --read-only    只读窗口（Ctrl+R 可逐页解锁）\n  --new-instance 另开一个独立窗口\n  --single-file  单文件窗口（不显示标签栏）\n\n拼错的开关不会被当成普通启动，以免把文件以可写状态并入已运行窗口。"
    )
}

/// 输出命令行文本（`--help` / `--version` 的结果）。
///
/// 非 Windows / 调试构建直接走 stdout；发布构建的 Windows 版没有自己的
/// 控制台（P24 windows 子系统），但父进程（cmd / PowerShell / Windows
/// Terminal）可能有——先尝试写父控制台或重定向句柄，实在没有才回退原生
/// 消息框。改前一律弹框，终端里敲 `--version` 会阻塞到用户点确定。
fn emit_cli_text(text: &str) {
    #[cfg(test)]
    let _ = text;
    #[cfg(not(test))]
    if !cli_io::emit(text) {
        single_instance::show_message("Editpad", text);
    }
}

/// Secondary 窗口错开 Primary 的位置（读几何后偏移约 40px，避免完全重合）。
///
/// 只有已知具体坐标时才偏移：`Centered` 要按监视器尺寸算中心，得等建窗，
/// v1 不做。Secondary 不回写几何，所以这个偏移不会累积。
fn offset_secondary_position(position: window::Position) -> window::Position {
    const OFFSET: f32 = 40.0;
    match position {
        window::Position::Specific(p) => {
            window::Position::Specific(Point::new(p.x + OFFSET, p.y + OFFSET))
        }
        other => other,
    }
}

/// Windows 把**最小化**窗口的矩形报成 `(-32000, -32000)`。这个值绝不能参与
/// 几何记忆：存进配置 ⇒ 下次启动把窗口建在屏幕外，用户从此看不见窗口（再点
/// exe，第二实例只会把参数转给这个隐形实例）。保存侧与恢复侧共用这条判据。
/// 合法的左侧副屏坐标通常只到 -16384 量级，故 -30000 的底线不会误杀。
pub(crate) const WINDOW_POS_FLOOR: i32 = -30000;

/// 最小窗口尺寸：状态栏在 1000 以下隐藏路径、780 以上仍留有足够的宽度让
/// 统计组与行尾/编码/语法按钮单行放下；再窄就只能裁掉可操作入口。
pub(crate) const MIN_WINDOW_WIDTH: f32 = 780.0;
pub(crate) const MIN_WINDOW_HEIGHT: f32 = 480.0;

/// 一个窗口位置是否值得记住／可以按它建窗。
pub(crate) fn window_pos_is_usable(x: i32, y: i32) -> bool {
    x > WINDOW_POS_FLOOR && y > WINDOW_POS_FLOOR && x.abs() < (1 << 20) && y.abs() < (1 << 20)
}

/// P102：把配置里的窗口几何换算成 iced 建窗参数。值域钳制防坏配置
/// （越界坐标/极端尺寸）建出用户无法操作的窗口；缺省 = 1024×768 居中。
fn restore_window_geometry(s: &editpad_core::Settings) -> (iced::Size, window::Position) {
    const MAX_GEOM: f32 = 16384.0;
    let size = match (s.window_width, s.window_height) {
        (Some(w), Some(h)) if w.is_finite() && h.is_finite() && w >= 400.0 && h >= 300.0 => {
            // 旧版本可能存过比最小尺寸更小的几何：保留其位置，把不够的宽高
            // 抬到最小值。直接回退默认尺寸会让用户只因为拖窄过一次，下次
            // 打开就跳到 1024×768。
            iced::Size::new(
                w.clamp(MIN_WINDOW_WIDTH, MAX_GEOM),
                h.clamp(MIN_WINDOW_HEIGHT, MAX_GEOM),
            )
        }
        _ => iced::Size::new(1024.0, 768.0),
    };
    let position = match (s.window_x, s.window_y) {
        // 坏值不采用（防窗口建到屏幕外）；最小化哨兵 (-32000,-32000) 也在此列
        (Some(x), Some(y)) if window_pos_is_usable(x, y) => {
            window::Position::Specific(Point::new(x as f32, y as f32))
        }
        _ => window::Position::Centered,
    };
    (size, position)
}

/// A7：跨标签正则替换的后台回报载荷——逐项 `(页 id, 发起时该页的内容版本, 该页的替换结果)`。
/// 版本是 P343 补的：`busy` 不挡编辑（`apply_edit` 只挡 `active_load`），后台算着的时候
/// 那一页可能又被改过，旧结果整文覆盖就会吃掉那些改动 ⇒ 落地前先比版本，对不上就跳过。
/// 起名字是因为裸写这层嵌套会被 clippy `type_complexity` 拒收。
pub(crate) type CrossTabRegexResults = Vec<(u64, u64, Result<(String, usize), String>)>;

#[derive(Debug, Clone)]
enum Message {
    /// 编辑器按键编辑（字符、删除、移动……）
    Edit(EditOp),
    /// 控件层通知：光标/选区变了（刷新状态栏）
    EditorNavChanged,

    /// P125：Insert 切换覆写/插入模式（每页独立，不入注册表）
    ToggleOverwrite,
    /// P126：切换当前页只读锁定（Ctrl+R）
    ToggleReadOnly,
    /// P126：资源管理器定位当前文件所在文件夹（Ctrl+Shift+V）
    OpenContainingFolder,
    /// P126：切换全屏（F11；全屏期间窗口几何不记忆）
    ToggleFullscreen,
    /// P386：向运行时问过"最早那个窗口"（＝本应用唯一的主窗口）之后的回报。
    /// `None` = 问不到窗口 ⇒ 挂起的那次切换整份作废。
    MainWindowResolved(Option<window::Id>),
    /// P126：切换窗口置顶（F9）
    ToggleAlwaysOnTop,
    /// P129：打开/切换/关闭命令面板（目标模式；同模式再按 = 关闭）
    PaletteToggled(crate::state::PaletteMode),
    /// P129：面板查询串变化（重置选中行）
    PaletteInputChanged(String),
    /// P129：面板选中行移动（true = 向下）
    PaletteMove(bool),
    /// P129：执行面板当前选中项并关闭
    PaletteExecute,
    /// P129：鼠标点击面板某行 = 选中并立即执行
    PalettePick(usize),
    /// 打开或切换命令面板（文件历史模式由 PaletteToggled 统一处理）
    FileRestorePrevious,
    /// 历史面板选中「恢复此版本」后的请求（版本 ID）
    HistoryRestoreRequested(String),
    /// 历史面板选中「只读查看副本」后的请求（版本 ID）
    HistoryPreviewRequested(String),
    /// 只读副本读取结束（成功得到内容与来源，或失败）。
    HistoryPreviewFinished {
        version_id: String,
        outcome: crate::state::HistoryPreviewOutcome,
    },
    /// 恢复任务结束（含原生确认框取消、读盘/解码失败、成功得到的文档）。
    HistoryRestoreFinished {
        tab_id: u64,
        expected_version: u64,
        version_id: String,
        outcome: crate::state::HistoryRestoreOutcome,
    },
    /// 请求清空当前文件或全部文件历史（先弹确认框）。
    FileHistoryClearRequested(crate::state::HistoryClearScope),
    /// 清空任务结束（含确认框取消与失败）。
    FileHistoryClearFinished {
        scope: crate::state::HistoryClearScope,
        outcome: crate::state::HistoryClearOutcome,
    },
    /// P398：打开/关闭文档统计卡片（只读模态；打开那一刻现算一份读数）
    StatsToggled,
    /// P130：切换当前页文件监视（F8；tail 跟随日志场景）
    ToggleMonitorFile,
    /// P130：监视巡检拍（自我续期链，2s 一拍）
    MonitorTick,

    /// 复制当前选区到系统剪贴板（Ctrl+C；无选区时无操作）
    CopyRequested,
    /// 剪切 = 复制 + 删除选区（Ctrl+X；无选区时无操作）
    CutRequested,
    /// 请求读系统剪贴板（Ctrl+V），内容经 Pasted 回来
    PasteRequested,
    /// 剪贴板读取完成：**第一个参数是发起那次 Ctrl+V 的页 id**（P357，R-14 家族），
    /// 第二个是文本。按普通插入入文
    /// （换行归一由 insert_str 按文档主导行尾完成，P9 起不再在 app 层预处理）。
    /// ⚠️ id 不是装饰：`iced::clipboard::read()` 是一次异步往返，期间用户按
    /// `Ctrl+Tab` 或关掉那一页都完全可行，不带 id 的回报会把文本插进**另一页**。
    Pasted(u64, String),
    /// P319：从剪贴板历史面板取用第 N 条。载荷是**存储下标**而非过滤后的行号
    /// ——全文不进消息（一条几兆的历史会让每次投递抄一遍它），下标在
    /// [`Editpad::clip_history`] 上现取；越界按 no-op 处理。
    ClipPick(usize),

    /// 档3：把**本页**的语法高亮手动指定为 [`editpad_core::available_syntax_names`]
    /// 里第 N 个。载荷取下标而不是名字（与 ClipPick 同一口径：面板每帧重建条目，
    /// 把整张语法表的名字抄进消息就是每帧抄一遍）。越界按 no-op。
    ///
    /// 档3b 起这次指定会**记进设置**（[`editpad_core::syntax_override_write_key`] 给出
    /// 记在哪一类上：扩展名或整文件名），未命名页无处可记 ⇒ 只作用本页。
    SyntaxPick(usize),

    /// 档3b：取消**这一类文件**的手动指定，本页回到自动判定那三层。
    /// 不带载荷是有意的：要撤的是哪一类，从当前页的路径现算——条目只带展示串，
    /// 把路径抄进每帧重建的 Vec 就是每帧抄一遍。
    SyntaxAutoDetect,

    /// P308：正文右键菜单——载荷 = 打开瞬间的指针位置（窗口系坐标）
    EditorContextMenu(f32, f32),
    /// P308：收起正文右键菜单（点菜单外 / Esc / 切页）
    EditorContextMenuClosed,
    /// P308：菜单项动作——先收起自己再转交内层消息
    /// （菜单项因此不必各自记一份「收起」）
    EditorCtxCommand(Box<Message>),

    OpenRequested,
    /// F1 / 菜单「使用手册」：打开随包本地手册，缺失时退回在线文档。
    OpenManual,
    FileChosen(Option<PathBuf>),
    /// 后台加载进度：(任务 id, 已读字节, 总字节)
    LoadProgress(u64, u64, u64),
    /// 用户取消在途装载（进度行按钮）。
    CancelLoad,
    /// 第二实例转发路径后的窗口前置：延时 60ms 再补 `gain_focus`。
    FocusMainWindow(window::Id),
    /// 后台加载完成：(任务 id, (rope 直入的文档, 嗅探样本, 编码标签))。
    /// P19 起携带 Document，不再有全量 String 中转；
    /// P22 起附带解码头部样本供语言嗅探
    Loaded(
        u64,
        Result<(editpad_core::Document, String, String), String>,
    ),
    SaveRequested,
    SaveAsRequested,
    /// P402：全部保存——所有置脏的**命名页**逐页串行落盘（未命名页只能走
    /// 另存为，跳过并在汇总里点名）。同一时刻仍只允许一次落盘（busy 闸）。
    SaveAllRequested,
    /// 另存为对话框回报：(发起页 id, 选中的目标路径)。
    /// ⚠️ 必须带页 id：对话框在途期间切页不被 busy 挡（`Ctrl+Tab` 那几条路径
    /// 没有 busy 守卫），按「回报时刻的活动页」写就会把另一页改名并按它的内容
    /// 覆写目标文件（与 `Saved`／`TabAutosaved` 按 id 归账同一条纪律）。
    SaveTargetChosen(u64, Option<PathBuf>),
    /// 保存完成：(发起页 id, 落盘内容的内容版本号, 结果)（P18 版本守卫；
    /// P67 起成功分支携带编码落盘的附带信息，如 GBK 不可映射字符告警）。
    /// P146：按页 id 归账——保存异步期间切页/关页曾把账目记到「完成时刻
    /// 的活动页」上，错清别页置脏标记。
    Saved(u64, u64, Result<editpad_core::EncodeNotice, String>),
    /// 标签页保存完成（「保存并关闭」流程用）：(页 id, 快照版本, 结果)
    TabSaved(u64, u64, Result<(), String>),
    /// 普通保存到提交点时发现目标被外部修改：写盘已中止，页保持置脏并进入外部修改队列。
    SaveConflict(u64),
    /// 另存为在提交点发现目标被外部修改：未提交待定路径/编码，未覆盖目标。
    SaveAsConflict(u64),
    /// 「保存并关闭」链在提交点发现目标被外部修改：不关页，内容仍保留。
    TabSaveConflict(u64),
    /// 自动保存完成（P63 载荷扩展）：(页 id, 快照版本, 调度时页路径,
    /// 结局)。版本不符 = 期间又有编辑，不清脏；页 id 解析不到 = 页已被
    /// 关（账目整条丢弃）；结局四分见 [`AutosaveOutcome`]。
    TabAutosaved(u64, u64, PathBuf, AutosaveOutcome, u64),
    /// P67：状态栏「编码」标签点开的弹出菜单开关
    ToggleEncodingMenu,
    /// P67：状态栏「行尾」标签点开的弹出菜单开关
    ToggleEolMenu,
    /// P67：以指定编码保存当前页（记住偏好并立即走保存管线）
    SaveWithEncoding(editpad_core::SaveEncoding),
    /// M1/E3：打开「按编码重新打开」的九编码选择器（编码菜单/文件菜单/命令面板共用）
    ReopenEncodingMenu,
    /// M1/E3：当前页按指定编码强制重开；脏页先登记确认，干净页直接起后台加载
    ReopenEncodingWith(editpad_core::TextEncoding),
    /// M1/E3：确认放弃未保存改动并按已记录的目标编码重新打开
    ConfirmEncodingReopen,
    /// M1/E3：取消重开确认（不读盘、不改正文/编码/撤销状态）
    CancelEncodingReopen,
    /// P67：把当前页行尾统一转换为目标风格（可撤销的文档编辑）
    ConvertEol(editpad_core::LineEnding),
    /// 手动从磁盘重新加载当前命名页（不依赖外部改动提示条）。
    ReloadFromDisk,
    /// 脏页手动重新加载的确认：放弃未保存改动并从磁盘重读。
    ConfirmReloadFromDisk,
    /// 取消脏页手动重新加载确认。
    CancelReloadFromDisk,

    FindToggled,
    /// 查找浮层拖动：光标移动（窗口坐标；`on_move` 层每帧上报）
    FindCursorMoved(Point),
    /// 查找浮层拖动开始（按住卡片顶部拖动条）
    FindDragStart,
    /// 查找浮层拖动结束（左键松开；`on_release` 不捕获事件，不影响正文拖拽）
    FindDragEnd,
    /// 双击拖动条：浮层位置复位到默认（窗口中间偏上）
    FindDragReset,
    /// P153：正文内容被左键按下（自绘控件内、非浮层区域）——查找栏开着时
    /// 让查找框转半透明，把被遮挡的正文让出来（见 `Editpad::find_dimmed`）
    EditorBodyPressed,
    /// P153：查找卡片被点击（卡片内任意未被内部控件消费的按下，含拖动条
    /// 与空白处）——半透明态复位为不透明
    FindBoxPressed,
    FindQueryChanged(String),
    FindNext,
    FindPrev,
    CaseToggled(bool),
    /// 整词匹配开关（命中前后均非词字符；正则模式下不参与）
    WholeWordToggled(bool),
    ReplaceQueryChanged(String),
    ReplaceCurrent,
    /// P70：正则模式的「替换当前」（对当前命中做 $1 展开替换）
    ReplaceCurrentRegex,
    ReplaceAll,
    /// A7（功能队列②）：对**全部打开的标签页**执行同一条件的全部替换。
    /// 只读页跳过并在摘要里点名，未命中页一个字节都不动。
    ReplaceAllInTabs,
    /// P148：正则「全部替换」后台计算完成——替换本体曾同步跑在 UI 线程，
    /// 回溯引擎对病态模式 + 大文档会冻结整个应用（回溯限制的是单次尝试
    /// 步数，全文逐位置尝试的总量无界）
    /// P342：带**发起页 id 与发起时版本**——`busy` 既不挡切页（三条切页臂没有 busy 守卫）
    /// 也不挡编辑（`apply_edit` 只挡 `active_load`），所以"回报内容与发起时刻必然一致"
    /// 并不成立：按活动页落地会把 A 页算出的整份替换文写进 B 页，同页连打几字也会被这份旧结果覆掉。
    ReplaceAllRegexDone(u64, u64, Result<(String, usize), String>),
    /// A7：跨标签正则替换的后台回报，按**页 id**（不是下标，关页会漂移）逐项
    /// 投递；每项独立成败，报错的那一项不落地。后两个数是发起时跳过的
    /// 只读页数与"未处理"页数——回报时才有依据拼出完整摘要。
    ReplaceAllTabsRegexDone(CrossTabRegexResults, usize, usize),
    /// 后台查找扫描完成：(任务序号, 命中表)。序号过期的结果直接丢弃（P10）。
    /// P301：载荷是**造好的** [`FindHitTable`]（连同「能否按行二分」的判定），
    /// 那趟 O(表长) 判序发生在后台扫描线程，不在 UI 线程。
    FindScanDone(u64, FindHitTable),
    /// P70：正则模式开关（开启/关闭都会触发重扫）
    RegexToggled(bool),
    // ---------- A8：在文件中查找（设计 docs/find-in-files-design.md） ----------
    /// FIF 模式开关：开启 = 打开查找栏 + 目录取当前页所在目录并立即
    /// 扫描；关闭 = 取消在途扫描并收起面板（与查找全部面板同槽互斥）
    FindInFilesToggled,
    /// 「浏览…」触发目录选择对话框（open/save 同款 busy 包裹）
    FifBrowseFolder,
    /// 「浏览…」选定目录（None = 用户取消对话框，不动现有目录）
    FifDirPicked(Option<PathBuf>),
    /// 在文件中查找的包含/排除模式编辑（触发重扫与原预览作废）
    FifIncludeChanged(String),
    FifExcludeChanged(String),
    /// 后台目录扫描完成：(任务序号, 结果, 是否封顶截断, 未完成匹配的文件数)。
    /// 序号过期丢弃；末项是正则运行期错误（回溯超限）的文件数，与零命中不同义
    FifScanDone(u64, Vec<crate::find_scan::FileHits>, bool, usize),
    /// 点击结果面板某文件的某条命中：已开页切换跳转，未开页装载后跳转
    FifGoto(usize, usize),
    /// 对当前 FIF 结果做一次**只读**替换预览（不落盘）
    FifPreviewReplace,
    /// 替换预览完成：(代次, 统计)。代次过期直接丢弃
    FifReplacePreviewDone(u64, crate::find_scan::FifReplacePreview),
    /// 预览确认后的「全部替换」：只处理预览报告里可替换的文件（逐文件
    /// `.bak` 备份 + 原子保存）
    FifReplaceAll,
    /// 全部替换完成：(代次, 落盘统计)。代次过期直接丢弃
    FifReplaceAllDone(u64, crate::find_scan::FifReplaceApplied),
    // ---------- 行操作扩充 + 查找全部（第 62 轮） ----------
    /// 「查找全部」结果面板开关（数据源 = 既有后台扫描的全量命中表）
    FindAllToggled,
    /// 点击结果面板第 `index` 条：选中该命中并滚动到可见
    FindAllGoto(usize),
    // ---------- 第 63 轮：插入日期时间 / 复制路径与文件名 ----------
    /// 复制完整路径到剪贴板：None = 活动页（热键），Some(i) = 第 i 页
    /// （标签右键菜单）。未命名页给状态栏提示不写剪贴板。
    CopyFilePath(Option<usize>),
    /// 复制文件名（含扩展名）到剪贴板，作用域口径同上
    CopyFileName(Option<usize>),
    // ---------- 第 64 轮：恢复上次关闭 / 行注释切换 ----------
    /// 恢复最近一次关闭的命名页（会话内记忆栈，不跨重启）；栈空 no-op
    ReopenLastClosedFile,
    /// 行注释切换（Ctrl+Q，前缀按语法查表）
    // （走 EditOp::ToggleLineComment，无独立消息）
    /// 设置：显示空白字符覆盖标记（第 64 轮，外观页）
    SettingsShowWhitespaceToggled(bool),
    /// 设置：显示行尾符标记（第 64 轮，外观页）
    SettingsShowLineEndingsToggled(bool),
    /// 设置：自动换行（软换行）开关（第 73 轮 ⑯，外观页；开启即生效：
    /// 正文按视口折行、水平滚动隐藏、列块禁用）
    SettingsWordWrapToggled(bool),
    /// 设置：缩进参考线开关（P132，外观页；默认开）
    SettingsIndentGuidesToggled(bool),
    /// P322（功能队列①）：设置——多行粘贴按光标行缩进对齐（外观页；**默认关**，
    /// 关着时粘贴与引入本设置前逐字节相同）
    SettingsPasteAlignIndentToggled(bool),
    /// P449（路线图 B11）：设置 → 外观「打字时自动补齐括号」开关。生效点在
    /// `apply_edit` 的 `EditOp::TypedPair` 那一臂（读的是这份设置，不在每页镜像
    /// 一份状态，与 P322 粘贴对齐同口径）。
    SettingsAutoPairToggled(bool),
    /// P458（语言适配档5）：设置 → 外观「回车补一档缩进」开关。生效点在
    /// `apply_edit` 的 `E::Enter` 那一臂（读的是这份设置，与 P449 同口径：
    /// 不在每页 EditorCore 镜像一份状态，镜像就是第二份真值）。
    SettingsSmartIndentToggled(bool),
    /// B12（功能队列⑤）：变更历史行边条开关（纯绘制，全标签页即时生效）
    SettingsChangeStripToggled(bool),
    /// 设置：右缘标尺列步进（P132，外观页；0 = 关，±4 步进，上限
    /// core::settings::MAX_EDGE_COLUMN）
    SettingsEdgeColumnDelta(i32),
    /// M2/I1：设置 → 外观「制表符宽度」步进（0 = 自动，1..=16 显式列数）。
    /// I1 只保存/落盘偏好，不改动现有编辑与渲染。
    SettingsTabWidthDelta(i32),
    /// M2/I1：设置 → 外观「Tab 行为」循环：自动 → 制表符 → 空格。
    SettingsTabBehaviorCycled,
    /// M2/I1：命令面板/热键用的常用宽度循环：自动 → 2 → 4 → 8。
    CycleTabWidth,
    /// M2/I1：命令面板/热键用的 Tab 行为循环（与设置按钮同一链路）。
    CycleTabBehavior,
    // ---------- P134：每页显示覆盖（路线图 C7） ----------
    /// Ctrl+滚轮：当前页字号覆盖步进（不动全局默认、不落盘；随会话快照）
    TabFontSizeDelta(f32),
    /// 查看菜单：清除当前页字号覆盖（回到跟随全局；无覆盖时禁用）
    TabFontSizeReset,
    /// 查看菜单：当前页自动换行三态循环（跟随全局 → 本页开 → 本页关
    /// → 跟随全局）
    TabWrapOverrideToggled,
    /// Ctrl+点击链接（P133，路线图 E2）：URL/file URI 外开，文件路径
    /// 内开（可选 `:行号` 跳行）
    LinkClicked(editor::LinkTarget),
    /// 设置：保存时备份模式循环切换（第 64 轮 ⑭，none→simple→
    /// timestamped→none，仿关窗行为的三态按钮）
    SettingsBackupModeToggled,
    // ---------- B9 列编辑器对话框（路线图 B9 Phase 2） ----------
    /// 开/关对话框（F6 / 编辑菜单 / 背板点击关闭共用；打开前置守卫 =
    /// 非 busy 且当前页有列块且未开软换行，拒绝时状态栏提示）
    ColumnEditorToggled,
    /// 文本/序号两模式切换
    ColumnEditorModeToggled,
    /// 草稿编辑（文本/起始/步长/补零宽四个输入框共用 String 载荷）
    ColumnEditorTextChanged(String),
    ColumnEditorStartChanged(String),
    ColumnEditorStepChanged(String),
    ColumnEditorWidthChanged(String),
    /// 进制循环切换：十进制→十六进制→二进制→八进制→十进制
    ColumnEditorBaseCycled,
    /// 十六进制字母大小写开关
    ColumnEditorHexUpperToggled,
    /// 确认：校验草稿 → 生成文本 → 关闭对话框 → 走 EditOp::InsertText
    /// 进列块插入管线（撤销/书签/失效汇点/busy/只读全继承）
    ColumnEditorConfirmed,
    // ---------- 第 69 轮：顶部菜单栏 ----------
    /// 菜单栏第 `idx` 个菜单开/关（槽位序号见 `chrome::MENU_BAR_SLOTS`，
    /// 名称数组在 `view::menubar`；再次点击同项关闭，点背板/Esc 走
    /// BarsDismissed）
    MenuToggled(usize),
    /// 指针在菜单栏条上移动（浮层菜单锚点数据源，仿标签条 P39 模式）
    MenubarHovered(Point),
    /// 菜单浮层背板被点击：落点在菜单栏条带内 = 切换到该菜单（主流
    /// 横移手感），否则收起（第 70 轮，位置取 MenubarHovered 最近值）
    MenubarPressed,
    /// 顶部菜单项动作：先收起菜单，再转交内层消息。所有 `menubar_panel`
    /// 条目统一走这一层，避免某个动作把下拉菜单留在弹窗或正文后面。
    MenubarCommand(Box<Message>),

    /// 可见区高亮缺档超内联预算，请求安排后台分批补建（P12）。
    /// 同代在途时应用层幂等跳过，重复发布无害。
    HighlightPaveNeeded,

    // ---------- 多标签（P21） ----------
    /// 新建空标签页（Ctrl+T）
    NewTab,
    /// 第 76 轮：标签条右侧空白区被左键点击（连点两次 = 新建标签页）。
    /// 现有标签按钮自身不产生本消息（其 on_press 是 SwitchTab）——双击
    /// 现有标签仍走 P65 重命名语义，互不干扰。
    TabStripBlankPressed,
    /// 切到下一个标签页（Ctrl+Tab，循环）
    SwitchTabNext,
    /// 切到上一个标签页（Ctrl+Shift+Tab，循环）
    SwitchTabPrev,
    /// 切换到第 `i` 个标签页（标签条点击）
    SwitchTab(usize),
    /// 请求关闭当前标签页：干净即关；置脏则先弹放弃确认条
    CloseTabRequest,
    /// 确认放弃第 `idx` 页的更改并关闭（P21 骨架版唯一出口；
    /// 「保存后关闭」随完整版补齐）
    ConfirmCloseTabDiscard(usize),
    /// 取消标签页关闭确认
    CancelCloseTab,
    /// 保存第 `idx` 页并在成功后关闭（P21 完整版；未命名页不支持）
    CloseTabSave(usize),

    // ---------- 标签右键菜单（P28） ----------
    /// 在第 `idx` 个标签页上打开右键菜单（标签按钮外包 mouse_area 捕获右键；
    /// 左键仍由内部 button 消费，切换不受影响）。P39 起菜单为浮层，
    /// 打开时以最近指针位置为锚点。
    TabContextMenu(usize),
    /// 收起右键菜单（选中单项 / Esc / 点菜单外 / 切换标签时）
    TabContextMenuClosed,
    // ---------- 浮层弹窗定位（P39/P40） ----------
    /// 指针在标签条区域内移动（右键菜单锚点的数据源；仅标签条挂了
    /// on_move，消息量与悬停频率同量级，可忽略）
    CursorMoved(Point),
    /// P112：指针进入/离开第 `idx` 个页签（页签胶囊悬停底色的数据源；
    /// None = 已离开页签）。纯 UI 态不落盘；页签被关闭/移除时由关闭
    /// 路径一并清空，越界下标一律复位为 None。
    TabHovered(Option<usize>),
    /// 窗口逻辑尺寸变化（浮层贴边钳制的依据；启动时 winit 也会发一次）
    ViewportResized(f32, f32),
    /// P102：窗口被移动（逻辑坐标）——记录到设置并节流落盘
    WindowMoved(Point),
    /// 固定/取消固定第 `idx` 页：固定页豁免单页与批量关闭
    TogglePinTab(usize),
    /// 菜单「保存」：切到第 `idx` 页并复用既有活动页保存流
    /// （v1 决策：右键保存先切页，Saved 回报/最近文件/转码提示全部走活动页语义）
    SaveTabFromMenu(usize),
    /// 菜单「另存为/重命名」：切到第 `idx` 页；命名页走就地重命名输入框
    /// （P55），未命名页保留另存为对话框兜底（§3 P28 第 2 条）
    RenameOrSaveAsTab(usize),
    /// 就地重命名的输入框变化（纯 UI 态；提交时才校验与落盘）
    TabRenameInputChanged(String),
    /// 就地重命名提交：校验名称 → 磁盘改名 → 页路径/戳/最近文件迁移
    TabRenameCommitted,
    /// 就地重命名取消（× 按钮 / Esc），一切保持原状
    TabRenameCancelled,
    /// 关闭第 `idx` 页（CloseTabRequest 的参数化版本：置脏弹既有确认条，
    /// 固定页拒绝并提示）
    CloseTabAt(usize),
    /// 关闭除第 `keep` 页以外的全部非固定页（任一目标置脏 → 先聚合确认）
    CloseOtherTabs(usize),
    /// 关闭第 `from` 页右侧的全部非固定页（同上）
    CloseTabsRight(usize),
    /// 批量关闭确认条「放弃更改并关闭」：统一放弃目标列表各页并移除
    ConfirmBatchCloseDiscard,
    /// 取消批量关闭确认条
    CancelBatchCloseTabs,
    /// 切换 Markdown 预览面板（仅当前语法为 Markdown 时生效；P22 第三批）
    PreviewToggled,
    /// 复制预览代码块：载荷是规范化的代码正文（非空块末尾带换行）。
    MdCopyCode(String),
    /// 点击预览大纲项：滚动到当前显示的对应顶层标题块。
    MdJumpToHeading {
        block: usize,
        slug: String,
    },
    /// 命令面板/自赋键入口：打开当前 Markdown 的标题跳转列表。
    MdHeadingPalette,
    /// 命令面板/自赋键入口：打开围栏代码块的语言选择。
    MdCodeLangPalette,
    /// 预览滚动位置变化：供大纲高亮当前章节（y/max_y 来自 scrollable）。
    MdPreviewScrolled {
        y: f32,
        max_y: f32,
    },
    /// 光标闪烁心跳（打磨项）：翻转闪烁相位并触发重绘
    CaretTick,
    /// 周期快照心跳节拍（P31）：巡检置脏页，把内容有变化的页增量写进
    /// 快照区（自我续期链；至多一个提交在途）
    SnapshotHeartbeatTick,
    /// 周期快照心跳提交完成（P31）：按派发时刻的逐页计划回填账目
    HeartbeatDone(HeartbeatOutcome),
    /// 格式化 JSON（Ctrl+Shift+F，仅当前语法为 JSON 时生效；P22 第二批）
    FormatJson,
    /// 后台高亮铺建进度：(代次, 已铺检查点档位累计数)
    HlPaveProgress(u64, u64),
    /// 后台高亮铺建完成：(代次, 推进后的高亮器)。期间编辑过（换代）
    /// 则整体丢弃，缺口由下一帧重新评估续排（P12）。高亮器装箱：
    /// 该分支载荷远大于其余消息，装箱后整枚消息按值传参不再放大。
    HlPaved(u64, u64, Box<editpad_core::LazyHighlighter>),

    GotoToggled,
    GotoInputChanged(String),
    GotoSubmit,

    RecentsToggled,
    RecentSelected(String),
    /// P20：清空最近文件记录（写回空表并立即落盘）
    RecentsCleared,
    /// Esc 关闭全部浮动栏
    BarsDismissed,
    /// Esc 键的完整语义：有浮层/裁决在场时先收起（同 `BarsDismissed`）；
    /// 空场时＝关窗，与点窗口「×」走同一条关窗路径（未保存页仍由确认条
    /// 把门，快照直退模式照旧直退）。
    EscapePressed,

    // ---------- 启动会话恢复（P30） ----------
    /// 崩溃恢复提示条「恢复」：按清单重建上次的标签页集合（含脏页内容）
    SessionRecoverAccepted,
    /// 崩溃恢复提示条「丢弃」：连快照一起丢（P29 放弃语义同族），空白起步
    SessionRecoverDiscarded,

    // ---------- 待载入页（恢复时超内存预算的未保存页） ----------
    /// 重试载入指定页（按当前内存预算重新判定）；不足时只更新提示条。
    DeferredLoadRequested(u64),
    /// 用户明确确认后，绕过本次预算检查载入该页（单页超限的唯一出口）。
    DeferredLoadAnyway(u64),
    /// 请求丢弃：先切到二次确认提示条，不立即删。
    DeferredDiscardRequested(u64),
    /// 二次确认后的真正丢弃：移除待载入页，快照交下一拍 GC。
    DeferredDiscardConfirmed(u64),
    /// 收起待载入页提示条（不改变该页状态）。
    DeferredPromptDismissed,

    /// 窗口关闭请求（X 按钮/Alt+F4）：dirty 时转确认条，否则直接关窗
    CloseRequested(window::Id),
    /// 确认条「保存并关闭」：落盘成功（Saved(Ok)）后执行真正的窗口关闭
    ConfirmSaveAndClose,
    /// 确认条「放弃更改」：直接关窗
    DiscardAndClose,
    /// 确认条「取消」：留在应用
    CancelClose,
    /// 文件拖入窗口：按打开流程加载
    FileDropped(PathBuf),
    /// P103：弹出命令行排队中的下一个文件并按打开流程加载（boot 首发，
    /// 每次 Loaded 结算后续排——加载管线同一时刻只承接一个任务，多个
    /// 命令行文件必须串行；队列见 [`Editpad::pending_cli`]）
    OpenNextCliFile,
    /// 单实例转发轮询取到的待开路径（P210：轮询在桥接线程做，**只有真取到
    /// 路径才发这一条**，不再有每 400ms 一次的空拍消息；见 `tick_stream`）
    PendingOpenPaths(Vec<PathBuf>),
    /// 深浅主题切换（写回设置）
    ThemeToggled,
    /// 设置页主题按钮：浅色 → 深色 → 跟随系统 → 浅色。
    ThemePreferenceToggled,
    /// iced 报告的系统明暗变化。
    SystemThemeChanged(iced::theme::Mode),
    /// 高对比度配色变化（Windows 后台轮询只在变化时发）。
    HighContrastChanged(Option<HighContrastColors>),
    /// 系统减少动画偏好变化（目前由 Windows 后台轮询通知）。
    ReduceMotionChanged(bool),
    /// P155：下拉框选中项（`pick_list` 按选项类型发消息，故单列一档，
    /// 由 update 解包转 `Message::apply_language` 并带上完整语言信息）。
    LanguageOptionSelected(editpad_core::LangOption),
    /// P154 兼容入口：界面语言循环切换（中文简体 → English → …）。
    /// 下拉框（`LanguageOptionSelected`）上线后设置页不再用它，而键盘侧
    /// **没有**给它登记热键（`hotkeys.rs` 里没有 language 条目）⇒ 现在的构造点
    /// 只有测试，故 dead_code 豁免；哪天要恢复"按键切语言"，补的是热键登记，
    /// 不是把这句注释改成"键盘路径在用"。
    #[allow(dead_code)]
    LanguageToggled,
    /// 字号增减（±2.0，clamp 后写回设置并即时生效）
    FontSizeDelta(f32),
    /// P313：字号复位到规范默认（Ctrl+Shift+0 与「查看 → 重置缩放」共用；
    /// 增量要到运行期才知道，故单独一条消息而不是复用 FontSizeDelta 的常数）
    ZoomResetDefault,
    // ---------- P318：书签列表面板 ----------
    /// 面板开关（命令面板入口；面板非模态，正文照常编辑）
    BookmarksToggled,
    /// 点某一行：光标跳到该**逻辑行**（0 起；换算与夹紧交给 jump_to_line）
    BookmarkGoto(usize),
    /// 某一行的「×」：只摘这一条书签
    BookmarkRemoveAt(usize),
    // ---------- P316：无默认键的命令（命令面板/未来赋键的入口） ----------
    // 三条"翻转当前态"的包装消息：`dispatch_action` 是纯函数（只有 id 与
    // 修饰键），拿不到 settings 现值，所以"取反"必须留在应用层做——
    // 菜单项也改走这三条，避免同一个开关两种写法。
    /// 翻转自动换行
    ToggleWordWrap,
    /// 翻转「显示空白字符」
    ToggleWhitespace,
    /// 翻转「显示行尾符」
    ToggleLineEndings,

    // ---------- 设置弹窗（P27） ----------
    /// 打开/关闭设置弹窗（busy 时禁开；Esc 与关闭按钮退出）
    SettingsToggled,
    /// 自动保存开关（P18）翻转，写回设置
    SettingsAutosaveToggled(bool),
    /// 本地文件历史开关翻转（只停新捕获，不删除已有历史）
    SettingsFileHistoryToggled(bool),
    /// 自动保存防抖秒数增减（±1，clamp 后写回）
    SettingsAutosaveDelayDelta(i32),
    /// 「记住最近文件」开关（P20）翻转，写回设置
    SettingsRememberRecentToggled(bool),
    /// 会话快照总开关（P29）翻转，写回设置
    SettingsSnapshotsToggled(bool),
    /// 启动会话恢复开关（P30）翻转，写回设置
    SettingsRememberSessionToggled(bool),
    /// 关窗行为切换：快照直退 ↔ 每次询问（P29），写回设置
    SettingsExitModeToggled,
    /// 周期快照心跳间隔秒数增减（±5，clamp 后写回；P31）
    SettingsIntervalDelta(i32),

    // ---------- 字体选择（P34） ----------
    /// 设置弹窗选中一个系统字体族（名字来自启动期枚举清单），写回设置
    SettingsFontSelected(String),
    /// 回退默认等宽字体（settings.font_family = None）
    SettingsFontReset,
    /// 设置弹窗的字体过滤输入框变化（仅影响列表展示，不落盘）
    FontFilterChanged(String),
    // ---------- 本地诊断 ----------
    /// 设置→关于：把版本、构建、平台与本地日志尾部复制到剪贴板。
    CopyDiagnosticsRequested,
    /// 设置→关于：创建并打开实例数据目录下的 logs 文件夹。
    OpenLogFolderRequested,

    // ---------- 设置弹窗分类导航（P47，侧栏分类风格） ----------
    /// 侧栏选中一个分类页（同时清空搜索词，离开搜索态——同款语义）
    SettingsPageSelected(SettingsPage),
    /// 侧栏搜索框变化：内容区跨分类过滤命中行（纯 UI 态，不落盘）
    SettingsSearchChanged(String),

    // ---------- 热键可重映射（P62） ----------
    /// 设置热键页「修改」：进入捕获态，下一个可作热键的按键成为新组合
    HotkeyCaptureStarted(&'static str),
    /// 捕获态收到一个规范组合串：校验冲突后写映射并持久化
    HotkeyCaptureKey(String),
    /// 捕获态取消（Esc 在 update 内直接清除；此变体供测试/将来 UI × 按钮用）
    #[cfg_attr(not(test), expect(dead_code))]
    HotkeyCaptureCancel,
    /// 热键页「全部恢复默认」：清空重映射表（全默认组合）并持久化
    HotkeysResetAll,
    /// 订阅转发的原始按键（P62：分发挪到 update——重映射表与捕获态
    /// 必须读活状态，订阅闭包捕获会陈旧）
    KeyPressed(keyboard::Key, keyboard::Modifiers),

    // ---------- 外部修改检测（P50） ----------
    /// 窗口重新获得焦点：巡检各命名页的 (mtime, size) 戳，外部已改的
    /// 干净活动页静默重载，其余弹提示条由用户裁决
    WindowFocused,
    /// 提示条「重新加载」：放弃该页未保存内容并从磁盘重读（P220：携带页 id）
    ConfirmExternalReload(u64),
    /// 提示条「忽略」：以当前磁盘状态重记时间戳，直到下次再变不再提示（页 id）
    IgnoreExternalChange(u64),
    /// 提示条「全部忽略」（聚合态）：队列内所有页一律重记时间戳并收条
    IgnoreAllExternalChanges,
}

// ---------- 后台查找扫描（P10） ----------

// ---------- 高亮后台分批补建（P12） ----------

/// P6 编码知情权（P67 口径升级）：保存前后编码不一致 = 发生不可逆转换，
/// 必须告知；用户在状态栏主动选择的目标编码不再视为「意外转码」。
/// `unmappable` = 有字符无法用目标编码表示（已按 `&#N;` 写入），优先告警。
/// 返回需要展示的提示；None 表示无需提示。
fn transcode_notice(
    lang: editpad_core::Lang,
    original_encoding: &str,
    target_label: &str,
    unmappable: bool,
) -> Option<String> {
    use editpad_core::Key as K;
    if unmappable {
        return Some(K::NoticeEncodeSubstituted.text(lang).to_owned());
    }
    if original_encoding.is_empty() || original_encoding == target_label {
        return None;
    }
    match (original_encoding, target_label) {
        ("UTF-8(BOM)", "UTF-8") => Some(K::NoticeBomLost.text(lang).to_owned()),
        (from, to) => Some(format!(
            "{}{from}{}{to}{}",
            K::NoticeTranscoded.text(lang),
            K::NoticeTranscodedMiddle.text(lang),
            K::NoticeTranscodedSuffix.text(lang)
        )),
    }
}

/// P67：行尾风格的短标签（状态栏/提示用）。
fn eol_label(ending: editpad_core::LineEnding) -> &'static str {
    match ending {
        editpad_core::LineEnding::CrLf => "CRLF",
        editpad_core::LineEnding::Lf => "LF",
        editpad_core::LineEnding::Cr => "CR",
    }
}

// ---------- Markdown 预览面板（P22 第三批） ----------

// ---------- 字体一致性（P33） ----------

// ---------- 多开内存护栏（P21，§3 P19 总则第 2 条） ----------

// ---------- 标签右键菜单（P28） ----------

// ---------- 周期快照心跳（P31） ----------

/// 把「OS 线程干活 → 结果桥回异步端」收成一处（P211，体检项 O-8）。
///
/// 关键是**等待端 `await` 而不是 `std::sync::mpsc::Receiver::recv()`**：
/// `Task::perform` 的 future 跑在 futures 线程池（规模 ≈ 逻辑核数）上，阻塞
/// recv 会把一个 worker 整段占住。查找框每敲一键就排一条链，12 键/秒足以把
/// worker 占满——同一个池还承载着加载流、心跳与自动保存，表现出来就是「大
/// 文件加载和心跳提交被排队」（第 149 轮记过同病根）。工作线程照旧起：防抖
/// 期内被作废的任务醒来即退出，线程本身不是这一项的成本重点。
///
/// `Err` 当且仅当工作线程没能送出结果（panic 到断链，或接收端已随 future
/// 一起 drop）——与各调用点此前 `recv()` 报错分支同口径，兜底值由调用方定。
pub(crate) async fn await_on_thread<T, F>(work: F) -> Result<T, &'static str>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx.await.map_err(|_| "工作线程未送回结果")
}

/// 心跳提交的后台驱动：OS 线程执行 write-ahead 写序（经 [`await_on_thread`]
/// 桥接，等待端不再占住执行器 worker）。线程意外终止也必须回报失败——账目
/// 作废后下一拍全量重试，「内容不丢失」不允许静默断链。
async fn drive_heartbeat(payload: HeartbeatPayload) -> Message {
    // 派发时刻的文档在写盘成功后成为各页的新影子；在途编辑期间旧影子不
    // 变，下一拍 diff 旧影子到新 live 会把在途改动补进新段。
    let committed: Vec<(usize, editpad_core::Document)> = payload
        .plan
        .iter()
        .filter_map(|entry| {
            payload
                .pages
                .get(entry.man_idx)
                .map(|page| (entry.man_idx, page.page.doc.clone()))
        })
        .collect();
    let HeartbeatPayload {
        dir,
        pages,
        active,
        next_untitled,
        keeping,
        lang,
        plan,
        rev,
    } = payload;
    let result = await_on_thread(move || {
        editpad_core::snapshot::write_heartbeat_session(
            &dir,
            &pages,
            active,
            next_untitled,
            &keeping,
        )
        .map_err(|e| e.message(lang))
    })
    .await
    .unwrap_or_else(|e| {
        // P155 取舍：心跳线程 panic 到断了 channel 才走到这里；与自动保存
        // 同口径固定取默认语言文案（不值得为不可达分支把 lang 透传下去）
        Err(format!(
            "{}{e}",
            editpad_core::Key::StHeartbeatThreadGone.text(editpad_core::Lang::default())
        ))
    });
    Message::HeartbeatDone(HeartbeatOutcome {
        plan,
        rev,
        committed,
        result,
    })
}

// ---------- 浮层弹窗几何与样式（P39/P40） ----------

// ---------- 热键系统（P62 可重映射） ----------

/// P55：重命名目标路径推导（纯函数可单测）——同目录下改名；空名/含
/// 路径分隔符/Windows 非法文件名字符 → None（调用方提示并保持输入态）。
/// 首尾空白裁剪（输入框手滑容忍）。
fn rename_target_path(old: &Path, new_name: &str) -> Option<PathBuf> {
    let name = new_name.trim();
    if name.is_empty() {
        return None;
    }
    if name
        .chars()
        .any(|c| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return None;
    }
    Some(old.with_file_name(name))
}

/// 双击判定时间窗（P65）：与 Windows 系统双击时长一致。同页两次左键
/// 间隔不超过此值即视为双击 → 触发就地重命名。
pub(crate) const TAB_DOUBLE_CLICK_MS: u64 = 500;

/// 双击判定（纯函数可单测，P65）：同一页、且距上次点击不超过
/// [`TAB_DOUBLE_CLICK_MS`]。无记录/换页/超时都不算。
fn is_double_click(
    last: Option<(usize, std::time::Instant)>,
    idx: usize,
    now: std::time::Instant,
) -> bool {
    last.is_some_and(|(i, at)| {
        i == idx && now.duration_since(at).as_millis() as u64 <= TAB_DOUBLE_CLICK_MS
    })
}

// ---------- 第 76 轮：应用 Logo（P71 用户自定义 ICO → 标签栏渲染） ----------

/// P55/P64：标签就地重命名输入框的唯一 id。视图侧 text_input 挂同一
/// id；进入重命名态时聚焦 + 全选（iced::widget::operation 对该 id 的
/// 操作在下一帧视图含输入框后生效），用户可直接键入覆盖预填旧名。
pub(crate) fn rename_input_id() -> iced::widget::Id {
    iced::widget::Id::new("editpad-tab-rename")
}

/// P129：命令面板查询输入框的固定 id——打开时经 operation::focus
/// 自动聚焦（P64 重命名输入框同款手法）。
pub(crate) fn palette_input_id() -> iced::widget::Id {
    iced::widget::Id::new("editpad-palette-input")
}

/// 取外部修改比对戳 (mtime, size)：元数据或 mtime 不可得（文件已被删/
/// 平台不支持）时返回 None（调用方按「无从比对」处理）。
fn file_stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?;
    Some((mtime, meta.len()))
}

/// P445：磁盘上的只读属性（Windows 的 `FILE_ATTRIBUTE_READONLY`／Unix 的
/// 属主写位）。与 Ctrl+R 的手动锁定是两回事——这份是文件自带的，改前打开时
/// 不看它，于是只读文件一路可编辑，直到保存失败才出声，期间的改动全落空。
///
/// 读不到元数据（刚被删等）按「不是只读」处理：这条链误报的代价是挡住正常
/// 编辑，漏报的代价只是少一次提示，而保存失败那条路本来就会出声。
fn file_is_read_only(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.permissions().readonly())
}

/// 外部修改判定（纯函数可单测）：记录与当前都已知且 (mtime, size) 任一
/// 分量变化即视为外部修改（size 兜底 FAT 系 2s 粒度的 mtime 盲区）；
/// 记录缺失 = 从未记录，不判定；当前缺失 = 文件已被外部删除，同样算
/// 修改（提示用户；此时重载会得到明确的打开失败提示）。
fn file_changed_externally(
    recorded: Option<(std::time::SystemTime, u64)>,
    current: Option<(std::time::SystemTime, u64)>,
) -> bool {
    match (recorded, current) {
        (Some((rm, rs)), Some((cm, cs))) => rm != cm || rs != cs,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

// ---------- 模块声明（P60 自 main.rs 拆分：纯移动零行为变更） ----------
// update.rs = 消息处理/保存/加载/订阅；view.rs = 视图/面板/浮层；
// settings_ui.rs = 设置弹窗类型与中性样式；tests.rs = 应用层测试。
// ---------- Phase 2b（第 82 轮）：自本文件拆出的模块 ----------
mod load;
use load::*;
mod find_scan;
use find_scan::*;
mod highlight_pave;
use highlight_pave::*;
mod md_preview;
use md_preview::*;
mod fonts;
use fonts::*;
mod session;
use session::*;
mod tab;
use tab::*;
mod autosave;
use autosave::*;
mod heartbeat;
use heartbeat::*;
mod state;
use state::*;
mod system_appearance;
use system_appearance::*;
mod chrome;
// P446：壳层中性样式自 settings_ui.rs 纯移动拆出
mod chrome_styles;
use chrome::*;
// P153：查找卡片的「点击观察层」（内容消费了按下事件也要能观察到）。
mod press_observer;
pub(crate) use press_observer::PressObserver;
mod hotkeys;
use hotkeys::*;
mod icon;
use icon::*;

mod settings_ui;
mod single_instance;
#[cfg(test)]
mod tests;
mod update;
mod view;

use settings_ui::SettingsPage;
