//! [`EditorCore`]：rope 文档 + 光标/选区/滚动/撤销/IME 的唯一数据源
//! （P68 自 editor.rs 拆出，纯移动零行为变更）。

// Phase 2c（第 84 轮）：EditorCore impl 已按域拆至 undo/motion/edit/block/highlight——
// 下方导入经 pub(crate) 再导出作为分域文件的共享枢纽（各文件 `use super::*` 消费）。
pub(crate) use std::cell::RefCell;
pub(crate) use std::collections::{BTreeSet, HashMap, HashSet};
pub(crate) use std::rc::Rc;

pub(crate) use iced::{Color, Font, Rectangle};

pub(crate) use editpad_core::{
    bracket_kind, scan_forward, Document, LazyHighlighter, StyledRun, MAX_BRACKET_SCAN_CHARS,
};

pub(crate) use super::change_strip::ChangeMemo;
pub(crate) use super::metrics::{
    char_cols_with_width, display_cols_chars_with_width, measure_insertion, patch_row_layout,
    prefix_width_with_width, shape_row_xs_covering_with_width, validate_measured_char_width,
    visible_window_of_xs, H_CLIP_MARGIN_CHARS, RECOMPUTE_MAX_COLS_COOLDOWN, TAB_STOP_COLS,
    WRAP_RECONCILE_STEP,
};
// 常数本身只由渲染/编辑实现与测试引用；不让非测试构建留下未使用导入。
#[cfg(test)]
pub(crate) use super::metrics::{
    char_cols, display_cols_chars, prefix_width, shape_row_xs_covering,
};
pub(crate) use super::scrollbars::VERTICAL_SCROLLBAR_RESERVE;
pub(crate) use super::wrap::{segment_index, WrapCache};
pub(crate) use super::{FONT_SIZE_DEFAULT, GUTTER_FONT_SCALE, GUTTER_NUM_SLACK};

pub(crate) const CARET_WIDTH: f32 = 2.0;
/// 撤销组上限（P37 打字成组后，一组 ≈ 一次连续输入；快照是 rope 结构
/// 共享克隆，每组只钉住差异分块，512 组的最坏常驻增量仍在 MB 量级——
/// 内存入账见 HANDOFF §6 本轮）。
pub(crate) const MAX_UNDO: usize = 512;
/// 滚轮一格的行数（Windows 记事本口径）。
pub(crate) const SCROLL_LINES_PER_NOTCH: f32 = 3.0;
/// P115/P116：折行行尾与文本区右缘的余量（px）= **默认字号的一个汉字
/// 宽**（16px 固定）——用户点单「右侧边缘和字体距离一个汉字」；放大
/// 字号后余量不再跟随膨胀（修前 = font_size，48px 字号右缘空 48px，
/// 「段变短右侧空白大」）。
pub(crate) const RIGHT_EDGE_HAN_GAP: f32 = 16.0;
/// P116：垂直滚动条 needed ↔ 折行预算让位的**滞回死区**（行）——判定
/// 需跨过视口 ± 死区才翻转，杜绝惰性收敛期 BIT 行程低估导致的逐帧翻转
/// （滚动条反复出现/消失、段落不停出现消失，用户复报）。
pub(crate) const WRAP_SB_RESERVE_HYSTERESIS_LINES: f32 = 2.0;

/// 把任意来源的字号归一成合法值：非有限值回退默认，其余 clamp 到设置层允许区间。
pub fn normalize_font_size(size: f32) -> f32 {
    use editpad_core::settings::{MAX_FONT_SIZE, MIN_FONT_SIZE};
    if size.is_finite() {
        size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
    } else {
        FONT_SIZE_DEFAULT
    }
}

/// 感知亮度的颜色工具：判断主题深浅、把背景提亮。
/// P47 起设置弹窗配色（main.rs `settings_colors`）复用同一深浅判别口径。
pub(crate) fn luminance(c: Color) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

pub(crate) fn lighten(c: Color, amount: f32) -> Color {
    Color {
        r: c.r + (1.0 - c.r) * amount,
        g: c.g + (1.0 - c.g) * amount,
        b: c.b + (1.0 - c.b) * amount,
        a: c.a,
    }
}

/// 编辑器光标位置（逻辑行 / 行内字符列，均从 0 计）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CursorPos {
    pub line: usize,
    pub col: usize,
}

/// 列块（矩形）选区（第 67 轮 ⑮ v1）：anchor=按下角、head=当前对角。
/// 归一化矩形 = 两角的行/列分别取 min/max；**行含端、列半开**（列存的是插入点
/// 列号，`[c0, c1)` 才是被框住的那几格，与鼠标从 col 2 拖到 col 1 只选一列一致）；
/// 行列全等即空块。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockSel {
    pub anchor: CursorPos,
    pub head: CursorPos,
}

impl BlockSel {
    /// 归一化 → `(r0, r1, c0, c1)`：`r0 ≤ r1` **含端**（行是逐行遍历的闭区间），
    /// `c0 ≤ c1` **半开**（列是 `[c0, c1)`，消费方一律 `start + c0 .. start + c1`
    /// 切串——见 `block_copy_text`／块内清除／`insert_into_block`；把 `c1` 当含端
    /// 用会多框一格）。
    pub(crate) fn normalized(&self) -> (usize, usize, usize, usize) {
        let (r0, r1) = if self.anchor.line <= self.head.line {
            (self.anchor.line, self.head.line)
        } else {
            (self.head.line, self.anchor.line)
        };
        let (c0, c1) = if self.anchor.col <= self.head.col {
            (self.anchor.col, self.head.col)
        } else {
            (self.head.col, self.anchor.col)
        };
        (r0, r1, c0, c1)
    }

    /// 空块 = 行列区间都为零宽（拖拽未展开/单击）。
    pub(crate) fn is_empty(&self) -> bool {
        let (r0, r1, c0, c1) = self.normalized();
        r0 == r1 && c0 == c1
    }
}

/// B10 多光标一期：附加光标（设计 docs/multi-cursor-design.md §3.1）。
/// 主光标 = 既有 `cursor`/`anchor` 字段**原样保留**——全部单光标路径
/// （ensure_visible/caret_rect/IME/列块/查找跳转）零改动；多光标全集 =
/// `[主光标] + extra_cursors`（无主次标记，闪烁全员同步）。`anchor`
/// Some = 该光标携带选区（Ctrl+M 词匹配产生；Alt+Click 纯插入点为
/// None）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExtraCursor {
    pub(crate) cursor: CursorPos,
    pub(crate) anchor: Option<CursorPos>,
}

/// 附加光标数量封顶（设计 §4 #14）：保护绘制与批量 splice 预算。
pub(crate) const MAX_EXTRA_CURSORS: usize = 1000;

/// 光标移动语义（与逻辑行对齐——本编辑器不软换行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    DocStart,
    DocEnd,
    // P122：词级导航（Ctrl+←/→；词边界口径见 motion::word_neighbor）
    WordLeft,
    WordRight,
    // P134（路线图 C8）：逻辑行首/尾——关态与 Home/End 恒等，开态区分
    // 视觉行（Home/End 走视觉行，Alt+Home/End 到逻辑行）
    LogicalHome,
    LogicalEnd,
}

/// 应用层按键编辑操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditOp {
    /// 插入文本（可多行；输入法上屏与普通字符共用）
    InsertText(String),
    /// P449（路线图 B11）：打下的**一个**字符恰好是配对表的成员（开括号或闭括号）。
    ///
    /// 与 [`Self::InsertText`] 分开成两个变体，是为了让"补对"这件事只可能来自
    /// 真按键那一路：IME 上屏（`view/mod.rs`）、列编辑器对话框生成的文本、
    /// 列块逐行插入那三条生产者都发 `InsertText`，天生不被牵连。
    /// 这一击到底补对、越过、还是照常插入，由 `editpad_core::pairing::pair_action`
    /// 现量决定（判据不在此处），所以开关关掉时行为与引入本功能前逐字节相同。
    TypedPair(char),
    // ---------- P135：文档内拖拽移动/复制选区（路线图 B8） ----------
    /// 拖拽释放：把当前选区落到 (line, col)——copy=true 复制仅插入，
    /// false 移动先删后插（单快照一次撤销）。执行体 EditorCore::
    /// finish_drop_selection；选区/落点均以按下后保持不变为前提。
    DropSelection {
        line: usize,
        col: usize,
        copy: bool,
    },
    Backspace,
    Delete,
    SelectAll,
    Undo,
    Redo,
    /// 光标移动；bool = 是否按住 Shift 形成选区
    Motion(Motion, bool),
    // ---------- 行操作套件（第 57 轮，仿主流编辑器编辑菜单） ----------
    /// 删除光标/选区触及的所有整行（含行尾）
    DeleteLines,
    /// 在触及块正下方复制一份相同内容
    DuplicateLines,
    /// 触及块与上一相邻行整体换位（已在顶行时为 no-op）
    MoveLinesUp,
    /// 触及块与下一相邻行整体换位（已在底行时为 no-op）
    MoveLinesDown,
    // ---------- 大小写转换与行首尾清理（第 58 轮，仿主流编辑器编辑菜单） ----------
    /// 转大小写：有选区只转选区字符，无选区转整个文档
    ConvertCase(CaseKind),
    /// P398：全角/半角互转（有选区只转选区，无选区转整份；逐字 1:1 映射）
    ConvertWidth(editpad_core::toolkit::Width),
    /// P399：中英文之间补一个半角空格（有选区只作用选区，无选区作用整份）
    SpaceCjkLatin,
    /// P399：左侧紧邻中文的半角标点转全角（有选区只作用选区，无选区作用整份）
    NormalizeCjkPunctuation,
    /// 第 401 轮：按分隔符（竖线/等号/冒号自动识别）把每行的列补齐——表格与
    /// 键值对排版。有选区只作用选区，无选区作用整份；行界逐字节保留，行数不变。
    /// 没找到分隔符／已经是这个形状时不动、不产快照（状态栏给一句回声）。
    AlignColumns,
    /// 第 404 轮：显式指定分隔符的对齐（逗号/分号/制表符）。自动识别刻意不认
    /// 这三个（散文里的逗号会被排歪），所以它们各有一条命令。
    AlignColumnsWith(char),
    /// 第 403 轮：把选区（无选区＝整份）当分隔符文本转成 GFM 表格——第一行当表头，
    /// 补一行分隔行，各列按显示宽度补齐。已是表格或找不到分隔符时不动、不产快照。
    ToMarkdownTable,
    /// 第 404 轮：转表格时把对齐意图写进分隔行（居中/右对齐）。
    ToMarkdownTableAligned(editpad_core::md_table::MdAlign),
    /// 第 404 轮：反向导出——把选中的 Markdown 表格转成分隔符文本（CSV/TSV）。
    TableToDelimited(char),
    /// 去行首/行尾空白：有选区只清触及行，无选区清全文档
    TrimLines(TrimMode),
    // ---------- 行排序与去重（第 59 轮，仿主流编辑器行操作菜单） ----------
    /// 行排序：有选区只排触及块，无选区排全文档（尾随换行的幻影末行不参与）
    SortLines(SortOrder),
    /// 去除重复行（保留首次出现、其余行相对次序不变）：有选区只清触及块，
    /// 无选区清全文档
    RemoveDuplicateLines,
    // ---------- 行操作扩充（第 62 轮） ----------
    /// Tab↔空格互转：有选区只转触及块，无选区转全文档
    ConvertTabsSpaces(TabSpaceKind),
    /// 合并行：触及块合成一行；无选区 = 当前行并入下一行（末行 no-op）
    MergeLines,
    /// 拆分行：无选区在光标处断行（回车等价）；有选区把选区独立成行
    SplitLine,
    /// 删除空行/空白行：有选区只清触及块，无选区清全文档（幻影末行不参与）
    DeleteEmptyLines(BlankKind),
    // ---------- 书签套件（第 60 轮，仿主流编辑器书签导航） ----------
    /// 当前行书签开关（有则摘、无则加；随撤销/重做一并回滚）
    ToggleBookmark,
    /// 跳到下一个书签（光标之后最近者，到文档尾回绕开头）
    BookmarkNext,
    /// 跳到上一个书签（光标之前最近者，到文档头回绕末尾）
    BookmarkPrev,
    /// 清除全部书签
    BookmarksClearAll,
    /// 删除全部标记行（含各自行尾；随撤销一并恢复文本与书签）
    RemoveBookmarkedLines,
    /// 复制全部标记行到剪贴板（不改文档、不置脏）
    CopyBookmarkedLines,
    // ---------- P310（路线图 A6）：查找命中 ↔ 书签联动 ----------
    /// 把当前查找命中的**所在行**全部标成书签（去重；不改正文、不置脏）。
    /// 执行体 EditorCore::mark_hit_lines_as_bookmarks，返回的新增条数由消息层取
    MarkHitLinesAsBookmarks,
    /// 复制全部命中行的文本（升序去重；不改文档、不置脏）。
    /// 与 CopyBookmarkedLines 同款在消息层前置拦截，apply_edit 分支仅兜底
    CopyHitLines,
    // ---------- 括号匹配（第 61 轮） ----------
    /// 跳到配对括号的另一侧（光标须邻接括号；纯光标移动不产快照）
    JumpToMatchingBracket,
    // ---------- P312（路线图 C11）：光标跳转历史 ----------
    /// 跳回上一个出发点（Alt+←，对标项目 A #1733 / VS「Go Back」）；
    /// 栈空 ⇒ 静默 no-op。纯光标移动，不产快照
    NavBack,
    /// 前进到刚由 [`Self::NavBack`] 离开的落点（Alt+→）；栈空 ⇒ 静默 no-op
    NavForward,
    // ---------- 第 63 轮：插入日期时间 ----------
    /// 在光标处插入当前本地日期时间（F5，记事本同款）
    InsertDateTime,
    // ---------- 第 64 轮：行注释切换 ----------
    /// 行注释切换：触及块全部已注释则去掉一层前缀，否则加上；
    /// 前缀按当前语法查表（未知语法默认 `//`），Ctrl+Q
    ToggleLineComment,
    // ---------- 档5 第六笔：块注释切换 ----------
    /// 成对标记包住／解开触及的行块。标记按当前语法名查
    /// `editpad_core::block_comment_delims`（否决表→手写表→内置 metadata→没有），
    /// 判不出可用成对标记的语法（Python／YAML／bash／JSON／Ruby…）一个字都不动。
    /// **无默认键**：26 个 Ctrl+Shift 字母早已占尽（P129／档3 记录），
    /// 命令面板可见、设置 → 快捷键里可赋键，与 `switch_syntax` 同待遇。
    ToggleBlockComment,
    // ---------- 第 67 轮：列块编辑 ----------
    /// 取消列块选区（Esc；不入热键注册表，固定语义）
    CancelBlock,
    // ---------- P121：编辑手感——智能缩进与选区块缩进 ----------
    /// 回车：插入「换行 + 当前行行首空白」（智能缩进）；换行经 insert_str
    /// 统一入口归一为主导行尾。列块态不存活（apply_edit 白名单外先收块）
    Enter,
    /// Tab 键：bool = 是否 Shift 反缩进。有选区 = 触及行整块缩进/反缩进；
    /// 无选区 = 加缩进仍是插入制表符（原语义），反缩进作用于当前行。
    /// 列块态下加缩进仍走块内插制表符（apply_edit 白名单保路）
    TabKey(bool),
    // ---------- P122：词级删词（Ctrl+Backspace / Ctrl+Delete） ----------
    /// 删到词首（有选区退化为普通退格）
    DeleteWordLeft,
    /// 删到词尾（有选区退化为普通删除）
    DeleteWordRight,
    // ---------- P124：行操作扩展（对标主流编辑器行操作） ----------
    /// 行序反转（触及块/全文；回文块 no-op）
    ReverseLines,
    /// 按数值排序：行内第一个带符号整数为键，无数字行恒排末尾
    SortLinesNumeric(SortOrder),
    /// 按行长排序：行字符数为键
    SortLinesLength(SortOrder),
    /// 去连续重复行：每段连续重复只保留首次出现
    RemoveConsecutiveDuplicateLines,
    // ---------- P128：选区文本工具 ----------
    /// 应用选区文本工具（Base64/URL 编解码、MD5/SHA-256；语义见
    /// [`ToolKind`]，错误与幂等口径在 `EditorCore::apply_tool`）
    ApplyTool(ToolKind),
    // ---------- B10 Phase 2：多光标同步编辑与添加下一匹配 ----------
    /// 添加下一匹配（Ctrl+M，多光标）：把主光标当前词/选区文本的下一个
    /// 实例（环形搜索，跳过既有光标占用者）连词带选区加入附加光标集。
    /// 不改文档、不置脏；失败原因（不在词上/无匹配/封顶）由
    /// `EditorCore::add_next_match` 以 Err 带出给状态栏。
    AddNextMatch,
    // ---------- B10 二期首批（roadmap §9 第 7 行）：拆行多选 ----------
    /// 选区按行拆分（多光标）：选区触及的每一逻辑行在**正文末尾**各落一条光标，
    /// 随后打字／退格逐点同步。不改文档、不置脏、不产快照；拒绝原因（无选区／
    /// 超封顶）由 `EditorCore::split_selection_by_lines` 以 Err 带出给状态栏。
    SplitSelectionByLines,
    // ---------- 第 315 轮 C2：Markdown 行内标记包／解 ----------
    /// 包／解选区的行内标记（粗体／斜体／行内代码／删除线／链接一台机器）。
    /// 判据在 core 的 `editpad_core::markdown::wrap_action`，执行体
    /// `EditorCore::wrap_selection`。**列块态与多光标都不保路**：两道闸先收块／
    /// 先折叠光标集，那是刻意决定（一次包裹要在每行各插一对记号，等于另写一套
    /// 逐行编辑机器，收益却和「逐行手动包」没差别）。
    MarkdownWrap(editpad_core::markdown::MdInlineMarker),
    /// 块级 Markdown 格式命令（标题/列表/引用/任务框）。
    MarkdownBlock(editpad_core::md_edit::MdBlockOp),
    /// 用指定语言包成围栏代码块，或改写已有围栏的语言信息串。
    /// 载荷为空串 = 纯文本（不带语言标记）。
    MarkdownCodeBlockLang(String),
    /// 预览任务框点击：只在该行仍是期望状态时切换那一个字符。
    MarkdownTaskAt {
        line: usize,
        expected: bool,
    },
}

/// P128：选区文本工具种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    /// Base64 编码（选区）
    ToolBase64Encode,
    /// Base64 解码（选区；解码失败由 apply_tool 报 Err）
    ToolBase64Decode,
    /// URL 百分号编码（选区，RFC 3986 strict）
    ToolUrlEncode,
    /// URL 解码（选区；`+`→空格）
    ToolUrlDecode,
    /// MD5 摘要替换选区（小写十六进制）
    ToolMd5,
    /// SHA-256 摘要替换选区（小写十六进制）
    ToolSha256,
}

/// 大小写转换方向（第 58 轮；P124 增补词首大写）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseKind {
    Upper,
    Lower,
    /// 词首大写：每个「字母/数字连续段」首字符大写、段内其余小写
    /// （分隔符原样保留）
    Title,
}

/// 行首尾清理模式（第 58 轮）：去行首 / 去行尾 / 两端都去。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimMode {
    Leading,
    Trailing,
    Both,
}

/// 行排序方向（第 59 轮）。比较口径 = UTF-8 字节序（即 Unicode 码点序），
/// 大小写敏感：`Z` < `a`；排序稳定，相等行保持原相对次序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Ascending,
    Descending,
}

/// Tab↔空格转换方向与范围（第 62 轮）。制表位宽度恒等于渲染层
/// [`super::metrics::TAB_STOP_COLS`]（4），转换结果与绘制对齐严格一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabSpaceKind {
    /// 行首制表符 → 空格（首个非空白字符之前的 Tab 展开）
    LeadingTabsToSpaces,
    /// 全部制表符 → 空格
    AllTabsToSpaces,
    /// 行首空白段中的空格 → 制表符（行中空格不参与：行中空格常承担
    /// 对齐语义，收拢会改变视觉列——主流轻量编辑器同口径）
    LeadingSpacesToTabs,
}

/// 空行删除口径（第 62 轮）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlankKind {
    /// 仅删除零字符的空行
    Empty,
    /// 「只含空白」的行一并删除（全角空格/NBSP 等 `char::is_whitespace` 口径）
    Whitespace,
}

/// 列编辑器序号进制（B9 Phase 1）。仅决定数字形态，不带符号/补零
/// 参数——那些是 [`sequence_lines`] 的独立入参（对话框逐项可调）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumBase {
    Dec,
    Hex,
    Bin,
    Oct,
}

/// 列编辑器序号行数封顶（B9 设计 §3.1）：防御性保护撤销快照与绘制
/// 预算，与查找命中 500 条封顶同哲学。对话框确认路径据此拒绝。
pub(crate) const MAX_COLUMN_SEQ_ROWS: usize = 100_000;

/// 序号格式化：非负 `mag` 按进制转数字串并补零到 `pad` 位（0 = 不补）。
/// 手写循环除基（与 P128 手写哈希同款零依赖纪律）；`pad` 超上限钳 32。
fn format_seq_digits(mag: u64, base: NumBase, pad: usize, upper: bool) -> String {
    let digits: &str = match base {
        NumBase::Dec => "0123456789",
        NumBase::Hex => {
            if upper {
                "0123456789ABCDEF"
            } else {
                "0123456789abcdef"
            }
        }
        NumBase::Bin => "01",
        NumBase::Oct => "01234567",
    };
    let radix = digits.len() as u64;
    let mut buf = Vec::new();
    let mut v = mag;
    loop {
        buf.push(digits.as_bytes()[(v % radix) as usize]);
        v /= radix;
        if v == 0 {
            break;
        }
    }
    let pad = pad.min(MAX_COLUMN_SEQ_WIDTH);
    while buf.len() < pad {
        buf.push(b'0');
    }
    buf.reverse();
    String::from_utf8(buf).expect("数字表恒 ASCII")
}

/// B9 列编辑器序号序列（设计 §3.1 纯函数）：产 `rows` 行文本，第 i 行
/// = `start + i*step` 按进制格式化。步长可为负；累加走 `i64::saturating_add`
/// （对齐 P124 数值排序的饱和口径，溢出钳制在极值不回绕不 panic）；
/// 补零只作用于数字部分，负号在补零之外（`-005`）。行数封顶由调用方
/// （对话框确认路径 `column_editor_sequence`）按 [`MAX_COLUMN_SEQ_ROWS`]
/// 把关——本函数保持纯格式化。
pub(crate) fn sequence_lines(
    rows: usize,
    start: i64,
    step: i64,
    base: NumBase,
    width: usize,
    upper: bool,
) -> Vec<String> {
    let mut out = Vec::with_capacity(rows);
    let mut v = start;
    for _ in 0..rows {
        let s = if v < 0 {
            format!(
                "-{}",
                format_seq_digits(v.unsigned_abs(), base, width, upper)
            )
        } else {
            format_seq_digits(v as u64, base, width, upper)
        };
        out.push(s);
        v = v.saturating_add(step);
    }
    out
}

/// 序号补零宽度上限：超出钳制（64 位十进制最长 20 位，32 足够冗余）。
pub(crate) const MAX_COLUMN_SEQ_WIDTH: usize = 32;

/// 排序/去重的作用域块（第 59 轮）：有选区 = 触及块，无选区 = 全文档。
/// `lines` 为剥掉行尾的各行正文；幻影末行（文档以换行收尾时 ropey 多出的
/// 末尾空行）不是真实内容——参与排序会把末尾换行挪到文档头、参与去重会
/// 凭空吃掉尾随换行——故排除之，形态由 `push_nl` 在重建时补回。
pub(crate) struct LineBlock {
    /// 光标钳制用的原始触及范围（含被排除的幻影行）
    pub(crate) a: usize,
    pub(crate) b: usize,
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// 重建时是否在块尾补主导行尾（块不在文档末尾恒真；在文档末尾
    /// 时等于「原文档以换行收尾」）
    pub(crate) push_nl: bool,
    pub(crate) lines: Vec<String>,
}

/// 输入法上屏事件的裁决结果（P2 焦点过滤）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImeCommit {
    /// 未持有焦点：不消费，放行给其他控件（如查找框）。
    Ignored,
    /// 已消费；Some 为需要插入正文的文本（空提交仅清除预编辑）。
    Consumed(Option<String>),
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub(crate) doc: Document,
    pub(crate) cursor: CursorPos,
    pub(crate) anchor: Option<CursorPos>,
    /// 第 60 轮：书签集合随快照一并入栈——撤销/重做是「整体换文档」，
    /// 行号全盘漂移，唯一可靠的还原方式就是把书签当可回滚状态存档。
    /// 副作用：书签开关/清除也会占用撤销槽（与打字同待遇，见
    /// `toggle_bookmark` 注释）；`remove_bookmarked_lines` 因此能一次
    /// 撤销同时找回文本和书签。
    pub(crate) bookmarks: BTreeSet<usize>,
    /// B10 Phase 2（设计 §3.5）：附加光标集随快照入栈——一次撤销/重做
    /// 恢复完整多光标态。旧快照语义 = 空集（字段新增前入栈者没有该
    /// 状态可存），无迁移问题。
    pub(crate) extra_cursors: Vec<ExtraCursor>,
}

// ---------- 核心状态 ----------

// 两个缓存字段类型较深（clippy type_complexity）：别名让字段声明恢复
// 可读，语义见下方各字段文档（bracket_cache / sel_span_cache）。
type BracketCache = RefCell<Option<(CursorPos, Option<(usize, usize)>)>>;
type SelSpanCache = RefCell<Option<((usize, usize), Option<usize>)>>;

/// P296（第 205 轮，场景③「5 万条命中的全文替换」）：查找命中表的容器。
///
/// 存在的理由只有一个：绘制块原先每帧**线性扫整张表**，实测一帧被逐条检查的
/// 条目数恒等于表长（视口固定 16 行时，表长 1 千／5 千／5 万 ⇒ 检查 1 千／5 千／
/// 5 万次；台账第 198 轮把这条判否过，当时明写「那是眼力判断不是实测」）。
/// 收窄成二分窗口需要「按行升序」这个前提，而前提是**随表算出来的**——所以它
/// 和表放在同一个结构里、只由 [`FindHitTable::new`] 产出，不给"表换了、前提没
/// 换"留可表达的空间（本仓派生量与数据分家的口径分叉已第 5 次）。
#[derive(Debug, Clone, Default)]
pub(crate) struct FindHitTable {
    hits: Vec<editpad_core::MatchPos>,
    /// 可按行二分：表按 `line` 升序，且同行内按 `col` 不重叠。
    /// 后台扫描（`find_all` / `find_all_document` / `find_all_regex` 与整词过滤）
    /// 的扫描序天然满足；不满足时 [`Self::window`] 退回全表扫，语义与改前逐字相同。
    windowable: bool,
    /// L-19（第 215 轮）：**扫描是否因触到 `FIND_HITS_CAP` 而提前收工**。
    /// 由扫描方如实带出（它手里有"多探一条"的证据），不由表自己猜——
    /// 整词过滤后的条数可能远小于上限，那时"长度到没到上限"就不再是
    /// "结果完不完整"的证据了。
    capped: bool,
}

/// L-19：一次文档查找扫描最多收集多少条命中（导航用的表，不是"全部替换"）。
///
/// 为什么要有它：查找链此前**没有任何命中数上限**，而 `\d+` 打在 49MB 日志上
/// 实测产 **630 万**条 ⇒ 单份表 151 MB（`MatchPos`＝3×usize＝24 B），查找框里
/// 连打 5 个字符就是 5 次到货；`mem_guard_allows` 只按**正文**字节记账，
/// 这份峰值对它完全隐形（第 211 轮现量）。
///
/// 取 100 000 的依据：表本身 2.4 MB；滚动条刻度早就封顶 1 000 颗（P297）、
/// 「查找全部」面板另有 `FIND_ALL_MAX_ROWS`，所以导航侧真实用不满这个数。
/// ⚠️ 这条上限**只影响导航**（底色、刻度、Enter 步进、替换当前），
/// 不碰「全部替换」——那是 `replace_all_document` / `replace_all_regex` 另一条路，
/// 且早有自己的 4 000 000 字符上限，因此**不会有人因为截断而少替换一处**。
pub(crate) const FIND_HITS_CAP: usize = 100_000;

impl FindHitTable {
    /// 造表：截断到 `FIND_HITS_CAP`，并记住"扫描是否提前收工"。
    ///
    /// L-19 的截断放在这**唯一**一处——派生量（`windowable`/`capped`）与数据
    /// 分家是本仓第 6 次踩的坑，不给"表截了、前提没跟着算"留可表达的空间。
    /// 判序在**截断后**的表上算：留下的仍是原序的前缀，二分前提不受影响。
    pub(crate) fn new(mut hits: Vec<editpad_core::MatchPos>, capped: bool) -> Self {
        let capped = capped || hits.len() > FIND_HITS_CAP;
        hits.truncate(FIND_HITS_CAP);
        let windowable = hits.windows(2).all(|w| {
            w[0].line <= w[1].line
                && (w[0].line != w[1].line || w[0].col + w[0].len_chars <= w[1].col)
        });
        Self {
            hits,
            windowable,
            capped,
        }
    }

    /// L-19：结果是否因上限而不完整（状态栏据此明示，见 `fmt_hits_capped`）。
    pub(crate) fn capped(&self) -> bool {
        self.capped
    }

    pub(crate) fn hits(&self) -> &[editpad_core::MatchPos] {
        &self.hits
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }

    /// P297：命中表是否"按行升序、同行内按列不重叠"（即能否二分跳扫）。
    /// 判据在 [`FindHitTable::new`] 随表算好，与绘制窗口共用同一份前提。
    pub(crate) fn windowable(&self) -> bool {
        self.windowable
    }

    /// 可能落进视口 `[vis_first, vis_last]` 的那一段 `[lo, hi)`。
    ///
    /// * `hi` = 首条 `line > vis_last`；
    /// * `lo` = 首条 `line >= vis_first`，再往回退掉「起点在视口上方、却跨行进
    ///   来」的命中——绘制块的先判据 `line + len_chars` 正是这个形状（多行查询
    ///   的快照），退到第一条够不着视口的为止。回退之所以只看一条就够，靠的是
    ///   命中互不重叠：`j` 在停住那条之前 yet 真跨进视口 ⇒ `j` 必然盖住停住那条
    ///   的起点，与不重叠矛盾。
    ///
    /// 窗口只是**取候选**，绘制块里那句精确判据仍是唯一裁决，所以收窄不改变
    /// 画出来的东西——这条由 `p296_find_hit_scan_examines_only_the_viewport_window`
    /// （上界＋下界）与两条既有的开/关态逐像素护栏共同看守。
    fn window(&self, vis_first: usize, vis_last: usize) -> (usize, usize) {
        if !self.windowable {
            return (0, self.hits.len());
        }
        let hi = self.hits.partition_point(|h| h.line <= vis_last);
        let mut lo = self.hits.partition_point(|h| h.line < vis_first);
        while lo > 0 {
            let prev = &self.hits[lo - 1];
            if prev.line + prev.len_chars < vis_first {
                break;
            }
            lo -= 1;
        }
        (lo, hi)
    }
}

/// P283：整行文本的纪元键控 memo（`EditorCore::line_text_ref` 的存储）。
/// `bytes` 是已缓存字符串的字节数之和，用来封顶——长行文档里一行就能有几万字符。
#[derive(Default)]
pub(crate) struct LineTextMemo {
    pub(crate) epoch: u64,
    pub(crate) map: HashMap<usize, Rc<str>>,
    pub(crate) bytes: usize,
}
type LineTextMemoCell = RefCell<LineTextMemo>;
/// P162 可见行 shaping memo 的值：`(正文字体, 字号, 内容纪元, 字形起点表)`。
/// 起别名只为把四元组里那个 `Rc<[f32]>` 收进一处名字（clippy type_complexity）。
/// 第五项是 shaping 时的页面生效制表位宽度（M2/I3）：宽度变化与字号/字体/内容
/// 纪元同等失效 memo；xs 仍在 `.3`，既有检查该元组的测试口径不变。
type RowLayoutMemo = HashMap<usize, (Font, f32, u64, Rc<[f32]>, usize)>;

/// 围栏代码区的按行增量缓存：每行是否属代码区 + 该行处理后的围栏状态。
/// 正文在 offset 处突变时把 `offset` 所在行起的尾巴截掉，下一问从上一行状态续扫。
#[derive(Default)]
pub(crate) struct MdFenceCache {
    pub(crate) flags: Vec<bool>,
    pub(crate) states: Vec<editpad_core::md_edit::MdFenceState>,
}

pub struct EditorCore {
    pub doc: Document,
    pub cursor: CursorPos,
    /// 选区锚点；Some 时选区为 anchor..cursor（无序，取用时归一）
    pub anchor: Option<CursorPos>,
    /// 视口顶部的行号（浮点支持像素级平滑滚动）
    pub scroll_top: f32,
    /// 视口左缘的列偏移（像素；P13 水平滚动，行号栏不随之移动）
    pub scroll_left: f32,
    pub(crate) viewport_h: f32,
    /// 视口宽度（像素，整控件含行号栏；RedrawRequested 时同步）。
    /// 正文区可视宽 = 本值 − 行号栏宽。
    pub(crate) viewport_w: f32,
    pub(crate) dragging: bool,
    /// 垂直滚动条拖拽中：Some(按下点相对滑块顶部的像素偏移)
    pub(crate) scrollbar_grab: Option<f32>,
    /// 水平滚动条拖拽中：Some(按下点相对滑块左缘的像素偏移)（P13）
    pub(crate) hscrollbar_grab: Option<f32>,
    /// 最近一次键盘修饰键状态（控件层跟踪；滚轮事件不带修饰键，
    /// Shift+滚轮横向滚动依赖它，P13）
    pub mods: iced::keyboard::Modifiers,
    /// 全文档最大显示列数的高水位（P13）：水平行程的尺寸依据。
    /// 编辑只上调（量受影响行），整体替换文档时精确重算；
    /// 撤销/重做后可能略高于真实值（可向右滚出一小段空白），
    /// 属已知取舍——精确收缩需要 O(n) 重扫，不值得每步撤销付出。
    pub(crate) max_line_cols: usize,
    pub(crate) undo_stack: Vec<Snapshot>,
    pub(crate) redo_stack: Vec<Snapshot>,
    /// P37 打字成组撤销：Some(组内上次插入的结束字符偏移) = 当前处于
    /// 连续单字符输入组中。任何其他操作（光标移动、选区变更、删除类
    /// 编辑、撤销/重做、换文档、焦点离开）都会置 None 打断；
    /// 合并条件见 [`EditorCore::insert_str`]。
    pub(crate) typing_run: Option<usize>,
    /// P328 多光标成组打字（补设计 §3.2 第 3 点那条「首版不做」的取舍）：
    /// `Some(各点插入的结束字符偏移，升序)` ＝ 当前处于连续单字符输入组中。
    /// 与单光标那份是**两份独立状态**（合并条件不同：这里要求**全部**点都对齐），
    /// 打断点共用同一个汇点 `EditorCore::break_typing`——集合被改过、光标动过、
    /// 撤销/重做、换文档都一并作废。合并条件见 `EditorCore::multi_edit`。
    pub(crate) typing_run_multi: Option<Vec<usize>>,
    /// 语法高亮器；None = 纯文本快速路径。RefCell 让只读的 draw 也能推进状态。
    pub(crate) highlight: Option<RefCell<LazyHighlighter>>,
    /// 高对比度模式：正文强制使用主题前景色，暂停语法着色与后台铺色，
    /// 避免低对比度配色覆盖系统色。切换本身不改文档/撤销/脏标记。
    pub(crate) high_contrast: bool,
    /// 减少动画：光标常显不闪烁，滚动条不淡出，停掉只服务于这两项动效的
    /// 闪烁拍。切换本身不改文档/撤销/脏标记。
    pub(crate) reduce_motion: bool,
    /// 输入法预编辑串（组字过程中的拼音/候选串），提交前显示在光标处。
    pub(crate) preedit: Option<String>,
    /// ⑧（第 185 轮）：**上一帧真正画出来的**主光标锚点（控件相对坐标）。
    /// 组字期间画出来的光标在组字可显示尾（P115），重排存在时还会随重排
    /// 折到下一段（P118）——而 `caret_rect_relative()` 只有提交态位置。IME
    /// 候选框的锚点在 `Widget::update` 里取，那里拿不到本帧的 `DrawFrame`
    /// （preedit 实测宽与 reflow 都是绘制期产物），改前于是把候选框放在
    /// **组字串开头**、重排时还高一段。绘制点把用过的坐标记在这里，IME 侧
    /// 与绘制侧共用同一份事实；非组字帧恒 `None`（提交态几何本就精确，
    /// 不能拿上一帧的缓存去替代它）。
    pub(crate) ime_anchor: std::cell::Cell<Option<(f32, f32)>>,
    /// 正文字号（驱动行高与列宽）；默认 16，合法区间见 core 设置层。
    pub(crate) font_size: f32,
    /// 编辑器是否持有键盘焦点（点击编辑区置真，点击其他控件置假）。
    /// 输入法事件会广播给所有控件，必须靠它过滤——否则在查找框打字会进正文。
    pub focused: bool,
    /// 光标闪烁相位（打磨项）：应用层心跳每 ~530ms 翻转一次；
    /// 任何光标活动会重置为可见并刷新活动时刻，静止超时后按相位隐现。
    pub(crate) blink_on: bool,
    pub(crate) last_activity: Option<std::time::Instant>,
    /// P53：上次闪烁相位翻转的真实时刻——淡出动画期间心跳临时加密到
    /// 33ms 快拍，相位翻转仍按 CARET_BLINK_MS 门控，光标节奏不受影响。
    pub(crate) last_blink_at: Option<std::time::Instant>,
    /// P53：竖直滚动条最近活动时刻（滚动/滚动条交互/悬停命中区）。
    /// 淡出判定与绘制 alpha 都以它为基准；None = 从未活动（恒隐藏）。
    pub(crate) sb_activity: Option<std::time::Instant>,
    /// P38 落盘基线：最近一次已知「磁盘内容」的文档快照（rope 结构
    /// 共享克隆，O(1)）。撤销/重做后据此判断内容是否回到了已保存状态，
    /// 让 dirty 如实反映「与磁盘的差异」而不是「自保存后动过没有」。
    pub(crate) saved_baseline: Option<Document>,
    /// P42 实测列宽（真实字形 advance，像素/列）：控件层用排版段落实测
    /// 后注入。None = 未实测或测值无效，[`Self::char_width`] 回退固定假设。
    pub(crate) measured_char_w: Option<f32>,
    /// P150 行号栏实测单字宽（**行号字号**下的真实字形 advance，像素）。
    /// 行号文本盒宽度 = 位数 × 本值 + [`GUTTER_NUM_SLACK`]。刻意**不复用**
    /// [`Self::measured_char_w`] × [`GUTTER_FONT_SCALE`] 线性折算：折算值
    /// 在比例/自定义字体下与真实 advance 有偏差，偏差为「估算偏窄」时上游
    /// 把行号末位字形整段裁掉（用户复现：霞鹜臻楷 GB + 24px，10/11/12 只
    /// 画出首位）。None = 未实测，回退线性折算（既有行为）。
    pub(crate) gutter_char_w: Option<f32>,
    /// P154：行号栏字形族。`None` = 用本帧正文字体（拆分前口径，逐像素
    /// 等价）；`Some(font)` = 行号栏独立族（应用层按界面语言/系统清单解析，
    /// 见 [`crate::fonts::pick_gutter_font_family`]）。
    ///
    /// 只影响行号栏**字形与字宽实测**，不改行高（`line_height` 仍由正文字号
    /// 决定）——换行号字体不会让行距抖动。下发时 [`Self::set_gutter_font`]
    /// 会作废度量键，控件层下一帧按新族重测 `gutter_char_w` 与墨迹盒。
    pub(crate) gutter_font: Option<Font>,
    /// P88 字形墨迹在行盒内的上边距（px）：光标/选区等行盒装饰矩形的
    /// 纵向对齐基准——字形在行盒（行高 = 字号 × 1.375）内按字体度量
    /// 下浮 1~6px（实测 CJK 等宽钉字 ≈ 4px），行盒顶对齐会让装饰墨迹
    /// 悬在首行上方空带（用户截图「黑点/色带残影」根因）。控件层按
    /// (字体, 字号) 用同源渲染管线实测注入；未测量保持 0（旧行为）。
    pub(crate) ink_offset: f32,
    /// P89：字形墨迹高度（px，与 [`Self::ink_offset`] 成对注入）：行盒内
    /// 墨迹顶→底跨度（metrics 同源扫描实测）。选区/列块等「面状」装饰
    /// 按墨迹盒垂直居中需要它（P88 只对齐顶边 → 单选字被顶在带顶不
    /// 居中）。默认 0 = 未实测 → [`Self::decoration_inset`] 公式自动得 0
    /// （整行盒装饰 = 旧行为），恒安全。
    pub(crate) ink_height: f32,
    /// P42 度量键：最近一次实测尝试的 (正文字体, 字号, 行号字体)。
    /// 与上字段配对去重——键相同即「已按当前字体/字号测过（无论成败）」，
    /// 避免每帧重测；字体切换（P34）/字号变更 / **行号字体下发（P154）**
    /// 时换键重测校准。行号字体为 None = 跟随正文字体（旧键语义）。
    pub(crate) metric_key: Option<(Font, f32, Option<Font>)>,
    /// P162：文档内容纪元——`invalidate_highlight_from`（全部正文突变
    /// 的唯一汇点）每次自增。行布局 memo（下）及未来一切「按行内容
    /// 键控的帧间缓存」的新鲜度底座：纪元相同 ⇒ 内容未变。
    pub(crate) content_epoch: u64,
    /// Markdown 围栏代码区的按行增量缓存（不参与撤销快照，正文改动即截尾）。
    pub(crate) md_fence_cache: RefCell<MdFenceCache>,
    /// 行级真实布局缓存（第 40 轮根治）：line → 每个字符起点的真实像素 x
    /// （长度 = 行字符数 + 1，末项 = 行尾 x）。由控件层每帧按可见行 shaping
    /// 注入（与正文绘制同源段落）；未注入的行回退列模型。命中时光标/选区/
    /// 点击/高亮分片一律按字形真实位置定位——与绘制零误差，字体回退、
    /// 分数宽度、连字、TAB 实际展开全部如实反映，静态列模型的任何假设
    /// 破缺（非等宽字体、非整倍字号）都不再产生累计漂移。
    ///
    /// P277：值改 `Rc<[f32]>`——memo 命中的行每帧只是 refcount +1，不再把整张
    /// 字形表按行复制一遍（见 [`Self::set_row_layout`]）。
    pub(crate) row_layouts: HashMap<usize, Rc<[f32]>>,
    /// P162：可见行 shaping memo。key = 行号，值 = (正文字体, 字号, 内容纪元, xs)。
    /// 三元键全匹配才复用——行内容变化经纪元失配（汇点自增）、字体/字号
    /// 变化经显式键失配，均无外部失效点。命中行零 shaping、零行文本读取；
    /// 此前每帧对 ~50 个可见行全量重做段落 shaping（闪烁/滚动帧白付），
    /// memo 后仅编辑行与滚入行现算。容量超限整体清空（有界内存）。
    pub(crate) row_layout_memo: RowLayoutMemo,
    /// P453：下一次成帧可用来做**增量行布局**的申报——(逻辑行, 改动列)。
    /// 由 `invalidate_highlight_span` 在「单行申报 + 行数未变」时写入，
    /// `refresh_visible_row_layouts` 每帧 **take 一次**（取走即清）：
    /// 成帧前再来第二次编辑就清空（旧表已是两键之前的，不能再拿来平移）。
    pub(crate) row_reshape_hint: Option<(usize, usize)>,
    /// 测试钩子（P453）：增量路径真的被走到的次数（与"整行 shaping 字符数"
    /// 分家——只看后者会把"补了 1 个字符就收工"也读成没优化）。
    #[cfg(test)]
    pub(crate) patched_row_layouts: std::cell::Cell<usize>,
    /// P443：`row_layouts` 里那批表是**哪一版正文**注入的（`content_epoch` 同底座）。
    /// 前缀表只在"本帧真注入过"时才敢用于命中测试——打字后纪元一变，上一帧的
    /// 前缀对插入点之后的字符已经失配，那种帧一律退回列模型（＝改前口径）。
    pub(crate) row_layouts_epoch: u64,
    /// P116 字号戳：row_layouts 注入时的字号——缩放下旧字号布局会
    /// 「长度对齐但字宽过期」（旧 xs 在缩放帧被 px_of/断行误用 →
    /// 缩小留白/放大超右缘，用户复报；trusted_xs/px_of 必须按字号
    /// 过滤，失配回退按折算 char_w 的列模型，正确近似到下一帧注入）。
    pub(crate) row_layouts_font_size: f32,
    /// 已注入行宽的最大值（与 row_layouts 同步维护）：水平行程钳制上界的
    /// 真实补充——列模型 `max_line_cols` 对分数/超宽字形可能欠估，
    /// 不补则超宽行滚不到头、光标越界。
    pub(crate) max_row_width_px: f32,
    /// 缩短类编辑/撤销重做后置位：`max_line_cols` 高水位可能过估
    /// （只升不降的既有取舍），由 [`Self::clamp_scroll_horizontal`] 按
    /// 冷却窗惰性全量重算收敛——否则删除超宽行后水平滚动条永不消失。
    pub(crate) max_cols_stale: bool,
    /// 上次全量重算 `max_line_cols` 的时刻（限流用，见上字段）。
    pub(crate) max_cols_checked: Option<std::time::Instant>,
    /// ⑤（第 183 轮）：折行索引「整表重置后未对账」窗口的**分摊收敛游标**——
    /// 下一次要重算的第一行行号。全量一次是 O(文档字符数)（实测 debug profile
    /// 6 万行 ≈975 ms），改宽时每帧一次绝不可接受，故每次只推进行数上限
    /// （见 `motion.rs` 的 `WRAP_RECONCILE_STEP`）。
    pub(crate) wrap_sweep_next: usize,
    /// 游标所属的折行像素预算：预算再漂移 ⇒ 重置过的表必须从头扫
    /// （旧游标之前的行在新预算下已经是「每行 1 段」的占位值）。
    pub(crate) wrap_sweep_px: f32,
    /// 书签行集合（0 起行号，升序）。第 60 轮书签套件的状态底座：
    /// * 会话级标注——不写入文件、不入会话快照（重启即清，主流编辑器
    ///   同口径），也不参与置脏判定；
    /// * 行结构编辑同步平移/删除（各编辑路径内的 remap 注释）；
    /// * 撤销/重做经快照整体回滚（见 `Snapshot::bookmarks`）。
    pub(crate) bookmarks: BTreeSet<usize>,
    /// 查找命中高亮（P123）：查找栏开态时视口内全部命中的底色数据源。
    /// 数据 = 查找栏后台扫描的命中表（app 在 FindScanDone 时下发）；
    /// 编辑后命中位置可能短暂漂移（防抖重扫完成前为旧位置），与主流
    /// 编辑器一致可接受；不参与撤销/快照/置脏，换文档（reset_document）
    /// 与关栏即清空。
    ///
    /// P301：装的是 `Rc` 而不是表本体——查找链的两个持有者（应用层的
    /// `Editpad::matches` 与本字段）共用同一份，安装＝引用计数 +1。改前每次
    /// 扫描完成都为编辑器整表另抄一遍，并顺带在 UI 线程重跑一遍 O(表长) 的
    /// 判序（50 万条命中＝抄 50 万条 + 问 499 999 对，读数见日档第 210 轮）。
    pub(crate) find_hl: Rc<FindHitTable>,
    /// 测试钩子（命中表剔除契约，第 205 轮）：整帧 `draw_find_hits` 被**逐条
    /// 检查**的命中条目数。取串次数管不住「命中表本身多长」这一维——视口外的
    /// 命中一条正文都不碰，却每条都要过一遍行界比较，所以表长 5 万时那是每帧
    /// 5 万次白比较。本计数与机器负载无关。生产构建整字段不参与编译。
    #[cfg(test)]
    pub(crate) find_hit_checks: std::cell::Cell<usize>,
    /// 测试钩子（P301）：编辑器层**自己造表**装上来的次数——每次都是 UI 线程
    /// 上一遍 O(表长) 判序。生产链装的是后台线程造好的表（`install_find_hits`），
    /// 本计数恒 0；它回到 1 就说明判序那趟又搬回 UI 线程了。
    #[cfg(test)]
    pub(crate) find_table_ui_builds: std::cell::Cell<usize>,
    /// 括号匹配查询缓存（第 61 轮）：键 = 光标位置，值 = 该位置的匹配
    /// 结果（含 None）。draw 每帧查询、命中即零扫描——孤立括号的封顶
    /// 扫描（MAX_BRACKET_SCAN_CHARS）只在新光标位付一次。RefCell 让
    /// 只读的 draw 也能维护缓存（与高亮器同手法）；内容变更经
    /// `invalidate_highlight_from` 统一失效（全部正文突变路径的唯一汇点）。
    pub(crate) bracket_cache: BracketCache,
    /// 选区显示跨度缓存（第 63 轮状态栏统计）：键 = 选区字节偏移对，
    /// 值 = 显示字符数（None = 无选区）。跨行精确计数是 O(选区行数)，
    /// 状态栏每帧查询必须有缓存；失效走同一汇点（P81 口径）。
    pub(crate) sel_span_cache: SelSpanCache,
    /// P283：`line_text_ref` 的 memo。键 = 行号，新鲜度 = `content_epoch`
    /// （正文突变的唯一汇点，与行布局 memo 同一底座）；纪元一变整体清空。
    pub(crate) line_text_memo: LineTextMemoCell,
    /// P293：整行 memo 逐出用的"本帧可见行区间"快照，由
    /// [`EditorCore::refresh_visible_row_layouts`] 每帧刷新。
    /// **只影响缓存逐出**，不是正确性依据：读到陈旧值至多让缓存少留一会儿，
    /// 表本身仍按 `content_epoch` 失效。之所以不现算 `visible_range()`——
    /// `line_text_ref` 会在 `visual_row_of` 的 `wrap.borrow_mut()` 持锁期间被调进来，
    /// 那里再碰 wrap 就是 `already borrowed` panic。
    pub(crate) memo_window: (usize, usize),
    /// 不可见字符覆盖标记开关（第 63 轮）：渲染层读取；不影响文档
    /// 模型/命中测试/查找。经 set_invisibles 由应用层从 Settings 下发。
    pub(crate) show_whitespace: bool,
    pub(crate) show_line_endings: bool,
    /// B12（变更历史行边条）：开关，经 [`EditorCore::set_change_strip`] 由应用层
    /// 从 Settings 下发，**仅影响绘制**——不参与置脏、不进撤销快照。裸 core
    /// 默认关（与 `indent_guides` 同款取舍：无头夹具造的 core 不该凭空多墨迹）。
    pub(crate) change_strip: bool,
    /// B12：落盘基线的**代次**。`mark_saved` / `clear_saved_baseline` /
    /// `reset_document` 各推进一格——`content_epoch` 只跟着正文走，而"保存
    /// 成功"那一刻动的只有基线：单键缓存会在那一刻继续把已存的行报成没存。
    pub(crate) baseline_epoch: u64,
    /// B12：算好的行标记缓存（读路径见 [`EditorCore::change_mark_at`]）。
    /// `RefCell` 是因为绘制只拿到 `&self`（与 `row_layouts` 同一手法）。
    pub(crate) change_memo: RefCell<Option<ChangeMemo>>,
    /// 测试钩子：边条**重算次数**与**累计行内容哈希次数**。两个都是次数命题，
    /// 与机器负载无关（台账 O-1/P283 的口径）。
    #[cfg(test)]
    pub(crate) change_diffs: std::cell::Cell<u64>,
    #[cfg(test)]
    pub(crate) change_keys: std::cell::Cell<u64>,
    /// 测试钩子（O-1 虚拟化契约）：`line_text()` 的**实际取串次数**。
    /// 帧成本断言在忙机器上既可能假绿也可能假红（台账 P69 自己就为此把
    /// 光栅一项降级为「只打印不设限」），而「绘制循环按视口规模跑、不按
    /// 文档规模跑」这条契约本质是**次数**命题，与机器性能无关。
    /// 生产构建整字段不参与编译。
    #[cfg(test)]
    pub(crate) line_text_calls: std::cell::Cell<usize>,
    /// 测试钩子（第 206 轮 L-14）：`visual_row_of` 被调用的**次数**。
    /// P291 去掉的是每次调用的整行取串，这一档问的是"每帧要调多少次"——
    /// 开态下一次换算要走折行 memo 与段序定位，次数本身就是成本。
    #[cfg(test)]
    pub(crate) visual_row_calls: std::cell::Cell<usize>,
    /// 测试钩子（横向剔除契约）：整帧交给文本 shaping 的**字符数**合计。
    /// 取串次数管不住「单行超长」这一维（一行只取一次串，却可以有几百万
    /// 字符进 shaping），故另设本计数。生产构建整字段不参与编译。
    #[cfg(test)]
    pub(crate) shaped_chars: std::cell::Cell<usize>,
    /// 测试钩子（P443 前缀额度契约）：本帧交给**排版**（行级字形起点表）的字符数
    /// 合计，按 memo 未命中时真正进 `shape_row_xs` 的那一段结算。
    /// 与 `shaped_chars` 分家：那一根量的是绘制侧递交的字符数（第 160 轮已按视口
    /// 截住），这一根量的是排版侧——超长行滚动帧的主项就在这里。
    #[cfg(test)]
    pub(crate) layout_shape_chars: std::cell::Cell<usize>,
    /// 测试钩子（不可见字符标记的横向剔除契约，第 183 轮）：整帧交给绘制闭包的
    /// **标记个数**。标记是纯 A 层 quad，屏外那几百个照样进层栈、照样栅格化，
    /// 所以这一项直接就是软渲染的像素工作量。生产构建整字段不参与编译。
    #[cfg(test)]
    pub(crate) ws_marks: std::cell::Cell<usize>,
    /// 测试开关（关态标记横向剔除的老口径对照）：置 true 时不可见字符标记一圈
    /// 恒按整行递交，即第 183 轮之前。与 [`Self::h_clip_off`] **各管一头**。
    #[cfg(test)]
    pub(crate) ws_clip_off: bool,
    /// 测试开关（横向剔除的老口径对照）：置 true 时 `h_clip_window` 恒返回整行，
    /// 即第 160 轮之前的绘制路径。像素等价性用例拿它当**改前算法的 oracle**——
    /// 同一份文档、同一次滚动，只切这一个开关，两帧必须逐像素相同。
    #[cfg(test)]
    pub(crate) h_clip_off: bool,
    /// 测试开关（P443 **超长行前缀 shaping** 的老口径对照）：置 true 时可见行一律
    /// 整行进排版，即第 323 轮之前。给像素/命中对拍当同一帧 oracle 用——
    /// 同一份长行文档、同一次滚动，只切这个开关，两帧必须逐像素相同、点击落点
    /// 必须逐列相同。生产构建恒 false。
    #[cfg(test)]
    pub(crate) line_shape_cap_off: bool,
    /// 测试开关（关态预编辑下划线摘除，供像素守卫当**改前/改后 oracle**）：
    /// 置 true 时 C 层只画组字串本身、不画那 2px 下划线。生产构建里
    /// [`Self::preedit_ul_off`] 恒 false，本字段不参与任何逻辑。
    #[cfg(test)]
    pub(crate) preedit_ul_off: bool,
    /// 测试开关（组字行**插入重排**摘除，第 173 轮）：置 true 时
    /// `compute_reflow` 恒返回 `None`，即回退到 `pre_slot` 三段式老路径。
    /// P118 那条用例原本分不清这两支（第 170 轮第①步现证：短路后它不红），
    /// 加强版拿本开关当"重排 vs 回退"的同一帧 oracle。生产构建恒 false。
    #[cfg(test)]
    pub(crate) preedit_reflow_off: bool,
    /// P133：悬停链接的字符区间 `(line, c0, c1)`（下划线绘制数据源）。
    /// 鼠标移动探测写入；编辑后经失效汇点清空（跨度可能失配）。
    pub(crate) link_hover: Option<(usize, usize, usize)>,
    /// P133：上次链接探测的 `(line, col)`——相同则跳过重探测（鼠标移动
    /// 事件高频，探测含路径存在性 stat，须去抖）。
    pub(crate) last_link_probe: Option<(usize, usize)>,
    /// P133：相对路径链接的解析基准（本页文件所在目录）。经 set_base_dir
    /// 由应用层在 tab.path 变更处下发；None = 只按原样路径判定存在性。
    pub(crate) base_dir: Option<std::path::PathBuf>,
    /// P135：拖拽移动/复制选区的瞬态会话（None = 无拖拽）。仅会话内，
    /// 不入快照；编辑后随失效汇点自然作废（finish 时清）。
    pub(crate) dnd: Option<super::dnd::DndState>,
    /// P307：连击记账 `(序号, 行, 列, 时刻)`——最近一次正文左键按下。
    /// 序号活过释放（双击 = 按下—释放—按下），换文档/失焦不复位也无害：
    /// 判定同时要求同行且列距在容差内。
    pub(crate) click_last: Option<(u8, usize, usize, std::time::Instant)>,
    /// P307：拖选粒度（双击后按词、三击后按行；释放回落逐字符）。
    pub(crate) drag_gran: super::click::DragGran,
    /// P307：本次连击的按下点——拖选时以它为基准扩整词/整行，释放清空。
    pub(crate) click_base: Option<CursorPos>,
    /// P312（路线图 C11）：光标跳转历史。「跳之前所在的落点」栈，
    /// Alt+← 弹回、Alt+→ 弹进。只记**远距离跳转**（点击、转到行、
    /// 书签跳、查找命中跳、连击选择），逐字符/逐词的键盘移动不入栈——
    /// 否则按几下方向键就把历史冲满，"跳回去"再也找不到真正的出发点。
    pub(crate) nav_back: Vec<CursorPos>,
    /// P312：Alt+→ 的前进栈。任何**新的**跳转出发点会清空它（与浏览器同口径）。
    pub(crate) nav_fwd: Vec<CursorPos>,
    /// P132：缩进参考线开关（路线图 C4）。经 set_indent_guides 由应用层
    /// 从 Settings 下发，仅影响绘制。
    pub(crate) indent_guides: bool,
    /// P132：右缘标尺列（路线图 C5），0 = 关。经 set_edge_column 下发。
    pub(crate) edge_column: u32,
    /// M2/I2：本页**生效的制表位宽度**（已把全局「自动」解析为 4）。
    /// 缩进设置由应用层经 [`Self::set_tab_settings`] 下发；这里只存页面
    /// 真正消费的那一份值，不在各编辑路径里回头读全局 Settings。
    /// I2 只接编辑语义；渲染几何在 I3 前仍按历史常量走，二者不混用。
    pub(crate) tab_width: usize,
    /// M2/I2：本页生效的 Tab 形态（自动 / 制表符 / 空格）。自动档沿用
    /// 现行推断与写法；显式档压过文档推断，写空白与缩进都读这一份。
    pub(crate) tab_behavior: editpad_core::settings::TabBehavior,
    /// 列块选区（第 67 轮 ⑮）：None = 普通模式。与单选区（anchor/cursor）
    /// 互斥——建立/存在期间任何普通导航或编辑先清除块态。
    /// pub(crate) 仅限测试直接构造状态；生产路径走 begin/update/finish。
    pub(crate) block_sel: Option<BlockSel>,
    /// B10：附加光标集（空 = 单光标恒等退化；生产路径走 toggle/collapse）
    pub(crate) extra_cursors: Vec<ExtraCursor>,
    /// 列块拖拽进行中（view 层鼠标状态机的 core 侧镜像）：
    /// true = Alt+Shift 按下未松开，CursorMoved 持续更新 head。
    pub(crate) block_dragging: bool,
    /// 软换行接线态（第 73 轮 ⑯）：开关 + Fenwick 视觉行索引 + 代次失效。
    /// RefCell 手法同高亮器/括号缓存——只读的 draw/hit_test 也要能懒惰
    /// 推进 memo（visible 查询是唯一消费方；确保生产路径读校验）。
    pub(crate) wrap: RefCell<WrapCache>,
    /// 竖向移动的目标像素列（第 73 轮 ⑯，主流 goal-column 口径）：进入
    /// Up/Down/PageUp/PageDown 序列时记录当前光标 x，序列内沿用；任一
    /// 非竖向操作（左右移/编辑/点击/跳转/撤销重做）清除（P37 打断口）。
    pub(crate) goal_px: Option<f32>,
    /// 完整键盘导航（多光标）：每个附加光标各自的竖向目标像素列，按
    /// 当前落点索引。只在竖向移动序列里存在；任何非竖向动作经
    /// [`EditorCore::clear_vertical_goal`] 连同主光标目标一起清空。
    /// 不进撤销快照：撤销/重做恢复光标后目标列为空。
    pub(crate) extra_goals: HashMap<CursorPos, f32>,
    /// P99：软换行折行预算是否按垂直滚动条可视带宽让位（滚动条需要
    /// 出现时为 true，由控件层 draw 每帧按 `VScrollbar::measure` 的
    /// needed 更新）。开态内容超出视口 → 折行文本在滑块左侧收尾，
    /// 行尾字符不被盖住/显得截断；内容放得下 → 零预留全宽贴边
    /// （P95 口径保留）。判定稳定性见 [`Self::set_wrap_sb_reserve`]。
    pub(crate) wrap_sb_reserve: bool,
    /// 覆写模式（P125）：Insert 键切换；打字（单字符、无选区、行内有
    /// 字符）替换光标处字符而非插入，行尾/换行/粘贴/IME 上屏照常插入。
    /// 每页独立状态、不持久化、不入快照；换文档复位为插入。
    pub(crate) overwrite: bool,
    /// 只读锁定（P126）：Ctrl+R 切换；一切改内容动作在 apply_edit 总闸
    /// 拒收（判定清单 edit_op_mutates，未识别变体 fail-safe 默认拒绝），
    /// 光标导航/书签标注照常。每页独立、不持久化，跨重载保持（用户
    /// 显式设定，静默重载不得擅改）。
    pub(crate) read_only: bool,
    /// P449（路线图 B11）：本功能自动补上的闭括号字符栈（栈顶＝离光标最近、
    /// 应先被消费的那一个）；空 = 没有本功能补的闭括号。
    ///
    /// 记字符而不是偏移：`(|)` 里继续打字会把闭括号一路右移，绝对偏移每插一个
    /// 字符都得跟着搬；字符标记每次现量左右邻居重验，不存在陈旧偏移。栈而不是
    /// 单个字符：嵌套 `([` 依次补出外层 `)` 再内层 `]`，得到 `[')', ']']`；连续
    /// 越过或整对退格各弹栈顶一次，全部消费完后紧接着的用户既有闭括号不再被误认。
    ///
    /// 清空点是打字组汇点 [`Self::break_typing`] 与换文档
    /// [`Self::drop_stale_coordinate_state`]；每页独立、不持久化、不入快照
    /// （同 `overwrite` 那一族）。
    pub(crate) auto_closers: Vec<char>,
}

/// 光标闪烁半周期。
pub const CARET_BLINK_MS: u64 = 530;
/// 光标活动后的常显窗口（移动/输入时不受闪烁相位影响）。
pub(crate) const CARET_ACTIVE_MS: u128 = 450;

/// P53：竖直滚动条闲置窗——距上次滚动/滚动条交互不超过该时长保持全显。
pub const SCROLLBAR_IDLE_MS: u32 = 900;
/// P53：淡出动画时长（闲置后从全显线性降到隐藏）。
pub const SCROLLBAR_FADE_MS: u32 = 300;
/// P53：淡出动画的重绘节拍（CaretTick 常驻链在淡出期间切换到的快拍间隔）。
pub const SCROLLBAR_FADE_TICK_MS: u64 = 33;

/// P53：竖直滚动条淡出 alpha（纯函数可单测）——闲置窗内全显 1.0；其后
/// [`SCROLLBAR_FADE_MS`] 内线性降到 0.0；再后恒 0（不回弹）。
pub fn scrollbar_alpha(idle_ms: u32) -> f32 {
    if idle_ms <= SCROLLBAR_IDLE_MS {
        1.0
    } else {
        let remaining = (SCROLLBAR_IDLE_MS + SCROLLBAR_FADE_MS).saturating_sub(idle_ms);
        remaining as f32 / SCROLLBAR_FADE_MS as f32
    }
}

impl Default for EditorCore {
    fn default() -> Self {
        Self {
            doc: Document::new(),
            cursor: CursorPos::default(),
            anchor: None,
            scroll_top: 0.0,
            scroll_left: 0.0,
            viewport_h: 400.0,
            viewport_w: 800.0,
            dragging: false,
            scrollbar_grab: None,
            hscrollbar_grab: None,
            mods: iced::keyboard::Modifiers::empty(),
            max_line_cols: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            typing_run: None,
            typing_run_multi: None,
            highlight: None,
            high_contrast: false,
            reduce_motion: false,
            preedit: None,
            ime_anchor: std::cell::Cell::new(None),
            font_size: FONT_SIZE_DEFAULT,
            focused: true,
            blink_on: true,
            last_activity: None,
            last_blink_at: None,
            // P53：boot 即全显（打开长文档时滚动条立即可用），闲置后淡出
            sb_activity: Some(std::time::Instant::now()),
            // P38：未命名页的基线 = 初始空内容——撤销回空白即可安全关页
            saved_baseline: Some(Document::new()),
            // P42：默认未实测，走 0.5625 固定假设（既有契约不变）
            measured_char_w: None,
            // P150：行号栏字宽同样未实测起步（回退线性折算）
            gutter_char_w: None,
            // P154：行号栏字形族默认 = None（运行时回落本帧正文字体，
            // 与拆分前逐像素等价）；应用层按语言/系统清单下发等宽族
            gutter_font: None,
            ink_offset: 0.0,
            // P89：默认 0 = 未实测（decoration_inset 自动退化为整行盒）
            ink_height: 0.0,
            metric_key: None,
            content_epoch: 0,
            md_fence_cache: RefCell::new(MdFenceCache::default()),
            row_layouts: HashMap::new(),
            row_layout_memo: HashMap::new(),
            row_reshape_hint: None,
            #[cfg(test)]
            patched_row_layouts: std::cell::Cell::new(0),
            row_layouts_font_size: 0.0,
            row_layouts_epoch: 0,
            max_row_width_px: 0.0,
            max_cols_stale: false,
            max_cols_checked: None,
            wrap_sweep_next: 0,
            wrap_sweep_px: 0.0,
            bookmarks: BTreeSet::new(),
            find_hl: Rc::new(FindHitTable::default()),
            #[cfg(test)]
            find_hit_checks: std::cell::Cell::new(0),
            #[cfg(test)]
            find_table_ui_builds: std::cell::Cell::new(0),
            bracket_cache: RefCell::new(None),
            sel_span_cache: RefCell::new(None),
            line_text_memo: RefCell::new(LineTextMemo::default()),
            memo_window: (0, 0),
            show_whitespace: false,
            show_line_endings: false,
            // B12：边条开关由应用层从 Settings 下发（默认开），裸 core 关；
            // 缓存与代次都是空起始
            change_strip: false,
            baseline_epoch: 0,
            change_memo: RefCell::new(None),
            #[cfg(test)]
            change_diffs: std::cell::Cell::new(0),
            #[cfg(test)]
            change_keys: std::cell::Cell::new(0),
            #[cfg(test)]
            line_text_calls: std::cell::Cell::new(0),
            #[cfg(test)]
            visual_row_calls: std::cell::Cell::new(0),
            #[cfg(test)]
            shaped_chars: std::cell::Cell::new(0),
            #[cfg(test)]
            layout_shape_chars: std::cell::Cell::new(0),
            #[cfg(test)]
            ws_marks: std::cell::Cell::new(0),
            #[cfg(test)]
            h_clip_off: false,
            #[cfg(test)]
            line_shape_cap_off: false,
            #[cfg(test)]
            ws_clip_off: false,
            #[cfg(test)]
            preedit_ul_off: false,
            #[cfg(test)]
            preedit_reflow_off: false,
            // P132：绘制开关默认关（Settings 默认 true 在应用层下发时生效；
            // 无头测试构造的裸 core 不画参考线）
            indent_guides: false,
            edge_column: 0,
            // M2/I2：裸 EditorCore 与默认设置同值（自动/4）；应用层建页/改设置时下发。
            tab_width: TAB_STOP_COLS,
            tab_behavior: editpad_core::settings::TabBehavior::Auto,
            // P133：链接悬停/基准目录默认无
            link_hover: None,
            last_link_probe: None,
            base_dir: None,
            // P135：无拖拽会话
            dnd: None,
            // P307：无连击、逐字符拖选
            click_last: None,
            drag_gran: super::click::DragGran::Char,
            click_base: None,
            // P312：跳转历史从空开始
            nav_back: Vec::new(),
            nav_fwd: Vec::new(),
            block_sel: None,
            block_dragging: false,
            // B10：多光标附加集默认空 = 恒等退化（既有全量测试守护）
            extra_cursors: Vec::new(),
            wrap: RefCell::new(WrapCache::new()),
            goal_px: None,
            extra_goals: HashMap::new(),
            wrap_sb_reserve: false,
            overwrite: false,
            read_only: false,
            // P449：没有"刚补上的右括号"这一说（新页什么都没打过）
            auto_closers: Vec::new(),
        }
    }
}

impl EditorCore {
    // ---------- 字号与几何度量 ----------

    /// 当前正文字号。
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// 行高（像素）= 字号 × 1.375。
    pub fn line_height(&self) -> f32 {
        self.font_size * 1.375
    }

    /// 单列字符宽（像素）。
    ///
    /// P42：优先用 [`Self::measured_char_w`]——控件层按真实字形 advance
    /// 实测的等宽列宽；未实测（或测值无效）回退固定假设 `字号 × 0.5625`。
    /// 假设值按 Consolas（≈0.55em）估的：P33 钉 NSimSun（0.5em）后每字符
    /// 累计 +1px 漂移，光标压字/离字（P42）皆源于此，实测后归零。
    pub fn char_width(&self) -> f32 {
        self.measured_char_w.unwrap_or(self.font_size * 0.5625)
    }

    /// 行号栏单字宽（像素，行号字号下）。
    ///
    /// P150：优先用 [`Self::gutter_char_w`]（控件层按**行号字号**实测的
    /// 真实 advance）；未实测回退 [`Self::char_width`] × [`GUTTER_FONT_SCALE`]
    /// 线性折算（既有行为，等宽字体下二者相等）。
    pub fn gutter_char_width(&self) -> f32 {
        self.gutter_char_w
            .unwrap_or_else(|| self.char_width() * GUTTER_FONT_SCALE)
    }

    /// P154：下发行号栏字形族（`None` = 回落本帧正文字体，即拆分前口径）。
    ///
    /// 度量键一并作废：控件层 `ensure_measured_char_width` 下一帧按新族重测
    /// 行号字宽与墨迹盒（键含字体，改族必然重测）。**行高不受影响**（仍由
    /// 正文字号决定），故换行号字体不会让行距/滚动口径发生变化。
    pub(crate) fn set_gutter_font(&mut self, font: Option<Font>) {
        if self.gutter_font != font {
            self.gutter_font = font;
            self.metric_key = None;
        }
    }

    /// P154：本帧行号栏实际使用的字形族（`None` = 未下发，用正文字体）。
    pub(crate) fn gutter_font(&self) -> Option<Font> {
        self.gutter_font
    }

    /// 行号文本盒宽度（像素）：`位数 × 行号字宽 + GUTTER_NUM_SLACK`。
    ///
    /// 该值同时决定右对齐左缘（`gutter 右缘 − GUTTER_MIN − 位数 × 字宽`）
    /// 与传给 `fill_text` 的排版盒宽。**余量不可省**：盒宽等于文本宽度时
    /// （比例/自定义字体下估算与真实值相等是常态）上游仍会丢掉末位字形
    /// ——P150 用户复现根因；右对齐位置不受余量影响。
    pub fn gutter_number_box_w(&self, digits: usize) -> f32 {
        digits as f32 * self.gutter_char_width() + GUTTER_NUM_SLACK
    }

    // ---------- 行级真实布局（第 40 轮根治） ----------

    /// 注入一行字符起点的真实像素 x（`xs[i]` = 第 i 个字符起点，末项 = 行尾）。
    /// 同时抬升真实行宽高水位（水平行程钳制用）。
    /// P116：记录注入时的字号（row_layouts_font_size）——缩放帧旧 xs
    /// 必须因字号失配失效。
    ///
    /// P277：值类型为 `Rc<[f32]>`，故 memo 命中帧只是 refcount +1——此前每个
    /// 可见行每帧把整张表深拷贝一遍（`字符数 × 4` 字节），而拷贝出的两份内容
    /// 必然相同（闪烁/滚动帧白付）。按 `Vec` 注入的调用方经 `Into` 保持原样，
    /// capacity == len 时那次转换直接接管堆内存、不复制元素。
    pub fn set_row_layout(&mut self, line: usize, xs: impl Into<Rc<[f32]>>) {
        let xs = xs.into();
        if let Some(&w) = xs.last() {
            self.max_row_width_px = self.max_row_width_px.max(w);
        }
        self.row_layouts_font_size = self.font_size;
        self.row_layouts_epoch = self.content_epoch;
        self.row_layouts.insert(line, xs);
    }

    /// P162：可见行布局注入的 memo 化版（控件层 `layout` 每帧调用）。
    ///
    /// 对可见行做 (正文字体, 字号, 内容纪元) 键控的 shaping memo：命中行
    /// 直接复用缓存 xs（零 shaping、零行文本读取、零表复制）；未命中行按与绘制
    /// 同源段落现算并回填 memo。row_layouts 仍每帧先清后注（旧口径，
    /// 无陈旧残留）；memo 跨帧存续，命中键失配的途径：
    /// * 行内容变化 → [`Self::invalidate_highlight_from`] 自增纪元
    ///   （全部正文突变的唯一汇点，undo/重做/换文档同经此路）；
    /// * 字体/字号变化 → 显式键失配（set_font_size 另有 row_layouts
    ///   整表清空的既有口径）。
    ///
    /// memo 容量超限整体清空：可见行 ~50 条，滚动积累有界；单条 =
    /// 行字符数 × 4 字节，极端超宽行也仅 KB 级。
    pub(crate) fn refresh_visible_row_layouts(&mut self, font: Font) {
        const ROW_LAYOUT_MEMO_CAP: usize = 2048;
        // P443：行长超过这个数就只 shape「覆盖本帧横向视口 + 余量」的那段前缀。
        // 额度取值只决定"哪些行算超长行"，不影响正确性（前缀不够会被扩展），
        // 定在 512 是因为现量到那一档整行 shape 已经开始压过一帧预算
        // （400 字/行＝每屏 1.37 ms release，4000 字＝23.7 ms）。
        const SHAPE_LINE_CAP_CHARS: usize = 512;
        let size = self.font_size;
        let epoch = self.content_epoch;
        let tab_width = self.tab_width;
        let (first, last) = self.visible_range();
        // P293：顺手把本帧可见区留给整行 memo 做逐出依据（只读用，见字段注释）。
        self.memo_window = (first, last);
        self.row_layouts.clear();
        self.row_layouts_font_size = 0.0;
        self.row_layouts_epoch = 0;
        self.max_row_width_px = 0.0;
        // P443：本帧横向视口在「行首基准」下的右缘像素——前缀必须盖到它，绘制侧
        // `h_clip_window` 才剔得出窗口（盖不住就退回整行递交，即既有口径）。
        let band_right = self.scroll_left + self.text_viewport_w();
        let char_w = self.char_width();
        // ⚠️ 开态一律不截：折行断点要**整行**逐字符对齐（`trusted_xs_len` 的判据
        // 就是表长 == 字符数+1），前缀表会静默退回列模型断行＝P96 治过的那个观感。
        let wrap_on = self.wrap.borrow().enabled;
        // P453：本帧的增量申报（取走即清——一次成帧只服务一行；成帧前再来
        // 第二次编辑的话，申报在汇点就被清掉了，见 `invalidate_highlight_span`）。
        let hint = self.row_reshape_hint.take();
        for line in first..=last {
            let lens = self.line_display_len(line);
            // 老口径对照开关（仅测试构建存在，同 `h_clip_off` 的手法）：置真时
            // 超长行照旧整行进排版，给像素/命中对拍当同一帧 oracle。
            #[cfg(test)]
            let cap_off = self.line_shape_cap_off;
            #[cfg(not(test))]
            let cap_off = false;
            let want = if wrap_on || cap_off || lens <= SHAPE_LINE_CAP_CHARS {
                lens
            } else if char_w > 0.0 {
                // 先按列宽估（比例字体下可能偏小，扩展那一手会把右缘真正盖住）
                let est = (band_right / char_w).ceil() as usize + H_CLIP_MARGIN_CHARS;
                est.min(lens)
            } else {
                lens
            };
            // P453：顺手把**上一纪元**的条目也取出来——增量路径要拿旧表平移。
            let entry = self.row_layout_memo.get(&line).cloned();
            let cached = match &entry {
                // P443：命中条件多一条——存着的那张表得够本帧要的长度，
                // 否则（向右滚进没 shape 过的那截）重 shape 一段更长的前缀。
                Some((f, s, e, xs, w))
                    if *f == font
                        && *s == size
                        && *e == epoch
                        && *w == tab_width
                        && xs.len().saturating_sub(1) >= want =>
                {
                    Some(xs.clone())
                }
                _ => None,
            };
            let xs = match cached {
                Some(xs) => xs,
                None => {
                    // P283：走整行 memo——正文那一圈本来就把同一行取了一遍，
                    // 两边各取一次就是每帧多抄一份长行。
                    let text = self.line_text_ref(line);
                    // P453：单行纯插入/删除的增量路径。三条适用条件：①本帧要的是
                    // **整行**（前缀表不用平移——改动点之后的字符根本进不了表，
                    // 重算一段前缀就够）；②旧条目是同字体同字号的**上一版**
                    // （e+1 == epoch；跨了两次编辑的旧表不能平移）；③申报的行就是
                    // 本行。其余一律回退整行 shaping（与改前逐字相同）。
                    let patched = match (&entry, hint) {
                        (Some((f, s, e, old_xs, w)), Some((hint_line, col)))
                            if *f == font
                                && *s == size
                                && *w == tab_width
                                && *e != epoch
                                && e.wrapping_add(1) == epoch
                                && hint_line == line
                                && want == lens =>
                        {
                            patch_row_layout(old_xs, &text, col, font, size, tab_width)
                        }
                        _ => None,
                    };
                    let xs: Rc<[f32]> = match patched {
                        Some(patched) => {
                            #[cfg(test)]
                            self.patched_row_layouts
                                .set(self.patched_row_layouts.get() + 1);
                            Rc::from(patched)
                        }
                        None => {
                            let Some(xs) = shape_row_xs_covering_with_width(
                                font, size, &text, want, band_right, lens, tab_width,
                            ) else {
                                continue;
                            };
                            let xs: Rc<[f32]> = Rc::from(xs);
                            // P443 计数：这一行真的进了一次排版，结算它吃掉的字符数
                            #[cfg(test)]
                            self.layout_shape_chars
                                .set(self.layout_shape_chars.get() + xs.len().saturating_sub(1));
                            xs
                        }
                    };
                    if self.row_layout_memo.len() >= ROW_LAYOUT_MEMO_CAP {
                        self.row_layout_memo.clear();
                    }
                    self.row_layout_memo
                        .insert(line, (font, size, epoch, xs.clone(), tab_width));
                    xs
                }
            };
            self.set_row_layout(line, xs);
        }
    }

    /// 行内第 `col` 个字符起点的真实像素 x；未注入返回 None（调用方回退
    /// 列模型 `prefix_width × char_width`）。越界 col 取行尾（与列模型
    /// 的 min(chars.count()) 口径一致）。
    ///
    /// 读者分两类：**绘制路径每帧问它**取真实字形 x（`view/mod.rs` 的正文段、
    /// 选区带、命中底色、不可见字符标记四处）；update 期布局滞后的判定走
    /// `px_of_len`（P452 起带计数的 `px_of` 只剩测试构建那一份）。
    /// 两者不是替代关系，本函数也不是「仅供外部兼容与诊断」。
    pub fn row_x(&self, line: usize, col: usize) -> Option<f32> {
        let xs = self.row_layouts.get(&line)?;
        let last = xs.len() - 1;
        Some(xs[col.min(last)])
    }

    /// 已注入的行宽（像素）。当前由水平行程钳制经由
    /// [`Self::max_row_width_px`] 消费；本查询供测试断言行级布局内容。
    #[allow(dead_code)]
    pub fn row_width_px(&self, line: usize) -> Option<f32> {
        self.row_layouts
            .get(&line)
            .and_then(|xs| xs.last().copied())
    }

    /// 已注入行宽的最大值（水平行程钳制的真实补充上界）。
    pub fn max_row_width_px(&self) -> f32 {
        self.max_row_width_px
    }

    /// 第 P45 轮：行内第 `col` 个字符起点的水平像素——**布局滞后感知**。
    ///
    /// update 期（键盘/点击事件处理）早于本帧 `layout` 注入，`row_layouts`
    /// 里还是**上一帧的旧文本布局**：行刚变长时布局覆盖不到目标列，
    /// 若直接取用会得到旧行尾位置——光标可见性判断失灵，超宽后新字符
    /// 全部画在视口外，表现为「打字吞字」（P45 根因）。
    ///
    /// 规则：行布局新鲜（长度覆盖到目标列 **且字号与当前一致**）用真实
    /// 字形位置；滞后回退列模型**实时文本**计算（`text` 必须为当前文档
    /// 该行文本）。draw 期布局恒新鲜，此函数两期通用。
    /// P116：字号失配（缩放帧旧布局）一律回退列模型——旧 xs 长度对齐
    /// 但字宽过期，直接用即光标/选区/断行按旧字号错位。
    /// ⚠️ P452 起它**只存在于测试构建**：生产里最后一个调用点（竖向移动的 goal
    /// 反解）也改走了 `px_of_len`，而它唯一的语义就是"顺手替调用方数一遍整行"。
    /// 留在测试构建里只为一件事——用例里手写短串时少写一个 lens 参数；
    /// 生产侧不再有这条入口，"绘制/更新路径不小心用了带计数的旧入口"从此是
    /// **编译期**不可能，而不是靠计数器抽查（P451 那套 `px_of_counts` 随之退役）。
    #[cfg(test)]
    pub(crate) fn px_of(&self, line: usize, text: &str, col: usize) -> f32 {
        self.px_of_len(line, text, col, text.chars().count())
    }

    /// `px_of`（带计数版，P452 起只在测试构建）的「调用方已知本行字符数」入口（O-2）。
    ///
    /// `px_of` 每次调用都要 `text.chars().count()` 夹紧列号，而它是 O(行长)：
    /// 一次绘制里 `paint_text_slice` 每个高亮 run 调 2 次、选区/命中每段
    /// 2~4 次。5MB 单行 + 数十个 run 即每帧百万次字符扫描——而**绝大多数
    /// 调用点在手上已经有 `lens`**。逐分支语义与 `px_of` 完全一致，只是把
    /// 那次计数搬给调用方。
    pub(crate) fn px_of_len(&self, line: usize, text: &str, col: usize, lens: usize) -> f32 {
        let col = col.min(lens);
        let size_ok = (self.row_layouts_font_size - self.font_size).abs() < 0.01;
        match self.row_layouts.get(&line) {
            Some(xs) if size_ok && xs.len().saturating_sub(1) >= col => xs[col],
            _ => prefix_width_with_width(text, col, self.tab_width) * self.char_width(),
        }
    }

    /// **关态横向剔除**：给出一行中可能上屏的字符窗口，供正文绘制只 shape
    /// 这一段（长行主用例——单行日志 / 压缩文件 / 长 CSV）。
    ///
    /// 与 O-1 的纵向剔除是姊妹命题：O-1 按**视口行**砍掉不可见的行，但一行
    /// 只要「有一列可见」就整行进 shaping——视口 600px 只装得下 ~60 个字符，
    /// 4000 字符的行仍完整进 cosmic-text（第 157 轮实测：行长 11→4000 时取串
    /// 次数与可视行数一动不动，帧耗时 113→861ms）。本函数把横向也按像素区间砍。
    ///
    /// 返回 `(lo, hi, lo_px)`：`[lo, hi)` 为需要绘制的字符区间，`lo_px` 为其
    /// 相对行首的像素起点（无高亮 runs 时整片绘制要靠自己带这个偏移，
    /// 有 runs 时 `paint_text_slice` 逐 run 从 `xs` 取绝对位置、偏移应为 0）。
    ///
    /// 三条退路一律返回整行 `(0, lens, 0.0)`，即既有口径、绝不因剔除漏画：
    /// ① 字号与本行布局不一致（缩放帧旧 xs，`px_of_len` 同口径判定）；
    /// ② 本行未注入布局，或表长与当前行字符数不吻合（行刚变短/变长，
    ///    此时用 `prefix_width` 反推窗口是 O(行长) 的，剔了反而更贵）；
    /// ③ 窗口覆盖整行（短行/未横向滚动——常见路径，零行为变更）。
    pub(crate) fn h_clip_window(
        &self,
        line: usize,
        text: &str,
        lens: usize,
        x_from: f32,
        x_to: f32,
    ) -> (usize, usize, f32) {
        let full = (0, lens, 0.0);
        // 老口径对照开关（仅测试构建存在）：整行进 shaping，即第 160 轮之前
        #[cfg(test)]
        if self.h_clip_off {
            return full;
        }
        let size_ok = (self.row_layouts_font_size - self.font_size).abs() < 0.01;
        if !size_ok {
            return full;
        }
        let Some(xs) = self.row_layouts.get(&line) else {
            return full;
        };
        // P443：整行表照旧。**前缀表**（超长行只 shape 到覆盖视口那一段）只有在
        // 盖住本帧右缘时才够剔——覆盖范围内每个字符的起点与整行 shaping 逐字
        // 相同（前缀不改变已排字符的推进），范围外的字符本来就在视口外。
        // 盖不住右缘 ⇒ 退回整行递交，即既有口径（宁可不剔，绝不因剔除漏画）。
        let complete = xs.len() == lens + 1;
        let reaches_band = xs.len() >= 2 && xs[xs.len() - 1] >= x_to;
        if !complete && !reaches_band {
            return full;
        }
        let (lo, hi) = visible_window_of_xs(xs, x_from, x_to, H_CLIP_MARGIN_CHARS);
        if lo == 0 && hi >= lens {
            return full;
        }
        (lo, hi, self.px_of_len(line, text, lo, lens))
    }

    /// 测试钩子（横向剔除契约）：读取并清零整帧 shaping 字符计数。
    #[cfg(test)]
    pub(crate) fn take_shaped_chars(&self) -> usize {
        self.shaped_chars.take()
    }

    /// 测试钩子（P443）：读取并清零本帧**排版侧**进 shaping 的字符数合计。
    #[cfg(test)]
    pub(crate) fn take_layout_shape_chars(&self) -> usize {
        self.layout_shape_chars.take()
    }

    /// 测试钩子（P453）：读取并清零**增量行布局**真的被走到的次数。
    /// 与 `take_layout_shape_chars` 分家：只看后者会把"补了 1 个字符就收工"
    /// 也读成没优化，而只看前者会把"回退整行"读成优化。
    #[cfg(test)]
    pub(crate) fn take_patched_row_layouts(&self) -> usize {
        self.patched_row_layouts.take()
    }

    /// 关态（非重排）预编辑下划线的摘除开关：测试构建读字段，
    /// 生产构建恒 false——像素守卫拿它当"画 vs 不画"的同一帧对照。
    #[cfg(test)]
    pub(crate) fn preedit_ul_off(&self) -> bool {
        self.preedit_ul_off
    }

    /// 同上，非测试构建恒假（常量折叠后那条分支不再存在）。
    #[cfg(not(test))]
    pub(crate) fn preedit_ul_off(&self) -> bool {
        false
    }

    /// 组字行插入重排的摘除开关（第 173 轮）：测试构建读字段，生产构建恒假
    /// ——`compute_reflow` 拿它当"重排 vs `pre_slot` 回退"的同帧对照。
    #[cfg(test)]
    pub(crate) fn preedit_reflow_off(&self) -> bool {
        self.preedit_reflow_off
    }

    /// 同上，非测试构建恒假。
    #[cfg(not(test))]
    pub(crate) fn preedit_reflow_off(&self) -> bool {
        false
    }

    /// 测试钩子：累加本帧进 shaping 的字符数（`paint_text_slice` 入口调用）。
    #[cfg(test)]
    pub(crate) fn count_shaped_chars(&self, n: usize) {
        self.shaped_chars.set(self.shaped_chars.get() + n);
    }

    /// 关态不可见字符标记横向剔除的摘除开关（第 183 轮）：测试构建读字段，
    /// 生产构建恒假——像素守卫拿它当「标记整行递交 vs 只递交窗口内」的同帧
    /// 对照。**必须与正文的 `h_clip_window` 分开**：两者一起切就把两件事的
    /// 差异糊成一条差分（本轮第一次就因此误判「剔除改变了像素」）。
    #[cfg(test)]
    pub(crate) fn ws_clip_off(&self) -> bool {
        self.ws_clip_off
    }

    /// 同上，非测试构建恒假（常量折叠后那条分支不再存在）。
    #[cfg(not(test))]
    pub(crate) fn ws_clip_off(&self) -> bool {
        false
    }

    /// ⑧：绘制侧记下本帧主光标的实际落点（控件相对坐标），供 IME 锚点复用。
    pub(crate) fn set_ime_anchor(&self, pos: Option<(f32, f32)>) {
        self.ime_anchor.set(pos);
    }

    /// 测试钩子（不可见字符标记横向剔除契约）：累加本帧递交绘制的标记个数。
    #[cfg(test)]
    pub(crate) fn count_ws_mark(&self) {
        self.ws_marks.set(self.ws_marks.get() + 1);
    }

    /// 同上：读取并清零本帧标记计数。
    #[cfg(test)]
    pub(crate) fn take_ws_marks(&self) -> usize {
        self.ws_marks.take()
    }

    /// 水平内容宽（像素）：列模型高水位与真实行宽证据取较大者。
    /// 滚动条行程/钳制/绘制统一走本口径，避免与真实字形位置脱节。
    pub fn content_width_px(&self) -> f32 {
        (self.max_line_cols as f32 * self.char_width()).max(self.max_row_width_px())
    }

    /// P42：注入实测列宽（控件层量得真实字形 advance 后调用）。
    /// 校验失败（非有限/非正/超出字号的合理倍率区间）返回 false 并保持现状。
    pub fn set_measured_char_width(&mut self, width: f32) -> bool {
        match validate_measured_char_width(width, self.font_size) {
            Some(w) => {
                self.measured_char_w = Some(w);
                true
            }
            None => false,
        }
    }

    /// P150：注入行号栏实测单字宽（控件层按 `字号 × GUTTER_FONT_SCALE`
    /// 实测后调用）。校验口径与 [`Self::set_measured_char_width`] 相同：
    /// 失败返回 false 并保持现状（调用方无需回退，公式自带折算兜底）。
    pub fn set_gutter_char_width(&mut self, width: f32) -> bool {
        let gutter_size = self.font_size * GUTTER_FONT_SCALE;
        match validate_measured_char_width(width, gutter_size) {
            Some(w) => {
                self.gutter_char_w = Some(w);
                true
            }
            None => false,
        }
    }

    /// P88/P89：注入字形墨迹盒——上边距 + 墨迹高（px，见字段注释）。
    /// 两值须**同时**通过校验才落库（任一非法返回 false 且保持现状），
    /// 避免只更新一半产生非对称几何。上边距上界 = 字号 × 0.75；高度
    /// 上界 = 行盒高（墨迹不可能超出行盒，实测扫描窗口即行盒）。
    pub fn set_ink_box(&mut self, offset: f32, height: f32) -> bool {
        let max_top = (self.font_size * 0.75).max(1.0);
        let max_h = self.line_height() + 0.01;
        if offset.is_finite()
            && height.is_finite()
            && (0.0..=max_top).contains(&offset)
            && (0.0..=max_h).contains(&height)
        {
            self.ink_offset = offset;
            self.ink_height = height;
            true
        } else {
            false
        }
    }

    /// P89：面状行盒装饰（选区/列块高亮）相对行盒顶的纵向偏移（px）：
    /// 带 = 行盒整高 + 按字形墨迹盒垂直居中——带顶 = 行盒顶 + 返回值、
    /// 带高 = 行盒高，带内墨迹上下留白相等（(行盒高 − 墨迹高) / 2），
    /// 单选一字时字居中不再顶边；多行选区相邻带首尾相接（带距 = 行高），
    /// 高亮连续不断裂。推导：偏移 = ink_offset − (行盒高 − ink_height) / 2，
    /// 钳制 ≥ 0（墨迹贴行盒顶的字体退化为行盒顶对齐，不重返 P88 悬墨；
    /// 未实测时 ink_height = 0 且 ink_offset = 0，公式自动得 0 = 旧行为）。
    pub fn decoration_inset(&self) -> f32 {
        ((2.0 * self.ink_offset + self.ink_height - self.line_height()) * 0.5).max(0.0)
    }

    /// 设置字号：clamp 到合法区间后让滚动/可见性按新度量重新收敛
    /// （字号变大时可见行变少，光标必须仍落在视口内）。
    /// P42：实测列宽按字号比例折算（同一字体的 advance 与字号线性），
    /// 折算后仍落合法区间；控件层下一帧按新度量键重测校准。
    /// P116 勘误：**先失效旧字号度量再收敛**——行布局（旧 xs 字宽过期，
    /// px_of/trusted_xs 按字号戳自动回退折算列模型）与折行断点 memo
    /// （键 = 代次+断行路径、不感知字号；ensure_visible 等即时查询会
    /// 用旧 xs 固化错断点 → 缩放后缩小留白/放大超右缘不换行，用户复报）。
    pub fn set_font_size(&mut self, size: f32) {
        let old = self.font_size;
        self.font_size = normalize_font_size(size);
        if old > 0.0 && self.font_size != old {
            self.row_layouts.clear();
            self.row_layouts_font_size = 0.0;
            self.row_layouts_epoch = 0;
            self.wrap.borrow_mut().after_edit(self.doc.line_count());
            if let Some(w) = self.measured_char_w {
                let scaled = w * self.font_size / old;
                // 比例折算不改变 w/字号 倍率，校验恒应通过；万一浮点
                // 边界翻车就丢弃实测回退假设，下一帧重测兜底
                if validate_measured_char_width(scaled, self.font_size).is_some() {
                    self.measured_char_w = Some(scaled);
                } else {
                    self.measured_char_w = None;
                }
            }
            // P150：行号栏字宽同口径折算（键随字号变化，控件层下一帧重测）
            if let Some(w) = self.gutter_char_w {
                let scaled = w * self.font_size / old;
                self.gutter_char_w =
                    validate_measured_char_width(scaled, self.font_size * GUTTER_FONT_SCALE);
            }
        }
        self.ensure_visible();
    }

    /// 「文档整体换血」时随旧坐标系一起作废的状态——`reset_document`（打开
    /// 文件 / 外部改动静默重载 / 会话恢复回填）与 `replace_whole_document`
    /// （全部替换 / JSON 格式化）共用的**唯一维护点**：少清一项，旧行号旧列
    /// 就会作用在新文档上（列块尤其危险：块内编辑按 `r0..=r1` 逐行取
    /// `line_to_char`，行号越界即 ropey 越界）。
    pub(crate) fn drop_stale_coordinate_state(&mut self) {
        self.clear_block();
        self.clear_vertical_goal();
        self.dnd = None;
        // P307：连击记账与按词/按行拖选同样属于旧坐标系
        self.click_last = None;
        self.click_base = None;
        self.drag_gran = super::click::DragGran::Char;
        // P312：跳转历史同理——旧文档的落点在新文档里没有意义
        //（书签集在 reset_document 里另有条目清空）
        self.nav_back.clear();
        self.nav_fwd.clear();
        // P449：上一页自动补上的闭括号在新文档里没有指代对象
        self.auto_closers.clear();
    }

    /// 用新文档整体替换（加载文件时用），清空历史。
    pub fn reset_document(&mut self, doc: Document) {
        // P38：新文档即新的落盘基线（加载完成 = 磁盘内容已就位）
        self.saved_baseline = Some(doc.clone());
        // B12：基线换过 ⇒ 边条缓存作废（不然重载后会吐上一页的旧标记）
        self.bump_baseline_epoch();
        self.doc = doc;
        self.cursor = CursorPos::default();
        self.anchor = None;
        // B10：整体换文档 = 旧坐标系作废，附加光标一并折叠
        self.extra_cursors.clear();
        // 第 73 轮 ⑮/⑯：列块与竖向目标同属旧坐标系，一并作废
        self.drop_stale_coordinate_state();
        self.scroll_top = 0.0;
        self.scroll_left = 0.0;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.typing_run = None; // P37：换文档即一切成组状态作废
        self.typing_run_multi = None; // P328：多光标那份同一条口径（同一个汇点清两份）
                                      // 第 60 轮：新文档 = 新坐标系，旧书签一律作废（会话级标注不入快照）
        self.bookmarks.clear();
        // P123：旧文档的查找命中表一并作废（查找栏仍开时由下一次
        // FindScanDone 重新下发）
        self.find_hl = Rc::new(FindHitTable::default());
        // P125：换文档复位覆写模式（新文档默认插入）
        self.overwrite = false;
        self.recompute_max_line_cols();
        // 第 61 轮：经唯一汇点失效——顺带清括号匹配缓存（光标复位 (0,0)
        // 恰是常见缓存键，静默重载后不得吐旧文档的陈旧配对）
        self.invalidate_highlight_from(0);
        self.preedit = None;
    }

    /// P123：下发查找命中高亮表（查找栏开态的全部命中快照）。表内容
    /// 完全由应用层维护（扫描完成时替换、关栏/换文档清空），编辑器层
    /// 只读绘制，不做失效推断。
    ///
    /// P296：命中表连同「能否按行二分」的那一次判定一起换（判据见
    /// [`FindHitTable::new`]）——派生量与表分家迟早会各说一套，本仓这类
    /// 口径分叉已经五次了。
    ///
    /// P301：**本入口是「现场造表」**，因此会在调用方所在的线程跑一遍
    /// O(表长) 判序；生产链改走 [`Self::install_find_hits`]（表在后台扫描
    /// 线程造好、这里只接引用）。留这个入口是给测试与夹具用最直接的形状
    /// ——「给我一批命中，装上」，代价由 `find_table_ui_builds` 记账（生产链不走这里）。
    #[cfg(test)]
    pub(crate) fn set_find_highlights(&mut self, hits: Vec<editpad_core::MatchPos>) {
        #[cfg(test)]
        self.find_table_ui_builds
            .set(self.find_table_ui_builds.get() + 1);
        self.install_find_hits(Rc::new(FindHitTable::new(hits, false)));
    }

    /// P301：把**已经造好**的命中表装上——O(1)，不遍历表。查找链的两个持有者
    /// （`Editpad::matches` 与 [`Self::find_hl`]）共享同一份，安装＝引用计数 +1。
    pub(crate) fn install_find_hits(&mut self, table: Rc<FindHitTable>) {
        self.find_hl = table;
    }

    /// 测试钩子（第 210 轮）：读取并清零「编辑器层现场造表的次数」。生产恒 0。
    #[cfg(test)]
    pub(crate) fn take_find_table_ui_builds(&self) -> usize {
        self.find_table_ui_builds.take()
    }

    /// P296：命中表中可能落进视口 `[vis_first, vis_last]` 的那一段 `[lo, hi)`。
    /// 见 [`FindHitTable::window`]。
    pub(crate) fn find_hit_window(&self, vis_first: usize, vis_last: usize) -> (usize, usize) {
        self.find_hl.window(vis_first, vis_last)
    }

    /// 测试钩子（第 205 轮）：读取并清零「整帧被逐条检查的命中条目数」。
    /// 与 `take_line_text_calls` 同用法——绘制前清零、绘制后取值，断的是**次数**
    /// 上界而非耗时。
    #[cfg(test)]
    pub(crate) fn take_find_hit_checks(&self) -> usize {
        self.find_hit_checks.take()
    }

    /// P131：滚动条标记条数据源——命中刻度 `(视觉行, find_hl 索引)`。
    /// 同一视觉行只留首个命中（命中表按扫描序升序、视觉行随 (line, col)
    /// 单调不减，故只与上一条比较即可去重）；封顶
    /// [`super::scrollbars::MARK_MAX_PER_KIND`]。软换行开态走视觉行口径
    /// （路线图 §7.6：禁逻辑行直乘行高）。
    pub(crate) fn scrollbar_hit_marks(&self) -> Vec<(u32, usize)> {
        let cap = super::scrollbars::MARK_MAX_PER_KIND;
        let hits = self.find_hl.hits();
        let mut out: Vec<(u32, usize)> = Vec::new();
        if !self.find_hl.windowable() {
            // 乱序表（现有夹具里有这种形状）：没有可依赖的行/列序，只能逐条问过——
            // 与改前逐字相同。
            for (i, hit) in hits.iter().enumerate() {
                if out.len() >= cap {
                    break;
                }
                let row = self.visual_row_of(hit.line, hit.col);
                if out.last().is_none_or(|&(last_row, _)| last_row != row) {
                    out.push((row, i));
                }
            }
            return out;
        }
        // P297（L-14）：一颗刻度对应一个视觉行，而同一段里剩下的命中再问也不会产出
        // 新刻度，所以每条命中换算过一次就用二分跳过去：本行内跳到下一视觉段的首列，
        // 本行再无新段就跳到下一行的第一条。
        //
        // 改前实测（debug、判据取次数）：单行 2 万字符、**关**软换行、挂 2 万条命中
        // ⇒ 一帧换算 20_000 次只产出 **1** 颗刻度；10 行 ×2 万字符挂 5 万条命中
        // ⇒ 8_659 次产 1_000 颗（8.7 倍浪费）。刻度封顶 1_000 只在"行数够多"时才
        // 早退，命中全落在少数行时封顶永不触发——正是"50MB 单行日志挂着查找面板"
        // 那一档（场景①＋③合体）。
        let mut i = 0usize;
        while i < hits.len() {
            if out.len() >= cap {
                break;
            }
            let hit = hits[i];
            let (row, next_seg_col) = self.visual_row_and_next_seg(hit.line, hit.col);
            if out.last().is_none_or(|&(last_row, _)| last_row != row) {
                out.push((row, i));
            }
            let rest = i + 1;
            let line_end = rest + hits[rest..].partition_point(|h| h.line == hit.line);
            i = match next_seg_col {
                Some(col) => rest + hits[rest..line_end].partition_point(|h| h.col < col),
                None => line_end,
            };
        }
        out
    }

    /// P131：书签刻度 `(视觉行, 逻辑行号)`。悬空行号不参与（防御，
    /// 正常路径书签随编辑再映射不会悬空）。
    pub(crate) fn scrollbar_bookmark_marks(&self) -> Vec<(u32, usize)> {
        let cap = super::scrollbars::MARK_MAX_PER_KIND;
        self.bookmarks
            .iter()
            .filter(|&&l| l < self.doc.line_count())
            .map(|&l| (self.visual_row_of(l, 0), l))
            .take(cap)
            .collect()
    }

    /// P123：把命中 (line, col, len_chars) 拆成逐行 `[c0, c1)` 片段
    /// （显示跨度口径：行尾换行单元计 1，与 `select_span` 同款走线）。
    /// 供视口命中高亮按行/视觉段绘制；零宽命中产出空表。
    pub(crate) fn match_line_pieces(
        &self,
        hit: &editpad_core::MatchPos,
    ) -> Vec<(usize, usize, usize)> {
        let mut out = Vec::new();
        let mut line = hit.line;
        let mut col = hit.col;
        let mut remain = hit.len_chars;
        while remain > 0 && line < self.doc.line_count() {
            let line_len = self.line_display_len(line);
            let take = remain.min(line_len.saturating_sub(col));
            out.push((line, col, col + take));
            remain -= take;
            if remain > 0 {
                remain -= 1; // 换行单元
                line += 1;
                col = 0;
            }
        }
        out
    }

    // ---------- 高亮后台分批补建（P12 协作面） ----------

    // ---------- 落盘基线（P38：dirty 如实反映与磁盘的差异） ----------

    // ---------- 行操作套件（第 57 轮，仿主流编辑器编辑菜单） ----------

    // ---------- 大小写转换与行首尾清理（第 58 轮，仿主流编辑器编辑菜单） ----------

    // ---------- 行排序与去重（第 59 轮，仿主流编辑器行操作菜单） ----------

    // ---------- 行操作扩充（第 62 轮）：Tab↔空格 / 合并拆分 / 删空行 ----------

    // ---------- 第 63 轮：选区统计 + 插入日期时间 ----------

    // ---------- 第 67 轮 ⑮：列块（矩形）选区与编辑 ----------

    // ---------- 书签套件（第 60 轮，仿主流编辑器书签导航） ----------
    //
    // 状态底座 = [`EditorCore::bookmarks`]（升序 BTreeSet，行号 0 起）。
    // 本节后半是各编辑路径共用的书签再映射助手——约定两条：
    // 1. 只在「确认要改动」之后调用（no-op 提前返回的路径不碰集合）；
    // 2. 映射一律从旧集合函数式重建新集合，杜绝逐条 remove/insert 的
    //    顺序陷阱。

    // ---------- 书签再映射助手（各编辑路径调用） ----------

    // ---------- 括号匹配（第 61 轮） ----------

    // ---------- P13 水平行程的宽度追踪 ----------

    // ---------- 软换行（第 73 轮 ⑯）视觉行映射 ----------
    //
    // 模型（设计文档 §3）：折行完全建立在显示列上，
    // rope 仍是唯一事实源，本组函数是纯派生缓存。开关关闭时全部函数
    // 恒等退化（视觉行 = 逻辑行），生产路径零行为变更。
    // 列预算：正文区可视宽 − 滚动条覆盖区，与渲染同口径（char_cols）。

    // ---------- 命中测试 ----------

    // ---------- 光标闪烁（打磨项） ----------

    // ---------- P53 竖直滚动条淡入淡出 ----------

    // ---------- 输入法事件的焦点裁决（P2） ----------
}

// ---------- 共享句柄 ----------

/// 跨帧共享的编辑器状态句柄（Clone 廉价）。
#[derive(Clone, Default)]
pub struct EditorHandle(Rc<RefCell<EditorCore>>);

impl std::fmt::Debug for EditorHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 内部是 RefCell<EditorCore>（含大量 GUI 态），只输出标识
        f.pad("EditorHandle")
    }
}

impl EditorHandle {
    pub fn borrow(&self) -> std::cell::Ref<'_, EditorCore> {
        self.0.borrow()
    }

    pub fn borrow_mut(&self) -> std::cell::RefMut<'_, EditorCore> {
        self.0.borrow_mut()
    }

    /// 试探性可变借用：已被借用时返回 `Err` 而不 panic。
    ///
    /// 唯一用途是调试构建下的入口自检（见 `Editpad::update`）——那里若正
    /// 持有借用，后续任何 `borrow_mut()` 都会 panic 且回溯离现场很远。
    /// 唯一调用点在 `Editpad::update` 的 `debug_assert!` 里。`debug_assert!`
    /// 展开为 `if cfg!(debug_assertions) { .. }`（编译期常量条件，**代码不
    /// 被剔除**），故发布构建同样存在调用者、不会触发 dead_code。
    pub fn try_borrow_mut(
        &self,
    ) -> Result<std::cell::RefMut<'_, EditorCore>, std::cell::BorrowMutError> {
        self.0.try_borrow_mut()
    }
}

// ---------- Tab↔空格纯转换助手（第 62 轮） ----------
//
// 与渲染层同源：制表位推进用 `char_cols`（宽字符计 2 显示列、Tab 跳到
// 下一个 TAB_STOP_COLS 制表位），保证「转换后的对齐」与「转换前的绘制
// 对齐」逐列一致。独立成自由函数便于纯函数级单测。

/// Tab → 空格展开。`leading_only=true` 只展开首个非空白字符之前的部分；
/// 其余字符（含宽字符）按真实显示宽度推进制表位列。
///
/// M2/I1：`tab_width` 显式传入制表位宽度；I1 的调用点仍一律传
/// `TAB_STOP_COLS`（4），所以现有转换结果逐字节不变。
pub(crate) fn expand_tabs_in(s: &str, leading_only: bool, tab_width: usize) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut col: usize = 0;
    let mut in_leading = true;
    let tab_width = tab_width.max(1);
    for c in s.chars() {
        if leading_only && in_leading && !c.is_whitespace() {
            in_leading = false; // 首个非空白之后不再展开
        }
        if c == '\t' && (in_leading || !leading_only) {
            let adv = char_cols_with_width(c, col, tab_width) as usize; // 1..=tab_width
            for _ in 0..adv {
                out.push(' ');
            }
            col += adv;
        } else {
            out.push(c);
            col += char_cols_with_width(c, col, tab_width) as usize;
        }
    }
    out
}

/// 行首空白段中的空格收拢为制表符（detab/entab）：只有当累积空格恰好
/// 到达制表位且 ≥2 个时才换成 Tab；既有 Tab 原样保留（其前悬置的零星
/// 空格不收拢，避免改变既有对齐）；首个非空白之后的空格一律不动。
///
/// M2/I1：`tab_width` 显式传入制表位宽度；现有调用点仍传 `TAB_STOP_COLS`。
/// 是否收拢还核验「从 run 段起点打一个 Tab 恰好到当前列」：宽度 1 时
/// 一个 Tab 只占 1 列，绝不能拿它吞掉 2 个空格（那会改变对齐）。
pub(crate) fn entab_leading_ws(s: &str, tab_width: usize) -> String {
    let mut out = String::with_capacity(s.len());
    let mut col: usize = 0;
    let mut run: usize = 0; // 自上次输出以来悬置的空格数
    let mut in_leading = true;
    let tab_width = tab_width.max(1);
    for c in s.chars() {
        if !in_leading {
            out.push(c);
            continue;
        }
        match c {
            ' ' => {
                run += 1;
                col += 1;
                // 恰到制表位且攒够 2 个才值得换（1 空格 ↔ 1 Tab 不划算，
                // 也保证幂等：输出里不会再出现可收拢段）
                if run >= 2
                    && col.is_multiple_of(tab_width)
                    && editpad_core::indent::tab_stop_after(col - run, tab_width) == col
                {
                    out.push('\t');
                    run = 0;
                }
            }
            '\t' => {
                for _ in 0..run {
                    out.push(' ');
                }
                run = 0;
                out.push('\t');
                // 与 char_cols 的 Tab 推进同式：跳到下一制表位（整倍数
                // 时推进满一档，不是原地不动）
                col = editpad_core::indent::tab_stop_after(col, tab_width);
            }
            ws if ws.is_whitespace() => {
                // 全角空格等其他空白：不参与收拢，原样保留并按显示宽推进
                for _ in 0..run {
                    out.push(' ');
                }
                run = 0;
                out.push(ws);
                col += char_cols_with_width(ws, col, tab_width) as usize;
            }
            other => {
                in_leading = false;
                for _ in 0..run {
                    out.push(' ');
                }
                run = 0;
                out.push(other);
                col += char_cols_with_width(other, col, tab_width) as usize;
            }
        }
    }
    // 整行全是空白：冲刷悬置空格
    for _ in 0..run {
        out.push(' ');
    }
    out
}

/// F5 时间戳（第 63 轮）：`YYYY-MM-DD HH:MM` 24 小时制，记事本同款
/// 场景（日志打点）。
pub(crate) fn local_datetime_stamp() -> String {
    let (y, mo, d, h, mi, _s) = now_local_fields();
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

/// 备份文件名用紧凑时间戳（第 64 轮 ⑭）：`YYYYMMDD-HHMMSS`。
pub(crate) fn local_datetime_stamp_compact() -> String {
    let (y, mo, d, h, mi, s) = now_local_fields();
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

/// 本地时间六元组 (年, 月, 日, 时, 分, 秒)。
///
/// 本地时区获取：Windows 上直接 FFI kernel32!GetLocalTime（本应用本就
/// Windows 专属构建，build.rs 已依赖 SDK 工具链；零新依赖——曾试
/// time+local-offset 特性，会引入缓存中没有的 num_threads，离线环境
/// 无法解析，弃）。其他平台回退 UTC 历法换算（Hinnant civil_from_days）。
pub(crate) fn now_local_fields() -> (u16, u16, u16, u16, u16, u16) {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SysTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            millis: u16,
        }
        extern "system" {
            fn GetLocalTime(lp_system_time: *mut SysTime);
        }
        let mut st = SysTime {
            year: 0,
            month: 1,
            day_of_week: 0,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            millis: 0,
        };
        unsafe { GetLocalTime(&mut st) };
        (st.year, st.month, st.day, st.hour, st.minute, st.second)
    }
    #[cfg(not(windows))]
    {
        // UTC 兜底：Unix 秒 → 民用日期（Howard Hinnant civil_from_days 算法）
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if m <= 2 { y + 1 } else { y };
        (
            y.clamp(0, 65535) as u16,
            m as u16,
            d as u16,
            (rem / 3600) as u16,
            ((rem % 3600) / 60) as u16,
            (rem % 60) as u16,
        )
    }
}

#[cfg(test)]
#[path = "core_tests.rs"]
mod tests;

// Phase 3b（第 85 轮）：core_tests 按 2c 域拆出的测试文件（随 undo/motion/edit/
// block/highlight 拆分同步，纯搬移；共享助手留在 tests 模块并 pub(super) 提升）
#[cfg(test)]
#[path = "block_tests.rs"]
mod block_tests;
// P307：连击选择（双击选词 / 三击选行 / 按词按行拖选 / Shift+点击扩展）
#[cfg(test)]
#[path = "click_tests.rs"]
mod click_tests;
// P310（A6）：查找命中 ↔ 书签联动
#[cfg(test)]
#[path = "cursors_tests.rs"]
mod cursors_tests;
#[cfg(test)]
#[path = "edit_tests.rs"]
mod edit_tests;
#[cfg(test)]
#[path = "highlight_tests.rs"]
mod highlight_tests;
#[cfg(test)]
#[path = "hits_tests.rs"]
mod hits_tests;
#[cfg(test)]
#[path = "multi_crossline_tests.rs"]
mod multi_crossline_tests;
#[cfg(test)]
#[path = "multi_wrap_tests.rs"]
mod multi_wrap_tests;
// P311：智能 Home 的两档边界
#[cfg(test)]
#[path = "home_tests.rs"]
mod home_tests;
// P312（C11）：光标跳转历史
#[cfg(test)]
#[path = "motion_tests.rs"]
mod motion_tests;
#[cfg(test)]
#[path = "nav_tests.rs"]
mod nav_tests;
#[cfg(test)]
#[path = "undo_tests.rs"]
mod undo_tests;
