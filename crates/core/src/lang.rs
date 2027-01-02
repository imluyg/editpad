//! P155：界面语言与文案字符串表。
//!
//! 设计口径（用户点单 + 动工前确认）：
//!
//! * [`Lang`] 是**界面语言**类型（P154 起同时承担「选 UI 字体族」）；
//! * [`Key`] 是**语言无关的文案键**——每个用户可见字符串一个变体，
//!   [`Key::text`] 按语言取文；`match` 穷尽，**漏译 = 编译失败**
//!   （这是选「枚举 + 编译期穷尽」而非查表的核心理由）；
//! * 带参数的文案不进 [`Key`]，由本模块的 `fmt_*` 系列助手按语言格式化
//!   （如 [`fmt_suffix`]；另有 [`LANG_NAME_ZH_CN`] 这类单独常量）；
//! * 设置行的**行键**（控件匹配 + 元数据声明共用）也从中文文案收敛为
//!   语言无关的 [`ROW_LANGUAGE`] 等 `ROW_*` 常量——否则切到英文后行键
//!   会跟着文案漂移，控件匹配当场失配；
//! * 本模块是**纯逻辑**：零 GUI 依赖，可在 core 单测里穷尽校验。
//!
//! 加一门新语言的步骤：① [`Lang`] 加一个变体；② [`Lang::ALL`] 加一项；
//! ③ `Display` / `FromStr` 各加一支；④ `Key::text` 的每个 arm 加一支
//!   （编译器会把漏掉的位置逐个报出来）。不需要动任何调用点。

use std::fmt;

/// 界面语言。
///
/// 持久化短码 = BCP-47 风格（`"zh-CN"` / `"en"`），与 P154 落盘的
/// config.toml 逐字节兼容；未知值反序列化回落 [`Lang::ZhCn`]（见下面的
/// 手写 `Deserialize`——不用 `#[serde(other)]`，那对字符串枚举无效，
/// 会让整个配置读取失败：配置损坏永不阻断启动）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lang {
    /// 中文（简体）——默认界面语言。
    #[default]
    ZhCn,
    /// English。
    En,
}

impl serde::Serialize for Lang {
    /// 落盘 = [`Lang::code`] 的短码（`"zh-CN"` / `"en"`）——与 P154 已
    /// 写出的 config.toml 逐字节兼容（若直接 derive，会写成变体名
    /// `"ZhCn"`，旧配置读得回来、新旧混用却会互相看不懂）。
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.code())
    }
}

impl<'de> serde::Deserialize<'de> for Lang {
    /// 反序列化为**宽松**归一：未知短码回落 [`Lang::ZhCn`] 而不是报错。
    ///
    /// 为什么不用 `#[serde(other)]`：那个属性只对**内部标签**枚举生效，
    /// 对字符串形态的枚举变体不适用（实测未知码会让整个 `toml::from_str`
    /// 失败 → 手工改坏一个字段就丢掉整份配置：最近文件、字体、窗口几何
    /// 全没）。这里显式实现，保证「配置里任何无法识别的语言值都不阻断
    /// 启动，也不拖垮同文件其它字段」。
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(Lang::from_code(&raw))
    }
}

impl Lang {
    /// 全部支持的语言（顺序 = 设置下拉框顺序；将来加语言只改这里）。
    pub const ALL: [Lang; 2] = [Lang::ZhCn, Lang::En];

    /// 持久化/展示用短码（与 `serde` 的 rename 一致）。
    ///
    /// 只用于诊断与测试；取用户可见的语言名请用 [`Lang::native_name`]。
    pub const fn code(self) -> &'static str {
        match self {
            Lang::ZhCn => "zh-CN",
            Lang::En => "en",
        }
    }

    /// 该语言**用自己的文字**写出来的语言名（语言选择下拉框的显示口径——
    /// 与 Windows/浏览器一致：认不出当前界面语言的人也能找到自己的语言）。
    pub const fn native_name(self) -> &'static str {
        match self {
            Lang::ZhCn => LANG_NAME_ZH_CN,
            Lang::En => LANG_NAME_EN,
        }
    }

    /// 宽松归一（大小写 / 下划线 / 空白 / 地区后缀都不敏感）。
    ///
    /// 未知值一律回落 [`Lang::ZhCn`]（默认界面）——纯函数，便于单测与
    /// 设置层复用；[`std::str::FromStr`] 是它的错误版包装。
    pub fn from_code(value: &str) -> Lang {
        let v = value.trim().to_ascii_lowercase().replace('_', "-");
        match v.as_str() {
            "en" | "en-us" | "en-gb" | "en-ca" | "en-au" => Lang::En,
            _ => Lang::ZhCn,
        }
    }
}

/// 语言名（本族文字）。单独常量是因为它们既是下拉框文案，也是
/// [`Lang::native_name`] 的实现细节——两处共用一个字面量防漂移。
pub const LANG_NAME_ZH_CN: &str = "中文（简体）";
pub const LANG_NAME_EN: &str = "English";

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::str::FromStr for Lang {
    type Err = std::convert::Infallible;

    /// 与 [`Lang::from_code`] 同语义（未知值回落默认，不报错）。
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Lang::from_code(s))
    }
}

/// 语言无关的**设置行键**（控件匹配 + 元数据声明共用）。
///
/// 与 [`Key`] 是两套东西：行键是程序内部的稳定标识，文案是给人看的。
/// 历史（P154 及以前）行键直接借用中文文案，切语言后必然失配，故 P155
/// 一次性收敛为下面这些 `&'static str` 常量。
pub const ROW_LANGUAGE: &str = "language";
pub const ROW_THEME: &str = "theme";
pub const ROW_SHOW_WHITESPACE: &str = "show_whitespace";
pub const ROW_SHOW_LINE_ENDINGS: &str = "show_line_endings";
pub const ROW_WORD_WRAP: &str = "word_wrap";
pub const ROW_INDENT_GUIDES: &str = "indent_guides";
/// M2/I1：制表符宽度档（自动或显式 1–16 列）。
pub const ROW_TAB_WIDTH: &str = "tab_width";
/// M2/I1：Tab 行为（自动 / 制表符 / 空格）。
pub const ROW_TAB_BEHAVIOR: &str = "tab_behavior";
pub const ROW_EDGE_COLUMN: &str = "edge_column";
/// P322：粘贴缩进对齐开关（行键与设置字段同名，控件匹配按它判等）
pub const ROW_PASTE_ALIGN_INDENT: &str = "paste_align_indent";
/// P449：打字时自动补齐成对括号（行键与设置字段 `auto_pair_brackets` 同名）
pub const ROW_AUTO_PAIR: &str = "auto_pair_brackets";
/// P458：回车补一档缩进（行键与设置字段 `smart_indent` 同名）
pub const ROW_SMART_INDENT: &str = "smart_indent";
/// B12：变更历史行边条（行号栏最左缘的改动竖条）。
pub const ROW_CHANGE_STRIP: &str = "change_history_strip";
pub const ROW_FONT_FAMILY: &str = "font_family";
pub const ROW_FONT_SIZE: &str = "font_size";
pub const ROW_AUTOSAVE: &str = "autosave";
pub const ROW_AUTOSAVE_DELAY: &str = "autosave_delay";
pub const ROW_BACKUP_MODE: &str = "backup_mode";
/// 本地文件历史：显式覆盖保存前保留旧版。
pub const ROW_FILE_HISTORY: &str = "save_file_history";
/// 文件历史：清空全部历史（独立按钮行；关闭开关不删除存量）。
pub const ROW_FILE_HISTORY_CLEAR: &str = "clear_saved_history";
pub const ROW_REMEMBER_RECENT: &str = "remember_recent_files";
pub const ROW_SNAPSHOTS: &str = "snapshots";
pub const ROW_REMEMBER_SESSION: &str = "remember_session";
pub const ROW_EXIT_MODE: &str = "exit_mode";
pub const ROW_SNAPSHOT_INTERVAL: &str = "snapshot_interval";
pub const ROW_ABOUT_NAME: &str = "about_name";
pub const ROW_ABOUT_VERSION: &str = "about_version";
pub const ROW_ABOUT_RENDERER: &str = "about_renderer";
pub const ROW_ABOUT_LICENSE: &str = "about_license";
/// 「构建出处」行：值来自编译期常量 `EDITPAD_BUILD`（打包脚本与 zip 清单首行
/// 同一个变量），本地构建显示 `dev · debug`。
pub const ROW_ABOUT_BUILD: &str = "about_build";
/// 「项目主页与反馈」行：URL 属事实数据，不翻译。
pub const ROW_ABOUT_HOMEPAGE: &str = "about_homepage";

/// 声明 [`Key`]（全部用户可见文案的语言无关键）与它在**每种语言**下的文案。
///
/// 为什么用宏：[`Key::ALL`] 必须与枚举变体严格一致（漏一个，穷尽校验测试
/// 就少覆盖一条）。宏把「枚举定义」与「全量清单」绑成同一份输入——加变体
/// 只改一行，清单自动跟上，不存在两处漂移。
///
/// 变体名 = 语义（不是文案）；`zh_cn` / `en` 两个 `match` 必须为每一支给出
/// 文案——**漏译即编译失败**，这是本方案对「漏译」的第一道防线。
macro_rules! key_table {
    ($({ $variant:ident => $zh:literal, $en:literal $(,)? }),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Key { $($variant),* }

        impl Key {
            /// 全部文案键（穷尽校验与遍历用）。
            pub const ALL: &'static [Key] = &[$(Key::$variant),*];

            /// 取当前界面语言下的文案。
            pub fn text(self, lang: Lang) -> &'static str {
                match lang {
                    Lang::ZhCn => zh_cn(self),
                    Lang::En => en(self),
                }
            }
        }

        fn zh_cn(k: Key) -> &'static str {
            match k { $(Key::$variant => $zh),* }
        }

        fn en(k: Key) -> &'static str {
            match k { $(Key::$variant => $en),* }
        }
    };
}
key_table! {
    { MenuFile => "文件", "File" },
    { MenuNew => "新建", "New" },
    { MenuEdit => "编辑", "Edit" },
    { MenuView => "查看", "View" },
    { MenuSettings => "设置", "Settings" },
    { MenuOpen => "打开…", "Open…" },
    { MenuSave => "保存", "Save" },
    { MenuSaveAs => "另存为…", "Save As…" },
    { MenuSaveAll => "全部保存", "Save All" },
    { MenuReopenClosed => "恢复上次关闭的标签页", "Reopen Closed Tab" },
    { MenuReopenWithEncoding => "按编码重新打开…", "Reopen with Encoding…" },
    { MenuRecents => "最近文件", "Recent Files" },
    { MenuUndo => "撤销", "Undo" },
    { MenuRedo => "重做", "Redo" },
    { MenuCut => "剪切", "Cut" },
    { MenuCopy => "复制", "Copy" },
    { MenuPaste => "粘贴", "Paste" },
    { MenuSelectAll => "全选", "Select All" },
    { MenuFind => "查找/替换栏", "Find/Replace Bar" },
    { MenuGoto => "跳转到行", "Go to Line" },
    { MenuMarkHitLines => "把命中行标为书签", "Bookmark the Hit Lines" },
    { MenuCopyHitLines => "复制全部命中行", "Copy All Hit Lines" },
    { MenuInsertDateTime => "插入日期时间", "Insert Date and Time" },
    { MenuToggleComment => "切换行注释", "Toggle Line Comment" },
    { MenuColumnEditor => "列编辑器…", "Column Editor…" },
    { MenuToHalfwidth => "转为半角", "Convert to Half-width" },
    { MenuToFullwidth => "转为全角", "Convert to Full-width" },
    { MenuCjkSpacing => "中英文之间加空格", "Add Spaces Between CJK and Latin" },
    { MenuCjkPunctuation => "半角标点转全角（中文后）", "Half-width Punctuation to Full-width (after CJK)" },
    { MenuAlignColumns => "按分隔符对齐", "Align by Delimiter" },
    { MenuMdTable => "转为 Markdown 表格", "Convert to Markdown Table" },
    { MenuDocStats => "文档统计…", "Document Statistics…" },
    { MenuZoomIn => "放大", "Zoom In" },
    // P313：键盘字号缩放三条（热键注册表说明列 + 命令面板标题）
    { HkZoomIn => "放大字号", "Increase font size" },
    { HkZoomOut => "缩小字号", "Decrease font size" },
    { HkZoomReset => "重置字号到默认", "Reset font size to default" },
    { MenuZoomOut => "缩小", "Zoom Out" },
    { MenuZoomReset => "重置缩放", "Reset Zoom" },
    { MenuThemeToggle => "切换深浅主题", "Toggle Light/Dark Theme" },
    { MenuManual => "使用手册", "User Manual" },
    { MenuShowWhitespace => "显示空白字符", "Show Whitespace" },
    { MenuShowLineEndings => "显示行尾符", "Show Line Endings" },
    { MenuWordWrap => "自动换行", "Word Wrap" },
    { MenuTabWrapOverride => "本页自动换行", "Word Wrap For This Tab" },
    { MenuTabWrapFollow => "本页自动换行（跟随全局）", "Word Wrap For This Tab (follow global)" },
    { MenuTabWrapOn => "本页自动换行（开）", "Word Wrap For This Tab (on)" },
    { MenuTabWrapOff => "本页自动换行（关）", "Word Wrap For This Tab (off)" },
    { ComboWheel => "Ctrl+滚轮", "Ctrl+wheel" },
    { BackupSimpleShort => "覆盖式", "Overwrite" },
    { BackupTimestampedShort => "时间戳历史", "Timestamped" },
    { MenuTabFontReset => "本页字号重置（跟随全局）", "Reset This Tab's Font Size (Follow Global)" },
    { MenuPreview => "MD 预览", "Markdown Preview" },
    { MenuPreviewClose => "关闭 MD 预览", "Close Markdown Preview" },
    // 预览**字节额度**用尽时挂在末尾那一行（第 318 轮：布局一份 `Rich` 约花
    // 0.2 MB／KB 正文，691 KB 的台账开一次预览＝161 MB＋约 1.4 s，所以截断要**说出来**）。
    // `{A}`＝已排多少 KB，`{B}`＝本档共多少 KB；两份文案都必须带这两个占位符。
    // 宏表里只能放 `//` 注释：`///` 会变成属性 token，`key_table!` 的匹配规则不收。
    { MdPreviewTruncated => "⋯ 预览到此为止：已排 {A}／本档 {B}（左半仍是全文）⋯",
      "⋯ preview ends here: {A} of {B} laid out (the left pane still shows everything) ⋯" },
    { MenuOpenSettings => "打开设置…", "Open Settings…" },
    { MenuBackupMode => "保存时备份", "Backup On Save" },
    { Settings => "设置", "Settings" },
    { SettingsOptions => "选项", "Options" },
    { SettingsSearchPlaceholder => "搜索设置…", "Search settings…" },
    { SettingsRestoreDefaults => "全部恢复默认", "Restore All Defaults" },
    { SettingsApplyHint => "修改后立即生效并写入 config.toml", "Changes apply immediately and are saved to config.toml" },
    { SettingsNoMatchPrefix => "没有匹配「", "No settings match “" },
    { SettingsNoMatchSuffix => "」的设置", "”" },
    { PageAppearance => "外观", "Appearance" },
    { PageFont => "字体", "Font" },
    { PageSave => "保存", "Saving" },
    { PageSession => "会话与隐私", "Session & Privacy" },
    { PageHotkeys => "快捷键", "Shortcuts" },
    { PageAbout => "关于", "About" },
    { RowLanguage => "界面语言", "Interface Language" },
    { RowLanguageDesc => "界面文案与界面字体族都随它切换（正文与 Markdown 预览不受影响）。", "Switches both the interface text and the interface font family \
                            (the editor text and Markdown preview are unaffected)." },
    { RowTheme => "主题", "Theme" },
    { RowThemeDesc => "在浅色、深色与跟随系统之间切换，立即生效并记住。", "Switch between light, dark, and follow-system; applies immediately and is remembered." },
    { RowShowWhitespace => "显示空白字符", "Show Whitespace" },
    { RowShowWhitespaceDesc => "在空格与制表符位置画淡色标记（不改文档内容）。", "Draw faint marks where spaces and tabs are (the document itself is unchanged)." },
    { RowShowLineEndings => "显示行尾符", "Show Line Endings" },
    { RowShowLineEndingsDesc => "在每行末尾画一个短标，标出换行位置。", "Draw a small mark at the end of every line to show where it breaks." },
    { RowWordWrap => "自动换行", "Word Wrap" },
    { RowWordWrapDesc => "长行按窗口宽度软换行显示（不改文档内容）；折行开态下水平滚动条隐藏。", "Soft-wrap long lines to the window width (the document itself is unchanged); \
                            the horizontal scrollbar is hidden while wrapping." },
    { RowIndentGuides => "缩进参考线", "Indent Guides" },
    { RowIndentGuidesDesc => "在行首缩进的每个制表位层级画淡竖线，辅助对齐嵌套层级。", "Draw a faint vertical line at every indent level for easier alignment." },
    { RowTabWidth => "制表符宽度", "Tab Width" },
    { RowTabWidthDesc => "自动（默认）沿用现有的 4 列制表位；也可显式设为 1–16 列。宽度供显示与缩进共用，修改只保存偏好，不改写文档内容。", "Auto (the default) keeps today's 4-column tab stops; an explicit setting can be 1–16 columns. Display and indentation share the width; changing it only saves a preference and never edits the document." },
    { RowTabBehavior => "Tab 行为", "Tab Behavior" },
    { RowTabBehaviorDesc => "自动（默认）保持现有行为；「制表符」或「空格」指定新写入的缩进形态，空格数取上面的制表符宽度。只影响之后写入的缩进，不改已有空白。", "Auto (the default) keeps the current behavior; Tabs or Spaces chooses the form of newly written indentation, with Spaces using the Tab width above. It affects new indentation only and leaves existing whitespace alone." },
    { TabBehaviorAuto => "自动", "Auto" },
    { TabBehaviorTabs => "制表符", "Tabs" },
    { TabBehaviorSpaces => "空格", "Spaces" },
    { HkCycleTabWidth => "切换制表符宽度（自动 / 2 / 4 / 8）", "Cycle Tab Width (Auto / 2 / 4 / 8)" },
    { HkCycleTabBehavior => "切换 Tab 行为（自动 / 制表符 / 空格）", "Cycle Tab Behavior (Auto / Tabs / Spaces)" },
    { RowEdgeColumn => "右缘标尺列", "Right Edge Column" },
    { RowEdgeColumnDesc => "在指定显示列处画一条纵向辅助线（如 80 列限宽提醒）；0 = 关闭。", "Draw a vertical guide at a given display column (e.g. an 80-column reminder); 0 = off." },
    // P322（功能队列①）：粘贴缩进对齐。文案把「默认关」与「改的是粘贴内容」两点写明白
    { RowPasteAlignIndent => "粘贴时对齐缩进", "Align Indent on Paste" },
    { RowChangeStrip => "变更历史行边条", "Change History Strip" },
    { RowChangeStripDesc => "开：行号栏最左缘画 2px 竖条，标出相对上次保存改过或新增的行；同一变更块里本身没变的那一段（撤销回来的位置）走淡色。只作显示，不改内容、不影响置脏与撤销；超大文档不计算，边条自然不显示。", "On: a 2px strip on the left edge of the gutter marks lines changed or added since the last save; unchanged lines inside the same changed block (reverted spans) render fainter. Display only — it never edits content and does not affect the dirty flag or undo. Very large documents are not analyzed, so the strip simply stays off." },
    { RowPasteAlignIndentDesc => "开：粘多行文本时，整块按光标所在行的行首缩进平移——相对层次不变，行尾与空行不动，制表符块粘进空格行则原样不动。默认关：关着时粘进来的内容与剪贴板逐字节相同。", "On: shift a multi-line paste onto the indentation of the caret's line — relative structure kept, line endings and blank lines untouched, a tab-indented block pasted into space-indented lines left as it is. Off by default: off means the paste is byte-for-byte the clipboard." },
    // P458（语言适配档5）：回车补一档。文案同样把「默认关」与「只作用在名单内的语言」写明白
    { RowSmartIndent => "回车补一档缩进", "Smart Enter Indent" },
    { RowSmartIndentDesc => "开：行尾是 `{`／`[`／`(` 时新行加一档；光标后只剩 `}` 时那一档退回去；光标卡在 `{` 与 `}` 中间则展开成三行。另外认 Python 的块头（`def x():`）与 Lua 的块头（`then`／`do`／`function`／`repeat`／`else`）。一档多宽跟着这一行自己的风格走：制表符行加制表符，空格行加本文档的步长。只作用在名单内的语言（C 家族／Java／JavaScript／JSON／CSS／Go／Rust／Ruby／PHP／D／Objective-C／YAML／Python／Lua），Markdown 与未登记的语法一个字都不写；列块态与多光标下先折叠再走单光标。默认关：关着时回车与引入本功能前逐字节相同。", "On: a line ending in `{`, `[` or `(` gives the new line one more indent level; when only `}` is left to the right the level is given back; a caret sitting between `{` and `}` expands to three lines. Python headers (`def x():`) and Lua headers (`then`/`do`/`function`/`repeat`/`else`) also add a level. The width follows the caret's own line — a tab on tab-indented lines, otherwise this document's step. Registered languages only (C family, Java, JavaScript, JSON, CSS, Go, Rust, Ruby, PHP, D, Objective-C, YAML, Python, Lua); Markdown and unregistered grammars get nothing inserted, and column-block or multi-caret edits collapse first. Off by default: off keeps Enter byte-for-byte what it was." },
    // P449（路线图 B11）：打字自动补齐括号。文案同样把「默认关」与「写入的字符不是你按的」写明白
    { RowAutoPair => "打字时自动补齐括号", "Auto-close Brackets" },
    { RowAutoPairDesc => "开：打左括号自动补上右括号，光标停在两者之间；紧接着再打一次右括号会越过它而不是重复一个，此时退格一次删掉整对。手打的括号不受影响；有选区、覆写模式、输入法组字中、列块态与多光标下一律不补。默认关：关着时打字与引入本功能前逐字节相同。", "On: typing a bracket inserts its partner and keeps the caret between them; typing the closing bracket right after steps over it instead of doubling it, and one Backspace then removes the whole pair. Hand-typed brackets are untouched; nothing is inserted while a selection is active, in overtype mode, during IME composition, or in column-block and multi-caret editing. Off by default: off means typing is byte-for-byte what it was before." },
    { RowFontFamily => "正文字体", "Editor Font" },
    { RowFontFamilyDesc => "只作用于正文与 Markdown 预览；菜单/状态栏/行号等界面文字由\
                             「界面语言」与行号位候选链决定。建议选含中文字形的等宽字体，\
                             非等宽字体的列对齐会漂移。", "Affects only the editor text and the Markdown preview; menus, status bar \
                              and line numbers follow the interface language. A monospaced font with CJK \
                              glyphs is recommended — proportional fonts drift out of column alignment." },
    { RowFontSize => "字号", "Font Size" },
    { RowFontSizeDesc => "正文文字大小；编辑器内 Ctrl+滚轮 缩放，或在此步进调节。", "Editor text size. Use Ctrl+wheel inside the editor, or step it here." },
    { RowAutosave => "编辑后自动写盘", "Save Automatically After Edits" },
    { RowAutosaveDesc => "默认关闭（主流编辑器口径）：修改留在窗口内，Ctrl+S 才写原文件；\
                           崩溃防护由会话快照兜底。开启后若文件被外部改动会先拒写并提示。", "Off by default (mainstream editor convention): edits stay in the window until \
                            Ctrl+S. Session snapshots cover crashes. When on, a file changed externally is \
                            refused and reported first." },
    { RowAutosaveDelay => "自动写盘延迟（秒）", "Autosave Delay (seconds)" },
    { RowAutosaveDelayDesc => "停手多少秒后执行自动写盘；仅在上面的开关开启时生效。", "How long to wait after you stop typing before saving; only applies when the switch above is on." },
    { RowBackupMode => "保存时备份", "Backup On Save" },
    { RowBackupModeDesc => "覆盖已有文件前把磁盘旧版复制一份：「覆盖式」= 同目录 name.bak；\
                             「时间戳历史」= name.bak.d 目录内逐次留存；超过 64MB 的文件自动\
                             跳过，备份失败不阻断保存。", "Copy the previous on-disk version before overwriting: “Overwrite” = name.bak \
                              beside it; “Timestamped” = successive copies in a name.bak.d directory. Files \
                              over 64MB are skipped; a failed backup never blocks the save." },
    { RowRememberRecent => "记住最近打开的文件", "Remember Recently Opened Files" },
    { RowRememberRecentDesc => "在「最近打开」保留历史；关闭开关会一并清空存量记录。", "Keep history in “Recent Files”; turning the switch off clears existing records too." },
    { RowSnapshots => "会话快照", "Session Snapshots" },
    { RowSnapshotsDesc => "关窗时自动保存未存内容，异常退出后可恢复。", "Save unsaved content on close so it can be restored after an abnormal exit." },
    { RowRememberSession => "启动时恢复上次界面", "Restore Previous Session On Start" },
    { RowRememberSessionDesc => "启动时还原上次的标签页与内容。", "Restore the previous tabs and their content on startup." },
    { RowExitMode => "关窗行为", "Close Window Behavior" },
    { RowExitModeDesc => "「快照直退」不打断；「每次询问」先确认未保存内容。", "“Snapshot and quit” never interrupts; “Ask every time” confirms unsaved content first." },
    { RowSnapshotInterval => "快照心跳间隔（秒）", "Snapshot Heartbeat (seconds)" },
    { RowSnapshotIntervalDesc => "后台周期保存快照的间隔。", "Interval between background snapshot saves." },
    { RowAboutName => "名称", "Name" },
    { RowAboutNameDesc => "Editpad —— 轻量文本编辑器。", "Editpad — a lightweight text editor." },
    { RowAboutVersion => "版本", "Version" },
    { RowAboutRenderer => "渲染后端", "Renderer" },
    { RowAboutRendererDesc => "tiny-skia 软渲染（内存取舍：进程内存约为 GPU 路径的 1/12）。", "tiny-skia software rendering (roughly 1/12 the process memory of the GPU path)." },
    { RowAboutLicense => "开源协议", "License" },
    { RowAboutBuild => "构建出处", "Build" },
    { RowAboutHomepage => "项目主页与反馈", "Homepage & feedback" },
    { ButtonModify => "修改", "Change" },
    { ButtonResetDefault => "回退默认", "Use Default" },
    { ButtonRestoreAll => "全部恢复默认", "Restore All Defaults" },
    { HotkeyCaptureHint => "按下新组合键…（Esc 取消）", "Press a new shortcut… (Esc to cancel)" },
    // P320：无默认键且尚未赋值的动作，设置热键页那一行不能再是空白——
    // 空白既看不出"这条没键"还是"这里渲染坏了"，也不告诉人怎么给它一个键。
    { HotkeyUnassigned => "未赋值（点「修改」再按一个新组合键）", "Not assigned (press Change, then a new shortcut)" },
    // P321：命令面板底部的三个手势。F4 是新来的——不给它一句话就没人知道能就地赋键。
    { PaletteHintKeys => "Enter 执行 · F4 给选中的命令赋键 · Esc 关闭", "Enter run · F4 bind a key to the selected command · Esc close" },
    { ThemeLight => "浅色", "Light" },
    { ThemeDark => "深色", "Dark" },
    { ThemeSystem => "跟随系统", "Follow System" },
    { BackupSimple => "覆盖式 name.bak", "Overwrite name.bak" },
    { BackupTimestamped => "时间戳历史", "Timestamped history" },
    { BackupOff => "关闭", "Off" },
    { ExitSnapshot => "快照直退", "Snapshot and quit" },
    { ExitAsk => "每次询问", "Ask every time" },
    { SwitchOff => "关", "Off" },
    { FontFilterPlaceholder => "输入关键字过滤字体", "Filter fonts by keyword" },
    { FontNoneAvailable => "无法枚举系统字体（保持默认等宽）", "Cannot enumerate system fonts (keeping the default monospace)" },
    { FontCurrentPrefix => "当前：", "Current: " },
    { FontCurrentDefault => "当前：默认（等宽）", "Current: default (monospace)" },
    { FontCurrentMissingPrefix => "当前：默认等宽（配置的「", "Current: default monospace (configured “" },
    { FontCurrentMissingSuffix => "」未安装）", "” is not installed)" },
    { TabPin => "📌 固定标签页", "📌 Pin Tab" },
    { TabUnpin => "取消固定", "Unpin" },
    { TabSave => "保存", "Save" },
    { TabRename => "重命名…", "Rename…" },
    { TabSaveAs => "另存为…", "Save As…" },
    { TabCopyPath => "复制完整路径", "Copy Full Path" },
    { TabCopyName => "复制文件名", "Copy File Name" },
    { TabClose => "关闭", "Close" },
    { TabCloseOthers => "关闭其他标签页", "Close Other Tabs" },
    { TabCloseRight => "关闭右侧标签页", "Close Tabs To The Right" },
    { TabUntitled => "未命名", "Untitled" },
    { TabHeaderPrefix => "「", "“" },
    { TabHeaderSuffix => "」", "”" },
    { TabUnsaved => "（未保存）", "(unsaved)" },
    { RecentsLoading => "加载中…", "Loading…" },
    { StOpeningPrefix => "正在打开：", "Opening: " },
    { StLoadCancelled => "已取消打开", "Open canceled" },
    { StOpenBusy => "正在打开或保存，请稍候", "Opening or saving; try again shortly" },
    { StHelpOpenFailed => "无法打开使用手册，请检查随包文档或网络连接", "Could not open the user manual; check the bundled docs or your network connection" },
    { StAlreadyOpen => "已切换到该文件所在的标签页", "Switched to the tab that already has this file" },
    { StSingleFileDirty => "当前内容未保存：请先保存或关闭窗口再打开其他文件", "Current content is unsaved: save it or close the window before opening another file" },
    { StSingleFileNoNewTab => "单文件窗口不能新建标签页", "This single-file window has no tabs to add" },
    { RecentsEmpty => "（暂无最近文件）", "(no recent files)" },
    { RecentsClear => "清空记录", "Clear History" },
    { RecentsClearHint => "从 config.toml 移除全部路径", "Remove all paths from config.toml" },
    { StatusLength => "长度", "Length" },
    { StatusLines => "行数", "Lines" },
    { StatusLine => "行", "Ln" },
    { StatusColumn => "列", "Col" },
    { StatusPosition => "位置", "Pos" },
    { StatusSyntax => "语法", "Syntax" },
    { StatusSelected => "选", "Sel" },
    { Ready => "就绪", "Ready" },
    { HintNoMoreUndo => "没有更多撤销历史", "No more undo history" },
    { HintAtLatest => "已在最新状态", "Already at the latest state" },
    { HintSyntaxSet => "本页语法高亮已设为", "Syntax highlighting set to" },
    { HintSyntaxRemembered => "已记住：这类文件都按它", "remembered for files like this" },
    { HintSyntaxAutoRestored => "已取消这类文件的手动指定，回到自动判定", "manual choice cleared for files like this; back to auto-detection" },
    { PaletteAutoSyntax => "自动判定（取消这类文件的手动指定）", "Auto-detect (clear the manual choice)" },
    { HintReloadAutoDetect => "重新打开该文件会回到自动判定", "reopening the file falls back to auto-detection" },
    { PaletteCurrentSyntax => "当前", "current" },
    { HintNoBracketPair => "光标不在括号旁（或未找到配对）", "Cursor is not next to a bracket (or no match found)" },
    { HintNoOtherBookmark => "没有可跳转的其他书签", "No other bookmark to jump to" },
    // P312（路线图 C11）：跳转历史两条空栈提示 + 菜单项
    { HintNavNothingBack => "没有可返回的位置", "Nowhere to go back to" },
    { HintNavNothingFwd => "没有可前进的位置", "Nothing to go forward to" },
    { MenuNavBack => "跳回上一个位置", "Go Back" },
    { MenuNavForward => "前进到下一个位置", "Go Forward" },
    { GotoTitle => "跳转到行：", "Go to line:" },
    { GotoButton => "跳转", "Go" },
    { GotoInvalidLine => "请输入有效行号（可选「:列」，都从 1 开始）", "Enter a valid line number (optional \":column\", both start at 1)" },
    { CloseConfirmDirty => "文档有未保存的更改，确定要关闭吗？", "This document has unsaved changes. Close it anyway?" },
    { ButtonSaveAndClose => "保存并关闭", "Save and Close" },
    { ButtonSaveAsAndClose => "另存为并关闭", "Save As and Close" },
    { ButtonCopyDiagnostics => "复制诊断信息", "Copy Diagnostics" },
    { ButtonOpenLogFolder => "打开日志目录", "Open Log Folder" },
    { ButtonDiscardChanges => "放弃更改", "Discard Changes" },
    { ButtonCancel => "取消", "Cancel" },
    { ButtonDiscardAndClose => "放弃更改并关闭", "Discard and Close" },
    { ButtonDiscardAndReopen => "放弃并重新打开", "Discard and Reopen" },
    { DiscardClosePrefix => "「", "“" },
    { DiscardCloseSuffix => "」有未保存的更改，放弃并关闭？", "” has unsaved changes. Discard them and close?" },
    { ButtonReload => "重新加载", "Reload" },
    { ButtonDiscardAndReload => "放弃并重新加载", "Discard and Reload" },
    { ReloadConfirmPrefix => "放弃「", "Discard unsaved changes in “" },
    { ReloadConfirmSuffix => "」的未保存更改，并从磁盘重新加载？", "” and reload from disk?" },
    { StUntitledReload => "未命名页没有可重新加载的文件，请先保存", "This untitled tab has no file to reload; save it first" },
    { ButtonIgnore => "忽略", "Ignore" },
    { ButtonIgnoreAll => "全部忽略", "Ignore All" },
    { RestoreTitle => "检测到上次未正常退出的未保存工作区", "An unsaved workspace from an abnormal exit was found" },
    { RestorePendingTitle => "上次会话还有未恢复的标签页；可追加到当前窗口，不会替换已打开的文件", "The previous session still has tabs to recover; they can be added alongside the files already open" },
    { ButtonRestore => "恢复", "Restore" },
    { ButtonRestoreAlongside => "追加恢复", "Restore Alongside" },
    { ButtonDiscard => "丢弃", "Discard" },
    { RestoreOverwriteWarn => "当前标签页里有未保存的改动，恢复会把它们全部替换掉。再点一次即放弃这些改动并恢复。", "Restoring would replace the unsaved changes in the open tabs. Press again to discard them and restore." },
    { ButtonDiscardAndRestore => "放弃未保存并恢复", "Discard unsaved and restore" },
    { FindGrip => "≡  拖动（双击复位）", "≡  Drag (double-click to reset)" },
    { FindPrev => "↑ 上一个", "↑ Previous" },
    { FindNext => "↓ 下一个", "↓ Next" },
    { FindDir => "目录：", "Folder:" },
    { FifIncludePlaceholder => "包含：*.rs;*.md（留空不限）", "Include: *.rs;*.md (empty = all)" },
    { FifExcludePlaceholder => "排除：build/**;*.min.js", "Exclude: build/**;*.min.js" },
    { FindBrowse => "浏览…", "Browse…" },
    { FindReplaceCurrent => "替换当前", "Replace" },
    { FindReplaceAll => "全部替换", "Replace All" },
    { FindReplaceAllTabs => "全部标签替换", "Replace All In Tabs" },
    { FindFindAll => "查找全部", "Find All" },
    { FindAllTitle => "全部匹配", "All Matches" },
    { FindAllTruncatedPrefix => "", "" },
    { FindAllTruncatedSuffix => "（已达封顶，结果不完整）", " (result cap reached; list is incomplete)" },
    { FindInputQueryHint => "先输入查询内容", "Enter a search term first" },
    { FindFilesSummary => "在文件中查找：", "Find in Files: " },
    { FindFileHitsPrefix => "（", " (" },
    { FindFileHitsSuffix => " 处）", " hits)" },
    { FindNoMatch => "无匹配", "No matches" },
    { FifTitle => "在文件中查找", "Find in Files" },
    { FifReachedCapSuffix => "（已达封顶，结果不完整）", " (cap reached; results are incomplete)" },
    { FifQueryEmpty => "先输入查询内容", "Enter a search term first" },
    { FifPreviewReplace => "预览替换", "Preview Replace" },
    { FifPreviewRunning => "正在统计替换…", "Counting replacements…" },
    { FifPreviewNone => "没有可替换的命中", "No replaceable matches" },
    { FifReplaceRunning => "正在写入替换…", "Writing replacements…" },
    { PaletteNoMatch => "无匹配命令或标签", "No matching command or tab" },
    { PaletteTabsDetail => "（未保存）", "(unsaved)" },
    { ColumnEditorTitle => "列编辑器", "Column Editor" },
    { ButtonOk => "确定", "OK" },
    { ColumnEditorNoText => "请输入要插入的文本", "Enter the text to insert" },
    { ColumnEditorNoBlock => "先建立列块选区（Alt+Shift 拖拽）", "Create a column block first (drag with Alt+Shift)" },
    { ColumnEditorStartInteger => "起始值须为整数（可负）", "Start value must be an integer (may be negative)" },
    { ColumnEditorStepInteger => "步长须为整数（可负）", "Step must be an integer (may be negative)" },
    { ColumnEditorPadInteger => "补零宽度须为非负整数（0 = 不补）", "Zero-pad width must be a non-negative integer (0 = no padding)" },
    { EolCurrentPrefix => "当前行尾：", "Current line ending: " },
    { StUndoNothing => "没有更多撤销历史", "No more undo history" },
    { StSnapshotHeartbeatFailed => "快照心跳失败：", "Snapshot heartbeat failed: " },
    { StSessionSnapshotFailed => "会话快照失败：", "Session snapshot failed: " },
    { StSessionRestored => "会话恢复完成：", "Session restored: " },
    { StSessionRestoreDroppedPrefix => "", "" },
    { StSessionRestoreDroppedSuffix => " 页超出内存护栏未恢复", " page(s) exceeded the memory guard and were not restored" },
    { StSessionRestoreFailedPrefix => "", "" },
    { StSessionRestoreFailedSuffix => " 页未能恢复原内容", " page(s) could not be restored" },
    { StSessionRestoreDegradedSuffix => " 页只恢复到了较早的快照（部分增量段损坏或缺失）", " page(s) restored to an earlier snapshot (some delta segments were missing or damaged)" },
    { StSessionRestoreDeferredSuffix => " 页超出内存护栏，已保留为待载入（未保存）", " page(s) exceeded the memory guard and were kept as pending unsaved tabs" },
    { ButtonDeferredLoad => "载入此页", "Load page" },
    { ButtonDeferredRetry => "重试载入", "Retry load" },
    { ButtonDeferredLoadAnyway => "仍然载入", "Load anyway" },
    { ButtonDeferredDiscard => "丢弃此页…", "Discard page…" },
    { ButtonDeferredConfirmDiscard => "确认丢弃", "Confirm discard" },
    { ButtonDismissPrompt => "关闭提示", "Dismiss" },
    { StDeferredCantSave => "此页尚未载入，无法保存；请先载入或选择放弃更改", "This page is not loaded yet and cannot be saved; load it first or discard it" },
    { StDeferredCloseBlocked => "还有待载入的未保存页，无法直接保存并关闭；请先载入或丢弃这些页", "Some unsaved pages are still not loaded; load or discard them before saving and closing" },
    { StCopied => "已复制 ", "Copied " },
    { StInvalidRegex => "正则无效：", "Invalid regular expression: " },
    { StMatchCounter => " 处匹配", " matches" },
    { StOverwriteOn => "覆写模式（Insert 切回插入）：打字将逐字替换光标处字符", "Overwrite mode (press Insert to go back): typing replaces the character at the cursor" },
    { StatusOverwriteBadge => "覆写", "OVR" },
    { StatusReadOnlyBadge => "只读", "RO" },
    { StatusMonitorBadge => "监视", "WATCH" },
    { StatusSnapshotProtectedBadge => "快照", "SNAP" },
    { StatusSnapshotUnprotectedBadge => "无快照", "NO SNAP" },
    { StatusSnapshotLowFrequencyBadge => "低频快照", "LOW SNAP" },
    { StatusSnapshotIncrementalBadge => "增量快照", "DELTA SNAP" },
    { StInsertMode => "插入模式", "Insert mode" },
    { StReadOnlyOn => "已锁定只读：编辑与撤销被拒收（Ctrl+R 解除）", "Read-only locked: edits and undo are rejected (Ctrl+R to unlock)" },
    { StReadOnlyOff => "已解除只读", "Read-only unlocked" },
    { StReadOnlyLocked => "文档已锁定只读（Ctrl+R 解除）", "Document is locked read-only (Ctrl+R to unlock)" },
    { StReadOnlyFromDisk => "磁盘上这份文件是只读的：已按只读打开（Ctrl+R 可解锁编辑）", "This file is read-only on disk: opened read-only (Ctrl+R unlocks editing)" },
    { StReadOnlyWindow => "只读窗口：文件已锁定（Ctrl+R 可逐页解锁）", "Read-only window: file locked (Ctrl+R unlocks the current tab)" },
    { StJsonOnly => "格式化 JSON 仅对 JSON 文件可用（Ctrl+Shift+F）", "Format JSON is only available for JSON files (Ctrl+Shift+F)" },
    { StJsonFormatted => "已格式化 JSON", "JSON formatted" },
    { StJsonFailed => "JSON 格式化失败：", "JSON formatting failed: " },
    { StSyntaxAnalyzing => "语法分析中…", "Analysing syntax…" },
    { StPreviewMarkdownOnly => "预览仅支持 Markdown 文件", "Preview is only available for Markdown files" },
    { StMdMarkupMarkdownOnly => "粗体／斜体／行内代码等标记仅支持 Markdown 文件", "Bold, italic, inline code and similar markup are only available for Markdown files" },
    { StMdFormatNoop => "当前选区没有可改写的 Markdown 结构", "Nothing in the selection can be rewritten as Markdown" },
    { StMdTaskStale => "预览已过期，该任务项已变化，未改动正文", "The preview is out of date; the task item changed, so nothing was edited" },
    { StMdNoHeadings => "当前 Markdown 没有可跳转的标题", "No headings to jump to in this Markdown document" },
    { StMdCodeLangSame => "代码块已经使用该语言，未改动正文", "The code block already uses that language; nothing changed" },
    { MdCodePlainText => "纯文本（不标语言）", "Plain text (no language)" },
    { StMdCodeCopied => "已复制代码块", "Code block copied" },
    { StNoLineCommentForSyntax => "这门语法没有行注释前缀（Markdown 用 `<!-- -->` 成对注释，Ctrl+Q 不适用）", "This syntax has no line-comment prefix (Markdown pairs `<!-- -->`, so Ctrl+Q does not apply)" },
    { StNoBlockCommentForSyntax => "这门语法没有可用的块注释成对标记（Python／YAML／bash／Makefile／JSON 等；成对标记要独占整行的也不算，如 MATLAB）", "This syntax has no usable block-comment pair (Python, YAML, bash, Makefile, JSON, ...; pairs that must sit on their own line, like MATLAB's, also do not count)" },
    { StRevealedInExplorer => "已在资源管理器中定位文件", "Revealed in File Explorer" },
    { StRevealFailed => "打开所在文件夹失败：", "Failed to open the containing folder: " },
    { StRevealMissing => "文件已不存在，无法在资源管理器中定位", "The file no longer exists, so it cannot be revealed in File Explorer" },
    { StRevealNeedsSave => "未命名页需先保存才能定位所在文件夹", "Save this untitled tab first to locate it in its folder" },
    { StNoClosedTab => "没有可恢复的已关闭文件", "No closed file to reopen" },
    { StPinnedMustUnpin => "固定标签页需先取消固定再关闭", "Unpin the tab before closing it" },
    { StRenameUntitledFirst => "未命名标签页请先另存为再关闭", "Save this untitled tab before closing it" },
    { StHotkeysDefault => "已恢复默认热键", "Default shortcuts restored" },
    { StLanguageSwitched => "界面语言已切换", "Interface language switched" },
    { StTabFontReset => "本页字号已重置为全局默认 ", "This tab's font size was reset to the global default " },
    { StTabFontAlreadyGlobal => "本页字号已在跟随全局默认 ", "This tab's font size already follows the global default " },
    { StTabWidthFeedback => "制表符宽度：", "Tab width: " },
    { StTabBehaviorFeedback => "Tab 行为：", "Tab behavior: " },
    { StBackupSimple => "保存时备份：同目录 name.bak 覆盖式", "Backup on save: name.bak in the same folder (overwrite)" },
    { StBackupTimestamped => "保存时备份：name.bak/ 目录按时间戳留存", "Backup on save: timestamped copies under name.bak/" },
    { StBackupOff => "保存时备份：已关闭", "Backup on save: off" },
    { StTabGone => "目标标签页已关闭，本次加载结果已丢弃", "The target tab was closed; this load result was discarded" },
    { StOpenFailed => "打开失败：", "Open failed: " },
    { StReopenFailed => "重新打开失败：", "Reopen failed: " },
    { StOpenedExternal => "已用系统默认程序打开 ", "Opened with the system default application: " },
    { StSwitchCancelledClose => "保存期间切换了标签页，已取消关窗", "The tab changed while saving; closing was cancelled" },
    { StSaveFailed => "保存失败：", "Save failed: " },
    { StSaveAsConflict => "另存为已取消：目标文件在保存期间被其他程序修改，未覆盖该文件；请重新选择目标", "Save As was cancelled: the target was changed by another program while saving and was not overwritten. Choose the target again" },
    { StLargePageNoHeartbeat => "本页超过 256 MB，不参与周期或低频快照；异常退出可能丢失未保存的修改。正常退出仍会写入，建议先手动保存。", "This page is over 256 MB and is not covered by periodic or low-frequency snapshots; unsaved changes may be lost after a crash. A normal exit still writes one; save now to be safe." },
    { StLargePageLowFrequency => "本页超过 16 MB，将按低频写入整页快照：停止编辑约 30 秒，或持续编辑满 3 分钟后的下一拍心跳（单页上限 256 MB）。持续编辑期间异常退出仍可能丢失最近修改，建议先手动保存。", "This page is over 16 MB and gets low-frequency whole-page snapshots: on the next heartbeat after about 30 seconds without edits, or once continuous editing has lasted 3 minutes (up to 256 MB per page). A crash during continuous editing can still lose recent changes; save now to be safe." },
    { StDiagnosticsCopied => "诊断信息已复制到剪贴板（只含版本、构建、平台和本地日志尾部）", "Diagnostics copied to the clipboard (version, build, platform, and local log tail only)" },
    { StLogFolderOpened => "已打开日志目录", "Opened the log folder" },
    { StLogFolderUnavailable => "无法打开日志目录：数据目录不可用或无法创建", "Could not open the log folder: the data directory is unavailable or could not be created" },
    { StExternallyModifiedSkip => "文件已被外部修改，已跳过自动写盘", "The file changed on disk; autosave was skipped" },
    { StAutosaveFailed => "自动保存失败：", "Autosave failed: " },
    { StUntitledPickEncoding => "未命名页请先「另存为」取得路径，再选择保存编码", "Use “Save As…” to give this untitled tab a path before choosing a save encoding" },
    { StUntitledReopenEncoding => "未命名页没有可重新打开的文件，请先保存", "This untitled tab has no file to reopen; save it first" },
    { ReopenEncodingConfirmPrefix => "放弃「", "Discard unsaved changes in “" },
    { ReopenEncodingConfirmMiddle => "」的未保存更改，并按 ", "” and reopen with " },
    { ReopenEncodingConfirmSuffix => " 重新打开？", "?" },
    { StEolAlready => "行尾已是 ", "Line ending is already " },
    { StEolConverted => "已转换为 ", "Converted to " },
    { StCancelledAutoClose => "保存后又有新改动，已取消自动关闭", "New edits arrived after saving; auto-close was cancelled" },
    { StRecentMissing => "文件不存在或已被移动：", "File does not exist or was moved: " },
    { StRecentsCleared => "已清空最近文件记录", "Recent files cleared" },
    // P310（路线图 A6）：查找命中 ↔ 书签联动的状态提示。带计数的那两条
    // 刻意把数字留在句尾（与 StFifTruncatedPrefix 同形，两种语言语序都通）
    { StHitsMarkedPrefix => "命中行已标为书签，新增", "Hit lines bookmarked, added" },
    { StHitsAlreadyMarked => "命中行已在书签里", "The hit lines are already bookmarked" },
    { StHitsCopiedPrefix => "已复制命中行，共", "Hit lines copied, total" },
    { StNoFindHits => "当前没有查找命中（先按 Ctrl+F 搜一次）", "No current find hits (search with Ctrl+F first)" },
    // P402：全部保存的三句「没开始/没东西可存」回声（汇总那一条走 fmt_save_all）
    { StSaveAllNothing => "没有需要保存的标签页", "Nothing to save" },
    { StSaveAllUnnamedOnly => "未保存的页都还没有文件名，请先用「另存为」给它们路径", "Every unsaved tab is untitled; use Save As to give it a path first" },
    { StSaveAllBusy => "正在保存，请稍候再试", "A save is already in progress; try again in a moment" },
    // 第 401 轮：按分隔符对齐的两种「没动」回声。成功那一侧不出声——正文自己说话，
    // 而且 apply_edit 的 changed 分支会清空普通提示（同其他编辑动作）。
    { StAlignNoDelimiter => "没找到可对齐的分隔符（竖线、等号或冒号，且至少两行）", "No alignable delimiter found (pipe, equals or colon, in at least two lines)" },
    { StAlignAlready => "已经是对齐的形状，没有改动", "Already aligned; nothing changed" },
    // 第 403 轮：转 Markdown 表格的两种「没动」回声
    { StMdTableNoDelimiter => "没找到可分列的分隔符（制表符、竖线、逗号或分号，且至少两行）", "No column delimiter found (tab, pipe, comma or semicolon, in at least two lines)" },
    { StMdTableAlready => "已经是 Markdown 表格，没有改动", "Already a Markdown table; nothing changed" },
    { StMdTableNotTable => "选中的不是 Markdown 表格（第二行该是竖线加短横的分隔行）", "The selection is not a Markdown table (its second line should be the pipe-and-dash delimiter row)" },
    { StFullscreenOn => "已进入全屏（F11 退出；全屏期间不记忆窗口几何）", "Entered full screen (F11 to exit; window geometry is not remembered while full screen)" },
    { StFullscreenOff => "已退出全屏", "Exited full screen" },
    { StAlwaysOnTopOn => "窗口已置顶（F9 取消）", "Window pinned on top (F9 to cancel)" },
    { StAlwaysOnTopOff => "已取消置顶", "Always-on-top disabled" },
    { StRegexModeHint => "正则模式：替换支持 $1/${1} 组引用，^$ 逐行锚定用 (?m)", "Regex mode: $1/${1} group references in replacements; use (?m) for line anchors" },
    { StRegexReplacing => "正则替换中…（后台）", "Replacing with regex… (background)" },
    { StReplaced => "已替换 ", "Replaced " },
    { StRegexReplaceFailed => "正则替换失败：", "Regex replace failed: " },
    { StRegexReplaceStale => "正则替换失败：这一页在后台计算期间又变了（或已被关掉），结果未应用", "Regex replace failed: this page changed (or was closed) while the background pass was running, result not applied" },
    { StMonitorOn => "已开启文件监视：磁盘变化时自动重载（干净页）并跟随文末（F8 关闭）", "File monitoring on: external changes reload clean pages and follow the end of file (F8 to turn off)" },
    { StUntitledMonitor => "未命名页没有可监视的文件，请先保存", "This untitled tab has no file to watch; save it first" },
    { StMonitorOff => "已关闭文件监视", "File monitoring off" },
    { StColumnEditorWrapOff => "自动换行开启时不可用列编辑器（先关闭折行）", "The column editor is unavailable while word wrap is on (turn wrap off first)" },
    { StColumnEditorNeedBlock => "先建立列块选区（Alt+Shift 拖拽，竖直拖出零宽插入列亦可）", "Create a column block first (drag with Alt+Shift; a zero-width vertical drag works too)" },
    { StDocReadOnlyLocked => "文档已锁定只读（Ctrl+R 解除）", "Document is locked read-only (Ctrl+R to unlock)" },
    { StMemoryGuard => "内存保护：合计内容超过上限，请先关闭部分大文档再打开", "Memory guard: total content exceeds the limit; close some large documents first" },
    { StInvalidHotkey => " 不是有效的热键组合", " is not a valid shortcut" },
    { StHotkeyRebound => " 已绑定 ", " is now bound to " },
    { StHotkeyCapturePromptPrefix => "为「", "Press a new shortcut for “" },
    { StHotkeyCapturePromptSuffix => "」按下新组合键（Esc 取消）", "” (Esc to cancel)" },
    { StHotkeyConflictPrefix => "「", "“" },
    { StHotkeyConflictMiddle => "」已被「", "” is already used by “" },
    { StHotkeyConflictSuffix => "」占用，换一个组合再试（Esc 取消）", "”. Try another combination (Esc to cancel)" },
    { StBusyRetry => "加载/保存进行中，请稍后再重命名", "Loading or saving in progress; try renaming again later" },
    { StRenameInvalid => "名称不能为空或含 \\/:*?\"<>| 等字符", "The name cannot be empty or contain \\/:*?\"<>|" },
    { StRenameExists => "重命名失败：目标已存在「", "Rename failed: the target already exists: " },
    { StRenamed => "已重命名：", "Renamed to " },
    { StRenameFailed => "重命名失败：", "Rename failed: " },
    { StExternalPaused => "检测到外部修改，已暂停保存：请先在提示条选择「重新加载」或「忽略」", "External change detected; saving is paused — choose “Reload” or “Ignore” in the banner first" },
    { StFontMissing => "配置的字体「", "Configured font “" },
    { StFontMissingSuffix => "」未安装，本次启动回退默认等宽", "” is not installed; falling back to the default monospace for this session" },
    { StSyntaxAnalyzingMiddle => "%（后台）", "% (background)" },
    { StBackupSimpleShort => "保存时备份：同目录 name.bak 覆盖式", "Backup on save: name.bak in the same folder (overwrite)" },
    { StBackupTimestampedShort => "保存时备份：name.bak/ 目录按时间戳留存", "Backup on save: timestamped copies under name.bak/" },
    { StBackupOffShort => "保存时备份：已关闭", "Backup on save: off" },
    { StEolAlreadyMiddle => "行尾已是 ", "Line ending is already " },
    { StInsertedStampPrefix => "已插入 ", "Inserted " },
    { StColumnEditorPadCapPrefix => "补零宽度上限 ", "Zero-pad width is limited to " },
    { StColumnEditorPadCapSuffix => " 位", " digits" },

    // ---- 编辑器动作拒绝原因（editor 层返回类型化错误，此处取文案） ----
    { EmCursorNotOnWord => "光标不在词上（Ctrl+M 需要词或选区）", "The cursor is not on a word (Ctrl+M needs a word or a selection)" },
    { EmExtraCursorCapPrefix => "附加光标数量已达上限（", "Extra cursor limit reached (" },
    { EmExtraCursorCapSuffix => "）", ")" },
    { EmNoMoreMatch => "没有更多匹配", "No more matches" },
    { EmNoSelection => "请先选中要处理的文本", "Select some text first" },
    { EmBase64DecodeInvalid => "Base64 解码失败：选区不是有效的 Base64 文本", "Base64 decode failed: the selection is not valid Base64" },
    { EmBase64DecodeNotUtf8 => "Base64 解码结果不是有效的 UTF-8 文本", "Base64 decode produced invalid UTF-8" },
    { EmUrlDecodeInvalid => "URL 解码失败：选区含有无效的百分号转义", "URL decode failed: the selection contains an invalid percent escape" },

    // ---- 过大文档的守卫提示（占位 `{}` 由代码填数字） ----
    { StTooLargeJsonPrefix => "文档过大（", "Document too large (" },
    { StTooLargeJsonMiddle => " 字符），暂不支持格式化（上限 ", " characters); formatting is unavailable (limit " },
    { StTooLargeJsonSuffix => "）", ")" },
    { StTooLargeEolPrefix => "文档过大（", "Document too large (" },
    { StTooLargeEolMiddle => " 字符），暂不支持行尾转换（上限 ", " characters); line-ending conversion is unavailable (limit " },
    { StTooLargeEolSuffix => "）", ")" },
    { StTooLargeRegexPrefix => "文档过大（", "Document too large (" },
    { StTooLargeRegexMiddle => " 字符），正则替换暂不支持（上限 ", " characters); regex replace is unavailable (limit " },
    { StTooLargeRegexSuffix => "）；可改用字面模式", "); try literal mode instead" },
    { StTooLargeWordPrefix => "文档过大（", "Document too large (" },
    { StTooLargeWordMiddle => " 字符），整词替换暂不支持（上限 ", " characters); whole-word replace is unavailable (limit " },
    { StTooLargeWordSuffix => "）；可关闭整词后重试", "); turn whole-word off and retry" },
    { StFifTruncatedPrefix => "在文件中查找：已达封顶截断，结果不完整（", "Find in Files: result cap reached, list is incomplete (" },
    { StFifTruncatedMiddle => " 个文件 / ", " file(s) / " },
    { StFifTruncatedSuffix => " 处）", " hit(s))" },
    { StTabFontSizePrefix => "本页字号 ", "This tab's font size " },
    { StTabFontSizeMiddle => "（全局默认 ", " (global default " },
    { StTabFontSizeSuffix => "；查看菜单可重置）", "; use the View menu to reset)" },
    { StColumnEditorRowsPrefix => "列块行数 ", "The block has " },
    { StColumnEditorRowsMiddle => " 超过列编辑器上限 ", " rows, over the column editor limit " },
    { StHeartbeatThreadGone => "心跳线程意外终止：", "The heartbeat thread terminated unexpectedly: " },
    { StFileTypesAll => "所有文件", "All files" },
    { StWindowsOnly => "仅支持 Windows", "Windows only" },
    { StAutosaveThreadGone => "自动保存线程意外终止", "The autosave thread terminated unexpectedly" },
    { StBackupSkipLarge => "文件超过 64MB，按策略跳过备份", "File exceeds 64MB; backup skipped by policy" },
    { StBackupDone => "已备份旧版 → ", "Previous version backed up to " },
    { StBackupFailed => "备份失败（继续保存）：", "Backup failed (saving continues): " },
    { StHistoryFailed => "文件历史未保留（保存继续）：", "File history was not kept (save continues): " },
    { HkFileHistory => "文件历史…", "File History…" },
    { HkFileRestorePrevious => "恢复上一版本…", "Restore Previous Version…" },
    { RowFileHistory => "保留保存前的历史版本", "Keep previous versions on save" },
    { RowFileHistoryDesc => "显式保存覆盖已有文件前，把旧版留在本机实例数据目录，供软件内恢复。每文件最多 20 个、全部 256 MiB；关闭后停止新增，已有历史用「清空全部历史」删除。独立窗口不记录。", "Before an explicit save overwrites a file, keep the previous version in the local instance data folder for in-app recovery. Up to 20 versions per file and 256 MiB total. Turning this off stops new captures; existing history is removed only by Clear All History. Isolated windows keep none." },
    { RowFileHistoryClearDesc => "删除实例数据目录中保存的全部历史版本，不会改动任何当前文件。关闭上方开关不会删除已有历史。", "Delete every saved history version in the instance data folder. Current files are not changed. Turning the switch above off does not delete existing history." },
    { ButtonClearHistory => "清空全部历史", "Clear All History" },
    { HistoryPanelEmpty => "还没有历史版本", "No previous versions yet" },
    { HistoryRestoreEntry => "恢复历史版本：", "Restore version: " },
    { HistoryPreviewEntry => "只读查看副本：", "View read-only copy: " },
    { HistoryPreviewTabPrefix => "历史版本：", "History: " },
    { HistoryPreviewLocked => "历史副本保持只读；可用「另存为」带走，或关闭此标签。", "History copies stay read-only; use Save As to save a file, or close this tab." },
    { HistoryPreviewOpened => "已打开只读历史副本（不会进入会话快照，也不会自动保存）。", "Opened a read-only history copy (not saved in the session and never auto-saved)." },
    { HistoryClearFileEntry => "清空此文件的历史…", "Clear history for this file…" },
    { HistoryConfirmTitle => "恢复历史版本", "Restore previous version" },
    { HistoryConfirmTimePrefix => "将恢复到 ", "Restore the version from " },
    { HistoryConfirmTimeSuffix => " 的版本。", "." },
    { HistoryConfirmUndo => "不会立即写盘；可用 Ctrl+Z 撤回，当前内容会保留在撤销记录中。", "Nothing is written to disk. Press Ctrl+Z to undo; your current content stays in undo history." },
    { HistoryRestoreNoPath => "当前页没有磁盘路径，无法使用文件历史。", "This tab has no disk path, so it has no file history." },
    { HistoryRestoreReadOnly => "只读页不能恢复历史版本，请先关闭只读锁定。", "A read-only tab cannot restore a previous version; turn off the read-only lock first." },
    { HistoryUnavailable => "当前窗口不提供文件历史。", "File history is not available in this window." },
    { HistoryNoVersions => "还没有可用的历史版本。", "There are no previous versions to restore." },
    { HistoryBusy => "当前正忙，请稍后再试。", "The editor is busy; try again in a moment." },
    { HistoryRestoreWorking => "正在读取历史版本…", "Reading the previous version…" },
    { HistoryRestoreSuccess => "已恢复历史版本（尚未写盘）；Ctrl+Z 可撤回。", "Previous version restored (not yet written to disk); press Ctrl+Z to undo." },
    { HistoryRestoreSame => "当前内容与该历史版本相同，无需恢复。", "The current content already matches that version." },
    { HistoryRestoreStale => "页面已切换或内容已变化，恢复已取消。", "The tab changed while restoring; nothing was replaced." },
    { HistoryRestoreFailedPrefix => "恢复历史版本失败：", "Could not restore the previous version: " },
    { HistoryRestoreCancelled => "已取消恢复历史版本。", "Restoring the previous version was cancelled." },
    { HistoryRestoreNotText => "该历史版本无法按文本解码。", "That version cannot be decoded as text." },
    { HistoryClearTitle => "清空文件历史", "Clear file history" },
    { HistoryClearThisPrompt => "清空当前文件保留的全部历史版本？此操作不可撤销，但不会改动磁盘上的当前文件。", "Clear every saved version kept for this file? This cannot be undone and does not change the file on disk." },
    { HistoryClearAllPrompt => "清空所有文件的全部历史版本？此操作不可撤销，但不会改动任何当前文件。", "Clear every saved version for all files? This cannot be undone and does not change any file on disk." },
    { HistoryClearWorking => "正在清空历史版本…", "Clearing file history…" },
    { HistoryClearDonePrefix => "已清空 ", "Cleared " },
    { HistoryClearDoneSuffix => " 个历史版本。", " history version(s)." },
    { HistoryClearFailedPrefix => "清空历史版本失败：", "Could not clear file history: " },
    { HistoryClearNothing => "没有历史版本可清空。", "There was no file history to clear." },
    { StSettingsSaveFailed => "设置保存失败（本次改动不会记住）：", "Failed to save settings (this change will not be remembered): " },
    { StSessionManifestBroken => "上次会话的清单读不出来，原文已留档：", "The last session's manifest could not be read; the original was kept aside: " },
    // P383：〔丢弃〕部分失败时的后缀（数字在前，语言无关）
    { StDiscardLeftSuffix => " 个快照文件没能删掉，被丢弃的内容可能仍留在磁盘上", " snapshot file(s) could not be deleted; the discarded content may still be on disk" },
    { StSettingsUnreadable => "配置文件读不出来，本次启动按默认值，原文见：", "The config file could not be read; this session uses defaults. Original at: " },
    { StPasteStaleTab => "粘贴已取消：剪贴板回来之前那一页已不在眼前（内容仍在剪贴板，可再粘一次）", "Paste cancelled: that tab was no longer in view when the clipboard arrived (the text is still on the clipboard)" },
    { StLoadThreadCrashed => "加载线程崩溃：", "Load thread crashed: " },
    { StLoadStreamEnded => "加载流意外终止（未收到完成事件）", "The load stream ended unexpectedly (no completion event)" },
    { StUnknownReason => "未知原因", "unknown reason" },
    { NoticeEncodeSubstituted => "部分字符无法用目标编码表示，已按 &#编号; 形式写入", "Some characters cannot be represented in the target encoding; they were written as &#number;" },
    { NoticeBomLost => "已按 UTF-8（无 BOM）保存：原文件的 BOM 已丢失", "Saved as UTF-8 (no BOM): the original file's BOM was lost" },
    { NoticeTranscoded => "已从 ", "Transcoded from " },
    { NoticeTranscodedMiddle => " 转码为 ", " to " },
    { NoticeTranscodedSuffix => " 落盘（转码不可逆）", " (the conversion is irreversible)" },
    { ErrRead => "无法读取文件", "Cannot read file" },
    { ErrWrite => "无法写入文件", "Cannot write file" },
    { ErrChangedOnDisk => "文件已被其他程序修改，保存已取消；请重新加载或另存", "The file was changed by another program; save was cancelled. Reload it or save under a new name" },
    { ErrBinaryDetected => "疑似二进制文件（含 NUL 字节或替换符占比过高），已拒绝打开以保护原文件", "looks like a binary file (NUL bytes or too many replacement characters); opening was refused to protect the original" },
    { ErrCancelled => "加载已取消", "Loading canceled" },
    { RecentReopenPrefix => "恢复上次关闭的文件（", "Reopen last closed file (" },
    { RecentReopenSuffix => "）", ")" },
    { ExternalModifiedFilesPrefix => "」已被外部修改（共 ", "” changed on disk (" },
    { ExternalModifiedFilesSuffix => " 个文件），是否重新加载？", " files). Reload it?" },
    { ExternalModifiedOneSuffix => "」已被外部修改，是否重新加载？", "” changed on disk. Reload it?" },
    { AlsoOpenInNewWindow => "同时在新窗口打开", "Also open in a new window" },
    { FindInFilesMode => "在文件中查找", "Find in Files" },
    { TabIndexDirtyPrefix => "第 ", "Tab " },
    { TabIndexDirtyMiddle => " 个标签页有未保存的更改", " has unsaved changes" },
    { BatchCloseConfirmPrefix => "要关闭的 ", "Of the " },
    { BatchCloseConfirmMiddle => " 个标签页中 ", " tab(s) to close, " },
    { BatchCloseConfirmMiddle2 => " 个有未保存的更改，全部放弃并关闭？", " of them with unsaved changes. Discard all and close?" },
    { TooManyTabsMiddle => " 个文件）", " files)" },
    { NoSearchResultsTitle => "（无匹配）", "(no matches)" },
    { FifNoResultsTitle => "（无匹配结果）", "(no matches)" },
    { FifScanProgressPrefix => "（已扫 ", "(scanned " },
    { FifScanProgressMiddle => " 个文件）", " files)" },
    { AllMatchesTitle => "全部匹配", "All Matches" },
    { UndoLabel => "撤销", "Undo" },
    { RedoLabel => "重做", "Redo" },

    // ---- 编码 / 行尾弹出菜单 ----
    { SaveAsEncodingPrefix => "以 ", "Save as " },
    { SaveAsEncodingSuffix => " 保存", "" },
    { ConvertEolPrefix => "转换为 ", "Convert to " },
    { ConvertEolCrLfSuffix => "（Windows）", " (Windows)" },
    { ConvertEolLfSuffix => "（Unix）", " (Unix)" },
    { StCopyPathUntitled => "未命名页没有路径可复制（先保存）", "This untitled tab has no path to copy (save it first)" },
    { ListSeparator => "，", ", " },

    // ---- 名称输入框 / 占位符 ----
    { RenamePlaceholder => "新名称", "New name" },
    { GotoPlaceholder => "行号[:列号]", "Line[:col]" },
    { PalettePlaceholder => "输入命令或标签名…", "Type a command or tab name…" },
    { FindQueryPlaceholder => "查找内容", "Find" },
    { ReplaceQueryPlaceholder => "替换为", "Replace with" },
    { FindCaseSensitive => "区分大小写", "Match case" },
    { FindRegexMode => ".* 正则", ".* Regex" },
    { FindWholeWord => "整词", "Whole word" },
    { FindInFilesExit => "退出目录查找", "Exit Find in Files" },
    { FindSearching => "查找中…", "Searching…" },
    { FindAllShownPrefix => "已显示前 ", "Showing the first " },
    { FindAllShownSuffix => " 条——请细化关键词", " — narrow the search to see more" },
    { FindAllShownTotalMiddle => " 条（共 ", " of " },
    { FindAllShownTotalSuffix => " 处）——请细化关键词", " matches — narrow the search to see more" },
    { ScanProgressPrefix => "目录扫描中…（已扫 ", "Scanning folder… (" },
    { ScanProgressSuffix => " 个文件）", " files scanned)" },
    { DirNoMatch => "目录中无匹配", "No matches in this folder" },
    { FifDirUnnamed => "（当前页未命名：先保存得到所在目录，或「浏览…」选择）", "(current tab is untitled: save it to get a folder, or pick one with “Browse…”)" },

    // ---- 列编辑器对话框 ----
    { CeModeText => "文本", "Text" },
    { CeModeNumber => "序号", "Numbers" },
    { CeStart => "起始", "Start" },
    { CeStep => "步长", "Step" },
    { CeBase => "进制", "Base" },
    { CeBaseDec => "十进制", "Decimal" },
    { CeBaseHex => "十六进制", "Hexadecimal" },
    { CeBaseBin => "二进制", "Binary" },
    { CeBaseOct => "八进制", "Octal" },
    { CePadWidth => "补零宽", "Zero pad" },
    { CeHexUpper => "十六进制字母大写（A-F）", "Uppercase hex digits (A-F)" },
    { CeTextContent => "每行插入的内容（多行 = 循环填充）", "Text inserted into every line (multiple lines cycle)" },
    { CeStartHint => "如 1（整数，可负）", "e.g. 1 (integer, may be negative)" },
    { CeStepHint => "如 1（整数，可负）", "e.g. 1 (integer, may be negative)" },
    { CePadHint => "0 = 不补，上限 32", "0 = no padding, up to 32" },
    { CeTargetBlockPrefix => "目标列块：", "Target block: " },
    { CeTargetBlockSuffix => " 行", " line(s)" },
    { CeNoBlockWarn => "⚠ 当前无列块选区，确认前请先框选", "⚠ No column block selected — make a selection first" },

    // ---- 文档统计卡片（P398） ----
    { StatsTitle => "文档统计", "Document Statistics" },
    { StatsNonBlankLines => "非空行", "Non-blank lines" },
    { StatsChars => "字符数", "Characters" },
    { StatsCharsNoSpace => "字符数（不计空白）", "Characters (no whitespace)" },
    { StatsHan => "汉字", "Han characters" },
    { StatsWords => "单词", "Words" },
    { StatsParagraphs => "段落（空行分隔）", "Paragraphs (blank-line separated)" },
    { StatsSelection => "选区", "Selection" },
    { StatsNoSelection => "（未选中任何文本）", "(nothing selected)" },
    { StatsSelectionLines => "选中行数", "Selected lines" },
    { StatsNote => "统计的是打开这张卡片那一刻的内容；空格与行界按编辑器口径处理。",
      "Counts reflect the moment this card opened; spaces and line breaks follow the editor's model." },
    { ButtonClose => "关闭", "Close" },

    // ---- 热键动作描述（设置页快捷键页 / 命令面板） ----
    { HkOpen => "打开文件", "Open a file" },
    { HkSave => "保存", "Save" },
    { HkSaveAll => "全部保存（所有置脏的命名页；未命名页请用另存为）", "Save every dirty named tab (untitled tabs need Save As)" },
    { HkShowHelp => "打开使用手册", "Open the user manual" },
    { HkSelectAll => "全选", "Select all" },
    { HkFind => "查找/替换栏", "Find/replace bar" },
    { HkGoto => "跳转到行", "Go to line" },
    { HkUndo => "撤销", "Undo" },
    { HkRedo => "重做（Ctrl+Y 或主流的 Ctrl+Shift+Z）", "Redo (Ctrl+Y, or Ctrl+Shift+Z in most editors)" },
    { HkCopy => "复制选区", "Copy the selection" },
    { HkCut => "剪切选区", "Cut the selection" },
    { HkPaste => "粘贴", "Paste" },
    { HkDupLine => "在下方复制当前行", "Duplicate the current line below" },
    { HkDelLine => "删除当前行", "Delete the current line" },
    { HkMoveLineUp => "当前行上移", "Move the current line up" },
    { HkMoveLineDown => "当前行下移", "Move the current line down" },
    { HkToUppercase => "转为大写（选区/全文）", "To upper case (selection or whole file)" },
    { HkToLowercase => "转为小写（选区/全文）", "To lower case (selection or whole file)" },
    { HkTrimTrailing => "去除行尾空白（选区行/全文）", "Trim trailing whitespace (selection lines or whole file)" },
    { HkTrimLeading => "去除行首空白（选区行/全文）", "Trim leading whitespace (selection lines or whole file)" },
    { HkTrimBoth => "去除行首尾空白（选区行/全文）", "Trim whitespace at both ends (selection lines or whole file)" },
    { HkSortLinesAsc => "行升序排序（选区行/全文）", "Sort lines ascending (selection lines or whole file)" },
    { HkSortLinesDesc => "行降序排序（选区行/全文）", "Sort lines descending (selection lines or whole file)" },
    { HkDedupeLines => "去除重复行（选区行/全文）", "Remove duplicate lines (selection lines or whole file)" },
    { HkBookmarkToggle => "切换当前行书签", "Toggle a bookmark on the current line" },
    { HkBookmarkNext => "跳到下一个书签", "Jump to the next bookmark" },
    { HkBookmarkPrev => "跳到上一个书签", "Jump to the previous bookmark" },
    { HkBookmarkClearAll => "清除全部书签", "Clear all bookmarks" },
    // P318（功能队列③）：书签列表面板——标题复用给菜单/面板/命令面板三处
    { HkBookmarkPanel => "书签列表", "Bookmark list" },
    { MenuBookmarkPanel => "书签列表…", "Bookmark List…" },
    { StNoBookmarks => "还没有书签", "No bookmarks yet" },
    { StBookmarkRemoved => "已移除该行的书签", "Removed the bookmark on that line" },
    { StBookmarkNotThere => "那一行已经没有书签", "That line no longer has a bookmark" },
    { StBookmarksMorePrefix => "…另有 ", "... plus " },
    { StBookmarksMoreSuffix => " 条未列出", " more not listed" },
    // P319（功能队列④）：剪贴板历史面板。标题给命令面板与设置热键页共用；
    // 两个单位词拼成条目的「N 行 · M 字节」规模摘要；空态单独一句
    //（复用「无匹配」会把"还没复制过"说成"搜不到"）。
    { HkClipHistory => "剪贴板历史", "Clipboard history" },
    { ClipUnitLines => "行", "lines" },
    { ClipUnitBytes => "字节", "bytes" },
    { ClipHistoryEmpty => "还没有复制过的内容（Ctrl+C 之后再开这个面板）", "Nothing copied yet (copy something first)" },
    { HkCopyMarkedLines => "复制全部标记行", "Copy all bookmarked lines" },
    { HkDelMarkedLines => "删除全部标记行", "Delete all bookmarked lines" },
    { HkJumpBracket => "跳到配对括号", "Jump to the matching bracket" },
    { HkTabsToSpacesLeading => "行首制表符转空格（选区行/全文）", "Leading tabs to spaces (selection lines or whole file)" },
    { HkTabsToSpacesAll => "全部制表符转空格（选区行/全文）", "All tabs to spaces (selection lines or whole file)" },
    { HkSpacesToTabsLeading => "行首空格转制表符（选区行/全文）", "Leading spaces to tabs (selection lines or whole file)" },
    { HkMergeLines => "合并行（触及块合成一行/并入下一行）", "Join lines (the affected block becomes one line, or joins the next)" },
    { HkSplitLine => "拆分行（光标处断行/选区独立成行）", "Split lines (break at the cursor, or make each selection its own line)" },
    { HkDelEmptyLines => "删除空行（选区行/全文）", "Delete empty lines (selection lines or whole file)" },
    { HkDelBlankLines => "删除空白行（含纯空白行）", "Delete blank lines (including whitespace-only ones)" },
    { HkFindAllPanel => "查找全部结果面板", "Find-all results panel" },
    { HkInsertDateTime => "插入日期时间（YYYY-MM-DD HH:MM）", "Insert date and time (YYYY-MM-DD HH:MM)" },
    { HkCopyFilePath => "复制完整路径（当前页）", "Copy the full path (current tab)" },
    { HkCopyFileName => "复制文件名（当前页）", "Copy the file name (current tab)" },
    { HkToggleLineComment => "切换行注释（按语法选 // # -- 等）", "Toggle line comment (// # -- … by syntax)" },
    { HkReopenClosedTab => "恢复上次关闭的标签页", "Reopen the last closed tab" },
    { HkReopenWithEncoding => "按编码重新打开…", "Reopen with Encoding…" },
    { HkNewTab => "新建标签页", "New tab" },
    { HkCloseTab => "关闭当前标签页", "Close the current tab" },
    { HkNextTab => "循环切换标签页", "Cycle to the next tab" },
    { HkFormatJson => "格式化 JSON（仅 JSON 文件）", "Format JSON (JSON files only)" },
    { HkDocStart => "跳到文档首", "Go to the start of the document" },
    { HkDocEnd => "跳到文档尾", "Go to the end of the document" },
    { HkFindNext => "查找下一个", "Find next" },
    { HkFindPrev => "查找上一个", "Find previous" },
    { HkPrevTab => "循环切换标签页（反向）", "Cycle to the previous tab" },
    { HkWordLeft => "跳到上一个词首", "Jump to the previous word" },
    { HkWordRight => "跳到下一个词尾", "Jump to the next word" },
    { HkDelWordLeft => "删除到词首", "Delete to the start of the word" },
    { HkDelWordRight => "删除到词尾", "Delete to the end of the word" },
    { HkReverseLines => "行序反转（选区行/全文）", "Reverse line order (selection lines or whole file)" },
    { HkSortLinesNumericAsc => "按数值升序（行首整数为键，无数字行排末尾）", "Sort by number ascending (leading integer as key; lines without one go last)" },
    { HkSortLinesNumericDesc => "按数值降序（行首整数为键）", "Sort by number descending (leading integer as key)" },
    { HkSortLinesLengthAsc => "按行长升序", "Sort by line length ascending" },
    { HkSortLinesLengthDesc => "按行长降序", "Sort by line length descending" },
    { HkDedupeConsecutiveLines => "去连续重复行（保首次出现）", "Remove consecutive duplicate lines (keep the first)" },
    { HkToTitlecase => "词首大写（选区/全文；数字带 = 扩展转换助记）", "Title case words (selection or whole file; the number row holds the extended conversions)" },
    { HkToggleReadOnly => "切换只读锁定（编辑与撤销拒收）", "Toggle read-only lock (edits and undo are rejected)" },
    { HkOpenContainingFolder => "打开所在文件夹（资源管理器定位当前文件）", "Open the containing folder (reveal the current file)" },
    { HkToggleFullscreen => "切换全屏（全屏期间不记忆窗口几何）", "Toggle full screen (window geometry is not remembered while full screen)" },
    { HkToggleAlwaysOnTop => "切换窗口置顶", "Toggle always-on-top" },
    { HkToolBase64Encode => "Base64 编码（选区）", "Base64 encode (selection)" },
    { HkToolBase64Decode => "Base64 解码（选区）", "Base64 decode (selection)" },
    { HkToolUrlEncode => "URL 编码（选区）", "URL encode (selection)" },
    { HkToolUrlDecode => "URL 解码（选区）", "URL decode (selection)" },
    { HkToolMd5 => "计算 MD5 替换选区", "Replace the selection with its MD5" },
    { HkToolSha256 => "计算 SHA-256 替换选区", "Replace the selection with its SHA-256" },
    { HkToHalfwidth => "全角转半角（选区或全文；空格与缩进不动）", "Full-width to half-width (selection or whole file; spaces and indentation untouched)" },
    { HkToFullwidth => "半角转全角（选区或全文；空格与缩进不动）", "Half-width to full-width (selection or whole file; spaces and indentation untouched)" },
    { HkDocStats => "文档统计（行数／字符／汉字／单词／段落）", "Document statistics (lines, characters, Han characters, words, paragraphs)" },
    { HkCjkSpacing => "中英文之间加空格（选区或全文；幂等，标点与换行两侧不动）", "Add spaces between CJK and Latin (selection or whole file; idempotent, punctuation and line breaks untouched)" },
    { HkCjkPunct => "半角标点转全角（只转左侧紧邻中文的 , . ? ! : ;）", "Convert half-width punctuation to full-width (only , . ? ! : ; whose left neighbour is CJK)" },
    { HkAlignColumns => "按分隔符对齐（竖线/等号/冒号自动识别；选区或全文）", "Align columns by delimiter (auto-detects pipe, equals or colon; selection or whole file)" },
    { HkMdTable => "把选中行转成 Markdown 表格（CSV/TSV/竖线分列；已是表格则不动）", "Turn the selected lines into a Markdown table (CSV/TSV/pipe-separated; left alone if already a table)" },
    // 第 404 轮：显式分隔符对齐三条（自动识别刻意不认逗号/分号/制表符）
    { HkAlignComma => "按逗号对齐（CSV 列；选区或全文）", "Align by comma (CSV columns; selection or whole file)" },
    { HkAlignSemicolon => "按分号对齐（分号分隔的列；选区或全文）", "Align by semicolon (semicolon-separated columns; selection or whole file)" },
    { HkAlignTab => "按制表符对齐（TSV 列；选区或全文）", "Align by tab (TSV columns; selection or whole file)" },
    // 第 404 轮：表格的对齐意图与反向导出
    { HkMdTableCenter => "把选中行转成 Markdown 表格（列居中）", "Turn the selected lines into a Markdown table (centred columns)" },
    { HkMdTableRight => "把选中行转成 Markdown 表格（列右对齐）", "Turn the selected lines into a Markdown table (right-aligned columns)" },
    { HkTableToCsv => "把 Markdown 表格转为 CSV", "Convert a Markdown table to CSV" },
    { HkTableToTsv => "把 Markdown 表格转为 TSV", "Convert a Markdown table to TSV" },
    { HkCommandPalette => "命令面板（模糊搜全部命令）", "Command palette (fuzzy-search every command)" },
    { HkQuickSwitchTab => "快速切换标签页（模糊跳转）", "Quick tab switcher (fuzzy jump)" },
    { HkToggleMonitorFile => "切换当前页文件监视（tail 跟随）", "Toggle file monitoring for the current tab (tail follow)" },
    { HkColumnEditor => "列编辑器（向列块插入序号/文本）", "Column editor (insert numbers or text into a column block)" },
    { HkAddNextMatch => "多光标：添加下一匹配（环形搜索）", "Multi-cursor: add the next match (wraps around)" },
    { HkSplitSelectionByLines => "多光标：选区按行拆分（每行一个光标）", "Multi-cursor: split the selection into one cursor per line" },
    { HkSwitchSyntax => "切换语法高亮（手动指定本页的语言）", "Change syntax highlighting (pick the language for this tab)" },
    { HkToggleBlockComment => "块注释切换（用成对标记包住／解开触及的几行；无默认键，可在设置里赋键）", "Toggle block comment (wrap or unwrap the touched lines in a matching pair; no default key — assign one in Settings)" },
    { HkFindInFiles => "在文件中查找（当前页所在目录，可换目录）", "Find in files (folder of the current tab; can be changed)" },
    { HkMdBold => "Markdown：加粗／取消加粗（包选区）", "Markdown: bold / unbold (wrap the selection)" },
    { HkMdItalic => "Markdown：斜体／取消斜体（包选区）", "Markdown: italic / un-italic (wrap the selection)" },
    { HkMdCode => "Markdown：行内代码／取消（包选区）", "Markdown: inline code / remove it (wrap the selection)" },
    { HkMdStrike => "Markdown：删除线／取消（包选区）", "Markdown: strikethrough / remove it (wrap the selection)" },
    { HkMdLink => "Markdown：把选区变成链接（光标落进目标槽）", "Markdown: turn the selection into a link (caret lands in the target slot)" },
    { HkMdH1 => "Markdown：一级标题／取消", "Markdown: heading 1 / remove" },
    { HkMdH2 => "Markdown：二级标题／取消", "Markdown: heading 2 / remove" },
    { HkMdH3 => "Markdown：三级标题／取消", "Markdown: heading 3 / remove" },
    { HkMdH4 => "Markdown：四级标题／取消", "Markdown: heading 4 / remove" },
    { HkMdH5 => "Markdown：五级标题／取消", "Markdown: heading 5 / remove" },
    { HkMdH6 => "Markdown：六级标题／取消", "Markdown: heading 6 / remove" },
    { HkMdListBullet => "Markdown：无序列表／取消", "Markdown: bullet list / remove" },
    { HkMdListOrdered => "Markdown：有序列表／取消（自动编号）", "Markdown: numbered list / remove (auto-numbered)" },
    { HkMdListTask => "Markdown：任务列表／取消", "Markdown: task list / remove" },
    { HkMdQuote => "Markdown：引用／取消一层", "Markdown: quote / unquote one level" },
    { HkMdToggleTask => "Markdown：切换任务框勾选", "Markdown: toggle task checkboxes" },
    { HkMdCodeBlock => "Markdown：包成代码块／去掉围栏", "Markdown: wrap in a fenced code block / unwrap" },
    { HkMdJumpHeading => "Markdown：跳转到标题…", "Markdown: jump to heading…" },
    { HkMdCodeBlockLang => "Markdown：选择语言包成代码块／改围栏语言…", "Markdown: choose a language for the fenced code block…" },
}

// ---------- 带参数的文案组装 ----------
//
// 约定：一条带参文案 = 「前缀键 + 值 + 后缀键」，两侧顺序在两种语言里恰好
// 都成立（中文用全角括号、英文用半角），故不需要 printf 式的模板引擎。

/// 「{值}{后缀}」——值在前缀型（如 `正则无效：{e}` → 前缀键 + e）。
pub fn fmt_suffix(lang: Lang, key: Key, value: &str) -> String {
    let mut s = String::with_capacity(value.len() + 24);
    s.push_str(key.text(lang));
    s.push_str(value);
    s
}

/// 「{前缀键}{值}{后缀键}」——值夹在中间（如 `没有匹配「{q}」的设置`）。
pub fn fmt_wrapped(lang: Lang, pre: Key, value: &str, post: Key) -> String {
    let mut s =
        String::with_capacity(value.len() + pre.text(lang).len() + post.text(lang).len() + 8);
    s.push_str(pre.text(lang));
    s.push_str(value);
    s.push_str(post.text(lang));
    s
}

/// 当前匹配计数（`第 3/12 处匹配` / `Match 3 of 12`）。
pub fn fmt_match_counter(lang: Lang, index: usize, total: usize) -> String {
    match lang {
        Lang::ZhCn => format!("第 {}/{} 处匹配", index, total),
        Lang::En => format!("Match {index} of {total}"),
    }
}

/// P402：全部保存进行中的那一行（第 index 页，共 total 页）。
///
/// 批量是串行的，长批量里状态栏如果只在结束时出声，用户会以为没反应。
pub fn fmt_save_all_progress(lang: Lang, index: usize, total: usize) -> String {
    match lang {
        Lang::ZhCn => format!("正在保存第 {index}/{total} 个标签页…"),
        Lang::En => format!("Saving tab {index} of {total}…"),
    }
}

/// P402：一次「全部保存」的结果汇总（一句话说完发生过的事）。
///
/// 只把**发生过的事**说出来：没保存的未命名页（它们需要另存为）、被拦下的页
/// （只读／磁盘已变）、失败的页（调用方可传入拼好的各页失败原因）。一页都没动时由调用点另说
/// 「没有需要保存的标签页」——「已保存 0 个」不是同一句话。
pub fn fmt_save_all(
    lang: Lang,
    saved: usize,
    failed: usize,
    refused: usize,
    unnamed: usize,
    last_error: Option<&str>,
    notes: &[String],
) -> String {
    match lang {
        Lang::ZhCn => {
            let mut s = format!("已保存 {saved} 个标签页");
            if unnamed > 0 {
                s.push_str(&format!("；{unnamed} 个未命名页需要另存为"));
            }
            if refused > 0 {
                s.push_str(&format!("；{refused} 个页被拦下（只读或磁盘已变）"));
            }
            if failed > 0 {
                s.push_str(&format!("；{failed} 个失败"));
                if let Some(e) = last_error {
                    s.push_str(&format!("：{e}"));
                }
            }
            for note in notes {
                s.push_str(&format!("；{note}"));
            }
            s
        }
        Lang::En => {
            let mut s = if saved == 1 {
                "Saved 1 tab".to_owned()
            } else {
                format!("Saved {saved} tabs")
            };
            if unnamed == 1 {
                s.push_str("; 1 untitled tab needs Save As");
            } else if unnamed > 1 {
                s.push_str(&format!("; {unnamed} untitled tabs need Save As"));
            }
            if refused == 1 {
                s.push_str("; 1 tab was skipped (read-only or changed on disk)");
            } else if refused > 1 {
                s.push_str(&format!(
                    "; {refused} tabs were skipped (read-only or changed on disk)"
                ));
            }
            if failed == 1 {
                s.push_str("; 1 failed");
            } else if failed > 1 {
                s.push_str(&format!("; {failed} failed"));
            }
            if failed > 0 {
                if let Some(e) = last_error {
                    s.push_str(&format!(": {e}"));
                }
            }
            for note in notes {
                s.push_str(&format!("; {note}"));
            }
            s
        }
    }
}

/// 「全部匹配：N 处」/「N matches」。
pub fn fmt_match_total(lang: Lang, total: usize) -> String {
    match lang {
        Lang::ZhCn => format!("全部匹配：{total} 处"),
        Lang::En => match total {
            1 => "1 match".to_owned(),
            n => format!("{n} matches"),
        },
    }
}

/// P318：书签列表面板标题的计数（与 `fmt_match_total` 同形状，数字不进文案）。
pub fn fmt_bookmark_total(lang: Lang, total: usize) -> String {
    match lang {
        Lang::ZhCn => format!("书签 {total} 处"),
        Lang::En => match total {
            1 => "1 bookmark".to_owned(),
            n => format!("{n} bookmarks"),
        },
    }
}

/// L-19（第 215 轮）：命中数封顶的状态栏明示。
///
/// 措辞刻意说"扫描已停止、列表可能不完整"，而不是"仅显示前 N 条"——
/// 整词过滤后的条数可以远小于上限，那时后者就是假话。宁多报不漏报。
pub fn fmt_hits_capped(lang: Lang, cap: usize) -> String {
    match lang {
        Lang::ZhCn => format!("（已达 {cap} 处扫描上限，列表可能不完整）"),
        Lang::En => format!(" (scan stopped at the {cap}-hit limit; list may be incomplete)"),
    }
}

/// 查找浮层标题右侧的计数（`第 i/total 处` / `i of total`；无命中给总数）。
pub fn fmt_find_counter(lang: Lang, index: Option<usize>, total: usize) -> String {
    match lang {
        Lang::ZhCn => match index {
            Some(i) => format!("第 {}/{} 处", i + 1, total),
            None => format!("{total} 处"),
        },
        Lang::En => match index {
            Some(i) => format!("{} of {total}", i + 1),
            None => format!("{total} matches"),
        },
    }
}

/// 字体挑选列表被单帧行数上限截断时的提示（`…共 N 个命中，请继续输入
/// 关键字缩小范围` / `…N matches in total; keep typing to narrow it down`）。
pub fn fmt_font_picker_more(lang: Lang, total: usize) -> String {
    match lang {
        Lang::ZhCn => format!("…共 {total} 个命中，请继续输入关键字缩小范围"),
        Lang::En => format!("…{total} matches in total; keep typing to narrow it down"),
    }
}

/// 全部替换结果（`已替换 N 处` / `Replaced N`）。
pub fn fmt_replaced(lang: Lang, count: usize) -> String {
    match lang {
        Lang::ZhCn => format!("已替换 {count} 处"),
        Lang::En => match count {
            1 => "Replaced 1 occurrence".to_owned(),
            n => format!("Replaced {n} occurrences"),
        },
    }
}

/// A7：跨标签全部替换的结果摘要。**标签数与处数都要报**——只报处数，用户
/// 无法知道这次动的是当前页还是全部页；两类"没动"各自单列，因为下一步动作
/// 不同（解除只读锁定 / 关掉整词或换字面模式）。
pub fn fmt_replaced_in_tabs(
    lang: Lang,
    tabs: usize,
    total: usize,
    skipped_read_only: usize,
    skipped_unprocessed: usize,
) -> String {
    let (mut s, sep, ro, up): (String, &str, String, String) = match lang {
        Lang::ZhCn => (
            format!("共 {tabs} 个标签替换 {total} 处"),
            "，",
            format!("{skipped_read_only} 个只读标签未改"),
            format!("{skipped_unprocessed} 个标签未处理（本次替换的正文上限、正则运行期报错，或该页在后台期间又被改过）"),
        ),
        Lang::En => (
            match tabs {
                1 => format!("Replaced {total} occurrence(s) in {tabs} tab"),
                n => format!("Replaced {total} occurrence(s) in {n} tabs"),
            },
            "; ",
            format!("{skipped_read_only} read-only tab(s) left untouched"),
            format!("{skipped_unprocessed} tab(s) skipped (per-run text budget, a regex runtime error, or the tab changed while the background pass was running)"),
        ),
    };
    if skipped_read_only > 0 {
        s.push_str(sep);
        s.push_str(&ro);
    }
    if skipped_unprocessed > 0 {
        s.push_str(sep);
        s.push_str(&up);
    }
    s
}

/// 在文件中替换的**预览**摘要（不落盘）：将改 N 个文件的 M 处，另报跳过/失败
/// 文件数。只算不改；落盘走确认后的「全部替换」，逐文件备份（见设计 §8）。
pub fn fmt_fif_replace_preview(
    lang: Lang,
    files: usize,
    replacements: usize,
    skipped: usize,
    failed: usize,
) -> String {
    let mut s = match lang {
        Lang::ZhCn => format!("将替换 {files} 个文件的 {replacements} 处"),
        Lang::En => match files {
            1 => format!("Will replace {replacements} occurrence(s) in {files} file"),
            n => format!("Will replace {replacements} occurrence(s) in {n} files"),
        },
    };
    if skipped > 0 {
        let extra = match lang {
            Lang::ZhCn => format!("，跳过 {skipped} 个文件"),
            Lang::En => format!(", {skipped} file(s) skipped"),
        };
        s.push_str(&extra);
    }
    if failed > 0 {
        let extra = match lang {
            Lang::ZhCn => format!("，{failed} 个文件替换失败"),
            Lang::En => format!(", {failed} file(s) failed"),
        };
        s.push_str(&extra);
    }
    s
}

/// 在文件中替换的**落盘**摘要：已改 N 个文件的 M 处，另报跳过/失败文件数。
/// 与预览摘要分开写：一个是承诺，一个是已经发生的事，措辞不能共用。
pub fn fmt_fif_replace_applied(
    lang: Lang,
    files: usize,
    replacements: usize,
    skipped: usize,
    failed: usize,
) -> String {
    let mut s = match lang {
        Lang::ZhCn => format!("已替换 {files} 个文件的 {replacements} 处（逐文件备份 .bak）"),
        Lang::En => match files {
            1 => format!("Replaced {replacements} occurrence(s) in {files} file (.bak per file)"),
            n => format!("Replaced {replacements} occurrence(s) in {n} files (.bak per file)"),
        },
    };
    if skipped > 0 {
        let extra = match lang {
            Lang::ZhCn => format!("，跳过 {skipped} 个文件"),
            Lang::En => format!(", {skipped} file(s) skipped"),
        };
        s.push_str(&extra);
    }
    if failed > 0 {
        let extra = match lang {
            Lang::ZhCn => format!("，失败 {failed} 个文件"),
            Lang::En => format!(", {failed} file(s) failed"),
        };
        s.push_str(&extra);
    }
    s
}

/// 落盘失败文件清单：「失败：a.txt、b.txt（共 N 个）」。只列前几条
/// （调用侧封顶），其余用总数交代——失败本来就少，全列会把面板撑爆。
pub fn fmt_fif_replace_failed(lang: Lang, names: &[String], total: usize) -> String {
    let sep = match lang {
        Lang::ZhCn => "、",
        Lang::En => ", ",
    };
    let mut s = match lang {
        Lang::ZhCn => format!("失败：{}", names.join(sep)),
        Lang::En => format!("Failed: {}", names.join(sep)),
    };
    if total > names.len() {
        s.push_str(&match lang {
            Lang::ZhCn => format!("（共 {total} 个）"),
            Lang::En => format!(" ({total} total)"),
        });
    }
    s
}

/// 在文件中查找的扫描摘要（`在文件中查找：N 个文件 M 处`）。
pub fn fmt_fif_summary(lang: Lang, files: usize, hits: usize) -> String {
    match lang {
        Lang::ZhCn => format!(
            "{}{} 个文件共 {} 处",
            Key::FindFilesSummary.text(lang),
            files,
            hits
        ),
        Lang::En => format!(
            "{}{} file(s), {} hit(s)",
            Key::FindFilesSummary.text(lang),
            files,
            hits
        ),
    }
}

/// 结果面板标题（`在文件中查找：N 个文件 M 处` + 可选封顶后缀）。
pub fn fmt_fif_panel_title(lang: Lang, files: usize, hits: usize, truncated: bool) -> String {
    let mut s = match lang {
        Lang::ZhCn => format!("在文件中查找：{files} 个文件 {hits} 处"),
        Lang::En => format!("Find in Files: {files} file(s), {hits} hit(s)"),
    };
    if truncated {
        s.push_str(Key::FifReachedCapSuffix.text(lang));
    }
    s
}

/// 「N 个文件匹配失败」的状态行短句（N-15：正则运行期错误不得静默成零命中）。
pub fn fmt_fif_failed(lang: Lang, failed: usize) -> String {
    match lang {
        Lang::ZhCn => format!("在文件中查找：{failed} 个文件匹配失败，结果不完整"),
        Lang::En => {
            format!("Find in Files: {failed} file(s) failed to match; results are incomplete")
        }
    }
}

/// 结果面板里的单个文件头（`relative/path  （3 处）`）。
pub fn fmt_file_hits(lang: Lang, rel: &str, hits: usize) -> String {
    format!(
        "{}  {}{}{}",
        rel,
        Key::FindFileHitsPrefix.text(lang),
        hits,
        Key::FindFileHitsSuffix.text(lang)
    )
}

/// 命中的中文计数后缀（` 处匹配` / ` matches`）。
pub fn match_counter_suffix(lang: Lang) -> &'static str {
    Key::StMatchCounter.text(lang)
}

/// 会话恢复摘要的一页（`N 页未能恢复原内容` / `N page(s) could not be restored`）。
pub fn fmt_restore_note(lang: Lang, count: usize, dropped: bool) -> String {
    match lang {
        Lang::ZhCn => format!(
            "{count} 页{}",
            if dropped {
                "超出内存护栏未恢复"
            } else {
                "未能恢复原内容"
            }
        ),
        Lang::En => format!(
            "{count} page(s) {}",
            if dropped {
                "exceeded the memory guard and were not restored"
            } else {
                "could not be restored"
            }
        ),
    }
}

/// 会话恢复摘要的待载入页一项（`N 页超出内存护栏，已保留为待载入（未保存）`）。
pub fn fmt_restore_deferred_note(lang: Lang, count: usize) -> String {
    format!("{count}{}", Key::StSessionRestoreDeferredSuffix.text(lang))
}

/// 字节数格式化为 MiB 读数（一位小数；只用于阈值说明，不参与判定）。
pub fn fmt_size_mib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

/// 待载入页预算不足的提示：约需多少、其它页已占多少、上限多少。
pub fn fmt_deferred_over_budget(
    lang: Lang,
    estimate_bytes: u64,
    used_bytes: u64,
    cap_bytes: u64,
) -> String {
    let need = fmt_size_mib(estimate_bytes);
    let used = fmt_size_mib(used_bytes);
    let cap = fmt_size_mib(cap_bytes);
    match lang {
        Lang::ZhCn => format!(
            "此页尚未载入：约需 {need} MB，其它页已占用 {used} MB，超过 {cap} MB 的内存保护上限。请先关闭部分文档页，再重试载入。"
        ),
        Lang::En => format!(
            "This page is not loaded yet: it needs about {need} MB while other tabs already use {used} MB, above the {cap} MB memory guard. Close some document tabs, then retry loading."
        ),
    }
}

/// 单页本身就超过内存保护上限的提示（唯一需要用户明确确认的例外）。
pub fn fmt_deferred_single_over(lang: Lang, estimate_bytes: u64, cap_bytes: u64) -> String {
    let need = fmt_size_mib(estimate_bytes);
    let cap = fmt_size_mib(cap_bytes);
    match lang {
        Lang::ZhCn => format!(
            "此页约 {need} MB，单页就超过 {cap} MB 的内存保护上限。继续载入会暂时超出保护；只有你明确选择“仍然载入”才会载入。"
        ),
        Lang::En => format!(
            "This page is about {need} MB, exceeding the {cap} MB memory guard on its own. Loading it will temporarily exceed the guard; choose Load anyway only if you accept that."
        ),
    }
}

/// 待载入页快照读取失败/缺失。
pub fn fmt_deferred_read_failed(lang: Lang) -> String {
    match lang {
        Lang::ZhCn => "此页的快照读取失败或文件缺失，仍未载入。可以重试；若确定不再需要，可确认丢弃此页。".to_owned(),
        Lang::En => "This page could not be loaded because its snapshot is unreadable or missing. Retry, or discard the page if you no longer need it.".to_owned(),
    }
}

/// 丢弃待载入页的二次确认文案。
pub fn fmt_deferred_discard_confirm(lang: Lang) -> String {
    match lang {
        Lang::ZhCn => "将丢弃此页尚未保存且尚未载入的内容，丢弃后不可恢复。确认丢弃？".to_owned(),
        Lang::En => "This will discard the unsaved content of this page, which has not been loaded, and it cannot be recovered. Discard it?".to_owned(),
    }
}

/// 关窗确认里对待载入页的补充警告（保存并关闭无法保存它们）。
pub fn fmt_deferred_close_warn(lang: Lang, count: usize) -> String {
    match lang {
        Lang::ZhCn => format!(
            "另有 {count} 页尚未载入的未保存内容；关闭窗口前需先载入或明确丢弃这些页。"
        ),
        Lang::En => format!(
            "{count} more unsaved page(s) are not loaded yet; load or explicitly discard them before closing the window."
        ),
    }
}

/// 关闭单个待载入页的确认文案（无法保存，只能丢弃或取消）。
pub fn fmt_deferred_tab_close_warn(lang: Lang, index_one_based: usize) -> String {
    match lang {
        Lang::ZhCn => format!(
            "第 {index_one_based} 页尚未载入；关闭将丢弃它的未保存内容，且无法先保存。确认放弃并关闭？"
        ),
        Lang::En => format!(
            "Tab {index_one_based} is not loaded; closing it discards its unsaved content, which cannot be saved first. Discard and close?"
        ),
    }
}
/// 全部保存时对待载入页的补充说明（不把跳过报成保存成功）。
pub fn fmt_deferred_save_all_note(lang: Lang, count: usize) -> String {
    match lang {
        Lang::ZhCn => format!("另有 {count} 页尚未载入的未保存内容未能保存；请先载入这些页"),
        Lang::En => format!(
            "{count} unsaved page(s) are not loaded yet and were not saved; load them first"
        ),
    }
}
/// 「N 字符」选区计数（`选 N 字符` / `Sel N chars`）。
pub fn fmt_selection(lang: Lang, chars: usize) -> String {
    match lang {
        Lang::ZhCn => format!("选 {chars} 字符"),
        Lang::En => format!("Sel {chars} chars"),
    }
}

/// 「未命名N」默认标签名。**文件名不进 i18n 文案表**，故单独在此给两种
/// 语言的前缀；带扩展名的变体由 app 层拼接（`未命名1.txt` / `Untitled1.txt`）。
pub fn untitled_prefix(lang: Lang) -> &'static str {
    match lang {
        Lang::ZhCn => "未命名",
        Lang::En => "Untitled",
    }
}

/// `N 页…` 会话恢复里的「N 页」量词（供 app 层复用）。
pub fn fmt_page_count(lang: Lang, count: usize) -> String {
    match lang {
        Lang::ZhCn => format!("{count} 页"),
        Lang::En => format!("{count} page(s)"),
    }
}

/// `core::CoreError` 的本地化文案（core 是纯逻辑层，错误类型本身不带
/// 语言；展示侧在此按当前语言组装）。
pub fn fmt_core_error(lang: Lang, err: &crate::CoreError) -> String {
    match err {
        crate::CoreError::Read { path, source } => match lang {
            Lang::ZhCn => format!("无法读取文件 {}: {source}", path.display()),
            Lang::En => format!("Cannot read file {}: {source}", path.display()),
        },
        crate::CoreError::Write { path, source } => match lang {
            Lang::ZhCn => format!("无法写入文件 {}: {source}", path.display()),
            Lang::En => format!("Cannot write file {}: {source}", path.display()),
        },
        crate::CoreError::ChangedOnDisk { path } => {
            format!("{}: {}", Key::ErrChangedOnDisk.text(lang), path.display())
        }
        crate::CoreError::BinaryDetected { path } => match lang {
            Lang::ZhCn => format!(
                "{} 疑似二进制文件（含 NUL 字节或替换符占比过高），已拒绝打开以保护原文件",
                path.display()
            ),
            Lang::En => format!(
                "{} looks like a binary file (NUL bytes or too many replacement characters); opening was refused to protect the original",
                path.display()
            ),
        },
        crate::CoreError::Cancelled => Key::ErrCancelled.text(lang).to_owned(),
    }
}

/// 语言下拉框的一个条目。
///
/// `iced` 的 `pick_list` 要求选项实现 `ToString`（下拉框直接用它的
/// `Display` 画每一行），而语言名本身要按当前界面语言决定显示方式——
/// 故用这个「值 + 当前界面语言」的小包装承载上下文。
///
/// **判等只看 [`LangOption::lang`]**（`ui` 是渲染上下文，不参与身份）：
/// 否则切语言后 `pick_list` 会认为「选中项不再在选项列表里」而把选中态
/// 显示成占位符。
#[derive(Debug, Clone, Copy, Eq)]
pub struct LangOption {
    /// 该条目代表的语言。
    pub lang: Lang,
    /// 当前界面语言（决定 `Display` 取哪种写法）。
    pub ui: Lang,
}

impl PartialEq for LangOption {
    fn eq(&self, other: &Self) -> bool {
        self.lang == other.lang
    }
}

impl std::hash::Hash for LangOption {
    /// 与 [`PartialEq`] 保持契约：只哈希参与判等的字段（`ui` 是渲染
    /// 上下文，不参与身份）。derive 会连 `ui` 一起哈希，clippy 的
    /// `derived_hash_with_manual_eq` 正是拦这个。
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.lang.hash(state);
    }
}

impl LangOption {
    /// 全部条目（按 [`Lang::ALL`] 顺序）。
    pub fn all(ui: Lang) -> Vec<LangOption> {
        Lang::ALL
            .into_iter()
            .map(|lang| LangOption { lang, ui })
            .collect()
    }
}

impl fmt::Display for LangOption {
    /// 语言名**用自己的文字**书写（与 Windows/浏览器一致）——认不出当前
    /// 界面语言的人也能在下拉框里找到自己的语言。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.lang.native_name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// P402：全部保存的汇总只说「发生过的事」——成功页数、未命名页、被拦下的页、
    /// 失败与最近一条原因；没发生的那几档一个字都不出现。
    #[test]
    fn fmt_save_all_says_only_what_happened() {
        assert_eq!(
            fmt_save_all(Lang::ZhCn, 3, 0, 0, 0, None, &[]),
            "已保存 3 个标签页"
        );
        assert_eq!(fmt_save_all(Lang::En, 1, 0, 0, 0, None, &[]), "Saved 1 tab");
        assert_eq!(
            fmt_save_all(Lang::En, 2, 0, 0, 0, None, &[]),
            "Saved 2 tabs"
        );
        let zh = fmt_save_all(Lang::ZhCn, 1, 1, 1, 2, Some("拒绝访问"), &[]);
        assert!(
            zh.contains("未命名") && zh.contains("被拦下") && zh.contains("拒绝访问"),
            "四档都要说出来：{zh:?}"
        );
        let en = fmt_save_all(Lang::En, 1, 1, 1, 1, Some("denied"), &[]);
        assert!(
            en.contains("1 untitled tab") && en.contains("skipped") && en.contains("denied"),
            "英文侧单复数与原因都要在：{en:?}"
        );
        // 成功那一档永远在句首（哪怕一片都没存成——那是「全部被拦下」的汇总）
        assert!(fmt_save_all(Lang::ZhCn, 0, 0, 2, 0, None, &[]).starts_with("已保存 0"));
        // 逐页知情提示也要并进同一句（批量里最容易丢的就是这一档）
        let note = "已转码保存：GBK → UTF-8".to_owned();
        let with_note = fmt_save_all(Lang::ZhCn, 1, 0, 0, 0, None, &[note]);
        assert!(
            with_note.contains("转码"),
            "转码提示不许被汇总吞掉：{with_note:?}"
        );
    }

    /// 语言短码往返 + 宽松归一（大小写/下划线/地区后缀/空白）。
    #[test]
    fn lang_codes_normalize_and_round_trip() {
        for lang in Lang::ALL {
            assert_eq!(Lang::from_code(lang.code()), lang, "短码往返");
        }
        for raw in ["en", "EN", "en_US", "  en-GB ", "en-AU"] {
            assert_eq!(Lang::from_code(raw), Lang::En, "{raw:?} 应归一为 en");
        }
        for raw in ["zh", "zh-CN", "ZH_cn", "zh-Hans", "zh-SG", "", "??", "ja"] {
            assert_eq!(Lang::from_code(raw), Lang::ZhCn, "{raw:?} 应归一为 zh-CN");
        }
    }

    /// serde 往返 = 落盘短码；未知值不报错、回落默认语言。
    #[test]
    fn lang_serde_round_trip_and_unknown_fallback() {
        // 语言只作为配置字段出现，故用 toml 往返（与 config.toml 同一条路径）
        #[derive(serde::Serialize, serde::Deserialize)]
        struct Wrapper {
            language: Lang,
        }
        for lang in Lang::ALL {
            let text = toml::to_string(&Wrapper { language: lang }).expect("序列化");
            assert!(
                text.contains(&format!("\"{}\"", lang.code())),
                "落盘必须是短码：{text:?}"
            );
            let back: Wrapper = toml::from_str(&text).expect("反序列化");
            assert_eq!(back.language, lang);
        }
        // 未知语言码：整体读取不失败，回落中文简体（配置损坏不阻断启动）
        let unknown: Wrapper = toml::from_str("language = \"fr\"").expect("未知码不应报错");
        assert_eq!(unknown.language, Lang::ZhCn);
    }

    /// 落盘失败清单：名字按语言分隔符拼、超出封顶段用总数交代。
    #[test]
    fn fmt_fif_replace_failed_lists_names_and_total() {
        let names = vec!["a.txt".to_string(), "b.txt".to_string()];
        assert_eq!(
            fmt_fif_replace_failed(Lang::ZhCn, &names, 2),
            "失败：a.txt、b.txt"
        );
        assert_eq!(
            fmt_fif_replace_failed(Lang::ZhCn, &names, 5),
            "失败：a.txt、b.txt（共 5 个）"
        );
        assert_eq!(
            fmt_fif_replace_failed(Lang::En, &names, 2),
            "Failed: a.txt, b.txt"
        );
        assert_eq!(
            fmt_fif_replace_failed(Lang::En, &names, 7),
            "Failed: a.txt, b.txt (7 total)"
        );
    }
    /// 语言名自述用本族文字（英文字面量与中文界面语言无关）。
    #[test]
    fn lang_native_names_are_self_describing() {
        assert_eq!(Lang::ZhCn.native_name(), LANG_NAME_ZH_CN);
        assert_eq!(Lang::En.native_name(), LANG_NAME_EN);
        for lang in Lang::ALL {
            assert!(!lang.native_name().is_empty());
        }
    }

    /// 下拉框条目：全语言覆盖 + `Display` = 语言名自述。
    #[test]
    fn lang_options_cover_all_languages_and_display_native_names() {
        let options = LangOption::all(Lang::En);
        assert_eq!(options.len(), Lang::ALL.len());
        for (opt, lang) in options.iter().zip(Lang::ALL) {
            assert_eq!(opt.lang, lang);
            assert_eq!(opt.to_string(), lang.native_name());
        }
        // ui 字段不影响条目标识（pick_list 用它判等）
        assert_eq!(
            LangOption {
                lang: Lang::En,
                ui: Lang::ZhCn
            },
            LangOption {
                lang: Lang::En,
                ui: Lang::En
            }
        );
    }

    /// 设置行键必须两两互异（控件匹配按字符串判等，撞键即错配）。
    #[test]
    fn row_keys_are_unique_and_ascii() {
        let rows = [
            ROW_LANGUAGE,
            ROW_THEME,
            ROW_SHOW_WHITESPACE,
            ROW_SHOW_LINE_ENDINGS,
            ROW_WORD_WRAP,
            ROW_INDENT_GUIDES,
            ROW_TAB_WIDTH,
            ROW_TAB_BEHAVIOR,
            ROW_EDGE_COLUMN,
            ROW_PASTE_ALIGN_INDENT,
            ROW_AUTO_PAIR,
            ROW_SMART_INDENT,
            ROW_CHANGE_STRIP,
            ROW_FONT_FAMILY,
            ROW_FONT_SIZE,
            ROW_AUTOSAVE,
            ROW_AUTOSAVE_DELAY,
            ROW_BACKUP_MODE,
            ROW_FILE_HISTORY,
            ROW_FILE_HISTORY_CLEAR,
            ROW_REMEMBER_RECENT,
            ROW_SNAPSHOTS,
            ROW_REMEMBER_SESSION,
            ROW_EXIT_MODE,
            ROW_SNAPSHOT_INTERVAL,
            ROW_ABOUT_NAME,
            ROW_ABOUT_VERSION,
            ROW_ABOUT_RENDERER,
            ROW_ABOUT_LICENSE,
            ROW_ABOUT_BUILD,
            ROW_ABOUT_HOMEPAGE,
        ];
        for (i, a) in rows.iter().enumerate() {
            assert!(a.is_ascii(), "行键必须语言无关（ASCII）：{a}");
            assert!(!a.is_empty());
            for b in &rows[i + 1..] {
                assert_ne!(a, b, "行键重复：{a}");
            }
        }
    }

    /// 最后一道防线：每条文案在每种语言下都非空，键在两个语言分支里
    /// 一一对应（`Key::ALL` 与枚举同源，穷尽 match 保证编译期覆盖）。
    /// 白名单 = 设计上就是空串的**前缀/后缀**片段（值由代码拼接）。
    #[test]
    fn every_key_has_non_empty_text_in_every_language() {
        const EMPTY_BY_DESIGN: &[Key] = &[
            Key::FindAllTruncatedPrefix,
            Key::FindFileHitsPrefix,
            Key::SaveAsEncodingSuffix,
            Key::StSessionRestoreDroppedPrefix,
            Key::StSessionRestoreFailedPrefix,
        ];
        for k in Key::ALL {
            let k = *k;
            for lang in Lang::ALL {
                let t = k.text(lang);
                if EMPTY_BY_DESIGN.contains(&k) {
                    continue;
                }
                assert!(!t.trim().is_empty(), "{k:?} 在 {lang:?} 下为空");
            }
        }
    }

    /// 英文文案里不应出现汉字（防止新增键时英文分支直接抄中文）。
    /// 允许含中文的例外：专有名词/单位字样（如「Editpad 轻量文本编辑器」
    /// 一类的品牌串不在此表——此处只做「整条不是中文」的粗筛）。
    #[test]
    fn english_table_never_uses_han_characters() {
        for k in Key::ALL {
            let t = en(*k);
            assert!(
                !t.chars().any(|c| matches!(c, '\u{4e00}'..='\u{9fff}')),
                "{k:?} 的英文文案含汉字：{t:?}"
            );
        }
    }
}
