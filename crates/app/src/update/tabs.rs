//! 标签页域消息处理（自 update.rs 拆出，纯移动零行为变更）。
//!
//! 承载标签的开关与批量关闭：新建/切换/固定/右键菜单、单页与批量关闭的
//! 确认流转、待关闭状态机、新页落点选择。

use super::*;

impl Editpad {
    /// 关闭确认条当前落在第几页：状态里存**页 id**、下标每帧现地解析
    /// （S-1 规矩）。解析不到 = 该页已被关掉，视图侧自然不再渲染确认条。
    pub(crate) fn close_confirm_idx(&self) -> Option<usize> {
        let id = self.close_tab_confirm?;
        self.tabs.iter().position(|t| t.id == id)
    }

    /// 确认目标页已不在 tabs 里时收起确认条——所有移除页面的路径共用这一句。
    /// 旧式做法是「按其前方移除的个数把下标左移」，要求每条新路径都记得补一遍
    /// 平移；漏补的那条（`drop_restore_placeholder`）会让确认条落到别的页上。
    pub(crate) fn dismiss_close_confirm_if_gone(&mut self) {
        if self.close_confirm_idx().is_none() {
            self.close_tab_confirm = None;
        }
    }

    /// 真的移除了页 ⇒ 一切**按页 id 记账的浮层名单**都要跟着对账，名单空了就收起整条：
    /// ① `external_change`——渲染取的是 `queue.first()` 那一页（`view/mod.rs:718-720`
    ///    按 id 找页，找不到就整条不出现），队首成了死页 ＝ **队列里还活着的那些页
    ///    再也点不到**〔重新加载〕／〔忽略〕，而巡检只跑在窗口聚焦与监视节拍上——
    ///    用户一直开着窗口就没有第二问；
    /// ② `batch_close_confirm`——条上那句「将关闭 N 个（M 个未保存）」直接按这份名单
    ///    数（`view/mod.rs:638-644`），留着死 id 就是当着用户的面报一个他根本没选过的数；
    ///    落地侧 P213／P387 早就按 id 现地解析并跳过解析不到的页 ⇒ 行动一直是对的，
    ///    **话是错的**，所以这一格只能在名单侧收；
    /// ③ `column_editor_tab`——列编辑器对话框的草稿**绑在它被打开那一刻的那一页**
    ///    （P336 的「换页作废浮层」只挂在 `set_active_tab` 上，而移除页走的是
    ///    `realign_active_after_removal`／`refresh_cur_handle`，压根不经过那儿）。
    ///    关掉的正是那一页而框还开着 ⇒ 再按 Enter 把旧页草稿生成的**多行**内容插进
    ///    新活动页并把它置脏，开着自动保存两秒后连新页磁盘上那份一起被覆写。
    ///    关掉的是**别的**页时那一页还在、草稿照旧能用 ⇒ 按 id 重认，不是一律收；
    /// ④ `editor_context_menu_tab`——正文右键菜单与③同一条腿：菜单项经
    ///    `EditorCtxCommand` 转发给「当下这一页」，所属页被移除后留着它，
    ///    用户点一下动的是另一页的正文（剪切／粘贴／全选都会置脏）。
    /// ⑤ `encoding_menu_tab`／`eol_menu_tab`——状态栏那两格弹层。它们原本只是两个
    ///    裸 bool，**没有任何 id 可对**，所以 P376 枚举这一族时把「带 id 的三个」数完
    ///    就宣布收干净了，这两个被整族漏掉。菜单项按「当下这一页」执行
    ///    （`SaveWithEncoding` 给那页定编码并**立刻写盘**，`ConvertEol` 整篇改写那页
    ///    正文、置脏、排自动保存）⇒ 所属页没了而弹层还开着，点一下动的就是别人。
    ///    现在两份在场标记各带所属页，收法与③④同一条腿：**只有所属页被移除才收**——
    ///    关掉的是别的页时活动页没动，那两格渲染与执行的对象都还是它 ⇒ 照旧留着。
    /// 形状同 [`Self::clear_index_addressed_tab_ui`]／`shift_restore_queue_after_removal`：
    /// 「页集合变了 ⇒ 按页记账的那份名单要跟着对账」这件事只写在三条移除漏斗里。
    pub(crate) fn reap_dead_pages_from_id_keyed_prompts(&mut self) {
        // 文件历史面板绑当前页（可能刚被移除）⇒ 页集合变化即收起并清缓存。
        if self.palette_mode == crate::state::PaletteMode::FileHistory {
            crate::state::Backdrop::Palette.close(self);
        }
        let alive: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
        if let Some(queue) = self.external_change.as_mut() {
            queue.retain(|id| alive.contains(id));
            if queue.is_empty() {
                self.external_change = None;
            }
        }
        if let Some(ids) = self.batch_close_confirm.as_mut() {
            ids.retain(|id| alive.contains(id));
            if ids.is_empty() {
                self.batch_close_confirm = None;
            }
        }
        // 待载入页提示条也按页 id 记账：目标页没了就收起。
        if self
            .deferred_prompt
            .is_some_and(|p| !alive.contains(&p.tab_id))
        {
            self.deferred_prompt = None;
        }
        // ③ 列编辑器对话框：草稿绑在它被打开那一页上，那一页被移除就没有落点
        if self
            .column_editor_tab
            .is_some_and(|id| !alive.contains(&id))
        {
            self.close_column_editor();
        }
        // ④ 正文右键菜单：同一把尺的第二格——菜单项一律转发给「当下这一页」，
        //     所属页被移除后留着它，用户点一下动的是另一页（改前正是这一形状）
        if self
            .editor_context_menu_tab
            .is_some_and(|id| !alive.contains(&id))
        {
            self.close_editor_context_menu();
        }
        // ⑤ 状态栏两格弹层：与③④同一把尺子（所属页没了才收）
        if self
            .encoding_menu_tab
            .is_some_and(|id| !alive.contains(&id))
        {
            self.close_encoding_menu();
        }
        if self.eol_menu_tab.is_some_and(|id| !alive.contains(&id)) {
            self.close_eol_menu();
        }
        // M1/E3：按编码重开确认绑在发起页上；发起的页被移除就不能等到
        // 下一次误点把别的页内容换掉。
        if self
            .reopen_encoding_confirm
            .is_some_and(|(id, _)| !alive.contains(&id))
        {
            self.reopen_encoding_confirm = None;
        }
        // 手动重新加载确认同样只属于发起页；那一页关掉后确认不能落空。
        if self.reload_confirm.is_some_and(|id| !alive.contains(&id)) {
            self.reload_confirm = None;
        }
        // ⑥ 文档统计卡片：读数是所属页的正文 ⇒ 那一页被移除就收起
        if self.stats_tab.is_some_and(|id| !alive.contains(&id)) {
            self.close_stats();
        }
    }

    /// 真的移除了页 ⇒ 标签条上那三份**按裸下标找页**的瞬态一律作废：悬停染色、
    /// 右键菜单锚点、双击记账。三条移除出路（[`Self::close_tab_now`]／
    /// [`Self::close_tabs_now`]／[`Self::drop_restore_placeholder`]）共用这一句，
    /// 调用侧不再各写一份。
    ///
    /// 旧写法只清了悬停那份（P112，理由就写在注释里＝「陈旧下标会染色到错页」），
    /// 另两份留着同一条理由却没人执行：菜单换锚到邻居页（〔固定／另存为／关闭其他〕
    /// 打在没右键过的那一页上），跨关页的两次单击被折算成一次双击而弹出重命名框。
    pub(crate) fn clear_index_addressed_tab_ui(&mut self) {
        self.hovered_tab = None;
        self.tab_context_menu = None;
        self.last_tab_click = None;
    }

    /// 关闭第 `idx` 个标签页；关到最后一个时重置为新的空标签页
    /// （新页分配下一个未命名序号）。返回是否真的移除了页面。
    pub(super) fn close_tab_now(&mut self, idx: usize) -> bool {
        if idx >= self.tabs.len() {
            return false;
        }
        // 待载入页没有可回写的光标/滚动，也不应进「上次关闭」栈（重新打开
        // 只会读到磁盘旧版，让用户误以为未保存内容被找回）。
        let was_deferred = self.tabs[idx].is_deferred();
        if !was_deferred {
            // P32：移除前把该页光标/滚动回写最近文件记忆
            self.remember_tab_views(&[idx]);
            // 第 64 轮：命名页进「上次关闭」栈（恢复入口见 ReopenLastClosedFile）
            self.remember_closed_tab(idx);
        }
        // 正在装载的那一页被关掉：先止读、清账（删页由本函数继续）。
        // 不能调 `cancel_active_load`——它会为「本次打开新建的占位页」再删一次，
        // 与这里正在做的事递归。
        let was_restore = if self
            .active_load
            .as_ref()
            .is_some_and(|j| j.tab_id == self.tabs[idx].id)
        {
            self.abort_active_load(false)
                .map(|(_, was_restore)| was_restore)
                .unwrap_or(false)
        } else {
            false
        };
        // 这一页正被〔另存为并关闭〕盯着：页没了就作废那次待关标记
        if self.pending_close_tab_save_as == Some(self.tabs[idx].id) {
            self.pending_close_tab_save_as = None;
        }
        // P146：作废在途自动保存——「放弃更改并关闭」的页曾被人写盘复活
        self.tabs[idx].invalidate_autosave();
        self.tabs.remove(idx);
        // 页集合变了 ⇒ 标签条上按裸下标找页的三份瞬态全部作废
        //（P112 起这里原本只清悬停态，另两份留着同一条理由却没人执行）
        self.clear_index_addressed_tab_ui();
        // 同上对账：两条按页 id 记账的名单（外部改动队列／批量关闭条）都不许留着已关的页
        self.reap_dead_pages_from_id_keyed_prompts();
        // P145→S-1：确认条存页 id，这里只需「目标页没了就收起」，不再平移下标
        self.dismiss_close_confirm_if_gone();
        if let Some(last) = self.ensure_nonempty_tabs() {
            self.assign_untitled_num(last);
        }
        // P31：页集合结构已变——下一拍重写清单，防崩溃恢复复活已关的页
        self.touch_manifest_stale();
        // P368：被移除的那页在当前页之前时，活动页下标要跟着左移，否则选中的会变成
        // 下一页那份文档
        self.realign_active_after_removal(&[idx]);
        // P382：同一条纪律的第二份账——恢复队列里存的是裸下标，页少了不平移就会
        // 让排队页落进别人的槽位或越界静默不开（此前只有丢占位页那条出路平移了）
        self.shift_restore_queue_after_removal(&[idx]);
        if was_restore {
            // 被关掉的是恢复链在途的那一页：这一页确实没恢复出内容，
            // 计数照实，队列继续推进。
            self.restore_failed += 1;
            if self.settle_restore_step() || !self.restore_queue.is_empty() {
                let _ = self.begin_restore_load();
            }
        }
        // P369：页集合变了 ⇒ 命中表这类**窗口级**结果必须作废。原先这句话散在
        // 五处关页出口里各抄一遍（P303 只把「切页要作废」收进了 `set_active_tab`），
        // 而恢复链丢占位页那条根本没抄 ⇒ 收进漏斗本身，调用侧不再各写一份。
        self.cancel_find_scan();
        true
    }

    /// 批量移除多个标签页（P28）：按下标从大到小逐个 remove，
    /// 保证剩余下标始终有效；全部移光时重置一个新的空标签页
    /// （tabs 恒非空不变式，同 [`Self::close_tab_now`]）。
    /// 返回实际移除的页数。越界/重复下标安全跳过。
    pub(crate) fn close_tabs_now(&mut self, indices: &[usize]) -> usize {
        // P32：移除前按原下标批量回写光标/滚动记忆
        self.remember_tab_views(indices);
        let mut idxs = indices.to_vec();
        idxs.sort_unstable();
        idxs.dedup();
        // 第 64 轮：命名页进「上次关闭」记忆栈（单页/批量共用 remember_
        // closed_tab；逆序遍历与下方移除同序，先关的更「近」）
        for &idx in idxs.iter().rev() {
            if self.tabs.get(idx).is_some_and(|t| !t.is_deferred()) {
                self.remember_closed_tab(idx);
            }
        }
        let mut removed = 0usize;
        for &idx in idxs.iter().rev() {
            if idx < self.tabs.len() {
                // 同 close_tab_now：页没了的待关标记一并作废
                if self.pending_close_tab_save_as == Some(self.tabs[idx].id) {
                    self.pending_close_tab_save_as = None;
                }
                // P146：同 close_tab_now——批量移除也作废在途自动保存
                self.tabs[idx].invalidate_autosave();
                self.tabs.remove(idx);
                removed += 1;
            }
        }
        if removed == 0 {
            return 0;
        }
        // 同上：悬停页可能在被移除之列，作废与 close_tab_now 收进同一处
        self.clear_index_addressed_tab_ui();
        self.reap_dead_pages_from_id_keyed_prompts();
        // S-1：同 close_tab_now——按页 id 存在性收口，不数移除了几个
        self.dismiss_close_confirm_if_gone();
        if let Some(last) = self.ensure_nonempty_tabs() {
            self.assign_untitled_num(last);
        }
        self.touch_manifest_stale();
        // P368：批量移除同样要把活动页左移「被抽掉的、在它之前的那几个」
        self.realign_active_after_removal(&idxs);
        // P382：批量关页同样要平移（`idxs` 是原下标空间的升序去重集合，
        // 与 helper 里"数有几个被移项在它下面"的算法同一前提）
        // ⚠️ 这一句眼下**没有独立看守**：`begin_batch_close` 开头有 `busy` 早退，
        // 而恢复链在队列非空期间恒占着 busy（`register_load_job` 里 `enter_busy`），
        // 所以"批量关页 + 队列还有剩余"这个形状在进程内构造不出来。留着它的理由＝
        // 它与 `realign_active_after_removal` 是同一条纪律（真的移除了页就调），
        // 而新增的移除出路不会自己想到要平移。详录见 `docs/days/` 当日档。
        self.shift_restore_queue_after_removal(&idxs);
        // P369：与 close_tab_now 同一句——真移除了页就作废命中表（上面已有
        // `removed == 0` 的早退，走到这里必定移除过）
        self.cancel_find_scan();
        removed
    }

    /// 开启批量关闭流程（P28）：目标列表非空且任一置脏 → 弹一次聚合
    /// 确认条（确认后统一放弃，§3 P28 第 3 条）；全部干净 → 直接移除。
    /// 无可关目标时静默 no-op。同一时刻只保留一条确认条。
    pub(super) fn begin_batch_close(&mut self, scope: BatchCloseScope) {
        // 菜单项无论走向如何都算「已选中」，右键菜单随之收起
        self.tab_context_menu = None;
        if self.busy {
            return;
        }
        let targets = batch_close_targets(&self.tabs, scope);
        if targets.is_empty() {
            return;
        }
        if targets.iter().any(|&i| self.tabs[i].dirty) {
            self.close_tab_confirm = None;
            // P213：落存为页 id（下标只在本次 dispatch 内使用）
            self.batch_close_confirm = Some(targets.iter().map(|&i| self.tabs[i].id).collect());
        } else {
            // P369：命中表的作废已收进漏斗，调用侧不再各写一句
            self.close_tabs_now(&targets);
        }
    }

    /// 打开文件应落入的标签下标：单文件窗口恒落在当前页（打开即替换，
    /// 脏页由 [`Self::single_file_replace_allowed`] 先拒）；其余窗口按
    /// 「当前页未命名且干净且为空」就地打开，否则新开一页。
    ///
    /// 「打开」与「重开已关闭」共用这一个落点（重开路径在 `start_loading`
    /// 之前也调这里），所以单文件规则只写这一处。
    pub(super) fn target_tab_for_open(&self) -> usize {
        if self.launch.single_file && self.tabs.len() == 1 {
            return self.active_tab;
        }
        let t = self.tab();
        let fresh = t.history_preview.is_none()
            && t.path.is_none()
            && !t.dirty
            && t.editor.borrow().doc.is_empty();
        if fresh {
            self.active_tab
        } else {
            self.tabs.len()
        }
    }

    /// 单文件窗口的替换许可（issue #8）：脏页第一版直接拒绝，不造
    /// 「放弃并打开」的确认流（`R-26`）。返回 false 时已给出状态提示。
    /// 非单文件窗口恒 true——R-25 的落点规则在普通窗口里一个字不动。
    pub(crate) fn single_file_replace_allowed(&mut self) -> bool {
        if !self.launch.single_file || !self.tab().dirty {
            return true;
        }
        self.set_status(self.t(editpad_core::Key::StSingleFileDirty).to_owned());
        false
    }

    // ---------- domain methods (round 81 Phase 1: update() split) ----------
    /// 域：标签页/右键菜单/批关。臂体自原 update() 逐字搬移，零行为变更。
    pub(super) fn update_tabs(&mut self, msg: Message) -> Task<Message> {
        match msg {
            // ---------- 复制完整路径 / 文件名（第 63 轮） ----------
            // None = 活动页（热键），Some(i) = 指定页（标签右键菜单）；
            // 未命名页无路径可写，给状态栏提示
            Message::CopyFilePath(target) => self.copy_tab_ident(target, true),
            Message::CopyFileName(target) => self.copy_tab_ident(target, false),
            // P126：资源管理器定位当前文件（未命名页提示先保存）
            Message::OpenContainingFolder => {
                let path = self.tab().path.clone();
                match path {
                    Some(path) => match std::fs::metadata(&path) {
                        // 文件打开后已被删除/移走：explorer /select,<missing>
                        // 的 spawn 仍会成功，旧实现因此报「已在资源管理器中
                        // 定位」而 Explorer 只停在桌面。先验目标存在，缺失
                        // 时明说并不调用系统程序。
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => self
                            .set_status_error(
                                self.t(editpad_core::Key::StRevealMissing).to_owned(),
                            ),
                        Err(e) => self.set_status_error(
                            self.t_suffix(editpad_core::Key::StRevealFailed, &e.to_string()),
                        ),
                        Ok(_) => match reveal_in_explorer(&path) {
                            Ok(()) => self.set_status(
                                self.t(editpad_core::Key::StRevealedInExplorer).to_owned(),
                            ),
                            Err(e) => self.set_status_error(
                                self.t_suffix(editpad_core::Key::StRevealFailed, &e.to_string()),
                            ),
                        },
                    },
                    None => {
                        self.set_status(self.t(editpad_core::Key::StRevealNeedsSave).to_owned())
                    }
                }
                Task::none()
            }
            // ---------- 恢复上次关闭 / 显示标记（第 64 轮） ----------
            Message::ReopenLastClosedFile => {
                // busy 与打开确认流共用守卫语义；栈空静默
                if self.busy {
                    self.set_status(self.t(editpad_core::Key::StOpenBusy).to_owned());
                    return Task::none();
                }
                // 取**栈顶＝`[0]`**，与三处同源：`remember_closed_tab` 用 `insert(0, …)`
                // 把刚关的那一格放在最前面、去重判据问的是 `.first()`、而最近文件面板
                // 上那颗按钮**显示的也是 `closed_stack[0]`**（`view/mod.rs:471`）并按的
                // 就是本条消息。改前这里用 `pop()`＝取**末尾**那一格＝最久以前关的页 ⇒
                // 两格以上时按钮写着「重新打开 a.txt」、实际打开的是 c.txt。
                if self.closed_stack.is_empty() {
                    self.set_status(self.t(editpad_core::Key::StNoClosedTab).to_owned());
                    return Task::none();
                }
                // 栈顶文件可能已被删除/移走。先验存在，缺失就报错并原样保留：
                // 出栈发生在异步装载之前，旧实现照旧弹出并启动注定失败的加载，
                // 失败后条目已永久消失，用户把文件放回原处也无法再经此入口重试。
                // 与 RecentSelected 的缺失预检同一句文案/同一口径。
                let top = &self.closed_stack[0];
                if !top.exists() {
                    let entry = top.display().to_string();
                    self.set_status_error(
                        self.t_suffix(editpad_core::Key::StRecentMissing, &entry),
                    );
                    return Task::none();
                }
                let path = self.closed_stack.remove(0);
                // 被拒的打开不许留下状态后果（P351／P463／P473 那条：没有后果的动作
                // 才有后果 ⇒ 反过来，没兑现的动作不许留后果）。本臂在调装载**之前**
                // 已经从「上次关闭」栈里 pop 了一格，而 `start_loading` 的内存护栏
                // 那一支会**静默不动 tabs** 地拒开 ⇒ 改前那一格从此消失：再按一次
                // 拿到的是更旧的一条，而被拒的那个文件再也无法经这个入口开回来
                // （它一直好好躺在磁盘上，只是名单把它丢了）。
                // 判据与装载共用同一处 [`Editpad::load_fits_mem_guard`]，不长第二把尺。
                if !self.load_fits_mem_guard(&path) {
                    self.closed_stack.insert(0, path); // 放回栈顶，这一格没被兑现
                    self.set_status(self.t(editpad_core::Key::StMemoryGuard).to_owned());
                    return Task::none();
                }
                // issue #8：单文件窗口里「重开」就是「换成另一个文件」，与打开
                // 同一道脏页闸；被拒时那一格照内存护栏的口径放回栈顶（这次没兑现）。
                if !self.single_file_replace_allowed() {
                    self.closed_stack.insert(0, path);
                    return Task::none();
                }
                // 复用打开管线：置脏走既有确认流，光标记忆由 P32 免费找回
                let tab = self.target_tab_for_open();
                self.recents_visible = false;
                self.start_loading(path, tab)
            }
            // ---------- 多标签（P21） ----------
            Message::NewTab => {
                // issue #8：单文件窗口不造第二页（标签条根本不渲染）。
                // Ctrl+T / Ctrl+N / 命令面板「新建标签页」/ 标签条「+」都归这一条。
                if self.launch.single_file {
                    self.set_status(self.t(editpad_core::Key::StSingleFileNoNewTab).to_owned());
                    return Task::none();
                }
                let tab = self.fresh_tab();
                self.tabs.push(tab);
                let last = self.tabs.len() - 1;
                self.assign_untitled_num(last);
                self.set_active_tab(last);
                if self.editor_may_take_focus() {
                    self.focus_editor();
                } else {
                    self.cur_handle.borrow_mut().pointer_focus(false);
                }
                Task::none()
            }
            // 第 76 轮：标签条空白区双击 → 新建标签页。双击判定由控件层完成
            // （strip 外层 mouse_area 的 on_double_click，iced 内核 Click
            // 时间+位置窗口）；标签自身点击被 button 消费不会产生本消息，
            // 与 P65 重命名互不干扰。busy 时忽略（与标签禁用一致）。
            Message::TabStripBlankPressed => {
                if self.busy {
                    return Task::none();
                }
                self.update(Message::NewTab)
            }
            Message::SwitchTabNext => {
                let next = (self.active_tab + 1) % self.tabs.len();
                self.set_active_tab(next);
                Task::none()
            }
            Message::SwitchTabPrev => {
                let prev = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
                self.set_active_tab(prev);
                Task::none()
            }
            Message::SwitchTab(i) => {
                // P65：双击检测——同页在双击窗内连点两次 = 重命名意图。
                // 第二次点击照常走切换（已在活动页则无操作），随后进入
                // 就地重命名（内部自带 busy/越界守卫）。正在重命名的页
                // 其标签按钮已被输入框替换，不会再产生 SwitchTab。
                let now = std::time::Instant::now();
                let dbl = is_double_click(self.last_tab_click, i, now);
                if i < self.tabs.len() && i != self.active_tab {
                    self.set_active_tab(i);
                }
                if dbl {
                    self.last_tab_click = None;
                    return self.update(Message::RenameOrSaveAsTab(i));
                }
                self.last_tab_click = Some((i, now));
                Task::none()
            }
            Message::TabHovered(target) => {
                // P112：页签悬停底色数据源。越界下标/离开一律复位为
                // None——关闭路径虽会清空，但此处再兜一层，防陈旧
                // 下标把悬停染色挂到错页。
                self.hovered_tab = target.filter(|&i| i < self.tabs.len());
                Task::none()
            }
            Message::CloseTabRequest => {
                // issue #8：单文件窗口关最后一页 = 关窗（与点「×」同一条关窗
                // 路径，未保存内容由窗口级确认条接手）。**不能**直接调
                // `handle_close_request`：全新会话还没捕获窗口 id，那是空操作。
                if self.launch.single_file {
                    return self.request_window_close();
                }
                let idx = self.active_tab;
                // P28：固定页对键盘路径（Ctrl+W）同样豁免，与右键菜单一致
                if self.tabs[idx].pinned {
                    self.set_status(self.t(editpad_core::Key::StPinnedMustUnpin).to_owned());
                } else if self.tabs[idx].dirty {
                    // 置脏页先确认（骨架版仅提供「放弃更改」出口）
                    self.close_tab_confirm = Some(self.tabs[idx].id);
                } else {
                    // P369：作废命中表已在 `close_tab_now` 里，这里不再手写第二遍
                    self.close_tab_now(idx);
                }
                Task::none()
            }
            Message::ConfirmCloseTabDiscard(idx) => {
                self.close_tab_confirm = None;
                // issue #8：单文件窗口的关页命令已改走关窗，正常不会走到这里；
                // 万一有条旧确认条在途——丢弃这次改动后直接关窗，不许再补空页。
                if self.launch.single_file {
                    if let Some(tab) = self.tabs.get_mut(idx) {
                        tab.dirty = false;
                    }
                    return self.request_window_close();
                }
                // P387（池 M3）：落地时重查固定标记。豁免原本只写在两处"发起关闭"的闸上，
                // 而〔固定〕在确认条停留期间是可达的（`TabContextMenu` 只挡 busy）⇒
                // 用户刚按下 📌 的那一页连未保存内容被〔放弃并关闭〕一起带走，
                // 破的是 `tab.rs` 那句"固定页豁免**一切**关闭路径"。
                // 出声沿用发起那条的同一句文案，不发明新键。
                if self.tabs.get(idx).is_some_and(|t| t.pinned) {
                    self.set_status(self.t(editpad_core::Key::StPinnedMustUnpin).to_owned());
                    return Task::none();
                }
                // 不在移除前清 `path`／正文：`close_tab_now` 的两步记录
                //（最近文件光标记忆、上次关闭栈）都按 path 取键，先清就让
                //〔放弃并关闭〕的命名页既进不了 `closed_stack`、也留不下光标
                // 记忆（Ctrl+Shift+T 找不回来）。当初「关最后一页时槽位会被
                // 复用」的理由在 S-1 之后已不成立——`ensure_nonempty_tabs`
                // 是新建一页，不复用槽位。
                self.close_tab_now(idx);
                Task::none()
            }
            Message::CancelCloseTab => {
                self.close_tab_confirm = None;
                Task::none()
            }
            Message::CloseTabSave(idx) => {
                // S-4：落盘次序与 Ctrl+S 共用 `save_page`（原先这里是第二份手写
                // 实现，缺 P63 外部改动守卫、缺写前备份、且恒按 UTF-8 静默转码——
                // P172 逐条补齐后两份仍在，本条把它合并掉）。
                // 本入口的差额只有两点：未命名页要留提示、回报走 TabSaved。
                if idx >= self.tabs.len() || self.busy {
                    return Task::none();
                }
                // P387 同规：确认条停留期间右键〔固定〕是可达的——那一下之后
                // 〔保存并关闭〕也必须让路（`tab.rs` 那句"固定页豁免一切关闭
                // 路径"）。这是第三条"发起关闭"的闸，兄弟两条早已有这道判据。
                if self.tabs[idx].pinned {
                    self.set_status(self.t(editpad_core::Key::StPinnedMustUnpin).to_owned());
                    return Task::none();
                }
                // 待载入页没有正文可保存：拒绝“保存并关闭”，用户可先载入或放弃。
                if self.tabs[idx].is_deferred() {
                    self.set_status_error(self.t(editpad_core::Key::StDeferredCantSave).to_owned());
                    return Task::none();
                }
                if self.tabs[idx].path.is_none() {
                    // 未命名页没有可写的归属路径：先走另存为对话框；选好目标后
                    // 由 `SaveTargetChosen` 起写盘，`Saved` 成功且版本守卫通过
                    // 时按 `pending_close_tab_save_as` 关页（见 file.rs）。
                    let tab_id = self.tabs[idx].id;
                    self.pending_close_tab_save_as = Some(tab_id);
                    return self.save_as_dialog_for(tab_id);
                }
                self.save_page(idx, true).0
            }
            // ---------- 标签右键菜单（P28；P39 起为浮层） ----------
            Message::TabContextMenu(i) => {
                // busy（对话框/IO 中）不开菜单；越界下标（页刚被关掉）忽略
                if !self.busy && i < self.tabs.len() {
                    // P39：浮层锚点 = 打开那一刻的指针位置（标签条 mouse_area 跟踪）
                    self.menu_anchor = self.cursor_pos;
                    self.tab_context_menu = Some(i);
                    // P308：正文右键菜单同锚点，两类菜单不同屏
                    self.close_editor_context_menu();
                }
                Task::none()
            }
            Message::TabContextMenuClosed => {
                self.tab_context_menu = None;
                Task::none()
            }
            Message::TogglePinTab(i) => {
                self.tab_context_menu = None;
                if let Some(tab) = self.tabs.get_mut(i) {
                    tab.pinned = !tab.pinned;
                }
                Task::none()
            }
            Message::SaveTabFromMenu(i) => {
                self.tab_context_menu = None;
                // v1 决策：右键保存 = 先切到目标页再走既有活动页保存流——
                // Saved 回报、最近文件记录、转码提示全部复用活动页语义，
                // 不为后台页另铺一条带 idx 的回报管线。未命名置脏页自动
                // 落另存为对话框（与 Ctrl+S 同语义）。
                if !self.busy && i < self.tabs.len() && self.tabs[i].dirty {
                    if self.tabs[i].is_deferred() {
                        // 先尝试按当前预算载入；载不进来就只留提示条，不碰当前页。
                        let id = self.tabs[i].id;
                        self.try_load_deferred(id, false);
                        if self.tabs.get(i).is_none_or(|t| t.is_deferred()) {
                            self.set_status_error(
                                self.t(editpad_core::Key::StDeferredCantSave).to_owned(),
                            );
                            return Task::none();
                        }
                    }
                    self.set_active_tab(i);
                    return match self.tab().path.clone() {
                        Some(_) => self.save(),
                        None => self.save_as_dialog(),
                    };
                }
                Task::none()
            }
            Message::RenameOrSaveAsTab(i) => {
                self.tab_context_menu = None;
                if !self.busy && i < self.tabs.len() {
                    if self.tabs[i].is_deferred() {
                        // 待载入页要先载入才能改名/另存；载不进来就只留提示条。
                        let id = self.tabs[i].id;
                        self.try_load_deferred(id, false);
                        if self.tabs.get(i).is_none_or(|t| t.is_deferred()) {
                            return Task::none();
                        }
                    }
                    self.set_active_tab(i);
                    // P55：命名页 → 就地重命名输入框（预填当前文件名）；
                    // 未命名页保留「另存为」对话框兜底（§3 P28 第 2 条）
                    if let Some(path) = self.tabs[i].path.clone() {
                        self.renaming_tab = Some(self.tabs[i].id);
                        self.rename_input = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        // P64：聚焦 + 全选——键盘流直达，预填旧名整体可
                        // 被直接覆盖；操作在下一帧视图含该输入框后生效。
                        // P151：同时正文交出 IME 焦点（否则组字两处渲染）
                        return self
                            .focus_text_field(rename_input_id())
                            .chain(iced::widget::operation::select_all(rename_input_id()));
                    }
                    return self.save_as_dialog();
                }
                Task::none()
            }
            Message::TabRenameInputChanged(value) => {
                self.rename_input = value;
                Task::none()
            }
            Message::TabRenameCommitted => self.commit_tab_rename(),
            Message::TabRenameCancelled => {
                self.renaming_tab = None;
                self.rename_input.clear();
                self.focus_editor(); // P151：焦点还给正文
                Task::none()
            }
            Message::CloseTabAt(idx) => {
                self.tab_context_menu = None;
                if !self.busy && idx < self.tabs.len() {
                    if self.tabs[idx].pinned {
                        self.set_status(self.t(editpad_core::Key::StPinnedMustUnpin).to_owned());
                    } else if self.tabs[idx].dirty {
                        // 置脏走既有单页确认条（含「保存并关闭」出口）
                        self.batch_close_confirm = None;
                        self.close_tab_confirm = Some(self.tabs[idx].id);
                    } else {
                        self.close_tab_now(idx);
                    }
                }
                Task::none()
            }
            Message::CloseOtherTabs(keep) => {
                self.begin_batch_close(BatchCloseScope::Others(keep));
                Task::none()
            }
            Message::CloseTabsRight(from) => {
                self.begin_batch_close(BatchCloseScope::RightOf(from));
                Task::none()
            }
            Message::ConfirmBatchCloseDiscard => {
                if let Some(ids) = self.batch_close_confirm.take() {
                    // P213：按 id 现地解析下标——确认条停留期间关掉任意一页，
                    // 存下来的裸下标就会整体左移，「放弃并关闭」于是清空并
                    // 移除用户根本没选过的页（P145 修 close_tab_confirm 时
                    // 漏了这条同族的批量列表）。解析不到 = 期间已被关掉，跳过。
                    let listed: Vec<usize> = ids
                        .iter()
                        .filter_map(|&id| self.tabs.iter().position(|t| t.id == id))
                        .collect();
                    // P387：同单页那条——列表是在〔关闭其他〕那一刻算好的（那时非固定页
                    // 才被收进来），确认条停留期间被固定的那一页要在落地时摘掉。
                    // 摘掉而不是整条作废：用户确实要关的是其余那些。
                    let targets: Vec<usize> = listed
                        .iter()
                        .copied()
                        .filter(|&i| !self.tabs[i].pinned)
                        .collect();
                    if targets.len() != listed.len() {
                        self.set_status(self.t(editpad_core::Key::StPinnedMustUnpin).to_owned());
                    }
                    if targets.is_empty() {
                        return Task::none();
                    }
                    // 同单页那条：不要在移除前清 `path`／正文——记录两步都按
                    // path 取键，先清就把这些命名页从「上次关闭」记忆里抹掉。
                    self.close_tabs_now(&targets);
                }
                Task::none()
            }
            Message::CancelBatchCloseTabs => {
                self.batch_close_confirm = None;
                Task::none()
            }
            // ---------- 待载入页（恢复时超内存预算的未保存页） ----------
            Message::DeferredLoadRequested(tab_id) => {
                self.try_load_deferred(tab_id, false);
                Task::none()
            }
            Message::DeferredLoadAnyway(tab_id) => {
                self.try_load_deferred(tab_id, true);
                Task::none()
            }
            Message::DeferredDiscardRequested(tab_id) => {
                self.request_deferred_discard(tab_id);
                Task::none()
            }
            Message::DeferredDiscardConfirmed(tab_id) => {
                self.confirm_deferred_discard(tab_id);
                Task::none()
            }
            Message::DeferredPromptDismissed => {
                self.dismiss_deferred_prompt();
                Task::none()
            }
            _ => Task::none(),
        }
    }
}
