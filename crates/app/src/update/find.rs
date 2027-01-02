//! 查找域消息处理（自 update.rs 拆出，纯移动零行为变更）。
//!
//! 承载查找/替换、查找全部面板、在文件中查找、命中跳转与扫描生命周期。

use super::*;

/// 整词与正则两支都要把正文整体物化，沿用单页路径从 P70/P148 起就有的那道
/// 防冻结上限。单页时它是「这一份文档」的上限；A7 跨标签正则时它还兼作
/// **整批累计**预算 ⇒ N 个标签的峰值内存不超过今天 1 个文档已经花的量。
pub(crate) const REPLACE_TEXT_MAX_CHARS: usize = 4_000_000;

/// 一次「全部替换」的条件，从查找面板当前状态取出（A7）。
struct ReplaceRequest {
    /// 字面/整词模式已解析转义（`\n \r \t \\`）；正则模式**原样**，因为 `\n`
    /// 在正则里有自己的含义——这是单页路径自 P70 起的口径，两个入口必须一致。
    query: String,
    replacement: String,
    case_sensitive: bool,
    /// 整词（正则模式下不参与，与扫描口径同一句话）
    word: bool,
    /// 正则：替换本体要离开 UI 线程
    regex: bool,
}

/// 一页文档在给定条件下的替换结局。
enum Replaced {
    /// 新正文 + 处数（处数可能为 0，那时调用方不该落地，免得白占一步撤销栈）
    Done(String, usize),
    /// 这一页要物化正文而它超了上限——没动它，附上实测字符数
    TooLarge(usize),
}

impl ReplaceRequest {
    /// 取条件；查询为空 ⇒ `None`（「全部替换」与「全部标签替换」共用这条前置闸）。
    fn from_panel(app: &Editpad) -> Option<Self> {
        if app.find_query.is_empty() {
            return None;
        }
        let (query, replacement) = if app.regex_enabled {
            (app.find_query.clone(), app.replace_query.clone())
        } else {
            (
                unescape_query(&app.find_query),
                unescape_query(&app.replace_query),
            )
        };
        Some(Self {
            query,
            replacement,
            case_sensitive: app.case_sensitive,
            word: app.whole_word && !app.regex_enabled,
            regex: app.regex_enabled,
        })
    }

    /// 在**当前线程**算一页的结果（正则不走这里）。字面支留在 rope 上流式跑，
    /// 整词支按该页自己的主导行尾归一查询与替换文本——逐页各归一自己的，
    /// 跨标签时才不会把 LF 页改成 CRLF 页。
    fn apply_to(&self, doc: &editpad_core::Document) -> Replaced {
        if self.word {
            let chars = doc.text_len();
            if chars > REPLACE_TEXT_MAX_CHARS {
                return Replaced::TooLarge(chars);
            }
            let eol = doc.line_ending();
            let (text, count) = editpad_core::replace_all_word(
                &doc.to_text(),
                &eol.normalize(&self.query),
                &eol.normalize(&self.replacement),
                self.case_sensitive,
            );
            return Replaced::Done(text, count);
        }
        // P11：直接在 rope 上流式替换，省掉 to_text() 全文拷贝
        let (text, count) = editpad_core::replace_all_document(
            doc,
            &self.query,
            &self.replacement,
            self.case_sensitive,
        );
        Replaced::Done(text, count)
    }
}

impl Editpad {
    /// 只读锁原本只挡 `Edit(EditOp)` 那道闸（`update/edit.rs` 的
    /// `edit_op_mutates` 分支），而「直接换整份文档」的写入口不经那道闸 ⇒
    /// 每个这样的入口都得在这儿显式表态。第 233 轮（定案 R-4）补的是替换四条
    /// 入口，本轮补的是余下两条：`FormatJson` 与 `ConvertEol`——它们同样调
    /// `replace_whole_document`、同样置脏，却一处只读判定都没有。开着自动保存
    /// 时后果不止「内存里改了字」：`tab_autosave_ready` 只看 `dirty`，两秒后
    /// 磁盘上那份被用户明确锁定的文件就被覆写，而只读页上撤销本身也被
    /// `edit_op_mutates` 拒收 ⇒ 不先解锁就反悔不了。
    ///
    /// 排序纪律：这道闸排在**任何需要物化全文才能算出的守卫之前**（`to_text()`
    /// /尺寸上限那类）。一条注定被拒收的请求不该先花掉一次整份拷贝。
    ///
    /// 文案与 `Edit` 那条拒收分支同一句。
    pub(super) fn read_only_blocks_write(&mut self) -> bool {
        if !self.cur_handle.borrow().read_only {
            return false;
        }
        self.set_status(self.t(editpad_core::Key::StDocReadOnlyLocked).to_owned());
        true
    }

    /// 把一页的替换结果落地：整体换文（保留撤销链）＋置脏＋版本推进。
    /// 四条投递点（单页/跨标签 × 同步/后台回报）共用这一份。
    ///
    /// 非活动页另需清掉视口高亮层：`replace_whole_document` 不动 `find_hl`，
    /// 活动页随后有 [`Self::schedule_find_scan`] 替它刷新，而后台页不会有人
    /// 替它重扫——留着就是拿旧内容的坐标画新内容（本仓反复量到的那类陈旧快照）。
    fn apply_replaced_page(&mut self, idx: usize, new_contents: &str) {
        let active = idx == self.active_tab;
        {
            let mut ed = self.tabs[idx].editor.borrow_mut();
            ed.replace_whole_document(editpad_core::Document::from_str(new_contents));
            if !active {
                ed.install_find_hits(Rc::new(Default::default()));
            }
        }
        let tab = &mut self.tabs[idx];
        tab.dirty = true;
        tab.note_mutation();
    }

    /// 「替换当前」三档投递点（字面／正则常规／正则零宽展开）共用的落地一步：
    /// 换掉选区内容＋置脏＋**推进版本**＋排队重扫＋排一轮自动保存。
    ///
    /// 版本推进不是可选的：在途的自动保存落的是**调度时刻的快照**，醒来后拿
    /// `tab.version` 与排期时记的版本比对——替换不推版本，那次比对就成立，于是
    /// 磁盘上留下替换前的正文，而标签被清脏、`mark_saved` 把基线对齐到旧内容，
    /// 关页也不再提示。字面档曾只置脏（P338 的根因），三档收成这一份。
    ///
    /// 自动保存要自己排：三档原先都只回 `schedule_find_scan()`，落盘的触发点
    /// 只剩"下一次敲字"。若替换发生时没有 in-flight 轮次（刚自动保存完就点
    /// 替换），这笔改动可以无限期停在内存里——「停止编辑→防抖窗内落盘」的承诺
    /// 从这条入口漏出去。「全部替换」四条码点本来就各自补排（见本文件
    /// `maybe_schedule_autosave` 三处调用），此处同口径。
    pub(crate) fn commit_replaced_selection(&mut self, replacement: &str) -> Task<Message> {
        self.cur_handle.borrow_mut().replace_selection(replacement);
        let tab = self.tab_mut();
        tab.dirty = true;
        tab.note_mutation();
        Task::batch([self.schedule_find_scan(), self.maybe_schedule_autosave()])
    }

    /// A7 跨标签正则的装料：算出要送后台的 `(页 id, 该页内容版本, 正文)`，以及两类没送去的页
    /// （只读 / 未处理）。
    ///
    /// 做成**纯函数**并把上限当参数收进来，是因为后台 Task 在 headless 夹具里
    /// 会被丢弃——累计预算那条线端到端看不见，只能直接钉这一层（同一课在
    /// P293/P296 那两轮记过：策略层的判据别走渲染管线）。
    ///
    /// * 只读页不进任务，改由 `read_only` 计数（它一步都不该动）；
    /// * `max_chars` 是**整批累计**预算：单文档正则路径今天就物化 4M 字符，
    ///   让 N 个标签共用同一份 ⇒ 峰值不超过今天；装不下的页计 `unprocessed`。
    /// * P343：随页 id 一起带走**该页当前的内容版本**——后台期间 `busy` 不挡编辑，
    ///   回报落地前先问这一页有没有又变过。
    pub(crate) fn pack_regex_jobs(
        tabs: &[Tab],
        max_chars: usize,
    ) -> (Vec<(u64, u64, String)>, usize, usize) {
        let mut jobs: Vec<(u64, u64, String)> = Vec::new();
        let mut read_only = 0usize;
        let mut unprocessed = 0usize;
        let mut budget = max_chars;
        for tab in tabs {
            // 待载入页正文不在内存里：不能拿空文档参与跨标签替换（否则会凭空
            // 生成替换结果甚至改脏占位页），计入未处理并让用户先载入。
            if tab.is_deferred() {
                unprocessed += 1;
                continue;
            }
            let ed = tab.editor.borrow();
            if ed.read_only {
                read_only += 1;
                continue;
            }
            let chars = ed.doc.text_len();
            if chars > budget {
                unprocessed += 1;
                continue;
            }
            budget -= chars;
            jobs.push((tab.id, tab.version, ed.doc.to_text()));
        }
        (jobs, read_only, unprocessed)
    }

    /// A7 跨标签正则：替换本体留在后台线程（P148 的理由在这里更强——一次要跑
    /// N 份文档）。跳过的两类页随结果一起带回，回报落地时才有依据拼出摘要。
    fn start_cross_tab_regex(&mut self, req: &ReplaceRequest) -> Task<Message> {
        let (jobs, read_only, unprocessed) =
            Self::pack_regex_jobs(&self.tabs, REPLACE_TEXT_MAX_CHARS);
        if jobs.is_empty() {
            // 一页都进不了任务（全只读，或全超上限）⇒ 不起后台活儿，直接给摘要，
            // 也不留 busy：否则界面会一直"正则替换中…"而永远等不到回报。
            return self.finish_cross_tab_replace(0, 0, read_only, unprocessed, false);
        }
        let pattern = req.query.clone();
        let replacement = req.replacement.clone();
        let case_sensitive = req.case_sensitive;
        self.enter_busy();
        self.set_status(self.t(editpad_core::Key::StRegexReplacing).to_owned());
        Task::perform(
            async move {
                jobs.into_iter()
                    .map(|(id, version, text)| {
                        (
                            id,
                            version,
                            editpad_core::replace_all_regex(
                                &text,
                                &pattern,
                                &replacement,
                                case_sensitive,
                            ),
                        )
                    })
                    .collect()
            },
            move |results| Message::ReplaceAllTabsRegexDone(results, read_only, unprocessed),
        )
    }

    /// 跨标签替换的收尾：状态摘要 +（活动页被改过时）重扫 +（有改动时）防抖保存。
    fn finish_cross_tab_replace(
        &mut self,
        changed_tabs: usize,
        total: usize,
        read_only: usize,
        unprocessed: usize,
        touched_active: bool,
    ) -> Task<Message> {
        let mut tasks: Vec<Task<Message>> = Vec::new();
        if touched_active {
            tasks.push(self.schedule_find_scan());
        }
        if total > 0 {
            tasks.push(self.maybe_schedule_autosave());
        }
        self.set_status(editpad_core::fmt_replaced_in_tabs(
            self.lang(),
            changed_tabs,
            total,
            read_only,
            unprocessed,
        ));
        Task::batch(tasks)
    }
}

impl Editpad {
    // ---------- domain methods (round 81 Phase 1: update() split) ----------
    /// 域：查找/替换/跳转/查找全部。臂体自原 update() 逐字搬移，零行为变更。
    pub(super) fn update_find(&mut self, msg: Message) -> Task<Message> {
        match msg {
            // ---------- 查找 / 替换 ----------
            Message::FindToggled => {
                self.find_visible = !self.find_visible;
                // P153：开/关都清淡出态——重开查找框恒为不透明（下一条
                // 正文点击才会再淡出），关栏时也不留悬挂的半透明标记
                self.find_dimmed = false;
                if self.find_visible {
                    self.goto_visible = false;
                    // A8：重开查找栏时不自动恢复 FIF 面板（入口显式切换），
                    // 在途目录扫描一并取消——只藏面板不取消的话，扫描完成
                    // 仍会把状态栏的「第 N/M 处」换成目录命中摘要。
                    self.fif_visible = false;
                    self.cancel_fif_scan();
                    // P123：有选区则带入其文本作为查询（上限 1 万字符——
                    // 防全选大文档把查询框与扫描撑爆；正则模式下原样带入，
                    // 元字符由用户自行调整，主流「选中即查」同口径）
                    let sel_len = self.cur_handle.borrow().selection_display_len();
                    if matches!(sel_len, Some(n) if (1..=10_000).contains(&n)) {
                        let text = self.cur_handle.borrow().selected_text();
                        if let Some(text) = text {
                            self.find_query = text;
                            self.match_idx = None;
                        }
                    }
                    self.sync_find_highlights();
                    // P150/P151：打开查找栏即聚焦查询框，同时正文交出 IME 焦点
                    return Task::batch([
                        self.schedule_find_scan(),
                        self.focus_text_field(crate::view::find_input_widget_id()),
                    ]);
                } else {
                    // 关栏即取消在途扫描并清结果（旧实现只清结果）；
                    // A8：FIF 面板随栏隐藏，目录扫描一并取消
                    self.cancel_find_scan();
                    self.fif_visible = false;
                    self.cancel_fif_scan();
                    // 用户复报：关栏后左下角仍留着「第 N/M 处匹配」——该文案
                    // 由查找流程写入状态栏，关栏即一并清掉（只清自己写的）
                    if self.find_status {
                        self.clear_status();
                    }
                    self.find_drag = None;
                    // P151：焦点还给正文（否则中文输入法在正文里失效）
                    self.focus_editor();
                }
                Task::none()
            }
            // ---------- 查找浮层拖动（用户点单：浮层挡住正文时必须能拖开） ----------
            // P209：整窗 `on_move` 只在 `find_drag` 为 `Some` 时才挂载（见
            // `view::find_panel`），故本臂在正常路径下只会在拖动期间到达。
            Message::FindCursorMoved(point) => {
                match self.find_drag {
                    // 惰性锚定：按下后的第一个移动事件只定锚、不平移。
                    // 修前锚点取「最近一次 on_move 的位置」，指针没动过就
                    // 按下时锚点是 (0,0) → 浮层瞬跳到别处再跟手。
                    Some(FindDrag::Pending) => self.find_drag = Some(FindDrag::At(point)),
                    Some(FindDrag::At(last)) => {
                        // 逐帧增量平移：位置由应用层持有，无需知道卡片布局尺寸
                        let delta = point - last;
                        let cur = self.find_pos.unwrap_or_else(|| self.default_find_pos());
                        self.find_pos = Some(self.clamp_find_pos(cur + delta));
                        self.find_drag = Some(FindDrag::At(point));
                    }
                    // 未拖动时的移动（在途消息）：直接丢弃，不再有需维护的锚点
                    None => {}
                }
                Task::none()
            }
            Message::FindDragStart => {
                // 按下不带坐标（本工程 iced 的 `on_press` 只收 Message）：
                // 先置 Pending，锚点交给第一个移动事件
                self.find_drag = Some(FindDrag::Pending);
                Task::none()
            }
            Message::FindDragEnd => {
                self.find_drag = None;
                Task::none()
            }
            Message::FindDragReset => {
                self.find_pos = None;
                self.find_drag = None;
                Task::none()
            }
            // P153：点回查找卡片（含拖动条/空白处、**以及输入框/按钮本身**）
            // → 淡出态复位，并把正文的键盘/IME 焦点收回来交给查找框。
            //
            // 为什么必须在这里收焦点（用户复报第四轮的操作序列：开查找框 →
            // 打进数据 → 点正文 → 回查找框打字，组字串在正文与查找框各画一份）：
            // 点正文时正文控件的 `pointer_focus(true)` 会置位（正文请求 IME
            // 并内联画组字串）；此后点查找框的按下被 PressObserver 消费
            // （必须消费，否则事件下传正文会再次夺焦，见 press_observer.rs），
            // 正文控件**再也收不到**「点区外 = 交出焦点」的信号 → `focused`
            // 一直是 true → 回到查找框打拼音时，同一组字事件被两处消费。
            // 这里用 P151 的同一把钥匙 `focus_text_field`：让出正文焦点
            // （清残留组字 + 打断打字组）+ 程序化聚焦查询框。
            Message::FindBoxPressed => {
                // 只「让出正文焦点」——**不**改焦点归属：框内被点的控件
                // 自己已经在事件派发阶段拿好焦点（输入框聚焦/按钮就绪），
                // 这里只补上正文控件因事件被消费而收不到的那次「区外按下
                // = 交出焦点」。`pointer_focus(false)` 会清掉残留组字并
                // 打断打字组，正文随即停止请求 IME（候选框不再跳正文）。
                self.cur_handle.borrow_mut().pointer_focus(false);
                self.find_dimmed = false;
                Task::none()
            }
            Message::FindQueryChanged(query) => {
                self.find_query = query;
                // P153：能在查询框里打字 = 焦点已回到查找框，淡出态一并复位
                //（点查询框但未输入字符时的复位见 `FindBoxPressed` 注释）。
                self.find_dimmed = false;
                // P10：查询变化只排队后台扫描（防抖），UI 线程零全文拷贝；
                // 查询为空时内部转为取消 + 清结果。
                // A8：FIF 模式下同一个查询框驱动的是目录扫描
                self.schedule_active_scan()
            }
            Message::FindNext => self.step_match(true),
            Message::FindPrev => self.step_match(false),
            // 第 62 轮：查找全部结果面板——纯 UI 开关，不动命中表；
            // 查找栏关闭时面板随栏隐藏（停靠在查找区内，无独立生命周期）；
            // A8：与 FIF 面板同槽互斥，FIF 开态不打开
            Message::FindAllToggled => {
                if self.find_visible && !self.fif_visible {
                    self.find_all_visible = !self.find_all_visible;
                }
                Task::none()
            }
            // 点击结果条目：按索引直接选中该命中（与 step_match 同一
            // select_span 口径）；扫描在途时命中表是过期快照，拒绝跳转
            Message::FindAllGoto(index) => {
                if self.busy {
                    return Task::none();
                }
                if self.find_scanning() {
                    // 扫描在途：命中表是过期快照。与 `step_match` 同一句文案，
                    // 不静默吞掉点击（行在视图里同时按同一判据置灰）。
                    self.set_status(self.t(editpad_core::Key::FindSearching).to_owned());
                    return Task::none();
                }
                self.goto_match_index(index);
                Task::none()
            }
            Message::CaseToggled(value) => {
                self.case_sensitive = value;
                // A8：FIF 模式下开关驱动的是目录扫描
                self.schedule_active_scan()
            }
            Message::RegexToggled(value) => {
                // P70：查询语义切换（字面转义 ↔ 正则语法），必须重扫
                self.regex_enabled = value;
                if value {
                    self.set_status(self.t(editpad_core::Key::StRegexModeHint).to_owned());
                }
                self.schedule_active_scan()
            }
            Message::WholeWordToggled(value) => {
                self.whole_word = value;
                self.schedule_active_scan()
            }
            // ---------- A8：在文件中查找 ----------
            // 模式开关：开启 = 打开查找栏 + 目录锚当前页所在目录并立即
            // 扫描；关闭 = 取消在途目录扫描（结果跨开合保留不清理）
            Message::FindInFilesToggled => {
                self.fif_visible = !self.fif_visible;
                if self.fif_visible {
                    self.find_visible = true; // 面板停靠在查找区内
                    self.find_all_visible = false; // 同槽互斥
                                                   // 换了一轮目录锚点：上一轮的落盘摘要不再属于当前面板
                    self.fif_replace_applied = None;
                    self.fif_dir = self
                        .tab()
                        .path
                        .as_ref()
                        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
                    // 查询为空时 schedule_fif_scan 内部转为取消（面板给
                    // 「输入查询」提示）；装载中静默拒（与编辑同口径）
                    return self.schedule_fif_scan();
                }
                self.cancel_fif_scan();
                Task::none()
            }
            // 「浏览…」换目录（open/save 对话框同款 busy 包裹防并发）
            Message::FifBrowseFolder => {
                if self.busy {
                    return Task::none();
                }
                self.enter_busy();
                self.clear_status();
                Task::perform(
                    async { rfd::AsyncFileDialog::new().pick_folder().await },
                    |handle| Message::FifDirPicked(handle.map(|f| f.path().to_path_buf())),
                )
            }
            Message::FifDirPicked(picked) => {
                // 对话框阶段结束：busy 若不清零，会撞上后续守卫导致卡死
                self.busy = false;
                if let Some(dir) = picked {
                    self.fif_dir = Some(dir);
                    // 新目录：上一轮落盘摘要作废
                    self.fif_replace_applied = None;
                    return self.schedule_fif_scan();
                }
                Task::none()
            }
            // 包含/排除模式变化：与查询等条件一样重扫并作废旧预览
            Message::FifIncludeChanged(value) => {
                self.fif_include = value;
                self.schedule_active_scan()
            }
            Message::FifExcludeChanged(value) => {
                self.fif_exclude = value;
                self.schedule_active_scan()
            }
            // 目录扫描完成：seq 过期的结果丢弃（FindScanDone 同构）
            Message::FifScanDone(seq, results, truncated, failed) => {
                if self.fif_scan == Some(seq) {
                    self.fif_scan = None;
                    // 结果集变了，旧预览作废（新结果可能命中不同文件）
                    self.invalidate_fif_preview();
                    let files = results.len();
                    let hits: usize = results.iter().map(|f| f.hits.len()).sum();
                    self.fif_results = results;
                    self.fif_truncated = truncated;
                    self.fif_failed = failed;
                    if failed > 0 {
                        // 优先级高于「封顶截断」：坏正则能让整批文件都没跑完，
                        // 报「N 个文件匹配失败」比报命中数更要紧（N-15）
                        self.set_status(editpad_core::fmt_fif_failed(self.lang(), failed));
                    } else if truncated {
                        self.set_status(format!(
                            "{}{files}{}{hits}{}",
                            self.t(editpad_core::Key::StFifTruncatedPrefix),
                            self.t(editpad_core::Key::StFifTruncatedMiddle),
                            self.t(editpad_core::Key::StFifTruncatedSuffix)
                        ));
                    } else {
                        self.set_status(editpad_core::fmt_fif_summary(self.lang(), files, hits));
                    }
                }
                Task::none()
            }
            // 点击命中：已开页切换并选中该命中；未开页走打开管线，
            // 装载结算（Loaded）后一次性消费 select_span（P133 同构）
            Message::FifGoto(file_idx, hit_idx) => {
                if self.io_channel_busy() {
                    self.set_status(self.t(editpad_core::Key::StOpenBusy).to_owned());
                    return Task::none();
                }
                let Some(fh) = self.fif_results.get(file_idx) else {
                    return Task::none();
                };
                let Some(h) = fh.hits.get(hit_idx) else {
                    return Task::none();
                };
                let (path, line, col, len) =
                    (fh.path.clone(), h.pos.line, h.pos.col, h.pos.len_chars);
                // 「这一页已经开着吗」必须与打开管线同一把尺
                // （`tab_already_open`：大小写/分隔符/`.`·`..` 归一）。
                // 改前这里逐字比路径串：以 `C:\doc\Notes.TXT` 打开的页，FIF 从
                // 磁盘读回 `C:\doc\notes.txt`（磁盘上的真实大小写）时就认不出
                // 是同一页 ⇒ 落到 `request_open`，而那边用 `normalized_path_key`
                // 认出已打开、只切页不装载 ⇒ 点了命中既不跳转，还留下一份永不
                // 兑现的 `pending_fif_goto`（脏页上磁盘也没变，于是什么都不发生）。
                if let Some(idx) = self.tab_already_open(&path) {
                    if idx != self.active_tab {
                        self.set_active_tab(idx);
                    }
                    // 目标页是待载入页且这次没能载入：提示条已出，跳转不能落到别的页。
                    if self.tabs.get(idx).is_none_or(|t| t.is_deferred()) {
                        return Task::none();
                    }
                    self.cur_handle.borrow_mut().select_span(line, col, len);
                    return Task::none();
                }
                self.pending_fif_goto = Some((path.clone(), line, col, len));
                self.request_open(path)
            }
            // 只读预览：算「将改 N 个文件的 M 处」，不写任何文件。真正的
            // 落盘替换（含逐文件备份）是下一相位，见 docs/find-in-files-design.md。
            Message::FifPreviewReplace => {
                if self.busy
                    || self.fif_scan.is_some()
                    || self.fif_preview_scan.is_some()
                    || self.fif_apply_scan.is_some()
                    || self.fif_results.is_empty()
                    || self.find_query.is_empty()
                {
                    return Task::none();
                }
                let (query, replacement) = if self.regex_enabled {
                    (self.find_query.clone(), self.replace_query.clone())
                } else {
                    (
                        unescape_query(&self.find_query),
                        unescape_query(&self.replace_query),
                    )
                };
                if self.regex_enabled {
                    if let Err(e) = editpad_core::compile_regex(&query, self.case_sensitive) {
                        self.set_status_error(editpad_core::fmt_suffix(
                            self.lang(),
                            editpad_core::Key::StInvalidRegex,
                            &e.to_string(),
                        ));
                        return Task::none();
                    }
                }
                self.fif_preview_seq += 1;
                let seq = self.fif_preview_seq;
                self.fif_preview_scan = Some(seq);
                self.fif_replace_preview = None;
                // 新预览取代上一次落盘摘要（两者说的不是同一批数字）
                self.fif_replace_applied = None;
                let open_paths: std::collections::HashSet<String> = self
                    .tabs
                    .iter()
                    .filter_map(|t| t.path.as_deref())
                    .map(editpad_core::lexical_path_key)
                    .collect();
                let payload = FifReplacePreviewPayload {
                    seq,
                    paths: self.fif_results.iter().map(|f| f.path.clone()).collect(),
                    query,
                    replacement,
                    case_sensitive: self.case_sensitive,
                    regex: self.regex_enabled,
                    whole_word: self.whole_word && !self.regex_enabled,
                    open_paths,
                };
                self.set_status(self.t(editpad_core::Key::FifPreviewRunning).to_owned());
                Task::perform(drive_fif_replace_preview(payload), |message| message)
            }
            Message::FifReplacePreviewDone(seq, preview) => {
                if self.fif_preview_scan == Some(seq) {
                    self.fif_preview_scan = None;
                    let empty =
                        preview.replacements == 0 && preview.failed == 0 && preview.skipped == 0;
                    let summary = if empty {
                        self.t(editpad_core::Key::FifPreviewNone).to_owned()
                    } else {
                        editpad_core::fmt_fif_replace_preview(
                            self.lang(),
                            preview.files,
                            preview.replacements,
                            preview.skipped,
                            preview.failed,
                        )
                    };
                    self.fif_replace_preview = Some(preview);
                    self.set_status(summary);
                }
                Task::none()
            }
            // 预览确认后的落盘：只处理预览报告可替换的文件。逐文件先写
            // 同目录 .bak 再原子保存；预览之后变过的文件跳过（R-30）。
            Message::FifReplaceAll => {
                if self.busy
                    || self.fif_scan.is_some()
                    || self.fif_preview_scan.is_some()
                    || self.fif_apply_scan.is_some()
                {
                    return Task::none();
                }
                let Some(targets) = self.fif_replace_preview.as_ref().map(|p| p.targets.clone())
                else {
                    return Task::none();
                };
                if targets.is_empty() {
                    return Task::none();
                }
                let (query, replacement) = if self.regex_enabled {
                    (self.find_query.clone(), self.replace_query.clone())
                } else {
                    (
                        unescape_query(&self.find_query),
                        unescape_query(&self.replace_query),
                    )
                };
                self.fif_apply_seq += 1;
                let seq = self.fif_apply_seq;
                self.fif_apply_scan = Some(seq);
                self.fif_replace_applied = None;
                let open_paths: std::collections::HashSet<String> = self
                    .tabs
                    .iter()
                    .filter_map(|t| t.path.as_deref())
                    .map(editpad_core::lexical_path_key)
                    .collect();
                let payload = FifReplaceAllPayload {
                    seq,
                    targets,
                    query,
                    replacement,
                    case_sensitive: self.case_sensitive,
                    regex: self.regex_enabled,
                    whole_word: self.whole_word && !self.regex_enabled,
                    open_paths,
                };
                // 批量写盘期间 busy 挡住新开页/编辑（与跨标签正则替换同口径），
                // 保证「落盘时还开着的页」就是这里登记的这一份。
                self.enter_busy();
                self.set_status(self.t(editpad_core::Key::FifReplaceRunning).to_owned());
                let history_store = self.file_history_capture_store();
                Task::perform(
                    drive_fif_replace_all_with_history(payload, history_store),
                    |message| message,
                )
            }
            Message::FifReplaceAllDone(seq, applied) => {
                if self.fif_apply_scan == Some(seq) {
                    // busy 只在「这一次落盘」的结算里放开：迟到/重复的回报
                    // 不许替别的在途操作清掉护栏
                    self.busy = false;
                    self.fif_apply_scan = None;
                    // 预览已被这次落盘消费：数字不再承诺，按钮随之消失
                    self.invalidate_fif_preview();
                    let summary = editpad_core::fmt_fif_replace_applied(
                        self.lang(),
                        applied.files,
                        applied.replacements,
                        applied.skipped,
                        applied.failed,
                    );
                    if let Some(err) = &applied.history_error {
                        self.set_status_error(format!(
                            "{summary} {}{err}",
                            self.t(editpad_core::Key::StHistoryFailed)
                        ));
                    } else {
                        self.set_status(summary);
                    }
                    // 结果刷新走后台重扫（与单页「全部替换」同口径）；
                    // 摘要在重扫回来后仍留在面板上，不随 FifScanDone 消失
                    let refresh = self.schedule_fif_scan();
                    self.fif_replace_applied = Some(applied);
                    return refresh;
                }
                Task::none()
            }
            Message::ReplaceQueryChanged(query) => {
                self.replace_query = query;
                // 替换文本变了，上一次预览的统计不再成立
                self.invalidate_fif_preview();
                // 上一次落盘摘要同样是按旧替换串写的，不再代表当前条件
                self.fif_replace_applied = None;
                Task::none()
            }
            Message::ReplaceCurrent => {
                // 「替换当前」直接改选区，不经 `Edit(EditOp)` 那道只读闸——在此补
                if self.read_only_blocks_write() {
                    return Task::none();
                }
                self.replace_current()
            }
            Message::ReplaceCurrentRegex => {
                if self.read_only_blocks_write() {
                    return Task::none();
                }
                // P70：正则模式的「替换当前」——重选当前命中跨度（命中表
                // 可能比选区新），用原始命中文本（含真实 \r\n）做单次展开
                // 替换。无当前命中时先定位第一个（FindScanDone 会清
                // match_idx，等价「按一次下一个」），与用户直觉一致。
                if self.busy || self.find_query.is_empty() {
                    return Task::none();
                }
                if self.match_idx.is_none() {
                    // step_match 恒返回 none，弃置安全
                    let _ = self.step_match(true);
                }
                let Some(pos) = self
                    .match_idx
                    .and_then(|i| self.matches.hits().get(i).copied())
                else {
                    return Task::none();
                };
                // P146 防护：pos 来自上一轮扫描的陈旧命中表——编辑删行后
                // 重扫完成前行数可能已少于 pos.line。越界时 select_span/
                // ropey line() 曾直接 panic（全库唯一未防护点）；宁可放弃
                // 本次替换并排队重扫，也不在夹紧后的错误位置写入文本
                if pos.line >= self.cur_handle.borrow().doc.line_count() {
                    return self.schedule_find_scan();
                }
                self.cur_handle
                    .borrow_mut()
                    .select_span(pos.line, pos.col, pos.len_chars);
                let matched = self.cur_handle.borrow().selected_text();
                let Some(matched) = matched else {
                    // 零宽命中（如 `a*` 的空匹配）：没有命中文本可供
                    // Regex::replace。不得回落字面 replace_current——那会
                    // 把正则串当字面量匹配。零宽命中必为单行，改在所在
                    // 行窗口内按位置展开替换文本（支持 $1）。
                    let expansion = {
                        let ed = self.cur_handle.borrow();
                        let line_text = ed.doc.line_str(pos.line);
                        let byte_in_line: usize =
                            line_text.chars().take(pos.col).map(char::len_utf8).sum();
                        editpad_core::expand_regex_at(
                            &line_text,
                            byte_in_line,
                            &self.find_query,
                            &self.replace_query,
                            self.case_sensitive,
                        )
                    };
                    return match expansion {
                        Ok(expanded) => {
                            // 命中表已过期：排队重扫（「下一个」等重扫完成）
                            self.commit_replaced_selection(&expanded)
                        }
                        Err(e) => {
                            self.set_status_error(
                                self.t_suffix(editpad_core::Key::StInvalidRegex, &e.to_string()),
                            );
                            Task::none()
                        }
                    };
                };
                match editpad_core::compile_regex(&self.find_query, self.case_sensitive) {
                    Ok(re) => {
                        let expanded = re
                            .replace(&matched, self.replace_query.as_str())
                            .into_owned();
                        // 命中表已过期：排队重扫（「下一个」等重扫完成）
                        self.commit_replaced_selection(&expanded)
                    }
                    Err(e) => {
                        self.set_status_error(
                            self.t_suffix(editpad_core::Key::StInvalidRegex, &e.to_string()),
                        );
                        Task::none()
                    }
                }
            }
            Message::ReplaceAll => {
                if self.busy || self.find_query.is_empty() || self.find_scanning() {
                    // 扫描在途时禁止全部替换：此刻的全文快照可能是过期的
                    return Task::none();
                }
                if self.read_only_blocks_write() {
                    return Task::none();
                }
                let Some(req) = ReplaceRequest::from_panel(self) else {
                    return Task::none();
                };
                // P70：正则分支——全文 to_text + fancy-regex 替换（$1 组引用）。
                // 与 FormatJson 同款防冻结上限（to_text + 结果双份内存）。
                // P148：替换本体移出 UI 线程——回溯引擎对病态模式 + 大文档
                // 曾冻结整个应用（回溯限制的是单次尝试步数，全文逐位置尝试
                // 总量无界）。busy 包裹挡并发编辑 ⇒ 回报内容与发起时刻必然
                // 一致，无需版本复核；「必回一条消息」纪律由 Task 语义保证。
                if req.regex {
                    let (chars, text) = {
                        let ed = self.cur_handle.borrow();
                        (ed.doc.text_len(), ed.doc.to_text())
                    };
                    if chars > REPLACE_TEXT_MAX_CHARS {
                        self.set_status_error(format!(
                            "{}{chars}{}{REPLACE_TEXT_MAX_CHARS}{}",
                            self.t(editpad_core::Key::StTooLargeRegexPrefix),
                            self.t(editpad_core::Key::StTooLargeRegexMiddle),
                            self.t(editpad_core::Key::StTooLargeRegexSuffix)
                        ));
                        return Task::none();
                    }
                    let pattern = req.query.clone();
                    let replacement = req.replacement.clone();
                    let case_sensitive = req.case_sensitive;
                    // P342：把"这一笔属于哪一页、那一刻它是什么版本"随任务带走
                    let (tab_id, version) = (self.tab().id, self.tab().version);
                    self.enter_busy();
                    self.set_status(self.t(editpad_core::Key::StRegexReplacing).to_owned());
                    return Task::perform(
                        async move {
                            editpad_core::replace_all_regex(
                                &text,
                                &pattern,
                                &replacement,
                                case_sensitive,
                            )
                        },
                        move |result| Message::ReplaceAllRegexDone(tab_id, version, result),
                    );
                }
                // 字面／整词两支：条件与落地都收进 ReplaceRequest／
                // apply_replaced_page，与 A7 的跨标签入口共用同一份实现——
                // 同一个面板状态在两个按钮下不可能给出不同结果。
                // 整词上限的判据也在 apply_to 里（原来这两个分支各写一遍常数）。
                let replaced = {
                    let ed = self.cur_handle.borrow();
                    req.apply_to(&ed.doc)
                };
                let (new_contents, count) = match replaced {
                    Replaced::Done(text, count) => (text, count),
                    Replaced::TooLarge(chars) => {
                        self.set_status_error(format!(
                            "{}{chars}{}{REPLACE_TEXT_MAX_CHARS}{}",
                            self.t(editpad_core::Key::StTooLargeWordPrefix),
                            self.t(editpad_core::Key::StTooLargeWordMiddle),
                            self.t(editpad_core::Key::StTooLargeWordSuffix)
                        ));
                        return Task::none();
                    }
                };
                let mut tasks: Vec<Task<Message>> = Vec::new();
                if count > 0 {
                    self.apply_replaced_page(self.active_tab, &new_contents);
                    // P18：内容变了 → 排队一次防抖自动保存
                    tasks.push(self.maybe_schedule_autosave());
                }
                // P10：替换后的重扫走后台防抖，不再同步刷
                tasks.push(self.schedule_find_scan());
                self.set_status(editpad_core::fmt_replaced(self.lang(), count));
                Task::batch(tasks)
            }
            Message::ReplaceAllInTabs => {
                // 前置闸与单页「全部替换」同一条：busy 与在途扫描都意味着
                // 「此刻的正文快照可能过期」，跨标签更是如此。
                if self.busy || self.find_query.is_empty() || self.find_scanning() {
                    return Task::none();
                }
                let Some(req) = ReplaceRequest::from_panel(self) else {
                    return Task::none();
                };
                if req.regex {
                    return self.start_cross_tab_regex(&req);
                }
                let mut changed_tabs = 0usize;
                let mut total = 0usize;
                let mut read_only = 0usize;
                let mut unprocessed = 0usize;
                let mut touched_active = false;
                for idx in 0..self.tabs.len() {
                    if self.tabs[idx].is_deferred() {
                        // 待载入页不参与替换；计入未处理，绝不拿空占位文档开刀。
                        unprocessed += 1;
                        continue;
                    }
                    let replaced = {
                        let ed = self.tabs[idx].editor.borrow();
                        if ed.read_only {
                            read_only += 1;
                            continue;
                        }
                        req.apply_to(&ed.doc)
                    };
                    match replaced {
                        // 没命中的页一个字节都不动：不置脏、不占一步撤销栈
                        Replaced::Done(text, count) if count > 0 => {
                            self.apply_replaced_page(idx, &text);
                            changed_tabs += 1;
                            total += count;
                            touched_active |= idx == self.active_tab;
                        }
                        Replaced::Done(..) => {}
                        Replaced::TooLarge(_) => unprocessed += 1,
                    }
                }
                self.finish_cross_tab_replace(
                    changed_tabs,
                    total,
                    read_only,
                    unprocessed,
                    touched_active,
                )
            }
            Message::ReplaceAllTabsRegexDone(results, read_only, mut unprocessed) => {
                // 按页 id 投递（下标会随关页漂移，与 HlPaved 同一口径），找不到的
                // id＝期间被关掉的那一页，直接丢弃。P343 补上第二问：**那一页在这段
                // 时间有没有又被改过**——旧注释写「busy 包裹期间文档不可变」是假的
                // （`apply_edit` 只挡 `active_load` 不挡 busy），所以版本对不上就整份
                // 丢弃该页结果，计入「未处理」，否则后台算出的旧正文会把用户新打的字
                // 一步盖掉。
                self.busy = false;
                let mut changed_tabs = 0usize;
                let mut total = 0usize;
                let mut touched_active = false;
                for (tab_id, version, result) in results {
                    let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
                        continue;
                    };
                    if self.tabs[idx].version != version {
                        // 这一页在后台期间被编辑过 ⇒ 这份结果已过期
                        unprocessed += 1;
                        continue;
                    }
                    let (new_contents, count) = match result {
                        Ok(pair) => pair,
                        // 运行期报错（回溯触限那类）：这一页不动，计入「未处理」
                        Err(_) => {
                            unprocessed += 1;
                            continue;
                        }
                    };
                    if count == 0 {
                        continue;
                    }
                    // 结果按该页自己的主导行尾归一：正则替换文本里的裸换行
                    // 不得在 CRLF 页里制造混合行尾（单页路径同口径）
                    let eol = self.tabs[idx].editor.borrow().doc.line_ending();
                    let new_contents = eol.normalize(&new_contents);
                    let active = idx == self.active_tab;
                    self.apply_replaced_page(idx, &new_contents);
                    changed_tabs += 1;
                    total += count;
                    touched_active |= active;
                }
                self.finish_cross_tab_replace(
                    changed_tabs,
                    total,
                    read_only,
                    unprocessed,
                    touched_active,
                )
            }
            Message::ReplaceAllRegexDone(tab_id, version, result) => {
                // P148：替换本体移出 UI 线程；P342 补上"落到哪一页、还算不算数"。
                // 旧注释断言「busy 包裹期间文档不可变，无需版本复核」，两条都不成立：
                // 三条切页臂没有 busy 守卫（＝P340/P341 那扇门），而 `apply_edit` 只挡
                // `active_load` 不挡 busy ⇒ 同页连打几字也会把这份旧结果覆到改后的文档上。
                // 落地时按 (id, version) 双问：任一不合就丢弃并明示，绝不"写到别页"或
                // "用旧结果盖新改动"。替换文本按**那一页**的主导行尾归一：正则替换文本里
                // 的裸换行不得在 CRLF 文档里制造混合行尾（字面路径的归一在 core 内完成）。
                self.busy = false;
                match result {
                    Err(e) => {
                        self.set_status_error(
                            self.t_suffix(editpad_core::Key::StRegexReplaceFailed, &e),
                        );
                        Task::none()
                    }
                    Ok((new_contents, count)) => {
                        // 双问：那一页还在 + 它这段时间没被改过
                        let idx = self
                            .tabs
                            .iter()
                            .position(|t| t.id == tab_id)
                            .filter(|&i| self.tabs[i].version == version);
                        let Some(idx) = idx else {
                            self.set_status_error(
                                self.t(editpad_core::Key::StRegexReplaceStale).to_owned(),
                            );
                            return Task::none();
                        };
                        let mut tasks: Vec<Task<Message>> = Vec::new();
                        if count > 0 {
                            let eol = self.tabs[idx].editor.borrow().doc.line_ending();
                            let new_contents = eol.normalize(&new_contents);
                            self.apply_replaced_page(idx, &new_contents);
                            // 只有活动页被改过才重扫它的命中表（后台页由
                            // `apply_replaced_page` 自己清层，与跨标签那一路同口径）
                            if idx == self.active_tab {
                                tasks.push(self.schedule_find_scan());
                            }
                            tasks.push(self.maybe_schedule_autosave());
                        }
                        self.set_status(editpad_core::fmt_replaced(self.lang(), count));
                        if tasks.is_empty() {
                            Task::none()
                        } else {
                            Task::batch(tasks)
                        }
                    }
                }
            }
            Message::FindScanDone(seq, found) => {
                // 过期结果丢弃：只认当前排队中的那次扫描（P10 的 job 序号过滤，
                // 与 Loaded 按 job_id 过滤同构）
                if self.find_scan == Some(seq) {
                    self.find_scan = None;
                    // P301：载荷已是后台线程造好的表，这里只多一次引用计数。
                    self.matches = Rc::new(found);
                    self.match_idx = None;
                    // P123：新命中表同步视口高亮层
                    self.sync_find_highlights();
                }
                Task::none()
            }
            // ---------- 跳转 ----------
            Message::GotoToggled => {
                self.goto_visible = !self.goto_visible;
                if self.goto_visible {
                    self.find_visible = false;
                    // 与 `FindToggled` 同规：FIF 面板与跳转栏同槽停靠，收起它的
                    // 同时取消在途目录扫描——否则 `step_match` 仍按目录模式路由，
                    // 扫描完成还会把状态栏改写掉（面板此时已不渲染）。
                    self.fif_visible = false;
                    self.cancel_fif_scan();
                    // P123：查找栏被跳转栏顶掉时同步清视口高亮（命中表
                    // 保留，重新开栏即恢复）
                    self.sync_find_highlights();
                    // P151 同一把钥匙：开栏即聚焦跳转框，正文同步交出输入焦点。
                    // 修前这个框既没有 Id 也从不被聚焦 ⇒ 浮层起来了而焦点在正文，
                    // 打进去的数字与回车走 `KeyPressed` → `InsertText`＝**写进正文**；
                    // 在框里打中文时上屏那一份也会被正文吃掉（同 P151 的成因）。
                    self.focus_text_field(crate::view::goto_input_widget_id())
                } else {
                    // × 或再按一次收起：焦点还给正文，否则中文输入法在正文里失效
                    self.focus_editor();
                    Task::none()
                }
            }
            Message::GotoInputChanged(value) => {
                self.goto_input = value;
                Task::none()
            }
            // ---------- P130：文件监视（tail 跟随） ----------
            Message::ToggleMonitorFile => {
                if self.busy {
                    return Task::none();
                }
                // 文件监视巡检只认有 path 的页（check_external_changes 对无名页
                // 永远 continue）。未命名页若照旧翻转 monitor，会报「已开启文件
                // 监视」并点亮常驻徽标，但实际没有任何被监视的磁盘文件——说清
                // 要先保存，且不留下一个假开启的开关。
                if self.tab().path.is_none() {
                    self.set_status_error(self.t(editpad_core::Key::StUntitledMonitor).to_owned());
                    return Task::none();
                }
                let on = {
                    let tab = self.tab_mut();
                    tab.monitor = !tab.monitor;
                    tab.monitor
                };
                self.set_status(if on {
                    self.t(editpad_core::Key::StMonitorOn).to_owned()
                } else {
                    self.t(editpad_core::Key::StMonitorOff).to_owned()
                });
                // P149：监视节拍已改订阅时钟驱动（subscription 按「存在
                // 监视页」门控），开关翻转不再手动起链
                Task::none()
            }
            Message::MonitorTick => {
                // P149：节拍已改订阅时钟驱动（订阅随「无监视页」自动撤销），
                // 本臂只做巡检。busy/加载中的拍跳过，下一拍自然重试。
                if self.tabs.iter().any(|t| t.monitor) && !self.busy && self.active_load.is_none() {
                    self.check_external_changes();
                }
                Task::none()
            }
            // ---------- P129：命令面板 / 快速标签切换 ----------
            Message::PaletteToggled(mode) => {
                if self.palette_visible && self.palette_mode == mode {
                    // 同模式再按 = 关闭
                    crate::state::Backdrop::Palette.close(self);
                } else {
                    if mode == crate::state::PaletteMode::FileHistory {
                        if self.busy {
                            self.set_status_error(
                                self.t(editpad_core::Key::HistoryBusy).to_owned(),
                            );
                            return Task::none();
                        }
                        let Some(store) = self.file_history_store() else {
                            self.set_status_error(
                                self.t(editpad_core::Key::HistoryUnavailable).to_owned(),
                            );
                            return Task::none();
                        };
                        let Some(path) = self.tab().path.clone() else {
                            self.set_status_error(
                                self.t(editpad_core::Key::HistoryRestoreNoPath).to_owned(),
                            );
                            return Task::none();
                        };
                        // list 只做结构校验并把读不了的条目跳过，不报错；
                        // 空列表也让面板打开，由空态文案说明「还没有历史版本」。
                        self.history_versions = store.list(&path);
                    } else {
                        self.history_versions.clear();
                    }
                    self.palette_visible = true;
                    self.palette_mode = mode;
                    self.palette_input.clear(); // 模式各用各的查询语境
                    self.palette_idx = 0;
                }
                if self.palette_visible {
                    // P151：焦点交给面板输入框，同时正文交出 IME 焦点
                    self.focus_text_field(crate::palette_input_id())
                } else {
                    self.focus_editor();
                    Task::none()
                }
            }
            Message::PaletteInputChanged(value) => {
                self.palette_input = value;
                self.palette_idx = 0;
                Task::none()
            }
            Message::PaletteMove(down) => {
                let n = self.palette_filtered().len();
                if n > 0 {
                    self.palette_idx = if down {
                        (self.palette_idx + 1).min(n - 1)
                    } else {
                        self.palette_idx.saturating_sub(1)
                    };
                }
                Task::none()
            }
            Message::PaletteExecute => self.palette_execute(),
            Message::PalettePick(i) => {
                self.palette_idx = i;
                self.palette_execute()
            }
            // ---------- B9 列编辑器对话框 ----------
            Message::ColumnEditorToggled => {
                if self.column_editor_visible {
                    self.close_column_editor();
                    return Task::none();
                }
                // 打开前置守卫：busy 与软换行拒绝；无列块拒绝（块是插入
                // 的唯一目标，预告提示比打开空对话框更省一步）
                if self.busy {
                    return Task::none();
                }
                if self.cur_handle.borrow().wrap_enabled() {
                    self.set_status_error(self.t(editpad_core::Key::StColumnEditorWrapOff));
                    return Task::none();
                }
                if !self.cur_handle.borrow().has_block() {
                    self.set_status_error(self.t(editpad_core::Key::StColumnEditorNeedBlock));
                    return Task::none();
                }
                // 浮层互斥：对话框与设置弹窗/命令面板不同框。P367：关设置弹窗走
                // 唯一出口，连带作废可能挂着的录键态
                self.close_settings_dialog();
                self.palette_visible = false;
                self.column_editor_visible = true;
                // 记下这份草稿属于**哪一页**：移除页的那三条漏斗不经过 `set_active_tab`
                // （P336 的浮层作废挂在那儿），要靠这份 id 现地重认那一页还在不在
                self.column_editor_tab = Some(self.tab().id);
                // P151 那把钥匙剩下的第五个框：开栏就把键盘焦点交给**当下这个模式
                // 要填的那一栏**。缺这一句时 `F6` 开栏后打的字一个都不进框——它们经
                // `listen_with` 的 `Status::Ignored` 变成 `KeyPressed` → 热键表 →
                // `EditOp::InsertText`，而列块态打字＝`insert_into_block` **逐行替换**
                // ⇒ 用户以为在给对话框填内容，实际在改正文。
                let id = if self.column_editor.number_mode {
                    crate::view::ce_start_widget_id()
                } else {
                    crate::view::ce_text_widget_id()
                };
                self.focus_text_field(id)
            }
            Message::ColumnEditorModeToggled => {
                self.column_editor.number_mode = !self.column_editor.number_mode;
                Task::none()
            }
            Message::ColumnEditorTextChanged(v) => {
                self.column_editor.text = v;
                Task::none()
            }
            Message::ColumnEditorStartChanged(v) => {
                self.column_editor.start = v;
                Task::none()
            }
            Message::ColumnEditorStepChanged(v) => {
                self.column_editor.step = v;
                Task::none()
            }
            Message::ColumnEditorWidthChanged(v) => {
                self.column_editor.pad_width = v;
                Task::none()
            }
            Message::ColumnEditorBaseCycled => {
                use crate::editor::NumBase as B;
                self.column_editor.base = match self.column_editor.base {
                    B::Dec => B::Hex,
                    B::Hex => B::Bin,
                    B::Bin => B::Oct,
                    B::Oct => B::Dec,
                };
                Task::none()
            }
            Message::ColumnEditorHexUpperToggled => {
                self.column_editor.hex_upper = !self.column_editor.hex_upper;
                Task::none()
            }
            Message::ColumnEditorConfirmed => self.column_editor_confirm(),
            Message::GotoSubmit => match parse_goto_target(&self.goto_input) {
                Some((line, col)) => {
                    {
                        let mut ed = self.cur_handle.borrow_mut();
                        match col {
                            Some(col) => ed.jump_to_line_col(line, col),
                            None => ed.jump_to_line(line),
                        }
                    }
                    self.goto_visible = false;
                    // 提交成功即关栏，焦点同样还给正文（与 GotoToggled 关闭分支同口径）
                    self.focus_editor();
                    self.clear_status();
                    Task::none()
                }
                None => {
                    self.set_status_error(self.t(editpad_core::Key::GotoInvalidLine).to_owned());
                    Task::none()
                }
            },
            _ => Task::none(),
        }
    }
}

/// 「转到行」输入解析：`行` 或 `行:列`（都从 1 起；两侧空白忽略，全角冒号
/// 与半角同权——中文界面下打全角是常态）。
///
/// 返回 `None` = 整体无效。列那一段打错（`12:abc`、`12:0`）也判整体无效，
/// 而不是悄悄退化成「只跳行」：跳到错的行比不跳更难发现。`12:` 视作只跳行。
fn parse_goto_target(input: &str) -> Option<(usize, Option<usize>)> {
    let s = input.trim().replace('：', ":");
    let (line_s, col_s) = match s.split_once(':') {
        Some((a, b)) => (a.trim(), Some(b.trim())),
        None => (s.as_str(), None),
    };
    let line: usize = line_s.parse().ok()?;
    if line < 1 {
        return None;
    }
    let col = match col_s {
        None | Some("") => None,
        Some(c) => {
            let c: usize = c.parse().ok()?;
            if c < 1 {
                return None;
            }
            Some(c)
        }
    };
    Some((line, col))
}
