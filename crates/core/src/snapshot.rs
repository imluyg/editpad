//! 会话快照底座（P29）：把「退出时未保存的标签页」写进快照区，
//! 配合清单文件形成可恢复的会话记录——P30 启动恢复 / P31 周期心跳的共同底座。
//!
//! **写序 = 先页文件、后清单**（write-ahead，§3 P29 第 2 条）：清单是提交点。
//! 页文件名带代次前缀（`s{代次}-t{页序}.snap`），新旧会话互不覆盖——
//! 任何中间时刻崩溃，磁盘上要么是旧清单完整、要么是新清单完整，
//! 绝不出现「清单说有页而内容缺半截」；半截代次只留孤儿文件，
//! 下次成功提交时被统一回收。
//!
//! 磁盘配额是内存预算总则的姊妹条款：快照总量超限按最旧优先淘汰
//! （本会话引用的文件永不淘汰）；明文快照的隐私风险对齐 P20 先例，
//! 由设置层 `enable_snapshots` 总开关兜底。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::document::Document;
use crate::error::CoreError;
use crate::saver::save_document_atomic;
use crate::snapshot_delta::{
    apply_deltas, decode_segment, diff_documents, encode_segment, DeltaError, DELTA_MAX_BYTES,
};

/// 快照目录名（位于配置目录下）：`%APPDATA%\editpad\snapshot\`。
pub const SNAPSHOT_DIR_NAME: &str = "snapshot";
/// 会话清单文件名：快照区的提交点。
pub const MANIFEST_NAME: &str = "session.toml";
/// base 整页快照文件名后缀：`s{generation}-t{index}.snap`。
const PAGE_SUFFIX: &str = ".snap";
/// 增量段文件名后缀：`s{generation}-t{index}.dlt`（与 base 同代、不同后缀）。
const SEGMENT_SUFFIX: &str = ".dlt";

/// 快照总量配额（字节）：超过即按最旧优先淘汰页文件（§3 P29 第 5 条）。
/// 与 app 多开内存护栏的 256 MiB 对齐：当前会话内容受内存护栏约束，
/// 因此活动页快照总量也有同一上界，配额不再是远小于可打开文档的软目标。
pub const SNAPSHOT_QUOTA_BYTES: u64 = 256 * 1024 * 1024;
/// 单页参与常规定时心跳（P31）的大小上限：更大的页不进入 10 秒级
/// 心跳巡检（防大文档反复全量落盘）；更大的页改走低频快照，
/// 超过 [`IDLE_HEARTBEAT_MAX_PAGE_BYTES`] 的页只在退出时写。
pub const HEARTBEAT_MAX_PAGE_BYTES: u64 = 16 * 1024 * 1024;
/// 大页低频快照的单页上限：与快照总量配额一致。多开内存护栏阻止打开更大的
/// 单页，因此配额内的当前会话页都能获得低频心跳保护。
pub const IDLE_HEARTBEAT_MAX_PAGE_BYTES: u64 = SNAPSHOT_QUOTA_BYTES;
/// 大页从最后一次内容改动到允许空闲路径低频快照所需的静止秒数。
pub const IDLE_HEARTBEAT_MIN_IDLE_SECS: u64 = 30;
/// 大页在持续编辑、始终达不到空闲阈值时，距离首次未快照改动的最长等待秒数。
/// 到点后即使仍在编辑也会强制写一拍整页快照，保证异常退出丢失窗口有界。
pub const IDLE_HEARTBEAT_FORCE_SECS: u64 = 180;
/// 大页增量段累计字节的压实下限；实际阈值是 `max(该值, base 字节数 / 8)`。
/// 达到后下一次心跳写整页新 base 并清空 `journal`。
pub const JOURNAL_COMPACT_MIN_BYTES: u64 = 8 * 1024 * 1024;
/// 单页增量段数量上限；达到上限后下一次心跳写整页新 base。
pub const JOURNAL_MAX_SEGMENTS: usize = 64;

/// P31：单页是否参与本轮心跳重写（代次去重 + 大小节流的合并判定，
/// 纯函数便于测试）。
///
/// * 只覆盖**置脏**页——干净页的内容就在磁盘原件里，快照区无需副本；
/// * 大小节流：估算字节（app 层传 rope 真实字节数）超过
///   [`HEARTBEAT_MAX_PAGE_BYTES`] 的页不进常规定时心跳；大页改走
///   [`idle_heartbeat_page_selected`] 的空闲/强制低频路径，超上限的页只在
///   退出时随全量提交落盘（§3 P29 第 5 条的 IO 保护）；
/// * 代次去重：内容版本自上次心跳快照后没有推进（`last_snapshotted ==
///   Some(current)`）的页跳过——这是「仅写有变化的页」的判定核心；
///   从未参与过心跳的页（None）一律视为有变化。
pub fn heartbeat_page_selected(
    dirty: bool,
    approx_bytes: u64,
    last_snapshotted_version: Option<u64>,
    current_version: u64,
) -> bool {
    dirty
        && approx_bytes <= HEARTBEAT_MAX_PAGE_BYTES
        && last_snapshotted_version != Some(current_version)
}

/// 大页是否参与本轮**低频**心跳快照。
///
/// 常规心跳每秒都巡检大页会反复全量落盘，因此把大于
/// [`HEARTBEAT_MAX_PAGE_BYTES`] 的置脏页留到内容停止变化至少
/// [`IDLE_HEARTBEAT_MIN_IDLE_SECS`] 后再写；持续编辑时若从首次未快照改动起
/// 已过 [`IDLE_HEARTBEAT_FORCE_SECS`] 也强制写一拍。写入仍走同一份原子提交、
/// 页文件和清单。单页超过 [`IDLE_HEARTBEAT_MAX_PAGE_BYTES`] 时仍不写周期快照。
///
/// `last_snapshotted_version` 的去重语义与常规定时心跳一致：同一内容版本
/// 只有第一拍落盘。
pub fn idle_heartbeat_page_selected(
    dirty: bool,
    approx_bytes: u64,
    last_snapshotted_version: Option<u64>,
    current_version: u64,
    idle_secs: u64,
    unsnapshotted_secs: Option<u64>,
) -> bool {
    dirty
        && approx_bytes > HEARTBEAT_MAX_PAGE_BYTES
        && approx_bytes <= IDLE_HEARTBEAT_MAX_PAGE_BYTES
        && last_snapshotted_version != Some(current_version)
        && (idle_secs >= IDLE_HEARTBEAT_MIN_IDLE_SECS
            || unsnapshotted_secs.is_some_and(|secs| secs >= IDLE_HEARTBEAT_FORCE_SECS))
}

/// 单个标签页的会话元数据（内容在 `file` 指向的页快照里）。
///
/// 字段口径与 app 层一致：光标行/列 0 基；滚动为像素值；
/// `path == None` 即未命名页（kind 的两种取值由此派生，不单设字段）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionTab {
    /// 打开文件的完整路径；None = 未命名页。
    #[serde(default)]
    pub path: Option<String>,
    /// 未命名页序号（P25 全局单调口径），启动恢复时延续编号。
    #[serde(default)]
    pub untitled_num: Option<u64>,
    /// 该页退出时有未保存改动（= 内容快照存在且有效）。
    #[serde(default)]
    pub dirty: bool,
    /// base 整页快照文件名（相对快照目录）；干净页为 None。
    #[serde(default)]
    pub file: Option<String>,
    /// 增量段文件名列表（相对快照目录），按重放顺序排列；`file` 是 base。
    /// 缺省/空 = 没有增量（0.2.0 及更早清单的语义）。序列化时为空不写出，
    /// 使小页/普通清单保持旧文本形态。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub journal: Vec<String>,
    /// 光标行（0 基）。
    #[serde(default)]
    pub cursor_line: usize,
    /// 光标列（0 基）。
    #[serde(default)]
    pub cursor_col: usize,
    /// 垂直滚动位置（像素）。
    #[serde(default)]
    pub scroll_top: f32,
    /// 水平滚动位置（像素）。
    #[serde(default)]
    pub scroll_left: f32,
    /// P134：本页自动换行覆盖（None = 跟随全局设置；C7 随会话保存）。
    #[serde(default)]
    pub wrap_override: Option<bool>,
    /// P134：本页字号覆盖（None = 跟随全局设置；C7 随会话保存）。
    #[serde(default)]
    pub font_size_override: Option<f32>,
    /// P260：**退出时该页所对应磁盘文件的编码标签**（与 loader 嗅探标签、
    /// `SaveEncoding::label` 同口径）。
    ///
    /// 为什么必须入清单：app 侧的转码知情判据是
    /// 「原编码标签为空**或**与原编码相同 ⇒ 不提示」（`main.rs` 的
    /// `transcode_notice`）。快照内容恒为 UTF-8 落盘，改前恢复链把这个标签
    /// 写死成 `"UTF-8"` ⇒ 一个 GBK 文件崩一次再保存时"原编码 == 目标编码"
    /// 恒成立，**那句注释承诺的「知情权随下次保存归一」结构性放不出来**，
    /// 文件被无声转成 UTF-8 且没有回退路径。
    ///
    /// `#[serde(default)]`：旧清单读不出该字段时退回 `None`，行为与改前一致。
    #[serde(default)]
    pub encoding_label: Option<String>,
    /// P260：该页退出时的**保存目标编码**（用户在 P67 编码菜单里显式选过
    /// 的那个；None = 未选过，落盘按默认 UTF-8）。存在标签字符串而不是枚举，
    /// 是为了让未知/未来新增的编码名降级成 `None` 而不是让整份清单解析失败。
    #[serde(default)]
    pub save_encoding: Option<String>,
    /// P444：该页退出时的**磁盘比对戳**（app 侧 `Tab::file_stamp` 的可序列化
    /// 形态：mtime 秒 + 纳秒 + 字节数）。
    ///
    /// 为什么必须入清单：app 的两道外部修改守卫（显式保存拦截 P63、自动保存
    /// 拒写）都以「记录缺失 ⇒ 无从比对 ⇒ 放行」为口径。改前恢复链不回填这一
    /// 戳，于是崩前那份磁盘戳随进程一起没了：崩期间第三方改了文件，重启后
    /// 第一次写盘（自动或手动）都会无声覆盖对方内容——正是守卫本要拦的那件事。
    /// 回填后守卫照常比较：清单戳 ≠ 现盘戳 ⇒ 保存被拦下、进 P52 提示条交裁决。
    ///
    /// `#[serde(default)]`：旧清单读不出该字段时为 None，app 侧降级成
    /// 「按恢复时刻的磁盘现戳记账」（比改前的「不记」仍然前进一格）。
    #[serde(default)]
    pub disk_stamp: Option<DiskStamp>,
}

/// 磁盘比对戳在清单里的表示：`(mtime 秒, mtime 纳秒, 字节数)`。
///
/// 三分量都是整数 ⇒ TOML 数组同质，`to_string_pretty` 不会因混合类型失败。
/// 秒用 `u64`（`SystemTime` 早于纪元的时间不入账，见
/// [`disk_stamp_to_record`]），现实 mtime 远小于 `i64::MAX`，序列化不溢出。
pub type DiskStamp = (u64, u32, u64);

/// 把 app 的 `(mtime, 长度)` 戳折成可入账形态。
///
/// 纪元之前的时间（`duration_since` 失败）返回 None：宁可少一条守卫线索，
/// 也不给清单写一个读不回来的负值。
pub fn disk_stamp_to_record(stamp: (SystemTime, u64)) -> Option<DiskStamp> {
    let (mtime, len) = stamp;
    let since = mtime.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    Some((since.as_secs(), since.subsec_nanos(), len))
}

/// [`disk_stamp_to_record`] 的逆运算：还原成可直接与 `file_stamp()` 比较的
/// `(SystemTime, 长度)`。
///
/// 只做**无损还原**——比较语义必须落在 `SystemTime` 恒等上，故这里不收任何
/// 粗化表示（截到毫秒会让「还原戳 vs 现盘戳」恒不等 ⇒ 每次保存都误报）。
/// 纳秒越界（手改/损坏清单）与纪元溢出都返回 None，由调用方降级处理。
pub fn disk_stamp_from_record(record: DiskStamp) -> Option<(SystemTime, u64)> {
    let (secs, nanos, len) = record;
    if nanos >= 1_000_000_000 {
        return None;
    }
    let since = std::time::Duration::new(secs, nanos);
    SystemTime::UNIX_EPOCH
        .checked_add(since)
        .map(|mtime| (mtime, len))
}

/// 会话清单：一次快照的提交点。存在且可解析 = 有会话可恢复（P30 消费）；
/// 缺失或损坏一律按无会话处理。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionManifest {
    /// 快照代次：与本清单引用的全部页文件名前缀一致。
    pub generation: u64,
    /// 各标签页（顺序 = 标签条顺序）。
    pub tabs: Vec<SessionTab>,
    /// 退出时的活动页下标。
    pub active: usize,
    /// 未命名页编号计数器（P25），恢复时延续单调性、不复用号码。
    #[serde(default)]
    pub next_untitled: u64,
    /// 正常收尾标记（P30 孤儿检测判据）：false = 上次异常退出
    /// （P31 心跳写的中间清单即此形态），应弹恢复提示而非静默还原。
    #[serde(default)]
    pub clean_exit: bool,
}

/// 一次待写入会话的单页输入：`tab` 为元数据，`doc` 为内容。
///
/// `doc` 由调用方以 rope 结构共享克隆传入（O(1)），仅 `tab.dirty`
/// 为真时会被读取并分块原子落盘（全程无全文 String）。
#[derive(Debug, Clone)]
pub struct SessionPage {
    pub tab: SessionTab,
    pub doc: Document,
}

/// 默认快照目录；拿不到数据目录时返回 None（功能自动降级）。
/// P102：实例隔离——数据根目录按 exe 路径哈希分出实例（Windows 上
/// `%APPDATA%\editpad\instances\<实例键>\snapshot\`），每份拷贝各搞
/// 各的数据，见 [`crate::paths`]。
pub fn snapshot_dir() -> Option<PathBuf> {
    crate::paths::data_root().map(|d| d.join(SNAPSHOT_DIR_NAME))
}

/// 新代次号：纳秒级时钟。同进程连续多次快照 / 多进程并发都不会撞号。
fn fresh_generation() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1) // 时钟倒退的极端情形给个非零值，避免与解析逻辑纠缠
}

/// base 整页快照文件名：`s{代次}-t{页序}.snap`。
fn page_file_name(generation: u64, index: usize) -> String {
    format!("s{generation}-t{index}{PAGE_SUFFIX}")
}

/// 增量段文件名：`s{代次}-t{页序}.dlt`（与 base 同代，不同后缀）。
fn segment_file_name(generation: u64, index: usize) -> String {
    format!("s{generation}-t{index}{SEGMENT_SUFFIX}")
}

/// 按指定后缀解出代次号；非法命名/别的后缀返回 None。
fn parse_generation_with_suffix(file_name: &str, suffix: &str) -> Option<u64> {
    let rest = file_name.strip_prefix('s')?;
    let body = rest.strip_suffix(suffix)?;
    let dash = body.find("-t")?;
    let (gen_str, tail) = body.split_at(dash);
    let index_str = tail.strip_prefix("-t")?;
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(gen_str) || !all_digits(index_str) {
        return None;
    }
    gen_str.parse().ok()
}

/// base 整页文件判据（`.snap`）；`tab.file` 与 `discard_session` 用它。
fn parse_page_generation(file_name: &str) -> Option<u64> {
    parse_generation_with_suffix(file_name, PAGE_SUFFIX)
}

/// 页快照 base 文件名的生成侧判据（只认 `s<digits>-t<digits>.snap`）。
/// app 用它判断「置脏页是否真有一份可保留的快照引用」。
pub fn is_page_snapshot_name(file_name: &str) -> bool {
    parse_page_generation(file_name).is_some()
}

/// 增量段判据（`.dlt`）；`tab.journal` 的每一项都必须过它。
fn parse_segment_generation(file_name: &str) -> Option<u64> {
    parse_generation_with_suffix(file_name, SEGMENT_SUFFIX)
}

/// 快照资产判据（GC/配额）：base 与增量段都算。
fn parse_snapshot_asset(file_name: &str) -> Option<u64> {
    parse_page_generation(file_name).or_else(|| parse_segment_generation(file_name))
}

/// 把一代会话写进快照目录（write-ahead，见模块注释）。返回写入的清单
/// （含分配的代次号与各页的实际快照文件名）。
///
/// 保证语义：任何一步失败都不碰旧清单——磁盘上仍保持上一个完整会话；
/// 已写出的半截页文件留待下次成功提交时被 GC 回收。
pub fn write_session(
    dir: &Path,
    pages: &[SessionPage],
    active: usize,
    next_untitled: u64,
) -> Result<SessionManifest, CoreError> {
    let entries: Vec<HeartbeatPage> = pages
        .iter()
        .map(|page| HeartbeatPage {
            page: page.clone(),
            write: HeartbeatWrite::Full,
        })
        .collect();
    write_session_at(
        dir,
        fresh_generation(),
        &entries,
        active,
        next_untitled,
        // 退出流结构上没有保护名单：这一步换掉的是清单本身，崩溃前那份会话
        // 从此再无持有者——保住它的页文件也没有人会去读（"恢复提示挂着时
        // 该不该允许退出"是另一件事，不在本条口径内）。
        WriteMode::Full,
    )
}

/// 心跳提交里单页的写入意图。
///
/// 旧接口是一个 `rewrite: bool`；扩成枚举是为了让大页能请求“追加一段增量”。
/// `Reuse` 同时覆盖两种旧语义：
/// * 版本未变 → 调用方已把旧 `file`/`journal` 预填进 `SessionTab`，本轮不重写；
/// * 超限节流页 → 调用方没有预填 `file`，只记账、不落内容（读侧按
///   「置脏而无文件」解释为无可用快照，恢复时跳过并汇总提示）。
#[derive(Debug, Clone)]
pub enum HeartbeatWrite {
    /// 本轮不写内容（沿用页上已填的 `file`/`journal`，或只记账）。
    Reuse,
    /// 保留页上已填的 `file`/`journal` 引用，既不重写内容也不清空：
    /// 供内容不在内存里的待载入页在心跳与退出流中持续受 GC 保护。
    /// `file` 缺失或不是合法的页快照名时退回整页写（绝不放弃写盘）。
    Pin,
    /// 写整页新 base `s{代次}-t{页序}.snap`，并清空 `journal`。
    Full,
    /// 尝试追加一段增量：与 `shadow`（上次已提交状态）做单 hunk diff；
    /// 写入 `s{代次}-t{页序}.dlt` 并追加到 `journal`。
    /// 没有合法 base/journal、hunk 超过 [`DELTA_MAX_BYTES`]、累计段超过上限、
    /// 段数到顶或文档相对 base 缩水过半时，自动回退为 [`HeartbeatWrite::Full`]。
    Delta {
        /// 上次已提交状态的文档（base + 现有 `journal` 重放后的内容）。
        shadow: Document,
    },
}

/// P31 心跳增量提交的单页输入。`page.tab` 里的 `file`/`journal` 是
/// **本轮不重写内容时**要沿用的旧引用（由调用方按页上的心跳账目预填）；
/// `Full`/`Delta` 会覆盖它们（`Delta` 是追加）。
pub struct HeartbeatPage {
    pub page: SessionPage,
    /// 本轮对该页的写入意图。
    pub write: HeartbeatWrite,
}

/// P31 心跳增量提交：与 [`write_session`] 相同的 write-ahead 写序与失败
/// 原子性，两处差异——
///
/// * 清单以 `clean_exit = false` 落盘：运行中的中间态，正是 P30 孤儿检测
///   的判据（崩溃/杀进程后启动弹「未保存的工作区」恢复条）；
/// * **逐页意图**由 [`HeartbeatPage::write`] 表达：整页新 base、追加增量段、
///   复用旧引用、只记账。复用的旧代名与段文件由 GC 与配额护栏按「清单引用」
///   保护，不会被当作残留回收。
///
/// `keeping` ＝**新清单不引用、但此刻仍然有用**的快照资产名（页文件与增量段；
/// 生产里只有一种来源：崩溃恢复提示还挂着时，内存里那份旧清单引用的文件）。
/// 心跳每拍都在写新代次，而那份旧清单的持有者在应用状态里、不在磁盘上——
/// 不传这个名单，回收就会把用户点〔恢复〕时要读的内容删掉（第 248 轮）。
pub fn write_heartbeat_session(
    dir: &Path,
    pages: &[HeartbeatPage],
    active: usize,
    next_untitled: u64,
    keeping: &[String],
) -> Result<SessionManifest, CoreError> {
    write_session_at(
        dir,
        fresh_generation(),
        pages,
        active,
        next_untitled,
        WriteMode::Heartbeat { keeping },
    )
}

/// 退出流（`clean_exit = true`）的逐页意图版本：与 [`write_session`] 相同的
/// 全量语义，但尊重 [`HeartbeatWrite::Pin`]——待载入页只把既有快照文件引用
/// 写进清单、不重写内容（内容不在内存里，写空页会把它抹掉）。其余意图一律
/// 按 [`HeartbeatWrite::Full`] 处理，与 `write_session` 一致。
pub fn write_session_with_pins(
    dir: &Path,
    pages: &[HeartbeatPage],
    active: usize,
    next_untitled: u64,
) -> Result<SessionManifest, CoreError> {
    write_session_at(
        dir,
        fresh_generation(),
        pages,
        active,
        next_untitled,
        WriteMode::Full,
    )
}

/// 提交模式：普通全量（退出流） vs 心跳增量（运行中周期巡检）。
///
/// 逐页写入意图在 [`HeartbeatPage::write`]；这里只区分“整份退出清单”与
/// “心跳清单”，并携带心跳之外的 `keeping` 保护名单。
#[derive(Debug, Clone, Copy)]
pub(crate) enum WriteMode<'a> {
    /// 置脏页一律写整页新 base 并清空 `journal`；清单 `clean_exit = true`。
    Full,
    /// 心跳：按 [`HeartbeatPage::write`] 逐页执行；清单 `clean_exit = false`。
    Heartbeat {
        /// 新清单之外仍需保护的快照资产名（页文件 + 增量段）。
        keeping: &'a [String],
    },
}

/// [`write_session`] 的可注入代次版本：测试用固定代次即可预判全部
/// 页文件名，从而精确构造「第 N 页写盘失败」等中间态场景。
pub(crate) fn write_session_at(
    dir: &Path,
    generation: u64,
    pages: &[HeartbeatPage],
    active: usize,
    next_untitled: u64,
    mode: WriteMode<'_>,
) -> Result<SessionManifest, CoreError> {
    fs::create_dir_all(dir).map_err(|source| CoreError::Write {
        path: dir.to_path_buf(),
        source,
    })?;

    // 写序前半：全部置脏页先各自原子落盘。任何一页失败即整体放弃。
    let mut tabs = Vec::with_capacity(pages.len());
    for (index, entry) in pages.iter().enumerate() {
        let page = &entry.page;
        let mut tab = page.tab.clone();
        // 防御性消毒：滚动值理论上恒有限（clamp 层已保证）。这里求的是
        // **两条分支产出一致**——坏值不该因为走哪条分支而时有时无。
        // ⚠️ 更正旧注释：「混入 NaN 会让整个清单序列化失败」不成立，实测
        // toml 0.8 会把 nan 原样写出读回（见 heartbeat_reuse_branch_sanitizes_
        // geometry_too 那条用例的 left: NaN），所以消毒不是防失败而是防脏值。
        if !tab.scroll_top.is_finite() {
            tab.scroll_top = 0.0;
        }
        if !tab.scroll_left.is_finite() {
            tab.scroll_left = 0.0;
        }
        let forced_full = HeartbeatWrite::Full;
        let write = match mode {
            // 退出流（Full）仍默认重写每页整页；唯一例外是调用方明确标成
            // Pin 的页（待载入页只挂既有快照引用，内容不在内存里）。
            WriteMode::Full => match &entry.write {
                HeartbeatWrite::Pin => &entry.write,
                _ => &forced_full,
            },
            WriteMode::Heartbeat { .. } => &entry.write,
        };
        if tab.dirty {
            match write {
                // file/journal 由调用方按旧心跳账目预填（或留空 = 超限节流只记账）
                HeartbeatWrite::Reuse => {}
                // Pin：不写内容、不改引用；前提是 file 是合法的页快照名。
                // 没有合法引用时退回整页写（写当前文档），绝不放弃写盘。
                HeartbeatWrite::Pin => {
                    let has_valid_base = tab
                        .file
                        .as_deref()
                        .is_some_and(|n| parse_page_generation(n).is_some());
                    if !has_valid_base {
                        write_full_page(dir, generation, index, &page.doc, &mut tab)?;
                    }
                }
                HeartbeatWrite::Full => {
                    write_full_page(dir, generation, index, &page.doc, &mut tab)?;
                }
                HeartbeatWrite::Delta { shadow } => {
                    let appended =
                        try_append_segment(dir, generation, index, &mut tab, shadow, &page.doc)?;
                    if !appended {
                        write_full_page(dir, generation, index, &page.doc, &mut tab)?;
                    }
                }
            }
        } else {
            tab.file = None;
            tab.journal.clear();
        }
        tabs.push(tab);
    }

    // 提交点：清单原子替换。此前任何崩溃，磁盘上仍是旧会话。
    let manifest = SessionManifest {
        generation,
        tabs,
        active: active.min(pages.len().saturating_sub(1)),
        next_untitled,
        clean_exit: matches!(mode, WriteMode::Full),
    };
    let serialized = toml::to_string_pretty(&manifest).map_err(|e| CoreError::Write {
        path: dir.join(MANIFEST_NAME),
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()),
    })?;
    crate::saver::write_atomic(&dir.join(MANIFEST_NAME), serialized.as_bytes()).map_err(
        |source| CoreError::Write {
            path: dir.join(MANIFEST_NAME),
            source,
        },
    )?;

    // 提交成功后回收残留页文件（上一代 / 中途失败孤儿）；
    // 本清单引用的文件（含心跳复用的旧代名与增量段）受保护不回收。
    //
    // `keeping` 是**清单之外**还得活着的资产：崩溃恢复提示挂着时，内存里那份
    // 旧清单（`SessionManifest`）就是那些文件的唯一持有者——新清单不引用它们，
    // 而用户随时可能点〔恢复〕按名读回。回收只看"新清单引用了谁"就会把
    // 待恢复的内容删掉（第 248 轮定案 R-13 的第 1 条）。
    let keeping: &[String] = match mode {
        WriteMode::Full => &[],
        WriteMode::Heartbeat { keeping } => keeping,
    };
    let mut referenced: std::collections::HashSet<String> = std::collections::HashSet::new();
    for tab in &manifest.tabs {
        if let Some(file) = &tab.file {
            referenced.insert(file.clone());
        }
        referenced.extend(tab.journal.iter().cloned());
    }
    referenced.extend(keeping.iter().cloned());
    gc_stale_pages(dir, generation, &referenced);
    // 配额护栏：超限时按最旧优先淘汰。**名单直接把上面那份 `referenced` 递进去**
    // （它已含 `keeping`）——让护栏再去重读一遍刚写下的清单＝给同一件事开第二个
    // 真相源，而重读可能瞬时失败（占用／权限／坏档），失败旧实现按「没人引用」处理
    // ⇒ 删掉活会话正在用的页（池 ⑨＝P373）。淘汰与回收是两把刀，两把都喂同一份名单。
    enforce_quota_keeping(dir, SNAPSHOT_QUOTA_BYTES, &referenced);
    Ok(manifest)
}

/// 把一页整页写成本轮的新 base，并清空 `journal`（清空只改内存里的清单项；
/// 旧 base 与旧段由提交成功后的 GC 回收）。
fn write_full_page(
    dir: &Path,
    generation: u64,
    index: usize,
    doc: &Document,
    tab: &mut SessionTab,
) -> Result<(), CoreError> {
    let name = page_file_name(generation, index);
    save_document_atomic(&dir.join(&name), doc)?;
    tab.file = Some(name);
    tab.journal.clear();
    Ok(())
}

/// 尝试为已有 base 的置脏页追加一段增量。
///
/// 返回 `Ok(true)` = 已处理（写入了新段，或 shadow 与 current 完全相同时什么也不写）；
/// `Ok(false)` = 应回退为整页新 base（无合法 base/journal、hunk 过大、累计段超限、
/// 段数到顶、文档相对 base 缩水过半，或段编码超字节上限）。
fn try_append_segment(
    dir: &Path,
    generation: u64,
    index: usize,
    tab: &mut SessionTab,
    shadow: &Document,
    current: &Document,
) -> Result<bool, CoreError> {
    // 元数据来自调用方/上次清单：只按写侧同一判据收下，避免把带路径分隔符的
    // 名字写进清单（读侧另有同源校验，但写侧也不制造坏清单）。
    let Some(base) = tab.file.as_deref() else {
        return Ok(false);
    };
    if parse_page_generation(base).is_none() {
        return Ok(false);
    }
    if tab
        .journal
        .iter()
        .any(|name| parse_segment_generation(name).is_none())
    {
        return Ok(false);
    }

    let op = diff_documents(shadow, current);
    if op.changed_bytes() > DELTA_MAX_BYTES {
        return Ok(false);
    }
    // shadow == current：内容没变，不产生空段（清单沿用旧引用即可）。
    if op.remove == 0 && op.insert.is_empty() {
        return Ok(true);
    }
    let segment = match encode_segment(std::slice::from_ref(&op)) {
        Ok(bytes) => bytes,
        Err(DeltaError::TooLarge { .. }) => return Ok(false),
        Err(error) => {
            return Err(CoreError::Write {
                path: dir.join(segment_file_name(generation, index)),
                source: std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string()),
            })
        }
    };

    let base_bytes = fs::metadata(dir.join(base))
        .map(|meta| meta.len())
        .unwrap_or_else(|_| shadow.text_len_bytes() as u64);
    let existing_bytes: u64 = tab
        .journal
        .iter()
        .map(|name| fs::metadata(dir.join(name)).map(|m| m.len()).unwrap_or(0))
        .sum();
    if existing_bytes.saturating_add(segment.len() as u64)
        > JOURNAL_COMPACT_MIN_BYTES.max(base_bytes / 8)
    {
        return Ok(false);
    }
    if tab.journal.len() >= JOURNAL_MAX_SEGMENTS {
        return Ok(false);
    }
    if (current.text_len_bytes() as u64) < base_bytes / 2 {
        return Ok(false);
    }

    let name = segment_file_name(generation, index);
    crate::saver::write_atomic(&dir.join(&name), &segment).map_err(|source| CoreError::Write {
        path: dir.join(&name),
        source,
    })?;
    tab.journal.push(name);
    Ok(true)
}

/// 删除目录中不属于指定代次、也不被当前清单引用的页快照残留，
/// 返回删除的文件数。非页快照命名的文件一律不动（目录可能被用户另作他用）。
///
/// P31 起多带一个受保护名单：心跳复用的页文件带着旧代次前缀被新清单
/// 引用，「代次不同」不能再作为回收依据——引用关系才是活会话的真判据。
fn gc_stale_pages(
    dir: &Path,
    keep_generation: u64,
    protected: &std::collections::HashSet<String>,
) -> usize {
    let mut removed = 0;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(std::ffi::OsStr::to_str) else {
            continue;
        };
        match parse_snapshot_asset(name) {
            Some(gen) if gen == keep_generation || protected.contains(name) => {}
            // 守卫内完成删除（clippy collapsible_match 合并形态）：语义与
            // 「臂体内 if」完全一致——仅删除成功才计数。
            Some(_) if fs::remove_file(&path).is_ok() => removed += 1,
            Some(_) | None => {}
        }
    }
    removed
}

/// 读会话清单；缺失或损坏一律返回 None（按无会话处理，绝不 panic）。
/// 会话清单的读取结果（P348，池 ⑪）：**读不出 ≠ 不存在**。
///
/// 旧形状是 `read_to_string().ok()?` + `from_str().ok()` 两条失败都收敛成
/// `None`，调用侧于是把「坏清单」按「没有会话」处理＝静默空白启动。坏清单
/// 那种情况下，崩前未保存的页文件还躺在目录里，而唯一能对上「哪一页是哪个
/// 文件」的线索就是这份读不出的清单本身——下一次会话提交会覆写它。
#[derive(Debug, Clone)]
pub enum ManifestRead {
    /// 清单不存在（正常空白启动，不该打扰用户）。
    Absent,
    /// 清单存在但读不出：带回原始文本供调用方留档（读文件本身失败时为空串）。
    Broken { error: String, raw: String },
    /// 读得出的清单。
    Good(SessionManifest),
}

/// [`read_manifest_checked`] 的门面：只要「有没有可恢复的会话」这一维的调用方
/// 用它，坏清单同样得 `None`（既有契约，`missing_or_corrupt_manifest…` 用例钉着）。
pub fn read_manifest(dir: &Path) -> Option<SessionManifest> {
    match read_manifest_checked(dir) {
        ManifestRead::Good(manifest) => Some(manifest),
        _ => None,
    }
}

pub fn read_manifest_checked(dir: &Path) -> ManifestRead {
    let raw = match fs::read_to_string(dir.join(MANIFEST_NAME)) {
        Ok(text) => text,
        // 文件不存在才是「没有会话」；存在却读不动（占用/权限）跟损坏同档，
        // 都该让用户知道——静默当成没发生过，等于替用户决定了「不要了」
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return ManifestRead::Absent,
        Err(error) => {
            return ManifestRead::Broken {
                error: error.to_string(),
                raw: String::new(),
            }
        }
    };
    match toml::from_str::<SessionManifest>(&raw) {
        Ok(manifest) => ManifestRead::Good(manifest),
        Err(error) => ManifestRead::Broken {
            error: error.to_string(),
            raw,
        },
    }
}

/// 把读不出的清单**复制**一份留档，返回留档路径；`raw` 为空（清单内容都没
/// 读到）时不造文件、返回 None。
///
/// 用复制而不是改名：`session.toml` 归写侧管，读侧不该动它的存在性——下次
/// 启动仍要能看出「这里有一份坏清单」。同名内容已留过档就不重复造（每次启动
/// 都堆一份是噪音）；内容不同则追加序号（P148 时间戳备份同款收口）。
pub fn preserve_broken_manifest(dir: &Path, raw: &str) -> Option<PathBuf> {
    preserve_broken_bytes(dir, "session.corrupt", raw.as_bytes())
}

/// [`preserve_broken_manifest`] 的**字节版**：留档对象是原始字节，所以连"不是合法
/// UTF-8 的坏配置文件"也搬得走（P355 的 `config.corrupt.toml` 用的就是这一支）。
/// 收口与串版同一条：空输入不造文件、同内容不重复造、异内容追加序号——
/// 两处各写一份就会漂（CONTRIBUTING §7 孪生规矩），故串版只是门面。
pub fn preserve_broken_bytes(dir: &Path, stem: &str, bytes: &[u8]) -> Option<PathBuf> {
    if bytes.is_empty() {
        return None;
    }
    let mut seq = 0u32;
    loop {
        let path = if seq == 0 {
            dir.join(format!("{stem}.toml"))
        } else {
            dir.join(format!("{stem}-{seq}.toml"))
        };
        match fs::read(&path) {
            // 同一份坏内容只留一份档
            Ok(existing) if existing == bytes => return Some(path),
            Ok(_) => seq += 1,
            // 只有“确实不存在”才是可以占用的下一槽位。若同名目录、锁住或
            // 权限不可读的旧档占着这一格，fs::write 撞上去只会失败（旧实现
            // 直接返回 None，把坏清单/坏配置原文的备份彻底丢掉）；跳到下一
            // 序号，既有占用物原封不动。
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // 备份同样走原子写：写到一半失败不能留下半截 .toml 冒充
                // 完整留档，也不能覆盖同一份坏原文的其他候选。
                return crate::saver::write_atomic(&path, bytes).ok().map(|_| path);
            }
            Err(_) => seq += 1,
        }
    }
}

/// 一页快照的读取结果：`document` 为可用正文（base + 有效前缀段）；
/// `degraded` 表示有增量段缺失/损坏而只恢复到了较早状态；`detail` 记原因
/// （无内容可读时也可能有，供诊断/提示）。
#[derive(Debug, Clone)]
pub struct PageRestore {
    /// 读出的文档；None = base 不可用（单页失败，沿用既有跳过口径）。
    pub document: Option<Document>,
    /// 是否只恢复到了「base + 有效前缀段」（有段失败）。
    pub degraded: bool,
    /// 降级/失败原因。
    pub detail: Option<String>,
}

/// 读一页的完整内容快照（base + 增量段），并报告是否降级。
///
/// 文件名先过生成侧的同一判据：`file` 必须是 `.snap` 页文件名、`journal`
/// 每项必须是 `.dlt` 段文件名——清单是明文可编辑文件，`"../x.txt"` 或绝对
/// 路径会让 `dir.join(name)` 跳出快照目录，把别处的 UTF-8 文件当成「上次
/// 未保存的页（置脏）」呈现，用户一按保存（落点由同一 `path` 决定）就把
/// 那份文件覆写了。base 不可读按「内容缺失」处理（document=None）；段不可读
/// 则保留 base + 此前有效前缀并标 `degraded=true`（不整页丢弃）。
pub fn read_page_report(dir: &Path, tab: &SessionTab) -> PageRestore {
    let fail = |detail: String| PageRestore {
        document: None,
        degraded: false,
        detail: Some(detail),
    };
    let Some(name) = tab.file.as_deref() else {
        return PageRestore {
            document: None,
            degraded: false,
            detail: None,
        };
    };
    if parse_page_generation(name).is_none() {
        return fail(format!("页快照文件名不合法：{name}"));
    }
    let text = match fs::read_to_string(dir.join(name)) {
        Ok(text) => text,
        Err(error) => return fail(format!("页快照读取失败：{error}")),
    };
    let mut doc = Document::from_str(&text);
    for segment in &tab.journal {
        if parse_segment_generation(segment).is_none() {
            return PageRestore {
                document: Some(doc),
                degraded: true,
                detail: Some(format!("增量段文件名不合法：{segment}")),
            };
        }
        let bytes = match fs::read(dir.join(segment)) {
            Ok(bytes) => bytes,
            Err(error) => {
                return PageRestore {
                    document: Some(doc),
                    degraded: true,
                    detail: Some(format!("增量段 {segment} 读取失败：{error}")),
                }
            }
        };
        let ops = match decode_segment(&bytes) {
            Ok(ops) => ops,
            Err(error) => {
                return PageRestore {
                    document: Some(doc),
                    degraded: true,
                    detail: Some(format!("增量段 {segment} 损坏：{error}")),
                }
            }
        };
        if let Err(error) = apply_deltas(&mut doc, &ops) {
            return PageRestore {
                document: Some(doc),
                degraded: true,
                detail: Some(format!("增量段 {segment} 应用失败：{error}")),
            };
        }
    }
    PageRestore {
        document: Some(doc),
        degraded: false,
        detail: None,
    }
}

/// 读一页的内容快照（base + 增量段，有坏段时取有效前缀）；缺失/损坏/非 UTF-8
/// 返回 None——单页失败不得阻断整体恢复（§3 P30 第 6 条的读侧前提）。
/// 需要知道是否降级时用 [`read_page_report`]。
pub fn read_page(dir: &Path, tab: &SessionTab) -> Option<Document> {
    read_page_report(dir, tab).document
}

/// 清空整个快照区（「放弃更改并退出」= 连快照一起丢，§3 P29 第 4 条；
/// 以及总开关关闭后的清场，语义对齐 P20「只关开关不清数据等于没关」）。
/// 尽力而为：删不掉的条目忽略，不向上抛错。
pub fn clear_session(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

/// 〔丢弃〕一次崩溃恢复的清理：**只删这份被弃清单自己引用的页文件**。
///
/// 旧形状是调用 [`clear_session`]（`remove_dir_all`）。恢复提示挂着期间心跳照常
/// 提交当前会话（P339 那条），于是用户点〔丢弃〕本想丢掉崩前那一份，实际把
/// **当前会话**的页文件与清单一起删了；而内存里各页的 `heartbeat_snap` 仍指着
/// 刚被删掉的文件名，下一次提交就写出「清单说有、磁盘上没有」的记录。
///
/// 清单文件本身只在「磁盘上这份就是刚被弃掉的那一份」（代次相同）时才删——
/// 心跳已提交新清单时删掉它＝又把当前会话的保护丢了一次。读不出代次时不删
/// （P348 同规：「读不出」不等于「没有」）。
///
/// 结果两个计数怎么用见 [`DiscardOutcome`]。
pub struct DiscardOutcome {
    pub removed: usize,
    pub left: usize,
}

/// 〔丢弃〕的结果：`removed` = 真删掉的条目数；`left` = **想删而没删掉**的条目数
/// （页文件删除失败，加上"磁盘上这份就是被弃的那一份"却没删掉）。
///
/// `left` 才是调用方该出声的量。只看 `removed` 会把**部分失败**读成成功：清单删掉了
/// ⇒ 下次启动不再提示，而用户以为已经丢掉的那份正文还躺在盘上——这既是他"丢弃"这个
/// 动作没兑现，也是隐私残留；反过来清单没删掉时他下次又会被问一遍同一份会话。
/// 两种失败都不该静默。
pub fn discard_session(dir: &Path, discarded: &SessionManifest) -> DiscardOutcome {
    let mut removed = 0usize;
    let mut left = 0usize;
    let mut remove_asset = |name: &str| match fs::remove_file(dir.join(name)) {
        Ok(()) => removed += 1,
        // 「本来就不在」＝目的已达成，不算失败（清单可能指向已被 GC 淘汰的文件）
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(..) => left += 1,
    };
    for tab in &discarded.tabs {
        // 只认页/段文件名形态（与 GC/配额同一判据）：不给坏清单指到目录外留通道
        if let Some(name) = tab.file.as_deref() {
            if parse_page_generation(name).is_some() {
                remove_asset(name);
            }
        }
        for name in &tab.journal {
            if parse_segment_generation(name).is_some() {
                remove_asset(name);
            }
        }
    }
    let disk_is_the_discarded_one = matches!(
        read_manifest_checked(dir),
        ManifestRead::Good(m) if m.generation == discarded.generation
    );
    if disk_is_the_discarded_one {
        if fs::remove_file(dir.join(MANIFEST_NAME)).is_ok() {
            removed += 1;
        } else {
            left += 1;
        }
    }
    DiscardOutcome { removed, left }
}

/// 配额护栏：页快照总量超过 `cap_bytes` 时按修改时间从旧到新淘汰，
/// 直到回到限额以内。返回被淘汰的文件数。
///
/// `referenced` = **调用方手里那份权威保护名单**（谁还活着）。生产路径在
/// `write_session_at` 的提交点刚算出这份名单，隔两行就把同一个问题交给第二次
/// 磁盘读取＝同一件事两个真相源；而重读可能瞬时失败（占用／权限／坏档），旧实现
/// 把「读不出」当成「没有页被引用」，于是按 mtime 从最旧开始删掉**活会话正引用的**
/// 页文件（池 ⑨＝P373）。名单为空时（如公开门面 [`enforce_quota`]）仍按磁盘清单兜底。
pub fn enforce_quota_keeping(
    dir: &Path,
    cap_bytes: u64,
    referenced: &std::collections::HashSet<String>,
) -> usize {
    let mut protected: std::collections::HashSet<String> = referenced.iter().cloned().collect();
    match read_manifest_checked(dir) {
        ManifestRead::Good(m) => {
            protected.extend(m.tabs.iter().filter_map(|t| t.file.clone()));
            for tab in &m.tabs {
                protected.extend(tab.journal.iter().cloned());
            }
        }
        // 清单不存在＝磁盘上没有任何东西引用这些页，孤儿页该被淘汰（照旧执行）
        ManifestRead::Absent => {}
        // 有名单 ⇒ 名单就是权威值，坏清单不影响这一刀
        ManifestRead::Broken { .. } if !protected.is_empty() => {}
        // 清单存在却读不出，而调用方也没给名单＝「谁还活着」这件事**不可知**，
        // 此时只能按 mtime 猜；猜错就是不可逆地删掉正在用的页 ⇒ 这一拍什么都不删，
        // 下一次提交把清单重写好之后自然重试（超额只是暂时占盘，不丢内容）。
        ManifestRead::Broken { .. } => return 0,
    }

    // 不受保护页的 (修改时间, 大小, 路径)；受保护页只累计体积
    let mut evictable: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    let mut protected_bytes = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if parse_snapshot_asset(&name).is_none() {
            continue; // 清单与其他文件不参与淘汰
        }
        if protected.contains(&name) {
            protected_bytes += meta.len();
        } else {
            evictable.push((
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                meta.len(),
                dir.join(&name),
            ));
        }
    }

    // 最旧的先出局
    evictable.sort_by_key(|(mtime, _, _)| *mtime);
    let mut total: u64 = protected_bytes + evictable.iter().map(|(_, len, _)| *len).sum::<u64>();
    let mut removed = 0;
    for (_, len, path) in &evictable {
        if total <= cap_bytes {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total = total.saturating_sub(*len);
            removed += 1;
        }
    }
    removed
}

/// [`enforce_quota_keeping`] 的**无名单门面**：保护关系只能来自磁盘清单本身。
pub fn enforce_quota(dir: &Path, cap_bytes: u64) -> usize {
    enforce_quota_keeping(dir, cap_bytes, &std::collections::HashSet::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 统一落盘入口：工作区根 target/test-scratch（cargo clean 可回收）。
    fn scratch_dir(tag: &str) -> PathBuf {
        crate::test_scratch::path(&format!("snapshot-{tag}"))
    }

    fn page(tab: SessionTab, text: &str) -> SessionPage {
        SessionPage {
            tab,
            doc: Document::from_str(text),
        }
    }

    /// 整页写入意图的 HeartbeatPage（write_session_at 的 Full 路径测试用）。
    fn full_entry(page: SessionPage) -> HeartbeatPage {
        HeartbeatPage {
            page,
            write: HeartbeatWrite::Full,
        }
    }

    /// 「内容未变 → 复用旧文件」这条分支曾 `continue` 掉了循环尾的滚动值
    /// 消毒，于是同一份清单里两条分支产出的字段不对称（复用页原样带着坏值）。
    #[test]
    fn heartbeat_reuse_branch_sanitizes_geometry_too() {
        let dir = scratch_dir("hb-sanitize");
        let mut reuse = named_tab("C:/w/a.txt", true);
        reuse.file = Some("s9-t0.snap".to_owned());
        reuse.scroll_top = f32::NAN;
        let mut fresh = named_tab("C:/w/b.txt", true);
        fresh.scroll_left = f32::NAN;

        let manifest = write_heartbeat_session(
            &dir,
            &[
                HeartbeatPage {
                    page: page(reuse, "a"),
                    write: HeartbeatWrite::Reuse,
                },
                HeartbeatPage {
                    page: page(fresh, "b"),
                    write: HeartbeatWrite::Full,
                },
            ],
            0,
            1,
            &[], // 无待恢复名单
        )
        .expect("心跳提交应成功");
        assert_eq!(
            manifest.tabs[0].scroll_top, 0.0,
            "复用分支必须与重写分支共用同一套消毒"
        );
        assert_eq!(manifest.tabs[1].scroll_left, 0.0);

        fs::remove_dir_all(&dir).ok();
    }

    /// 清单里的文件名不可信：越出快照目录的名字必须按「内容缺失」处理，
    /// 而合法命名不能被误伤。
    #[test]
    fn read_page_rejects_names_outside_the_snapshot_dir() {
        let dir = scratch_dir("read-page-escape");
        fs::create_dir_all(&dir).unwrap();
        let outside = dir.parent().unwrap().join("p169-outside.txt");
        fs::write(&outside, "不该被读到").unwrap();

        let mut tab = named_tab("C:/w/a.txt", true);
        for bad in [
            "../p169-outside.txt".to_owned(),
            outside.display().to_string(),
            "sub/p169-outside.txt".to_owned(),
        ] {
            tab.file = Some(bad.clone());
            assert_eq!(
                read_page(&dir, &tab).map(|d| d.to_text()),
                None,
                "越界命名必须拒读，实际 {bad:?}"
            );
        }

        // 判据不误伤本项目命名
        let good = "s7-t0.snap";
        fs::write(dir.join(good), b"page content").unwrap();
        tab.file = Some(good.to_owned());
        assert_eq!(
            read_page(&dir, &tab).map(|d| d.to_text()),
            Some("page content".to_owned())
        );

        fs::remove_file(&outside).ok();
        fs::remove_dir_all(&dir).ok();
    }

    fn named_tab(path: &str, dirty: bool) -> SessionTab {
        SessionTab {
            path: Some(path.to_owned()),
            untitled_num: None,
            dirty,
            file: None,
            journal: Vec::new(),
            cursor_line: 0,
            cursor_col: 0,
            scroll_top: 0.0,
            scroll_left: 0.0,
            wrap_override: None,
            font_size_override: None,
            encoding_label: None,
            save_encoding: None,
            disk_stamp: None,
        }
    }

    fn untitled_tab(num: u64) -> SessionTab {
        SessionTab {
            path: None,
            untitled_num: Some(num),
            dirty: false,
            file: None,
            journal: Vec::new(),
            cursor_line: 0,
            cursor_col: 0,
            scroll_top: 0.0,
            scroll_left: 0.0,
            wrap_override: None,
            font_size_override: None,
            encoding_label: None,
            save_encoding: None,
            disk_stamp: None,
        }
    }

    // ---------- 快照 roundtrip ----------

    /// P260：编码标签与保存目标编码必须随会话存活；而**改前版本写的清单**
    /// （整份文件里没有这两个键）仍要能解析——缺字段降级成 `None`，
    /// 不能把整场可恢复会话判成"清单损坏"。
    #[test]
    fn session_manifest_roundtrips_encoding_fields_and_tolerates_old_files() {
        let dir = scratch_dir("encoding-fields");
        let mut t = named_tab("C:/work/报表.txt", true);
        t.encoding_label = Some("GBK".to_owned());
        t.save_encoding = Some("Shift_JIS".to_owned());
        let written = write_session(&dir, &[page(t, "中文")], 0, 2).expect("写入应成功");
        let read = read_manifest(&dir).expect("清单必须可解析");
        assert_eq!(read, written, "清单 roundtrip 必须连新字段一起回来");
        assert_eq!(read.tabs[0].encoding_label.as_deref(), Some("GBK"));
        assert_eq!(read.tabs[0].save_encoding.as_deref(), Some("Shift_JIS"));

        // 手工剥掉这两个键，模拟旧版本写的清单文件
        let path = dir.join(MANIFEST_NAME);
        let old_text = std::fs::read_to_string(&path).expect("清单应可读");
        let stripped: Vec<&str> = old_text
            .lines()
            .filter(|l| {
                let k = l.trim_start();
                !k.starts_with("encoding_label") && !k.starts_with("save_encoding")
            })
            .collect();
        std::fs::write(&path, stripped.join("\n")).expect("写回应成功");
        let read = read_manifest(&dir).expect("缺新字段的旧清单必须照旧可解析");
        assert_eq!(read.tabs.len(), 1, "旧清单的页必须照常恢复出来");
        assert_eq!(read.tabs[0].encoding_label, None, "缺字段降级成 None");
        assert_eq!(read.tabs[0].save_encoding, None);
        assert!(read.tabs[0].dirty, "其余字段不受影响");
    }

    /// P444：磁盘戳的折返必须保住 `SystemTime` **恒等**语义——守卫侧的判据是
    /// 「还原戳 ≠ 现盘戳 ⇒ 有外部修改」，只要折算是粗化的（截到毫秒/秒），
    /// 还原值就与任何真实 mtime 恒不等 ⇒ 每次保存都误报。故 roundtrip 断言
    /// 逐字节相等，而不是「误差在 1s 内」。
    #[test]
    fn disk_stamp_roundtrip_preserves_system_time_equality() {
        let samples = [
            SystemTime::UNIX_EPOCH,
            SystemTime::UNIX_EPOCH + std::time::Duration::new(1_700_000_000, 123_456_789),
            SystemTime::UNIX_EPOCH + std::time::Duration::new(0, 999_999_999),
            // NTFS 的 100ns 分辨率档位
            SystemTime::UNIX_EPOCH + std::time::Duration::new(1_760_000_000, 500),
        ];
        for mtime in samples {
            let stamp = (mtime, 4096);
            let record = disk_stamp_to_record(stamp).expect("纪元后的真实 mtime 必须可入账");
            assert_eq!(
                disk_stamp_from_record(record),
                Some(stamp),
                "折成清单形态再回来必须是同一个时刻"
            );
        }
    }

    /// 入账/还原两侧的降级口子：纪元前的时间没有可表示的 `Duration`，
    /// 损坏清单里的越界纳秒与纪元溢出都不能把恢复链带进 panic。
    #[test]
    fn disk_stamp_degrades_to_none_instead_of_panicking_on_bad_values() {
        let before_epoch = (
            SystemTime::UNIX_EPOCH
                .checked_sub(std::time::Duration::from_secs(5))
                .unwrap(),
            10,
        );
        assert_eq!(disk_stamp_to_record(before_epoch), None, "纪元前不入账");

        assert_eq!(
            disk_stamp_from_record((1_700_000_000, 1_000_000_000, 10)),
            None
        );
        assert_eq!(disk_stamp_from_record((u64::MAX, 999_999_999, 10)), None);
        // 秒位本身可表示（溢出只可能来自 checked_add 那一步）
        assert!(disk_stamp_from_record((1_700_000_000, 0, 10)).is_some());
    }

    /// 清单侧：磁盘戳要能随会话 roundtrip；而改前版本写的清单（没这个键）
    /// 仍须解析成 None，不能把整场可恢复会话判成「清单损坏」。
    #[test]
    fn disk_stamp_survives_manifest_roundtrip_and_old_files_still_parse() {
        let dir = scratch_dir("disk-stamp");
        let mut t = named_tab("C:/work/外部改动.txt", true);
        let mtime = SystemTime::UNIX_EPOCH + std::time::Duration::new(1_760_000_000, 37);
        t.disk_stamp = disk_stamp_to_record((mtime, 1234));
        let written =
            write_session(&dir, &[page(t.clone(), "崩前改动")], 0, 2).expect("写入应成功");

        let read = read_manifest(&dir).expect("清单必须可解析");
        assert_eq!(read, written, "清单 roundtrip 必须连磁盘戳一起回来");
        assert_eq!(
            read.tabs[0].disk_stamp.and_then(disk_stamp_from_record),
            Some((mtime, 1234)),
            "还原出的磁盘戳与写入时刻逐字节相同"
        );

        // 改前版本写的清单长什么样：`Option::None` 的字段被 toml 整键省略
        // （本文件的 encoding_label 等同一形状），所以「无 disk_stamp 键」＝
        // 用一个不带戳的页再写一次，不必手工剥行（数组是多行的，剥行会留半截）。
        let dir_old = scratch_dir("disk-stamp-old");
        let mut t_old = t.clone();
        t_old.disk_stamp = None;
        let without = write_session(&dir_old, &[page(t_old, "旧清单")], 0, 2).expect("写入应成功");
        let text = fs::read_to_string(dir_old.join(MANIFEST_NAME)).expect("清单应可读");
        assert!(
            !text.contains("disk_stamp"),
            "不带戳时该键应整条省略（=改前清单的形状）"
        );
        assert!(without.tabs[0].disk_stamp.is_none());
        let read = read_manifest(&dir_old).expect("缺磁盘戳的旧清单必须照旧可解析");
        assert_eq!(read.tabs[0].disk_stamp, None, "缺字段降级成 None");
        assert!(read.tabs[0].dirty, "其余字段不受影响");

        fs::remove_dir_all(&dir).ok();
        fs::remove_dir_all(&dir_old).ok();
    }

    #[test]
    fn session_roundtrip_named_dirty_untitled_and_clean_tabs() {
        let dir = scratch_dir("roundtrip");

        let mut first = untitled_tab(3);
        first.dirty = true;
        first.cursor_line = 2;
        first.cursor_col = 7;
        first.scroll_top = 12.5;

        let mut third = named_tab("C:/work/report.md", false);
        third.cursor_col = 4;

        let pages = vec![
            page(first.clone(), "第一行\r\n中文 🚀\r\n第三处编辑"),
            page(untitled_tab(4), ""),
            page(third.clone(), ""),
        ];
        let written = write_session(&dir, &pages, 0, 5).expect("写入应成功");

        assert!(written.clean_exit, "正常退出写的清单必须带收尾标记");
        assert_eq!(written.active, 0);
        assert_eq!(written.next_untitled, 5);

        let read = read_manifest(&dir).expect("清单必须可解析");
        assert_eq!(read, written, "清单 roundtrip 一致");
        assert_eq!(read.tabs.len(), 3);

        // 置脏未命名页：元数据与内容都完整回来（CRLF/emoji 逐字节保真）
        let back_first = &read.tabs[0];
        assert!(back_first.path.is_none());
        assert_eq!(back_first.untitled_num, Some(3));
        assert!(back_first.dirty);
        assert_eq!((back_first.cursor_line, back_first.cursor_col), (2, 7));
        assert_eq!(back_first.scroll_top, 12.5);
        let doc = read_page(&dir, back_first).expect("置脏页必须有内容");
        assert_eq!(doc.to_text(), "第一行\r\n中文 🚀\r\n第三处编辑");
        assert!(
            doc.to_text().contains("\r\n"),
            "CRLF 必须原样保留（不做行尾归一）"
        );

        // 干净未命名页：无内容文件
        assert!(!read.tabs[1].dirty);
        assert_eq!(read.tabs[1].file, None);
        assert!(read_page(&dir, &read.tabs[1]).is_none());

        // 干净命名页：路径记住了，但没有内容文件
        assert_eq!(read.tabs[2].path.as_deref(), Some("C:/work/report.md"));
        assert_eq!(read.tabs[2].file, None);

        clear_session(&dir);
    }

    // ---------- 缺失/损坏按无会话处理 ----------

    #[test]
    fn missing_or_corrupt_manifest_reads_as_no_session_without_panic() {
        let dir = scratch_dir("no-manifest");
        fs::create_dir_all(&dir).unwrap();

        // 目录为空 = 无会话
        assert!(read_manifest(&dir).is_none());

        // 清单损坏（半截 TOML）同样按无会话处理
        fs::write(dir.join(MANIFEST_NAME), "tabs = [ { broken").unwrap();
        assert!(
            read_manifest(&dir).is_none(),
            "损坏清单必须被吞掉而不是 panic"
        );

        // 页文件缺失 → 单页读取失败返回 None
        let mut t = named_tab("C:/x.txt", true);
        t.file = Some("s1-t0.snap".to_owned());
        assert!(read_page(&dir, &t).is_none());

        // 页文件损坏（非 UTF-8 字节）→ 同样视为缺失而非 panic
        let real = dir.join("s1-t0.snap");
        fs::write(&real, [0xff, 0xfe, 0x00]).unwrap();
        assert!(read_page(&dir, &t).is_none());

        clear_session(&dir);
    }

    /// P348（池 ⑪）：「读不出」与「不存在」必须是两个可分的结果，且坏清单的
    /// 原文要能留档——下一次提交覆写 `session.toml` 之后，用户手里就不该
    /// 连一份线索都没有。
    #[test]
    fn broken_manifest_is_told_apart_from_absent_one_and_can_be_kept_aside() {
        let dir = scratch_dir("broken-vs-absent");
        fs::create_dir_all(&dir).unwrap();
        assert!(
            matches!(read_manifest_checked(&dir), ManifestRead::Absent),
            "空目录才是「没有会话」"
        );

        // 必填字段少一个（tabs）⇒ 整份解析失败 ⇒ Broken，并把原文带回
        let raw = "generation = 7\nactive = 0\nclean_exit = false\n";
        fs::write(dir.join(MANIFEST_NAME), raw).unwrap();
        let checked = read_manifest_checked(&dir);
        let ManifestRead::Broken { error, raw: got } = checked else {
            panic!("缺必填字段必须判成 Broken");
        };
        assert_eq!(got, raw, "原文要带回给调用方留档");
        assert!(!error.is_empty(), "错误说明不得空着");
        assert!(
            read_manifest(&dir).is_none(),
            "门面契约不变：坏清单仍按「无可恢复会话」"
        );

        // 留档：同一份坏内容只留一份；换了内容才另开，不许覆掉上一份线索
        let first = preserve_broken_manifest(&dir, raw).unwrap();
        assert_eq!(fs::read_to_string(&first).unwrap(), raw);
        assert_eq!(
            preserve_broken_manifest(&dir, raw).unwrap(),
            first,
            "同内容不重复造文件"
        );
        let second = preserve_broken_manifest(&dir, "generation = x\n").unwrap();
        assert_ne!(second, first, "不同内容必须另开一份");
        // 没读到原文（读文件就失败）时不造空文件
        assert_eq!(preserve_broken_manifest(&dir, ""), None);

        fs::remove_dir_all(&dir).ok();
    }

    /// 坏清单留档的槽位 `session.corrupt.toml` 若被同名目录或不可读旧档占着，
    /// `fs::read` 返回的不是 NotFound。旧实现把这当成“文件不存在”转去
    /// `fs::write`，撞上目录直接失败并返回 None，既不备份也不试下一个序号。
    /// 已占/不可读的槽位必须跳过，下一空闲序号仍要落盘原文。
    #[test]
    fn broken_backup_skips_an_occupied_slot_and_still_preserves_the_bytes() {
        let dir = scratch_dir("preserve-occupied-slot");
        fs::create_dir_all(&dir).unwrap();
        let occupied = dir.join("session.corrupt.toml");
        fs::create_dir(&occupied).unwrap();
        fs::write(occupied.join("keep"), "不是留档文件而是用户目录").unwrap();
        let raw = "tabs = [{ broken\n";

        let saved = preserve_broken_manifest(&dir, raw)
            .expect("首槽被占用时必须继续尝试 session.corrupt-1.toml，不能直接放弃备份");

        assert_eq!(
            saved.file_name().and_then(|n| n.to_str()),
            Some("session.corrupt-1.toml"),
            "应落到下一个空闲序号"
        );
        assert_eq!(
            fs::read(&saved).unwrap(),
            raw.as_bytes(),
            "备份字节必须完整一致"
        );
        assert!(
            occupied.is_dir() && occupied.join("keep").exists(),
            "已占的首槽不得被删除或覆盖"
        );
        assert_eq!(
            preserve_broken_manifest(&dir, raw).as_deref(),
            Some(saved.as_path()),
            "再次留档同内容应复用刚写的下一序号文件"
        );
        fs::remove_dir_all(&dir).ok();
    }

    // ---------- 代次回收（write-ahead 孤儿清理） ----------

    #[test]
    fn recommit_recycles_previous_generation_pages_even_after_crash_gaps() {
        let dir = scratch_dir("gc");

        // 第一代：一个置脏页
        let mut t1 = named_tab("C:/a.txt", true);
        t1.dirty = true;
        let first = write_session(&dir, &[page(t1, "gen A")], 0, 2).unwrap();
        let gen_a_file = first.tabs[0].file.clone().unwrap();

        // 第二代提交后：上一代的页文件必须被回收，只留本代引用的文件
        let mut t2 = named_tab("C:/b.txt", true);
        t2.dirty = true;
        let second = write_session(&dir, &[page(t2, "gen B")], 0, 2).unwrap();
        assert_ne!(first.generation, second.generation, "代次号必须推进");
        let remaining: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| parse_page_generation(e.file_name().to_str().unwrap()).is_some())
            .collect();
        assert_eq!(remaining.len(), 1, "旧代页文件必须被回收");
        assert_eq!(
            remaining[0].file_name().to_str().unwrap(),
            second.tabs[0].file.as_deref().unwrap()
        );
        assert!(read_page(&dir, &second.tabs[0]).unwrap().to_text() == "gen B");

        // 「崩溃中间态」模拟：清单丢失 + 遗留孤儿页文件（模拟写序中途崩），
        // 下一次成功提交时孤儿一并回收，不会越积越多
        fs::remove_file(dir.join(MANIFEST_NAME)).unwrap();
        fs::write(dir.join("s999-t9.snap"), "orphan").unwrap();
        assert!(read_manifest(&dir).is_none());
        let third = write_session(
            &dir,
            &[page(
                {
                    let mut t = named_tab("C:/c.txt", true);
                    t.dirty = true;
                    t
                },
                "gen C",
            )],
            0,
            2,
        )
        .unwrap();
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .filter(|n| parse_page_generation(n).is_some())
            .collect();
        assert_eq!(
            names,
            vec![third.tabs[0].file.clone().unwrap()],
            "孤儿页必须清干净"
        );

        // 第一代的旧文件名确实属于被回收之列（防呆：确认它曾真实存在过）
        assert!(parse_page_generation(&gen_a_file).is_some());
        assert_ne!(gen_a_file, second.tabs[0].file.clone().unwrap());

        clear_session(&dir);
    }

    // ---------- 失败原子性（write-ahead 后半失败不碰旧清单） ----------

    #[test]
    fn failed_midway_write_keeps_previous_manifest_intact() {
        let dir = scratch_dir("atomic");
        const GEN: u64 = 42; // 注入固定代次，页文件名因此可预判

        // 先建立一个完好会话
        let baseline = write_session_at(
            &dir,
            GEN,
            &[full_entry(page(
                {
                    let mut t = named_tab("C:/keep.txt", true);
                    t.dirty = true;
                    t
                },
                "keep",
            ))],
            0,
            1,
            WriteMode::Full,
        )
        .unwrap();
        let before = read_manifest(&dir).unwrap();
        assert_eq!(before, baseline);

        // 构造「第 2 页写盘必败」：占住其目标文件位（临时名带 pid+序号
        // 不可预判，P146；目录占住 rename 目标同样触发中途失败）
        let blocker = dir.join(format!("s{}-t1.snap", GEN + 1));
        fs::create_dir_all(&blocker).unwrap();

        let doomed = write_session_at(
            &dir,
            GEN + 1,
            &[
                full_entry(page(named_tab("C:/ok.txt", true), "written first")),
                full_entry(page(named_tab("C:/doomed.txt", true), "must not land")),
            ],
            0,
            1,
            WriteMode::Full,
        );
        assert!(doomed.is_err(), "第 2 页写盘应失败");

        // 旧清单原封不动：磁盘上仍是上一个完整会话
        let after = read_manifest(&dir).unwrap();
        assert_eq!(after, before, "失败的提交不得破坏既有会话");
        assert_eq!(
            read_page(&dir, &after.tabs[0]).unwrap().to_text(),
            "keep",
            "旧页内容不受影响"
        );

        // 半截代次留下的孤儿页在下次成功提交时被回收
        fs::remove_dir_all(&blocker).unwrap();
        let recovered = write_session_at(
            &dir,
            GEN + 2,
            &[full_entry(page(named_tab("C:/fresh.txt", true), "fresh"))],
            0,
            1,
            WriteMode::Full,
        )
        .unwrap();
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .filter(|n| parse_page_generation(n).is_some())
            .collect();
        assert_eq!(names.len(), 1);
        assert_eq!(names[0], recovered.tabs[0].file.as_deref().unwrap());

        clear_session(&dir);
    }

    // ---------- 待恢复页的保护（第 248 轮，定案 R-13） ----------

    #[test]
    fn heartbeat_keeping_spares_pages_the_pending_recovery_still_owns() {
        // 缺陷形状：崩溃后启动弹「未保存的工作区」提示，那份旧清单持有的页文件
        // 只登记在内存里；用户先敲一个字 → 下一拍心跳写出**不引用它们**的新清单
        // → GC 按「新清单引用了谁」回收 → 用户点〔恢复〕时按名读回只剩"内容缺失"。
        let dir = scratch_dir("pending-keep");
        let mut crashed = named_tab("C:/crash.txt", true);
        crashed.dirty = true;
        let old = write_session(&dir, &[page(crashed, "崩前没写的这段话")], 0, 1).unwrap();
        let pending = old.tabs[0].file.clone().expect("置脏页必须有内容文件");

        let mut live = named_tab("C:/live.txt", true);
        live.dirty = true;
        let committed = write_heartbeat_session(
            &dir,
            &[HeartbeatPage {
                page: page(live, "心跳写出的新内容"),
                write: HeartbeatWrite::Full,
            }],
            0,
            2,
            std::slice::from_ref(&pending),
        )
        .unwrap();
        assert!(
            committed.tabs[0].file.as_deref() != Some(pending.as_str()),
            "夹具前提：新清单确实不引用那份待恢复页（否则保护是空断言）"
        );
        assert!(dir.join(&pending).exists(), "带名单的心跳不得回收待恢复页");
        assert_eq!(
            read_page(&dir, &old.tabs[0]).map(|d| d.to_text()),
            Some("崩前没写的这段话".to_owned()),
            "按旧清单逐页读回必须仍拿得到内容（这才是用户点〔恢复〕要的东西）"
        );

        // 对照项：同一个目录再来一拍**没带名单**的心跳 ⇒ 必须真的被删。
        // 少这一格，上面的"存在"就可能只是路径拼错或夹具根本没走到回收。
        let mut live2 = named_tab("C:/live2.txt", true);
        live2.dirty = true;
        write_heartbeat_session(
            &dir,
            &[HeartbeatPage {
                page: page(live2, "第三拍"),
                write: HeartbeatWrite::Full,
            }],
            0,
            3,
            &[],
        )
        .unwrap();
        assert!(
            !dir.join(&pending).exists(),
            "对照组：不传名单时那一页必须被 GC 删掉（证明这确实是 GC 管的东西）"
        );
        assert!(
            read_page(&dir, &old.tabs[0]).is_none(),
            "删掉之后按名读回＝内容缺失，正是改前那条用户可见的后果"
        );

        clear_session(&dir);
    }

    #[test]
    fn quota_keeping_spares_the_pending_recovery_page() {
        // 第二把刀：`gc_stale_pages` 之外还有 `enforce_quota`——它按 mtime 从旧到
        // 新淘汰，而"待恢复页"恰恰总是最旧的那一批。只喂住 GC 等于换个地方删。
        let dir = scratch_dir("quota-keeping");
        let big = "a".repeat(200_000);
        let mut crashed = named_tab("C:/crash.txt", true);
        crashed.dirty = true;
        let old = write_session(&dir, &[page(crashed, &big)], 0, 1).unwrap();
        let pending = old.tabs[0].file.clone().unwrap();

        let mut live = named_tab("C:/live.txt", true);
        live.dirty = true;
        write_heartbeat_session(
            &dir,
            &[HeartbeatPage {
                page: page(live, &big),
                write: HeartbeatWrite::Full,
            }],
            0,
            2,
            std::slice::from_ref(&pending),
        )
        .unwrap();

        // 总额 400KB > 300KB：带名单时两者都受保护 ⇒ 无可淘汰
        let mut pending_only = std::collections::HashSet::new();
        pending_only.insert(pending.clone());
        assert_eq!(
            enforce_quota_keeping(&dir, 300_000, &pending_only),
            0,
            "带名单的配额护栏一个都不许删"
        );
        assert!(dir.join(&pending).exists(), "超额也不许动待恢复页");

        // 对照项：同一目录、同一配额、不传名单 ⇒ 最旧的待恢复页必须出局
        assert_eq!(
            enforce_quota_keeping(&dir, 300_000, &std::collections::HashSet::new()),
            1,
            "对照组：不传名单时这一页正是被淘汰的那一个"
        );
        assert!(!dir.join(&pending).exists());

        clear_session(&dir);
    }

    // ---------- 配额护栏 ----------

    #[test]
    fn quota_evicts_oldest_unprotected_first_and_spares_current_session() {
        let dir = scratch_dir("quota");
        let big = "a".repeat(200_000); // 200KB

        // 两代各一个 200KB 置脏页：第二代提交后第一代已被 GC，
        // 再手工放一个更旧的「历史遗留」大页制造超额
        let mut t = named_tab("C:/cur.txt", true);
        t.dirty = true;
        let session = write_session(&dir, &[page(t, &big)], 0, 1).unwrap();
        let stale = dir.join("s1-t0.snap"); // 伪造最老代次的残留页
        fs::write(&stale, &big).unwrap();

        // 配额 300KB：总额 400KB → 必须淘汰不受保护的最旧者（伪造页）
        let removed = enforce_quota(&dir, 300_000);
        assert_eq!(removed, 1, "恰好淘汰一个最旧页");
        assert!(!stale.exists());
        // 本会话引用的文件安然无恙，内容仍可读
        let kept = read_page(&dir, &session.tabs[0]).unwrap();
        assert_eq!(kept.to_text(), big);

        // 配额远小于本会话自身：受保护文件也不得被淘汰
        let removed = enforce_quota(&dir, 1);
        assert_eq!(removed, 0, "活会话的页永不淘汰");
        assert!(read_manifest(&dir).is_some());

        // 宽松配额：什么都不动
        assert_eq!(enforce_quota(&dir, SNAPSHOT_QUOTA_BYTES), 0);

        clear_session(&dir);
    }

    /// P373（池 ⑨）：清单「存在却读不出」时，配额那把刀不许按 mtime 猜着删。
    ///
    /// 旧形状＝护栏自己去 `read_manifest(dir)` 取保护名单，而那条门面按 P348 的
    /// 既定契约把坏清单收敛成 `None` ⇒ 名单为空 ⇒ 目录里**所有**页文件都被当成
    /// 「无人引用的孤儿」，按最旧先淘汰——删掉的正是活会话刚提交、清单正引用的那些页。
    /// 调用方两行之上就握着权威名单（生产路径已改成直接把 `referenced` 递进去）；
    /// 而名单也没给的时候，只能什么都不删：**「读不出谁活着」不等于「没人引用」**。
    #[test]
    fn quota_does_not_evict_when_the_manifest_cannot_be_read() {
        let dir = scratch_dir("quota-broken-manifest");
        let big = "a".repeat(200_000);
        let mut t = named_tab("C:/cur.txt", true);
        t.dirty = true;
        let session = write_session(&dir, &[page(t, &big)], 0, 1).unwrap();
        let page_name = session.tabs[0].file.clone().unwrap();

        // 把清单改成本模块读不出的样子：文件**在**，TOML 语法坏＝P348 的 Broken 档
        let manifest = dir.join(MANIFEST_NAME);
        fs::write(&manifest, "generation = [").unwrap();
        assert!(
            matches!(read_manifest_checked(&dir), ManifestRead::Broken { .. }),
            "夹具：这份清单必须是「存在但读不出」，不是缺失"
        );
        assert!(
            read_manifest(&dir).is_none(),
            "夹具：旧门面对它的回答仍是 None（改前的名单就是这么空的）"
        );

        // 总额 200KB ≫ 配额 1 字节：改前 protected 为空 ⇒ 把活页当孤儿淘汰
        assert_eq!(
            enforce_quota(&dir, 1),
            0,
            "读不出谁活着 ⇒ 这一拍一个都不许删"
        );
        assert!(
            dir.join(&page_name).exists(),
            "那一页是清单正引用的内容，删掉就是不可逆的"
        );

        // 反面对照（挡住「逢坏清单就什么都不做」这种过窄修法）：清单**缺失**时
        // 磁盘上确实没人引用任何东西，孤儿页照常淘汰
        let dir2 = scratch_dir("quota-absent-manifest");
        fs::create_dir_all(&dir2).unwrap();
        let orphan = dir2.join("s1-t0.snap");
        fs::write(&orphan, &big).unwrap();
        assert!(
            matches!(read_manifest_checked(&dir2), ManifestRead::Absent),
            "夹具：这里根本没有清单文件"
        );
        assert_eq!(
            enforce_quota(&dir2, 1),
            1,
            "无清单＝孤儿页照常淘汰，这条别改没"
        );
        assert!(!orphan.exists());

        clear_session(&dir);
        clear_session(&dir2);
    }

    // ---------- P31 周期快照心跳 ----------

    #[test]
    fn heartbeat_page_selection_dedupes_by_version_and_throttles_by_size() {
        const CAP: u64 = HEARTBEAT_MAX_PAGE_BYTES;
        // 置脏是前提
        assert!(
            !heartbeat_page_selected(false, 100, None, 3),
            "干净页永不参与"
        );
        // 从未快照过（None）的置脏页必须参与——未命名页的首个兜底
        assert!(heartbeat_page_selected(true, 100, None, 0));
        // 代次去重：版本没推进就跳过；推进了才重写
        assert!(!heartbeat_page_selected(true, 100, Some(3), 3));
        assert!(heartbeat_page_selected(true, 100, Some(2), 3));

        // 大小节流：恰好压线允许（>上限才出局），超一字节即跳过
        assert!(
            heartbeat_page_selected(true, CAP, Some(1), 2),
            "恰好等于上限应允许"
        );
        assert!(
            !heartbeat_page_selected(true, CAP + 1, None, 9),
            "超限页只在退出时写"
        );
    }

    #[test]
    fn low_frequency_heartbeat_covers_large_pages_after_idle_or_force_interval() {
        let small_edge = HEARTBEAT_MAX_PAGE_BYTES;
        let large_edge = HEARTBEAT_MAX_PAGE_BYTES + 1;
        let cap = IDLE_HEARTBEAT_MAX_PAGE_BYTES;
        assert!(!idle_heartbeat_page_selected(
            false,
            large_edge,
            None,
            0,
            999,
            Some(999)
        ));
        assert!(!idle_heartbeat_page_selected(
            true,
            small_edge,
            None,
            0,
            999,
            Some(999)
        ));
        assert!(!idle_heartbeat_page_selected(
            true,
            large_edge,
            None,
            0,
            IDLE_HEARTBEAT_MIN_IDLE_SECS - 1,
            None
        ));
        assert!(idle_heartbeat_page_selected(
            true,
            large_edge,
            None,
            0,
            IDLE_HEARTBEAT_MIN_IDLE_SECS,
            None
        ));
        assert!(!idle_heartbeat_page_selected(
            true,
            large_edge,
            None,
            0,
            0,
            Some(IDLE_HEARTBEAT_FORCE_SECS - 1)
        ));
        assert!(idle_heartbeat_page_selected(
            true,
            large_edge,
            None,
            0,
            0,
            Some(IDLE_HEARTBEAT_FORCE_SECS)
        ));
        assert!(idle_heartbeat_page_selected(
            true,
            cap,
            Some(1),
            2,
            999,
            None
        ));
        assert!(!idle_heartbeat_page_selected(
            true,
            cap + 1,
            None,
            0,
            999,
            Some(999)
        ));
        assert!(!idle_heartbeat_page_selected(
            true,
            large_edge,
            Some(5),
            5,
            999,
            Some(999)
        ));
    }

    #[test]
    fn heartbeat_commit_reuses_unchanged_pages_and_flags_clean_exit_false() {
        let dir = scratch_dir("heartbeat");

        // 第一代（普通全量提交）：两页都置脏，各自拿到内容文件
        let mut a = named_tab("C:/keep.txt", true);
        a.cursor_col = 3;
        let mut b = named_tab("C:/churn.txt", true);
        b.dirty = true;
        let first = write_session(&dir, &[page(a.clone(), "stable"), page(b, "v1")], 0, 1).unwrap();
        let keep_file = first.tabs[0].file.clone().unwrap();
        assert!(first.clean_exit, "退出流的全量提交必须带收尾标记");

        // 心跳提交：页 A 内容未变 → 复用旧文件名（不重写）；
        // 页 B 又编辑过 → 重写；页 C 超限节流（rewrite=false 且无旧文件）
        // → 保持置脏记账但不落内容；清单必须是 clean_exit=false 的中间态
        let mut a_reuse = a.clone();
        a_reuse.file = Some(keep_file.clone()); // 调用方从页上的心跳账目预填
        let mut c_throttled = named_tab("C:/huge.bin", true);
        c_throttled.cursor_line = 9;
        let second = write_heartbeat_session(
            &dir,
            &[
                HeartbeatPage {
                    page: page(a_reuse, "stable"),
                    write: HeartbeatWrite::Reuse,
                },
                HeartbeatPage {
                    page: page(named_tab("C:/churn.txt", true), "v2"),
                    write: HeartbeatWrite::Full,
                },
                HeartbeatPage {
                    page: page(c_throttled.clone(), "HUGE"),
                    write: HeartbeatWrite::Reuse,
                },
            ],
            0,
            1,
            &[], // 无待恢复名单
        )
        .unwrap();
        assert!(
            !second.clean_exit,
            "心跳写的中间清单必须置 clean_exit=false"
        );
        assert_eq!(
            second.tabs[0].file.as_deref(),
            Some(keep_file.as_str()),
            "未变化页必须复用旧文件名"
        );
        assert_ne!(
            second.tabs[1].file, first.tabs[1].file,
            "变化页必须落新文件"
        );
        assert_eq!(second.tabs[2].file, None, "超限页不得落内容文件");
        assert!(
            second.tabs[2].dirty && second.tabs[2].cursor_line == 9,
            "超限页保持置脏记账与元数据"
        );

        // 复用的旧代名文件在 GC 后仍然健在且内容可读——「引用关系」
        // 取代「代次相同」成为回收判据的直接后果
        assert_eq!(
            read_page(&dir, &second.tabs[0]).unwrap().to_text(),
            "stable",
            "复用文件不得被 GC 当残留回收"
        );
        assert_eq!(read_page(&dir, &second.tabs[1]).unwrap().to_text(), "v2");
        assert!(
            read_page(&dir, &second.tabs[2]).is_none(),
            "超限页无内容快照可读（读侧按无可用快照处理）"
        );

        // 磁盘上恰好只剩新清单引用的两个文件：B 的旧文件已被回收，
        // 超限页从未产生过文件
        let mut names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .filter(|n| parse_page_generation(n).is_some())
            .collect();
        names.sort();
        let mut expected: Vec<String> = second.tabs.iter().filter_map(|t| t.file.clone()).collect();
        expected.sort();
        assert_eq!(names, expected, "GC 后应只剩活会话引用的页文件");

        // 心跳之后照常退出：全量提交把 clean_exit 翻回 true，
        // 且此刻起 A 页转干净 → 只剩 B、C 两个内容文件（含超限节流页——
        // 退出全量写入的最终落点；低频路径由调用方另行选择）
        let third = write_session(
            &dir,
            &[
                page(named_tab("C:/keep.txt", false), ""),
                page(named_tab("C:/churn.txt", true), "v3"),
                page(c_throttled, "HUGE-FINAL"),
            ],
            0,
            1,
        )
        .unwrap();
        assert!(third.clean_exit);
        assert_eq!(third.tabs[0].file, None, "已保存页退出时无需内容文件");
        assert_eq!(
            read_page(&dir, &third.tabs[2]).unwrap().to_text(),
            "HUGE-FINAL",
            "超限页的内容由退出流全量提交兜底"
        );
        assert!(read_manifest(&dir).unwrap().clean_exit);

        clear_session(&dir);
    }

    /// Pin：待载入页在心跳与退出流中都只保留原引用，不重写、不清空；
    /// 原 base 在后续新代 GC 后仍活着。没有合法引用的 Pin 回退整页写。
    #[test]
    fn pin_keeps_existing_snapshot_refs_across_heartbeat_and_exit() {
        let dir = scratch_dir("pin-keeps-refs");
        let mut a = named_tab("C:/keep.txt", true);
        a.cursor_col = 4;
        let first = write_session(&dir, &[page(a.clone(), "unsaved body")], 0, 1).unwrap();
        let base = first.tabs[0].file.clone().expect("置脏页有快照");

        // 心跳：Pin 页不写内容、file 原样，元数据照常保留。
        let mut pinned = a.clone();
        pinned.file = Some(base.clone());
        let hb = write_heartbeat_session(
            &dir,
            &[HeartbeatPage {
                page: page(pinned.clone(), ""),
                write: HeartbeatWrite::Pin,
            }],
            0,
            1,
            &[],
        )
        .unwrap();
        assert_eq!(hb.tabs[0].file.as_deref(), Some(base.as_str()));
        assert!(hb.tabs[0].dirty);
        assert_eq!(hb.tabs[0].cursor_col, 4, "Pin 也要保留元数据");
        assert_eq!(
            read_page(&dir, &hb.tabs[0]).unwrap().to_text(),
            "unsaved body"
        );

        // 退出流：同样保留引用，clean_exit=true，内容不丢。
        let exit = write_session_with_pins(
            &dir,
            &[HeartbeatPage {
                page: page(pinned.clone(), ""),
                write: HeartbeatWrite::Pin,
            }],
            0,
            1,
        )
        .unwrap();
        assert!(exit.clean_exit);
        assert_eq!(exit.tabs[0].file.as_deref(), Some(base.as_str()));
        assert_eq!(
            read_page(&dir, &exit.tabs[0]).unwrap().to_text(),
            "unsaved body"
        );

        // 再写一个新代（另一页整页写）：旧代 base 因被 Pin 页引用而不得回收。
        let mut b = named_tab("C:/other.txt", true);
        b.file = None;
        let next = write_heartbeat_session(
            &dir,
            &[
                HeartbeatPage {
                    page: page(pinned.clone(), ""),
                    write: HeartbeatWrite::Pin,
                },
                HeartbeatPage {
                    page: page(b, "other"),
                    write: HeartbeatWrite::Full,
                },
            ],
            0,
            2,
            &[],
        )
        .unwrap();
        assert_eq!(next.tabs[0].file.as_deref(), Some(base.as_str()));
        assert!(dir.join(&base).is_file(), "Pin 引用的 base 不得被 GC 回收");
        assert_eq!(
            read_page(&dir, &next.tabs[0]).unwrap().to_text(),
            "unsaved body"
        );

        // Pin 但没有合法引用 → 回退整页写（写当前文档，不丢内容）。
        let mut no_base = named_tab("C:/fresh.txt", true);
        no_base.file = None;
        let fallback = write_heartbeat_session(
            &dir,
            &[HeartbeatPage {
                page: page(no_base, "real content"),
                write: HeartbeatWrite::Pin,
            }],
            0,
            1,
            &[],
        )
        .unwrap();
        assert!(fallback.tabs[0].file.is_some());
        assert_eq!(
            read_page(&dir, &fallback.tabs[0]).unwrap().to_text(),
            "real content"
        );

        clear_session(&dir);
    }

    // ---------- 文件名解析契约 ----------

    #[test]
    fn page_file_name_parsing_roundtrips_and_rejects_lookalikes() {
        assert_eq!(parse_page_generation(&page_file_name(7, 0)), Some(7));
        assert_eq!(
            parse_page_generation(&page_file_name(1_234_567_890, 12)),
            Some(1_234_567_890)
        );
        // 相似但非本项目的命名必须拒绝
        assert_eq!(parse_page_generation("session.toml"), None);
        assert_eq!(parse_page_generation("sabc-t0.snap"), None);
        assert_eq!(parse_page_generation("s7-t.snap"), None);
        assert_eq!(parse_page_generation("s7-x0.snap"), None);
        assert_eq!(parse_page_generation("s7-t0.bak"), None);
        assert_eq!(parse_page_generation(""), None);
        // 往返：生成→解析得到的代次一致
        for gen in [1u64, 42, u64::MAX] {
            let name = page_file_name(gen, 3);
            assert_eq!(parse_page_generation(&name), Some(gen), "{name}");
        }
        // 增量段命名：.dlt 后缀；页判据与段判据互不串用，资产判据两者都收
        assert_eq!(parse_segment_generation(&segment_file_name(7, 0)), Some(7));
        assert_eq!(parse_segment_generation("s7-t0.dlt"), Some(7));
        assert_eq!(parse_page_generation("s7-t0.dlt"), None);
        assert_eq!(parse_segment_generation("s7-t0.snap"), None);
        assert_eq!(parse_segment_generation("s7-t0.dl"), None);
        assert_eq!(parse_snapshot_asset("s7-t0.snap"), Some(7));
        assert_eq!(parse_snapshot_asset("s7-t0.dlt"), Some(7));
        assert_eq!(parse_snapshot_asset("session.toml"), None);
    }
}
