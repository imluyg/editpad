use super::*;
use std::rc::Rc;

/// P386：主窗口 id 未就绪时挂起的窗口动作（F11 全屏／F9 置顶／Esc 关窗）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingWindowToggle {
    Fullscreen,
    AlwaysOnTop,
    /// 裸 Esc 关窗：主窗口 id 尚未捕获时先问运行时，问到再走关窗请求
    /// （与点「×」同一条路径，不做任何快捷放过）。
    Close,
}

/// B9 列编辑器对话框草稿（Phase 2）。数值字段以字符串承载——输入框
/// 原始态，确认时统一校验解析（无效输入不关闭对话框、状态栏提示）。
/// 草稿跨开合保留（命令面板查询串同口径），不落盘不入快照。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ColumnEditorDraft {
    /// true = 序号模式；false = 文本模式
    pub(crate) number_mode: bool,
    /// 文本模式：每行插入的内容（多行 = 循环填充 + 块扩展，v1 口径）
    pub(crate) text: String,
    /// 序号模式：起始值（i64）
    pub(crate) start: String,
    /// 序号模式：步长（i64，可负）
    pub(crate) step: String,
    /// 序号模式：进制（十六进制时 hex_upper 生效）
    pub(crate) base: crate::editor::NumBase,
    /// 序号模式：补零宽度（"0" = 不补；上限 32）
    pub(crate) pad_width: String,
    /// 序号模式：十六进制字母大写
    pub(crate) hex_upper: bool,
}

impl Default for ColumnEditorDraft {
    fn default() -> Self {
        Self {
            number_mode: false,
            text: String::new(),
            start: "1".to_owned(),
            step: "1".to_owned(),
            base: crate::editor::NumBase::Dec,
            pad_width: "0".to_owned(),
            hex_upper: false,
        }
    }
}

/// 待载入页操作提示条的状态（目标按页 id 记，下标漂移不影响指向）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeferredPrompt {
    pub(crate) tab_id: u64,
    pub(crate) kind: DeferredPromptKind,
    /// 该页的载入估算字节数。
    pub(crate) estimate_bytes: u64,
    /// 发起判定时其它页已占用的字节数。
    pub(crate) used_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeferredPromptKind {
    /// 关闭其它页腾出预算后可重试。
    OverBudget,
    /// 单页本身就超过上限：只有明确确认才载入。
    SingleOverBudget,
    /// 快照读取失败或文件缺失：可重试，或确认丢弃。
    ReadFailed,
    /// 二次确认丢弃。
    DiscardConfirm,
}

/// P398：文档统计卡片的一次快照——**打开那一刻**算好，之后不再按帧重算。
///
/// 为什么快照：整份文档统计是 O(n)（50 MB 日志一次约几十毫秒），按帧算就是
/// 每帧一次；而卡片是模态的，打开期间正文改不了，静态读数不会过期。
#[derive(Debug, Clone, Copy)]
pub(crate) struct StatsSnapshot {
    /// 整份文档的读数
    pub(crate) doc: editpad_core::TextStats,
    /// 选区读数 + 触及行数（无选区 = None）
    pub(crate) selection: Option<(editpad_core::TextStats, usize)>,
}

/// P402：一次「全部保存」的在途账目（见 Editpad::save_all）。
#[derive(Debug, Clone, Default)]
pub(crate) struct SaveAllBatch {
    /// 还没轮到的页 id（发起时的标签顺序）
    pub(crate) queue: Vec<u64>,
    /// 发起时的页数（进度那一行用）
    pub(crate) total: usize,
    /// 已经轮到的页数（含被拒/被跳过；进度那一行用）
    pub(crate) done: usize,
    /// 已经写盘成功的页数
    pub(crate) saved: usize,
    /// 写盘失败的页数（原因取最近一条，汇总结尾带上）
    pub(crate) failed: usize,
    /// 没写盘的页数：只读锁、磁盘已被外部改动、或轮到时已经不存在
    pub(crate) refused: usize,
    /// 发起那一刻就有未保存改动的未命名页数（它们只能另存为，跳过并点名）
    pub(crate) unnamed: usize,
    /// 每一页失败的原因（按发生顺序攒起来；不能只留最后一条，否则前面页的
    /// 失败原因会被后面的页盖掉）。
    pub(crate) errors: Vec<String>,
    /// 逐页的知情提示（转码/BOM 丢失/不可映射字符）。这些是**逐页**才有的
    /// 信息，而批量汇总最后只占状态栏一行——不攒起来就会被汇总吞掉，用户
    /// 永远不知道某个 GBK 文件在这次「全部保存」里被改成了 UTF-8。
    pub(crate) notes: Vec<String>,
}

#[cfg(test)]
fn default_history_root() -> Option<PathBuf> {
    // 单测里每个 Editpad 一份独立落盘根，绝不碰真实实例目录。
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-scratch");
    Some(base.join(format!(
        "history-default-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )))
}

#[cfg(not(test))]
fn default_history_root() -> Option<PathBuf> {
    None
}

/// 应用状态（P21 骨架）：`tabs` 是标签页真值集合；
/// busy/status/查找/跳转/确认条等交互态保持全局。
#[derive(Debug, Clone)]
pub(crate) struct Editpad {
    // ---------- 多标签（P21 骨架） ----------
    /// 标签页集合；恒非空（关闭最后一个会重置为新的空标签页）。
    pub(crate) tabs: Vec<Tab>,
    /// 当前激活的标签下标。
    pub(crate) active_tab: usize,
    /// 活动页编辑器句柄的**长期别名**：与 `tabs[active_tab].editor`
    /// 指向同一 RefCell。单独存一份是因为 view()/apply_edit 等需要
    /// 跨语句借用，临时克隆的句柄活不过当前函数。
    pub(crate) cur_handle: EditorHandle,
    /// 对话框/IO 进行中，防止重复触发
    pub(crate) busy: bool,
    pub(crate) status: String,
    /// 上一条状态是否为错误：错误以红色 ⚠ 渲染，且**不被编辑噪声
    /// 清除**（如「保存失败」必须持久到用户做出下一个有效动作才让位）。
    /// 写入一律走 [`Editpad::set_status`] / [`Editpad::set_status_error`]。
    pub(crate) status_is_error: bool,
    /// 当前状态栏的红字是否正是 `persist_settings` 写下的「保存设置失败」。
    /// 只用于下次设置写盘成功时撤下自己那条旧提示；任何别的状态接管状态栏，
    /// 都经 setter／clear_status 把归属清零，成功后不得误清无关错误。
    pub(crate) settings_save_error: bool,
    /// 手动保存时暂存的「已备份旧版」提示：备份消息在异步落盘完成前
    /// 写入会被 [`Message::Saved`] 分支立即覆盖/抹掉，故随保存请求暂存，
    /// 落盘成功且无转码提示时补显。
    pub(crate) pending_backup_notice: Option<String>,
    /// 本地文件历史目录注入点（测试用）；None = 当前实例的 `history/`。
    pub(crate) history_root_override: Option<PathBuf>,
    /// 在途手动保存的历史错误投递槽：保存任务在后台写入，Saved/TabSaved
    /// 回报时在主线程取走。不改变 Saved 消息形状（既有调用点全是测试夹具）。
    pub(crate) pending_history_error: Option<std::sync::Arc<std::sync::Mutex<Option<String>>>>,

    // ---------- 即时保存（P18，版本号已下沉 Tab） ----------
    /// 「保存后关闭标签」的目标页 id（P146：曾存下标，存盘期间关页/
    /// 切页会让下标漂移——错页无确认关闭、静默丢弃内容）；
    /// Saved/TabSaved 完成后据此关页
    pub(crate) pending_close_tab: Option<u64>,

    /// 未命名页关闭确认里的〔另存为并关闭〕：从另存为对话框选定目标后，
    /// 这次落盘要接 `TabSaved` 的逐页关闭链。存页 id 而不是下标（同 P146）。
    pub(crate) pending_close_tab_save_as: Option<u64>,

    /// 「另存为」的目标：`(发起页 id, 选定的路径)`（P349）。
    ///
    /// 归属（路径／链接基准目录／未命名序号／编码偏好）**等到落盘成功那一步
    /// 才提交**——旧实现在对话框回报时就当场改写这几个字段，写盘失败（目标被
    /// 占用、目录只读、磁盘满）后这一页就认领了一个磁盘上不存在的文件，还被
    /// 抹掉了该页显式选过的编码偏好；那份"已改名"的错觉会一路带到关窗确认条。
    /// 记 id 而不是下标：见定案 R-14。
    pub(crate) pending_save_as: Option<(u64, PathBuf)>,

    /// P402：一次「全部保存」（文件菜单）的在途账目。队列存页 **id**（批量
    /// 期间关页会让下标漂移），三档计数在结束时汇总成一句话。None = 没有
    /// 批量在途；批量严格串行——上一页的 Saved 回报落定后才发下一页，靠的是
    /// 同一个 busy 闸（同一时刻只许一次落盘）。
    pub(crate) save_all: Option<SaveAllBatch>,

    // ---------- 启动模式（issue #8） ----------
    /// 本次启动的计划：普通启动 = Primary；带 `--read-only` / `--new-instance` /
    /// `--single-file` 任一 = Secondary（独立窗口：不取互斥体、不轮询转发、
    /// 不读/写会话快照、不落盘设置）。`Default` = Primary，测试可直接构造
    /// Secondary（赋 `launch` 后调 `apply_launch_defaults`）。
    pub(crate) launch: LaunchPlan,

    // ---------- 设置 ----------
    pub(crate) settings: editpad_core::Settings,
    /// 配置文件注入点（测试用）；None = 系统配置目录。
    /// 所有 `persist_settings` 都走这里，保证单测绝不碰真实 %APPDATA%。
    pub(crate) settings_path_override: Option<PathBuf>,
    /// 设置弹窗是否可见（P27）：工具栏「设置」按钮开、Esc/关闭按钮关。
    pub(crate) settings_visible: bool,
    /// 设置弹窗当前分类页（P47 侧栏导航；重开弹窗保留上次位置）。
    pub(crate) settings_page: SettingsPage,
    /// 设置弹窗侧栏搜索词（P47；纯 UI 态不落盘，关弹窗/点导航即清）。
    pub(crate) settings_search: String,
    /// P50：外部修改提示条队列（P52 起聚合多页）：待用户裁决的页 **id**，
    /// 按标签顺序排列。None/空 = 提示条不可见。Esc（BarsDismissed）/
    /// 逐个裁决/全部忽略即清。
    /// P220：曾是裸下标——提示条是非模态的，期间关掉队列里或之前的任意一页，
    /// 剩下的下标就指到别的页上：〔忽略〕把**别页**的比对戳推前（此后保存
    /// 无声覆盖外部改动），〔重新加载〕把别页的未保存正文掏空。视图侧那句
    /// 「下标失效时跳过」的注释在左移情形下根本不成立（越界才跳过）。
    pub(crate) external_change: Option<Vec<u64>>,
    /// P55：就地重命名的目标页 **id**（Some = 标签条上该页显示为输入框）。
    /// P214：曾是裸下标——输入框停留期间关掉前面任意一页，一次回车就会把
    /// **另一个文件**改名（见 `commit_tab_rename`）。
    pub(crate) renaming_tab: Option<u64>,
    /// P55：就地重命名的输入内容（预填当前文件名，纯 UI 态）。
    pub(crate) rename_input: String,
    /// P67：状态栏「编码」弹出菜单可见。
    pub(crate) encoding_menu: bool,
    /// M1/E3：脏页按编码重开确认 = (目标页 id, 目标编码)。按页 id 记账，
    /// 切页/关页后不落到别的页；取消只撤此确认。
    pub(crate) reopen_encoding_confirm: Option<(u64, editpad_core::TextEncoding)>,
    /// 手动「从磁盘重新加载」遇到脏页时的待确认页 id。确认前不读盘、
    /// 不作废自动保存，取消后原状态全部保留。
    pub(crate) reload_confirm: Option<u64>,
    /// 编码菜单开在哪一页上（页 **id**）。菜单项按「当下这一页」执行
    /// （`SaveWithEncoding` 写的是 `tab_mut()`），所以这份在场标记必须带上
    /// 所属页——否则换页/关页后留着它，点一下动的是另一页的文件：改编码保存
    /// 会把那页按错编码写盘。与 [`Self::editor_context_menu_tab`] 同一形状。
    pub(crate) encoding_menu_tab: Option<u64>,
    /// P67：状态栏「行尾」弹出菜单可见（与编码菜单互斥）。
    pub(crate) eol_menu: bool,
    /// 行尾菜单的所属页 id，理由同 [`Self::encoding_menu_tab`]
    /// （`ConvertEol` 改写并置脏的是「当下这一页」）。
    pub(crate) eol_menu_tab: Option<u64>,
    /// P70：正则查找模式（查找栏「.*」开关；会话态不持久化）。
    pub(crate) regex_enabled: bool,
    /// 整词匹配开关（查找栏「整词」；命中前后均非词字符。正则模式
    /// 下不参与。会话态不持久化，与大小写开关同口径）。
    pub(crate) whole_word: bool,
    /// P65 双击重命名：标签条上最近一次左键点击的 (页下标, 时刻)。
    /// 同页在 [`TAB_DOUBLE_CLICK_MS`] 窗内再点一次 = 重命名意图。
    /// 纯应用层检测——内层 button 会捕获左键，外层 MouseArea 收不到
    /// on_double_click（iced 事件流实测），故在 SwitchTab 里记账判定。
    /// ⚠️ 存的是裸下标 ⇒ 页集合一变就换页，移除路径统一按
    /// `Editpad::clear_index_addressed_tab_ui` 作废。
    pub(crate) last_tab_click: Option<(usize, std::time::Instant)>,
    /// P112：指针悬停的页签下标（页签胶囊悬停底色的数据源；纯 UI 态，
    /// 不落盘）。离开页签 = None；页签被关闭/移除时关闭路径清空，
    /// 越界下标在消息处理层复位为 None（防陈旧悬停染色错页）。
    pub(crate) hovered_tab: Option<usize>,
    /// P62：热键捕获态——Some(动作 id) = 设置热键页正在等待新组合键。
    pub(crate) hotkey_capture: Option<&'static str>,

    // ---------- 字体选择（P34） ----------
    /// 启动期从 fontdb 枚举的系统字体族名清单（去重、不区分大小写排序）。
    /// 设置弹窗的选择列表数据源；空 = 枚举失败（弹窗显示提示并隐藏列表）。
    pub(crate) available_fonts: Vec<String>,
    /// 实际生效的字体族名（经 [`effective_font_family`] 对系统清单解析后的
    /// 规范名，已 `'static` 化——见 [`leak_font_family`]）。None = 默认等宽。
    /// 配置值与生效值的分离让「卸载了所选字体」只回退本次渲染，不抹掉
    /// 用户配置（重装后自动恢复）。**P154 起只作用于正文与预览**。
    pub(crate) active_font_family: Option<&'static str>,
    /// P154：UI 字形族名（按 `Settings::language` 从候选表解析、已
    /// `'static` 化）。None = 候选全未命中 → 回落 `Font::DEFAULT`。
    /// 与正文族完全解耦：只影响除正文/预览之外的界面文字；行号栏另有
    /// [`Self::gutter_font_family`]。
    pub(crate) ui_font_family: Option<&'static str>,
    /// P154：行号栏字形族名（等宽候选链解析，见
    /// [`crate::fonts::pick_gutter_font_family`]）。None = 全未命中 →
    /// 回落 UI 字体（行号宽度仍由实测字宽保护，见 P150）。
    pub(crate) gutter_font_family: Option<&'static str>,
    /// 设置弹窗字体列表的过滤词（纯 UI 态，不落盘）。
    pub(crate) font_filter: String,

    // ---------- 后台加载 ----------
    pub(crate) job_seq: u64,
    /// 进行中的加载任务；None 表示没有
    pub(crate) active_load: Option<LoadJob>,
    /// (已读字节, 总字节)
    pub(crate) progress: Option<(u64, u64)>,
    /// P103：命令行传入的待打开文件队列（双击/「打开方式」）。boot 注入，
    /// [`Message::OpenNextCliFile`] 逐个弹出；加载管线单任务承接，故串行。
    pub(crate) pending_cli: VecDeque<PathBuf>,
    /// P210：busy 期间到达的单实例转发路径暂存。轮询线程已把批次文件从磁盘
    /// 抢走，此时不能塞进 [`Self::pending_cli`]——取消分支会连带作废整条队列
    /// （N-07 口径），那等于把用户双击的文件吞掉。下一拍（400ms）不忙时并入。
    pub(crate) pending_open_stash: Vec<PathBuf>,

    // ---------- 查找 / 替换 ----------
    pub(crate) find_visible: bool,
    pub(crate) find_query: String,
    pub(crate) replace_query: String,
    pub(crate) case_sensitive: bool,
    /// P301：命中表连同「能否按行二分」的判定一起在**后台扫描线程**造好，
    /// 这里只是其中一个持有者；装上编辑器＝`Rc` 克隆（O(1)），不再整表抄。
    pub(crate) matches: Rc<crate::editor::FindHitTable>,
    pub(crate) match_idx: Option<usize>,
    /// 在途后台扫描的序号；None 表示没有。迟到的旧结果按它丢弃（P10）
    pub(crate) find_scan: Option<u64>,
    /// 切页把命中表作废了、而查找栏还开着 ⇒ 待在新页上补扫一次。
    /// `set_active_tab` 的返回类型不带 Task，意图记成标记、驱动点收在
    /// `update()` 末尾一处（同 `pending_open_stash` 的「唯一驱动点」口径）。
    pub(crate) find_rescan_pending: bool,
    pub(crate) find_seq: u64,
    /// 当前代扫描的取消标志；新任务排队时把旧标志置位（P10 防抖取消）
    pub(crate) find_cancel: Arc<AtomicBool>,
    /// 「查找全部」结果面板可见（第 62 轮）：数据源 = matches 全量命中表，
    /// 扫描刷新时自动跟随；仅当查找栏可见时有意义（面板停靠在查找区内）
    pub(crate) find_all_visible: bool,
    /// P318：书签列表面板可见。非模态卡片（正文仍可编辑），数据源每次建视图
    /// 现取当前页书签集 ⇒ 别处改了书签（清除／删标记行／编辑再映射）下一帧自动跟上
    pub(crate) bookmarks_visible: bool,
    /// 查找浮层左上角位置（窗口坐标）。None = 用默认位置（窗口中间偏上）；
    /// 用户点单：浮层遮住正文目标行时必须能拖开，故位置由应用层持有。
    pub(crate) find_pos: Option<Point>,
    /// 拖动态（按住卡片顶部拖动条）；None = 未在拖动。视图层的整窗
    /// `on_move` **只在本字段为 `Some` 时挂载**（P209：面板开着而鼠标
    /// 移动 = 每帧一次全窗重绘，是空闲 CPU 的主要来源）。
    pub(crate) find_drag: Option<FindDrag>,
    /// 状态栏当前显示的是查找进度（「第 N/M 处匹配」）——关闭查找栏时
    /// 据此清理，避免关栏后左下角残留（用户复报）
    pub(crate) find_status: bool,
    /// P153：查找框淡出态——用户点了正文内容（编辑/选词）后置位，浮层
    /// 背板转半透明（[`crate::chrome::FIND_CARD_DIM_ALPHA`]）让开被遮挡的
    /// 正文；点回查找卡片（任意处）即复位。纯 UI 态，不落盘不入快照；
    /// 关栏时一并清零（重开恒为不透明）。
    pub(crate) find_dimmed: bool,

    // ---------- A8：在文件中查找（设计 docs/find-in-files-design.md） ----------
    /// FIF 模式开启（面板与查找全部面板同槽互斥；查找栏关闭即隐）
    pub(crate) fif_visible: bool,
    /// 扫描根目录；None = 未命名页（无 base_dir 锚点，入口禁用）
    pub(crate) fif_dir: Option<PathBuf>,
    /// 在文件中查找的包含/排除模式原文（用分号、逗号或换行分隔）。
    pub(crate) fif_include: String,
    pub(crate) fif_exclude: String,
    pub(crate) fif_seq: u64,
    /// 在途 FIF 扫描代次（None = 没有）；迟到旧结果按它丢弃
    pub(crate) fif_scan: Option<u64>,
    /// 当前代 FIF 扫描取消标志（新扫描/关闭时置位上一代）
    pub(crate) fif_cancel: Arc<AtomicBool>,
    /// 已扫描文件数（后台线程累加，面板标题每帧读数 O(1)）
    pub(crate) fif_progress: Arc<AtomicUsize>,
    /// 最近一次完成的结果（跨开合保留；不入会话快照——纯搜索态）
    pub(crate) fif_results: Vec<crate::find_scan::FileHits>,
    /// 结果是否因封顶截断（2 万文件 / 5000 总命中）
    pub(crate) fif_truncated: bool,
    /// 替换预览代次（查询/替换/目录变化即推进，旧结果作废）
    pub(crate) fif_preview_seq: u64,
    /// 在途替换预览代次（None = 没有）
    pub(crate) fif_preview_scan: Option<u64>,
    /// 最近一次替换预览（只读统计；不落盘、不入会话快照）
    pub(crate) fif_replace_preview: Option<crate::find_scan::FifReplacePreview>,
    /// 「全部替换」落盘代次（每次点击推进；与预览代次分开——预览可反复做，
    /// 落盘只认自己那一次）
    pub(crate) fif_apply_seq: u64,
    /// 在途落盘代次（None = 没有）；期间 busy 挡住开页/编辑
    pub(crate) fif_apply_scan: Option<u64>,
    /// 最近一次落盘摘要（跨结果刷新保留到下一次预览/条件变化）
    pub(crate) fif_replace_applied: Option<crate::find_scan::FifReplaceApplied>,
    /// 最近一次扫描里**没能完成匹配**的文件数（正则运行期错误，如回溯超限）。
    /// 与「零命中」分开记：混在一起等于替用户把坏查询报成好答案（N-15）。
    pub(crate) fif_failed: usize,
    /// FIF 命中点击的待跳转（目标路径, 行 0 起, 列, 跨度）——下一次
    /// **装载同一路径**的 Loaded 结算后一次性消费（select_span 选区落在命中上）。
    /// 带路径：确认条被另一次打开替换后，这个意图属于旧文件，不能落到新文件上。
    pub(crate) pending_fif_goto: Option<(PathBuf, usize, usize, usize)>,

    // ---------- 高亮后台分批补建（P12） ----------
    /// 在途铺建任务的代次；None = 没有。同代幂等、异代重排
    pub(crate) hl_paving: Option<u64>,
    /// 在途铺建任务的取消标志（编辑换代/新任务排队时置位）
    pub(crate) hl_pave_cancel: Arc<AtomicBool>,

    // ---------- 跳转 ----------
    pub(crate) goto_visible: bool,
    pub(crate) goto_input: String,

    // ---------- 最近文件 ----------
    pub(crate) recents_visible: bool,

    // ---------- 未保存关闭确认 ----------
    /// 确认条是否可见
    pub(crate) confirm_visible: bool,
    /// 「保存并关闭」进行中：Saved(Ok) 后执行真正的窗口关闭
    pub(crate) pending_close: bool,
    /// 主窗口 id。iced 0.14 没有 Id::MAIN 之类的常量，只能从 close_requests 订阅捕获
    pub(crate) main_window: Option<window::Id>,
    /// P386：主窗口 id 还没拿到时挂起的那次窗口动作（F11／F9／Esc 关窗）。
    /// 一次性意图 ⇒ 兑现点与作废点都在 `Message::MainWindowResolved` 那一条臂上：
    /// 拿到 id 就照原样重放一次，拿不到就整份作废（不许留到下一次无关回报再兑现
    /// ＝P215／P221／P371 同一条规矩）。
    pub(crate) pending_window_toggle: Option<PendingWindowToggle>,
    /// 第二实例转来文件时，主窗口 id 还没拿到就先挂起一次「恢复并前置」。
    /// 与 `pending_window_toggle` 分开：F11/F9 还没兑现时又双击了一个文件，
    /// 两件事都要在 `MainWindowResolved` 里兑现。
    pub(crate) pending_window_raise: bool,
    /// P126：全屏态（F11）。全屏期间窗口几何不记忆（尺寸是全屏值，
    /// 退出后按它恢复会错）。
    pub(crate) fullscreen: bool,
    /// P126：置顶态（F9）。
    pub(crate) always_on_top: bool,
    /// P129：命令面板/快速标签切换浮层可见性
    pub(crate) palette_visible: bool,
    /// P129：面板模式（命令 = 全部注册表动作；标签 = 当前会话页间跳转）
    pub(crate) palette_mode: PaletteMode,
    /// P129：面板查询串（跨开合保留，主流编辑器同口径）
    pub(crate) palette_input: String,
    /// P129：当前选中行（过滤后列表下标）
    pub(crate) palette_idx: usize,
    /// 文件历史面板的数据源（按打开那一刻现读一次；只在 FileHistory 模式
    /// 有效，切页/关页/离开模式即清空，不在每帧重读磁盘）。
    pub(crate) history_versions: Vec<editpad_core::file_history::HistoryVersion>,
    /// P319：会话内剪贴板历史（最近期在前，同内容只保栈顶一份）。
    /// 只在内存、不跨重启、不落盘——里面可能是密码，所以既不写盘也不进快照。
    pub(crate) clip_history: Vec<String>,
    // ---------- P398：文档统计卡片（只读居中模态） ----------
    /// 卡片可见性
    pub(crate) stats_visible: bool,
    /// 打开那一刻的读数（与可见性同生命周期；收起即清）
    pub(crate) stats_snapshot: Option<StatsSnapshot>,
    /// 这份读数属于哪一页（页 id；切页与移除页都据此作废）
    pub(crate) stats_tab: Option<u64>,
    // ---------- B9 列编辑器对话框（Phase 2） ----------
    /// 对话框可见性（居中模态，与设置弹窗/命令面板互斥——打开时关对方）
    pub(crate) column_editor_visible: bool,
    /// 对话框草稿（跨开合保留）
    pub(crate) column_editor: ColumnEditorDraft,
    /// 这份草稿**属于哪一页**（页 id，S-1 规矩：浮层的待执行意图绑在它被打开那一刻
    /// 的那一页）。开框时记、关框时清；唯一消费者是
    /// `Editpad::reap_dead_pages_from_id_keyed_prompts`——真的移除了页的那三条漏斗
    /// 用它判断「那一页还在不在」，不在就收掉对话框。
    /// 为什么需要它：P336 的浮层作废只挂在 `set_active_tab` 上，而**移除页**那条出路
    /// 改的是 `realign_active_after_removal`／`refresh_cur_handle`，不经过 `set_active_tab`
    /// ⇒ 关掉的正是对话框那一页时，框还开着而活动页已经换人。
    pub(crate) column_editor_tab: Option<u64>,
    /// 正文右键菜单属于**哪一页**（同一把尺，见 [`Self::column_editor_tab`]）。
    /// 菜单项一律经 `EditorCtxCommand` 转发给「当下这一页」，所以关掉菜单所属那一页
    /// 之后留着它，用户点一下就是在改另一页——P336 在 `set_active_tab` 上收的
    /// 正是这一族，而**移除页**那条出路不经过那儿。唯一关闭出口
    /// `Editpad::close_editor_context_menu` 负责同步清这份记账。
    pub(crate) editor_context_menu_tab: Option<u64>,
    /// P130：待归页的监视重载（**页 id**, 是否 tail 跟随, 重载前视图）——
    /// check_external_changes 发起监视重载时捕获，Loaded 归页时消费
    ///（元组即重载前视图快照，一次性搬运不设类型别名）。
    /// P221：曾是 tab 下标，且只在成功臂被取走——失败/丢弃出口留着它，
    /// 下一次任意装载就会把「跟随到文末」用到无关文档上。
    #[allow(clippy::type_complexity)]
    pub(crate) monitor_pending: Option<(u64, bool, Option<(usize, usize, f32, f32)>)>,
    /// P133：链接点击的待跳行号（1 起）——Ctrl+点击 `file.c:42` 时暂存，
    /// 下一次**装载同一路径**的 Loaded 结算后一次性消费（jump_to_line）。
    /// 带路径：确认条被另一次打开替换后，这个意图属于旧文件，不能落到新文件上。
    pub(crate) pending_link_goto: Option<(PathBuf, u32)>,

    // ---------- 标签页关闭确认（P21） ----------
    /// Some(id) = 该页置脏、正在确认「放弃更改并关闭」。存**页 id** 不存下标
    /// ——跨帧持有的页引用一律用 id（本仓 `Saved(tab_id, ..)` / P213 同规矩），
    /// 视图侧每帧现地解析。旧写法存裸下标靠两条手工平移维持，而平移只补在
    /// `close_tab_now` / `close_tabs_now` 两处：`drop_restore_placeholder` 那条
    /// 移除路径漏在外面（确认条在会话恢复在途时停留、其前的占位页被移除 →
    /// 下标整体左移，〔放弃并关闭〕落到别的页，越界时直接 panic）。
    pub(crate) close_tab_confirm: Option<u64>,
    // ---------- 标签右键菜单（P28） ----------
    /// Some(idx) = 正在展示第 idx 个标签页的右键菜单。菜单项把这个下标烧进
    /// 命令里，所以它同样是裸下标态——移除页时由 `clear_index_addressed_tab_ui`
    /// 作废，否则菜单换锚到邻居页。
    pub(crate) tab_context_menu: Option<usize>,
    /// P308：正文右键菜单是否展示中（与标签右键菜单互斥，同一时刻只有一个
    /// 浮层菜单；锚点共用 [`Self::menu_anchor`]）
    pub(crate) editor_context_menu: bool,
    // ---------- 浮层弹窗定位（P39/P40） ----------
    /// 右键菜单锚点（窗口系坐标）：打开菜单那一刻的指针位置
    pub(crate) menu_anchor: (f32, f32),
    /// 指针在标签条区域内的最新位置（锚点数据源；标签条 mouse_area 跟踪）
    pub(crate) cursor_pos: (f32, f32),
    /// 窗口逻辑尺寸（Resized 事件；(0,0) = 未知，贴边钳制跳过）
    pub(crate) viewport_size: (f32, f32),
    /// Some(targets) = 批量关闭（关闭其他/右侧）目标**页 id** 列表，任一置脏
    /// 时先弹一次聚合确认；确认后统一放弃并移除。固定页不在列表内。
    /// P213：曾是裸下标——确认条停留期间关掉任意一页，整表就指到别的页上
    /// （「放弃并关闭」会把用户没选过的页清空并移除）。跨异步/跨帧持有页
    /// 引用一律用 id，与本仓 `Saved(tab_id, ..)` 同规矩。
    pub(crate) batch_close_confirm: Option<Vec<u64>>,
    // ---------- 未命名页编号（P25） ----------
    /// 下一个未命名页序号（P25 曾为全局单调赋号的来源；P168 起赋号改
    /// 走「最小空闲复用」（见 `assign_untitled_num`），本字段不再被
    /// 赋号消费，仅随会话快照写入/恢复维持清单格式兼容）。
    pub(crate) untitled_next: u64,

    // ---------- 启动会话恢复（P30） ----------
    /// 待载入的命名干净页队列：占位页已在 tabs 中就位，
    /// 逐个经既有加载管线回填内容与视图。
    pub(crate) restore_queue: Vec<RestoreLoad>,
    /// 恢复加载任务的待还原视图：(job id → (行, 列, 垂直滚动, 水平滚动))。
    /// LoadJob 参与 Hash/Eq 不能携带 f32，故挂在应用状态侧按任务号取用；
    /// 取出即视为恢复任务（普通打开不在此表）。
    pub(crate) restore_views: HashMap<u64, (usize, usize, f32, f32)>,
    /// 待裁决的崩溃恢复清单（clean_exit=false 的异常退出清单）。
    /// Some = 用户尚未裁决恢复或丢弃，数据原封留在磁盘；即使提示条被 Esc
    /// 暂时收起也保持 Some，由 [`Self::recover_prompt_hidden`] 区分是否显示。
    /// 这样待裁决期间会冻结心跳写入、退出时也仍能保护崩前会话不被当前标签页
    /// 覆盖，因而不会因一次「待会儿再说」丢失。
    pub(crate) recover_prompt: Option<editpad_core::snapshot::SessionManifest>,
    /// 崩溃恢复提示条是否被 Esc 暂时收起。只影响绘制；不改变
    /// [`Self::recover_prompt`] 的所有权，也不等于「丢弃」。
    pub(crate) recover_prompt_hidden: bool,
    /// P364：〔恢复〕已起过确认没有。当前标签页有未保存改动时，第一次点击
    /// 只把提示条改成「会替换掉这些改动」的口径，第二次才真替换——本字段就是
    /// 那个「已经问过」的记号。**只跟随提示条的生命周期**：收起/丢弃/替换完成
    /// 都归零，下次再弹出来还要重新问过。
    pub(crate) recover_overwrite_ok: bool,
    /// 带文件参数启动时发现的待恢复会话：〔恢复〕是**追加**到当前标签页，
    /// 不替换已经打开的文件，因此不需要覆盖确认。
    pub(crate) recover_append_only: bool,
    /// 本轮恢复中未能还原原内容的页数（快照缺失/加载失败；汇总提示口径）
    pub(crate) restore_failed: usize,
    /// 本轮恢复中只还原到较早状态的页数（增量段缺失/损坏，base + 有效前缀）
    pub(crate) restore_degraded: usize,
    /// 因内存护栏被放弃恢复的页数（§3 P30 第 5 条的截断提示口径）
    pub(crate) restore_dropped: usize,
    /// 本轮恢复中保留为待载入的未保存页数（汇总提示口径）
    pub(crate) restore_deferred: usize,
    /// 待载入页的操作提示条：预算不足 / 单页超限 / 读取失败 / 丢弃确认。
    pub(crate) deferred_prompt: Option<DeferredPrompt>,

    // ---------- 周期快照心跳（P31） ----------
    /// 心跳提交任务在途标记（全局至多一个；页级账目在 Tab 上）
    pub(crate) heartbeat_inflight: bool,
    /// 关窗动作已经请求、正在等待在途心跳结束后再写最终清单的目录。
    pub(crate) pending_snapshot_close: Option<PathBuf>,
    /// 最终退出清单已写入并即将关窗：阻止窗口关闭前最后一拍心跳启动
    /// 用旧的中间态覆盖刚写好的 clean_exit 清单。
    pub(crate) snapshot_exit_committed: bool,
    /// 清单**意图**代次：每次「内存态比最近一次已提交清单更新/结构已变」的
    /// 事件 +1（保存清脏、关页、换文档、重命名等；编辑置脏不置位——崩溃丢
    /// ≤1 个间隔的输入正是心跳的设计语义）。心跳派发时随载荷带走，成功回报
    /// 只在「派发后没有新置位」时才推进已提交代次（P146 的护栏）。
    pub(crate) manifest_rev: u64,
    /// 最近一次**已成功落盘**清单的代次（S-3：取代原先独立的
    /// `session_manifest_stale: bool`）。过期与否由两代次是否相等推出
    /// （[`Editpad::manifest_stale`]），于是「rev 已前进、bool 却被清掉」这类
    /// 互相矛盾的账目在类型上就不可能出现——那正是 P146 修过的形状。
    pub(crate) manifest_committed_rev: u64,
    /// 快照目录注入点（测试用）；None = 系统配置目录。
    pub(crate) snapshot_dir_override: Option<PathBuf>,
    /// 诊断日志目录注入点（测试用）；None = 实例数据目录下的 logs。
    pub(crate) diagnostics_dir_override: Option<PathBuf>,
    /// P102：窗口几何最后一次落盘时刻（拖动/拉伸事件高频，节流用）。
    /// None = 本会话尚无几何变化（关闭时的兜底落盘据此门控，测试
    /// 环境不发窗口事件 = 永不触碰真实配置目录）。
    pub(crate) last_geometry_persist: Option<std::time::Instant>,

    /// 「恢复上次关闭的文件」记忆栈（第 64 轮）：会话内 `Vec<PathBuf>`，
    /// 最近期在前；close_tabs_now 统一入栈、ReopenLastClosedFile 出栈
    pub(crate) closed_stack: Vec<PathBuf>,
    /// 第 69 轮：顶部菜单栏当前展开的菜单（None = 全收起）
    pub(crate) menu_bar_open: Option<usize>,
    /// 菜单栏条上最近指针位置（浮层菜单锚点）
    pub(crate) menubar_pos: (f32, f32),
    /// 第 70 轮：展开瞬间的冻结锚点（浮层位置只读它——展开期间悬停
    /// 变化不影响已打开菜单的位置）
    pub(crate) menubar_anchor: (f32, f32),

    // ---------- 外观 ----------
    pub(crate) dark_mode: bool,
    /// 最近一次系统明暗（Windows 启动时同步读，随后由 iced 事件更新）。
    pub(crate) system_dark: bool,
    /// Windows 高对比度当前配色；None = 未启用（或非 Windows）。
    pub(crate) high_contrast: Option<HighContrastColors>,
    /// Windows 是否要求减少动画（关闭「在 Windows 中显示动画」）。
    pub(crate) reduce_motion: bool,
    /// Markdown 预览面板可见（P22 第三批；仅 Markdown 语法页渲染）
    pub(crate) preview_visible: bool,
    /// O-6：Markdown 预览的解析结果缓存，键/值形状与失效判据见 [`MdPreviewCache`]。
    pub(crate) md_preview_cache: std::cell::RefCell<MdPreviewCache>,
    /// 预览块表**每重建一次 +1**：`MdCached` 的依赖指纹要有这一维——旧 Rc 释放后
    /// 分配器很可能把同一地址给下一份等长 Vec，光看指针会把新文档认成没变。
    pub(crate) md_preview_seq: std::cell::Cell<u64>,
    /// 预览的 widget 树本体＋它的依赖指纹，跨帧复用（见 `md_preview::MdCached`）。
    /// 握在这里而不是 widget 的 `Tree::state`：父层是否把 `diff` 传导到本子节点不由
    /// 本 widget 保证，实测那样会在第一帧就把树建两次。
    pub(crate) md_preview_tree: crate::md_preview::MdTreeSlot,
    /// 上一帧**每个块**的树（按内容指纹复用，见 `md_preview::markdown_preview_element`）。
    pub(crate) md_block_cache: crate::md_preview::MdBlockCacheSlot,
    /// 上一次**换预览版**的时刻（节流判据，见 `md_preview::md_preview_can_swap`）。
    pub(crate) md_preview_swap_at: std::cell::Cell<Option<std::time::Instant>>,
    /// 预览顶层块布局后的 y 坐标（大纲/页内锚点滚动定位用）。
    pub(crate) md_preview_geometry: crate::md_preview::MdGeometry,
}

/// O-6：Markdown 预览的**解析结果**缓存 `签名 → 块表`。
///
/// 签名一致就跳过 `doc.to_text()`（全文拷贝）与 `parse_markdown`（全量重解析），
/// 只重建 widget 树（即时模式每帧本就要重建）。预览开态下 `view()` 每条消息后
/// 重跑，空闲还有 530ms 光标节拍与 400ms 打开节拍（≈5 次/秒），滚动/打字时
/// 逐帧——原状等于每秒把整篇文档拷两遍并重新解析。
///
/// 签名 = `(页 id, Tab::version, 正文纪元, 字节数, 行数)`（元组形状起名叫
/// `crate::md_preview::MdPreviewKey`，构造处与这里的声明共用一个名字）。
/// 版本单独不足以作键：`Tab::version` 只在 `note_mutation` 里 +1、装载不推。
/// ⚠️ P469 勘误：这里原先写"再带两个 O(1) 文档指纹就能挡住『同一未编辑页被换成
/// 等长文件』"，用例量出挡不住——等字节、等行数的一次外部重载三个分量照旧，
/// 预览停在上一版且不自愈。真正兜底的那一维是 `EditorCore::content_epoch`
/// （`invalidate_highlight_span` 是全部正文突变的唯一汇点，`reset_document` 也经它）。
/// 含页 id 则保证切页不会沿用别页的块表。
///
/// 块表套 `Rc` 是为了让「签名未变 → 确实没有重解析」在测试里**可观测**
/// （`Rc::ptr_eq` 判同一性），否则缓存是否生效只能靠耗时断言去猜。
/// 收成本名是为躲过 clippy `type_complexity`（字段内联写会直接阻断 `-D warnings`）。
///
/// 第 316 轮起它是**一排槽**而不是一个槽：单槽时切一次标签页就把整篇重解析一遍
/// （两篇大 .md 来回对照＝每切一次付一次全文拷贝＋全量重解）。槽数与淘汰口径见
/// [`crate::md_preview::MD_PREVIEW_CACHE_SLOTS`] 与 `view` 里的预览分支。
type MdPreviewCache = Vec<(
    crate::md_preview::MdPreviewKey,
    std::rc::Rc<Vec<editpad_core::markdown::MdBlock>>,
)>;

impl Default for Editpad {
    fn default() -> Self {
        // P25：初始页即「未命名1」，下一个新页为「未命名2」
        let mut first = Tab::empty();
        first.untitled_num = Some(1);
        let tabs = vec![first];
        let cur_handle = tabs[0].editor.clone();
        Self {
            // P21：初始恒有一个空标签页（tabs 恒非空不变式）
            tabs,
            active_tab: 0,
            cur_handle,
            busy: false,
            status: String::new(),
            status_is_error: false,
            settings_save_error: false,
            pending_backup_notice: None,
            history_root_override: default_history_root(),
            pending_history_error: None,
            launch: LaunchPlan::default(),
            settings: editpad_core::Settings::default(),
            settings_path_override: None,
            settings_visible: false,
            settings_page: SettingsPage::default(),
            settings_search: String::new(),
            external_change: None,
            renaming_tab: None,
            rename_input: String::new(),
            encoding_menu: false,
            encoding_menu_tab: None,
            reopen_encoding_confirm: None,
            reload_confirm: None,
            eol_menu: false,
            eol_menu_tab: None,
            regex_enabled: false,
            whole_word: false,
            last_tab_click: None,
            hovered_tab: None,
            hotkey_capture: None,
            available_fonts: Vec::new(),
            active_font_family: None,
            ui_font_family: None,
            gutter_font_family: None,
            font_filter: String::new(),
            job_seq: 0,
            active_load: None,
            progress: None,
            pending_cli: VecDeque::new(),
            pending_open_stash: Vec::new(),
            find_visible: false,
            find_query: String::new(),
            replace_query: String::new(),
            case_sensitive: false,
            matches: Rc::new(crate::editor::FindHitTable::default()),
            match_idx: None,
            find_scan: None,
            find_rescan_pending: false,
            find_seq: 0,
            find_cancel: Arc::default(),
            find_all_visible: false,
            bookmarks_visible: false,
            find_pos: None,
            find_drag: None,
            find_status: false,
            find_dimmed: false,
            fif_visible: false,
            fif_dir: None,
            fif_include: String::new(),
            fif_exclude: String::new(),
            fif_seq: 0,
            fif_scan: None,
            fif_cancel: Arc::default(),
            fif_progress: Arc::new(AtomicUsize::new(0)),
            fif_results: Vec::new(),
            fif_truncated: false,
            fif_preview_seq: 0,
            fif_preview_scan: None,
            fif_replace_preview: None,
            fif_apply_seq: 0,
            fif_apply_scan: None,
            fif_replace_applied: None,
            fif_failed: 0,
            pending_fif_goto: None,
            hl_paving: None,
            hl_pave_cancel: Arc::default(),
            goto_visible: false,
            goto_input: String::new(),
            recents_visible: false,
            confirm_visible: false,
            pending_close: false,
            main_window: None,
            pending_window_toggle: None,
            pending_window_raise: false,
            fullscreen: false,
            palette_visible: false,
            palette_mode: PaletteMode::Commands,
            palette_input: String::new(),
            palette_idx: 0,
            history_versions: Vec::new(),
            // P319：会话内剪贴板历史，启动为空（不跨重启、不落盘）
            clip_history: Vec::new(),
            stats_visible: false,
            stats_snapshot: None,
            stats_tab: None,
            column_editor_visible: false,
            column_editor: ColumnEditorDraft::default(),
            column_editor_tab: None,
            monitor_pending: None,
            pending_link_goto: None,
            always_on_top: false,
            close_tab_confirm: None,
            tab_context_menu: None,
            // P308：正文右键菜单默认收起
            editor_context_menu: false,
            editor_context_menu_tab: None,
            // P39/P40：浮层定位初值——锚点给一个可见的保守位置，
            // 尺寸未知 (0,0) = 贴边钳制跳过（启动后首个 Resized 事件校准）
            menu_anchor: (24.0, 56.0),
            cursor_pos: (0.0, 0.0),
            viewport_size: (0.0, 0.0),
            batch_close_confirm: None,
            pending_close_tab: None,
            pending_close_tab_save_as: None,
            pending_save_as: None,
            // P402：批量保存（全部保存）不在启动态
            save_all: None,
            // 第 64 轮：会话内「上次关闭」栈，启动为空（不跨重启）
            closed_stack: Vec::new(),
            menu_bar_open: None,
            menubar_pos: (12.0, 8.0),
            menubar_anchor: (12.0, 8.0),
            dark_mode: false,
            system_dark: false,
            high_contrast: None,
            reduce_motion: false,
            preview_visible: false,
            md_preview_cache: std::cell::RefCell::new(Vec::new()),
            md_preview_seq: std::cell::Cell::new(0),
            md_preview_tree: crate::md_preview::MdTreeSlot::default(),
            md_block_cache: crate::md_preview::MdBlockCacheSlot::default(),
            md_preview_swap_at: std::cell::Cell::new(None),
            md_preview_geometry: crate::md_preview::MdGeometry::default(),
            // P25：初始页即「未命名1」，下一个新页为「未命名2」
            untitled_next: 2,
            // P30：启动会话恢复状态（boot_restore 按清单填充）
            restore_queue: Vec::new(),
            restore_views: HashMap::new(),
            recover_prompt: None,
            recover_prompt_hidden: false,
            recover_overwrite_ok: false,
            recover_append_only: false,
            restore_failed: 0,
            restore_degraded: 0,
            restore_dropped: 0,
            restore_deferred: 0,
            deferred_prompt: None,
            // P31：周期快照心跳状态
            heartbeat_inflight: false,
            pending_snapshot_close: None,
            snapshot_exit_committed: false,
            manifest_rev: 0,
            manifest_committed_rev: 0,
            snapshot_dir_override: None,
            diagnostics_dir_override: None,
            last_geometry_persist: None,
        }
    }
}

impl Editpad {
    /// 当前窗口可用的本地文件历史。独立启动模式不读也不写，保持
    /// “不恢复、不持久化”的既有承诺。
    pub(crate) fn file_history_store(
        &self,
    ) -> Option<editpad_core::file_history::FileHistoryStore> {
        if self.launch.is_secondary() {
            return None;
        }
        match &self.history_root_override {
            Some(root) => Some(editpad_core::file_history::FileHistoryStore::new(
                root.clone(),
            )),
            None => editpad_core::file_history::FileHistoryStore::for_instance(),
        }
    }

    /// 是否应该为即将发生的显式覆盖写保存历史：设置开启且当前是普通实例窗口。
    /// 自动保存、独立窗口与设置关闭都不调用历史捕获。
    pub(crate) fn file_history_capture_store(
        &self,
    ) -> Option<editpad_core::file_history::FileHistoryStore> {
        if !self.settings.enable_file_history {
            return None;
        }
        self.file_history_store()
    }

    /// 取走最近一次手动保存在后台产生的历史写入错误（没有则 None）。
    /// 所有保存回报出口都应调用它清账，避免错误串留到下一次无关保存。
    pub(crate) fn take_history_error(&mut self) -> Option<String> {
        self.pending_history_error
            .take()
            .and_then(|slot| slot.lock().ok().and_then(|mut guard| guard.take()))
    }

    /// 写入普通信息状态（编辑动作可清除，中性配色渲染）。
    pub(crate) fn set_status(&mut self, text: impl Into<String>) {
        self.status = text.into();
        self.status_is_error = false;
        self.settings_save_error = false;
        // 已被别的状态顶替：查找进度标记失效（否则关查找栏会误清这条）
        self.find_status = false;
    }

    /// 写入错误状态（红色 ⚠ 渲染；编辑噪声不清除，直到下一条状态让位）。
    pub(crate) fn set_status_error(&mut self, text: impl Into<String>) {
        self.status = text.into();
        self.status_is_error = true;
        self.settings_save_error = false;
        self.find_status = false;
    }

    /// 静默清空状态栏，同时复位错误与查找进度两项分类标记。
    /// 直接 `status.clear()` 会留下「空文字却仍标错误／仍算查找进度」的裂脑：
    /// 前者让后续编辑噪声判断失误，后者让关查找栏误以为空栏仍是自己的提示。
    pub(crate) fn clear_status(&mut self) {
        self.status.clear();
        self.status_is_error = false;
        self.settings_save_error = false;
        self.find_status = false;
    }

    /// 写入**查找进度**状态（「第 N/M 处匹配」）。与 [`Self::set_status`] 的
    /// 唯一差别是打上 [`Self::find_status`] 标记：关闭查找栏时据此清掉这条
    /// 自己写的提示（用户复报：关栏后左下角仍残留「第 1/23 处匹配」）。
    pub(crate) fn set_find_status(&mut self, text: impl Into<String>) {
        self.status = text.into();
        self.status_is_error = false;
        self.settings_save_error = false;
        self.find_status = true;
    }
}

/// P129：命令面板模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaletteMode {
    /// 全部注册表命令（Ctrl+Shift+P）
    Commands,
    /// 当前会话标签页间跳转（Ctrl+P）
    Tabs,
    /// P319：会话内剪贴板历史（数据源 = [`Editpad::clip_history`]，
    /// 条目执行 = [`crate::Message::ClipPick`]）
    Clipboard,
    /// 档3：手动指定本页的语法高亮（数据源 = [`editpad_core::available_syntax_names`]，
    /// 条目执行 = [`crate::Message::SyntaxPick`]）。开这一模式的理由见
    /// [`crate::hotkeys`] 里 `switch_syntax` 那条：扩展名判错、或内容看不出语言时，
    /// 用户得有一个能自己选的地方。
    Syntax,
    /// M1/E3：按编码重新打开（数据源 = [`editpad_core::TextEncoding::ALL`]，
    /// 条目执行 = [`crate::Message::ReopenEncodingWith`]）。
    ReopenEncoding,
    /// 当前 Markdown 的标题列表（数据源 = 预览块表的顶层标题索引，
    /// 条目执行 = [`crate::Message::MdJumpToHeading`]）。窄窗口/键盘也能跳标题。
    Headings,
    /// 围栏代码块的语言选择（纯文本 + 常用语言别名）。
    /// 条目执行 = [`crate::Message::Edit`] 的代码块语言命令。
    CodeLang,
    /// 当前页的本地文件历史：数据源 = [`Editpad::history_versions`]，
    /// 条目执行 = 恢复指定版本 / 清空此文件历史。
    FileHistory,
}

/// 恢复历史版本的后台结果。
#[derive(Debug, Clone)]
pub(crate) enum HistoryRestoreOutcome {
    Cancelled,
    Failed(String),
    Ready(editpad_core::Document),
}

/// 清空历史的作用范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HistoryClearScope {
    ThisFile,
    All,
}

/// 清空历史任务的结果；取消也要回一条消息来松开 busy。
#[derive(Debug, Clone)]
pub(crate) enum HistoryClearOutcome {
    Cancelled,
    Done(usize),
    Failed(String),
}

/// 历史面板一行的动作。
#[derive(Debug, Clone)]
pub(crate) enum HistoryPaletteAction {
    Restore(String),
    Preview(String),
    ClearFile,
}

/// 只读历史副本的内容与来源信息（后台解码后回主线程建页）。
#[derive(Debug, Clone)]
pub(crate) struct HistoryPreviewData {
    pub(crate) source_name: String,
    pub(crate) captured_unix_ms: u64,
    pub(crate) encoding_label: String,
    pub(crate) source_encoding: Option<editpad_core::TextEncoding>,
    pub(crate) doc: editpad_core::Document,
}

/// 只读历史副本的后台结果。
#[derive(Debug, Clone)]
pub(crate) enum HistoryPreviewOutcome {
    Ready(HistoryPreviewData),
    Failed(String),
}

/// P209：查找浮层的拖动态（[`Editpad::find_drag`]）。
///
/// 为什么不是 `Option<Point>`（旧写法）：本工程 iced 0.14 的 `mouse_area`
/// 只有 `on_press(Message)`，**按下回调不带坐标**，旧实现只能把锚点存放在
/// `find_cursor`（由整窗 `on_move` 每帧刷新）。于是「指针落到拖动条上但
/// 一次都没移动过」时锚点是初值 `(0,0)`，一按下浮层就瞬跳。改成惰性锚定
/// 后，按下与第一个移动事件之间不平移，整窗 `on_move` 也就能只在拖动期间
/// 挂载了。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum FindDrag {
    /// 已按下、尚未收到移动事件：锚点未知，本拍不平移
    Pending,
    /// 已锚定：`Point` = 上一帧光标位置（窗口坐标，与 `on_move` 同空间）
    At(Point),
}

/// 定案 R-20 判据 A 的**唯一名单**：会画出整窗背板的浮层，因而「进 busy 必须让路」。
///
/// P366（池 ③）：这一族的缺陷从来是「清单没数全」——`enter_busy` 那份手写清单
/// 在 P356 补齐正文右键菜单之后又漏了四类（菜单栏／命令面板／列编辑器／设置弹窗），
/// 而 P356 那条表驱动用例的名单也是**在测试里手抄的那四类**，于是它对漏掉的四类
/// 天生失明。现在读与收只有这一份，且用例直接枚举 [`Backdrop::ALL`]。
///
/// ⚠️ 判据是「有没有整窗背板」（挡住整窗点击），**不是**「数据属于哪一页」——后者
/// 归 `set_active_tab` 管（P336 已裁：状态栏两个菜单不带页专属数据，切页时不收）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backdrop {
    /// P39：标签页右键菜单
    TabMenu,
    /// P308：正文右键菜单
    EditorMenu,
    /// P67：状态栏编码菜单
    EncodingMenu,
    /// P67：状态栏行尾菜单
    EolMenu,
    /// 第 69 轮：顶部菜单栏浮层
    Menubar,
    /// P151：命令面板／剪贴板历史面板
    Palette,
    /// B9：列编辑器对话框
    ColumnEditor,
    /// P27/P40：设置弹窗
    Settings,
    /// P398：文档统计卡片（只读模态）
    Stats,
}

impl Backdrop {
    /// 全部带整窗背板的浮层。`enter_busy` 与表驱动用例都从这一份取名单。
    pub(crate) const ALL: &'static [Backdrop] = &[
        Backdrop::TabMenu,
        Backdrop::EditorMenu,
        Backdrop::EncodingMenu,
        Backdrop::EolMenu,
        Backdrop::Menubar,
        Backdrop::Palette,
        Backdrop::ColumnEditor,
        Backdrop::Settings,
        Backdrop::Stats,
    ];

    /// 名单里这一类的中文名（只给用例的失败信息用；生产路径不需要名字）。
    #[cfg(test)]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Backdrop::TabMenu => "标签右键菜单",
            Backdrop::EditorMenu => "正文右键菜单",
            Backdrop::EncodingMenu => "状态栏编码菜单",
            Backdrop::EolMenu => "状态栏行尾菜单",
            Backdrop::Menubar => "菜单栏浮层",
            Backdrop::Palette => "命令面板",
            Backdrop::ColumnEditor => "列编辑器对话框",
            Backdrop::Settings => "设置弹窗",
            Backdrop::Stats => "文档统计卡片",
        }
    }

    /// 本帧会不会画出整窗背板（读各浮层自己的在场标记）。
    ///
    /// 生产读者是 [`Editpad::editor_may_take_focus`]：打开/新建后要判断
    /// 有没有浮层正在占着焦点，有就不抢。写侧仍是 `enter_busy` 的无条件 close。
    pub(crate) fn is_open(self, app: &Editpad) -> bool {
        match self {
            Backdrop::TabMenu => app.tab_context_menu.is_some(),
            Backdrop::EditorMenu => app.editor_context_menu,
            Backdrop::EncodingMenu => app.encoding_menu,
            Backdrop::EolMenu => app.eol_menu,
            Backdrop::Menubar => app.menu_bar_open.is_some(),
            Backdrop::Palette => app.palette_visible,
            Backdrop::ColumnEditor => app.column_editor_visible,
            Backdrop::Settings => app.settings_visible,
            Backdrop::Stats => app.stats_visible,
        }
    }

    /// 收起它（写侧与读侧同一份名单，所以「加了一类、收口少一类」无从发生）。
    pub(crate) fn close(self, app: &mut Editpad) {
        match self {
            Backdrop::TabMenu => app.tab_context_menu = None,
            Backdrop::EditorMenu => app.close_editor_context_menu(),
            Backdrop::EncodingMenu => app.close_encoding_menu(),
            Backdrop::EolMenu => app.close_eol_menu(),
            Backdrop::Menubar => app.menu_bar_open = None,
            Backdrop::Palette => {
                // P151：面板关掉要把输入焦点还给正文，否则中文输入法失效。
                // 幂等闸（与 `close_column_editor` 同款）：`enter_busy` 对
                // `Backdrop::ALL` 八个变体**无条件**各调一次 close，面板本来不在场
                // 时下面这句会把查找栏（它**不在**这份名单里）正拿着的焦点按回正文
                // ⇒ 正文以为自己持有焦点，同一个 IME 组字被两处消费。
                if std::mem::replace(&mut app.palette_visible, false) {
                    app.focus_editor();
                }
                // 历史面板的版本列表只在它打开期间有效；任何收起路径
                // （同模式再按、enter_busy、切页、关页）都清掉缓存。
                if app.palette_mode == PaletteMode::FileHistory {
                    app.history_versions.clear();
                }
            }
            Backdrop::ColumnEditor => app.close_column_editor(),
            Backdrop::Settings => app.close_settings_dialog(),
            Backdrop::Stats => app.close_stats(),
        }
    }

    /// 从**生产入口**把它开起来（只给表驱动用例：这一列同时自证「这类浮层本来就
    /// 开得起来」，否则在场标记一直是 false 也能让收口断言空过）。
    #[cfg(test)]
    pub(crate) fn open(self, app: &mut Editpad) {
        use crate::editor::{BlockSel, CursorPos};
        let msg = match self {
            Backdrop::TabMenu => Message::TabContextMenu(0),
            Backdrop::EditorMenu => Message::EditorContextMenu(120.0, 90.0),
            Backdrop::EncodingMenu => Message::ToggleEncodingMenu,
            Backdrop::EolMenu => Message::ToggleEolMenu,
            Backdrop::Menubar => Message::MenuToggled(0),
            Backdrop::Palette => Message::PaletteToggled(PaletteMode::Commands),
            Backdrop::Settings => Message::SettingsToggled,
            Backdrop::Stats => Message::StatsToggled,
            Backdrop::ColumnEditor => {
                // B9 的打开守卫要求「当前页有列块」：夹具照生产口径造一块
                app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
                    anchor: CursorPos { line: 0, col: 1 },
                    head: CursorPos { line: 1, col: 2 },
                });
                Message::ColumnEditorToggled
            }
        };
        let _ = app.update(msg);
    }
}
