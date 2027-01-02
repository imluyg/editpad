//! 编辑域消息处理（自 update.rs 拆出，纯移动零行为变更）。
//!
//! 承载编辑内核的入口：按键/编辑操作分发（[`Editpad::update_editor`]）、
//! 编辑总闸 [`Editpad::apply_edit`]、列编辑器序号生成与确认、
//! 热键捕获提交。方法体内依赖的状态与 helper 经 `use super::*` 解析。

use super::*;

/// P449：打字入文的唯一路由（列块态逐行替换 → 多光标同步插入 → 普通插入）。
///
/// 单独一份而不是在两处抄，是因为 [`EditOp::TypedPair`] 的"照常插入"那一支必须
/// 与 [`EditOp::InsertText`] 走同一条路——否则会出现"开关关着时列块态打字行为
/// 不一样"这种第二套语义。
fn insert_typed(editor: &mut editor::EditorCore, text: &str) -> bool {
    if editor.has_block() {
        // 第 67 轮 ⑮：列块态下输入 = 逐行替换块内容（v1 单行文本）
        editor.insert_into_block(text)
    } else if let Some(changed) = editor.multi_edit(editor::MultiEditKind::Insert(text)) {
        // B10 Phase 2：多光标同步插入（None = 触发折叠回退，落回普通单光标路径）
        changed
    } else {
        editor.insert_str(text);
        true
    }
}

/// P319：会话内剪贴板历史的条数封顶（保新弃旧）。
const CLIP_HISTORY_MAX: usize = 20;

/// P319：历史文本的**总量**封顶（字节）。刻意不按条封顶：单条一律存全文，
/// 因为「取回来的就是当时复制的那一份」是这项功能唯一的契约，截断即失信。
/// 超总量时从最旧一侧逐出，但至少保住栈顶那一条（极端情形下历史只剩一条）。
const CLIP_HISTORY_MAX_BYTES: usize = 4 * 1024 * 1024;

/// P319：剪贴板历史里一条记录占用的字节数（按实际 UTF-8 字节，与 P300
/// 的内存记账口径一致——字符数×3 会把中文记录虚报三倍）。
pub(crate) fn clip_bytes(text: &str) -> usize {
    text.len()
}

/// P319：剪切的三种来源各自的后续删除（口径与改前逐条一致，只是收进了一个
/// 出口，见 [`Editpad::clip_write`]）。
enum CutFollow {
    /// 列块态：删块，且同步递归 update（置脏/自动保存调度当场走完）
    Block,
    /// 有选区：删选区（`Delete` 在有选区时只删选区）
    Range,
    /// 无选区：删触及行（`DeleteLines`，幻影末行由它兜底）
    Line,
}

impl Editpad {
    /// P319：记一条剪贴板历史。最近期在前；同内容只保栈顶一份（重复复制
    /// 同一段文字 = 把它挪到顶，不多出一条）；空文本不记（复制空行不该
    /// 挤掉有用的记录）。
    pub(crate) fn note_clip(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(pos) = self.clip_history.iter().position(|t| t == text) {
            self.clip_history.remove(pos);
        }
        self.clip_history.insert(0, text.to_owned());
        self.clip_history.truncate(CLIP_HISTORY_MAX);
        let mut total: usize = self.clip_history.iter().map(|t| clip_bytes(t)).sum();
        while total > CLIP_HISTORY_MAX_BYTES && self.clip_history.len() > 1 {
            if let Some(evicted) = self.clip_history.pop() {
                total -= clip_bytes(&evicted);
            }
        }
    }

    /// 解析页内锚点并滚动到对应标题（只读预览导航，不改正文）。
    pub(crate) fn md_jump_to_anchor(&mut self, slug: String) -> Task<Message> {
        let found = self
            .md_preview_cache
            .borrow()
            .first()
            .and_then(|(_, blocks)| {
                crate::md_preview::md_preview_headings(blocks)
                    .into_iter()
                    .find(|h| h.slug == slug)
            });
        match found {
            Some(h) => self.md_jump_to_heading(h.block, &h.slug),
            None => {
                self.md_preview_swap_at.set(None);
                Task::none()
            }
        }
    }

    /// 大纲/锚点跳转：校验目标仍是当前显示的标题且布局几何属于同一版，再滚预览。
    pub(crate) fn md_jump_to_heading(&mut self, block: usize, slug: &str) -> Task<Message> {
        if !self.preview_visible {
            return Task::none();
        }
        let (fit, headings) = {
            let cache = self.md_preview_cache.borrow();
            let Some((_, blocks)) = cache.first() else {
                return Task::none();
            };
            (
                crate::md_preview::md_preview_fit_count(blocks),
                crate::md_preview::md_preview_headings(blocks),
            )
        };
        let valid = headings.iter().any(|h| h.block == block && h.slug == slug);
        if !valid || self.md_preview_geometry.fit() != fit {
            // 预览刚换版、布局还没跑过：不按旧几何乱跳，强制下一帧重建。
            self.md_preview_swap_at.set(None);
            return Task::none();
        }
        let Some(y) = self.md_preview_geometry.offset(block) else {
            return Task::none();
        };
        iced::widget::operation::scroll_to(
            crate::md_preview::MD_PREVIEW_SCROLL_ID,
            iced::widget::operation::AbsoluteOffset {
                x: None,
                y: Some(y),
            },
        )
    }
    /// P319：**所有**剪贴板写入点的唯一出口——先记账，再写系统剪贴板。
    /// 收在一处是为了「一次复制手势 ⇒ 恰好一条历史」不可能被某个分支漏掉
    /// （此前五个写入点各自 `iced::clipboard::write`，新增任何一个都不会报警）。
    pub(crate) fn clip_write(&mut self, text: String) -> Task<Message> {
        self.note_clip(&text);
        iced::clipboard::write(text)
    }

    /// P322（功能队列①）：粘贴前的缩进预处理。**开关关着＝一个字节都不改**
    /// （用户点单：默认关——日志正文被改缩进是真实伤害）。
    ///
    /// 三格"不改"是刻意划出来的，不是漏掉：
    /// - **列块态**：块插入有自己的几何，平移行首空白会把块拧歪；
    /// - **多光标**：几条光标落在不同缩进的行上，"以哪一条为准"没有定义；
    /// - 粘贴文本只有一行（core 那侧再判一次，两边都短路）。
    ///
    /// 算式只有一份，在 `editpad_core::document::align_paste_indent`；从剪贴板
    /// 历史取用（P319 的 `ClipPick`）也走这一条 ⇒ 同一份行为，不长第二个粘贴入口。
    /// "在哪儿收口行尾"同样只有一份＝`editpad_core::is_line_break`（读侧全集，定案 R-11）；
    /// M8 之前 `line_leading_whitespace` 里还另写了一份 `\n`/`\r`，那句"只有一份"当时不成立。
    pub(crate) fn paste_text_to_apply(&self, text: String) -> String {
        if !self.settings.paste_align_indent {
            return text;
        }
        let core = self.cur_handle.borrow();
        // 列块态与多光标＝"以哪一处的缩进为准"没有定义，原样粘贴
        if core.has_block() || core.has_multi() {
            return text;
        }
        let indent = core.line_leading_whitespace(core.cursor.line);
        drop(core);
        // 空目标缩进是合法的一格：把块整体剥到列首
        editpad_core::document::align_paste_indent(&text, &indent)
    }

    /// P321：命令面板里给**当前选中的那条命令**直接开录键态——收起面板，随后一次
    /// 按键走既有的 `HotkeyCaptureKey` 通道（冲突校验、写映射、持久化、状态栏反馈
    /// 全是设置页那一条实现，这里零新逻辑）。
    ///
    /// 为什么值得占一个键：一条命令"没键"往往就等于"不存在"。此前要给它一个键，
    /// 得先 `Ctrl+E` 认出它、关掉面板、打开设置 → 快捷键页、在近一百行里找到它、
    /// 点「修改」——而面板正是用户刚发现这个功能的那一屏。
    ///
    /// 选中的不是命令（标签行／剪贴板行／列表为空）⇒ **无操作且面板不关**：
    /// 那几类条目没有"要赋的键"，吞掉 F4 或收起面板都只会让人觉得键坏了。
    pub(crate) fn palette_assign_key(&mut self) -> Task<Message> {
        let Some(id) = self.palette_selected_command_id() else {
            return Task::none();
        };
        self.palette_visible = false;
        self.focus_editor();
        // 同步递归 update（`EditorCtxCommand`／列块剪切同例）：入口逻辑仍只有
        // `HotkeyCaptureStarted` 那一处，这里不复制一份"开始捕获"。
        self.update(Message::HotkeyCaptureStarted(id))
    }
    // ---------- 域方法（第 81 轮 Phase 1：update() 拆分） ----------
    /// 域：编辑器/剪贴板/光标/预览/高亮铺路。臂体自原 update() 逐字搬移，零行为变更。
    pub(super) fn update_editor(&mut self, msg: Message) -> Task<Message> {
        match msg {
            // ---------- 编辑器 ----------
            // 第 60 轮：复制标记行——只读操作前置拦截，取文本直接写剪贴板
            //（不置脏、不排自动保存；加载中与普通编辑同口径拒收）
            Message::Edit(EditOp::CopyBookmarkedLines) => {
                if self.active_load.is_some() {
                    return Task::none();
                }
                let text = self.cur_handle.borrow().copy_bookmarked_lines();
                match text {
                    Some(text) => self.clip_write(text),
                    None => Task::none(),
                }
            }
            // P310（路线图 A6）：命中行 ↔ 书签联动。两条都是只读操作
            //（书签是可回滚标注，不动正文），故与 CopyBookmarkedLines 同款
            // 在消息层前置拦截——apply_edit 只返回 bool，带不出「新增几条」
            // 与剪贴板 Task。
            Message::Edit(EditOp::MarkHitLinesAsBookmarks) => {
                use editpad_core::Key as K;
                if self.active_load.is_some() {
                    return Task::none();
                }
                let mut ed = self.cur_handle.borrow_mut();
                let none = ed.find_hl.is_empty();
                let n = ed.mark_hit_lines_as_bookmarks();
                drop(ed);
                if none {
                    self.set_status_error(self.t(K::StNoFindHits).to_owned());
                } else if n == 0 {
                    self.set_status(self.t(K::StHitsAlreadyMarked).to_owned());
                } else {
                    self.set_status(format!("{} {n}", self.t(K::StHitsMarkedPrefix)));
                }
                Task::none()
            }
            Message::Edit(EditOp::CopyHitLines) => {
                use editpad_core::Key as K;
                if self.active_load.is_some() {
                    return Task::none();
                }
                let text = self.cur_handle.borrow().copy_hit_lines_text();
                match text {
                    Some(text) => {
                        // 「几行」按行界全集数（R-22）：串是本仓按**主导行尾**拼的，
                        // CR-only 文档上分隔符是孤立 `\r`，`matches('\n')` 恒为 0
                        // ⇒ 状态栏会报「已复制 0 行」。
                        let n = editpad_core::line_break_units(&text);
                        self.set_status(format!("{} {n}", self.t(K::StHitsCopiedPrefix)));
                        self.clip_write(text)
                    }
                    None => {
                        self.set_status_error(self.t(K::StNoFindHits).to_owned());
                        Task::none()
                    }
                }
            }
            Message::MdJumpToHeading { block, slug } => self.md_jump_to_heading(block, &slug),
            Message::MdCodeLangPalette => {
                if self.cur_handle.borrow().highlight_syntax_name().as_deref() != Some("Markdown") {
                    self.set_status(self.t(editpad_core::Key::StMdMarkupMarkdownOnly).to_owned());
                    return Task::none();
                }
                self.update(Message::PaletteToggled(crate::state::PaletteMode::CodeLang))
            }
            Message::MdPreviewScrolled { y, max_y } => {
                self.md_preview_geometry.set_scroll(y, max_y);
                Task::none()
            }
            Message::MdHeadingPalette => {
                if self.cur_handle.borrow().highlight_syntax_name().as_deref() != Some("Markdown") {
                    self.set_status(self.t(editpad_core::Key::StPreviewMarkdownOnly).to_owned());
                    return Task::none();
                }
                // 键盘/窄窗口不必先打开预览：跳转列表自己打开预览，宽窗口随即有大纲，
                // 窄窗口只出现标题选择面板；条目仍由预览块表与布局几何裁决。
                if !self.preview_visible {
                    self.preview_visible = true;
                    self.md_preview_swap_at.set(None);
                }
                self.update(Message::PaletteToggled(crate::state::PaletteMode::Headings))
            }
            Message::MdCopyCode(code) => {
                // 复制的是预览当前显示的那一版代码正文；只写剪贴板，不改文档、不产快照。
                self.set_status(self.t(editpad_core::Key::StMdCodeCopied).to_owned());
                self.clip_write(code)
            }
            Message::Edit(op) => {
                let preview_task = matches!(op, EditOp::MarkdownTaskAt { .. });
                let changed = self.apply_edit(op);
                // 预览点任务框：成功或过期都立刻换版，别让节流把旧勾选框留在屏上。
                if preview_task {
                    self.md_preview_swap_at.set(None);
                }
                let mut tasks: Vec<Task<Message>> = Vec::new();
                if changed {
                    // P10：编辑后不再同步重扫（每键全文扫描会卡 UI），排队后台防抖扫描
                    if self.find_visible {
                        tasks.push(self.schedule_find_scan());
                    }
                    // P18：编辑置脏后排队一次防抖自动保存（inflight 去重）
                    tasks.push(self.maybe_schedule_autosave());
                }
                if tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tasks)
                }
            }
            Message::EditorNavChanged => Task::none(),
            // ---------- P398：文档统计卡片 ----------
            // 只读模态：打开那一刻把整份文档算一遍（O(n)），之后渲染只读快照。
            // 菜单与命令面板共用这一条消息（开/关同一条，同列编辑器口径）。
            Message::StatsToggled => {
                if self.stats_visible {
                    self.close_stats();
                    return Task::none();
                }
                // 装载在途时正文马上要被换掉 ⇒ 不算；busy 同列编辑器的打开守卫。
                if self.busy || self.active_load.is_some() {
                    return Task::none();
                }
                // 浮层互斥：与设置弹窗／命令面板／列编辑器不同框（同列编辑器口径）
                self.close_settings_dialog();
                self.palette_visible = false;
                self.close_column_editor();
                // 从菜单点进来的那一支：卡片盖在菜单上，关掉卡片后不该再露出
                // 一份"刚才点过"的菜单（它已经兑现过了）。
                self.menu_bar_open = None;
                self.stats_snapshot = Some(self.compute_stats_snapshot());
                self.stats_tab = Some(self.tab().id);
                self.stats_visible = true;
                Task::none()
            }
            // 视图重建即可刷新状态栏

            // P153：正文被左键按下 → 查找框转半透明（用户点单：点正文编辑时
            // 别让浮层糊住内容）。关栏/未开栏时零动作；已淡出则幂等返回
            // （连续点正文不重复重建）。
            //
            // 焦点无需在此处理：正文控件的 pointer_focus(true) 已在同一事件
            // 里接管焦点（置位 + 请求 IME），且打断组字由它负责。**反向路径
            // 才需要补**：点查找框的按下被 PressObserver 消费，正文收不到
            // 「区外按下」，故 `FindBoxPressed` 里显式 `pointer_focus(false)`。
            Message::EditorBodyPressed => {
                if self.find_visible && !self.find_dimmed {
                    self.find_dimmed = true;
                }
                Task::none()
            }

            // P125：覆写/插入切换（busy 加载中拒收——编辑同口径）
            Message::ToggleOverwrite => {
                if self.busy {
                    return Task::none();
                }
                let now = {
                    let mut handle = self.cur_handle.borrow_mut();
                    handle.overwrite = !handle.overwrite;
                    handle.overwrite
                };
                self.set_status(if now {
                    self.t(editpad_core::Key::StOverwriteOn).to_owned()
                } else {
                    self.t(editpad_core::Key::StInsertMode).to_owned()
                });
                Task::none()
            }
            // P126：只读锁定切换（Ctrl+R；busy 加载中拒收——编辑同口径）
            Message::ToggleReadOnly => {
                if self.busy {
                    return Task::none();
                }
                // 历史副本的只读是身份而不是锁：解锁会让未落盘的副本被编辑、
                // 甚至被自动保存逻辑当成普通缓冲；要带走请走「另存为」。
                if self.tab().history_preview.is_some() {
                    self.set_status_error(
                        self.t(editpad_core::Key::HistoryPreviewLocked).to_owned(),
                    );
                    return Task::none();
                }
                let now = {
                    let mut handle = self.cur_handle.borrow_mut();
                    handle.read_only = !handle.read_only;
                    handle.read_only
                };
                if now {
                    // 上锁必须同时作废**在途**自动保存：`tab_autosave_ready` 只挡
                    // 新的调度，已经睡下的那条任务醒来照样写盘——「编辑后在防抖
                    // 窗内按 Ctrl+R 上锁」那一格就是这么漏的（P146 的代次闸正是
                    // 为此存在：推进代次，任务醒来见代次不符即作废，不落盘）。
                    self.tab_mut().invalidate_autosave();
                }
                self.set_status(if now {
                    self.t(editpad_core::Key::StReadOnlyOn).to_owned()
                } else {
                    self.t(editpad_core::Key::StReadOnlyOff).to_owned()
                });
                Task::none()
            }
            // ---------- 剪贴板（P4） ----------
            Message::CopyRequested => {
                // P319：三种来源收进**一个**出口（第 67 轮 ⑮ 列块态优先复制块内容
                // → 有选区复制选区 → P122 无选区复制整行含行尾）。分叉各写一次
                // 剪贴板的话，「一次手势恰好一条历史」就要靠三个分支都不漏。
                let text = {
                    let ed = self.cur_handle.borrow();
                    ed.block_copy_text()
                        .or_else(|| ed.selected_text())
                        .unwrap_or_else(|| ed.current_line_copy_text())
                };
                self.clip_write(text)
            }
            Message::CutRequested => {
                // P380：只读闸排在这里，**先于取文与记账**。剪切＝"复制＋删除"，
                // 删除那半边由 `apply_edit` 的总闸拒收，可剪贴板与 `clip_history`
                // 是**先**落的账 ⇒ 只读页按 Ctrl+X 会得到"只复制不剪"外加一条永远
                // 剪不成的废记录，而系统剪贴板已被改写（出了本程序）。菜单那侧早就
                // 按 `menu_writable()` 滤掉了〔剪切〕（`view/overlays.rs:179`），
                // 热键这侧没有＝同一件事两把尺子（定案 R-4／R-20 那一族）。
                // 取文本身也要物化（无选区那支按整行取），所以这道闸还排在它前面。
                if self.read_only_blocks_write() {
                    return Task::none();
                }
                // P385（池 M1）：同一道闸的**另一半**——装载在途时 `apply_edit` 第一道闸
                // 就静默 `return false`（本函数 `:629`，连状态栏都不写），所以剪切在这里
                // 会"记了账却没剪成"。排在只读闸之后是刻意的：两种拒绝里只读那一种要出声
                // （P383 钉过的既有契约），装载在途这一种本来就没有文案，别为它发明一句。
                // ⚠️ 这里**不判 `busy`**：`busy` 不挡打字（`apply_edit` 只挡 `active_load`），
                // 把它一起堵上＝改打字语义，超出这一格范围。
                if self.active_load.is_some() {
                    return Task::none();
                }
                // P319：同 CopyRequested 的单出口口径；三种来源的**后续删除**
                // 分叉一字未改：列块/选区删选区（列块那支仍走同步递归 update，
                // 继承置脏与自动保存调度——Pasted 先例），无选区整行删触及行。
                let (text, follow) = {
                    let ed = self.cur_handle.borrow();
                    if let Some(text) = ed.block_copy_text() {
                        (text, CutFollow::Block)
                    } else if let Some(text) = ed.selected_text() {
                        (text, CutFollow::Range)
                    } else {
                        (ed.current_line_copy_text(), CutFollow::Line)
                    }
                };
                let write = self.clip_write(text);
                match follow {
                    CutFollow::Block => write.chain(self.update(Message::Edit(EditOp::Delete))),
                    CutFollow::Range => write.chain(Task::done(Message::Edit(EditOp::Delete))),
                    CutFollow::Line => write.chain(Task::done(Message::Edit(EditOp::DeleteLines))),
                }
            }
            Message::PasteRequested => {
                // P357（R-14 家族）：剪贴板读取是**异步往返**，期间切页/关页都不被
                // 任何闸拦 ⇒ 回报必须点名它属于哪一页，否则文本会插进"回报那一刻的
                // 活动页"。id 在请求那一刻取，不在回报时取。
                let tab_id = self.tab().id;
                iced::clipboard::read()
                    .map(move |content| Message::Pasted(tab_id, content.unwrap_or_default()))
            }
            Message::Pasted(tab_id, text) => {
                if text.is_empty() {
                    Task::none()
                } else if self.tab().id != tab_id {
                    // 发起页已不是当前页（切走了，或那一页已被关掉）⇒ **当场作废并出声**。
                    // 不落到"现在这一页"＝不写错页；内容仍在系统剪贴板里，再按一次
                    // Ctrl+V 就得到，而静默插进别的页是要命的（P340／P341 同族）。
                    self.set_status_error(editpad_core::Key::StPasteStaleTab.text(self.lang()));
                    Task::none()
                } else {
                    // P322：缩进预处理（开关关着＝原样）
                    let text = self.paste_text_to_apply(text);
                    self.update(Message::Edit(EditOp::InsertText(text)))
                }
            }
            // ---------- P319：从剪贴板历史面板取用一条 ----------
            Message::ClipPick(i) => {
                // 下标越界 = 面板那一帧之后历史变了（例如另一条消息逐出了旧项）。
                // 静默 no-op 比"插入不相干的一条"好，也不许 panic。
                let Some(text) = self.clip_history.get(i).cloned() else {
                    return Task::none();
                };
                // M6（池）：取用要动正文 ⇒ 先过 `apply_edit` 那两道写入闸，再改历史这本账。
                // 改前顺序＝先把那条挪到栈顶、再走可能被拒的插入 ⇒ 正文一字未动，
                // 历史却悄悄换了顺序（还被当成"用过"）。两种拒绝都得挡：
                //   · 只读锁定＝出声那一种（闸用 `read_only_blocks_write`，与其余写操作同一句文案，
                //     前移之后反馈一个字都没少）；
                //   · 装载在途＝**静默**那一种（连状态栏都不写），而面板在装载期间仍打得开
                //     （`PaletteToggled`／`PalettePick` 都不判 busy）⇒ 重排是唯一留下的痕迹。
                // 这里按"发起时的判据"查是成立的：取用与插入在同一次 `update()` 里
                // （P357 已证面板点击与插入之间没有 await），两道闸的输入不会在途中变——
                // 与 P379／P387 那一族"跨异步时刻不对称"不是一回事。判据形状同 `CutRequested`。
                if self.read_only_blocks_write() || self.active_load.is_some() {
                    return Task::none();
                }
                // 取用也是一次"用"：挪到栈顶（MRU），条数不变
                self.clip_history.remove(i);
                self.clip_history.insert(0, text.clone());
                // 插入走既有粘贴路径 ⇒ 置脏、撤销、装载在途那道闸全部继承，
                // 本功能不长第二个写正文的入口。P357：面板取用是**同步**的
                // （点击与插入在同一次 update 里，中间不可能切页），id 取当下这页。
                let tab_id = self.tab().id;
                self.update(Message::Pasted(tab_id, text))
            }
            // ---------- 档3：手动指定本页的语法高亮 ----------
            Message::SyntaxPick(i) => {
                // 与 ClipPick 同一口径：面板条目带**下标**，名字在执行时刻现取
                // （数据源是 OnceLock 里那份排序表，跨帧稳定）。越界静默 no-op。
                let Some(name) = editpad_core::available_syntax_names().into_iter().nth(i) else {
                    return Task::none();
                };
                // 只换高亮器：文档一个字都不动 ⇒ 不置脏、不进撤销栈、也不受
                // 只读锁阻挡（这一格与 `apply_highlight_theme` 同族，不是写操作）。
                {
                    let mut ed = self.cur_handle.borrow_mut();
                    ed.set_language_by_name(Some(&name));
                    ed.apply_highlight_theme(self.dark_mode);
                    ed.set_high_contrast(self.high_contrast.is_some());
                    ed.set_reduce_motion(self.reduce_motion);
                }
                // 档3b：有路径就记进设置（键＝扩展名，或 `.env`/`dockerfile` 这类
                // 取不到扩展名时的整文件名）；未命名页无处可记 ⇒ 如实说"重开回到自动判定"。
                let path = self.tab().path.clone();
                let (saved, note) = match editpad_core::syntax_override_write_key(path.as_deref()) {
                    Some(key) => {
                        self.settings.syntax_overrides.insert(key, name.clone());
                        (
                            self.persist_settings(),
                            self.t(editpad_core::Key::HintSyntaxRemembered).to_owned(),
                        )
                    }
                    None => (
                        true,
                        self.t(editpad_core::Key::HintReloadAutoDetect).to_owned(),
                    ),
                };
                // 覆盖写进内存照常生效；写盘失败时 persist 已写明错误，不许用成功回声盖掉。
                if saved {
                    self.set_status(format!(
                        "{} {}（{}）",
                        self.t(editpad_core::Key::HintSyntaxSet),
                        name,
                        note
                    ));
                }
                Task::none()
            }
            // ---------- 档3b：取消这一类文件的手动指定 ----------
            Message::SyntaxAutoDetect => {
                let path = self.tab().path.clone();
                let mut saved = true;
                if let Some(key) = editpad_core::syntax_override_write_key(path.as_deref()) {
                    self.settings.syntax_overrides.remove(&key);
                    saved = self.persist_settings();
                }
                // 本页立刻收回自动判定那三层。样本取文档头一份，与装载／会话恢复
                // 同一个口径（`head_sample`），否则首行判据会看不到内容。
                let sample = head_sample(&self.cur_handle.borrow().doc);
                let language = editpad_core::resolve_language_with(
                    &self.settings.syntax_overrides,
                    path.as_deref(),
                    &sample,
                );
                {
                    let mut ed = self.cur_handle.borrow_mut();
                    ed.set_language_by_name(language.as_deref());
                    ed.apply_highlight_theme(self.dark_mode);
                    ed.set_high_contrast(self.high_contrast.is_some());
                    ed.set_reduce_motion(self.reduce_motion);
                }
                if saved {
                    self.set_status(self.t(editpad_core::Key::HintSyntaxAutoRestored).to_owned());
                }
                Task::none()
            }
            // ---------- 正文右键菜单（P308） ----------
            Message::EditorContextMenu(x, y) => {
                // 与标签右键菜单互斥：同一时刻只允许一个浮层菜单在场，
                // 否则两层背板互相吞事件
                self.tab_context_menu = None;
                self.menu_anchor = (x, y);
                self.editor_context_menu = true;
                // 菜单项经 `EditorCtxCommand` 转发给「当下这一页」⇒ 记下它开在哪一页上，
                // 移除页的漏斗按这份 id 重认那一页还在不在（P336 只挂在 set_active_tab）
                self.editor_context_menu_tab = Some(self.tab().id);
                Task::none()
            }
            Message::EditorContextMenuClosed => {
                self.close_editor_context_menu();
                Task::none()
            }
            Message::EditorCtxCommand(inner) => {
                self.close_editor_context_menu();
                self.update(*inner)
            }
            // ---------- 按键分发与热键捕获（P62） ----------
            Message::KeyPressed(key, modifiers) => {
                // 热键捕获态拦截：Esc 直接取消（简单状态清除，无需消息
                // 往返）；可作热键的按键经 HotkeyCaptureKey 走校验提交
                if self.hotkey_capture.is_some() {
                    if let keyboard::Key::Named(Named::Escape) = &key {
                        self.hotkey_capture = None;
                        self.clear_status();
                        return Task::none();
                    }
                    if let Some(combo) = combo_string(modifiers, &key) {
                        return Task::done(Message::HotkeyCaptureKey(combo));
                    }
                    return Task::none();
                }
                // P129：面板可见时拦截导航/执行/关闭。输入框捕获的字符
                // 键不会到达本层（订阅只转发 Ignored 事件）——打字不串。
                if self.palette_visible {
                    match (&key, modifiers) {
                        (keyboard::Key::Named(Named::ArrowUp), _) => {
                            return Task::done(Message::PaletteMove(false))
                        }
                        (keyboard::Key::Named(Named::ArrowDown), _) => {
                            return Task::done(Message::PaletteMove(true))
                        }
                        (keyboard::Key::Named(Named::Enter), _) => {
                            return Task::done(Message::PaletteExecute)
                        }
                        // P321：面板里选中一条命令按 F4 = 直接给它赋键
                        (keyboard::Key::Named(Named::F4), _) => return self.palette_assign_key(),
                        (keyboard::Key::Named(Named::Escape), _) => {
                            self.palette_visible = false;
                            // P151：焦点还给正文
                            self.focus_editor();
                            return Task::none();
                        }
                        _ => {}
                    }
                }
                // B9：列编辑器对话框可见时 Enter=确认 / Esc=取消（先于
                // 列块 Esc 清块分支——对话框开着时 Esc 语义属于对话框）。
                // ⚠️ 这一臂**实际接得到的键**比这两行注释说的窄：四个输入框接了 P151
                // 那把钥匙之后，字符键与 Enter 都被聚焦的框吃掉（上游 `text_input` 只在
                // 设了 `on_submit` 时才 publish＋capture，本仓四框都设了），Escape 更是
                // **无条件**被吃掉并让框失焦 ⇒ 落到这里的只有"焦点不在框里"那一档
                // （刚按过第一下 Esc、或用户从头到尾没碰过输入框）。
                if self.column_editor_visible {
                    match (&key, modifiers) {
                        (keyboard::Key::Named(Named::Escape), _) => {
                            self.close_column_editor();
                            return Task::none();
                        }
                        (keyboard::Key::Named(Named::Enter), _) => {
                            return Task::done(Message::ColumnEditorConfirmed);
                        }
                        // Tab 既不是 `text_input` 处理的字符键、也不在它那一份命名键
                        // 表里 ⇒ 漏到本层。而列块态 `TabKey(false)` ＝**逐行插制表符**
                        // （实测 `"aa\nbb"` → `"a\t\nb\t"`）：在对话框里按 Tab 的人想的是
                        // "下一栏"，绝不是"改正文"。这里既不做栏间导航（那要新增"当前
                        // 哪一栏"这份状态）也不写正文，就地吞掉。
                        (keyboard::Key::Named(Named::Tab), _) => return Task::none(),
                        _ => {}
                    }
                }
                // 组字（IME 预编辑）中：Esc 是"取消候选/取消组字"的系统手势。
                // 只交给输入法（它会发 Preedit("") 收尾），不许落到下面的
                // 浮层/关窗语义——否则打中文时按一下 Esc 就退出应用。
                if let keyboard::Key::Named(Named::Escape) = &key {
                    if self.cur_handle.borrow().preedit_active() {
                        return Task::none();
                    }
                }
                // 2026-12-17：一次性裁决/浮层（重开确认、关窗/批量关闭/外部修改
                // 等提示、查找栏/面板/菜单…）必须先于多光标折叠与列块清除消费 Esc。
                // 原顺序先折叠多光标/清块并 return，导致确认条仍在、原集合却已丢；
                // 与 `dismiss_all_prompts` 的「有浮层＝只收起、空场才关窗」两段语义
                // 同一优先级。热键录制/命令面板/列编辑器/IME 组字仍按上方各自的
                // 顶层语义先行；此处只在它们之后、多光标/列块之前收其余提示。
                // 无提示时返回 false，继续走原多光标/列块/关窗路径。
                if let keyboard::Key::Named(Named::Escape) = &key {
                    if self.dismiss_all_prompts() {
                        return Task::none();
                    }
                }
                // B10 多光标：Esc = 折叠为单光标（设计 §3.3），先于列块
                // Esc 清块分支消费按键（在场提示已在上一段优先消费）
                if let keyboard::Key::Named(Named::Escape) = &key {
                    if self.cur_handle.borrow().has_multi() {
                        self.cur_handle.borrow_mut().collapse_multi();
                        return Task::none();
                    }
                }
                // 第 67 轮 ⑮：列块选区时 Esc 先清块并消费按键
                // （不与热键捕获/状态栏菜单的 Esc 语义叠加）。同步清除 +
                // CancelBlock 消息幂等兜底（架构惯例走编辑入口）
                if let keyboard::Key::Named(Named::Escape) = &key {
                    if self.cur_handle.borrow().has_block() {
                        self.cur_handle.borrow_mut().clear_block();
                        return Task::done(Message::Edit(EditOp::CancelBlock));
                    }
                }
                match handle_key(key, modifiers, &self.settings.hotkeys) {
                    Some(message) => Task::done(message),
                    None => Task::none(),
                }
            }
            // ---------- 高亮后台分批补建（P12） ----------
            Message::HighlightPaveNeeded => self.schedule_highlight_pave(),
            Message::FormatJson => {
                const FORMAT_JSON_MAX_CHARS: usize = 4_000_000;
                // 忙闸排在一切写入之前（池 ⑪＝P374）：兄弟 `ConvertEol` 一直有这道闸，
                // 本臂 P334 补只读闸时漏了它。缺它的形状＝当前这一页正有一次在途重载
                // 要把它整体换掉（〔重载〕按页 id 落回同一页、不切页），此时格式化会写到
                // 旧正文上、置脏并推进版本，而状态栏写着「已格式化 JSON」；到货之后
                // `reset_document` 把这一切抹掉＝用户那一下什么都没留下，只留下一句假话。
                if self.io_channel_busy() {
                    return Task::none();
                }
                // 仅当前语法为 JSON 时生效（P22 第二批：按当前语法判断）
                if self.cur_handle.borrow().highlight_syntax_name().as_deref() != Some("JSON") {
                    self.set_status(self.t(editpad_core::Key::StJsonOnly).to_owned());
                    return Task::none();
                }
                // 只读闸排在物化全文之前：格式化走 `replace_whole_document`，
                // 不经 `apply_edit` 那道总闸（定案 R-4 的同一条外延）。
                if self.read_only_blocks_write() {
                    return Task::none();
                }
                let (text, chars, eol) = {
                    let ed = self.cur_handle.borrow();
                    (ed.doc.to_text(), ed.doc.text_len(), ed.doc.line_ending())
                };
                if chars > FORMAT_JSON_MAX_CHARS {
                    // 单遍重排是同步操作，超大文件会冻结 UI——先挡下并提示
                    self.set_status(format!(
                        "{}{chars}{}{FORMAT_JSON_MAX_CHARS}{}",
                        self.t(editpad_core::Key::StTooLargeJsonPrefix),
                        self.t(editpad_core::Key::StTooLargeJsonMiddle),
                        self.t(editpad_core::Key::StTooLargeJsonSuffix)
                    ));
                    return Task::none();
                }
                match editpad_core::format_json(&text) {
                    Ok(pretty) => {
                        // P384：格式化只该改缩进与换行的**位置**，不该顺手改行尾。
                        // `format_json` 的输出只发 "\n"，而 `Document::from_str` 按内容
                        // 检出行尾 ⇒ 一份 CRLF 的 .json（Windows 最常见形态）格式化一次
                        // 就整篇变 LF：状态栏行尾徽章跳档、整文件被记成已改并排一次自动
                        // 保存＝磁盘上整篇翻动。〔行尾转换〕是一条显式命令，用户没要求过。
                        // 归一复用兄弟入口 `ConvertEol` 的同一份算式（`LineEnding::normalize`），
                        // 不长第二个归一器；JSON 串里的换行都以 `\n` 转义形式写出（json.rs:315），
                        // 所以输出里每个裸换行都是结构换行，整体归一是安全的。
                        let pretty = eol.normalize(&pretty);
                        // 与 ConvertEol 的 `new_text == text`、大小写转换的
                        // `out == src` 同一条 no-op 口径：已经规范的 JSON 再格式化
                        // 一次，逐字没有变化就不该 replace_whole_document。否则
                        // 干净页被置脏、版本推进排无谓自动保存、撤销栈多一格、
                        // 选区与光标被重置到文首，还回报「已格式化」制造假后果。
                        // 归一后的输出与原文比，CRLF/LF 已规范的两档都能正确命中。
                        if pretty == text {
                            return Task::none();
                        }
                        // replace_whole_document 内部快照 → 可撤销；光标复位到文首
                        self.cur()
                            .borrow_mut()
                            .replace_whole_document(editpad_core::Document::from_str(&pretty));
                        self.tab_mut().dirty = true;
                        // P18：内容版本与防抖起点同步推进
                        self.tab_mut().note_mutation();
                        self.set_status(self.t(editpad_core::Key::StJsonFormatted).to_owned());
                        if self.find_visible {
                            // 内容变了：命中表过期，走后台防抖重扫（P10 同款）
                            let find_task = self.schedule_find_scan();
                            return Task::batch([find_task, self.maybe_schedule_autosave()]);
                        }
                        self.maybe_schedule_autosave()
                    }
                    Err(error) => {
                        self.set_status_error(
                            self.t_suffix(editpad_core::Key::StJsonFailed, &error.to_string()),
                        );
                        Task::none()
                    }
                }
            }
            Message::HlPaveProgress(gen, strides_done) => {
                // 双重代次检查：任务登记一致且高亮器未换代（换文件后
                // 旧任务的迟到进度不得污染新会话的状态栏）
                if self.hl_paving == Some(gen)
                    && self.cur_handle.borrow().highlight_generation() == Some(gen)
                {
                    let total_strides = (self.cur_handle.borrow().doc.line_count()
                        / editpad_core::highlight::STRIDE)
                        .max(1);
                    let pct = (strides_done as usize).min(total_strides) * 100 / total_strides;
                    self.set_status(format!(
                        "{}{pct}{}",
                        self.t(editpad_core::Key::StSyntaxAnalyzing),
                        self.t(editpad_core::Key::StSyntaxAnalyzingMiddle)
                    ));
                }
                Task::none()
            }
            Message::HlPaved(gen, tab_id, paved) => {
                if self.hl_paving == Some(gen) {
                    self.hl_paving = None;
                    // P146：按发起页 id 归页安装——曾装进「回报时刻的活动
                    // 页」：A 页大文件铺建中切到 B 页（同语言小文件、代次
                    // 同为 0），A 的检查点状态被装进 B，B 全文按 A 的语法
                    // 状态错色。页已被关则结果整体丢弃。
                    let installed = self.tabs.iter().position(|t| t.id == tab_id).map(|idx| {
                        self.tabs[idx]
                            .editor
                            .borrow_mut()
                            .install_highlighter_if_current(gen, *paved)
                    });
                    // 代次一致才安装；期间编辑过则整体丢弃——缺口由下一帧
                    // needs_paving 重新评估并续排（从存活检查点出发，代价小）
                    let _ = installed;
                    if self
                        .status
                        .starts_with(self.t(editpad_core::Key::StSyntaxAnalyzing))
                    {
                        self.clear_status();
                    }
                }
                Task::none()
            }
            Message::CaretTick => {
                // 打磨项：翻转闪烁相位（update 本身会触发重绘）。
                // P53：一条链两用——竖直滚动条淡出动画期间切换 33ms 快拍
                // 驱动渐变（相位翻转由 tick_blink 按真实间隔门控，不受影响），
                // 其余时间维持 ~530ms 常规节拍。
                // P149：节拍已改订阅时钟驱动（见 subscription 的 tick_stream），
                // 间隔随淡出态重键订阅，本臂只做相位翻转。
                self.cur_handle.borrow_mut().tick_blink();
                Task::none()
            }
            Message::PreviewToggled => {
                // 仅 Markdown 语法页可开预览（按钮本身已禁用，此处双保险）
                if self.cur_handle.borrow().highlight_syntax_name().as_deref() == Some("Markdown") {
                    self.preview_visible = !self.preview_visible;
                } else {
                    self.set_status(self.t(editpad_core::Key::StPreviewMarkdownOnly).to_owned());
                }
                Task::none()
            }
            // ---------- 浮层弹窗定位（P39/P40） ----------
            Message::CursorMoved(p) => {
                self.cursor_pos = (p.x, p.y);
                Task::none()
            }
            Message::ViewportResized(w, h) => {
                self.viewport_size = (w, h);
                // P102：窗口尺寸记忆（0,0 = 未知窗口，跳过；实测正常值
                // 才记录）。节流：拖动/拉伸每帧事件，2s 才落盘一次，
                // 关闭路径 handle_close_request 兜底落盘最后状态。
                if w > 0.0 && h > 0.0 && self.geometry_is_memorable() {
                    // 全屏期间连**内存里**那份 settings 都不许被全屏值覆写：落盘还有
                    // 别的出口（切主题／记最近文件／关窗兜底），只挡节流挡不住它们。
                    // `viewport_size` 本身照记——那是这一帧的真实绘制尺寸。
                    self.settings.window_width = Some(w);
                    self.settings.window_height = Some(h);
                    self.persist_geometry_if_due();
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// B9：列编辑器「确定」——校验草稿并生成插入文本，关闭对话框后经
    /// `EditOp::InsertText` 进列块插入管线（`insert_into_block`：撤销
    /// 单快照/书签/失效汇点/busy/只读总闸全继承，零新编辑路径）。
    /// 校验失败 = 对话框保持打开 + 状态栏错误提示（不静默丢弃输入）。
    pub(super) fn column_editor_confirm(&mut self) -> Task<Message> {
        if !self.column_editor_visible {
            return Task::none();
        }
        let d = self.column_editor.clone();
        let payload = if !d.number_mode {
            if d.text.is_empty() {
                Err(self.t(editpad_core::Key::ColumnEditorNoText).to_owned())
            } else {
                Ok(d.text)
            }
        } else {
            self.column_editor_sequence(&d)
        };
        match payload {
            Ok(text) => {
                self.close_column_editor();
                self.clear_status();
                // 递归 update（Pasted 同款先例）：busy/只读守卫在
                // apply_edit 总闸二次生效，这里不重复裁决
                self.update(Message::Edit(EditOp::InsertText(text)))
            }
            Err(msg) => {
                self.set_status_error(msg);
                Task::none()
            }
        }
    }

    /// 序号模式校验与生成：数值解析 + 块行数检查 + 封顶拒绝，文本由
    /// `sequence_lines` 纯函数生成（多行拼接后与文本模式共用插入路径）。
    pub(super) fn column_editor_sequence(&self, d: &ColumnEditorDraft) -> Result<String, String> {
        let start: i64 = d.start.trim().parse().map_err(|_| {
            self.t(editpad_core::Key::ColumnEditorStartInteger)
                .to_owned()
        })?;
        let step: i64 = d.step.trim().parse().map_err(|_| {
            self.t(editpad_core::Key::ColumnEditorStepInteger)
                .to_owned()
        })?;
        let width: usize = d
            .pad_width
            .trim()
            .parse()
            .map_err(|_| self.t(editpad_core::Key::ColumnEditorPadInteger).to_owned())?;
        if width > editor::MAX_COLUMN_SEQ_WIDTH {
            return Err(format!(
                "{}{}{}",
                self.t(editpad_core::Key::StColumnEditorPadCapPrefix),
                editor::MAX_COLUMN_SEQ_WIDTH,
                self.t(editpad_core::Key::StColumnEditorPadCapSuffix)
            ));
        }
        let rows = match self.cur_handle.borrow().active_block() {
            Some((r0, r1, _, _)) => r1 - r0 + 1,
            None => return Err(self.t(editpad_core::Key::ColumnEditorNoBlock).to_owned()),
        };
        if rows > editor::MAX_COLUMN_SEQ_ROWS {
            return Err(format!(
                "{}{rows}{}{}",
                self.t(editpad_core::Key::StColumnEditorRowsPrefix),
                self.t(editpad_core::Key::StColumnEditorRowsMiddle),
                editor::MAX_COLUMN_SEQ_ROWS
            ));
        }
        Ok(editor::sequence_lines(rows, start, step, d.base, width, d.hex_upper).join("\n"))
    }

    /// 整窗模态浮层在场吗——这类浮层开着时正文不接受任何改内容动作。
    ///
    /// 只列**会接管键盘或整窗背板的模态**：设置弹窗、列编辑器对话框、命令面板、
    /// 文档统计卡片。前两者开着时焦点归文本框，而文本框在框外点击时会静默失焦
    /// （上游 `text_input.rs:725`；面板那张结果列表还是 `scrollable`，点一下滚动区
    /// 就够），之后的键会经热键表变成 `EditOp`；统计卡片没有输入框，但整窗背板
    /// 挡着正文，`Ctrl+V`/`Ctrl+Z` 这类不经按键路由的动作同样不该落到背后的文档上。
    /// 菜单类浮层不在此列（它们不是键盘输入目标，点击即执行/收起）。
    ///
    /// 新增一个「打开即把焦点交给文本框」或「带整窗背板」的模态时，必须把它
    /// 登记到这里——`apply_edit` 的写入闸只问这一处。
    pub(crate) fn modal_text_input_open(&self) -> bool {
        self.settings_visible
            || self.column_editor_visible
            || self.palette_visible
            || self.stats_visible
    }

    /// 第 404 轮：转表格（含对齐意图）「没动」时状态栏那句话。
    fn md_table_skip_hint(&self, skip: editpad_core::md_table::TableSkip) -> String {
        use editpad_core::md_table::TableSkip as S;
        match skip {
            S::NoDelimiter => self.t(editpad_core::Key::StMdTableNoDelimiter).to_owned(),
            S::AlreadyTable => self.t(editpad_core::Key::StMdTableAlready).to_owned(),
        }
    }

    /// 第 404 轮：对齐类命令「没动」时状态栏那句话（自动与显式入口共用）。
    fn align_skip_hint(&self, skip: editpad_core::align::AlignSkip) -> String {
        use editpad_core::align::AlignSkip as S;
        match skip {
            S::NoDelimiter => self.t(editpad_core::Key::StAlignNoDelimiter).to_owned(),
            S::AlreadyAligned => self.t(editpad_core::Key::StAlignAlready).to_owned(),
        }
    }

    /// 执行一次按键编辑；返回是否真的改动了文本。
    pub(super) fn apply_edit(&mut self, op: EditOp) -> bool {
        // 加载进行中不接收编辑，避免打到即将被替换的旧文档上
        if self.active_load.is_some() {
            return false;
        }
        // 带文本框的整窗模态（设置弹窗／列编辑器对话框）在场时，正文没有可编辑
        // 的理由（背板挡住一切鼠标落点），任何改内容的动作一律拒收。判据与只读锁
        // 同一份 `edit_op_mutates`。
        //
        // 这一闸兜的是**键到不了正文**那条不变量：模态开着时焦点在文本框
        // （开栏即接管），但上游 `text_input` 在任何一次落在框外的点击时都会
        // 清掉 `is_focused`（`text_input.rs:725`）——点一下分类按钮或列编辑器的
        // 模式/进制按钮，之后的字符键就经 `Status::Ignored` → 热键表 →
        // `EditOp::InsertText`（列块态打字＝**逐行替换**）；Ctrl+V/Ctrl+Z 这类则
        // 根本不经过按键路由。收在 `apply_edit` 这一处，三条路一个判据。
        //
        // ⚠️ 列编辑器的「确定」先关对话框再派发 `Edit`（见 `column_editor_confirm`），
        // 所以不会撞上这道闸。
        if self.modal_text_input_open() && edit_op_mutates(&op) {
            return false;
        }
        // P126：只读锁定总闸——改内容动作拒收（判定 fail-safe：未列入
        // 「纯导航/纯标注」白名单的变体一律视为可变拒绝），被拒动作
        // 不清列块、不留任何状态痕迹
        if self.cur_handle.borrow().read_only && edit_op_mutates(&op) {
            self.set_status(self.t(editpad_core::Key::StDocReadOnlyLocked).to_owned());
            return false;
        }

        use EditOp as E;
        // 第 63 轮起 hint 升级为 String：插入日期时间等动态反馈不再
        // 需要 'static（曾用 leak() 属内存泄漏，已纠正）
        let mut hint: Option<String> = None;
        // 第 67 轮 ⑮：列块态只在白名单内存活（输入/退格/删除/块内 Tab 走
        // 块分支），其余任何编辑动作先清块——单点收口防漏清。
        // 池 ⑩：Tab 的两向都在名单里——`TabKey(false)` 走块内插制表符，
        // `TabKey(true)` 要让 `indent_touched_lines` **看得见块的行范围**
        // （改前它先被这道闸清掉，于是反缩进只作用主光标那一行）。两支的块
        // 都由操作自己收掉，不是留给这道闸。
        // 池 ⑧：Undo/Redo 同样必须在名单内（与下面 P326 那条多光标闸门同一条
        // 口径）：这道闸在 `editor.undo()` **之前**执行，改前失败的撤销（栈空）
        // 也照样吃掉用户刚框好的矩形，而回报是「没有更多可撤销」——按错一下
        // 不该有后果。清块本身没丢：`undo()`/`redo()` 只在真的取到快照时才清
        // （editor/undo.rs），成功那半边由用例
        // `undo_failure_preserves_the_column_block` 的后两格钉住。
        if !matches!(
            op,
            E::InsertText(_)
                | E::TypedPair(_)
                | E::Backspace
                | E::Delete
                | E::CancelBlock
                | E::TabKey(_)
                | E::Undo
                | E::Redo
        ) {
            self.cur_handle.borrow_mut().clear_block();
        }
        // 多光标存活白名单：InsertText/Backspace/Delete（跨行同步编辑）
        // + 全部 Motion（逐光标导航与 Shift 扩选）+ CancelBlock +
        // AddNextMatch + SplitSelectionByLines（造集合的动作本身）；
        // 白名单外一律先折叠为单光标再走既有路径——单点收口防漏折。
        // Undo/Redo 必须在名单内（P326）：这道闸**不得改动** undo()/redo() 将要
        // 对换的任何字段（doc/cursor/anchor/bookmarks/extra_cursors，见
        // editor/undo.rs）。改前只有 extra_cursors 被这里清掉 ⇒ 撤销时压进 redo
        // 栈的那一格记下的是已清空的集合，重做再把空集合换回来：撤销看着是对的
        // （它从历史快照恢复），撤销→重做之后多光标全灭。设计 §3.5 那句
        // 「先折叠、快照恢复随即覆写」只在 undo 半边成立。
        if self.cur_handle.borrow().has_multi()
            && !matches!(
                op,
                E::InsertText(_)
                    | E::TypedPair(_)
                    | E::Backspace
                    | E::Delete
                    | E::Enter
                    | E::CancelBlock
                    | E::TabKey(_)
                    | E::AddNextMatch
                    | E::SplitSelectionByLines
                    | E::Undo
                    | E::Redo
                    | E::Motion(_, _)
            )
        {
            self.cur_handle.borrow_mut().collapse_multi();
        }
        // P38：撤销/重做后内容是否恰好回到落盘基线（打字/删除路径不查询，
        // 维持保守置脏，避免大文档每键全量比对）
        let mut back_to_saved = false;

        // 回车在 Markdown 页要接住列表（编辑面）。判据与预览同一口径＝现量语法名，
        // 非 .md 页一律走原来的智能缩进回车。
        let md_page =
            self.cur_handle.borrow().highlight_syntax_name().as_deref() == Some("Markdown");

        let mut editor = self.cur_handle.borrow_mut();
        let changed = match op {
            E::Motion(motion, extend) => {
                editor.apply_motion(motion, extend);
                false
            }
            E::SelectAll => {
                editor.select_all();
                false
            }
            E::Undo => {
                let changed = editor.undo();
                if !changed {
                    hint = Some(self.t(editpad_core::Key::HintNoMoreUndo).to_owned());
                } else {
                    back_to_saved = editor.is_at_saved_content();
                }
                changed
            }
            E::Redo => {
                let changed = editor.redo();
                if !changed {
                    hint = Some(self.t(editpad_core::Key::HintAtLatest).to_owned());
                } else {
                    back_to_saved = editor.is_at_saved_content();
                }
                changed
            }
            E::InsertText(text) => insert_typed(&mut editor, &text),
            // P449（路线图 B11）：打下配对表里的一个字符（开括号或闭括号）。
            // 开关关着时走的就是上面那条 `insert_typed`——"默认关 ⇒ 逐字节与引入
            // 本功能前相同"这条证明握在这里，不靠运行时再判一次形状。
            E::TypedPair(c) => {
                let typed = c.to_string();
                if !self.settings.auto_pair_brackets {
                    insert_typed(&mut editor, &typed)
                } else {
                    match editpad_core::pairing::pair_action(&editor.pair_probe(c)) {
                        // 判据只会对表里的开括号说"补对"；这里查不到配对意味着
                        // 两张表脱钩 ⇒ 退回普通插入，不 panic 也不补半个
                        editpad_core::pairing::PairAction::InsertPair => {
                            match editpad_core::closer_for(c) {
                                Some(close) => {
                                    editor.insert_pair(c, close);
                                    true
                                }
                                None => insert_typed(&mut editor, &typed),
                            }
                        }
                        // 越过那一下不改内容 ⇒ 恒 false：不置脏、不排自动保存
                        editpad_core::pairing::PairAction::SkipOver => {
                            editor.skip_auto_closer();
                            false
                        }
                        editpad_core::pairing::PairAction::Plain => {
                            insert_typed(&mut editor, &typed)
                        }
                    }
                }
            }
            E::Backspace => {
                // 列块态下退格 = 删块内容；返回值判定是否真删了内容
                //（文档原点是静默 no-op，不得触发置脏/自动保存）
                if editor.has_block() {
                    editor.delete_block_content()
                } else if let Some(changed) = editor.multi_edit(editor::MultiEditKind::Backspace) {
                    changed
                } else {
                    editor.backspace()
                }
            }
            E::Delete => {
                // 文档末尾的 Delete 同样可能是空操作
                if editor.has_block() {
                    editor.delete_block_content()
                } else if let Some(changed) = editor.multi_edit(editor::MultiEditKind::Delete) {
                    changed
                } else {
                    editor.delete_forward()
                }
            }
            E::AddNextMatch => {
                // B10 Phase 2：添加下一匹配（Ctrl+M，纯光标集操作不置脏）；
                // Err = 具体原因上状态栏（不在词上/无匹配/封顶）——P155 起
                // 错误是类型化的，按当前界面语言取文
                if let Err(err) = editor.add_next_match() {
                    hint = Some(err.text(self.lang()));
                }
                false
            }
            E::SplitSelectionByLines => {
                // B10 二期首批：拆行多选（纯光标集操作，不改文档 ⇒ 恒 false
                // 不置脏）。Err = 无选区／超封顶，同 AddNextMatch 走状态栏；
                // 结构性互斥（折行开／列块／组字）静默不应，与既有口径一致
                if let Err(err) = editor.split_selection_by_lines() {
                    hint = Some(err.text(self.lang()));
                }
                false
            }
            E::CancelBlock => {
                // 第 67 轮 ⑮：Esc 取消列块（固定语义不入注册表）
                editor.clear_block();
                // P135：Esc 同时取消拖拽会话（选区保留）
                editor.cancel_dnd();
                false
            }
            // P135（路线图 B8）：拖拽释放——移动/复制当前选区到落点
            //（busy/只读守卫已在本函数头部把关）
            E::DropSelection { line, col, copy } => {
                editor.finish_drop_selection(crate::editor::CursorPos { line, col }, copy)
            }
            // ---------- 行操作套件（第 57 轮） ----------
            E::DeleteLines => editor.delete_current_lines(),
            E::DuplicateLines => editor.duplicate_current_lines(),
            E::MoveLinesUp => editor.move_current_lines(true),
            E::MoveLinesDown => editor.move_current_lines(false),
            // ---------- 大小写转换与行首尾清理（第 58 轮） ----------
            E::ConvertCase(kind) => editor.convert_case(kind),
            E::ConvertWidth(dir) => editor.convert_width(dir),
            E::SpaceCjkLatin => editor.space_cjk_latin(),
            E::NormalizeCjkPunctuation => editor.normalize_cjk_punctuation(),
            // 第 401 轮：按分隔符对齐。成功那一侧静默（正文自己说话，且 changed
            // 分支会清普通提示）；两种「没动」各给一句回声，否则用户分不清
            // 「没找到分隔符」和「本来就对齐」。
            E::AlignColumns => match editor.align_columns() {
                Ok(()) => true,
                Err(skip) => {
                    hint = Some(self.align_skip_hint(skip));
                    false
                }
            },
            // 第 404 轮：显式分隔符（逗号/分号/制表符）——不猜，用户点名
            E::AlignColumnsWith(delim) => match editor.align_columns_with(delim) {
                Ok(()) => true,
                Err(skip) => {
                    hint = Some(self.align_skip_hint(skip));
                    false
                }
            },
            // 第 403 轮：转 Markdown 表格。与对齐同口径：成功静默，两种「没动」各一句
            E::ToMarkdownTable => match editor.convert_to_markdown_table() {
                Ok(()) => true,
                Err(skip) => {
                    hint = Some(self.md_table_skip_hint(skip));
                    false
                }
            },
            // 第 404 轮：转表格的对齐意图两条（共用 TableSkip 的三档回声）
            E::ToMarkdownTableAligned(align) => {
                match editor.convert_to_markdown_table_aligned(align) {
                    Ok(()) => true,
                    Err(skip) => {
                        hint = Some(self.md_table_skip_hint(skip));
                        false
                    }
                }
            }
            // 第 404 轮：表格 → CSV/TSV 的反向导出
            E::TableToDelimited(delim) => match editor.table_to_delimited(delim) {
                Ok(()) => true,
                Err(editpad_core::md_table::ExportSkip::NotTable) => {
                    hint = Some(self.t(editpad_core::Key::StMdTableNotTable).to_owned());
                    false
                }
            },
            E::TrimLines(mode) => editor.trim_touched_lines(mode),
            // ---------- 行排序与去重（第 59 轮） ----------
            E::SortLines(order) => editor.sort_lines(order),
            E::RemoveDuplicateLines => editor.remove_duplicate_lines(),
            // ---------- 书签套件（第 60 轮） ----------
            // 开关/跳转/清除不改动文本：恒返回 false（不置脏、不排自动
            // 保存）；书签状态本身随快照回滚，无需应用层善后
            E::ToggleBookmark => {
                editor.toggle_bookmark();
                false
            }
            E::BookmarkNext => {
                if !editor.next_bookmark(true) {
                    hint = Some(self.t(editpad_core::Key::HintNoOtherBookmark).to_owned());
                }
                false
            }
            E::BookmarkPrev => {
                if !editor.next_bookmark(false) {
                    hint = Some(self.t(editpad_core::Key::HintNoOtherBookmark).to_owned());
                }
                false
            }
            E::BookmarksClearAll => {
                if !editor.clear_bookmarks() {
                    hint = Some(self.t(editpad_core::Key::StNoBookmarks).to_owned());
                }
                false
            }
            // 删除标记行是真编辑：照常置脏 + 排自动保存 + 触发查找重扫
            E::RemoveBookmarkedLines => editor.remove_bookmarked_lines(),
            // 复制标记行在消息层前置拦截（apply_edit 只返回 bool，带不出
            // 剪贴板 Task）；本分支仅为 match 穷尽性兜底，正常路径不可达
            E::CopyBookmarkedLines => false,
            // P310 两条同款：正常路径由消息层拦截（要带「新增几条」与剪贴板）
            E::MarkHitLinesAsBookmarks | E::CopyHitLines => false,
            // ---------- 括号匹配（第 61 轮） ----------
            // 纯光标移动：恒返回 false（不置脏），失败给状态栏提示
            E::JumpToMatchingBracket => {
                if !editor.jump_to_matching_bracket() {
                    hint = Some(self.t(editpad_core::Key::HintNoBracketPair).to_owned());
                }
                false
            }
            // ---------- P312（路线图 C11）：光标跳转历史 ----------
            // 同样纯光标移动：恒 false（不置脏）。空栈给一条状态栏提示——
            // 新按钮/新键位不该靠用户猜，与括号配对跳转同口径
            E::NavBack => {
                if !editor.nav_back() {
                    hint = Some(self.t(editpad_core::Key::HintNavNothingBack).to_owned());
                }
                false
            }
            E::NavForward => {
                if !editor.nav_forward() {
                    hint = Some(self.t(editpad_core::Key::HintNavNothingFwd).to_owned());
                }
                false
            }
            // ---------- 行操作扩充（第 62 轮） ----------
            E::ConvertTabsSpaces(kind) => editor.convert_tabs_spaces(kind),
            E::MergeLines => editor.merge_lines(),
            E::SplitLine => editor.split_line(),
            E::DeleteEmptyLines(kind) => editor.delete_empty_lines(kind),
            // ---------- 行注释切换（第 64 轮） ----------
            // 第 64 轮：行注释切换。第 315 轮 C6：语法没有行注释前缀（Markdown）时
            // 一个字都不该动——改前 .md 页落进 `_ => "//"`，Ctrl+Q 往正文里插斜杠
            E::ToggleLineComment => {
                if editor.comment_prefix_for().is_none() {
                    hint = Some(
                        self.t(editpad_core::Key::StNoLineCommentForSyntax)
                            .to_owned(),
                    );
                    false
                } else {
                    editor.toggle_line_comment()
                }
            }
            // ---------- 档5 第六笔：块注释切换 ----------
            // 判不出成对标记的语法必须一个字都不动——与上面行注释那一臂同一条口径：
            // 拒绝不是"没做成"，而是"这一门的注释形状根本不该由本动作来写"
            // （理由逐格记在 core 的 NO_BLOCK_COMMENT / 换行形状否决里）。
            E::ToggleBlockComment => {
                if editor.block_delims_for().is_none() {
                    hint = Some(
                        self.t(editpad_core::Key::StNoBlockCommentForSyntax)
                            .to_owned(),
                    );
                    false
                } else {
                    editor.toggle_block_comment()
                }
            }
            // ---------- P121：智能缩进与选区块缩进 ----------
            // 回车不入列块白名单：列块态按回车先收块再智能缩进（原「向块
            // 内插换行」无实用语义）；Tab 两向都在白名单里——加缩进仍是块内插
            // 制表符（与 InsertText 同路），反缩进交给 `indent_touched_lines`
            // 的块分支去作用**块跨的每一行**（它自己把块收掉）；无块时按原语义
            // （无选区 Tab=插制表符、Shift+Tab=当前行反缩进，函数内兜底）
            E::Enter => {
                // 次序是判据的一部分：Markdown 页先走它自己的续写判据（列表/引用），
                // 那一支的落点永远压过花括号推断——`- 甲` 后面该接的是 `- `，不是加一档。
                // 再才是智能缩进（默认关，B11 口径）；关着时走 `enter()`，与今天逐字相同。
                let mode = if md_page {
                    editor::EnterMode::Markdown
                } else if self.settings.smart_indent {
                    editor::EnterMode::Smart
                } else {
                    editor::EnterMode::Plain
                };
                if let Some(changed) = editor.multi_edit(editor::MultiEditKind::Enter(mode)) {
                    changed
                } else {
                    match mode {
                        editor::EnterMode::Markdown => editor.enter_markdown(),
                        editor::EnterMode::Smart => editor.enter_smart(),
                        editor::EnterMode::Plain => editor.enter(),
                    }
                    true
                }
            }
            E::TabKey(outdent) => {
                if !outdent && editor.has_block() {
                    // M2/I2：列块态 Tab 填入的也是本页生效缩进（空格档写 W 个
                    // 空格，自动/制表符档仍是一个字面 Tab），不再写死 "\t"。
                    let unit = editor.manual_tab_text();
                    editor.insert_into_block(&unit)
                } else if outdent
                    && self.settings.smart_indent
                    && self.settings.tab_behavior == editpad_core::settings::TabBehavior::Auto
                {
                    // 自动形态下开着智能缩进时，反缩进与回车用**同一把尺**（文档自己那一档；
                    // 无证据时与回车一样以生效宽度兜底）。显式制表符/空格档压过文档推断，
                    // 走 `indent_touched_lines`，其宽度就是页面生效宽度。
                    // 不加这一支的后果：2 格一档的文件里"回车加两格 → Shift+Tab"
                    // 一次退掉四格＝退过头（`docs/手测清单.md` H8 那格，现在由
                    // `tests::smart_indent::the_outdent_step_follows_the_switch` 钉住）。
                    // 关着时走下面那条原路，逐字节等于多年的行为——这个开关不许
                    // 漏到没 opted-in 的用户身上。
                    let step = editor.doc_indent_step();
                    editor.indent_touched_lines_step(true, step)
                } else {
                    editor.indent_touched_lines(outdent)
                }
            }
            // ---------- P122：词级删词（有选区退化为普通退格/删除） ----------
            E::DeleteWordLeft => editor.delete_word(true),
            E::DeleteWordRight => editor.delete_word(false),
            // ---------- P124：行操作扩展 ----------
            E::ReverseLines => editor.reverse_lines(),
            E::SortLinesNumeric(order) => editor.sort_lines_numeric(order),
            E::SortLinesLength(order) => editor.sort_lines_length(order),
            E::RemoveConsecutiveDuplicateLines => editor.remove_consecutive_duplicate_lines(),
            // ---------- 插入日期时间（第 63 轮） ----------
            // 真编辑：走 insert_str 统一管线（置脏+快照+查找重扫由上层
            // changed 驱动）；时间戳文本给状态栏反馈
            E::InsertDateTime => {
                let stamp = editor.insert_date_time();
                hint = Some(format!(
                    "{}{stamp}",
                    self.t(editpad_core::Key::StInsertedStampPrefix)
                ));
                true
            }
            // ---------- P128：选区文本工具（无选区/解码失败给状态栏提示） ----------
            E::ApplyTool(kind) => match editor.apply_tool(kind) {
                Ok(changed) => changed,
                Err(err) => {
                    hint = Some(err.text(self.lang()));
                    false
                }
            },
            // 第 315 轮 C2：包／解行内标记。与回车接列表、开预览同一口径＝现量语法名，
            // 非 .md 页不认（那等于往纯文本里塞字面记号）。
            E::MarkdownWrap(m) if md_page => editor.wrap_selection(m),
            E::MarkdownWrap(_) => {
                hint = Some(self.t(editpad_core::Key::StMdMarkupMarkdownOnly).to_owned());
                false
            }
            E::MarkdownBlock(op) if md_page => {
                let changed = editor.format_markdown_block(op);
                if !changed {
                    hint = Some(self.t(editpad_core::Key::StMdFormatNoop).to_owned());
                }
                changed
            }
            E::MarkdownBlock(_) => {
                hint = Some(self.t(editpad_core::Key::StMdMarkupMarkdownOnly).to_owned());
                false
            }
            E::MarkdownCodeBlockLang(lang) if md_page => {
                let changed = editor.format_markdown_code_block_lang(&lang);
                if !changed {
                    hint = Some(self.t(editpad_core::Key::StMdCodeLangSame).to_owned());
                }
                changed
            }
            E::MarkdownCodeBlockLang(_) => {
                hint = Some(self.t(editpad_core::Key::StMdMarkupMarkdownOnly).to_owned());
                false
            }
            E::MarkdownTaskAt { line, expected } if md_page => {
                let changed = editor.markdown_toggle_task_at(line, expected);
                if !changed {
                    hint = Some(self.t(editpad_core::Key::StMdTaskStale).to_owned());
                }
                changed
            }
            E::MarkdownTaskAt { .. } => {
                hint = Some(self.t(editpad_core::Key::StMdMarkupMarkdownOnly).to_owned());
                false
            }
        };
        drop(editor);

        if changed {
            {
                let tab = self.tab_mut();
                // P38：撤销/重做按「内容是否回到最近落盘版本」重算置脏——
                // 退净到基线即与磁盘一致，● 消失、关窗不再无谓拦截；
                // 其余编辑路径 back_to_saved 恒 false，行为不变
                tab.dirty = !back_to_saved;
                // P18：内容版本 +1 并刷新防抖起点（自动保存的触发依据）
                tab.note_mutation();
            }
            if back_to_saved {
                // P31：内存态变得比已提交清单更干净（清单还记着置脏页），
                // 下一拍心跳重写清单，防崩溃恢复把已回清的内容按旧快照复活
                self.touch_manifest_stale();
            }
            // 编辑噪声只清普通信息：错误提示（如「保存失败」）必须持久
            // 到用户做出下一个有效动作才让位，否则打一个字就消失
            if !self.status_is_error {
                self.clear_status();
            }
            // 正文真的变了 ⇒ 在途拖拽的落点属于**改动前**的那套坐标系，作废它。
            // `EditorCore::cancel_dnd` 自己的注释早就承诺「Esc／其他键按下」取消，
            // 而当时只有 Esc 那一条腿（`E::CancelBlock`）实现了——按住左键拖着的时候
            // 键盘事件照旧进得来（`Message::KeyPressed` 开头不闸 `busy`，也不看在途拖拽），
            // 于是拖住的同时按 Ctrl+Z／删行／打字，落点那一行就不存在了或者指的是别的。
            // 与 [`EditorCore::drop_stale_coordinate_state`] 同一条纪律，只是这一支不必
            // 连列块/跳转历史一起收：本函数改动的就是正文，别的浮层不欠它。
            // ⚠️ 排在 `if changed` 里＝被拒的、无事发生的编辑**不许**吃掉这次拖拽
            //    （`undo_failure_preserves_the_column_block` 那条同口径）。
            self.cur_handle.borrow_mut().cancel_dnd();
        } else if let Some(hint) = hint {
            self.set_status(hint);
        }
        changed
    }

    /// P50：窗口聚焦时的外部修改巡检。
    ///
    /// * busy / 加载中跳过（在途任务的结果马上会刷新戳，此时比对无意义）；
    /// * 干净的**活动页**被外部修改 → 静默重载（无未保存工作可丢，内容
    ///   以磁盘为准；走既有加载管线，Loaded 归页时重记戳）；
    /// * 其余被改页（置脏页 / 后台页）→ 进入提示条队列由用户逐个裁决
    ///   （置脏页绝不能静默重载——那等于丢弃用户未保存的工作）；
    ///   P52 起队列聚合多页，条上显示总数，可逐个处理或全部忽略。
    /// * 一次聚焦至多发起一个重载（防批量加载风暴）；聚焦即全量重算
    ///   队列——已忽略的页（重记戳）自然不再命中。
    ///
    /// P62：热键捕获提交——组合串先过 core 归一（防御直接消息调用），
    /// 冲突检测（其他动作已占用该组合则报错并保持捕获态）→ 写重映射表
    /// → 持久化 → 退出捕获态。
    pub(super) fn commit_hotkey_capture(&mut self, combo: String) -> Task<Message> {
        let Some(id) = self.hotkey_capture else {
            return Task::none();
        };
        if editpad_core::normalize_combo(&combo).is_none() {
            self.set_status_error(format!(
                "{}{combo}{}",
                editpad_core::Key::StHotkeyConflictPrefix.text(self.lang()),
                editpad_core::Key::StInvalidHotkey.text(self.lang())
            ));
            return Task::none();
        }
        if let Some(other) = HOTKEY_ACTIONS
            .iter()
            .find(|a| a.id != id && self.hotkey_capture_conflicts_with(a.id, &combo))
        {
            let lang = self.lang();
            self.set_status(format!(
                "{}{combo}{}{}{}",
                editpad_core::Key::StHotkeyConflictPrefix.text(lang),
                editpad_core::Key::StHotkeyConflictMiddle.text(lang),
                other.desc.text(lang),
                editpad_core::Key::StHotkeyConflictSuffix.text(lang),
            ));
            return Task::none();
        }
        self.settings.hotkeys.insert(id.to_owned(), combo.clone());
        let saved = self.persist_settings();
        self.hotkey_capture = None;
        if saved {
            let lang = self.lang();
            let name = HOTKEY_ACTIONS
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.desc.text(lang))
                .unwrap_or(id);
            self.set_status(format!(
                "{}{name}{combo}",
                editpad_core::Key::StHotkeyRebound.text(lang)
            ));
        }
        Task::none()
    }

    /// P323：某动作**现在生效的键位集合**里有没有 `combo`。判据与运行期匹配
    /// （`hotkeys::effective_action`）同一份，都走 [`effective_combos`]——两边一旦
    /// 用不同判据，校验就会给出与按下时不一样的答案。
    ///
    /// 改前这里只比**首个**默认键，而运行期按**全部**默认键匹配 ⇒
    /// 把 `Ctrl+Shift+Z`（重做的第二个同义默认键）派给别的动作会被放行：
    /// 捕获侧说"不冲突"，`effective_action` 先扫重映射表让新动作赢，
    /// 重做从此少了一个同义键——用户拿到的是一次"成功"的赋键加一次静默降级。
    pub(super) fn hotkey_capture_conflicts_with(&self, id: &str, combo: &str) -> bool {
        HOTKEY_ACTIONS
            .iter()
            .find(|a| a.id == id)
            .map(|a| effective_combos(&self.settings.hotkeys, a))
            .is_some_and(|combos| combos.contains(&combo))
    }
}
