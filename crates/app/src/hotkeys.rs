use super::*;
// P155：热键说明 = core 文案表的键（`Hk*` 变体），此处直接引名。
use editpad_core::Key::*;

/// 热键动作：持久化主键 `id` + 默认组合（可多个）+ 说明。
///
/// `id` 是 config.toml `hotkeys` 映射的键——**改 id = 破坏用户配置**，
/// 禁止；改默认组合只影响未重映射的用户。新增动作 = 追加一行 +
/// [`dispatch_action`] 加一个分支（测试清单自动覆盖）。
pub(crate) struct HotkeyAction {
    pub(crate) id: &'static str,
    /// 默认组合列表：首个是设置页展示的主键位，其余为同义附加默认
    /// （如重做的 `Ctrl+Y` 与主流的 `Ctrl+Shift+Z`）。
    pub(crate) default_combos: &'static [&'static str],
    pub(crate) desc: editpad_core::Key,
}

/// 键盘热键动作注册表（展示顺序 = 设置热键页顺序）。
/// Shift+滚轮 / Ctrl+滚轮为鼠标动作，不可重映射，仅 README 展示。
pub(crate) const HOTKEY_ACTIONS: &[HotkeyAction] = &[
    HotkeyAction {
        id: "open",
        default_combos: &["Ctrl+O"],
        desc: HkOpen,
    },
    HotkeyAction {
        id: "save",
        default_combos: &["Ctrl+S"],
        desc: HkSave,
    },
    HotkeyAction {
        id: "select_all",
        default_combos: &["Ctrl+A"],
        desc: HkSelectAll,
    },
    HotkeyAction {
        id: "find",
        default_combos: &["Ctrl+F"],
        desc: HkFind,
    },
    HotkeyAction {
        id: "goto",
        default_combos: &["Ctrl+G"],
        desc: HkGoto,
    },
    HotkeyAction {
        id: "undo",
        default_combos: &["Ctrl+Z"],
        desc: HkUndo,
    },
    HotkeyAction {
        id: "redo",
        default_combos: &["Ctrl+Y", "Ctrl+Shift+Z"],
        desc: HkRedo,
    },
    HotkeyAction {
        id: "copy",
        default_combos: &["Ctrl+C"],
        desc: HkCopy,
    },
    HotkeyAction {
        id: "cut",
        default_combos: &["Ctrl+X"],
        desc: HkCut,
    },
    HotkeyAction {
        id: "paste",
        default_combos: &["Ctrl+V"],
        desc: HkPaste,
    },
    // 行操作套件（第 57 轮，仿主流编辑器编辑菜单）
    HotkeyAction {
        id: "dup_line",
        default_combos: &["Ctrl+D"],
        desc: HkDupLine,
    },
    HotkeyAction {
        id: "del_line",
        default_combos: &["Ctrl+L"],
        desc: HkDelLine,
    },
    HotkeyAction {
        id: "move_line_up",
        default_combos: &["Ctrl+Shift+Up"],
        desc: HkMoveLineUp,
    },
    HotkeyAction {
        id: "move_line_down",
        default_combos: &["Ctrl+Shift+Down"],
        desc: HkMoveLineDown,
    },
    // 大小写转换与行首尾清理（第 58 轮；大小写默认键与主流编辑器一致，
    // Trim 在主流编辑器无默认键——取 Ctrl+Shift+T/L/B 助记：Trim/Leading/Both）
    HotkeyAction {
        id: "to_uppercase",
        default_combos: &["Ctrl+Shift+U"],
        desc: HkToUppercase,
    },
    HotkeyAction {
        id: "to_lowercase",
        default_combos: &["Ctrl+U"],
        desc: HkToLowercase,
    },
    HotkeyAction {
        id: "trim_trailing",
        default_combos: &["Ctrl+Shift+T"],
        desc: HkTrimTrailing,
    },
    HotkeyAction {
        id: "trim_leading",
        default_combos: &["Ctrl+Shift+L"],
        desc: HkTrimLeading,
    },
    HotkeyAction {
        id: "trim_both",
        default_combos: &["Ctrl+Shift+B"],
        desc: HkTrimBoth,
    },
    // 行排序与去重（第 59 轮，仿主流编辑器行操作菜单；S/D=升/降序助记，K=去重）
    HotkeyAction {
        id: "sort_lines_asc",
        default_combos: &["Ctrl+Shift+S"],
        desc: HkSortLinesAsc,
    },
    HotkeyAction {
        id: "sort_lines_desc",
        default_combos: &["Ctrl+Shift+D"],
        desc: HkSortLinesDesc,
    },
    HotkeyAction {
        id: "dedupe_lines",
        default_combos: &["Ctrl+Shift+K"],
        desc: HkDedupeLines,
    },
    // 书签套件（第 60 轮，仿主流编辑器书签导航）。F2 家族与主流编辑器
    // 同默认键；Alt 系键位因 AltGr 保护不可用，清除全部取 Ctrl+Shift+F2；
    // 标记行批量操作无主流默认键，取 C/X 助记 = 复制/删除
    HotkeyAction {
        id: "bookmark_toggle",
        default_combos: &["Ctrl+F2"],
        desc: HkBookmarkToggle,
    },
    HotkeyAction {
        id: "bookmark_next",
        default_combos: &["F2"],
        desc: HkBookmarkNext,
    },
    HotkeyAction {
        id: "bookmark_prev",
        default_combos: &["Shift+F2"],
        desc: HkBookmarkPrev,
    },
    HotkeyAction {
        id: "bookmark_clear_all",
        default_combos: &["Ctrl+Shift+F2"],
        desc: HkBookmarkClearAll,
    },
    HotkeyAction {
        id: "copy_marked_lines",
        default_combos: &["Ctrl+Shift+C"],
        desc: HkCopyMarkedLines,
    },
    HotkeyAction {
        id: "del_marked_lines",
        default_combos: &["Ctrl+Shift+X"],
        desc: HkDelMarkedLines,
    },
    // 括号匹配（第 61 轮，仿主流编辑器；M=Matching 助记——主流的 Ctrl+\
    // 因反斜杠非字母/数字不入组合键白名单）
    HotkeyAction {
        id: "jump_bracket",
        default_combos: &["Ctrl+Shift+M"],
        desc: HkJumpBracket,
    },
    // 行操作扩充（第 62 轮；空闲字母键取 I/O/P/J/H/N/R，均可在设置页重映射）
    HotkeyAction {
        id: "tabs_to_spaces_leading",
        default_combos: &["Ctrl+Shift+I"],
        desc: HkTabsToSpacesLeading,
    },
    HotkeyAction {
        id: "tabs_to_spaces_all",
        default_combos: &["Ctrl+Shift+O"],
        desc: HkTabsToSpacesAll,
    },
    HotkeyAction {
        id: "spaces_to_tabs_leading",
        default_combos: &["Ctrl+Shift+P"],
        desc: HkSpacesToTabsLeading,
    },
    HotkeyAction {
        id: "merge_lines",
        default_combos: &["Ctrl+Shift+J"],
        desc: HkMergeLines,
    },
    HotkeyAction {
        id: "split_line",
        default_combos: &["Ctrl+Shift+H"],
        desc: HkSplitLine,
    },
    HotkeyAction {
        id: "del_empty_lines",
        default_combos: &["Ctrl+Shift+N"],
        desc: HkDelEmptyLines,
    },
    HotkeyAction {
        id: "del_blank_lines",
        default_combos: &["Ctrl+Shift+R"],
        desc: HkDelBlankLines,
    },
    // 查找全部结果面板（A = All matches 助记；数据源复用查找栏的后台扫描命中表）
    HotkeyAction {
        id: "find_all_panel",
        default_combos: &["Ctrl+Shift+A"],
        desc: HkFindAllPanel,
    },
    // 第 63 轮：F5 插入日期时间（记事本同款裸功能键）+ 复制路径/文件名
    // （G/Q 为空闲字母，弱助记但 desc 明示；均可在设置页重映射）
    HotkeyAction {
        id: "insert_date_time",
        default_combos: &["F5"],
        desc: HkInsertDateTime,
    },
    HotkeyAction {
        id: "copy_file_path",
        default_combos: &["Ctrl+Shift+G"],
        desc: HkCopyFilePath,
    },
    HotkeyAction {
        id: "copy_file_name",
        default_combos: &["Ctrl+Shift+Q"],
        desc: HkCopyFileName,
    },
    // 第 64 轮：行注释切换（Ctrl+Q，多编辑器通用的注释切换键位）+
    // 恢复上次关闭的标签页（W=与 Ctrl+W 关页互逆的助记）
    HotkeyAction {
        id: "toggle_line_comment",
        default_combos: &["Ctrl+Q"],
        desc: HkToggleLineComment,
    },
    HotkeyAction {
        id: "reopen_closed_tab",
        default_combos: &["Ctrl+Shift+W"],
        desc: HkReopenClosedTab,
    },
    HotkeyAction {
        id: "new_tab",
        // Ctrl+N 是对外最通行的「新建文件」；与 Ctrl+T 同一条动作，
        // 不新开一个同义命令（命令面板里不该出现两条做同一件事的条目）。
        default_combos: &["Ctrl+T", "Ctrl+N"],
        desc: HkNewTab,
    },
    HotkeyAction {
        id: "close_tab",
        default_combos: &["Ctrl+W"],
        desc: HkCloseTab,
    },
    HotkeyAction {
        id: "next_tab",
        default_combos: &["Ctrl+Tab"],
        desc: HkNextTab,
    },
    HotkeyAction {
        id: "format_json",
        default_combos: &["Ctrl+Shift+F"],
        desc: HkFormatJson,
    },
    // P313：键盘字号缩放。此前缩放只有 Ctrl+滚轮与「查看」菜单两条路，
    // 键盘用户没有入口。默认键位一次给全几种写法：`Ctrl+=`（主键盘不用
    // 按 Shift）、`Ctrl++`（要按 Shift 的布局与小键盘）；缩小同理给
    // `Ctrl+-`（小键盘与主键盘的 `-` 都归到 Minus）。复位取
    // `Ctrl+Shift+0`——裸 `Ctrl+0` 已被「MD5」占着，号码位只剩这一格
    HotkeyAction {
        id: "zoom_in",
        default_combos: &[
            "Ctrl+Equal",
            "Ctrl+Plus",
            "Ctrl+Shift+Equal",
            "Ctrl+Shift+Plus",
        ],
        desc: HkZoomIn,
    },
    HotkeyAction {
        id: "zoom_out",
        default_combos: &["Ctrl+Minus", "Ctrl+Shift+Minus"],
        desc: HkZoomOut,
    },
    HotkeyAction {
        id: "zoom_reset",
        default_combos: &["Ctrl+Shift+0"],
        desc: HkZoomReset,
    },
    // P316（路线图 §10）：**无默认键**的命令也进注册表。命令面板的数据源就是
    // 本表，所以此前 13 条只能靠鼠标点菜单的命令在面板里根本不存在（含 P310
    // 刚加的两条）。空 `default_combos` 是刻意的：不抢任何键、不产生冲突，
    // 用户在设置 → 热键页可以自行赋值（捕获流程对任意 id 通用）。
    // 标题全部复用既有 `Menu*` 键 ⇒ 零新增文案。
    HotkeyAction {
        id: "save_as",
        default_combos: &[],
        desc: MenuSaveAs,
    },
    // P402/第 404 轮：全部保存。默认键取**裸 F10**——Ctrl+Shift 字母全被占满、
    // Alt 系在热键契约里不可用（AltGr 保护）、F1/F4 各有约定（帮助／面板内赋键），
    // F10 是 F 家族里唯一空着且没有强约定的位置（本仓 F2/F3/F5~F12 都是命令键）。
    HotkeyAction {
        id: "save_all",
        default_combos: &["F10"],
        desc: HkSaveAll,
    },
    // 本地文件历史：无默认键，菜单与命令面板可见、可在热键页自行赋值。
    HotkeyAction {
        id: "file_history",
        default_combos: &[],
        desc: HkFileHistory,
    },
    HotkeyAction {
        id: "file_restore_previous",
        default_combos: &[],
        desc: HkFileRestorePrevious,
    },
    HotkeyAction {
        id: "show_help",
        default_combos: &["F1"],
        desc: HkShowHelp,
    },
    HotkeyAction {
        id: "recents",
        default_combos: &[],
        desc: MenuRecents,
    },
    HotkeyAction {
        id: "toggle_word_wrap",
        default_combos: &[],
        desc: MenuWordWrap,
    },
    HotkeyAction {
        id: "toggle_whitespace",
        default_combos: &[],
        desc: MenuShowWhitespace,
    },
    HotkeyAction {
        id: "toggle_line_endings",
        default_combos: &[],
        desc: MenuShowLineEndings,
    },
    HotkeyAction {
        id: "toggle_theme",
        default_combos: &[],
        desc: MenuThemeToggle,
    },
    HotkeyAction {
        id: "markdown_preview",
        // 第 315 轮 C7：给它一个默认键。裸 F4 是「面板里给命令赋键」（update/edit.rs
        // 的 palette 分支），F1/F10 各有系统约定；纯 Ctrl 里 H 是唯一没被强约定
        // 占用的（N＝新建、B/I/J/K 已给行内标记）
        default_combos: &["Ctrl+H"],
        desc: MenuPreview,
    },
    HotkeyAction {
        id: "open_settings",
        default_combos: &[],
        desc: MenuOpenSettings,
    },
    HotkeyAction {
        id: "toggle_backup_mode",
        default_combos: &[],
        desc: MenuBackupMode,
    },
    // M2/I1：可配置缩进的快捷入口。无默认键（同 P316 一档），
    // 命令面板可见、设置热键页可赋键；执行走缩进改设置的唯一链路。
    HotkeyAction {
        id: "cycle_tab_width",
        default_combos: &[],
        desc: HkCycleTabWidth,
    },
    HotkeyAction {
        id: "cycle_tab_behavior",
        default_combos: &[],
        desc: HkCycleTabBehavior,
    },
    HotkeyAction {
        id: "tab_wrap_override",
        default_combos: &[],
        desc: MenuTabWrapOverride,
    },
    HotkeyAction {
        id: "tab_font_reset",
        default_combos: &[],
        desc: MenuTabFontReset,
    },
    HotkeyAction {
        id: "mark_hit_lines",
        default_combos: &[],
        desc: MenuMarkHitLines,
    },
    HotkeyAction {
        id: "copy_hit_lines",
        default_combos: &[],
        desc: MenuCopyHitLines,
    },
    // P318（功能队列③）：书签列表面板。号码位与 Ctrl+Shift 字母都已占满，
    // 与那 13 条同等待遇——先无键入表（面板可见、设置页可赋键）
    HotkeyAction {
        id: "bookmark_panel",
        default_combos: &[],
        desc: HkBookmarkPanel,
    },
    // P319（功能队列④）：剪贴板历史面板。与 P318 同等待遇——号码位与
    // Ctrl+Shift 字母都已占满，先无键入表（命令面板可见、设置页可赋键）。
    HotkeyAction {
        id: "clip_history",
        default_combos: &[],
        desc: HkClipHistory,
    },
    // A7（功能队列②）：跨标签全部替换。号码位与 Ctrl+Shift 字母都已占满，
    // 与 P318/P319 同等待遇——先无键入表（查找栏有按钮、命令面板可见、设置页可赋键）。
    HotkeyAction {
        id: "replace_all_in_tabs",
        default_combos: &[],
        desc: FindReplaceAllTabs,
    },
    HotkeyAction {
        id: "doc_start",
        default_combos: &["Ctrl+Home"],
        desc: HkDocStart,
    },
    HotkeyAction {
        id: "doc_end",
        default_combos: &["Ctrl+End"],
        desc: HkDocEnd,
    },
    // P134（路线图 C8）：Alt+Home/End = 逻辑行首/尾——⚠️ 不入注册表：
    // 热键契约禁含 Alt（AltGr 保护，见 handle_key 文档），走裸命名键
    // 固定语义通道（Insert/Esc 同先例），在 handle_key 按 mods.alt() 分流
    // 查找导航（F3 家族与主流编辑器同默认键；Shift+F3 走裸功能键通道）+
    // 上一标签页（Ctrl+Shift+Tab 与 next_tab 互逆）
    HotkeyAction {
        id: "find_next",
        default_combos: &["F3"],
        desc: HkFindNext,
    },
    HotkeyAction {
        id: "find_prev",
        default_combos: &["Shift+F3"],
        desc: HkFindPrev,
    },
    HotkeyAction {
        id: "prev_tab",
        default_combos: &["Ctrl+Shift+Tab"],
        desc: HkPrevTab,
    },
    // P122：词级导航与删词（Ctrl+←/→ 与主流编辑器同默认键；
    // Ctrl+Backspace/Delete 删到词首/词尾，Backspace 补入组合键白名单）
    HotkeyAction {
        id: "word_left",
        default_combos: &["Ctrl+Left"],
        desc: HkWordLeft,
    },
    HotkeyAction {
        id: "word_right",
        default_combos: &["Ctrl+Right"],
        desc: HkWordRight,
    },
    HotkeyAction {
        id: "del_word_left",
        default_combos: &["Ctrl+Backspace"],
        desc: HkDelWordLeft,
    },
    HotkeyAction {
        id: "del_word_right",
        default_combos: &["Ctrl+Delete"],
        desc: HkDelWordRight,
    },
    // P124：行操作扩展与词首大写（对标主流编辑器行操作；数字带
    // 1~5 = 排序/转换扩展助记，E=rEverse、Y=去连续重复，均空闲可重映射；
    // Ctrl+Shift+Z 已被重做同义默认占用，故词首大写入数字带）
    HotkeyAction {
        id: "reverse_lines",
        default_combos: &["Ctrl+Shift+E"],
        desc: HkReverseLines,
    },
    HotkeyAction {
        id: "sort_lines_numeric_asc",
        default_combos: &["Ctrl+1"],
        desc: HkSortLinesNumericAsc,
    },
    HotkeyAction {
        id: "sort_lines_numeric_desc",
        default_combos: &["Ctrl+2"],
        desc: HkSortLinesNumericDesc,
    },
    HotkeyAction {
        id: "sort_lines_length_asc",
        default_combos: &["Ctrl+3"],
        desc: HkSortLinesLengthAsc,
    },
    HotkeyAction {
        id: "sort_lines_length_desc",
        default_combos: &["Ctrl+4"],
        desc: HkSortLinesLengthDesc,
    },
    HotkeyAction {
        id: "dedupe_consecutive_lines",
        default_combos: &["Ctrl+Shift+Y"],
        desc: HkDedupeConsecutiveLines,
    },
    HotkeyAction {
        id: "to_titlecase",
        default_combos: &["Ctrl+5"],
        desc: HkToTitlecase,
    },
    // P126：文档与窗口（Ctrl+R 只读锁定；Ctrl+Shift+V 资源管理器定位；
    // F11 全屏与主流一致；F9 置顶，均空闲可重映射）
    HotkeyAction {
        id: "toggle_read_only",
        default_combos: &["Ctrl+R"],
        desc: HkToggleReadOnly,
    },
    HotkeyAction {
        id: "open_containing_folder",
        default_combos: &["Ctrl+Shift+V"],
        desc: HkOpenContainingFolder,
    },
    HotkeyAction {
        id: "toggle_fullscreen",
        default_combos: &["F11"],
        desc: HkToggleFullscreen,
    },
    HotkeyAction {
        id: "toggle_always_on_top",
        default_combos: &["F9"],
        desc: HkToggleAlwaysOnTop,
    },
    // P128：选区文本工具（数字带 6~0 续编；SHA-256 取空闲 F7）
    HotkeyAction {
        id: "tool_base64_encode",
        default_combos: &["Ctrl+6"],
        desc: HkToolBase64Encode,
    },
    HotkeyAction {
        id: "tool_base64_decode",
        default_combos: &["Ctrl+7"],
        desc: HkToolBase64Decode,
    },
    HotkeyAction {
        id: "tool_url_encode",
        default_combos: &["Ctrl+8"],
        desc: HkToolUrlEncode,
    },
    HotkeyAction {
        id: "tool_url_decode",
        default_combos: &["Ctrl+9"],
        desc: HkToolUrlDecode,
    },
    HotkeyAction {
        id: "tool_md5",
        default_combos: &["Ctrl+0"],
        desc: HkToolMd5,
    },
    HotkeyAction {
        id: "tool_sha256",
        default_combos: &["F7"],
        desc: HkToolSha256,
    },
    // P398：全角/半角互转（无默认键：F 家族与 Ctrl+Shift 字母都已排满；
    // 从命令面板/编辑菜单进来，想要键的用户在设置 → 快捷键里自行赋一个）
    HotkeyAction {
        id: "tool_to_halfwidth",
        default_combos: &[],
        desc: HkToHalfwidth,
    },
    HotkeyAction {
        id: "tool_to_fullwidth",
        default_combos: &[],
        desc: HkToFullwidth,
    },
    // P398：文档统计（只读卡片，无默认键）
    HotkeyAction {
        id: "doc_stats",
        default_combos: &[],
        desc: HkDocStats,
    },
    // P399：中文排版两件（同样无默认键：F 家族与 Ctrl+Shift 字母都已排满）
    HotkeyAction {
        id: "tool_cjk_spacing",
        default_combos: &[],
        desc: HkCjkSpacing,
    },
    HotkeyAction {
        id: "tool_cjk_punct",
        default_combos: &[],
        desc: HkCjkPunct,
    },
    // 第 401 轮：按分隔符对齐（竖线/等号/冒号自动识别）。同样无默认键——
    // 它是「选中一块表格再整理」的显式动作，不该占一个日常键位。
    HotkeyAction {
        id: "tool_align_columns",
        default_combos: &[],
        desc: HkAlignColumns,
    },
    // 第 403 轮：转 Markdown 表格（同待遇：显式命令、无默认键）
    HotkeyAction {
        id: "tool_md_table",
        default_combos: &[],
        desc: HkMdTable,
    },
    // 第 404 轮：显式分隔符对齐三条。自动识别只认竖线/等号/冒号（逗号在散文里
    // 太常见），CSV/TSV 走这三条点名的命令——菜单已太长，它们只进命令面板与
    // 设置页（可赋键）。
    HotkeyAction {
        id: "align_comma",
        default_combos: &[],
        desc: HkAlignComma,
    },
    // 第 404 轮：表格的对齐意图与反向导出（同样只进面板；菜单已过长）
    HotkeyAction {
        id: "tool_md_table_center",
        default_combos: &[],
        desc: HkMdTableCenter,
    },
    HotkeyAction {
        id: "tool_md_table_right",
        default_combos: &[],
        desc: HkMdTableRight,
    },
    HotkeyAction {
        id: "tool_table_to_csv",
        default_combos: &[],
        desc: HkTableToCsv,
    },
    HotkeyAction {
        id: "tool_table_to_tsv",
        default_combos: &[],
        desc: HkTableToTsv,
    },
    HotkeyAction {
        id: "align_semicolon",
        default_combos: &[],
        desc: HkAlignSemicolon,
    },
    HotkeyAction {
        id: "align_tab",
        default_combos: &[],
        desc: HkAlignTab,
    },
    // P129：命令面板 / 快速标签切换。Ctrl+Shift+P（主流编辑器同款）已被
    // spaces_to_tabs_leading 占用、26 个 Ctrl+Shift 字母全部用尽，命令
    // 面板取空闲的 Ctrl+E；Ctrl+P 为 同类编辑器/浏览器通用快速切换键位。
    HotkeyAction {
        id: "command_palette",
        default_combos: &["Ctrl+E"],
        desc: HkCommandPalette,
    },
    HotkeyAction {
        id: "quick_switch_tab",
        default_combos: &["Ctrl+P"],
        desc: HkQuickSwitchTab,
    },
    // P130：文件监视（Monitor 同语义：干净页自动重载 + 文末跟随）
    HotkeyAction {
        id: "toggle_monitor_file",
        default_combos: &["F8"],
        desc: HkToggleMonitorFile,
    },
    // B9：列编辑器（26 个 Ctrl+Shift 字母已全部占用（P129 记录），F 家族
    // 余量取 F6；Alt 系因 AltGr 保护不可入表）
    HotkeyAction {
        id: "column_editor",
        default_combos: &["F6"],
        desc: HkColumnEditor,
    },
    // B10 Phase 2：多光标添加下一匹配。Ctrl+D 已被 P73 行复制占用，
    // Ctrl+M 空闲（主流编辑器同语义键位）。
    HotkeyAction {
        id: "add_next_match",
        default_combos: &["Ctrl+M"],
        desc: HkAddNextMatch,
    },
    // B10 二期首批：选区按行拆分（每行一条光标）。主流的 Ctrl+Shift+L 已被
    // P121「删除行首空白」占用，且 26 个 Ctrl+Shift 字母全部占尽 ⇒ 与
    // P318/P319/A7 同等待遇：先无键入表（命令面板可见、设置页与面板内可赋键）。
    HotkeyAction {
        id: "split_selection_by_lines",
        default_combos: &[],
        desc: HkSplitSelectionByLines,
    },
    // 档3：手动指定本页语法高亮。同样**无默认键**：这件事的正确手势是"打开面板、
    // 打出想要的语言名、回车"，记一个键反而要先背键；26 个 Ctrl+Shift 字母也早已占尽。
    // 命令面板可见、设置 → 快捷键里可赋键（与 clip_history／split_selection_by_lines 同待遇）。
    HotkeyAction {
        id: "switch_syntax",
        default_combos: &[],
        desc: HkSwitchSyntax,
    },
    // M1/E3：按编码重新打开——同一类低频纠错手势，不抢默认键；
    // 命令面板可见、设置 → 快捷键里可赋键。
    HotkeyAction {
        id: "reopen_with_encoding",
        default_combos: &[],
        desc: HkReopenWithEncoding,
    },
    // 手动从磁盘重新加载：外部修改提示条收起后仍须有可发现的入口。与
    // 「按编码重新打开」同属低频纠错，不抢默认键；命令面板与文件菜单可见，
    // 设置 → 快捷键里可赋键。
    HotkeyAction {
        id: "reload_from_disk",
        default_combos: &[],
        desc: ButtonReload,
    },
    // 档5 第六笔：块注释切换。**无默认键**——26 个 Ctrl+Shift 字母全占尽，而组合键
    // 语法只认 `Ctrl`／`Ctrl+Shift` ＋字母数字或命名白名单，符号表里只有 `-` `=` `` ` ``：
    // 想登记 JetBrains 同款的 `Ctrl+Shift+/` 得先给解析器加 `Slash`（那要同时动
    // core 的 COMBO_SYMBOL_KEYS 与本层捕获那一侧的"一一对应"），不在本笔顺手做。
    // 硬登记一个解析不出来的串＝本仓量过两次的"死键"那一族（Dockerfile 死名同病）。
    // 命令面板可见、设置 → 快捷键里可赋键，与 switch_syntax 同待遇。
    HotkeyAction {
        id: "toggle_block_comment",
        default_combos: &[],
        desc: HkToggleBlockComment,
    },
    // A8：在文件中查找。Ctrl+Shift+F 被 format_json 占用（26 个
    // Ctrl+Shift 字母占尽，P129 记录），F 家族空闲 F1/F4/F10/F12 取 F12。
    HotkeyAction {
        id: "find_in_files",
        default_combos: &["F12"],
        desc: HkFindInFiles,
    },
    // 第 315 轮 C3：Markdown 行内标记包／解。键位预算是现量的——26 个
    // `Ctrl+Shift+字母` 全被占（B=去首尾空白、I=行首 Tab 转换、K=去重行、
    // M=跳配对括号……），纯 Ctrl 单字母只剩 B/H/I/J/K/N 空闲，裸功能键里
    // F4 已被「面板里给命令赋键」占用、F1/F10 各有系统约定。于是取通用的
    // B=粗体、I=斜体、反引号=行内代码（C0 才让它可登记）、K=链接，
    // J 给删除线（H 留给「替换」、N 留给「新建」这两条强约定，不烧）。
    HotkeyAction {
        id: "md_bold",
        default_combos: &["Ctrl+B"],
        desc: HkMdBold,
    },
    HotkeyAction {
        id: "md_italic",
        default_combos: &["Ctrl+I"],
        desc: HkMdItalic,
    },
    HotkeyAction {
        id: "md_code",
        default_combos: &["Ctrl+Backquote"],
        desc: HkMdCode,
    },
    HotkeyAction {
        id: "md_strike",
        default_combos: &["Ctrl+J"],
        desc: HkMdStrike,
    },
    HotkeyAction {
        id: "md_link",
        default_combos: &["Ctrl+K"],
        desc: HkMdLink,
    },
    HotkeyAction {
        id: "md_h1",
        default_combos: &[],
        desc: HkMdH1,
    },
    HotkeyAction {
        id: "md_h2",
        default_combos: &[],
        desc: HkMdH2,
    },
    HotkeyAction {
        id: "md_h3",
        default_combos: &[],
        desc: HkMdH3,
    },
    HotkeyAction {
        id: "md_h4",
        default_combos: &[],
        desc: HkMdH4,
    },
    HotkeyAction {
        id: "md_h5",
        default_combos: &[],
        desc: HkMdH5,
    },
    HotkeyAction {
        id: "md_h6",
        default_combos: &[],
        desc: HkMdH6,
    },
    HotkeyAction {
        id: "md_list_bullet",
        default_combos: &[],
        desc: HkMdListBullet,
    },
    HotkeyAction {
        id: "md_list_ordered",
        default_combos: &[],
        desc: HkMdListOrdered,
    },
    HotkeyAction {
        id: "md_list_task",
        default_combos: &[],
        desc: HkMdListTask,
    },
    HotkeyAction {
        id: "md_quote",
        default_combos: &[],
        desc: HkMdQuote,
    },
    HotkeyAction {
        id: "md_toggle_task",
        default_combos: &[],
        desc: HkMdToggleTask,
    },
    HotkeyAction {
        id: "md_code_block",
        default_combos: &[],
        desc: HkMdCodeBlock,
    },
    HotkeyAction {
        id: "md_jump_heading",
        default_combos: &[],
        desc: HkMdJumpHeading,
    },
    HotkeyAction {
        id: "md_code_block_lang",
        default_combos: &[],
        desc: HkMdCodeBlockLang,
    },
];

// P323 删掉了这里的 `default_combo_of(id)`（"动作 id → 首个默认组合"）：
// 它是"这个动作现在按什么"的第二份实现，而运行期匹配按**全部**默认组合
// （[`effective_action`]）——两份判据不同步的代价实测存在：把重做的第二个同义
// 默认键 `Ctrl+Shift+Z` 派给别的动作，展示与冲突校验都放行、按下时却会抢键。
// 唯一口径现在是 [`effective_combos`]（重映射优先，否则全部默认）。

/// 过滤用户重映射表：动作 id 不在注册表中的条目删除（启动加载时调用）。
pub(crate) fn sanitize_hotkeys(settings: &mut editpad_core::Settings) {
    settings
        .hotkeys
        .retain(|id, _| HOTKEY_ACTIONS.iter().any(|a| a.id == *id));
}

/// 按键 → 规范组合串（P62；第 60 轮放宽功能键）：`Ctrl [+Shift] +键名`。
///
/// 契约（与 core `normalize_combo` 同步）：不得含 Alt（AltGr 保护，P8
/// 同口径——AltGr 在 Windows 上报为 Ctrl+Alt）；
/// - 含 Ctrl：键名 = 单个字母/数字（大写化）、四个符号键（`+`／`-`／`=`／反引号，
///   P313 规范化为 `Plus`/`Minus`/`Equal`，第 315 轮 C0 增 `Backquote`）
///   或白名单命名键，形如 `Ctrl+F2`；
/// - 无 Ctrl：仅放行功能键 F1~F12（修饰键至多 Shift），形如 `F2` /
///   `Shift+F2`——书签导航的主流默认键位所需；其余无 Ctrl 按键返回
///   None（该按键不参与热键系统，交回普通编辑路径）。
pub(crate) fn combo_string(mods: keyboard::Modifiers, key: &keyboard::Key) -> Option<String> {
    use keyboard::Key;
    if mods.alt() {
        return None;
    }
    let key_name = match key {
        Key::Character(chars) => {
            // 无 Ctrl 的字符键是打字正文，绝不参与热键
            if !mods.control() {
                return None;
            }
            let mut it = chars.chars();
            match (it.next(), it.next()) {
                (Some(ch), None) if ch.is_ascii_alphanumeric() => {
                    ch.to_ascii_uppercase().to_string()
                }
                // P313（字号缩放的三个符号键）。规范名与 core `COMBO_SYMBOL_KEYS`
                // 一一对应：`+` 在多数主键盘布局上要按 Shift 才出，用名字而不是
                // 符号当规范形，注册表与用户重映射才有唯一写法
                (Some('+'), None) => "Plus".to_string(),
                (Some('-'), None) => "Minus".to_string(),
                (Some('='), None) => "Equal".to_string(),
                // 第 315 轮 C0：反引号（Markdown 行内代码的默认键）。Windows 上
                // 这键报到 `Key::Character('`')`（不是命名键），规范形仍用名字
                // `Backquote`——与 core `COMBO_SYMBOL_KEYS` 一一对应
                (Some('`'), None) => "Backquote".to_string(),
                _ => return None,
            }
        }
        Key::Named(named) => {
            let name = match named {
                Named::Home => "Home",
                Named::End => "End",
                Named::PageUp => "PageUp",
                Named::PageDown => "PageDown",
                Named::Tab => "Tab",
                Named::Insert => "Insert",
                Named::Delete => "Delete",
                // P122：Ctrl+Backspace 删到词首（Delete 原在白名单）
                Named::Backspace => "Backspace",
                Named::ArrowUp => "Up",
                Named::ArrowDown => "Down",
                Named::ArrowLeft => "Left",
                Named::ArrowRight => "Right",
                Named::F1 => "F1",
                Named::F2 => "F2",
                Named::F3 => "F3",
                Named::F4 => "F4",
                Named::F5 => "F5",
                Named::F6 => "F6",
                Named::F7 => "F7",
                Named::F8 => "F8",
                Named::F9 => "F9",
                Named::F10 => "F10",
                Named::F11 => "F11",
                Named::F12 => "F12",
                _ => return None,
            };
            name.to_string()
        }
        _ => return None,
    };
    if mods.control() {
        let mut combo = String::from("Ctrl");
        if mods.shift() {
            combo.push_str("+Shift");
        }
        combo.push('+');
        combo.push_str(&key_name);
        Some(combo)
    } else if is_function_key_name(&key_name) {
        // 第 60 轮：无 Ctrl 仅放行 F1~F12（至多带 Shift）
        let mut combo = String::new();
        if mods.shift() {
            combo.push_str("Shift+");
        }
        combo.push_str(&key_name);
        Some(combo)
    } else {
        None
    }
}

/// 键名是否为功能键 `F1`~`F12`（第 60 轮：无 Ctrl 组合的白名单）。
pub(crate) fn is_function_key_name(name: &str) -> bool {
    name.len() >= 2
        && name.starts_with('F')
        && name[1..]
            .parse::<u8>()
            .map(|n| (1..=12).contains(&n))
            .unwrap_or(false)
}

/// 生效动作查询：精确组合 → 用户重映射优先，其次**未重映射**动作的默认
/// 组合（已重映射的动作让出默认键位——用户显式挪走即视为放弃旧键位）。
pub(crate) fn effective_action(
    combo: &str,
    remap: &HashMap<String, String>,
) -> Option<&'static str> {
    for action in HOTKEY_ACTIONS {
        if remap.get(action.id).map(String::as_str) == Some(combo) {
            return Some(action.id);
        }
    }
    for action in HOTKEY_ACTIONS {
        // 未重映射的动作按全部默认组合匹配（多默认同义键位）
        if !remap.contains_key(action.id) && action.default_combos.contains(&combo) {
            return Some(action.id);
        }
    }
    None
}

/// 去掉组合串中的 Shift 修饰（文档导航的选区变体：Ctrl+Shift+Home 与
/// Ctrl+Home 同指 doc_start，Shift 经由 dispatch 透传给 Motion）。
pub(crate) fn shiftless(combo: &str) -> String {
    combo.replace("Shift+", "")
}

/// 动作 id → 消息。`mods` 供文档导航动作透传 Shift（选区语义）。
pub(crate) fn dispatch_action(id: &str, mods: keyboard::Modifiers) -> Option<Message> {
    let edit = |op| Some(Message::Edit(op));
    match id {
        "open" => Some(Message::OpenRequested),
        "save" => Some(Message::SaveRequested),
        "select_all" => Some(Message::Edit(EditOp::SelectAll)),
        "find" => Some(Message::FindToggled),
        "goto" => Some(Message::GotoToggled),
        "undo" => Some(Message::Edit(EditOp::Undo)),
        "redo" => Some(Message::Edit(EditOp::Redo)),
        "copy" => Some(Message::CopyRequested),
        "cut" => Some(Message::CutRequested),
        "paste" => Some(Message::PasteRequested),
        // 行操作套件（第 57 轮）
        "dup_line" => edit(EditOp::DuplicateLines),
        "del_line" => edit(EditOp::DeleteLines),
        "move_line_up" => edit(EditOp::MoveLinesUp),
        "move_line_down" => edit(EditOp::MoveLinesDown),
        // 大小写转换与行首尾清理（第 58 轮）
        "to_uppercase" => edit(EditOp::ConvertCase(CaseKind::Upper)),
        "to_lowercase" => edit(EditOp::ConvertCase(CaseKind::Lower)),
        "trim_leading" => edit(EditOp::TrimLines(TrimMode::Leading)),
        "trim_trailing" => edit(EditOp::TrimLines(TrimMode::Trailing)),
        "trim_both" => edit(EditOp::TrimLines(TrimMode::Both)),
        // 行排序与去重（第 59 轮）
        "sort_lines_asc" => edit(EditOp::SortLines(SortOrder::Ascending)),
        "sort_lines_desc" => edit(EditOp::SortLines(SortOrder::Descending)),
        "dedupe_lines" => edit(EditOp::RemoveDuplicateLines),
        // 书签套件（第 60 轮；copy_marked_lines 的剪贴板写入在消息层拦截）
        "bookmark_toggle" => edit(EditOp::ToggleBookmark),
        "bookmark_next" => edit(EditOp::BookmarkNext),
        "bookmark_prev" => edit(EditOp::BookmarkPrev),
        "bookmark_clear_all" => edit(EditOp::BookmarksClearAll),
        "copy_marked_lines" => edit(EditOp::CopyBookmarkedLines),
        "del_marked_lines" => edit(EditOp::RemoveBookmarkedLines),
        // 括号匹配（第 61 轮）
        "jump_bracket" => edit(EditOp::JumpToMatchingBracket),
        // 行操作扩充（第 62 轮）
        "tabs_to_spaces_leading" => {
            edit(EditOp::ConvertTabsSpaces(TabSpaceKind::LeadingTabsToSpaces))
        }
        "tabs_to_spaces_all" => edit(EditOp::ConvertTabsSpaces(TabSpaceKind::AllTabsToSpaces)),
        "spaces_to_tabs_leading" => {
            edit(EditOp::ConvertTabsSpaces(TabSpaceKind::LeadingSpacesToTabs))
        }
        "merge_lines" => edit(EditOp::MergeLines),
        "split_line" => edit(EditOp::SplitLine),
        "del_empty_lines" => edit(EditOp::DeleteEmptyLines(BlankKind::Empty)),
        "del_blank_lines" => edit(EditOp::DeleteEmptyLines(BlankKind::Whitespace)),
        // 查找全部结果面板（第 62 轮）
        "find_all_panel" => Some(Message::FindAllToggled),
        // 第 63 轮：热键版复制路径/文件名以活动页为目标（None）；右键
        // 菜单走同一消息的 Some(idx) 形态
        "insert_date_time" => edit(EditOp::InsertDateTime),
        "copy_file_path" => Some(Message::CopyFilePath(None)),
        "copy_file_name" => Some(Message::CopyFileName(None)),
        // 第 64 轮
        "toggle_line_comment" => edit(EditOp::ToggleLineComment),
        "reopen_closed_tab" => Some(Message::ReopenLastClosedFile),
        "new_tab" => Some(Message::NewTab),
        "close_tab" => Some(Message::CloseTabRequest),
        "next_tab" => Some(Message::SwitchTabNext),
        "prev_tab" => Some(Message::SwitchTabPrev),
        "find_next" => Some(Message::FindNext),
        "find_prev" => Some(Message::FindPrev),
        "format_json" => Some(Message::FormatJson),
        // P313：键盘字号缩放——与「查看」菜单项走同一条链路（同一动作、
        // 同样的 clamp 与落盘），只是入口不同
        // P316：13 条无默认键命令——命令面板选中后执行的就是这里返回的消息，
        // 与菜单项**同一条消息**（三条翻转走包装消息，见 update/settings.rs）
        "save_as" => Some(Message::SaveAsRequested),
        "save_all" => Some(Message::SaveAllRequested),
        "file_history" => Some(Message::PaletteToggled(
            crate::state::PaletteMode::FileHistory,
        )),
        "file_restore_previous" => Some(Message::FileRestorePrevious),
        "recents" => Some(Message::RecentsToggled),
        "toggle_word_wrap" => Some(Message::ToggleWordWrap),
        "toggle_whitespace" => Some(Message::ToggleWhitespace),
        "toggle_line_endings" => Some(Message::ToggleLineEndings),
        "toggle_theme" => Some(Message::ThemeToggled),
        "markdown_preview" => Some(Message::PreviewToggled),
        "open_settings" => Some(Message::SettingsToggled),
        "toggle_backup_mode" => Some(Message::SettingsBackupModeToggled),
        // M2/I1：可配置缩进的循环命令（无默认键，命令面板/用户赋键入口）
        "cycle_tab_width" => Some(Message::CycleTabWidth),
        "cycle_tab_behavior" => Some(Message::CycleTabBehavior),
        "tab_wrap_override" => Some(Message::TabWrapOverrideToggled),
        "tab_font_reset" => Some(Message::TabFontSizeReset),
        "mark_hit_lines" => edit(EditOp::MarkHitLinesAsBookmarks),
        "copy_hit_lines" => edit(EditOp::CopyHitLines),
        // P318：书签列表面板（面板入口＝开关，与「×」同一条消息）
        "bookmark_panel" => Some(Message::BookmarksToggled),
        "zoom_in" => Some(Message::FontSizeDelta(crate::editor::FONT_ZOOM_STEP)),
        "zoom_out" => Some(Message::FontSizeDelta(-crate::editor::FONT_ZOOM_STEP)),
        "zoom_reset" => Some(Message::ZoomResetDefault),
        "doc_start" => edit(EditOp::Motion(Motion::DocStart, mods.shift())),
        "doc_end" => edit(EditOp::Motion(Motion::DocEnd, mods.shift())),
        // P122：词级导航与删词（词边界与删词共用 word_neighbor 口径；
        // Shift 透传 = 从光标扩展选区到词边界）
        "word_left" => edit(EditOp::Motion(Motion::WordLeft, mods.shift())),
        "word_right" => edit(EditOp::Motion(Motion::WordRight, mods.shift())),
        "del_word_left" => edit(EditOp::DeleteWordLeft),
        "del_word_right" => edit(EditOp::DeleteWordRight),
        // P124：行操作扩展与词首大写
        "reverse_lines" => edit(EditOp::ReverseLines),
        "sort_lines_numeric_asc" => edit(EditOp::SortLinesNumeric(SortOrder::Ascending)),
        "sort_lines_numeric_desc" => edit(EditOp::SortLinesNumeric(SortOrder::Descending)),
        "sort_lines_length_asc" => edit(EditOp::SortLinesLength(SortOrder::Ascending)),
        "sort_lines_length_desc" => edit(EditOp::SortLinesLength(SortOrder::Descending)),
        "dedupe_consecutive_lines" => edit(EditOp::RemoveConsecutiveDuplicateLines),
        "to_titlecase" => edit(EditOp::ConvertCase(CaseKind::Title)),
        // P126：只读 / 所在文件夹 / 全屏 / 置顶
        "toggle_read_only" => Some(Message::ToggleReadOnly),
        "open_containing_folder" => Some(Message::OpenContainingFolder),
        "toggle_fullscreen" => Some(Message::ToggleFullscreen),
        "toggle_always_on_top" => Some(Message::ToggleAlwaysOnTop),
        // P128：选区文本工具
        "tool_base64_encode" => edit(EditOp::ApplyTool(ToolKind::ToolBase64Encode)),
        "tool_base64_decode" => edit(EditOp::ApplyTool(ToolKind::ToolBase64Decode)),
        "tool_url_encode" => edit(EditOp::ApplyTool(ToolKind::ToolUrlEncode)),
        "tool_url_decode" => edit(EditOp::ApplyTool(ToolKind::ToolUrlDecode)),
        "tool_md5" => edit(EditOp::ApplyTool(ToolKind::ToolMd5)),
        "tool_sha256" => edit(EditOp::ApplyTool(ToolKind::ToolSha256)),
        "tool_to_halfwidth" => edit(EditOp::ConvertWidth(editpad_core::toolkit::Width::Half)),
        "tool_to_fullwidth" => edit(EditOp::ConvertWidth(editpad_core::toolkit::Width::Full)),
        "doc_stats" => Some(Message::StatsToggled),
        "tool_cjk_spacing" => edit(EditOp::SpaceCjkLatin),
        "tool_cjk_punct" => edit(EditOp::NormalizeCjkPunctuation),
        "tool_align_columns" => edit(EditOp::AlignColumns),
        "tool_md_table" => edit(EditOp::ToMarkdownTable),
        "align_comma" => edit(EditOp::AlignColumnsWith(',')),
        "align_semicolon" => edit(EditOp::AlignColumnsWith(';')),
        "align_tab" => edit(EditOp::AlignColumnsWith('\t')),
        "tool_md_table_center" => edit(EditOp::ToMarkdownTableAligned(
            editpad_core::md_table::MdAlign::Center,
        )),
        "tool_md_table_right" => edit(EditOp::ToMarkdownTableAligned(
            editpad_core::md_table::MdAlign::Right,
        )),
        "tool_table_to_csv" => edit(EditOp::TableToDelimited(',')),
        "tool_table_to_tsv" => edit(EditOp::TableToDelimited('\t')),
        // P129：命令面板 / 快速标签切换
        "command_palette" => Some(Message::PaletteToggled(crate::state::PaletteMode::Commands)),
        // F1：打开随包手册（开发树里回退到仓库 docs/manual.md）
        "show_help" => Some(Message::OpenManual),
        "quick_switch_tab" => Some(Message::PaletteToggled(crate::state::PaletteMode::Tabs)),
        // P319：剪贴板历史 = 命令面板的第三种模式（同一条开关消息，
        // 打开/切换/关闭的口径与命令面板、快速切标签完全一致）
        "clip_history" => Some(Message::PaletteToggled(
            crate::state::PaletteMode::Clipboard,
        )),
        // A7：跨标签全部替换（条件取自查找面板当前状态）
        "replace_all_in_tabs" => Some(Message::ReplaceAllInTabs),
        // P130：文件监视开关
        "toggle_monitor_file" => Some(Message::ToggleMonitorFile),
        "column_editor" => Some(Message::ColumnEditorToggled),
        // B10 Phase 2：多光标添加下一匹配
        "add_next_match" => edit(EditOp::AddNextMatch),
        // B10 二期首批：选区按行拆分（无默认键，只能从命令面板/菜单进来）
        "split_selection_by_lines" => edit(EditOp::SplitSelectionByLines),
        // 档3：语法模式面板（开关口径与命令面板/标签/剪贴板历史完全一致）
        "switch_syntax" => Some(Message::PaletteToggled(crate::state::PaletteMode::Syntax)),
        "reopen_with_encoding" => Some(Message::ReopenEncodingMenu),
        "reload_from_disk" => Some(Message::ReloadFromDisk),
        // 档5 第六笔：块注释（无默认键，走命令面板或用户自赋键）
        "toggle_block_comment" => edit(EditOp::ToggleBlockComment),
        // A8：在文件中查找
        "find_in_files" => Some(Message::FindInFilesToggled),
        // 第 315 轮 C3：Markdown 行内标记包／解（闸门在 apply_edit 按语法名收）
        "md_bold" => edit(EditOp::MarkdownWrap(
            editpad_core::markdown::MdInlineMarker::Bold,
        )),
        "md_italic" => edit(EditOp::MarkdownWrap(
            editpad_core::markdown::MdInlineMarker::Italic,
        )),
        "md_code" => edit(EditOp::MarkdownWrap(
            editpad_core::markdown::MdInlineMarker::Code,
        )),
        "md_strike" => edit(EditOp::MarkdownWrap(
            editpad_core::markdown::MdInlineMarker::Strike,
        )),
        "md_link" => edit(EditOp::MarkdownWrap(
            editpad_core::markdown::MdInlineMarker::Link,
        )),
        "md_h1" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::Heading(1),
        )),
        "md_h2" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::Heading(2),
        )),
        "md_h3" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::Heading(3),
        )),
        "md_h4" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::Heading(4),
        )),
        "md_h5" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::Heading(5),
        )),
        "md_h6" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::Heading(6),
        )),
        "md_list_bullet" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::BulletList,
        )),
        "md_list_ordered" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::OrderedList,
        )),
        "md_list_task" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::TaskList,
        )),
        "md_quote" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::Quote,
        )),
        "md_toggle_task" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::ToggleTask,
        )),
        "md_code_block" => edit(EditOp::MarkdownBlock(
            editpad_core::md_edit::MdBlockOp::CodeBlock,
        )),
        "md_jump_heading" => Some(Message::MdHeadingPalette),
        "md_code_block_lang" => Some(Message::MdCodeLangPalette),
        _ => None,
    }
}

/// 全局按键分发（P62 可重映射）。
///
/// 顺序：① Ctrl 组合（无 Alt，P8 AltGr 保护）→ 规范组合串 → 生效动作表
/// （用户重映射优先，其次默认）→ 分发；Ctrl+Shift+Home/End 经 shiftless
/// 回退命中 doc_start/doc_end 并透传 Shift（选区语义）。② 裸功能键（F2 家族）。
/// ③ 其余按键（字符输入/光标移动/回车退格）走既有编辑路径；Esc 发
/// `EscapePressed`——浮层在场先收浮层，空场关窗。
pub(crate) fn handle_key(
    key: keyboard::Key,
    mods: keyboard::Modifiers,
    remap: &HashMap<String, String>,
) -> Option<Message> {
    use keyboard::Key;
    let edit = |op| Some(Message::Edit(op));

    if mods.control() && !mods.alt() {
        if let Some(combo) = combo_string(mods, &key) {
            let id = effective_action(&combo, remap).or_else(|| {
                let stripped = shiftless(&combo);
                if stripped == combo {
                    return None;
                }
                // 仅文档导航接受 Shift 变体回退（其余动作 Shift 组合是
                // 独立动作，如 Ctrl+Shift+F ≠ Ctrl+F）
                effective_action(&stripped, remap)
                    .filter(|id| matches!(*id, "doc_start" | "doc_end"))
            });
            if let Some(id) = id {
                return dispatch_action(id, mods);
            }
        }
        return None;
    }

    // 第 60 轮：裸功能键热键（书签导航 F2 家族）。combo_string 在无 Ctrl
    // 时只对 F1~F12 产出组合串，未注册动作的功能键放行（F 键本无编辑
    // 语义，落到末尾返回 None 与既有行为一致）
    if let Some(combo) = combo_string(mods, &key) {
        if let Some(id) = effective_action(&combo, remap) {
            return dispatch_action(id, mods);
        }
    }

    match &key {
        // P449（路线图 B11）：恰好打下配对表里的那一个字符（开括号或闭括号）时，
        // 发 TypedPair 而不是 InsertText——到底补对／越过／照常插入，由 apply_edit
        // 现量文档决定。IME 上屏、列编辑器对话框生成的文本、列块逐行插入那三条
        // 生产者仍发 InsertText，天生不被这一路牵连。
        Key::Character(chars) => {
            let mut it = chars.chars();
            match (it.next(), it.next()) {
                (Some(c), None)
                    if editpad_core::closer_for(c).is_some()
                        || editpad_core::opener_for(c).is_some() =>
                {
                    edit(EditOp::TypedPair(c))
                }
                _ => edit(EditOp::InsertText(chars.to_string())),
            }
        }
        // P166：空格以 Named(Space) 形态上报（winit 把 VK_SPACE 映射为
        // NamedKey::Space，不走 Character），缺此分支 = 空格永远插不进
        // 文档（IME 关闭态直接打空格、组字上屏后补空格均吞键）。输入法
        // 全角空格走 Ime::Commit 另一路径，不经此处。
        Key::Named(Named::Space) => edit(EditOp::InsertText(" ".to_string())),
        Key::Named(Named::Backspace) => edit(EditOp::Backspace),
        Key::Named(Named::Delete) => edit(EditOp::Delete),
        // P121：回车改走智能缩进（插入换行 + 当前行行首空白）；换行仍由
        // insert_str 归一为文档主导行尾（CRLF 文档得 \r\n）
        Key::Named(Named::Enter) => edit(EditOp::Enter),
        // P121：Tab 有选区 = 触及行整块缩进（Shift+Tab 反缩进），无选区
        // 仍插真实制表符；显示层由 editor::char_cols 展开到制表位，
        // 文档字节保持原样（保存往返不失真）
        Key::Named(Named::Tab) => edit(EditOp::TabKey(mods.shift())),
        // P125：Insert 切换覆写/插入（固定语义不入注册表——裸命名键
        // 不参与热键系统，与 Enter/Tab 同口径）
        Key::Named(Named::Insert) => Some(Message::ToggleOverwrite),
        // Esc 是固定语义的两段式手势：先关浮层，空场再关窗（判据在
        // `update_menus`，见 `Message::EscapePressed`）
        Key::Named(Named::Escape) => Some(Message::EscapePressed),

        Key::Named(Named::ArrowLeft) => {
            // P312（路线图 C11）：Alt+← = 跳回上一个出发点（对标项目 A #1733、
            // VS「Go Back」）。Alt 系不入注册表（AltGr 保护，见上方注记）；
            // ⚠️ 同时按下 Ctrl（AltGr 或用户自造组合）一律不接管。
            if mods.alt() && !mods.control() {
                Some(Message::Edit(EditOp::NavBack))
            } else {
                edit(EditOp::Motion(Motion::Left, mods.shift()))
            }
        }
        Key::Named(Named::ArrowRight) => {
            if mods.alt() && !mods.control() {
                Some(Message::Edit(EditOp::NavForward))
            } else {
                edit(EditOp::Motion(Motion::Right, mods.shift()))
            }
        }
        Key::Named(Named::ArrowUp) => edit(EditOp::Motion(Motion::Up, mods.shift())),
        Key::Named(Named::ArrowDown) => edit(EditOp::Motion(Motion::Down, mods.shift())),
        // P134（C8）：Home/End 开态走视觉行（wrapping-aware）；Alt+Home/End
        // 到逻辑行首/尾（Alt 系不入注册表，见上方注记）。Shift 透传选区。
        Key::Named(Named::Home) => edit(EditOp::Motion(
            if mods.alt() {
                Motion::LogicalHome
            } else {
                Motion::Home
            },
            mods.shift(),
        )),
        Key::Named(Named::End) => edit(EditOp::Motion(
            if mods.alt() {
                Motion::LogicalEnd
            } else {
                Motion::End
            },
            mods.shift(),
        )),
        Key::Named(Named::PageUp) => edit(EditOp::Motion(Motion::PageUp, mods.shift())),
        Key::Named(Named::PageDown) => edit(EditOp::Motion(Motion::PageDown, mods.shift())),

        _ => None,
    }
}

// ---------- P129：命令面板数据源与模糊匹配 ----------

/// P320：某动作**当前生效**的键位集合——唯一口径。
///
/// 用户重映射（`settings.hotkeys`）覆盖注册表默认；没重映射（或重映射串为空）
/// 就回落全部同义默认键；**空 Vec = 这个动作一个键都没有**，调用侧必须显式
/// 说一句话，不许留空白／空串。
/// 两个界面都从这里取，差别只在展示密度：设置页那一行放得下全部同义键
/// （`Ctrl+Y / Ctrl+Shift+Z`），面板键位列窄、只取首个。
/// ⚠️ 改前面板走的是 `default_combo_of`（只读注册表默认值），于是用户把
/// `Ctrl+S` 改成 `F10` 之后面板仍写 `Ctrl+S`——而面板正是「忘了这招按什么」
/// 时去看的地方，它报错比空着更糟。
pub(crate) fn effective_combos<'a>(
    hotkeys: &'a HashMap<String, String>,
    action: &'a HotkeyAction,
) -> Vec<&'a str> {
    if let Some(mapped) = hotkeys.get(action.id) {
        if !mapped.trim().is_empty() {
            return vec![mapped.as_str()];
        }
    }
    action.default_combos.to_vec()
}

/// 菜单项只放得下一个键位提示：取对应动作**当前生效**的首个组合。
///
/// 与命令面板键位列、设置页、运行期分发共用 [`effective_combos`]；
/// 动作没有默认键且用户尚未赋值时返回 `None`，菜单不显示任何键位后缀。
/// 用户把键改走之后这里必须返回新键，旧默认键已让出、不能再当提示。
pub(crate) fn primary_effective_combo(
    hotkeys: &HashMap<String, String>,
    action_id: &str,
) -> Option<String> {
    HOTKEY_ACTIONS
        .iter()
        .find(|a| a.id == action_id)
        .and_then(|a| effective_combos(hotkeys, a).into_iter().next())
        .map(str::to_owned)
}

/// 面板条目：动作 id + 展示标题。键位列不在这里算——它取决于用户的重映射表，
/// 而这张表只有 `Editpad` 持有（P320，见 [`effective_combos`]）。
pub(crate) struct PaletteCommand {
    pub(crate) id: &'static str,
    /// P155：标题按当前界面语言现取（原为直接指向中文说明的 `&'static str`）。
    pub(crate) title: String,
}

/// 命令面板数据源 = 热键注册表全量（id/desc），执行经 dispatch_action
/// 复用既有映射——注册表加动作即自动入面板，零双维护。
pub(crate) fn palette_commands(lang: editpad_core::Lang) -> Vec<PaletteCommand> {
    HOTKEY_ACTIONS
        .iter()
        .map(|a| PaletteCommand {
            id: a.id,
            title: a.desc.text(lang).to_owned(),
        })
        .collect()
}

/// 模糊匹配：大小写不敏感的贪心子序列匹配。
///
/// 计分：命中 +1、与上次命中相邻 +7（连续串）、词首（行首或前一字符
/// 非字母数字）+5、 haystack 相对长度惩罚（每 8 字符 -1，封顶 -10）。
/// needle 为空 = 全部入选、得分 0（保持注册表原序）。匹配不进只取
/// 子序列首见位置，不做最优对齐——命令面板场景足够且 O(n)。
pub(crate) fn fuzzy_score(haystack: &str, needle: &str) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    let h: Vec<char> = haystack.to_lowercase().chars().collect();
    let n: Vec<char> = needle.to_lowercase().chars().collect();
    let mut score = 0i32;
    let mut hi = 0usize;
    let mut last_hit: Option<usize> = None;
    for nc in &n {
        while hi < h.len() && h[hi] != *nc {
            hi += 1;
        }
        if hi >= h.len() {
            return None;
        }
        score += 1;
        if last_hit == Some(hi.wrapping_sub(1)) {
            score += 7;
        }
        if hi == 0 || !h[hi - 1].is_alphanumeric() {
            score += 5;
        }
        last_hit = Some(hi);
        hi += 1;
    }
    score -= (((h.len() - n.len()) / 8) as i32).min(10);
    Some(score)
}

/// 通用过滤：按 fuzzy_score 过滤并稳定降序排序（同分保持原序）。
pub(crate) fn fuzzy_filter<T: Clone>(items: &[(T, String)], input: &str) -> Vec<(T, i32)> {
    let mut scored: Vec<(T, i32)> = items
        .iter()
        .filter_map(|(item, title)| fuzzy_score(title, input).map(|sc| (item.clone(), sc)))
        .collect();
    scored.sort_by_key(|&(_, score)| std::cmp::Reverse(score));
    scored
}
