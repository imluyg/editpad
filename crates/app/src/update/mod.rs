//! 消息分发与状态变更（P157 自单文件 `update.rs` 拆为目录：纯移动零行为变更）。
//!
//! 本文件保留：
//! * [`Message`] 总入口 [`Editpad::update`] 与按域分派；
//! * 标签/页的核心状态管理——新建、切换、脏标记、非空不变量收口
//!   （[`Editpad::ensure_nonempty_tabs`]）、待关闭状态机；
//! * 应用生命周期：`new` / CLI 续排 / `subscription` / 语言与字体应用 /
//!   设置与窗口几何落盘；
//! * 平台相关自由函数（资源管理器定位、外部打开）与 `tick_stream`。
//!
//! 分域 impl 见子模块：
//! * `edit`——编辑内核入口（按键/编辑操作分发、编辑总闸、列编辑器、热键捕获）
//! * `tabs`——标签开关与批量关闭
//! * `file`——打开/加载/保存/另存为/重命名、最近文件、自动保存、外部修改巡检
//! * `find`——查找/替换、查找全部、在文件中查找
//! * `settings`——设置弹窗、界面语言与字体切换
//!
//! 约定：子模块里的私有方法经 `pub(super)` 跨文件可见；共享导入在本文件
//! **`pub(crate)` 再导出**，否则子模块的 `use super::*` 拿不到（私有 `use`
//! 不跨模块传递）——与 `editor/core.rs` 的 Phase 2c 枢纽同款做法。

use super::settings_ui::SettingsPage;

pub(crate) use super::*;

// 按域拆分的 impl 块（P157：纯移动零行为变更；私有方法经 pub(super) 跨文件可见）
mod bookmarks;
mod edit;
// 测试直接驱动 `drive_manual_save` 验证保存前历史捕获/回滚；模块本身仍只在
// 本 crate 内可见。
pub(crate) mod file;
// A7：跨标签替换的正文上限常量由测试引用（夹具不许把同一个数字写第二遍），
// 所以这个子模块对全 crate 可见；模块内条目的可见性一律未变。
pub(crate) mod find;
mod history;
mod settings;
mod tabs;

// ---------- P149：周期节拍订阅（OS 线程独占睡眠 + async channel 桥接） ----------

/// 节拍种类：既描述间隔与产出消息，也充当订阅身份（`run_with` 的 data，
/// 内容变化即重键 → 旧流撤销、新流按新参数启动）。
///
/// 只收录**每拍必出声**的周期节拍；单实例转发轮询（P210）不属于这里——它
/// 空拍不出声，见 [`pending_open_stream`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TickKind {
    /// 光标闪烁 / 滚动条淡出快拍（间隔随淡出态切换）
    Caret { interval_ms: u64 },
    /// 周期快照心跳（间隔 = 设置值，5~120s）
    Heartbeat { interval_secs: u32 },
    /// 文件监视巡检（固定 2s）
    Monitor,
}

type TickStream = std::pin::Pin<Box<dyn iced::futures::Stream<Item = Message> + Send>>;

/// 节拍流（`run_with` 的 builder 需要 fn 指针 → 返回具名 boxed 流）。
///
/// 桥接线程独占 `thread::sleep`（自有 OS 线程，随便睡），经 async channel
/// `try_send` 投递；执行器 worker 只 `pending().await` 正确 async 停车，
/// 不再被整段睡眠占用。曾用 `Task::perform(async { thread::sleep })` 自我
/// 续期：caret/心跳/监视/转发轮询四条链常驻占死线程池 worker（futures
/// ThreadPool 规模 ≈ 核数），与加载/查找扫描共用时极端情形饿死表现为
/// 假死。注：`iced::time::every` 在本工程 feature 组合（thread-pool，无
/// smol/tokio）下是空实现，离线环境也无法引入 smol 依赖——故手写同语义
/// 桥接。缓冲写满丢拍不断链；订阅撤销后 try_send 失败，桥接线程自然退出。
/// 任务栏闪烁请求。⚠️ `request_user_attention(id, None)` 是**撤销**请求，
/// 不是「请求注意」；必须传 `Some(Critical)` 才会闪窗口/任务栏。
pub(crate) fn focus_attention() -> Option<iced::window::UserAttention> {
    Some(iced::window::UserAttention::Critical)
}

pub(crate) fn tick_stream(kind: &TickKind) -> TickStream {
    let (interval, message) = match *kind {
        TickKind::Caret { interval_ms } => (
            std::time::Duration::from_millis(interval_ms),
            (|| Message::CaretTick) as fn() -> Message,
        ),
        TickKind::Heartbeat { interval_secs } => (
            std::time::Duration::from_secs(u64::from(interval_secs)),
            (|| Message::SnapshotHeartbeatTick) as fn() -> Message,
        ),
        TickKind::Monitor => (
            std::time::Duration::from_secs(2),
            (|| Message::MonitorTick) as fn() -> Message,
        ),
    };
    Box::pin(stream::channel(
        4,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            std::thread::spawn(move || loop {
                std::thread::sleep(interval);
                match output.try_send(message()) {
                    Ok(()) => {}
                    // 丢拍不断链（UI 停顿瞬间缓冲写满）
                    Err(e) if e.is_full() => {}
                    // 订阅已撤销：线程自然收敛
                    Err(_) => break,
                }
            });
            std::future::pending::<()>().await
        },
    ))
}

/// 订阅身份：单实例转发轮询。
///
/// 载荷带「间隔 + 取货函数」有两个理由（P212）：① 测试能在自己的临时目录里
/// 跑完整周期，既验「空拍不发声」也验「到货必发声」，且**绝不碰真实实例目录**
/// （真机若开着另一个 Editpad 实例，往 %APPDATA 写批次文件会被它抢走）；
/// ② 生产口径下两者恒为 [`PENDING_OPEN_POLL`]，`run_with` 按内容哈希去重 →
/// 永不重键。
///
/// ⚠️ 只派生 `Hash`（订阅键的唯一用途），**不派生 `PartialEq`**：函数指针的
/// 地址比较没有可靠语义（clippy `unpredictable_function_pointer_comparisons`），
/// 一旦允许 `==` 就会有人拿它判等。
#[derive(Debug, Clone, Copy, Hash)]
pub(crate) struct PendingOpenPoll {
    pub(crate) interval_ms: u64,
    /// 一次取货：返回空表 = 本拍无事可做（不发任何消息）
    pub(crate) poll: fn() -> Vec<std::path::PathBuf>,
}

/// 生产用轮询参数（间隔沿用 P149 之前的 400ms 手感）。
pub(crate) const PENDING_OPEN_POLL: PendingOpenPoll = PendingOpenPoll {
    interval_ms: 400,
    poll: crate::single_instance::take_pending_open,
};

/// 单实例转发轮询流（P210，体检项 O-7②）。
///
/// 与 [`tick_stream`] 的区别是这条流**自己决定要不要出声**：
/// - 旧口径每 400ms 无条件投一条 `PendingOpenTick`，而握手目录绝大多数
///   时候是空的——空拍照样触发一次全窗 tiny-skia 重绘（≈2.5 次/秒的常驻
///   开销，纯白给）；
/// - 且「读目录 → rename 抢占 → 读 → 删」四步跑在 **UI 线程**上，
///   `%APPDATA` 落在漫游盘或 OneDrive 占位符上时会直接卡手。
///
/// 现在四步都在桥接线程里做，只有真取到路径才投一条消息。缓冲写满时**退避
/// 重试而不是丢拍**（与周期节拍相反）：路径已经从磁盘抢走，丢了就等于把用户
/// 双击的文件静默吞掉——那正是 P148 花两轮修过的一族症状。订阅撤除只发生在
/// 退出时，故重试不会与重键交错。
pub(crate) fn pending_open_stream(key: &PendingOpenPoll) -> TickStream {
    let interval = std::time::Duration::from_millis(key.interval_ms);
    let poll = key.poll;
    Box::pin(stream::channel(
        1,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            std::thread::spawn(move || loop {
                std::thread::sleep(interval);
                let paths = poll();
                if paths.is_empty() {
                    continue; // 空拍：一条消息都不发
                }
                let msg = Message::PendingOpenPaths(paths);
                loop {
                    match output.try_send(msg.clone()) {
                        Ok(()) => break,
                        Err(e) if e.is_full() => {
                            std::thread::sleep(std::time::Duration::from_millis(20))
                        }
                        // 订阅已撤销（退出）：随进程一起结束即可
                        Err(_) => return,
                    }
                }
            });
            std::future::pending::<()>().await
        },
    ))
}

impl Editpad {
    // ---------- 多标签访问器（P21） ----------

    /// 把启动计划落到**已经在场**的页上（issue #8）。
    ///
    /// 只做一件事：只读窗口把现有页全部上锁。为什么不在 `Default` 里做——
    /// 初始页由 `Default` 造，那时还不知道启动参数；`new()` 建好状态后补这一次。
    /// 幂等；非只读窗口是纯空转。
    pub(crate) fn apply_launch_defaults(&mut self) {
        if !self.launch.read_only {
            return;
        }
        for tab in &mut self.tabs {
            tab.editor.borrow_mut().read_only = true;
        }
    }

    /// 新建标签页的唯一出口：`Tab::empty()` + 套用全局字号设置。
    ///
    /// 历史教训（P43）：曾有多处直接用 `Tab::empty()` 建页——`EditorCore`
    /// 默认字号恒为 16，恢复会话/新建页/关光补页全部脱离设置里的字号，
    /// 表现为「调到 24 生效、重启后字体回到原大小，但设置面板仍显示 24」
    /// （恢复路径整体替换 tabs，boot 仅对首个默认页应用过字号）。
    /// 今后凡「新建页」一律走这里；boot 首帧仍显式 set_font_size 兜底
    /// （fresh_tab 幂等，重复应用无害）。
    pub(crate) fn fresh_tab(&mut self) -> Tab {
        let tab = Tab::empty();
        // issue #8：只读窗口的新页（含装载占位页）从出生就锁着。三处应用点之一，
        // 另两处是 `apply_launch_defaults`（初始页）与 `Loaded` 结算（每次装载）。
        if self.launch.read_only {
            tab.editor.borrow_mut().read_only = true;
        }
        // 设置里的字号可能未归一（旧配置/手改），与 boot 同一 clamp 规则
        tab.editor
            .borrow_mut()
            .set_font_size(editor::normalize_font_size(self.settings.font_size));
        // 第 64 轮：不可见字符标记与字号同口径下发（fresh_tab 幂等）
        tab.editor.borrow_mut().set_invisibles(
            self.settings.show_whitespace,
            self.settings.show_line_endings,
        );
        // 第 73 轮 ⑯：自动换行（软换行）同口径下发（fresh_tab 幂等）
        tab.editor
            .borrow_mut()
            .set_word_wrap(self.settings.word_wrap);
        // P132：缩进参考线 / 右缘标尺同口径下发（fresh_tab 幂等）
        tab.editor
            .borrow_mut()
            .set_indent_guides(self.settings.indent_guides);
        tab.editor
            .borrow_mut()
            .set_edge_column(self.settings.edge_column);
        // M2/I2：缩进宽度与 Tab 形态同口径下发（fresh_tab 幂等）。页面持
        // 「生效值」；新建页、会话恢复页都经这里，不能只靠设置弹窗时补。
        tab.editor.borrow_mut().set_tab_settings(
            self.settings.effective_tab_width(),
            self.settings.tab_behavior,
        );
        // B12：变更历史边条同口径下发（fresh_tab 幂等；漏下发会让新标签页
        // 永远没有边条，而设置页仍显示开启）
        tab.editor
            .borrow_mut()
            .set_change_strip(self.settings.change_history_strip);
        // P154：行号栏字体族与字号同口径下发（fresh_tab 幂等；漏下发会让
        // 新页行号回落到正文字体，与既有页观感不一致）
        tab.editor
            .borrow_mut()
            .set_gutter_font(self.gutter_font_family.map(fonts::family_font));
        {
            let mut ed = tab.editor.borrow_mut();
            ed.set_high_contrast(self.high_contrast.is_some());
            ed.set_reduce_motion(self.reduce_motion);
        }
        tab
    }

    /// M2/I2：把当前全局缩进偏好解析为页面生效值并下发给所有已开页。
    /// 只写 `EditorCore` 的两个设置字段，不碰正文/脏态/撤销栈/缓存；
    /// 设置宽度/形态的两条处理臂共用这一处，避免新页与旧页各读一份。
    pub(crate) fn sync_tab_settings_to_tabs(&mut self) {
        let tab_width = self.settings.effective_tab_width();
        let tab_behavior = self.settings.tab_behavior;
        for tab in &self.tabs {
            tab.editor
                .borrow_mut()
                .set_tab_settings(tab_width, tab_behavior);
        }
    }

    /// 进入 busy（对话框/IO 互斥）。P39 浮层化后的新约束：同时收起
    /// 右键菜单浮层——它的透明背板会挡住整窗点击，busy 期间不能留它挡道
    /// （旧内嵌面板无此问题，故此前各 busy 置位点都无需理会菜单态）。
    ///
    /// ⚠️ P356：清单里**必须**包含每一类带整窗背板的浮层。正文右键菜单（P308）
    /// 是在这条收口写完之后才加进来的，当时没登记 ⇒ 菜单挂着时进 busy，背板照旧
    /// 挡整窗点击、busy 结束后菜单还悬在旧坐标上。
    /// ⚠️ P366（池 ③）：同一格又漏了四类（菜单栏／命令面板／列编辑器／设置弹窗），
    /// 因为"数全"这件事由这里的一份手写清单和用例里的另一份手抄名单各自维持——两份
    /// 都可能少一类。现在名单收成一处 `Backdrop::ALL`，读与收同一个来源：加一类带
    /// 整窗背板的浮层只可能在那一处登记，而表驱动用例
    /// `every_backdrop_in_the_production_list_yields_to_busy` 枚举的正是它。
    /// （判据是"有没有整窗背板"，不是"数据属于哪一页"——后者归 `set_active_tab` 管，
    /// 那里 P336 已裁决状态栏两个菜单不带页专属数据、切页时不收。）
    pub(crate) fn enter_busy(&mut self) {
        self.busy = true;
        for backdrop in Backdrop::ALL {
            backdrop.close(self);
        }
    }

    /// 当前激活标签页。
    pub(crate) fn tab(&self) -> &Tab {
        &self.tabs[self.active_tab]
    }

    /// 当前激活标签页（可变）。
    pub(crate) fn tab_mut(&mut self) -> &mut Tab {
        let i = self.active_tab;
        &mut self.tabs[i]
    }

    /// 活动页句柄的长期引用（跨语句借用走 `cur_handle` 字段；
    /// 单表达式内的临时借用也可用 [`Self::cur`]）。
    fn cur(&self) -> EditorHandle {
        self.cur_handle.clone()
    }

    /// 为第 `idx` 页分配未命名序号。P25 原为「全局单调、不复用」——用户
    /// 复报关一个未命名页序号就爬一级（关 3 出 4、关 4 出 5），改为
    /// **最小空闲复用**（P168）：取未被任何打开页占用的最小正整数。
    /// 同名歧义防护不变：同号页在打开页集合内唯一；未命名草稿的会话
    /// 快照按代次+页下标命名（snapshot::page_file_name），磁盘上不存在
    /// 「未命名N」文件，复用号码无落盘冲突。`untitled_next` 仍随快照
    /// 维护（格式兼容），赋号不再消费。
    pub(crate) fn assign_untitled_num(&mut self, idx: usize) {
        let used: std::collections::HashSet<u64> =
            self.tabs.iter().filter_map(|t| t.untitled_num).collect();
        let n = (1u64..).find(|n| !used.contains(n)).unwrap_or(1);
        if let Some(tab) = self.tabs.get_mut(idx) {
            tab.untitled_num = Some(n);
        }
    }

    /// 保证标签页集合非空：删页后若已空，补一个干净未命名页。
    /// 返回补出来的新页下标（原本非空时为 `None`）。
    ///
    /// ## 不变量：`tabs` 恒非空
    /// `set_active_tab` / `refresh_cur_handle` 用 `len() - 1` 钳制，
    /// `SwitchTabNext` / `SwitchTabPrev` 用 `% len()` 回绕——空集会
    /// 分别导致**下溢**与**除零**。此前由三处删页点各自手写
    /// `if self.tabs.is_empty() { … }` 守卫维护，属重复实现：新增第四处
    /// 删页一旦漏写即 panic，且编译器无从提示。现统一收口到本函数，
    /// 三处删页点必须都走它（回归测试 `tabs_stay_nonempty_after_closing_last`
    /// 钉住该契约）。
    pub(crate) fn ensure_nonempty_tabs(&mut self) -> Option<usize> {
        // 只读历史副本不算普通会话页：若页集合只剩副本，也补一个普通未命名页，
        // 保证始终存在可编辑的活动落点与非空的会话清单。
        if self.tabs.iter().any(|t| t.history_preview.is_none()) {
            return None;
        }
        let tab = self.fresh_tab();
        self.tabs.push(tab);
        Some(self.tabs.len() - 1)
    }

    /// 切换活动页并同步长期别名（所有 active_tab 变更必须经此或
    /// [`Self::refresh_cur_handle`])。
    ///
    /// 换页即作废命中表：`matches` 是**每窗口**的状态，而正文与视口高亮层是
    /// **每页**的——留着上一页的表，Enter／「替换当前」会拿外地坐标动这一页
    /// （第 213 轮的用例 `fif_goto_to_another_tab_voids_the_previous_pages_hit_table`
    /// 量到的正是这一格）。改前这句话由四条用户切页路径各手写一遍
    /// `cancel_find_scan()`，而 `FifGoto` 跳页那条漏了 ⇒ 收进唯一入口，
    /// 从此不可能各守一边。
    ///
    /// 换页同样作废**绑在活动页上的浮层**（P336，同一形状的第二格）：它们的
    /// 待执行意图都属于「打开它那一刻的那一页」——列编辑器对话框要写的列块属于
    /// 旧页（留着对话框再按 Enter 会把旧页草稿生成的内容插进新页，还把它置脏，
    /// 开着自动保存时两秒后连新页磁盘上那份一起被覆写）；正文右键菜单锚在旧页的
    /// 坐标上、菜单项动的却是新页；标签右键菜单带的是旧页下标。改前只有
    /// NewTab／SwitchTabNext／SwitchTabPrev／SwitchTab 四条路径各手写一句收标签菜单，
    /// 另两个浮层无人理会，而 `FifGoto`／`start_loading` 两条路径连这一句都没有
    /// ⇒ 一并收进本函数。
    /// **只收浮层，不代做编辑**：旧页的列块与对话框草稿都保留。
    pub(crate) fn set_active_tab(&mut self, idx: usize) {
        let next = idx.min(self.tabs.len() - 1);
        // 活动页永远指向已载入页：切到待载入页时先尝试载入（预算不足或读取
        // 失败只留提示条，当前活动页不变）。载入成功后再次进入本函数走普通切换。
        if self.tabs[next].is_deferred() {
            let tab_id = self.tabs[next].id;
            self.try_load_deferred(tab_id, false);
            return;
        }
        // 状态栏回声（保存失败、已重命名、上一页命令结果…）属于产生它的那页：
        // 真正换页就作废，不能挂在新页上冒充本次操作结果；同下标重激活原样保留。
        let page_changed = next != self.active_tab;
        self.active_tab = next;
        self.cur_handle = self.tabs[self.active_tab].editor.clone();
        // 文件历史面板的数据源绑定当前页：换页即收起并作废，不能把旧页版本
        // 留到新页上执行。
        if page_changed && self.palette_mode == crate::state::PaletteMode::FileHistory {
            crate::state::Backdrop::Palette.close(self);
        }
        // 走唯一出口：对话框带走了键盘焦点，换页把它关掉的同时必须还给**新页**正文
        self.close_column_editor();
        self.close_editor_context_menu();
        self.tab_context_menu = None;
        // 状态栏那两格弹层同一条腿：它们渲染的是「当下这一页」的编码与行尾，
        // 菜单项（`SaveWithEncoding`／`ConvertEol`）动的也是当下那一页。留着它
        // 换页 ⇒ 点一下把**另一页**的文件按错编码写盘（或整篇改写行尾并置脏、
        // 排一次自动保存）。P376 那条「浮层对账」名单当时只数了带 id 的三个，
        // 这两个裸 bool 因为「没有 id 可对」而被整族漏掉——现在它们带上了所属页。
        self.close_encoding_menu();
        self.close_eol_menu();
        // P398：统计卡片读的是旧页的正文，换页即作废（与列编辑器同一条腿）
        self.close_stats();
        self.cancel_find_scan();
        // 命中表是**每文档**的窗口级数据（P213 的作废理由），切页后空表
        // 不等于"新文档没命中"。查找栏还开着且有查询 ⇒ 在新页上补扫一次；
        // 目录模式（FIF）不在此列（那套结果与页无关）。
        if self.find_visible && !self.find_query.is_empty() && !self.fif_visible {
            self.find_rescan_pending = true;
        }
        if page_changed {
            self.clear_status();
        }
    }

    /// 与 tabs 对齐刷新别名（增删页后调用）。
    pub(crate) fn refresh_cur_handle(&mut self) {
        self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        self.cur_handle = self.tabs[self.active_tab].editor.clone();
    }

    /// 移除页之后的活动页归位（P368）：被抽掉的那些下标里，凡是**在当前页之前**的，
    /// 当前页下标都要跟着左移一格，否则同一个下标指向的是下一页那份文档——用户关掉
    /// 旁边的页，自己的页就悄悄换了（正文／滚动／撤销栈都是另一页的）。
    ///
    /// 三条移除出路共用这一句（`close_tab_now`／`close_tabs_now`／恢复链的
    /// `drop_restore_placeholder`）。原先它们各自只调 [`Self::refresh_cur_handle`]，
    /// 而那只钳制上界：只有"活动页正好是末页"时钳制会碰巧落对，所以这一半场景
    /// 长期看不出来。活动页自己被移除时 `removed` 里没有比它更小的项要算，行为与
    /// 改前一致（落到邻页）。
    ///
    /// 活动页被移除也是一次换页，且不经过 `set_active_tab`：旧页的一次性状态栏
    /// 回声（保存失败等）必须一并作废；只移除后台页时当前页身份没变，状态保留。
    pub(crate) fn realign_active_after_removal(&mut self, removed: &[usize]) {
        let active_removed = removed.contains(&self.active_tab);
        let below = removed.iter().filter(|&&i| i < self.active_tab).count();
        if self.tabs.is_empty() {
            let tab = self.fresh_tab();
            self.tabs.push(tab);
        }
        let mut candidate = self
            .active_tab
            .saturating_sub(below)
            .min(self.tabs.len() - 1);
        // 不变量：活动页必须是已载入页。关掉当前页后若落到待载入邻居上，
        // 先向后、再向前找最近的已载入页；一个都没有就补一个空页并激活。
        if self.tabs[candidate].is_deferred() {
            let forward = (candidate..self.tabs.len()).find(|&i| !self.tabs[i].is_deferred());
            let backward = (0..candidate).rev().find(|&i| !self.tabs[i].is_deferred());
            match forward.or(backward) {
                Some(i) => candidate = i,
                None => {
                    let tab = self.fresh_tab();
                    self.tabs.push(tab);
                    candidate = self.tabs.len() - 1;
                }
            }
        }
        self.active_tab = candidate;
        self.refresh_cur_handle();
        if active_removed {
            self.clear_status();
        }
        // 提示条指向的待载入页已经不在：收起。
        if let Some(prompt) = self.deferred_prompt {
            if !self.tabs.iter().any(|t| t.id == prompt.tab_id) {
                self.deferred_prompt = None;
            }
        }
    }

    /// 恢复队列里存的是**规划期记下的落点下标**（`view/restore.rs` 按 `tabs.len()`
    /// 记的），所以页集合一变小，这份下标就整体失真：不平移的话排队页会落进别人的
    /// 槽位（内容/路径/编码标签全不对），或者越界——`register_load_job` 把越界折成
    /// `tab_id = 0`，装载结果被丢弃分支吃掉＝**那一页静默不开、也不报失败**。
    /// 每一条真的移除了页的出路都要过这里（与 [`Self::realign_active_after_removal`]
    /// 同一条纪律）：`close_tab_now`／`close_tabs_now`／恢复链丢占位页那三条漏斗。
    ///
    /// 目标页自己被关掉的那一条**作废**而不是改投别处：用户关的就是那一页，
    /// 把它的文件塞进幸存页的槽位是凭空造出一份他没要过的内容。
    pub(crate) fn shift_restore_queue_after_removal(&mut self, removed: &[usize]) {
        self.restore_queue.retain(|e| !removed.contains(&e.tab));
        for entry in &mut self.restore_queue {
            entry.tab -= removed.iter().filter(|&&r| r < entry.tab).count();
        }
        // M11：队列除了被"结算"排空，还可能被上面这句 retain **抽空**——用户在这条链
        // 挂起期间（P218 那个形状：通道被用户自己的装载占着）用 Ctrl+W 关掉还没落地的
        // 排队页。那一路上原本再没有别人叫 `finish_restore_summary` ⇒ 规划期就计入的
        // 「N 页未能恢复原内容」一个字都不说，用户以为整份会话都回来了。
        // 判据用派生量 [`Editpad::restore_outstanding`]（队列＋在途的那一个恢复任务）：
        // 归零＝链子真到头；还有恢复任务在途时不抢话，留给那一次 Loaded 交付。
        // 重复调用无害——`finish_restore_summary` 交付即把两个计数清零。
        if self.restore_outstanding() == 0 {
            self.finish_restore_summary();
        }
    }

    /// 任一标签页有未保存改动（窗口关闭确认的聚合口径）。
    pub(crate) fn any_dirty(&self) -> bool {
        self.tabs.iter().any(|t| t.dirty)
    }

    /// 第 `idx` 页的路径（存在该页时）。
    fn path_of_tab(&self, idx: usize) -> Option<PathBuf> {
        self.tabs.get(idx).and_then(|t| t.path.clone())
    }

    /// 第 64 轮：命名页关闭时进「上次关闭」记忆栈（会话内，最近期在前；
    /// 连续重复只保最近一位），容量 10 截断。单页/批量两条移除漏斗
    /// 都要在移除前调用。
    fn remember_closed_tab(&mut self, idx: usize) {
        if let Some(tab) = self.tabs.get(idx) {
            if let Some(p) = &tab.path {
                if self.closed_stack.first().map(|f| f == p).unwrap_or(false) {
                    return;
                }
                self.closed_stack.insert(0, p.clone());
                self.closed_stack.truncate(10);
            }
        }
    }

    /// P146：推进清单**意图**代次（＝置「过期」）。心跳派发时把代次随载荷带走，
    /// 成功回报只在代次未变时才推进已提交代次——在途心跳期间的结构变化（关页）
    /// 不会被人写出的旧清单「洗白」。
    pub(crate) fn touch_manifest_stale(&mut self) {
        self.manifest_rev += 1;
    }

    /// S-3：内存态是否比最近一次已提交的清单更新。原先这是一个独立布尔标记，
    /// 与 `manifest_rev` 各记一份账——两者可以互相矛盾（标记被清而代次已前进），
    /// 现在过期与否只由代次差推出，矛盾在类型上不再可能。
    pub(crate) fn manifest_stale(&self) -> bool {
        self.manifest_committed_rev != self.manifest_rev
    }

    pub(crate) fn new(launch: LaunchPlan, cli_files: Vec<PathBuf>) -> (Self, Task<Message>) {
        // P33：先把 Family::Monospace 的解析目标钉到 CJK 等宽候选（幂等、
        // 进程内一次）——必须发生在首帧排版之前，否则排版缓存里已固化的
        // 逐字回退不会重排
        apply_default_cjk_mono_pin();
        // P355：读配置**分档**——「文件在却读不出」不能等同于「没有配置文件」
        // （旧形状把两者收敛成同一份默认偏好，而窗口几何本次启动就把它写回磁盘）
        let config = editpad_core::Settings::config_path();
        let settings_read = match &config {
            Some(path) => editpad_core::Settings::load_from_checked(path),
            None => editpad_core::SettingsRead::Absent,
        };
        let mut settings = settings_read.clone().into_settings();
        // P62：热键重映射表消毒——动作 id 不在注册表中的条目删除
        // （core 只做组合串格式归一，动作清单是 app 层知识）
        sanitize_hotkeys(&mut settings);
        // P34：枚举系统字体清单（P33 钉字之后，同一 fontdb 全局），并解析
        // 配置的字体——未安装时只回退本次渲染并提示一次，**不抹掉配置**
        // （重装字体后自动恢复用户意图）。
        let available_fonts = enumerate_available_families();
        let (active_font_family, configured_font_missing) =
            resolve_startup_font(settings.font_family.as_deref(), &available_fonts);
        // P154：UI 字体（按界面语言解析）与行号位等宽字体——两者都与正文族
        // 解耦；候选全未命中则 None（UI 回落 iced 默认、行号回落 UI 字体），
        // 不引入失败模式。
        let ui_font_family = pick_ui_font_family(settings.language, &available_fonts)
            .map(|name| leak_font_family(name.to_owned()));
        let gutter_font_family =
            pick_gutter_font_family(&available_fonts).map(|name| leak_font_family(name.to_owned())); // P29：快照总开关关闭时清空存量快照区——只关开关不清数据等于没关
                                                                                                     // （对齐 P20「记住最近文件」先例）
        if launch.restores_session() && !settings.enable_snapshots {
            if let Some(dir) = editpad_core::snapshot::snapshot_dir() {
                editpad_core::snapshot::clear_session(&dir);
            }
        }
        let system_dark = crate::system_appearance::initial_system_dark();
        let high_contrast = crate::system_appearance::current_high_contrast();
        let reduce_motion = crate::system_appearance::current_reduce_motion();
        let dark_mode = match settings.theme.as_str() {
            editpad_core::settings::THEME_DARK => true,
            editpad_core::settings::THEME_SYSTEM => system_dark,
            _ => false,
        };
        // 设置里的字号可能未归一（旧配置/手改），boot 时按同一规则 clamp
        let font_size = editor::normalize_font_size(settings.font_size);
        let mut state = Self {
            launch,
            settings,
            dark_mode,
            system_dark,
            high_contrast,
            reduce_motion,
            available_fonts,
            active_font_family: active_font_family.map(leak_font_family),
            ui_font_family,
            gutter_font_family,
            ..Self::default()
        };
        // issue #8：只读窗口的第一页是 `Default` 造的那一页（那时还不知道启动
        // 计划），状态建好之后补一次；`fresh_tab` 与 `Loaded` 结算是另外两处。
        state.apply_launch_defaults();
        // M2/I2：boot 初始页走 Self::default() 的 Tab::empty()，不经过 fresh_tab；
        // 在这里同口径补下发，后续建页/恢复页各自经 fresh_tab。
        state.sync_tab_settings_to_tabs();
        state.refresh_theme();
        {
            let mut ed = state.cur_handle.borrow_mut();
            ed.set_font_size(font_size);
            // P154：行号栏字体按解析出的等宽族（None = 回落 UI 字体）
            ed.set_gutter_font(gutter_font_family.map(fonts::family_font));
            // 外观设置与 fresh_tab 同口径兜底：boot 初始页走 Self::default()
            // 的 Tab::empty()、不经过 fresh_tab——漏下发则「重启后自动换行/
            // 空白标记失效但设置里仍显示勾选」（用户实测：启动加载的文件
            // 不折行、水平滚动条照旧出现，手动重勾一次才恢复）
            ed.set_invisibles(
                state.settings.show_whitespace,
                state.settings.show_line_endings,
            );
            ed.set_word_wrap(state.settings.word_wrap);
            // P132：同口径兜底（漏下发则重启后参考线/标尺失效但设置仍显示开启）
            ed.set_indent_guides(state.settings.indent_guides);
            ed.set_edge_column(state.settings.edge_column);
            // B12：首页同口径兜底（它不走 fresh_tab，漏这里重启后边条不亮）
            ed.set_change_strip(state.settings.change_history_strip);
        }
        if configured_font_missing {
            if let Some(name) = state.settings.font_family.as_deref() {
                state.status = format!(
                    "{}{name}{}",
                    editpad_core::Key::StFontMissing.text(state.settings.language),
                    editpad_core::Key::StFontMissingSuffix.text(state.settings.language)
                );
            }
        }
        // P149：caret 闪烁 / 快照心跳的节拍链已改为订阅时钟驱动（见
        // subscription 的 tick_stream），boot 不再起 Task 睡眠链。
        // P30：启动会话恢复——读清单重建标签；命名干净页经加载管线回填。
        // 开关判定在 boot_restore 内部（关闭 = 空白启动 + 存量清场）。
        // P103：命令行文件（资源管理器双击 / 「打开方式」/ 多选打开）——
        // 用户意图优先于会话恢复：跳过恢复（快照原封留存，下次无参数
        // 启动仍可恢复），文件经打开管线加载。首个文件在 boot 期同步
        // 登记（只改状态，加载流由 subscription 依据 active_load 重建
        // 接管——与拖拽同一条已验证通路）；其余文件留 pending_cli，
        // 每个 Loaded 结算后由 update 内的同步续排弹出下一个。全程不
        // 依赖 boot 任务的消息投递（iced 0.14 实测：boot 任务「立即
        // 输出」在窗口创建初期丢失，CaretTick 类延时输出正常；详见
        // 归档第 79 轮）。
        let (mut state, boot_task) = if cli_files.is_empty() {
            // issue #8：Secondary（显式启动模式）不恢复会话——空白窗口。
            // 数据不删：Primary 的清单原封留着，下次普通启动照旧恢复。
            let task = if state.launch.restores_session() {
                state.boot_restore()
            } else {
                Task::none()
            };
            (state, task)
        } else {
            // 带文件参数启动：保留旧快照并可追加恢复，不能直接让心跳/正常退出
            // 把旧清单覆盖掉；先把待恢复会话挂起（心跳与快照直退都会冻结）。
            state.offer_pending_session_on_cli_start();
            state.boot_cli_kickoff(cli_files);
            (state, Task::none())
        };
        // P355：坏配置的留痕＋提示。**排在会话恢复之后**是刻意的：同一拍里若还撞上
        // 坏会话清单，那条讲的是崩前的工作、更值钱，本条就让位（原文照样留档）。
        if let Some(path) = config.as_ref() {
            state.note_unreadable_config(path, &settings_read);
        }
        // 单实例转发轮询：已运行实例经实例目录的批次文件接收第二实例
        // 递来的待开文件（双击文件而实例已在跑 = 新标签页打开而非弹窗）。
        // P149：轮询节拍已改订阅时钟驱动（见 subscription），boot 不再起链。
        // 注：窗口标题栏图标（第 76 轮用户点单）在 main() 的
        // `.window(Settings { icon })` 声明期下发（见 window_title_icon）
        // 系统明暗的 iced 事件订阅负责后续变化；启动时再主动取一次，
        // 让非 Windows 平台无需等到用户切换系统外观才进入跟随状态。
        let boot_task = Task::batch([
            boot_task,
            iced::system::theme().map(Message::SystemThemeChanged),
        ]);
        (state, boot_task)
    }

    /// P103：boot 期把命令行文件清单转成打开链路的初始状态——
    /// 首个文件**同步登记**加载任务（active_load/busy 只是状态变更，
    /// 加载流由 boot 后的 subscription 依据 active_load 重建自动接管，
    /// 与拖拽同一通路）；其余文件进 pending_cli 队列，由每个 Loaded
    /// 结算后的同步续排（[`Message::OpenNextCliFile`]）串行弹出。
    /// 纯状态操作，可在事件循环启动前安全调用。
    pub(crate) fn boot_cli_kickoff(&mut self, cli_files: Vec<PathBuf>) {
        debug_assert!(!cli_files.is_empty(), "空清单不应走到本函数");
        let mut rest = cli_files;
        let first = rest.remove(0);
        let tab = self.target_tab_for_open();
        // start_loading 返回恒为 none（登记即完成；加载流归订阅接管）
        let _ = self.start_loading(first, tab);
        self.pending_cli = rest.into();
    }

    /// P151：把输入焦点交给应用内文本框（查找/替换、标签重命名、命令面板）。
    ///
    /// **正文编辑器必须同步交出焦点**：编辑器核心的 `focused` 只在鼠标按下
    /// 时更新（`pointer_focus`），程序化聚焦不经过鼠标 → 编辑器仍以为焦点
    /// 在自己身上，同一个 IME 组字事件被两处消费：预编辑串在文本框与正文
    /// 各画一份（用户复现「怎么有两个」），**上屏文本还会被编辑器吃进文档**
    /// （在查找框里打中文 = 改正文）。交出焦点 = `pointer_focus(false)`
    /// （清残留组字 + 打断打字组）。
    pub(crate) fn focus_text_field(&mut self, id: iced::widget::Id) -> Task<Message> {
        self.cur_handle.borrow_mut().pointer_focus(false);
        iced::widget::operation::focus(id)
    }

    /// P151：文本框类 UI 关闭后把输入焦点还给正文（IME 组字恢复可用）。
    /// 鼠标点在正文里的情形由控件自身的 `pointer_focus(true)` 覆盖，二者等价。
    pub(crate) fn focus_editor(&mut self) {
        self.cur_handle.borrow_mut().pointer_focus(true);
    }

    /// 把主窗口从最小化恢复并前置。
    ///
    /// `Task::batch` 不保证两个窗口动作的先后，而 winit 的 `focus_window`
    /// 在窗口最小化时**直接 no-op**（`is_minimized` 分支跳过）⇒ 先
    /// `minimize(false)`，再用一次性 60ms 延时补 `gain_focus`。只做一次，
    /// 不是常驻睡眠链。
    fn raise_main_window(&self, id: window::Id) -> Task<Message> {
        let delayed = Task::perform(
            async {
                std::thread::sleep(std::time::Duration::from_millis(60));
            },
            move |_| Message::FocusMainWindow(id),
        );
        Task::batch([iced::window::minimize(id, false), delayed])
    }

    fn focus_main_window(&self, id: window::Id) -> Task<Message> {
        Task::batch([
            iced::window::gain_focus(id),
            iced::window::request_user_attention(id, focus_attention()),
        ])
    }

    /// 打开/新建后能不能把输入焦点还给正文。
    ///
    /// 判据是「没有任何文本框/浮层在占焦点」：八个整窗背板浮层 + 查找栏 +
    /// 转跳栏 + 标签重命名 + 热键录键。任一在场就不动焦点——否则打开文件的
    /// 同时会把用户正在输入的内容踢回正文（IME 尤其明显）。
    pub(crate) fn editor_may_take_focus(&self) -> bool {
        !Backdrop::ALL.iter().any(|b| b.is_open(self))
            && !self.find_visible
            && !self.goto_visible
            && self.renaming_tab.is_none()
            && self.hotkey_capture.is_none()
    }

    /// 关闭列编辑器对话框的**唯一出口**：连同输入焦点一起还给正文。
    ///
    /// 为什么收成一处：本仓反复的"清除点散在各出路"那一族（P303／P336／P345／
    /// P354／P367／P389）。关掉这一栏的写点现量五处＝开关消息的关支、
    /// `KeyPressed` 的 Esc 臂、确认成功、`enter_busy` 遍历 `Backdrop::ALL`、
    /// `set_active_tab` 的浮层作废。接了键盘焦点之后"还焦点"每一条都得走——
    /// 漏一条就是对话框已经关了而正文仍持有 `pointer_focus(false)`
    /// ＝中文输入法在正文里失效（P151 原文那个症状）。
    ///
    /// ⚠️ 幂等判据不是防御性摆设：`enter_busy` 对 `ALL` 八个变体**无条件**各调一次
    /// `close`，少了这道"本来不在场就什么都不做"的闸，等于每次进 busy 都把焦点
    /// 按回正文——那会夺走查找栏（它**不在**这份名单里）正拿着的焦点。
    pub(crate) fn close_column_editor(&mut self) {
        self.column_editor_tab = None;
        if !std::mem::replace(&mut self.column_editor_visible, false) {
            return;
        }
        self.focus_editor();
    }

    /// P398：关闭文档统计卡片的唯一出口。
    ///
    /// 卡片没有输入框、不接管键盘焦点，所以只清三份账（可见性、快照、所属页）。
    /// 与 [`Self::close_column_editor`] 一样是幂等的：`enter_busy` 对
    /// `Backdrop::ALL` 无条件各调一次，本来不在场就得什么都不做。
    pub(crate) fn close_stats(&mut self) {
        self.stats_snapshot = None;
        self.stats_tab = None;
        self.stats_visible = false;
    }

    /// P398：按当前活动页现算一份统计读数——只在卡片打开那一刻调用。
    ///
    /// 整份文档统计是 O(n)，绝不放进每帧的 `view()`：卡片打开期间是模态的，
    /// 正文改不了，这份读数到关卡片为止都成立。
    pub(crate) fn compute_stats_snapshot(&self) -> StatsSnapshot {
        let ed = self.cur_handle.borrow();
        let doc_stats = editpad_core::TextStats::of_document(&ed.doc);
        let selection = ed.selection_offsets().filter(|(s, e)| s < e).map(|(s, e)| {
            let stats = editpad_core::TextStats::of_document_range(&ed.doc, s, e);
            // 选中行数按"触及行"计：末字符落在哪一行就算到哪一行
            //（e 是开区间，减一才是选区最后一个字符）。
            let first = ed.doc.char_to_line(s);
            let last = ed.doc.char_to_line(e.saturating_sub(1));
            (stats, last.saturating_sub(first) + 1)
        });
        StatsSnapshot {
            doc: doc_stats,
            selection,
        }
    }

    /// 正文右键菜单的**唯一**关闭出口（与 [`Self::close_column_editor`] 同款）：
    /// 收起浮层的同时作废「它属于哪一页」那份记账。改前五处各自手写
    /// `editor_context_menu = false`，记账这种东西一手写就会漏一手写。
    pub(crate) fn close_editor_context_menu(&mut self) {
        self.editor_context_menu_tab = None;
        self.editor_context_menu = false;
    }

    /// 状态栏编码菜单的唯一收起出口（在场标记与所属页一起清，不留半份账）。
    pub(crate) fn close_encoding_menu(&mut self) {
        self.encoding_menu_tab = None;
        self.encoding_menu = false;
    }

    /// 状态栏行尾菜单的唯一收起出口，理由同 [`Self::close_encoding_menu`]。
    pub(crate) fn close_eol_menu(&mut self) {
        self.eol_menu_tab = None;
        self.eol_menu = false;
    }

    /// 消息总入口：按域分派到 `update_editor` / `update_tabs` / `update_file` /
    /// `update_find` / `update_settings` / `update_menus` / `update_session`。
    ///
    /// ## 递归重入约束（改动前必读）
    /// 本函数会被**同步递归调用**——剪切/粘贴、列编辑器确认、CLI 文件续排
    /// 等路径都靠它继承置脏与自动保存调度（当前 8 处调用点）。编辑器状态存
    /// 在 `Rc<RefCell<EditorCore>>` 里，所以**递归调用点必须落在借用作用域
    /// 之外**：若在 `borrow()` / `borrow_mut()` 仍存活时重入，之后任何
    /// `borrow_mut()` 都会 panic（`already mutably borrowed`），而栈回溯离
    /// 现场很远、极难定位。现有调用点均为安全形态——形如
    /// `let t = self.cur_handle.borrow().x();` 的临时借用在语句末即释放，
    /// 递归发生在借用期之外；**新增递归调用时请照此办理**。
    ///
    /// 调试构建会在入口自检一次（见下方断言），把这类问题暴露在最近的位置。
    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        // 入口自检：持有 editor 借用时重入 = 后续必然 panic。探测守卫在
        // 表达式结束即丢弃，不改变借用状态；发布构建零开销。
        debug_assert!(
            self.cur_handle.try_borrow_mut().is_ok(),
            "update 不得在持有 editor 借用时被调用——递归重入必须落在借用作用域之外"
        );
        let task = match &message {
            // ---------- 编辑器/剪贴板/光标/预览/高亮铺路 ----------
            Message::Edit(..)
            | Message::ToggleOverwrite
            | Message::ToggleReadOnly
            | Message::EditorNavChanged
            | Message::CopyRequested
            | Message::CutRequested
            | Message::PasteRequested
            | Message::Pasted(..)
            // P319：剪贴板历史取用（与复制/剪切同域，历史账目也在此维护）
            | Message::ClipPick(..)
            // 档3：手动指定本页语法（只换高亮器、不动文档）
            | Message::SyntaxPick(..)
            // 档3b：取消这一类文件的手动指定
            | Message::SyntaxAutoDetect
            | Message::KeyPressed(..)
            | Message::HighlightPaveNeeded
            | Message::FormatJson
            | Message::HlPaveProgress(..)
            | Message::HlPaved(..)
            | Message::CaretTick
            | Message::PreviewToggled
            | Message::MdCopyCode(..)
            | Message::MdJumpToHeading { .. }
            | Message::MdHeadingPalette
            | Message::MdCodeLangPalette
            | Message::MdPreviewScrolled { .. }
            | Message::StatsToggled
            | Message::CursorMoved(..)
            | Message::EditorBodyPressed
            // P308：正文右键菜单（开关 + 菜单项转交，转交后仍回本函数分发）
            | Message::EditorContextMenu(..)
            | Message::EditorContextMenuClosed
            | Message::EditorCtxCommand(..)
            | Message::ViewportResized(..) => self.update_editor(message),
            // ---------- 标签页/右键菜单/批关 ----------
            Message::OpenContainingFolder
            | Message::CopyFilePath(..)
            | Message::CopyFileName(..)
            | Message::ReopenLastClosedFile
            | Message::NewTab
            | Message::TabStripBlankPressed
            | Message::SwitchTabNext
            | Message::SwitchTabPrev
            | Message::SwitchTab(..)
            | Message::CloseTabRequest
            | Message::ConfirmCloseTabDiscard(..)
            | Message::CancelCloseTab
            | Message::CloseTabSave(..)
            | Message::TabContextMenu(..)
            | Message::TabContextMenuClosed
            | Message::TogglePinTab(..)
            | Message::SaveTabFromMenu(..)
            | Message::RenameOrSaveAsTab(..)
            | Message::TabRenameInputChanged(..)
            | Message::TabRenameCommitted
            | Message::TabRenameCancelled
            | Message::CloseTabAt(..)
            | Message::CloseOtherTabs(..)
            | Message::CloseTabsRight(..)
            | Message::ConfirmBatchCloseDiscard
            | Message::CancelBatchCloseTabs
            | Message::DeferredLoadRequested(..)
            | Message::DeferredLoadAnyway(..)
            | Message::DeferredDiscardRequested(..)
            | Message::DeferredDiscardConfirmed(..)
            | Message::DeferredPromptDismissed
            | Message::TabHovered(..) => self.update_tabs(message),
            // ---------- 设置/字体/热键 ----------
            Message::SettingsShowWhitespaceToggled(..)
            | Message::SettingsShowLineEndingsToggled(..)
            | Message::SettingsWordWrapToggled(..)
            | Message::SettingsIndentGuidesToggled(..)
            | Message::SettingsPasteAlignIndentToggled(..)
            | Message::SettingsAutoPairToggled(..)
            | Message::SettingsSmartIndentToggled(..)
            | Message::SettingsChangeStripToggled(..)
            | Message::SettingsEdgeColumnDelta(..)
            | Message::SettingsTabWidthDelta(..)
            | Message::SettingsTabBehaviorCycled
            | Message::CycleTabWidth
            | Message::CycleTabBehavior
            | Message::HotkeyCaptureStarted(..)
            | Message::HotkeyCaptureKey(..)
            | Message::HotkeyCaptureCancel
            | Message::HotkeysResetAll
            | Message::ThemeToggled
            | Message::ThemePreferenceToggled
            | Message::SystemThemeChanged(..)
            | Message::HighContrastChanged(..)
            | Message::ReduceMotionChanged(..)
            | Message::LanguageToggled
            | Message::LanguageOptionSelected(..)
            | Message::FontSizeDelta(..)
            | Message::ZoomResetDefault
            // P316：三条无默认键的翻转命令（菜单与命令面板共用）
            | Message::ToggleWordWrap
            | Message::ToggleWhitespace
            | Message::ToggleLineEndings
            | Message::TabFontSizeDelta(..)
            | Message::TabFontSizeReset
            | Message::TabWrapOverrideToggled
            | Message::SettingsToggled
            | Message::SettingsPageSelected(..)
            | Message::SettingsSearchChanged(..)
            | Message::SettingsAutosaveToggled(..)
            | Message::SettingsFileHistoryToggled(..)
            | Message::SettingsAutosaveDelayDelta(..)
            | Message::SettingsRememberRecentToggled(..)
            | Message::SettingsSnapshotsToggled(..)
            | Message::SettingsBackupModeToggled
            | Message::SettingsRememberSessionToggled(..)
            | Message::SettingsExitModeToggled
            | Message::SettingsIntervalDelta(..)
            | Message::SettingsFontSelected(..)
            | Message::SettingsFontReset
            | Message::CopyDiagnosticsRequested
            | Message::OpenLogFolderRequested
            | Message::FontFilterChanged(..) => self.update_settings(message),
            // ---------- 文件：打开/保存/编码/行尾/拖放/外部变更 ----------
            Message::OpenRequested
            | Message::OpenManual
            | Message::FileChosen(..)
            | Message::FileDropped(..)
            | Message::OpenNextCliFile
            | Message::PendingOpenPaths(..)
            | Message::LoadProgress(..)
            | Message::CancelLoad
            | Message::Loaded(..)
            | Message::LinkClicked(..)
            | Message::SaveRequested
            | Message::SaveAsRequested
            | Message::SaveAllRequested
            | Message::SaveTargetChosen(..)
            | Message::Saved(..)
            | Message::SaveConflict(..)
            | Message::SaveAsConflict(..)
            | Message::TabAutosaved(..)
            | Message::WindowFocused
            | Message::ConfirmExternalReload(..)
            | Message::IgnoreExternalChange(..)
            | Message::IgnoreAllExternalChanges
            | Message::ToggleEncodingMenu
            | Message::ToggleEolMenu
            | Message::SaveWithEncoding(..)
            | Message::ReopenEncodingMenu
            | Message::ReopenEncodingWith(..)
            | Message::ConfirmEncodingReopen
            | Message::CancelEncodingReopen
            | Message::ReloadFromDisk
            | Message::ConfirmReloadFromDisk
            | Message::CancelReloadFromDisk
            | Message::ConvertEol(..)
            | Message::TabSaved(..)
            | Message::TabSaveConflict(..) => self.update_file(message),
            // ---------- 本地文件历史：恢复与清空 ----------
            Message::FileRestorePrevious
            | Message::HistoryRestoreRequested(..)
            | Message::HistoryRestoreFinished { .. }
            | Message::HistoryPreviewRequested(..)
            | Message::HistoryPreviewFinished { .. }
            | Message::FileHistoryClearRequested(..)
            | Message::FileHistoryClearFinished { .. } => self.update_history(message),
            // ---------- 菜单栏/最近文件/面板 ----------
            Message::MenuToggled(..)
            | Message::MenubarHovered(..)
            | Message::MenubarPressed
            | Message::MenubarCommand(..)
            | Message::RecentsToggled
            | Message::RecentSelected(..)
            | Message::RecentsCleared
            | Message::BarsDismissed
            | Message::EscapePressed => self.update_menus(message),
            // ---------- 会话/快照/关窗/窗口 ----------
            Message::CloseRequested(..)
            | Message::ConfirmSaveAndClose
            | Message::DiscardAndClose
            | Message::CancelClose
            | Message::SessionRecoverAccepted
            | Message::SessionRecoverDiscarded
            | Message::SnapshotHeartbeatTick
            | Message::HeartbeatDone(..)
            | Message::ToggleFullscreen
            | Message::MainWindowResolved(..)
            | Message::FocusMainWindow(..)
            | Message::ToggleAlwaysOnTop
            | Message::WindowMoved(..) => self.update_session(message),
            // ---------- P318：书签列表面板（开关／逐条跳／逐条摘） ----------
            Message::BookmarksToggled
            | Message::BookmarkGoto(..)
            | Message::BookmarkRemoveAt(..) => self.update_bookmarks(message),
            // ---------- 查找/替换/跳转/查找全部 ----------
            Message::ToggleMonitorFile
            | Message::MonitorTick
            | Message::PaletteToggled(_)
            | Message::PaletteInputChanged(_)
            | Message::PaletteMove(_)
            | Message::PaletteExecute
            | Message::PalettePick(_)
            | Message::ColumnEditorToggled
            | Message::ColumnEditorModeToggled
            | Message::ColumnEditorTextChanged(_)
            | Message::ColumnEditorStartChanged(_)
            | Message::ColumnEditorStepChanged(_)
            | Message::ColumnEditorWidthChanged(_)
            | Message::ColumnEditorBaseCycled
            | Message::ColumnEditorHexUpperToggled
            | Message::ColumnEditorConfirmed
            | Message::FindToggled
            | Message::FindCursorMoved(..)
            | Message::FindDragStart
            | Message::FindDragEnd
            | Message::FindDragReset
            | Message::FindBoxPressed
            | Message::FindQueryChanged(..)
            | Message::FindNext
            | Message::FindPrev
            | Message::FindAllToggled
            | Message::FindAllGoto(..)
            | Message::FindInFilesToggled
            | Message::FifBrowseFolder
            | Message::FifDirPicked(..)
            | Message::FifIncludeChanged(..)
            | Message::FifExcludeChanged(..)
            | Message::FifScanDone(..)
            | Message::FifGoto(..)
            | Message::FifPreviewReplace
            | Message::FifReplacePreviewDone(..)
            | Message::FifReplaceAll
            | Message::FifReplaceAllDone(..)
            | Message::CaseToggled(..)
            | Message::RegexToggled(..)
            | Message::WholeWordToggled(..)
            | Message::ReplaceQueryChanged(..)
            | Message::ReplaceCurrent
            | Message::ReplaceCurrentRegex
            | Message::ReplaceAll
            | Message::ReplaceAllInTabs
            | Message::ReplaceAllTabsRegexDone(..)
            | Message::ReplaceAllRegexDone(..)
            | Message::FindScanDone(..)
            | Message::GotoToggled
            | Message::GotoInputChanged(..)
            | Message::GotoSubmit => self.update_find(message),
        };
        // P354：单实例转发的批次**只有这一个驱动点**。`PendingOpenPaths` 是到货
        // 通知（P210 起空拍一条消息都不发），所以"等下一拍自愈合"不成立——
        // 忙时存进 `pending_open_stash` 的那一批路径早已从磁盘抢走，若本轮之后
        // 已不忙而队列里还攥着它，就在这里接上打开链（实现见 file.rs 同名方法）。
        let task = self.drive_stashed_pending_open(task);
        self.drive_pending_find_rescan(task)
    }

    /// 切页补扫的唯一驱动点：`set_active_tab` 只记意图（它不带 Task），
    /// 本轮消息处理完后在这里接上。`find_visible`/查询可能在同一条消息里
    /// 被关掉，故这里再核一次，不只看标记。
    fn drive_pending_find_rescan(&mut self, task: Task<Message>) -> Task<Message> {
        if !std::mem::take(&mut self.find_rescan_pending) {
            return task;
        }
        if !self.find_visible || self.find_query.is_empty() || self.fif_visible {
            return task;
        }
        Task::batch([task, self.schedule_find_scan()])
    }

    // ---------- domain methods (round 81 Phase 1: update() split) ----------
    /// 域：菜单栏/最近文件/面板。臂体自原 update() 逐字搬移，零行为变更。
    fn update_menus(&mut self, msg: Message) -> Task<Message> {
        match msg {
            // ---------- 顶部菜单栏（第 69 轮） ----------
            Message::MenuToggled(idx) => {
                // 同项再点关闭，异项切换（互斥展开）。
                // 第 70 轮：打开瞬间**冻结锚点**——悬停位置此后继续变化
                // （含背板 on_move）不再影响已展开浮层的位置（修「弹窗
                // 会移动」：旧实现锚点实时读悬停点，展开期间漂移）
                self.menubar_anchor = self.menubar_pos;
                self.menu_bar_open = if self.menu_bar_open == Some(idx) {
                    None
                } else {
                    Some(idx)
                };
                Task::none()
            }
            Message::MenubarHovered(pos) => {
                self.menubar_pos = (pos.x, pos.y);
                Task::none()
            }
            // 背板点击：条带内且落在某个按钮槽位 = 横移切换到该菜单；条带
            // 外**或槽位越界**（四个按钮右侧的空白条带）= 收起——旧实现把
            // 越界钳到最后一个槽位，点空白会弹出没有高亮项的「设置」菜单
            Message::MenubarPressed => {
                let slot = if self.menubar_pos.1 < MENU_BAR_H {
                    menubar_slot_idx(self.menubar_pos.0)
                } else {
                    None
                };
                self.menu_bar_open = match slot {
                    Some(idx) if self.menu_bar_open != Some(idx) => {
                        self.menubar_anchor = self.menubar_pos;
                        Some(idx)
                    }
                    _ => None,
                };
                Task::none()
            }
            // 顶部菜单任何条目：先收起自己，再执行动作。菜单里的动作既有
            // 浮层开关（打开设置/查找/面板）也有直接编辑，若不先收起，弹窗
            // 后面会残留展开的菜单、关闭弹窗后还得再点空白收起一次。
            Message::MenubarCommand(inner) => {
                self.menu_bar_open = None;
                self.update(*inner)
            }
            // ---------- 最近文件 ----------
            Message::RecentsToggled => {
                self.recents_visible = !self.recents_visible;
                Task::none()
            }
            Message::RecentSelected(entry) => {
                // 存在性预检：文件已删除/移动时点开必然走完整加载失败
                // 管线，直接明示；条目保留（可能只是暂时移动/离线盘符）
                let path = PathBuf::from(&entry);
                if path.exists() {
                    self.request_open(path)
                } else {
                    self.set_status_error(
                        self.t_suffix(editpad_core::Key::StRecentMissing, &entry),
                    );
                    Task::none()
                }
            }
            Message::RecentsCleared => {
                // P20 隐私：立即写回空列表，config.toml 不再含历史路径
                self.settings.clear_recent_files();
                if self.persist_settings() {
                    self.set_status(self.t(editpad_core::Key::StRecentsCleared).to_owned());
                }
                Task::none()
            }
            Message::BarsDismissed => {
                // S-2 第一步：收起动作收进唯一出口（臂体逐字搬进
                // `dismiss_all_prompts`，零行为变更）。原先这一段是十几种浮层
                // 各写一行、每轮新增都要记得补（P21/P27/P28/P50/P55/P151/69 轮
                // 各补过一次）；收口后新增浮层只有一条 checklist：
                // 在 `dismiss_all_prompts` 加一行 + 在穷尽回归里加一条断言。
                // 点背板不看返回值：它只在浮层在场时才存在，永远只是"收起"。
                let _ = self.dismiss_all_prompts();
                Task::none()
            }
            Message::EscapePressed => {
                // Esc 分两段：有浮层/裁决在场＝只收起（与点背板同义）；空场
                // 才落到关窗。关窗走与「×」完全相同的路径（`CloseRequested`
                // → 快照直退或未保存确认条），不新增第二条退出实现。
                if self.dismiss_all_prompts() {
                    return Task::none();
                }
                self.request_window_close()
            }
            _ => Task::none(),
        }
    }

    /// 「Esc / 焦点离开 = 一切临时裁决与浮层收起」的唯一出口：确认条五族
    /// （退出保存 / 打开 / 单页关闭 / 批量关闭 / 外部修改）、浮层（查找栏 /
    /// 转跳 / 最近 / 命令面板 / 设置弹窗 / 右键菜单 / 顶部菜单栏 / 重命名 /
    /// 编码与行尾菜单）、以及查找扫描与拖动态。逐条 `= None` 的手写清单集中到
    /// 这里，是为了让「某个裁决逃逸 Esc」这件事只可能发生在这一处。
    ///
    /// ⚠️ 本函数**不**改变「多个裁决能否同时显示」的策略——那是 S-2 剩下的
    /// UX 裁决（`external_change` 装的是多页聚合队列，与单页/批量确认条在今天
    /// 是可以合法共存的），点单后要么把存储收进 `enum PendingPrompt`、要么
    /// 在这里加一条优先级截断。
    ///
    /// 返回值 = 这一下**真的收起了什么**（有浮层/裁决在场）。裸 Esc
    /// （`EscapePressed`）据此分两段：收起了东西就到此为止，空场才关窗。
    /// 新增浮层时除了"加一行收起"，还要把它的在场读进 `had`——否则那类浮层
    /// 开着时按 Esc 会既收起它又顺手退出应用。
    pub(crate) fn dismiss_all_prompts(&mut self) -> bool {
        let mut had = false;
        had |= std::mem::take(&mut self.find_visible);
        had |= std::mem::take(&mut self.goto_visible);
        had |= std::mem::take(&mut self.recents_visible);
        // P318：书签列表面板同样吃 Esc（穷尽回归里已加一条断言）
        had |= std::mem::take(&mut self.bookmarks_visible);
        // P151：Esc 同时收起命令面板与重命名态（下方既有分支同款），
        // 收尾把输入焦点还给正文——否则中文输入法在正文里失效
        had |= std::mem::take(&mut self.palette_visible);
        self.focus_editor();
        // P27：Esc 一并关闭设置弹窗。P367：走唯一出口——弹窗关了就没人能再取消
        // 录键态，必须连带作废「等一个组合键」
        had |= self.settings_visible || self.hotkey_capture.is_some();
        self.close_settings_dialog();
        // P398：文档统计卡片同吃 Esc（与其它模态同一条收起出口）
        had |= self.stats_visible;
        self.close_stats();
        // Esc 同时视作放弃关窗确认
        had |= std::mem::take(&mut self.confirm_visible);
        had |= std::mem::take(&mut self.pending_close);
        // P21：Esc 也取消标签页关闭确认
        had |= self.close_tab_confirm.take().is_some();
        // P28：Esc 同时收起右键菜单与批量关闭确认
        had |= self.tab_context_menu.take().is_some();
        // P308：正文右键菜单同一条收起出口
        had |= std::mem::take(&mut self.editor_context_menu);
        self.close_editor_context_menu();
        had |= self.batch_close_confirm.take().is_some();
        // 第 69 轮：Esc 同时收起顶部菜单栏浮层
        had |= self.menu_bar_open.take().is_some();
        // P50：Esc 一并收起外部修改提示条
        had |= self.external_change.take().is_some();
        // P55：Esc 一并取消就地重命名（一切保持原状）
        had |= self.renaming_tab.take().is_some();
        self.rename_input.clear();
        // P67：Esc 一并收起状态栏编码/行尾菜单
        had |= std::mem::take(&mut self.encoding_menu);
        self.close_encoding_menu();
        // M1/E3：脏页重开确认同样是一次性裁决，Esc/背板收起不得顺手读盘。
        had |= self.reopen_encoding_confirm.take().is_some();
        // 手动从磁盘重新加载的脏页确认同理：只撤确认，不读盘、不丢改动。
        had |= self.reload_confirm.take().is_some();
        had |= std::mem::take(&mut self.eol_menu);
        self.close_eol_menu();
        // P10：取消在途扫描 + 清结果（含序号失效）
        self.cancel_find_scan();
        // 关栏（Esc 路径）同样清掉查找进度提示，避免左下角残留；
        // 只清自己写的那条（换过别的状态时标记已失效）
        had |= self.find_status;
        if self.find_status {
            self.clear_status();
        }
        // S-2 第二步：两块停靠浮层并进本出口。它们与查找栏同槽停靠，此前各有
        // 自己的切换路径（Ctrl+Shift+A / F12）而 Esc 漏过——收起了查找栏却把
        // 结果面板留在屏上。FIF 关栏必须连带取消在途目录扫描（与
        // FindInFilesToggled 的关闭分支同一口径），否则后台仍在扫一块看不见的面板。
        had |= std::mem::take(&mut self.find_all_visible);
        had |= std::mem::take(&mut self.fif_visible);
        self.cancel_fif_scan();
        // 崩溃恢复提示条：Esc 与〔丢弃〕不同义——后者只删崩前那一份会话的页
        // 与清单，不碰整个快照目录。Esc 只是把提示条**暂时收起**：清单所有权
        // 仍留在 `recover_prompt`，于是心跳继续冻结、`exit_via_snapshot`
        // 仍会拒绝覆写清单；下次启动仍从磁盘读到原样的恢复提示。只有
        // 〔丢弃〕或真正接受恢复才 `take()`。
        if self.recover_prompt.is_some() && !self.recover_prompt_hidden {
            self.recover_prompt_hidden = true;
            had = true;
        }
        // P364：连带收掉〔恢复〕的「已问过替换未保存改动」记号。留着它 = 一次
        // 误按 Esc 就把护栏永久武装掉，下次弹出的提示条第一下点击直接替换标签页。
        self.recover_overwrite_ok = false;
        // 列编辑器对话框**不进**本出口，是刻意的：它是模态浮层，Esc 在
        // `update/edit.rs` 的按键分支里先于本函数收自己（顶层优先，与主流编辑器
        // 一致）；并进来会让「点菜单背板」也变成关对话框。
        had |= self.find_drag.take().is_some();
        had
    }

    /// 请求关闭主窗口（与点「×」/裸 Esc 同一条路径：`CloseRequested` →
    /// 快照直退或未保存确认条）。
    ///
    /// P386 同款：主窗口 id 只在收到关窗请求时捕获，**全新会话恒为 `None`**
    /// （`tests/chrome.rs` 的夹具注释写着这句）。直接调 `handle_close_request`
    /// 在那种会话里是空操作——所以没有 id 就先问运行时，把这次关闭挂成一次性
    /// 意图，由 `MainWindowResolved` 兑现（拿到 id 就重放，拿不到整份作废）。
    ///
    /// 两个消费者：裸 Esc（空场）与单文件窗口的「关最后一页」。
    pub(crate) fn request_window_close(&mut self) -> Task<Message> {
        match self.main_window {
            Some(id) => self.update(Message::CloseRequested(id)),
            None => {
                self.pending_window_toggle = Some(PendingWindowToggle::Close);
                iced::window::oldest().map(Message::MainWindowResolved)
            }
        }
    }

    // ---------- domain methods (round 81 Phase 1: update() split) ----------
    /// 域：会话/快照/关窗/窗口。臂体自原 update() 逐字搬移，零行为变更。
    fn update_session(&mut self, msg: Message) -> Task<Message> {
        match msg {
            // ---------- 关闭确认 ----------
            Message::CloseRequested(id) => self.handle_close_request(id, self.session_dir()),
            Message::ConfirmSaveAndClose => {
                // 有待载入页时“保存并关闭”无法保存它们：先阻止关窗并给出丢弃确认
                // （可取消后逐页载入），不静默丢弃未保存内容。
                if let Some(deferred_id) = self.tabs.iter().find(|t| t.is_deferred()).map(|t| t.id)
                {
                    self.confirm_visible = false;
                    self.pending_close = false;
                    self.request_deferred_discard(deferred_id);
                    self.set_status_error(
                        self.t(editpad_core::Key::StDeferredCloseBlocked).to_owned(),
                    );
                    return Task::none();
                }
                self.confirm_visible = false;
                self.pending_close = true;
                match self.tab().path.clone() {
                    Some(_) => self.save(),
                    // 未命名文档：先走另存为，落盘成功后自动关窗
                    None => self.save_as_dialog(),
                }
            }
            Message::DiscardAndClose => self.discard_all_and_close(self.session_dir()),
            Message::CancelClose => {
                self.confirm_visible = false;
                self.pending_close = false;
                Task::none()
            }
            // ---------- 启动会话恢复（P30） ----------
            Message::SessionRecoverAccepted => self.accept_session_recover(self.session_dir()),
            Message::SessionRecoverDiscarded => self.discard_session_recover(self.session_dir()),
            Message::SnapshotHeartbeatTick => {
                // P149：节拍已改订阅时钟驱动（subscription 按快照底座开关/
                // 模式门控），本臂只做巡检，不再自我续期。
                // 快照底座任一开关关闭 / ask 模式 = 心跳整体停摆：
                // 清单不写，退出流与启动恢复同样不依赖它（P29/P30 语义）
                if !session_restore_allowed(
                    self.settings.enable_snapshots,
                    self.settings.remember_session,
                ) || self.settings.exit_mode != editpad_core::EXIT_MODE_SNAPSHOT
                {
                    return Task::none();
                }
                // 至多一个提交在途：本轮巡检跳过（页级账目不受影响）
                if self.heartbeat_inflight || self.snapshot_exit_committed {
                    return Task::none();
                }
                // 目录解析走唯一开关（Secondary 恒 None = 心跳整体不写）
                let Some(dir) = self.session_dir() else {
                    return Task::none();
                };
                match self.prepare_heartbeat_commit(&dir) {
                    // 无变化且清单不过期：什么都不写（防无谓 IO）
                    None => Task::none(),
                    Some(payload) => {
                        self.heartbeat_inflight = true;
                        Task::perform(async move { drive_heartbeat(payload).await }, |message| {
                            message
                        })
                    }
                }
            }
            Message::HeartbeatDone(outcome) => {
                self.heartbeat_apply(outcome);
                if let Some(dir) = self.pending_snapshot_close.take() {
                    return self.exit_via_snapshot(&dir);
                }
                Task::none()
            }
            // P126：全屏切换（F11）。iced 0.14：window::set_mode。
            Message::ToggleFullscreen => {
                // P386（池 M2）：主窗口 id 只在〔关窗请求〕那一条路上被捕获
                // （`state.rs` 的注释自认"只能从 close_requests 订阅捕获"），
                // 而 iced 0.14 没有 `Id::MAIN` ⇒ 全新会话第一次按 F11 时这里是
                // `None`：改前照旧翻标志＋写「已进入全屏」，可一个 Task 都没发出去
                // ＝功能没动、还谎报一次（次生害＝`persist_geometry_if_due` 见
                // `fullscreen == true` 短路 ⇒ 此后窗口几何再不落盘）。
                // 现问运行时"最早那个窗口"（本应用只有主窗口），拿到 id 再兑现这一次。
                let Some(id) = self.main_window else {
                    self.pending_window_toggle = Some(PendingWindowToggle::Fullscreen);
                    return iced::window::oldest().map(Message::MainWindowResolved);
                };
                self.fullscreen = !self.fullscreen;
                let mode = if self.fullscreen {
                    iced::window::Mode::Fullscreen
                } else {
                    iced::window::Mode::Windowed
                };
                let task = iced::window::set_mode(id, mode);
                self.set_status(if self.fullscreen {
                    self.t(editpad_core::Key::StFullscreenOn).to_owned()
                } else {
                    self.t(editpad_core::Key::StFullscreenOff).to_owned()
                });
                task
            }
            // P386：主窗口 id 的回报——先取走挂起意图，两种结果都不许把它留在场上
            // （P215／P221／P371 同一条规矩：一次性意图不能被下一次无关动作兑现）。
            Message::MainWindowResolved(id) => {
                let pending = self.pending_window_toggle.take();
                let raise = std::mem::take(&mut self.pending_window_raise);
                let Some(id) = id else {
                    return Task::none();
                };
                self.main_window = Some(id);
                let replay = match pending {
                    Some(PendingWindowToggle::Fullscreen) => self.update(Message::ToggleFullscreen),
                    Some(PendingWindowToggle::AlwaysOnTop) => {
                        self.update(Message::ToggleAlwaysOnTop)
                    }
                    Some(PendingWindowToggle::Close) => self.update(Message::CloseRequested(id)),
                    None => Task::none(),
                };
                if raise {
                    // F11/F9 的挂起与「双击文件前置」可以同时存在：两件都兑现
                    Task::batch([replay, self.raise_main_window(id)])
                } else {
                    replay
                }
            }
            Message::FocusMainWindow(id) => self.focus_main_window(id),
            // P126：置顶切换（F9）。iced 0.14：window::set_level。
            Message::ToggleAlwaysOnTop => {
                // P386：同 F11——没有 id 就先去问，问到了再翻标志＋出声（见上面那臂）。
                let Some(id) = self.main_window else {
                    self.pending_window_toggle = Some(PendingWindowToggle::AlwaysOnTop);
                    return iced::window::oldest().map(Message::MainWindowResolved);
                };
                self.always_on_top = !self.always_on_top;
                let level = if self.always_on_top {
                    iced::window::Level::AlwaysOnTop
                } else {
                    iced::window::Level::Normal
                };
                let task = iced::window::set_level(id, level);
                self.set_status(if self.always_on_top {
                    self.t(editpad_core::Key::StAlwaysOnTopOn).to_owned()
                } else {
                    self.t(editpad_core::Key::StAlwaysOnTopOff).to_owned()
                });
                task
            }
            Message::WindowMoved(p) => {
                // P102：窗口位置记忆（逻辑坐标，iced 与建窗 Specific 同空间）。
                // 全屏那半边不记，理由同 [`Self::geometry_is_memorable`]。
                // 最小化时 Windows 报 (-32000, -32000)——那不是用户放的位置，
                // 存下来会让下次启动的窗口建在屏幕外（与恢复侧共用一条判据）。
                if self.geometry_is_memorable()
                    && crate::window_pos_is_usable(p.x as i32, p.y as i32)
                {
                    self.settings.window_x = Some(p.x as i32);
                    self.settings.window_y = Some(p.y as i32);
                    self.persist_geometry_if_due();
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    // ---------- 编辑分发 ----------

    // ---------- 加载管线 ----------

    pub(crate) fn subscription(&self) -> Subscription<Message> {
        let load = match &self.active_load {
            Some(job) => Subscription::run_with(job.clone(), build_load_stream),
            None => Subscription::none(),
        };
        // P149：周期节拍全部改订阅时钟驱动（OS 线程独占睡眠 + async
        // channel 桥接，见 tick_stream）——替代原「Task::perform 睡眠 +
        // 自我续期」的四条链（caret/心跳/监视/转发轮询），执行器 worker
        // 不再被常驻睡眠占用。订阅按 run_with 身份去重：开关/间隔变化
        // 即重键，旧流撤销、桥接线程自然收敛。
        let (blink_needed, fading) = {
            let c = self.cur_handle.borrow();
            (c.blink_tick_needed(), c.scrollbar_fading())
        };
        let caret_interval = if fading {
            editor::SCROLLBAR_FADE_TICK_MS
        } else {
            editor::CARET_BLINK_MS
        };
        // P279：组字进行中应用光标恒不绘制（P167），这一拍翻的相位没人看得见，
        // 而 P117 之后「一条消息 = 一整帧」，所以干脆不订这条链（判据与滚动条
        // 淡出快拍都在 `EditorCore::blink_tick_needed`）。组字一结束就有消息进
        // update、本函数随即重键，闪烁照旧恢复；IME 候选窗走 `ime_anchor_rect`，
        // 从不依赖本拍。
        let caret = if blink_needed {
            Subscription::run_with(
                TickKind::Caret {
                    interval_ms: caret_interval,
                },
                tick_stream,
            )
        } else {
            Subscription::none()
        };
        // issue #8：心跳只在 Primary 挂——Secondary 不写会话（`session_dir` 那道
        // 闸也拦得住写盘，但订阅本身也不该白跑一拍一拍的心跳）。
        let heartbeat = if self.launch.restores_session()
            && session_restore_allowed(
                self.settings.enable_snapshots,
                self.settings.remember_session,
            )
            && self.settings.exit_mode == editpad_core::EXIT_MODE_SNAPSHOT
        {
            Subscription::run_with(
                TickKind::Heartbeat {
                    interval_secs: self.settings.snapshot_interval_secs,
                },
                tick_stream,
            )
        } else {
            Subscription::none()
        };
        let monitor = if self.tabs.iter().any(|t| t.monitor) {
            Subscription::run_with(TickKind::Monitor, tick_stream)
        } else {
            Subscription::none()
        };
        // P210：转发轮询不再走 TickKind 表——它是唯一「空拍不出声」的流，
        // 与周期节拍共用一张表会让「每拍必出声」这个前提变得含糊。
        // issue #8：只有 Primary 轮询。Secondary 不取互斥体，若也挂这条流就会
        // 出现「两个窗口抢同一批转发文件」——文件进了不是用户以为的那个窗口。
        let pending_open = if self.launch.polls_pending_open() {
            Subscription::run_with(PENDING_OPEN_POLL, pending_open_stream)
        } else {
            Subscription::none()
        };
        // 系统明暗由 winit 主题事件驱动；高对比度没有窗口事件，Windows 用
        // 低频比较流，只有配色变化才发消息（普通平台直接不订阅）。
        let system_theme = iced::system::theme_changes().map(Message::SystemThemeChanged);
        let appearance_change = if cfg!(windows) {
            Subscription::run_with(
                crate::system_appearance::APPEARANCE_POLL,
                crate::system_appearance::appearance_stream,
            )
        } else {
            Subscription::none()
        };
        // P10 的查找扫描走 Task::perform（见 schedule_find_scan），不经订阅
        // 0.14 没有 keyboard::on_key_press 了，用 listen_with 手动过滤按键；
        // 同一条流顺带捕获拖拽文件（FileDropped；FileHovered 忽略）。
        // P62：按键转发为 KeyPressed 消息、分发挪到 update——重映射表与
        // 热键捕获态必须读活状态，订阅闭包捕获会陈旧。
        let events = iced::event::listen_with(|event, status, _window| match (event, status) {
            (
                iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }),
                iced::event::Status::Ignored,
            ) => Some(Message::KeyPressed(key, modifiers)),
            (iced::Event::Window(window::Event::FileDropped(path)), _) => {
                Some(Message::FileDropped(path))
            }
            // P50：窗口重新聚焦 = 外部修改巡检时机（编辑器无常驻轮询，
            // 焦点回归是最自然的检查点——用户刚从外部工具切回来）
            (iced::Event::Window(window::Event::Focused), _) => Some(Message::WindowFocused),
            // P39/P40：窗口逻辑尺寸（浮层贴边钳制依据；iced_winit 已
            // 换算成逻辑坐标，与 mouse_area 光标坐标同空间）
            (iced::Event::Window(window::Event::Resized(size)), _) => {
                Some(Message::ViewportResized(size.width, size.height))
            }
            // P102：窗口移动（逻辑坐标）→ 几何记忆（节流落盘见 update）
            (iced::Event::Window(window::Event::Moved(position)), _) => {
                Some(Message::WindowMoved(position))
            }
            _ => None,
        });
        // 窗口关闭请求：exit_on_close_request(false) 后以订阅事件流转
        let close_requests = window::close_requests().map(Message::CloseRequested);
        // P18 即时保存不走订阅：编辑后由 maybe_schedule_autosave 直接派发
        // 「睡眠防抖→落盘」的专用线程（inflight 去重，至多一个挂起）
        Subscription::batch([
            load,
            events,
            close_requests,
            caret,
            heartbeat,
            monitor,
            pending_open,
            system_theme,
            appearance_change,
        ])
    }

    // ---------- 保存 ----------

    // ---------- 即时保存（P18，按页独立） ----------

    /// P155：`Key` + 运行期值的拼接（`fmt_suffix` 的短封装）。
    /// 注：`self.t(..)` 定义在 view.rs（同一 `impl Editpad`，全局唯一）。
    fn t_suffix(&self, key: editpad_core::Key, value: &str) -> String {
        editpad_core::fmt_suffix(self.settings.language, key, value)
    }

    /// P155：切换界面语言的**唯一落地点**（下拉框与兼容循环入口都走它）。
    ///
    /// 界面文案不需要任何「失效」动作——view 层每帧按 `Settings.language`
    /// 现取；这里只做两件有副作用的事：① 重新解析 UI 字体族（候选链按
    /// 语言分派）；② 落盘；成功才在状态栏写切换回声（**用切换后的语言**
    /// 书写，否则英文界面会蹦出一句中文），失败则保留 `persist_settings` 刚
    /// 写下的错误。正文/预览与行号族完全不受影响。
    pub(crate) fn apply_language(&mut self, lang: editpad_core::Lang) {
        self.settings.language = lang;
        let saved = self.persist_settings();
        self.ui_font_family = pick_ui_font_family(lang, &self.available_fonts)
            .map(|name| leak_font_family(name.to_owned()));
        let key = editpad_core::Key::StLanguageSwitched;
        let status = match self.ui_font_family {
            Some(family) => {
                // 括号宽窄随语言（中文全角 / 英文半角）——英文界面里冒出
                // 全角括号是很显眼的混排瑕疵
                let wrap = match lang {
                    editpad_core::Lang::En => format!(" ({family})"),
                    editpad_core::Lang::ZhCn => format!("（{family}）"),
                };
                editpad_core::fmt_suffix(lang, key, &wrap)
            }
            None => key.text(lang).to_owned(),
        };
        if saved {
            self.set_status(status);
        }
    }
    /// P355：把「有 `config.toml` 却读不出」这件事**留痕**。
    ///
    /// 改前的形状是 core 侧 `fs::read_to_string(path).unwrap_or_default()`：文件在、
    /// 但读不出（非 UTF-8／被占用／权限）＝和"没有配置文件"收敛成同一个结果 ⇒
    /// 全部偏好回默认，而窗口几何在本次启动就把它写回磁盘＝**丢失固化**，界面零痕迹。
    /// 这里做两件事：**原文复制留档**（`config.corrupt.toml`，与坏会话清单同一套收口，
    /// 见 `snapshot::preserve_broken_bytes`）＋**状态栏说一声**。
    /// 刻意**不**拦住后续写入：拦住＝用户改的开关静默不生效，那正是 P347 刚清掉的症状；
    /// 留档已经让原文件可以从容恢复。
    /// 状态栏只在**还空着的时候**写：启动同时撞上坏会话清单时，那条讲的是崩前的工作，
    /// 比偏好更值钱——两份留档文件都已在磁盘上，一条消息不该掩盖另一条的线索。
    pub(crate) fn note_unreadable_config(
        &mut self,
        config: &Path,
        read: &editpad_core::SettingsRead,
    ) {
        let editpad_core::SettingsRead::Broken { error, original } = read else {
            return; // Absent = 首次启动，静默；Good = 读得出来，无事可报
        };
        let dir = config.parent().unwrap_or(config);
        let had_bytes = original.is_some();
        let (hint, archived) = match original {
            Some(bytes) => {
                match editpad_core::snapshot::preserve_broken_bytes(dir, "config.corrupt", bytes) {
                    Some(path) => (path, true),
                    None => (config.to_path_buf(), false),
                }
            }
            // 连字节都没读到（占用／权限）：能给的最后一线索是那份文件本身的位置
            None => (config.to_path_buf(), false),
        };
        crate::diagnostics::log(crate::diagnostics::Event::ConfigUnreadable {
            had_bytes,
            archived,
        });
        if !self.status.is_empty() {
            return;
        }
        self.set_status_error(editpad_core::fmt_suffix(
            self.lang(),
            editpad_core::Key::StSettingsUnreadable,
            &format!("{}（{error}）", hint.display()),
        ));
    }

    /// 统一设置落盘入口：测试注入 `settings_path_override` 时写到临时目录，
    /// 绝不动真实 %APPDATA%；否则走系统配置目录。
    ///
    /// P347（池 ⑩）：写盘失败必须在状态栏留痕。旧形状是两处 `let _ =`
    /// （本函数一条＋core 的 `Settings::save()` 一条）把 `io::Result` 吞掉
    /// ⇒ 用户改完设置、磁盘一个字节都没写出去，界面却一片安静，下次启动
    /// 全部 revert＝看起来「这个编辑器的设置不生效」。
    /// 成功时不写泛泛的「已保存」：那只会变成噪音；但若状态栏**仍是本函数
    /// 上次写下的保存失败**（`settings_save_error` 归属未变），成功一次就撤下
    /// 这条旧红字，免得用户不知道已恢复。需要报具体档位的设置臂（如缩进宽度/
    /// 形态）取本函数返回值，再写操作结果回声。返回是否落盘成功（Secondary
    /// 不写盘视作成功）：调用方若要再写成功回声，必须先看这个布尔值，不能把
    /// 刚写下的保存失败提示盖掉。
    pub(crate) fn persist_settings(&mut self) -> bool {
        // issue #8：Secondary 不落盘设置。它启动时读到的是旧快照，写出去会
        // 覆盖 Primary 期间改过的字段（last-wins lost update）；窗口几何、
        // 最近文件、显式设置三项共享写也一并由这一闸兜住。
        if !self.launch.persists_settings() {
            return true;
        }
        let result = match &self.settings_path_override {
            Some(path) => self.settings.save_to(path),
            None => self.settings.save(),
        };
        if let Err(error) = result {
            if !self.settings_save_error {
                crate::diagnostics::log(crate::diagnostics::Event::ConfigSaveFailed {
                    kind: format!("{:?}", error.kind()),
                    os_code: error.raw_os_error(),
                });
            }
            self.set_status_error(editpad_core::fmt_suffix(
                self.lang(),
                editpad_core::Key::StSettingsSaveFailed,
                &error.to_string(),
            ));
            // 标记这条红字归设置保存所有；下一次写盘成功且它仍未被别的状态接管，
            // 才允许把旧失败提示撤下。
            self.settings_save_error = true;
            return false;
        }
        // 恢复成功：只撤下自己上次留下的那条红字；别的操作写下的错误保持不动。
        if self.settings_save_error {
            self.clear_status();
            crate::diagnostics::log(crate::diagnostics::Event::ConfigSaveRecovered);
        }
        true
    }

    /// 本次启动可用的会话目录：Secondary 恒 `None`（不读、不写、不清场）。
    ///
    /// 「Secondary 不污染 Primary 会话」的唯一开关——散落的
    /// `snapshot::snapshot_dir()` 调用一律改走这里。**先折叠测试注入点**
    /// `snapshot_dir_override`（与心跳那边同一次序）：不折叠的话，用例的
    /// 关窗路会绕过临时目录去写真实 `%APPDATA%`。
    pub(crate) fn session_dir(&self) -> Option<PathBuf> {
        if !self.launch.restores_session() {
            return None;
        }
        self.snapshot_dir_override
            .clone()
            .or_else(editpad_core::snapshot::snapshot_dir)
    }

    /// 本地诊断目录：测试注入优先，否则实例数据目录下的 `logs`。
    pub(crate) fn diagnostics_dir(&self) -> Option<PathBuf> {
        self.diagnostics_dir_override
            .clone()
            .or_else(editpad_core::logs_dir)
    }

    /// P126 的那把尺**只允许有一处**：全屏期间窗口尺寸与位置都是全屏值，
    /// 既不能落盘，也**不能记进内存里那份 settings**——后者才是 P126 真正要防的
    /// 东西。改前这条判据只写在 [`Self::persist_geometry_if_due`] 头上，两个字段
    /// 更新点（`ViewportResized`／`WindowMoved`）照旧无条件覆写
    /// `settings.window_width/height/x/y`，而落盘还有别的出口：切主题／记最近文件／
    /// 改热键各自的 `persist_settings`，以及关窗兜底 `handle_close_request`——
    /// 节流闸挡得住「每一帧写盘」，挡不住「下一次无关的整份落盘把污染带走」。
    /// 实测形状＝F11 进全屏 → 拉伸一次 → 退出全屏前直接 Alt+F4 ⇒ 下次启动按
    /// 全屏尺寸建窗，正是那句注释说要避免的结果。
    fn geometry_is_memorable(&self) -> bool {
        !self.fullscreen
    }

    /// P102：窗口几何节流落盘——拖动/拉伸是每帧事件，至少隔
    /// [`GEOMETRY_PERSIST_INTERVAL`] 才写一次盘；关闭路径在
    /// `handle_close_request` 里兜底补一次（见 view.rs）。
    fn persist_geometry_if_due(&mut self) {
        // P126：全屏期间不记忆几何——尺寸是全屏值，退出全屏按它恢复会错
        if !self.geometry_is_memorable() {
            return;
        }
        let now = std::time::Instant::now();
        let due = self
            .last_geometry_persist
            .is_none_or(|t| now.duration_since(t) >= GEOMETRY_PERSIST_INTERVAL);
        if due {
            self.last_geometry_persist = Some(now);
            self.persist_settings();
        }
    }
}

/// P102：窗口几何落盘节流窗（2 秒一道；最后一次状态由关闭路径兜底）。
const GEOMETRY_PERSIST_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

// ---------- P126：只读判定与资源管理器定位 ----------

/// P126：只读锁定的动作分类——true = 会改动文档内容（只读下拒收）。
/// 白名单只列「纯导航/纯标注/纯状态」动作；**默认 true**（fail-safe）：
/// 未来新增变体若忘登记将自动被只读拒收，如属纯导航需显式加入白名单。
///
/// `DropSelection` 两个变体都不许进白名单：move 先删后插、copy 也在落点插入
/// 一份，都写正文。dnd 的只读判据只看**起步**（按下那一刻），拖拽中途一次
/// Ctrl+R 上锁后仍会走到释放——那一格由这里兜住。
pub(crate) fn edit_op_mutates(op: &EditOp) -> bool {
    !matches!(
        op,
        EditOp::SelectAll
            | EditOp::Motion(..)
            | EditOp::ToggleBookmark
            | EditOp::BookmarkNext
            | EditOp::BookmarkPrev
            | EditOp::BookmarksClearAll
            | EditOp::CopyBookmarkedLines
            // P310（A6）：命中→书签是标注（与 ToggleBookmark 同族）、
            // 复制命中行是纯读取 ⇒ 只读页同样放行
            | EditOp::MarkHitLinesAsBookmarks
            | EditOp::CopyHitLines
            | EditOp::JumpToMatchingBracket
            // P312：跳转历史两条同样是纯光标移动（只读页可用）
            | EditOp::NavBack
            | EditOp::NavForward
            | EditOp::CancelBlock
            // B10：添加下一匹配只动光标集，不改文档（只读页可用）
            | EditOp::AddNextMatch
            // B10 二期首批：拆行多选同族——只把选区换成「每行一条光标」，
            // 正文一字不动 ⇒ 只读页同样放行
            | EditOp::SplitSelectionByLines
    )
}

/// P126：在资源管理器中定位并选中文件（explorer /select,路径）。
/// explorer 自身退出码不可靠，只校验进程能否启动。
#[cfg(windows)]
fn reveal_in_explorer(path: &std::path::Path) -> std::io::Result<()> {
    // 测试态不真开系统程序（与 open_external 同口径）。旧实现漏了这道闸：
    // 用例在有路径页上派发 OpenContainingFolder 时会真的执行
    // `explorer /select,C:/doc/note.txt`，每跑一轮测试桌面就冒出资源管理器。
    #[cfg(test)]
    let _ = path;
    #[cfg(test)]
    return Ok(());
    #[cfg(not(test))]
    std::process::Command::new("explorer")
        .arg(format!("/select,{}", path.display()))
        .spawn()
        .map(|_| ())
}

/// 非 Windows 平台暂无对应实现（本编辑器以 Windows 为一等公民）。
#[cfg(not(windows))]
fn reveal_in_explorer(_path: &std::path::Path) -> std::io::Result<()> {
    Err(std::io::Error::other("仅支持 Windows"))
}

/// P133：用系统默认处理程序打开 URL / file URI（http(s) → 默认浏览器，
/// file:/// → 资源管理器/浏览器）。Windows 走 explorer.exe 转交默认
/// 关联（与 reveal_in_explorer 同款：只校验进程能否启动）；非 Windows
/// 用 xdg-open。
#[cfg(windows)]
fn open_external(target: &str) -> std::io::Result<()> {
    // 测试态不真开系统程序（LinkClicked 处理链路可达本函数）
    #[cfg(test)]
    let _ = target;
    #[cfg(test)]
    return Ok(());
    #[cfg(not(test))]
    {
        std::process::Command::new("explorer")
            .arg(target)
            .spawn()
            .map(|_| ())
    }
}

/// 非 Windows 平台走 xdg-open。
#[cfg(not(windows))]
fn open_external(target: &str) -> std::io::Result<()> {
    // 测试态不真开系统程序（与 Windows 分支同口径）
    #[cfg(test)]
    let _ = target;
    #[cfg(test)]
    return Ok(());
    #[cfg(not(test))]
    {
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map(|_| ())
    }
}
