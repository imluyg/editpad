//! 文件域消息处理（自 update.rs 拆出，纯移动零行为变更）。
//!
//! 承载文件的打开/加载/保存/另存为/重命名、最近文件与标签视图记忆、
//! 自动保存调度、外部修改巡检。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::*;

const MANUAL_URL: &str = "https://github.com/imluyg/editpad/blob/main/docs/manual.md";

/// 随包手册优先：`editpad.exe` 旁的 `docs/manual.md`；开发构建回退到仓库文档。
fn local_manual_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("docs").join("manual.md");
            if bundled.is_file() {
                return Some(bundled);
            }
        }
    }
    let dev = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
        .join("manual.md");
    dev.is_file().then_some(dev)
}

impl Editpad {
    /// `update` 的**尾部钩子**（P354）：不忙且暂存里还攥着单实例转发来的路径，
    /// 就在这里接上打开链。
    ///
    /// 为什么挂在 `update` 末尾而不是各个 `busy = false` 旁边：那样的收口点全库有
    /// 13 处，每一条都可能需要驱动这一批，**漏掉任何一个的症状都是"用户双击的文件
    /// 没打开"**；而这一批的来源只有到货通知一条（`PendingOpenPaths`，P210 起空拍
    /// 不发消息），所以"等下一拍"根本等不来。
    /// 递归安全：暂存在递归之前已 `take` 清空 ⇒ 内层这道钩子必定原样返回。
    pub(crate) fn drive_stashed_pending_open(&mut self, task: Task<Message>) -> Task<Message> {
        if self.busy || (self.pending_open_stash.is_empty() && self.pending_cli.is_empty()) {
            return task;
        }
        self.pending_cli
            .extend(std::mem::take(&mut self.pending_open_stash));
        Task::batch([task, self.update(Message::OpenNextCliFile)])
    }

    // ---------- domain methods (round 81 Phase 1: update() split) ----------
    /// 域：文件（打开/保存/编码/行尾/拖放/外部变更）。臂体自原 update() 逐字搬移，零行为变更。
    pub(super) fn update_file(&mut self, msg: Message) -> Task<Message> {
        match msg {
            // ---------- 打开 ----------
            Message::OpenRequested => {
                if self.busy {
                    self.set_status(self.t(editpad_core::Key::StOpenBusy).to_owned());
                    return Task::none();
                }
                self.enter_busy();
                self.clear_status();
                // P155：过滤器文案先取出（async 块不能捕获 &self——闭包
                // 要 Send，而编辑器句柄是 Rc<RefCell<..>>）
                let all_files = self.t(editpad_core::Key::StFileTypesAll);
                Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .add_filter(all_files, &["*"])
                            .pick_file()
                            .await
                    },
                    |handle| Message::FileChosen(handle.map(|f| f.path().to_path_buf())),
                )
            }
            Message::FileChosen(None) => {
                self.busy = false;
                Task::none()
            }
            Message::FileChosen(Some(path)) => {
                // 对话框阶段结束：busy 若不清零，会撞上后续守卫导致卡死
                self.busy = false;
                self.request_open(path)
            }
            // 拖拽文件进窗口 = 打开。一次拖入多个时，第一个之后的文件在忙
            // 到货：进 CLI 队列排队，而不是被 busy 守卫静默丢弃。
            Message::FileDropped(path) => {
                // 同一路径已在某页（含在途装载）时优先去重——即使忙也切过去，
                // 不把重复文件排进队列。
                if self.tab_already_open(&path).is_some() {
                    return self.request_open(path);
                }
                if self.busy {
                    self.pending_cli.push_back(path);
                    Task::none()
                } else {
                    self.request_open(path)
                }
            }
            // F1 / 设置菜单：本地随包手册优先，缺失时才退回在线文档
            Message::OpenManual => {
                if let Some(path) = local_manual_path() {
                    return self.request_open(path);
                }
                if open_external(MANUAL_URL).is_err() {
                    self.set_status_error(self.t(editpad_core::Key::StHelpOpenFailed).to_owned());
                }
                Task::none()
            }
            // P103：命令行排队打开的下一个文件。boot 首发；每次 Loaded
            // 结算（busy 归零）后续排，直到队列清空。与拖拽完全同一条打开
            // 管线（有内容就新开页，不占用户当前页）。
            Message::OpenNextCliFile => {
                if self.busy {
                    return Task::none();
                }
                let Some(path) = self.pending_cli.pop_front() else {
                    return Task::none();
                };
                self.request_open(path)
            }
            Message::PendingOpenPaths(paths) => {
                // 单实例转发的**到货通知**（P210：轮询与 rename 抢占都在桥接线程里
                // 做，空拍一条消息都不发，故本臂只在真有活时到达）。
                // P354：一律先入 `pending_open_stash`，**在不在这里起装载**由
                // `update` 末尾那一个驱动点决定（[`Self::drive_stashed_pending_open`]）。
                // 改前分两半写——busy 时入暂存、不忙时手工并入队列再起装载，而
                // "暂存什么时候能出去"没有第二处看守，注释还写着「节拍每 400ms
                // 再来一次，自愈合」：那句**与机制不符**，空拍不发消息，于是对话框
                // 在途时到货的那一批会永远躺在暂存里——路径早已被 rename 从磁盘抢走，
                // 用户双击要打开的文件就此静默丢失。
                // 也不直接进 `pending_cli`：取消分支会连带作废整条 CLI 队列（N-07 口径）。
                self.pending_open_stash.extend(paths);
                // 第二实例带着文件来找：把已运行窗口恢复并前置。主窗口 id
                // 通常已经捕获过；还没有就挂起，等 `MainWindowResolved` 兑现
                // （与 F11/F9 的挂起互不覆盖）。
                match self.main_window {
                    Some(id) => self.raise_main_window(id),
                    None => {
                        self.pending_window_raise = true;
                        iced::window::oldest().map(Message::MainWindowResolved)
                    }
                }
            }
            Message::LoadProgress(job_id, bytes_read, total_bytes) => {
                if self.active_load.as_ref().is_some_and(|j| j.id == job_id) {
                    self.progress = Some((bytes_read, total_bytes));
                }
                Task::none()
            }
            Message::CancelLoad => self.cancel_active_load(true),
            Message::Loaded(job_id, result) => {
                // 过期任务的迟到消息直接丢弃
                let Some(job) = self.active_load.clone() else {
                    return Task::none();
                };
                if job.id != job_id {
                    return Task::none();
                }
                let is_reopen = job.encoding.is_some();
                self.active_load = None;
                self.progress = None;
                // P21/P145：结果路由回发起加载的标签页——按登记时记下的
                // 页 id 解析当前位置（期间关页/换位会让下标漂移，id 不变）；
                // 页已被关则解析不到，结果走丢弃分支（曾按登记下标直接
                // 索引 tabs：加载中 Ctrl+W 关页后必越界 panic/串页）。
                let target = self.tabs.iter().position(|t| t.id == job.tab_id);
                // P30：恢复任务的待还原视图随任务号取出；None = 普通打开
                let pending_view = self.restore_views.remove(&job_id);
                let is_restore = pending_view.is_some();
                // P30 防串写护栏：恢复任务要求目标仍是空净无名占位页
                let target = target.filter(|&i| !is_restore || self.restore_placeholder_ready(i));
                let mut tasks: Vec<Task<Message>> = Vec::new();
                // P126：.LOG 首行时间戳是否已追加（Ok 臂内置位，装载尾部重新置脏）
                let mut log_appended = false;
                // P445/issue #8：本次装载要不要「出声」、出哪一句——排在整臂收尾之后
                let mut read_only_notice: Option<editpad_core::Key> = None;
                // P133/A8：一次性跳转意图先摘走，只在「本次装载真的落进了某个页」
                // 时兑现给**接收文件的那一页**；其余出口（结果丢弃/加载失败）自然
                // 作废。写在 match 之外并作用于「当时的活动页」曾让一次取消或一次
                // 后台页装载把光标打到无关文档上。
                let link_goto = self.pending_link_goto.take();
                let fif_goto = self.pending_fif_goto.take();
                // P221：监视重载的归页意图同样在入口处摘走——曾只在成功臂 take()，
                // 于是加载失败或结果被丢弃时它一直挂着，下一次**任意**装载都会
                // 把「跟随到文末 / 还原旧视图」用到无关文档上。这里同时记下目标
                // 页 id（本臂稍后在 RefMut 作用域内不方便再读 self.tabs）。
                let monitor_intent = self.monitor_pending.take();
                let target_id = target.and_then(|i| self.tabs.get(i).map(|t| t.id));
                // issue #8：只读窗口在每次装载时重新施加默认值——先取出，
                // 避免下面 `tab` 的可变借用期间还要读 `self.launch`。
                let launch_read_only = self.launch.read_only;
                // 这次结算会不会把页锁上（磁盘只读属性 / `--read-only` 窗口）。
                // 只读页不接受**应用替用户**改内容，故 `.LOG` 自动时间戳要据此跳过；
                // 同一份判据下面还要用来置 `read_only`，只读一次元数据。
                let disk_read_only = crate::file_is_read_only(&job.path);
                let will_be_read_only = launch_read_only || disk_read_only;
                match (result, target) {
                    (Ok((doc, sample, encoding)), Some(target)) => {
                        // P22：语言解析下沉 core——扩展名别名层 + 无扩展名
                        // 内容嗅探（shebang/XML/JSON/YAML/约定文件名）。
                        // 档3b：最前面还有一层**手动表**（`syntax_overrides`），
                        // 装载与恢复两条路都走同一个 `resolve_language_with`，
                        // 免得到时候两张表各判各的（围栏那一族就是这么错的）。
                        let language = editpad_core::resolve_language_with(
                            &self.settings.syntax_overrides,
                            Some(job.path.as_path()),
                            &sample,
                        );
                        let tab = &mut self.tabs[target];
                        {
                            let mut ed = tab.editor.borrow_mut();
                            let reopen_cursor = is_reopen.then_some(ed.cursor);
                            // P19：rope 直入，不再有 from_str 的二次全文拷贝
                            ed.reset_document(doc);
                            ed.set_language_by_name(language.as_deref());
                            // 语法主题随应用明暗档（浅底/深底配色必须一致）
                            ed.apply_highlight_theme(self.dark_mode);
                            ed.set_high_contrast(self.high_contrast.is_some());
                            ed.set_reduce_motion(self.reduce_motion);
                            // P30：恢复任务的视图回填——光标与滚动回到
                            // 上次退出时的位置（无副作用定位入口）
                            if let Some((line, col, scroll_top, scroll_left)) = pending_view {
                                ed.restore_view(line, col, scroll_top, scroll_left);
                            } else if let Some(old) = reopen_cursor {
                                // M1/E3：强制重开后旧光标可能越出新文范围，按正常
                                // 定位口径钳到新文档内，同时不恢复旧选区/滚动/撤销链。
                                ed.restore_view(old.line, old.col, 0.0, 0.0);
                            }
                            // P32：普通打开命中最近文件记忆 → 光标/滚动就位。
                            // 恢复任务以会话清单视图为准（上方已应用），不覆盖。
                            if !is_restore && !is_reopen {
                                if let Some(view) = self.settings.recent_view(&job.path) {
                                    ed.restore_view(view.line, view.col, view.scroll_top, 0.0);
                                }
                                // P126：.LOG 首行自动时间戳（经典记事本行为）：
                                // 首行恰为 .LOG 的文件在文末追加当前日期时间。
                                // 文本照常置脏（默认不自动写盘，落盘仍由用户
                                // 决定）；会话恢复路径不追加（防快照滚雪球）。
                                // 只读页（磁盘属性或 `--read-only` 窗口）也不追加：
                                // 那是应用主动改内容，与只读锁的承诺冲突，且改完
                                // 必然置脏、Ctrl+S 又被同一把锁拒收——用户会看到
                                // 一份自己没动过、却标着未保存又存不下去的文档。
                                if !will_be_read_only && ed.first_line_is_log_marker() {
                                    let last = ed.doc.line_count() - 1;
                                    let tlen = ed.doc.text_len();
                                    let ends_nl = tlen > 0
                                        && ed
                                            .doc
                                            .slice_text(tlen - 1, tlen)
                                            .chars()
                                            .all(char::is_control);
                                    ed.cursor = crate::editor::CursorPos {
                                        line: last,
                                        col: ed.line_display_len(last),
                                    };
                                    ed.anchor = None;
                                    if !ends_nl {
                                        let nl = char::from_u32(10).unwrap().to_string();
                                        ed.insert_str(&nl);
                                    }
                                    ed.insert_date_time();
                                    log_appended = true;
                                }
                                // P130：监视重载归页——曾在底部则 tail 跟随
                                // （滚到文末+光标落尾），否则还原重载前视图。
                                // P221：按页 id 认领（旧代码比的是下标，关页左移
                                // 后会归到别的页上），且意图已在入口摘走。
                                if let Some((want_id, follow, pre_view)) = monitor_intent {
                                    if Some(want_id) == target_id {
                                        if follow {
                                            let last = ed.doc.line_count() - 1;
                                            ed.cursor = crate::editor::CursorPos {
                                                line: last,
                                                col: ed.line_display_len(last),
                                            };
                                            ed.anchor = None;
                                            ed.scroll_top = f32::MAX;
                                            ed.clamp_scroll();
                                        } else if let Some((l, c, st, sl)) = pre_view {
                                            ed.restore_view(l, c, st, sl);
                                        }
                                    }
                                }
                            }
                        }
                        tab.path = Some(job.path.clone());
                        // P133：相对路径链接的解析基准 = 本页文件所在目录
                        tab.editor
                            .borrow_mut()
                            .set_base_dir(job.path.parent().map(|p| p.to_path_buf()));
                        // M1/E3：强制重开任务带着用户显式选的目标编码，成功时直接
                        // 以它为页面源事实（含字节序/BOM）；自动打开仍从结果标签
                        // 反查。目标编码优先，避免标签无法表达无 BOM UTF-16 的事实。
                        let encoding_model = job
                            .encoding
                            .or_else(|| editpad_core::TextEncoding::from_label(&encoding));
                        tab.encoding_label = encoding_model
                            .map(|m| m.label().to_owned())
                            .unwrap_or(encoding);
                        tab.source_encoding = encoding_model;
                        tab.save_encoding = None;
                        tab.pending_save_encoding = None;
                        tab.dirty = false;
                        // P126：.LOG 追加发生在装载链内、上方 dirty=false 之后——
                        // 重新置脏如实反映「磁盘内容与窗口内容已不同」
                        if log_appended {
                            tab.dirty = true;
                        }
                        // 文档整体换血：上一份文档的内容快照对不上这一页了。
                        // 不清掉它，心跳会把「版本没变」读成「内容没变」而复用
                        // 旧文件（`.LOG` 重载会追加时间戳并重新置脏、版本却不推）
                        // ⇒ 崩后恢复拿回重载前的内容，自动保存再把它写回磁盘。
                        // 卡 3：影子与增量账目一并作废，并推进文档世代——在途
                        // 心跳属于旧文档的回报随之作废（不能把旧影子记到新文档上）。
                        tab.reset_snapshot_for_replaced_document();
                        // P50：载入成功即记外部修改比对戳
                        tab.file_stamp = file_stamp(&job.path);
                        // P445：磁盘只读属性照实接进这一页的只读闸（与 Ctrl+R
                        // 共用同一个开关，于是拒收文案、跨标签替换跳过、拖放拒绝
                        // 全部现成）。**只置真不清真**：手动解除是用户在这一页上
                        // 明确表过的态，装载不该替他解开。
                        // issue #8 的例外：`--read-only` 窗口每次装载都重新上锁
                        // （见 R-26）；这里先按磁盘属性判，再让窗口默认值覆盖。
                        if disk_read_only {
                            tab.editor.borrow_mut().read_only = true;
                            if target == self.active_tab && !is_restore {
                                read_only_notice = Some(editpad_core::Key::StReadOnlyFromDisk);
                            }
                        }
                        if launch_read_only {
                            tab.editor.borrow_mut().read_only = true;
                            if target == self.active_tab && !is_restore {
                                // 窗口级提示优先：别复用「磁盘只读」那句，
                                // 否则用户会以为文件属性被改了。
                                read_only_notice = Some(editpad_core::Key::StReadOnlyWindow);
                            }
                        }
                        // P25：真实文件已就位，未命名序号使命完成
                        tab.untitled_num = None;
                        // P31：页内容整体换血（打开/恢复回填）——已提交清单
                        // 对本页的描述过期，下一拍重写
                        self.touch_manifest_stale();
                        if let Some(path) = self.path_of_tab(target) {
                            self.record_recent(&path);
                        }
                        self.busy = false;
                        // 新文档已就位：旧文档的关闭确认语义过期
                        self.confirm_visible = false;
                        self.pending_close = false;
                        self.reopen_encoding_confirm = None;
                        self.reload_confirm = None;
                        self.clear_status();
                        // 打开即聚焦：接收页就是活动页、且没有文本框/浮层占着
                        // 焦点时，把焦点还给正文（中文输入法首键落在正文）。
                        if target == self.active_tab {
                            if self.editor_may_take_focus() {
                                self.focus_editor();
                            } else {
                                // 新建的页默认 `focused=true`；有文本框/浮层正占着
                                // 焦点时必须把它按下去，否则打开文件会把用户正在
                                // 输入的内容踢回正文（查找栏开着时最明显）。
                                self.cur_handle.borrow_mut().pointer_focus(false);
                            }
                        }
                        if self.find_visible && target == self.active_tab {
                            tasks.push(self.schedule_find_scan());
                        }
                        // P133：链接点击的「打开后跳行」（1 起行号，越界由
                        // jump_to_line 钳制）；A8：FIF 命中的「打开后选中」——
                        // 一律落在**接收该文件的页**上，不是「当时的活动页」。
                        // 两条意图都自带目标路径：确认条被另一次打开替换后，
                        // 旧文件的行号/跨度绝不能落到这次装载的新文件上。
                        if let Some((_, line)) = link_goto.filter(|(p, _)| *p == job.path) {
                            self.tabs[target]
                                .editor
                                .borrow_mut()
                                .jump_to_line(line as usize);
                        }
                        if let Some((_, line, col, len)) = fif_goto.filter(|(p, ..)| *p == job.path)
                        {
                            self.tabs[target]
                                .editor
                                .borrow_mut()
                                .select_span(line, col, len);
                        }
                    }
                    (Ok(_), _) => {
                        // P30/P145：占位页已被用户动过（关页/新页导致下标
                        // 漂移），或普通打开的目标页已被关——宁可丢弃结果
                        // 也不能覆盖用户内容；恢复链计入失败汇总
                        self.busy = false;
                        if is_restore {
                            self.restore_failed += 1;
                        } else {
                            self.set_status(self.t(editpad_core::Key::StTabGone).to_owned());
                        }
                    }
                    (Err(error), target) => {
                        if is_restore {
                            // P30：恢复页加载失败（文件被删等）——移除占位页
                            // 继续恢复其余页，不阻断（§3 P30 第 6 条）；
                            // 占位页已被关（id 解析不到）则无可移除，照常计数
                            if let Some(target) = target {
                                self.drop_restore_placeholder(target);
                            }
                            self.restore_failed += 1;
                            self.busy = false;
                        } else {
                            self.busy = false;
                            // 本次打开新建的空占位页：打开失败后它再也不会被填，
                            // 留在标签条上就是一个「未命名」垃圾页。只删自己造的
                            // 那一页；复用活动空白页时 `created_placeholder=false`，
                            // 用户原来的页原样保留。
                            if job.created_placeholder {
                                if let Some(idx) = target {
                                    let removable = {
                                        let tab = &self.tabs[idx];
                                        tab.path.is_none()
                                            && !tab.dirty
                                            && tab.editor.borrow().doc.is_empty()
                                    };
                                    if removable {
                                        self.close_tab_now(idx);
                                    }
                                }
                            }
                            let failed_key = if is_reopen {
                                editpad_core::Key::StReopenFailed
                            } else {
                                editpad_core::Key::StOpenFailed
                            };
                            self.set_status_error(self.t_suffix(failed_key, &error.to_string()));
                        }
                    }
                }
                // P30 恢复链推进：本步收尾后队列非空则续排下一页。
                // 注意这里必须**同步调用**而非塞进 Task 延后——方法调用
                // 本身就完成「弹出下一页 + 登记任务」的全部状态变更，
                // 加载流由 subscription 依据 active_load 重建自然接管；
                // 返回的 Task 恒为 none，无需借道批处理。
                // P218：续排点**不能只挂在自己那条恢复任务的 Loaded 上**。
                // 恢复提示条挂着的时候用户完全可以自己打开一个文件
                // （〔恢复〕按钮没有 busy 守卫）：那次 `begin_restore_load`
                // 发现通道被占，会把队首原样塞回然后返回；而这次结算的是
                // **非恢复**任务，旧口径下再没有第二个人来驱动恢复链——
                // 队列永久停摆，恢复页全成空占位，且下一次退出会把这份
                // 空清单写回去（崩溃会话的内容就此消失）。
                if (is_restore && self.settle_restore_step())
                    || (!self.busy && !self.restore_queue.is_empty())
                {
                    let _ = self.begin_restore_load();
                }
                // P103：CLI 排队续排——同上的同步调用语义：每个命令行文件
                // 结算（busy 归零）后立即弹出下一个；加载流由 subscription
                // 依据 active_load 重建自动接管，无需借道 Task。
                // （restore 与 CLI 两条链不可能同时存在——boot 二者取一）
                if !self.pending_cli.is_empty() && !self.busy {
                    let _ = self.update(Message::OpenNextCliFile);
                }
                // P445：只读出声排在链尾。本臂中间有 `status.clear()`（装载成功
                // 要抹掉上一条），恢复汇总也在这之后写状态——早写必被覆盖。
                if let Some(key) = read_only_notice {
                    self.set_status(self.t(key).to_owned());
                }
                // （跳转意图已在 match 前摘走、Ok 臂内按接收页兑现；到这里
                //  只剩任务收尾——失败/丢弃出口的意图自然作废）
                if tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tasks)
                }
            }
            // ---------- P133：链接 Ctrl+点击（路线图 E2） ----------
            // Markdown 预览里的页内锚点：只滚预览，不交给系统/装载管线。
            Message::LinkClicked(editor::LinkTarget::Anchor(slug)) => self.md_jump_to_anchor(slug),
            Message::LinkClicked(editor::LinkTarget::Url(url)) => {
                match open_external(&url) {
                    Ok(()) => self.set_status(format!(
                        "{}{url}",
                        self.t(editpad_core::Key::StOpenedExternal)
                    )),
                    Err(e) => self.set_status_error(
                        self.t_suffix(editpad_core::Key::StOpenFailed, &e.to_string()),
                    ),
                }
                Task::none()
            }
            Message::LinkClicked(editor::LinkTarget::File { path, line }) => {
                // P215：busy（加载/对话框在途）时**先挡在门外**，不写跳转意图。
                // 旧顺序是无条件 `pending_link_goto = line` 再 request_open，而
                // request_open 在 busy 下直接静默返回——于是这次 Ctrl+点击既没
                // 打开任何东西（用户看不到任何反馈），那个行号还留在状态里，
                // 下一次**任意**文件装载结算时把它兑现到无关文档上（光标/滚动
                // 凭空跳到第 N 行）。
                // dirty 走确认条的分支照旧先写意图：确认「放弃并打开」后要让
                // 跳行仍能兑现（取消分支由 N-07 的清账收口）。
                if self.io_channel_busy() {
                    self.set_status(self.t(editpad_core::Key::StBusyRetry).to_owned());
                    return Task::none();
                }
                // 行号暂存，装载结算（Loaded）后一次性消费跳行；打开
                // 守卫（dirty 确认/busy）与普通打开同管线。**带上目标路径**：
                // 确认条被另一次打开替换后，这个行号属于旧文件，不能落到新文件上。
                self.pending_link_goto = line.map(|l| (path.clone(), l));
                self.request_open(path)
            }
            // ---------- 保存 ----------
            Message::SaveRequested => match self.tab().path.clone() {
                Some(_) => self.save(),
                None => self.save_as_dialog(),
            },
            Message::SaveAsRequested => self.save_as_dialog(),
            Message::SaveAllRequested => self.save_all_start(),
            Message::SaveTargetChosen(tab_id, None) => {
                self.busy = false;
                // 另存为被取消：若它属于「保存并关闭」，一并放弃关闭
                self.pending_close = false;
                if self.pending_close_tab_save_as == Some(tab_id) {
                    self.pending_close_tab_save_as = None;
                }
                Task::none()
            }
            Message::SaveTargetChosen(tab_id, Some(path)) => {
                // P340：按**发起页 id** 落地。对话框在途期间 `Ctrl+Tab`/`Ctrl+N`
                // 不被 busy 挡（`update/tabs.rs` 那几条切换臂没有 busy 守卫），
                // 而本臂原先用的是 `self.tab_mut()`＝回报时刻的活动页 ⇒ 另一页被
                // 改名、并重写它的编码偏好与比对戳，落盘的还是它的内容。
                // 与 `Saved`／`TabAutosaved` 的按 id 归账同一条纪律（P146）。
                let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
                    // 发起页已被关闭：目标文件一个字节都没写过，什么都不做
                    self.busy = false;
                    self.pending_close = false;
                    if self.pending_close_tab_save_as == Some(tab_id) {
                        self.pending_close_tab_save_as = None;
                    }
                    return Task::none();
                };
                // P146：改路径前作废在途自动保存——曾以调度时刻的旧路径
                // 落盘，新内容被写进旧文件
                self.tabs[idx].invalidate_autosave();
                // P349（池 ⑤）：**归属不在这里改**。把选定的目标挂到
                // `pending_save_as` 上，等 `Saved` 的成功分支再提交——旧实现
                // 在这里就写 `path`/`base_dir`/`untitled_num`/`save_encoding`，
                // 写盘失败后这一页认领着一个从没写出去的文件，该页显式选过
                // 的编码偏好也一起没了。
                self.pending_save_as = Some((tab_id, path.clone()));
                // 对话框阶段结束再交给落盘的 busy 守卫（原实现在此卡死 busy）
                self.busy = false;
                let (task, started) = self.save_page_as(idx, &path);
                if !started {
                    self.pending_close = false;
                    self.pending_save_as = None;
                    if self.pending_close_tab_save_as == Some(tab_id) {
                        self.pending_close_tab_save_as = None;
                    }
                }
                task
            }
            Message::SaveConflict(tab_id) => {
                self.busy = false;
                self.pending_backup_notice = None;
                self.pending_history_error = None;
                self.pending_save_as = self.pending_save_as.take().filter(|(id, _)| *id != tab_id);
                self.pending_close = false;
                if self.pending_close_tab == Some(tab_id) {
                    self.pending_close_tab = None;
                }
                if self.pending_close_tab_save_as == Some(tab_id) {
                    self.pending_close_tab_save_as = None;
                }
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                    // 不提交 encoding、不描新戳：页仍对应开始保存时那份内容，
                    // 磁盘上的外部版本留给「重新加载 / 忽略」裁决。
                    tab.pending_save_encoding = None;
                    let queue = self.external_change.get_or_insert_with(Vec::new);
                    if !queue.contains(&tab_id) {
                        queue.push(tab_id);
                    }
                    self.set_status(self.t(editpad_core::Key::StExternalPaused).to_owned());
                }
                if let Some(batch) = self.save_all.as_mut() {
                    batch.refused += 1;
                    return self.save_all_next();
                }
                Task::none()
            }
            Message::SaveAsConflict(tab_id) => {
                self.busy = false;
                self.pending_backup_notice = None;
                self.pending_history_error = None;
                self.pending_save_as = self.pending_save_as.take().filter(|(id, _)| *id != tab_id);
                self.pending_close = false;
                if self.pending_close_tab_save_as == Some(tab_id) {
                    self.pending_close_tab_save_as = None;
                }
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.pending_save_encoding = None;
                }
                self.set_status_error(self.t(editpad_core::Key::StSaveAsConflict).to_owned());
                Task::none()
            }
            Message::Saved(tab_id, version, Ok(notice)) => {
                // P402：批量保存在途时先记一笔成功（失败那一侧在 Err 臂里记）。
                if let Some(batch) = self.save_all.as_mut() {
                    batch.saved += 1;
                }
                // P349：先取走「另存为」那份待提交的归属——不管这条回报最后
                // 落到哪个分支都不许留残值（留着就会被之后一次无关的落盘成功
                // 认领，把页改名成一个从没写出去的路径）。
                let save_as = self.pending_save_as.take().filter(|(id, _)| *id == tab_id);
                // P358（池⑦）：备份提示也**在定位发起页之前**取走（同 `TabSaved`
                // 的次序）。它记的是「刚才那次落盘之前留了档」这件事，与回报最后
                // 落到哪一页无关；留在场上就会被之后一次没有产生备份的保存补显出
                // 来——报的是另一个文件的旧版，而这一次磁盘上根本没有旧版可备份。
                let backup_note = self.pending_backup_notice.take();
                // 历史写入错误与备份提示一样，在定位发起页之前取走，
                // 不能留到下一次无关保存才冒出来。
                let history_notice = self
                    .take_history_error()
                    .map(|err| format!("{}{err}", self.t(editpad_core::Key::StHistoryFailed)));
                // P146 路由：按发起页 id 归账——保存异步期间切页/关页，
                // 曾按「完成时刻的活动页」记账（错清别页置脏标记 → 关页
                // 不再弹确认 → 未保存内容无声丢失）。
                let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
                    // 页已被关：落盘已发生，账目无处可记——收口即可
                    self.busy = false;
                    self.pending_close = false;
                    if self.pending_close_tab_save_as == Some(tab_id) {
                        self.pending_close_tab_save_as = None;
                    }
                    if let Some(text) = history_notice {
                        self.set_status_error(text);
                    }
                    // P402：批量保存里这一页被关掉——它已经写盘了（计入成功），
                    // 队列继续走下一页
                    return self.save_all_next();
                };
                // M1/E2：本次落盘实际使用的编码在 start_save 就已定下；回报
                // 收口时必须用它（而不是此刻重算的有效编码）来更新标签与
                // 源编码事实，避免在途期间偏好变化导致“标签追不上磁盘”。
                let written_encoding = self.tabs[idx].take_pending_save_encoding();
                // P349（池 ⑤）：归属到这一步才落地——磁盘上确实有这个文件了。
                // 比 `record_recent` 与 `settle_saved_page` 都早，所以最近文件
                // 记的是新路径、编码标签按本次实际写出的编码对齐、比对戳
                // 也重记成新文件的戳（P63 那条按目标重记戳的语义由此承接）。
                if let Some((_, path)) = save_as {
                    let tab = &mut self.tabs[idx];
                    // 只读历史副本经「另存为」带走后转成普通页：清掉预览标记
                    // 并解除临时只读，之后它参与会话/自动保存等常规逻辑。
                    if tab.history_preview.take().is_some() {
                        tab.editor.borrow_mut().read_only = false;
                    }
                    tab.path = Some(path.clone());
                    // P133：相对路径链接的解析基准 = 本页文件所在目录
                    tab.editor
                        .borrow_mut()
                        .set_base_dir(path.parent().map(|p| p.to_path_buf()));
                    // P25：另存为转正后未命名序号使命完成
                    tab.untitled_num = None;
                    // M1/E2：另存为沿用有效编码落盘；成功之后新路径从刚写出
                    // 的编码重新起算（旧偏好属于旧路径，清掉后 effective 由
                    // settle_saved_page 写入的新源编码事实接力）。
                    tab.save_encoding = None;
                }
                // P18 版本守卫：保存期间又有编辑则保持置脏，防止丢改动标记
                self.tabs[idx].dirty = self.tabs[idx].version != version;
                self.busy = false;
                if !self.tabs[idx].dirty {
                    // P38：落盘成功且期间无新编辑——当前内容即磁盘内容，
                    // 刷新撤销回基线的判定基准（版本不符时不得动基线：
                    // 那时磁盘上是旧快照）
                    self.tabs[idx].editor.borrow_mut().mark_saved();
                    // P31：内存态比已提交清单「更干净」——下一拍重写清单，
                    // 防崩溃恢复把已落盘内容按旧快照复活成置脏页
                    self.touch_manifest_stale();
                }
                if let Some(path) = self.tabs[idx].path.clone() {
                    self.record_recent(&path);
                }
                // P67：状态栏标签反映实际落盘编码；P50：落盘成功即按磁盘
                // 现状重记比对戳（见 `settle_saved_page`）
                let (prev_label, target_label) = self.settle_saved_page(idx, written_encoding);
                // P6 编码知情权：发生转码/BOM 丢失/不可映射字符时明确告知；
                // 无转码时补显暂存的备份提示（备份消息写在异步落盘完成
                // 之前，直接进状态栏会被本分支立即覆盖/抹掉；取走已提到定位页之前）
                if let Some(text) =
                    transcode_notice(self.lang(), &prev_label, target_label, notice.unmappable)
                {
                    // P402：批量保存的最后一行是汇总——逐页的转码/BOM 知情提示
                    // 必须攒进账目，否则这一句会在汇总时被静默吞掉
                    if let Some(batch) = self.save_all.as_mut() {
                        batch.notes.push(text.clone());
                    }
                    self.set_status(text);
                } else if let Some(text) = history_notice {
                    if let Some(batch) = self.save_all.as_mut() {
                        batch.notes.push(text.clone());
                    }
                    self.set_status_error(text);
                } else if let Some(text) = backup_note {
                    self.set_status(text);
                } else if self.save_all.is_none() {
                    // 批量在途：状态栏归进度那一行，别被逐页的「无事发生」清空
                    self.clear_status();
                }
                if self.pending_close {
                    // P147：「保存并关闭」= 存完**全部**置脏页再关窗——曾只存
                    // 活动页即关窗，ASK 模式下后台页未存改动无声丢失。仍有
                    // 其他置脏页（且不走快照直退）时切过去继续存（pending_close
                    // 保持），全部干净才关窗；未命名置脏页经另存为对话框裁决
                    //（取消即放弃关窗，见 SaveTargetChosen(None)）。
                    // 快照直退模式无需逐页存：exit_via_snapshot 全量入快照。
                    let snapshot_exit = session_restore_allowed(
                        self.settings.enable_snapshots,
                        self.settings.remember_session,
                    ) && self.settings.exit_mode
                        == editpad_core::EXIT_MODE_SNAPSHOT;
                    if !snapshot_exit {
                        if let Some(next) =
                            self.tabs.iter().position(|t| t.dirty && !t.is_deferred())
                        {
                            self.pending_close = true;
                            self.set_active_tab(next);
                            // 未命名置脏页要交给另存为对话框——`save()` 对它直接
                            // 返回，链会停摆（曾表现为确认条消失、窗口不关、无提示，
                            // 且 pending_close 留着让下一次 Ctrl+S 突然关窗）。
                            // 取消另存为即放弃关窗（见 SaveTargetChosen(None)）。
                            return match self.tab().path.clone() {
                                Some(_) => self.save(),
                                None => self.save_as_dialog(),
                            };
                        }
                        // 已载入的脏页都存完后仍有待载入页：它们无法靠保存路径落盘，
                        // 不能直接关窗丢内容；转为逐页丢弃确认（用户可取消并先载入）。
                        if let Some(deferred_id) =
                            self.tabs.iter().find(|t| t.is_deferred()).map(|t| t.id)
                        {
                            self.pending_close = false;
                            self.request_deferred_discard(deferred_id);
                            self.set_status_error(
                                self.t(editpad_core::Key::StDeferredCloseBlocked).to_owned(),
                            );
                            return Task::none();
                        }
                    }
                    // P146：仅当保存的仍是当前活动页才延续关窗——保存期间
                    // 切到别的（可能置脏的）页后照关会丢新页状态。
                    self.pending_close = false;
                    if idx == self.active_tab {
                        if snapshot_exit {
                            // issue #8：Secondary 拿到 None ⇒ 不写会话，直接走关窗
                            if let Some(dir) = self.session_dir() {
                                return self.exit_via_snapshot(&dir);
                            }
                        }
                        return self.close_window();
                    }
                    self.set_status(self.t(editpad_core::Key::StSwitchCancelledClose).to_owned());
                }
                // 未命名页的〔另存为并关闭〕：归属已在上方提交，落盘成功且
                // 期间没有新编辑才关页；有编辑则保留，与〔保存并关闭〕同口径。
                if self.pending_close_tab_save_as == Some(tab_id) {
                    self.pending_close_tab_save_as = None;
                    if !self.tabs[idx].dirty {
                        self.close_tab_now(idx);
                        return Task::none();
                    }
                }
                if self.tabs[idx].dirty {
                    // 保存期间的编辑保持了置脏，但自动保存不能只剩「再敲一次键」
                    // 这个触发点：用户停手后这一笔会永远停在内存里（崩溃即丢）。
                    // 版本比对已在上面做过——此时重排一轮防抖即最终一致。
                    let autosave = self.maybe_schedule_autosave();
                    return Task::batch([autosave, self.save_all_next()]);
                }
                self.save_all_next()
            }
            Message::Saved(tab_id, _, Err(error)) => {
                self.busy = false;
                // 保存本身失败时不拿历史错误去抢状态栏；投递槽只清账。
                self.pending_history_error = None;
                // 失败不改路径/标签/源编码/显式偏好；只把在途保存编码账清掉，
                // 免得下一次无关成功回报认领它。
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.pending_save_encoding = None;
                }
                if self.pending_close_tab_save_as == Some(tab_id) {
                    self.pending_close_tab_save_as = None;
                }
                // P349（池 ⑤）：失败 ⇒ 那份待提交的另存为归属当场作废——
                // 归属字段一个都不动（页仍叫原名／仍留着该页的编码偏好），
                // 也不留残值给下一次落盘成功去认领。
                self.pending_save_as = None;
                // 保存失败不关窗：留在应用里让用户处理
                self.pending_close = false;
                let reason = error.to_string();
                self.set_status_error(self.t_suffix(editpad_core::Key::StSaveFailed, &reason));
                // 保存失败时备份已发生（写前备份），但「已备份」提示对
                // 失败的保存没有意义，弃置防陈旧
                self.pending_backup_notice = None;
                // P402：批量保存里这一页失败——记一笔（原因带进汇总），继续下一页
                if let Some(batch) = self.save_all.as_mut() {
                    batch.failed += 1;
                    batch.errors.push(reason);
                }
                self.save_all_next()
            }
            // ---------- 即时保存（P18，按页路由；P63 结局三分 + P146 代次） ----------
            Message::TabAutosaved(tab_id, version, path, outcome, my_gen) => {
                // P146 路由守卫：回报按「页 id」定位——防抖睡眠期间关页/
                // 换位导致的下标漂移不再串页（曾按「下标 + 路径」双重核对）。
                // inflight 必须无条件清除：曾路径失配提前 return 漏清，
                // 该页此后 tab_autosave_ready 恒 false，本会话静默失去
                // 自动保存。
                let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
                    return Task::none();
                };
                let owner = self.tabs[idx].autosave_inflight_gen;
                if owner.is_some_and(|owner_gen| owner_gen != my_gen) {
                    // 这一页的槽位已经被更新代次的任务接管（例如改自动保存延时
                    // 后立即按新延时重排）：旧任务迟到回报不得清掉新任务的
                    // inflight，也不得改编码/脏态/外部修改队列。直接丢弃。
                    return Task::none();
                }
                let path_matches = self.tabs[idx].path.as_deref() == Some(path.as_path());
                self.tabs[idx].autosave_inflight = false;
                self.tabs[idx].autosave_inflight_gen = None;
                if !path_matches {
                    // 页已另存/改名：代次已失效（写盘必被跳过），旧路径
                    // 账目整条丢弃
                    return Task::none();
                }
                let tab = &mut self.tabs[idx];
                match outcome {
                    AutosaveOutcome::Written(written) => {
                        // P271（原 P264）：标签 = **磁盘上真实的编码**，与手动保存
                        // 那条路径同口径（见本文件 `SaveDone` 臂的 P67 段）。改前的
                        // 形状是「落盘用调度时刻的编码，标签原地不动」：用户在防抖窗
                        // 内改过编码菜单（那条只写 `save_encoding`，不动标签）之后，
                        // 本轮自动保存按旧编码写出，状态栏于是报着一个文件里根本没有的
                        // 编码，要等下一次手动保存才前进一格。顺带修好下游的转码提示：
                        // `transcode_notice` 拿 `prev_label` 与目标比，旧标签会让
                        // 「GBK→GBK」看似无转码，而磁盘其实已是 UTF-8。
                        tab.encoding_label = written.label().to_owned();
                        // M1/E2：自动保存写出的编码就是磁盘现状，源编码 + BOM
                        // 事实跟着回填（含 UTF-16 页；显式偏好保留不动）。
                        tab.source_encoding = Some(written);
                        // 版本一致 = 快照之后没有新编辑：可以安全清脏
                        if tab.version == version {
                            tab.dirty = false;
                            // P38：当前内容即磁盘内容，刷新落盘基线
                            tab.editor.borrow_mut().mark_saved();
                            // P50：自动保存落盘成功，同步刷新比对戳
                            tab.file_stamp = tab.path.as_deref().and_then(file_stamp);
                            // P31：auto-save 成功清脏 = 内存比清单干净，
                            // 下一拍重写清单（§3 P31 第 3 条的顺带刷新）
                            self.touch_manifest_stale();
                        } else {
                            // 版本不符 = 磁盘上少最后一次编辑，账目未清：
                            // 必须重新排一轮防抖（`Superseded` 同例）。停在
                            // 「保持置脏」就等于「用户不再敲字 → 再没有触发点
                            // → 最后一笔永不落盘」，与自动保存承诺的最终一致不符
                            return self.maybe_schedule_autosave();
                        }
                    }
                    AutosaveOutcome::SkippedExternalChange => {
                        // 防误报：若当前记录戳与磁盘现状一致，「外部修改」
                        // 其实是本应用自己的手动保存——它改写了磁盘并刷新
                        // 了记录戳，而在途防抖线程还拿着调度时的旧期望戳。
                        // 此时拒写作废：静默忽略，不弹提示条不打扰。
                        // 真外部改动时记录戳 ≠ 磁盘 → 照常入队裁决，
                        // 且未裁决前不重记戳（磁盘现状还没被用户确认过）。
                        let own_save_superseded = match tab.path.as_deref() {
                            Some(p) => !file_changed_externally(tab.file_stamp, file_stamp(p)),
                            None => false,
                        };
                        if !own_save_superseded {
                            let queue = self.external_change.get_or_insert_with(Vec::new);
                            // P220：入队用消息带来的页 id（本臂的 idx 是
                            // 派发时刻解析出来的位置，存它会随关页漂移）
                            if !queue.contains(&tab_id) {
                                queue.push(tab_id);
                            }
                            self.set_status(
                                self.t(editpad_core::Key::StExternallyModifiedSkip)
                                    .to_owned(),
                            );
                        }
                    }
                    AutosaveOutcome::Failed(error) => {
                        // 失败必须留痕（不能无声吞掉），但不打断编辑；
                        // 清掉 inflight 后，下一次编辑会重新排队
                        self.set_status_error(
                            self.t_suffix(editpad_core::Key::StAutosaveFailed, &error.to_string()),
                        );
                    }
                    AutosaveOutcome::Superseded => {
                        // P146：调度后页被编辑/撤销回基线/改路径作废——本轮
                        // 不写盘。页仍就绪（置脏+命名）则立即重排一次防抖，
                        // 保持「停手后落盘」的最终一致（否则最后一次编辑
                        // 之后不再有新触发点，自动保存静默停摆）
                        return self.maybe_schedule_autosave();
                    }
                }
                Task::none()
            }
            // ---------- 外部修改检测（P50） ----------
            Message::WindowFocused => {
                self.check_external_changes();
                Task::none()
            }
            Message::ConfirmExternalReload(tab_id) => {
                // 出队后重载；Loaded 归页时重记戳（失败则下次聚焦再报）。
                // P220：入参是页 id，出队按 id，动作按 id 现地解析下标——
                // 解析不到 = 那一页已被关掉，什么都不该做（旧口径会把动作
                // 落到「现在占着那个下标的页」上）。
                // P388（池 M4）：**先问通道再摘队列**。改前顺序反了：这一臂先把该页
                // 从 `external_change` 里 `retain` 掉（队列空就整条收起提示条），
                // 再去调 `start_loading`，而它开头的 busy 早退是静默的 ⇒ 通道被占那一次
                // 点击＝提示条消失、磁盘新版没进来，用户以为已经重载（继续编辑后
                // 一次保存才被 P63 拦下报"文件被外部修改"）。保持静默是 house style
                // （`begin_batch_close`／`TabContextMenu` 的 busy 早退同样不出声），
                // 关键是这一页还留在队列里 ⇒ 下一次聚焦巡检还会照实提示。
                if !self.load_channel_available() {
                    return Task::none();
                }
                if let Some(queue) = self.external_change.as_mut() {
                    queue.retain(|i| *i != tab_id);
                    if queue.is_empty() {
                        self.external_change = None;
                    }
                }
                let idx = match self.tabs.iter().position(|t| t.id == tab_id) {
                    Some(idx) => idx,
                    None => return Task::none(),
                };
                match self.tabs[idx].path.clone() {
                    Some(path) => self.start_loading(path, idx),
                    None => Task::none(),
                }
            }
            Message::IgnoreExternalChange(tab_id) => {
                // 以当前磁盘状态重记戳：此后直到文件再次变化都不再提示；
                // 队列还有剩余则条上自动切到下一页（P52 聚合语义）
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.file_stamp = tab.path.as_deref().and_then(file_stamp);
                }
                if let Some(queue) = self.external_change.as_mut() {
                    queue.retain(|i| *i != tab_id);
                    if queue.is_empty() {
                        self.external_change = None;
                    }
                }
                // 裁决完成后重新排上防抖：这一页多半还置脏，而被守卫拦下的
                // 那一轮**不该自我重排**（否则每 2s 撞同一面墙）——用户表态
                // 之后才是合法的再触发点。未开自动保存时本调用即空转。
                self.maybe_schedule_autosave()
            }
            Message::IgnoreAllExternalChanges => {
                // P52 聚合态：队列内所有页一律按磁盘现状重记戳并收条
                if let Some(queue) = self.external_change.take() {
                    for tab_id in queue {
                        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                            tab.file_stamp = tab.path.as_deref().and_then(file_stamp);
                        }
                    }
                }
                // 同上：批量裁决后补排一轮防抖
                self.maybe_schedule_autosave()
            }
            // ---------- 编码与行尾（P67） ----------
            Message::ToggleEncodingMenu => {
                if self.busy {
                    return Task::none();
                }
                // 互斥：开一个关另一个
                self.close_eol_menu();
                if self.encoding_menu {
                    self.close_encoding_menu();
                } else {
                    self.encoding_menu = true;
                    // 开栏那一刻的页就是这批菜单项的目标：`SaveWithEncoding`
                    // 写的是「当下这一页」，所以所属页必须随浮层一起记账，
                    // 换页/关页时才有东西可对（见 `Editpad::set_active_tab`）。
                    self.encoding_menu_tab = Some(self.tab().id);
                }
                Task::none()
            }
            Message::ToggleEolMenu => {
                if self.busy {
                    return Task::none();
                }
                self.close_encoding_menu();
                if self.eol_menu {
                    self.close_eol_menu();
                } else {
                    self.eol_menu = true;
                    self.eol_menu_tab = Some(self.tab().id);
                }
                Task::none()
            }
            // ---------- M1/E3：按编码重新打开 ----------
            Message::ReopenEncodingMenu => {
                if self.io_channel_busy() {
                    return Task::none();
                }
                if self.tab().path.is_none() {
                    self.set_status_error(
                        self.t(editpad_core::Key::StUntitledReopenEncoding)
                            .to_owned(),
                    );
                    return Task::none();
                }
                self.close_encoding_menu();
                self.update(Message::PaletteToggled(
                    crate::state::PaletteMode::ReopenEncoding,
                ))
            }
            Message::ReopenEncodingWith(encoding) => {
                if self.io_channel_busy() {
                    return Task::none();
                }
                self.close_encoding_menu();
                let tab_id = self.tab().id;
                self.request_encoding_reopen(tab_id, encoding)
            }
            Message::ConfirmEncodingReopen => {
                // 忙时不消费确认意图：其余加载/对话框收口后用户仍可继续确认，
                // 更不能抢占已经在途的别的加载任务。
                if self.io_channel_busy() {
                    return Task::none();
                }
                let Some((tab_id, encoding)) = self.reopen_encoding_confirm.take() else {
                    return Task::none();
                };
                self.begin_encoding_reopen(tab_id, encoding)
            }
            Message::CancelEncodingReopen => {
                self.reopen_encoding_confirm = None;
                Task::none()
            }
            Message::ReloadFromDisk => {
                if self.io_channel_busy() {
                    return Task::none();
                }
                let tab_id = self.tab().id;
                self.request_reload_from_disk(tab_id)
            }
            Message::ConfirmReloadFromDisk => {
                // 与按编码重开同一口径：忙时不消费确认意图，不抢占在途任务。
                if self.io_channel_busy() {
                    return Task::none();
                }
                let Some(tab_id) = self.reload_confirm.take() else {
                    return Task::none();
                };
                self.begin_reload_from_disk(tab_id)
            }
            Message::CancelReloadFromDisk => {
                self.reload_confirm = None;
                Task::none()
            }
            Message::SaveWithEncoding(encoding) => {
                self.close_encoding_menu();
                if self.busy {
                    return Task::none();
                }
                if self.tab().path.is_none() {
                    self.set_status(self.t(editpad_core::Key::StUntitledPickEncoding).to_owned());
                    return Task::none();
                }
                // 只读闸必须先于记偏好：save() 内部的 save_page 虽会拒收只读，
                // 但那是设置 tab.save_encoding 之后。被拒的动作不许留下后果——
                // 否则磁盘一字未动、状态说只读锁定，偏好却已偷偷改掉；用户解锁
                // 后下一次 Ctrl+S/自动保存会按这次被拒的编码悄然落盘。
                if self.read_only_blocks_write() {
                    return Task::none();
                }
                // 记住偏好：此后本页每次保存（含自动保存）都沿用该编码
                self.tab_mut().save_encoding = Some(encoding);
                self.save()
            }
            Message::ConvertEol(target) => {
                self.close_eol_menu();
                if self.io_channel_busy() {
                    return Task::none();
                }
                // 只读闸排在物化全文之前：行尾转换走 `replace_whole_document`，
                // 不经 `apply_edit` 那道总闸（定案 R-4 的同一条外延）。
                if self.read_only_blocks_write() {
                    return Task::none();
                }
                // 单遍重排是同步操作：超大文档先挡下并提示（FormatJson 同款
                // 防冻结思路；上限放宽到 800 万字符 ≈ 24MB 文本）
                const EOL_CONVERT_MAX_CHARS: usize = 8_000_000;
                let (text, chars, current) = {
                    let ed = self.cur_handle.borrow();
                    (ed.doc.to_text(), ed.doc.text_len(), ed.doc.line_ending())
                };
                if chars > EOL_CONVERT_MAX_CHARS {
                    self.set_status_error(format!(
                        "{}{chars}{}{EOL_CONVERT_MAX_CHARS}{}",
                        self.t(editpad_core::Key::StTooLargeEolPrefix),
                        self.t(editpad_core::Key::StTooLargeEolMiddle),
                        self.t(editpad_core::Key::StTooLargeEolSuffix)
                    ));
                    return Task::none();
                }
                // 「这一刀会不会真的改动正文」只认正文：改前问的是
                // `current == target`（＝检测出来的**主导**那一档），于是混合行尾的
                // 文件（CRLF 为主、夹几行 LF）永远无法归一到它自己的主导档——
                // 报一句「已是 CRLF」，那几个散行 LF 一个都不改，而〔转换为 CRLF〕
                // 那颗按钮还被同一把尺判成灰的（见 `Editpad::eol_item_disabled`）。
                // 现在与写入那一支共用同一份算式（`normalize` 的产物逐字比对），
                // 不长第二把尺；口径同 `convert_case` 的 `out == src`、`sort_lines`
                // 的已有序＝没有真实变化就不产快照、不置脏、不推版本、不排自动保存。
                // P9 的归一函数即行尾转换：CRLF/LF/孤立 CR 全部统一到目标，
                // 异体行界字符不参与（定案 R-11）。
                let new_text = target.normalize(&text);
                if new_text == text {
                    // 如实报**当前那一档**而不是所选目标：无换行的文档 `detect`
                    // 恒回 LF，改前这一支会往下走、改写文档＋置脏＋推版本＋
                    // 回报「已转换为 CRLF」，而 `from_str` 检回的仍是 LF＝徽章没动、
                    // 正文一字未改的一句假话。
                    self.set_status(format!(
                        "{}{}",
                        self.t(editpad_core::Key::StEolAlreadyMiddle),
                        eol_label(current)
                    ));
                    return Task::none();
                }
                // replace_whole_document 内部快照 → 可撤销（与全部替换同款）
                self.cur()
                    .borrow_mut()
                    .replace_whole_document(editpad_core::Document::from_str(&new_text));
                {
                    let tab = self.tab_mut();
                    tab.dirty = true;
                    // P18：内容版本与防抖起点同步推进
                    tab.note_mutation();
                }
                self.set_status(format!(
                    "{}{}",
                    self.t(editpad_core::Key::StEolConverted),
                    eol_label(target)
                ));
                // 内容变了：命中表过期重扫（查找栏开着才扫）+ 排队自动保存
                if self.find_visible {
                    let find_task = self.schedule_find_scan();
                    return Task::batch([find_task, self.maybe_schedule_autosave()]);
                }
                self.maybe_schedule_autosave()
            }
            Message::TabSaveConflict(tab_id) => {
                self.busy = false;
                self.pending_backup_notice = None;
                self.pending_history_error = None;
                if self.pending_close_tab == Some(tab_id) {
                    self.pending_close_tab = None;
                }
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.pending_save_encoding = None;
                    let queue = self.external_change.get_or_insert_with(Vec::new);
                    if !queue.contains(&tab_id) {
                        queue.push(tab_id);
                    }
                    self.set_status(self.t(editpad_core::Key::StExternalPaused).to_owned());
                }
                Task::none()
            }
            Message::TabSaved(tab_id, version, result) => {
                self.busy = false;
                // 写前备份提示随本条回报一并取走（无论落到哪个分支都不该
                // 留到下一次保存才冒出来），只在「没有其他话要说」时补显
                let backup_note = self.pending_backup_notice.take();
                let history_notice = self
                    .take_history_error()
                    .map(|err| format!("{}{err}", self.t(editpad_core::Key::StHistoryFailed)));
                // P146：按发起页 id 定位——存盘期间页集合变动导致的下标
                // 漂移不再让「保存并关闭」落到别的页上（版本巧合时曾把
                // 无关的置脏页静默移除、内容无声丢弃）
                let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
                    self.pending_close_tab = None;
                    return Task::none();
                };
                let written_encoding = if result.is_ok() {
                    Some(self.tabs[idx].take_pending_save_encoding())
                } else {
                    self.tabs[idx].pending_save_encoding = None;
                    None
                };
                match result {
                    Ok(()) => {
                        // 版本守卫同款：期间又有编辑则保持置脏、不关闭
                        let clean = self.tabs[idx].version == version;
                        // P345：自家这次写盘已把磁盘推进了一格——两步收口与
                        // `Saved` 共用 `settle_saved_page`。缺了它，留在原位
                        // 没关掉的页（版本不符／关页失败）下一次 Ctrl+S 会
                        // 被 P63 守卫拦下，把自家写盘报成「文件被外部修改」
                        self.settle_saved_page(idx, written_encoding.expect("Ok 已取编码"));
                        if clean {
                            self.tabs[idx].dirty = false;
                            // P38：落盘成功且版本守卫通过——内容即磁盘内容。
                            // 本页通常随即被移除，此处是 close_tab_now 失败
                            // 等幸存路径的基线兜底
                            self.tabs[idx].editor.borrow_mut().mark_saved();
                            if self.pending_close_tab == Some(tab_id) && self.close_tab_now(idx) {
                                self.cancel_find_scan();
                            }
                            self.pending_close_tab = None;
                            if let Some(text) = history_notice {
                                self.set_status_error(text);
                            } else if let Some(text) = backup_note {
                                self.set_status(text);
                            }
                        } else if let Some(text) = history_notice {
                            self.set_status_error(text);
                        } else {
                            self.set_status(
                                self.t(editpad_core::Key::StCancelledAutoClose).to_owned(),
                            );
                        }
                    }
                    Err(error) => {
                        self.set_status_error(
                            self.t_suffix(editpad_core::Key::StSaveFailed, &error.to_string()),
                        );
                        self.pending_close_tab = None;
                    }
                }
                if self.tabs.iter().any(|t| t.id == tab_id && t.dirty) {
                    // 同 `Saved(Ok)`：写盘期间的新编辑（或写盘失败）让页保持置脏，
                    // 停手之后必须还能落盘，不能只等下一次按键来触发。
                    return self.maybe_schedule_autosave();
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// M1/E3：请求某页按指定编码重开。只有命名页可做；脏页只登记确认，
    /// 不读盘也不改任何文档/编码/撤销/自动保存代次；取消确认时原样保留。
    pub(crate) fn request_encoding_reopen(
        &mut self,
        tab_id: u64,
        encoding: editpad_core::TextEncoding,
    ) -> Task<Message> {
        if self.io_channel_busy() {
            return Task::none();
        }
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return Task::none();
        };
        if self.tabs[idx].path.is_none() {
            self.set_status_error(
                self.t(editpad_core::Key::StUntitledReopenEncoding)
                    .to_owned(),
            );
            return Task::none();
        }
        // 两种重开确认互斥：新请求接管提示条，不能留一条指向旧动作的确认。
        self.reload_confirm = None;
        if self.tabs[idx].dirty {
            self.reopen_encoding_confirm = Some((tab_id, encoding));
            return Task::none();
        }
        self.begin_encoding_reopen(tab_id, encoding)
    }

    /// 手动从磁盘重新加载某页。命名页才可做；脏页先登记确认，确认前
    /// 不读盘也不作废自动保存。干净页直接复用唯一加载管线。
    pub(crate) fn request_reload_from_disk(&mut self, tab_id: u64) -> Task<Message> {
        if self.io_channel_busy() {
            return Task::none();
        }
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return Task::none();
        };
        if self.tabs[idx].path.is_none() {
            self.set_status_error(self.t(editpad_core::Key::StUntitledReload).to_owned());
            return Task::none();
        }
        if self.tabs[idx].dirty {
            // 按编码重开确认与手动重新加载确认同为单条裁决，新的一手接管。
            self.reopen_encoding_confirm = None;
            self.reload_confirm = Some(tab_id);
            return Task::none();
        }
        self.reload_confirm = None;
        self.begin_reload_from_disk(tab_id)
    }

    /// 真正发起手动重新加载：按页 id 现取下标与路径，复用唯一加载管线。
    /// 只有装载被接受后才把该页从外部改动提示队列摘掉；被内存护栏拒绝时
    /// 提示条仍在，用户可以关掉别的页或释放内存后再试。
    pub(crate) fn begin_reload_from_disk(&mut self, tab_id: u64) -> Task<Message> {
        if !self.load_channel_available() {
            return Task::none();
        }
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return Task::none();
        };
        let Some(path) = self.tabs[idx].path.clone() else {
            self.set_status_error(self.t(editpad_core::Key::StUntitledReload).to_owned());
            return Task::none();
        };
        let task = self.start_loading(path, idx);
        if self
            .active_load
            .as_ref()
            .is_some_and(|job| job.tab_id == tab_id)
        {
            if let Some(queue) = self.external_change.as_mut() {
                queue.retain(|id| *id != tab_id);
                if queue.is_empty() {
                    self.external_change = None;
                }
            }
        }
        task
    }

    /// 真正起强制加载：按页 id 现取下标与路径，复用唯一加载管线。
    fn begin_encoding_reopen(
        &mut self,
        tab_id: u64,
        encoding: editpad_core::TextEncoding,
    ) -> Task<Message> {
        if self.io_channel_busy() {
            return Task::none();
        }
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return Task::none();
        };
        let Some(path) = self.tabs[idx].path.clone() else {
            self.set_status_error(
                self.t(editpad_core::Key::StUntitledReopenEncoding)
                    .to_owned(),
            );
            return Task::none();
        };
        self.start_loading_with_encoding(path, idx, Some(encoding))
    }

    /// 全部页当前正文的**实际 UTF-8 字节量**（P300，内存护栏的加数）。
    ///
    /// 单拆出来是为了让"记的是字节不是字符"这件事有一处能廉价钉住的口子：
    /// 护栏端到端要造一份超过 256MiB 的文档才能验证单位，而这里两份 1 千字符的
    /// 小文档就能钉死（ASCII 1 000 字节 vs 汉字 3 000 字节）。
    pub(crate) fn tab_content_bytes(&self) -> usize {
        self.tabs
            .iter()
            .map(|t| t.editor.borrow().doc.text_len_bytes())
            .sum()
    }

    /// 启动一次后台加载：登记任务后由 [`Editpad::subscription`] 的流接管。
    ///
    /// P21：`tab` 指明结果应落入的标签页（可能等于 `tabs.len()`，
    /// 表示「新开一页」——此处先占位创建，保证路由目标恒存在）；
    /// 期间用户切走标签也不影响结果归页。
    /// 装载通道此刻是否可用——[`Self::start_loading`] 开头那道早退闸的判据本体。
    /// 单独收成一份是因为**消费"一次性决定"的入口**（〔重新加载〕那颗按钮要从
    /// `external_change` 队列里摘掉自己）必须先问它再摘：先看队列再看通道，
    /// 就会出现"提示条被吃掉而什么都没做"（P388）。判据长在网络里，
    /// 两处各抄一遍迟早分叉。
    pub(crate) fn load_channel_available(&self) -> bool {
        !self.busy
    }

    /// 内存护栏对「这个文件装不进当前这组页」的**唯一**判据：全部页内容按
    /// **实际 UTF-8 字节量**（`text_len_bytes`）加待载文件字节数与上限比较。
    /// P300：这里原先累加 `text_len()`（字符数）再在判定里 ×3，与待打开侧按字节
    /// 记账不同单位 ⇒ ASCII 文档开完就被按 3 倍估价。判定算式见 `mem_guard_allows`。
    ///
    /// 为什么要有这个包装：[`Self::start_loading`] 里被拒的装载**什么都不能替换**
    /// （不早退于 `register_load_job`），而有些调用方在调它**之前**已经改过状态——
    /// 〔重新打开上次关闭的文件〕要先从栈里 `pop`。那份"被拒"的判断只有这一处说法，
    /// 调用方才不会另抄一把尺（`load_channel_available` 立的同一条规矩）。
    pub(crate) fn load_fits_mem_guard(&self, path: &Path) -> bool {
        let incoming = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        mem_guard_allows(self.tab_content_bytes(), incoming, MULTI_TAB_MEM_CAP_BYTES)
    }

    /// 「读／写通道被占」的唯一判据：一次对话框／写盘往返在途（`busy`），或一次
    /// 装载在途（`active_load`）。这条判据原本在各个臂里各抄一遍，P374 那轮补的
    /// 就是「兄弟臂有、本臂漏」的那半——收进一处，分叉就结构性出局。
    ///
    /// ⚠️ 今天 `active_load` 与 `busy` 同起同落（`register_load_job` 置前者后紧接
    /// `enter_busy`，唯一的清算点在 `Loaded` 臂），所以只看 `busy` 也够用；这里仍
    /// 把两项写全不是为了当前必要，而是让「通道被占」只有一处说法。那条不变量由
    /// 用例钉住：谁在别处清了 `busy` 却留着装载在途，用例会红。
    pub(crate) fn io_channel_busy(&self) -> bool {
        self.busy || self.active_load.is_some()
    }

    /// 在途装载落在哪一页（稳定页 id）；没有装载 = `None`。
    pub(crate) fn load_owner_tab_id(&self) -> Option<u64> {
        self.active_load.as_ref().map(|j| j.tab_id)
    }

    /// 进度行是否该画在活动页上。
    ///
    /// 恢复链与后台页装载不抢焦点（`register_load_job` 的调用方决定），
    /// 若进度行无条件按活动页渲染，用户会在自己正看的文档下面看到另一个
    /// 文件的进度条——那是一条假话。属主页才画行，别的页只在 pill 上标记。
    pub(crate) fn progress_belongs_to_active(&self) -> bool {
        self.load_owner_tab_id() == self.tabs.get(self.active_tab).map(|t| t.id)
    }

    /// 这一页是否正是当前装载目标（标签条 `⟳` 标记用）。
    pub(crate) fn tab_is_loading(&self, tab_id: u64) -> bool {
        self.load_owner_tab_id() == Some(tab_id)
    }

    pub(crate) fn start_loading(&mut self, path: PathBuf, tab: usize) -> Task<Message> {
        self.start_loading_with_encoding(path, tab, None)
    }

    /// M1/E3：带可选强制编码目标的统一加载入口；`None` 与普通打开/重载完全同路。
    pub(crate) fn start_loading_with_encoding(
        &mut self,
        path: PathBuf,
        tab: usize,
        encoding: Option<editpad_core::TextEncoding>,
    ) -> Task<Message> {
        // 待载入占位页不能被加载管线覆盖（正文仍在它自己的快照里）：
        // 先让用户按内存预算载入它，或明确丢弃后再做别的。
        if let Some(target) = self.tabs.get(tab) {
            if target.is_deferred() {
                let id = target.id;
                self.try_load_deferred(id, false);
                return Task::none();
            }
        }
        if !self.load_channel_available() {
            return Task::none();
        }
        // P21 内存护栏（§3 P19 总则第 2 条的骨架实现）：判据见 [`Self::load_fits_mem_guard`]
        if !self.load_fits_mem_guard(&path) {
            self.set_status(self.t(editpad_core::Key::StMemoryGuard).to_owned());
            // P215：拒开即作废随本次打开登记的一次性意图——与「save() 的每个
            // 拒绝出口都要顺手作废 pending_close」同一条规矩（本仓第三次应验），
            // 否则行号/命中选中会等到下一次无关装载才被兑现。
            self.pending_link_goto = None;
            self.pending_fif_goto = None;
            // P371（池 ⑦）：同族第三份一次性意图。监视重载的归页意图是在
            // `check_external_changes` 里、调用本函数**之前**写下的；不作废它，
            // 它会等到「下一次落到同一页的装载」才兑现，而那次装载可能不再重写它
            // （巡检只给监视页记意图 ⇒ 用户关掉监视后的聚焦重载照单收下）。
            // ⚠️ 上面那道 busy 早退不能跟着清：在途那次装载的意图正挂在这里。
            self.monitor_pending = None;
            return Task::none();
        }
        let created_placeholder = tab >= self.tabs.len();
        if created_placeholder {
            let fresh = self.fresh_tab();
            self.tabs.push(fresh);
            let last = self.tabs.len() - 1;
            // 占位页也要有「未命名N」：它是用户在标签条上最先看到的东西，
            // 裸「未命名」与其它新页不一致（恢复占位页替换同样走这一条）。
            self.assign_untitled_num(last);
        }
        // P381：这一页的正文接下来要被**磁盘上的内容**替换 ⇒ 先作废它身上还在途的
        // 自动保存。漏它的后果是数据覆写：那次写盘醒来时带的还是用户刚刚丢掉的那份
        // 缓冲（重载／〔放弃并打开〕／监视静默重载三条路都到这里），而磁盘自那次装载
        // 之后没人改过 ⇒ 它的 `expected_stamp` 比对照样通过 ⇒ 一份"界面上已不存在"的
        // 文本落回磁盘。与改路径（P146）／手动保存接管／关页同一条纪律，缺的就是这一处。
        // 排在两道早退（busy／内存护栏）之后＝被拒的装载什么都不替换，也就不该取消什么。
        // 落新页时这句是无害空转：那一页的 gen Arc 刚建、没有任何在途任务引用它。
        self.tabs[tab].invalidate_autosave();
        self.register_load_job_with_encoding(path, tab, created_placeholder, encoding);
        // P21：加载落在新页时直接切过去（符合「打开即聚焦」直觉）。
        // ⚠️ 必须经 set_active_tab 同步 cur_handle 长期别名——直接赋值
        // active_tab 会造成「下标指向新页、别名仍指旧页」的失步：
        // 输入与渲染都走别名，表现为打开文件后敲字打进上一个文档
        // （P32 本轮发现并修复；既有测试均在断言前显式切换而未暴露）。
        self.set_active_tab(tab);
        self.clear_status();
        Task::none()
    }

    /// 登记一个后台加载任务（任务号分配 + busy 置位 + 进度条复位）。
    /// 内存守卫、占位页创建与焦点切换由调用方决定：用户打开要切过去
    /// （[`Self::start_loading`]），恢复链绝不抢焦点（P30）。
    pub(crate) fn register_load_job(
        &mut self,
        path: PathBuf,
        tab: usize,
        created_placeholder: bool,
    ) -> u64 {
        self.register_load_job_with_encoding(path, tab, created_placeholder, None)
    }

    /// M1/E3：登记任务时把目标编码一并带入；迟到结果仍只按任务号/页 id 归账。
    pub(crate) fn register_load_job_with_encoding(
        &mut self,
        path: PathBuf,
        tab: usize,
        created_placeholder: bool,
        encoding: Option<editpad_core::TextEncoding>,
    ) -> u64 {
        // 页路径在这一道漏斗里一次锚成绝对路径：本仓下游都按「页路径可自解释」
        // 使用它——「在文件中查找」的默认目录取 `parent()`（裸文件名 `notes.txt`
        // 的 parent 是**空串**，`walk_files` 对空目录 read_dir 失败 ⇒ 扫描 0 个
        // 文件、界面报「无匹配」）、最近文件、外部改动比对，以及批量替换前那道
        // 「已打开页」身份键。相对路径的页与 FIF 扫出的绝对路径对不上身份键，
        // 批量替换便会把这页正在编辑的文件也写盘（它本该被挡掉）。
        // 启动期 CLI 的 `editpad notes.txt` 是帮助里写明的用法；此前只有第二实例
        // 转发那一条腿按发送方 CWD 锚定，主实例自己这条腿漏着。
        // `std::path::absolute` 只做词法锚定（不碰文件系统、不解析符号链接），
        // 待打开的路径此刻本来就可能还不存在。
        let path = std::path::absolute(&path).unwrap_or(path);
        self.job_seq += 1;
        let id = self.job_seq;
        // P145：随任务记下目标页稳定 id（0 = 页不存在，归页必走丢弃分支）
        let tab_id = self.tabs.get(tab).map(|t| t.id).unwrap_or(0);
        self.active_load = Some(LoadJob {
            id,
            path,
            tab_id,
            // P377：登记时刻的语言随任务走（后台线程拿不到设置）
            lang: self.settings.language,
            cancel: Arc::new(AtomicBool::new(false)),
            created_placeholder,
            encoding,
        });
        self.progress = Some((0, 0));
        self.enter_busy();
        // 每次保存只有一个在途任务；先把上一轮的历史投递槽作废。
        self.pending_history_error = None;
        id
    }

    /// 止住一次在途装载并清掉它的 UI 状态。**不删页**——删不删由调用方决定：
    /// 取消要删自己造的空占位页，关页那条路本来就在自己删。
    ///
    /// 返回 `(job, was_restore)`；没有在途装载 = `None`。`was_restore` 让调用方
    /// 决定要不要续排恢复链（`shift_restore_queue_after_removal` 只平移下标，
    /// 不驱动队列）。
    pub(crate) fn abort_active_load(&mut self, notice: bool) -> Option<(LoadJob, bool)> {
        let job = self.active_load.take()?;
        job.cancel.store(true, Ordering::Relaxed);
        let was_restore = self.restore_views.remove(&job.id).is_some();
        self.progress = None;
        self.busy = false;
        // 与本次装载绑定的三个一次性意图一并作废（P215／P221／P371 同规）：
        // 取消之后它们不该等下一次无关装载来兑现。
        self.pending_link_goto = None;
        self.pending_fif_goto = None;
        self.monitor_pending = None;
        if notice {
            self.set_status(self.t(editpad_core::Key::StLoadCancelled).to_owned());
        }
        Some((job, was_restore))
    }

    /// 用户点〔取消〕：止读、清状态、删掉本次打开新建的空占位页；恢复步则续排。
    ///
    /// 提前清 `active_load` 也是「迟到 `Loaded` 不得污染状态」的保证：
    /// `Loaded` 臂第一道守卫见 `None` 即返回，第二道按任务号过滤。
    pub(crate) fn cancel_active_load(&mut self, notice: bool) -> Task<Message> {
        let Some((job, was_restore)) = self.abort_active_load(notice) else {
            return Task::none();
        };
        if job.created_placeholder {
            if let Some(idx) = self.tabs.iter().position(|t| t.id == job.tab_id) {
                let removable = {
                    let tab = &self.tabs[idx];
                    tab.path.is_none() && !tab.dirty && tab.editor.borrow().doc.is_empty()
                };
                if removable {
                    self.close_tab_now(idx);
                }
            }
        } else if was_restore {
            // 恢复占位页本来就是为了装这个文件；用户取消后它再也不会被填，
            // 用恢复链自己的移除出口收掉（含队列平移与页集合对账）。
            if let Some(idx) = self.tabs.iter().position(|t| t.id == job.tab_id) {
                self.drop_restore_placeholder(idx);
            }
        }
        if was_restore {
            // 用户放弃的这一页确实没恢复出内容：汇总要如实说。
            self.restore_failed += 1;
            if self.settle_restore_step() || !self.restore_queue.is_empty() {
                let _ = self.begin_restore_load();
            }
        }
        Task::none()
    }

    /// 统一的换文档入口（打开对话框/拖拽/最近文件共用）：
    /// 当前页 dirty 时绝不静默丢弃修改（含撤销链），先弹打开确认条。
    /// P21：落点 = [`Self::target_tab_for_open`]（空净当前页就地打开，否则新页）。
    /// 这个路径是否已在某页打开（装载中的那一页也算）。
    ///
    /// 用 core 的 [`editpad_core::normalized_path_key`]：大小写、分隔符、
    /// `\\?\` 前缀、`.`/`..` 的常见变体归一到同一个键；`canonicalize`
    /// 失败时退词法归一（不解析符号链接）。
    pub(crate) fn tab_already_open(&self, path: &Path) -> Option<usize> {
        let key = editpad_core::normalized_path_key(path);
        if let Some(job) = &self.active_load {
            if editpad_core::normalized_path_key(&job.path) == key {
                return self.tabs.iter().position(|t| t.id == job.tab_id);
            }
        }
        self.tabs.iter().position(|t| {
            t.path
                .as_deref()
                .is_some_and(|p| editpad_core::normalized_path_key(p) == key)
        })
    }

    /// 打开管线落到「这一页本来就开着、也不重载」时，把这一击带的一次性
    /// 跳转意图就地兑现（`Ctrl+点击` 跳行 / FIF 选中命中）。
    ///
    /// 按**路径身份键**认领（与 `tab_already_open` 同一把尺）：意图里存的可能
    /// 是另一种写法。不匹配的意图原样留着——它属于另一次还没落地的打开。
    fn consume_pending_goto_for(&mut self, idx: usize) {
        let Some(tab_path) = self.tabs.get(idx).and_then(|t| t.path.clone()) else {
            return;
        };
        let key = editpad_core::normalized_path_key(&tab_path);
        if let Some((_, line)) = self
            .pending_link_goto
            .take_if(|(p, _)| editpad_core::normalized_path_key(p) == key)
        {
            self.cur_handle.borrow_mut().jump_to_line(line as usize);
        }
        if let Some((_, line, col, len)) = self
            .pending_fif_goto
            .take_if(|(p, ..)| editpad_core::normalized_path_key(p) == key)
        {
            self.cur_handle.borrow_mut().select_span(line, col, len);
        }
    }

    pub(super) fn request_open(&mut self, path: PathBuf) -> Task<Message> {
        // 同一路径已在某页（含在途装载）：切过去，绝不再叠一份。
        // 这条判断排在 busy 之前——切页不是 IO，装载中重复打开也该落到在途页。
        if let Some(idx) = self.tab_already_open(&path) {
            if idx != self.active_tab {
                self.set_active_tab(idx);
            }
            // 目标页是待载入页且这次没能载入（预算不足/读取失败）：提示条已出，
            // 它仍不是活动页——后续跳转/重载绝不能在别的页上继续执行。
            if self.tabs.get(idx).is_none_or(|t| t.is_deferred()) {
                return Task::none();
            }
            // 干净页且磁盘已经变了：切过去并静默重载（与外部改动巡检同口径）；
            // 脏页只切页，绝不弹「放弃并打开」——没有要被丢弃的新文档。
            let stale = {
                let tab = &self.tabs[idx];
                !tab.dirty
                    && tab
                        .path
                        .as_deref()
                        .is_some_and(|p| file_changed_externally(tab.file_stamp, file_stamp(p)))
            };
            if stale {
                return self.start_loading(path, idx);
            }
            // 已打开且不重载：这一击带的一次性跳转意图就地兑现。
            // 改前只挂意图、等 `Loaded` 来消费，可这条短路根本不装载 ⇒
            // `Ctrl+点击` 一个已开页文件时既不跳行，行号还挂在场上，等下一次
            // 同路径装载才兑现（P215 那一族：短路/拒绝出口要兑现或作废意图）。
            self.consume_pending_goto_for(idx);
            self.set_status(self.t(editpad_core::Key::StAlreadyOpen).to_owned());
            return Task::none();
        }
        if self.busy {
            // 最近文件等直接走这条管线的入口：不再静默，给一句可读解释。
            // 拖拽/CLI 在调用前已自行排队，不会走到这里。
            self.set_status(self.t(editpad_core::Key::StOpenBusy).to_owned());
            return Task::none();
        }
        // 落点由 `target_tab_for_open` 决定：当前页是空净未命名页才就地打开，
        // 否则一律新开一页。新页不会覆盖当前页的未保存内容，所以打开这条路
        // 不需要任何「放弃并打开」裁决（原确认流会清掉原页的 ● 却把内容留下）。
        // issue #8：单文件窗口只有一个页 ⇒ 打开即替换；脏页第一版直接拒绝
        // （落点函数返回下标、无法拒绝，故判据单独放在这里）。
        if !self.single_file_replace_allowed() {
            return Task::none();
        }
        let tab = self.target_tab_for_open();
        self.start_loading(path, tab)
    }

    pub(super) fn check_external_changes(&mut self) {
        if self.io_channel_busy() {
            return;
        }
        let mut queue: Vec<u64> = Vec::new();
        // P370（池 ⑥）：活动页那次静默重载改成**扫完之后**再发起。原先这一支在循环里
        // 就地 `start_loading(...)` 然后 `return`——排在活动页后面的页一个都没扫到，
        // 函数末尾那行队列入库也被跳过（`external_change` 整个停在上一拍的值上）。
        // 后果＝后台页的「文件被外部改动」提示要等活动页那次**异步**重载真落地才可能出；
        // 而那次重载被内存护栏拒绝、或加载失败（失败不重记比对戳＝下次还会命中）时，
        // 这条提示就永远出不来。
        let mut reload: Option<(usize, PathBuf)> = None;
        for (idx, tab) in self.tabs.iter().enumerate() {
            let Some(path) = tab.path.as_deref() else {
                continue;
            };
            let Some(recorded) = tab.file_stamp else {
                continue; // 从未记录（会话恢复占位等），无从比对
            };
            if !file_changed_externally(Some(recorded), file_stamp(path)) {
                continue;
            }
            if idx == self.active_tab && !tab.dirty {
                // P130：监视页——重载前捕获 tail 跟随判定与原视图
                if tab.monitor {
                    let ed = self.cur_handle.borrow();
                    let total_h = ed.visual_rows_total() as f32 * ed.line_height();
                    let max_scroll = (total_h - ed.viewport_h).max(0.0);
                    let follow = ed.scroll_top >= max_scroll - ed.line_height() * 1.5;
                    let pre_view = (ed.cursor.line, ed.cursor.col, ed.scroll_top, ed.scroll_left);
                    self.monitor_pending = Some((tab.id, follow, Some(pre_view)));
                }
                reload = Some((idx, path.to_path_buf()));
                // 这一页由静默重载接手，不进"等用户裁决"的队列
                continue;
            }
            queue.push(tab.id);
        }
        self.external_change = if queue.is_empty() { None } else { Some(queue) };
        if let Some((idx, path)) = reload {
            // 加载流由 subscription 依据 active_load 重建接管，返回的
            // Task 恒为 none——显式弃置（加载管线语义见 start_loading）
            let _ = self.start_loading(path, idx);
        }
    }

    /// P55：就地重命名提交——校验名称 → 磁盘改名 → 页路径/比对戳/
    /// 最近文件与光标记忆随路径迁移。失败保持输入态让用户改（状态栏
    /// 留原因）；busy/加载中拒绝提交（在途 Loaded 会用旧路径覆写页路径）。
    pub(super) fn commit_tab_rename(&mut self) -> Task<Message> {
        let Some(id) = self.renaming_tab else {
            return Task::none();
        };
        // P214：按 id 现地解析下标。曾把下标存着——输入框停留期间关掉前面
        // 任意一页，整条标签线左移，随后一次回车就把**另一个文件**改了名
        // （页路径、比对戳、最近文件与光标记忆全跟着迁移）。解析不到 = 该页
        // 已被关掉，输入态就地作废。
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            self.renaming_tab = None;
            self.rename_input.clear();
            return Task::none();
        };
        let Some(old) = self.tabs.get(idx).and_then(|t| t.path.clone()) else {
            // 页已关/未命名：输入态自然失效
            self.renaming_tab = None;
            self.rename_input.clear();
            return Task::none();
        };
        if self.io_channel_busy() {
            self.set_status(self.t(editpad_core::Key::StBusyRetry).to_owned());
            return Task::none();
        }
        let Some(target) = rename_target_path(&old, &self.rename_input) else {
            self.set_status_error(self.t(editpad_core::Key::StRenameInvalid).to_owned());
            return Task::none(); // 保持输入态
        };
        if target == old {
            // 名字没变：静默收摊
            self.renaming_tab = None;
            self.rename_input.clear();
            self.clear_status();
            return Task::none();
        }
        if target.exists() {
            self.set_status_error(format!(
                "{}{}",
                self.t(editpad_core::Key::StRenameExists),
                target.display()
            ));
            return Task::none(); // 保持输入态
        }
        match fs::rename(&old, &target) {
            Ok(()) => {
                if let Some(tab) = self.tabs.get_mut(idx) {
                    // P146：改路径前作废在途自动保存——曾以调度时刻的旧
                    // 路径落盘，新内容被写进旧文件
                    tab.invalidate_autosave();
                    tab.path = Some(target.clone());
                    // P133：解析基准随改名迁移
                    tab.editor
                        .borrow_mut()
                        .set_base_dir(target.parent().map(|p| p.to_path_buf()));
                    // P50：路径变了旧戳作废，按新路径重记
                    tab.file_stamp = file_stamp(&target);
                }
                // P20/P32：最近文件与光标记忆随路径迁移（旧路径条目失效）。
                // 2026-12-10：按路径身份键找旧条目——大小写/分隔符变体在列表里
                // 可能不是逐字相等的那一条（R-28）。
                let old_ident = editpad_core::lexical_path_key(&old);
                let new_key = target.display().to_string();
                let old_entry = self
                    .settings
                    .recent_files
                    .iter()
                    .find(|p| editpad_core::lexical_path_key(std::path::Path::new(p)) == old_ident)
                    .cloned();
                if let Some(old_entry) = old_entry {
                    if let Some(view) = self.settings.recent_views.remove(&old_entry) {
                        self.settings.recent_views.insert(new_key.clone(), view);
                    }
                    if let Some(pos) = self
                        .settings
                        .recent_files
                        .iter()
                        .position(|p| *p == old_entry)
                    {
                        self.settings.recent_files[pos] = new_key.clone();
                    }
                }
                let saved = self.persist_settings();
                // 会话清单里记的是旧路径，下一拍重写
                self.touch_manifest_stale();
                self.renaming_tab = None;
                self.rename_input.clear();
                if saved {
                    self.set_status(format!("{}{new_key}", self.t(editpad_core::Key::StRenamed)));
                }
            }
            Err(error) => {
                self.set_status_error(
                    self.t_suffix(editpad_core::Key::StRenameFailed, &error.to_string()),
                );
            }
        }
        Task::none()
    }

    pub(super) fn save_as_dialog(&mut self) -> Task<Message> {
        self.save_as_dialog_for(self.tab().id)
    }

    /// 指定页的另存为对话框（关闭确认条里的〔另存为并关闭〕也走这里）。
    /// 发起页 id 随任务带走：对话框开着期间用户完全可以切页。
    pub(super) fn save_as_dialog_for(&mut self, tab_id: u64) -> Task<Message> {
        if self.busy {
            return Task::none();
        }
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return Task::none();
        };
        self.enter_busy();
        let suggested = self.suggested_name_for(idx);
        Task::perform(
            async move {
                rfd::AsyncFileDialog::new()
                    .set_file_name(&suggested)
                    .save_file()
                    .await
            },
            move |handle| Message::SaveTargetChosen(tab_id, handle.map(|f| f.path().to_path_buf())),
        )
    }

    /// P402：文件菜单「全部保存」的入口。
    ///
    /// 只在**完全没有落盘在途**时启动（同一时刻只许一次写盘是既有不变量，
    /// `start_save` 的 busy 闸就是它）；发起那一刻把「置脏且已命名」的页按标签
    /// 顺序排进队列，未命名置脏页只计数（它们只能走另存为）。之后由
    /// [`Self::save_all_next`] 在每一页收口之后串行推进。
    fn save_all_start(&mut self) -> Task<Message> {
        if self.busy || self.active_load.is_some() {
            self.set_status(self.t(editpad_core::Key::StSaveAllBusy).to_owned());
            return Task::none();
        }
        if self.save_all.is_some() {
            // 兜底：批量在途却 busy=false（正常情况下不存在）——别叠第二份账
            return Task::none();
        }
        // 待载入页不参与批量保存（没有在内存里的正文）；单独计数并在汇总里点名，
        // 绝不把“跳过”报成“没有要保存的内容”或“已保存”。
        let deferred = self
            .tabs
            .iter()
            .filter(|t| t.dirty && t.is_deferred())
            .count();
        let unnamed = self
            .tabs
            .iter()
            .filter(|t| t.dirty && !t.is_deferred() && t.path.is_none())
            .count();
        let queue: Vec<u64> = self
            .tabs
            .iter()
            .filter(|t| t.dirty && !t.is_deferred() && t.path.is_some())
            .map(|t| t.id)
            .collect();
        if queue.is_empty() {
            if deferred > 0 {
                self.set_status_error(editpad_core::fmt_deferred_save_all_note(
                    self.lang(),
                    deferred,
                ));
                return Task::none();
            }
            let key = if unnamed > 0 {
                editpad_core::Key::StSaveAllUnnamedOnly
            } else {
                editpad_core::Key::StSaveAllNothing
            };
            self.set_status(self.t(key).to_owned());
            return Task::none();
        }
        let total = queue.len();
        let mut notes = Vec::new();
        if deferred > 0 {
            notes.push(editpad_core::fmt_deferred_save_all_note(
                self.lang(),
                deferred,
            ));
        }
        self.save_all = Some(SaveAllBatch {
            queue,
            total,
            done: 0,
            saved: 0,
            failed: 0,
            refused: 0,
            unnamed,
            errors: Vec::new(),
            notes,
        });
        self.save_all_next()
    }

    /// P402：发下一页。被拒（只读／磁盘已变）就记账后继续，直到队列空。
    ///
    /// 不用递归：拒绝是同步结果，循环足够；真正发出写盘的那一页立刻返回，
    /// 由它的 `Saved` 回报把控制权送回来（回报臂的每个出口都调本函数）。
    /// ⚠️ 别的落盘在途时**不弹出队头**就返回：否则一次忙碌会把整队页记成
    /// 「被拦下」而一页都不写。
    fn save_all_next(&mut self) -> Task<Message> {
        if self.save_all.is_none() || self.busy {
            return Task::none();
        }
        while let Some(&next_id) = self.save_all.as_ref().and_then(|b| b.queue.first()) {
            let (index, total) = match self.save_all.as_mut() {
                Some(batch) => {
                    batch.queue.remove(0);
                    batch.done += 1;
                    (batch.done, batch.total)
                }
                None => break,
            };
            // 串行批量里「开始下一页」就是进度：长批量不报进度等于没反应
            let progress = editpad_core::fmt_save_all_progress(self.lang(), index, total);
            self.set_status(progress);
            let Some(idx) = self.tabs.iter().position(|t| t.id == next_id) else {
                // 轮到之前就被关掉了：它这一笔已经没处落，跳过
                continue;
            };
            if !self.tabs[idx].dirty {
                // 轮到之前已经干净（例如撤销回基线）：不必再写一遍
                continue;
            }
            let (task, started) = self.save_page(idx, false);
            if started {
                return task;
            }
            // 只读锁／P63 外部改动守卫：记一笔，继续下一页
            if let Some(batch) = self.save_all.as_mut() {
                batch.refused += 1;
            }
        }
        self.save_all_finish();
        Task::none()
    }

    /// P402：把三档账目汇总成一句话收口（有失败时按错误色显示，并带上最近一条
    /// 失败原因——否则批量汇总会把用户最需要看的那句话盖掉）。
    fn save_all_finish(&mut self) {
        let Some(batch) = self.save_all.take() else {
            return;
        };
        let text = editpad_core::fmt_save_all(
            self.lang(),
            batch.saved,
            batch.failed,
            batch.refused,
            batch.unnamed,
            if batch.errors.is_empty() {
                None
            } else {
                Some(batch.errors.join(self.t(editpad_core::Key::ListSeparator)))
            }
            .as_deref(),
            &batch.notes,
        );
        if batch.failed > 0 {
            self.set_status_error(text);
        } else {
            self.set_status(text);
        }
    }

    /// 自家落盘成功之后的页内两步收口（`Saved`／`TabSaved` 共用这一份）：
    /// 状态栏编码标签与源编码事实对齐**本次实际写出的编码**（P67/P271/M1-E2）、
    /// 外部修改比对戳按
    /// 磁盘现状重记（P50）。两步都只描述「磁盘上现在是什么」，与本页此刻
    /// 是否仍置脏无关 ⇒ 版本守卫把页留下的那条路同样要走完。
    ///
    /// P345（孪生合并·回报侧）：此前只有 `Saved` 臂做这两步，关闭链那臂漏了
    /// ⇒ 〔保存并关闭〕落盘成功但期间又编辑过的页，下一次 Ctrl+S 被 P63
    /// 守卫拦下，把自家那次写盘报成「文件被外部修改」，还要用户去裁决一个
    /// 自己造成的冲突。返回改标前的旧标签，供调用方判转码知情权。
    pub(crate) fn settle_saved_page(
        &mut self,
        idx: usize,
        written: editpad_core::TextEncoding,
    ) -> (String, &'static str) {
        let target_label = written.label();
        let prev_label =
            std::mem::replace(&mut self.tabs[idx].encoding_label, target_label.to_owned());
        // 写成功之后磁盘上的编码就是下一次“未显式改码”应沿用的源事实，
        // 包含 UTF-16 字节序与 BOM 事实。
        self.tabs[idx].source_encoding = Some(written);
        if let Some(path) = self.tabs[idx].path.clone() {
            self.tabs[idx].file_stamp = file_stamp(&path);
        }
        (prev_label, target_label)
    }

    /// 把第 `idx` 页按**已归属的路径**落盘：目标与编码取本页现状，走
    /// [`Self::start_save`] 那唯一的次序（含 P63 外部改动守卫）。未命名页
    /// 没有归属路径 ⇒ 不启动（调用方改走另存为对话框）。
    ///
    /// S-4（孪生合并）：这条次序此前在 `save()` 与页签「保存并关闭」
    /// （`CloseTabSave`）各写一遍，第 146 轮（P172）实测到的后果是残缺那遍
    /// **恒按 UTF-8 静默转码、无写前备份、无 P63 守卫**——即用户的 GBK 文件
    /// 一次「保存并关闭」就被改码。当时逐条补齐，但两份实现仍然靠人记住同步；
    /// 现在两个入口共用本函数，将来给保存加任何一道守卫都只有一处可漏。
    ///
    /// 回报消息仍分两条且**刻意不合并**：`Saved` 要兑现 `pending_close`
    /// 关窗链，`TabSaved` 要兑现 `pending_close_tab` 逐页关闭链。
    /// `as_close_chain` = true 时由本函数在**真的启动写盘的那一刻**登记
    /// `pending_close_tab`——放在调用方登记会在三条拒绝出口上留下残值，
    /// 那枚残值能把之后无关的 `Saved` 抢成 `TabSaved`。
    pub(crate) fn save_page(&mut self, idx: usize, as_close_chain: bool) -> (Task<Message>, bool) {
        let Some(tab) = self.tabs.get(idx) else {
            return (Task::none(), false);
        };
        // 待载入页没有正文可写：任何保存入口都不许把它当空文档落盘。
        if tab.is_deferred() {
            self.set_status_error(self.t(editpad_core::Key::StDeferredCantSave).to_owned());
            return (Task::none(), false);
        }
        let Some(path) = tab.path.clone() else {
            return (Task::none(), false);
        };
        // M1/E2：目标 = 已归属的路径，编码 = 统一有效编码解析（显式偏好 >
        // 源编码事实 > 标签兜底 > UTF-8）
        let encoding = tab.effective_encoding();
        // issue #8：只读页不许写盘（Ctrl+S 与「保存并关闭」共用这一处闸）。
        // 判据必须按**本页**取：`read_only_blocks_write` 查的是活动页，而
        // `CloseTabSave(idx)` 的 idx 是从页 id 现地解析出来的（切页不清关页
        // 确认条），它可以指向后台页。另存为走 `save_page_as`，不受此闸影响。
        let read_only = tab.editor.borrow().read_only;
        if read_only {
            self.set_status(self.t(editpad_core::Key::StDocReadOnlyLocked).to_owned());
            return (Task::none(), false);
        }
        let expected = match tab.file_stamp {
            Some(stamp) => editpad_core::ExpectedStamp::Exact(stamp),
            None => match editpad_core::file_stamp(&path) {
                Some(stamp) => editpad_core::ExpectedStamp::Exact(stamp),
                None if !path.exists() => editpad_core::ExpectedStamp::Absent,
                None => editpad_core::ExpectedStamp::Unchecked,
            },
        };
        self.start_save(idx, &path, encoding, expected, true, as_close_chain)
    }

    /// 「另存为」那一条落盘次序（P349）：目标是对话框里**显式选定**的路径，
    /// 编码沿用统一有效解析（显式偏好 > 源编码事实 > 标签兜底 > UTF-8），
    /// 且不查 P63 外部改动守卫
    /// ——用户刚在对话框里点过这个目标，覆盖它是被授权的动作。
    ///
    /// 归属字段（`path`／`base_dir`／`untitled_num`／`save_encoding`）这里
    /// **一个字都不改**：它们在 `Saved` 的成功分支才提交（见
    /// [`crate::Editpad::pending_save_as`]）。旧实现在此当场改写 ⇒ 写盘失败
    /// 后这一页认领着一个磁盘上不存在的文件，还顺手抹掉了该页的编码偏好。
    pub(crate) fn save_page_as(&mut self, idx: usize, target: &Path) -> (Task<Message>, bool) {
        let Some(tab) = self.tabs.get(idx) else {
            return (Task::none(), false);
        };
        // 待载入页不能直接另存为（内容尚未载入）；先载入再保存。
        if tab.is_deferred() {
            self.set_status_error(self.t(editpad_core::Key::StDeferredCantSave).to_owned());
            return (Task::none(), false);
        }
        // 另存为同样沿用统一有效编码（显式偏好 > 源编码事实 > UTF-8）；
        // 成功后才把新路径的源事实改为实际写出的编码。
        let encoding = tab.effective_encoding();
        // 目标在用户确认对话框时可能已经变了；按此刻的磁盘状态作为预期，
        // 写盘线程在 rename 前仍会复核，期间的外部改动不会被覆盖。
        let expected = match editpad_core::file_stamp(target) {
            Some(stamp) => editpad_core::ExpectedStamp::Exact(stamp),
            None if !target.exists() => editpad_core::ExpectedStamp::Absent,
            None => editpad_core::ExpectedStamp::Unchecked,
        };
        self.start_save(idx, target, encoding, expected, false, false)
    }

    /// 落盘次序的唯一实现：busy → [P63 外部改动守卫] → `enter_busy` →
    /// 写前备份 → 按编码偏好 + 作废在途自动保存 → `Task::perform`。
    /// 返回 `(任务, 是否真的启动了写盘)`。`check_external` = false 时跳过
    /// P63 守卫（供「另存为」用）；`as_close_chain` = true 时在**真的启动写盘
    /// 的那一刻**登记 `pending_close_tab`。
    fn start_save(
        &mut self,
        idx: usize,
        path: &Path,
        encoding: editpad_core::TextEncoding,
        expected: editpad_core::ExpectedStamp,
        check_external: bool,
        as_close_chain: bool,
    ) -> (Task<Message>, bool) {
        let Some(tab) = self.tabs.get(idx) else {
            return (Task::none(), false);
        };
        if self.busy {
            return (Task::none(), false);
        }
        // P63 外部修改守卫：磁盘现状 ≠ 记录戳 → 不落盘。场景是页置脏且
        // 应用持续聚焦期间文件被外部改动（无焦点切换事件，P50 巡检不触
        // 发），此时 Ctrl+S 会无声覆盖。拦截后把裁决交给 P52 提示条：
        // 〔忽略〕按磁盘现状重记戳，再按一次 Ctrl+S = 两步的有意覆盖；
        // 〔重新加载〕放弃本地改动。干净页同样适用（写 = 无差别覆盖）。
        let tab_id = tab.id;
        if check_external {
            if let Some(recorded) = tab.file_stamp {
                if file_changed_externally(Some(recorded), file_stamp(path)) {
                    let queue = self.external_change.get_or_insert_with(Vec::new);
                    // P220：入队用页 id（下标会在条子停留期间左移）
                    if !queue.contains(&tab_id) {
                        queue.push(tab_id);
                    }
                    self.set_status(self.t(editpad_core::Key::StExternalPaused).to_owned());
                    return (Task::none(), false);
                }
            }
        }
        self.enter_busy();
        // 每次手动保存只有一个在途任务；先作废上一轮可能残留的历史错误投递槽。
        self.pending_history_error = None;
        // 第 64 轮 ⑭：写前备份磁盘旧版（同步执行——显式保存本就用户等待
        // 语义，≤64MB 复制为一次性毫秒级开销）。提示暂存到落盘完成后
        // 补显：异步 Saved 分支会重写状态栏，先写必被覆盖/抹掉
        if let Some(note) = crate::perform_backup_before_overwrite(path, &self.settings.backup_mode)
        {
            // P155：备份说明是语言无关的结果类型，展示时按当前语言取文
            let lang = self.lang();
            self.pending_backup_notice = Some(note.text(lang));
        }
        // 本地文件历史：与备份设置无关；独立窗口或关闭记录时不捕获。
        // 捕获在后台写盘任务的最前面做，主线程只持有一个错误投递槽。
        let history_store = self.file_history_capture_store();
        let history_slot = history_store.as_ref().map(|_| {
            let slot = Arc::new(std::sync::Mutex::new(None::<String>));
            self.pending_history_error = Some(slot.clone());
            slot
        });
        // M1/E2：编码已由调用方经唯一有效解析定下；记在页上让回报按
        // 实际落盘编码收口（含 SaveAs 成功后的新源事实）。
        self.tabs[idx].pending_save_encoding = Some(encoding);
        // P146：手动保存接管本页写盘——先作废在途自动保存（双写者并发
        // 曾可交错写同一目标；且自动保存回报晚于手动保存落地会搅乱账目）
        self.tabs[idx].invalidate_autosave();
        // P19 行动项 3：rope 结构共享克隆（O(1)），分块原子写盘，
        // 不再经 to_text() 产生全文 String（50MB 场景省 ~50MB 峰值）
        let doc = self.tabs[idx].editor.borrow().doc.clone();
        // P18 版本守卫：记录本次落盘对应的内容版本
        let version = self.tabs[idx].version;
        let close_chain = as_close_chain;
        let save_as = !check_external;
        if as_close_chain {
            self.pending_close_tab = Some(tab_id);
        }
        let path = path.to_path_buf();
        // P377（池 ⑩）：语言随任务带走——失败文案在后台线程成形，那里拿不到设置。
        // 改前这里 `e.to_string()` 取的是 `CoreError::Display`（恒中文），英文界面的
        // 「保存失败：」后面跟着一句中文。
        let lang = self.lang();
        let history_path = path.clone();
        let task = Task::perform(
            drive_manual_save(
                path,
                doc,
                encoding,
                expected,
                lang,
                history_store,
                history_slot,
                history_path,
            ),
            move |(result, conflict)| {
                if conflict {
                    if close_chain {
                        Message::TabSaveConflict(tab_id)
                    } else if save_as {
                        Message::SaveAsConflict(tab_id)
                    } else {
                        Message::SaveConflict(tab_id)
                    }
                } else if close_chain {
                    // TabSaved 只关心成/败（关链不提示转码结果）
                    Message::TabSaved(tab_id, version, result.map(|_| ()))
                } else {
                    Message::Saved(tab_id, version, result)
                }
            },
        );
        (task, true)
    }

    pub(super) fn save(&mut self) -> Task<Message> {
        // S-4：落盘次序收在 `save_page` 一处，本函数只剩「活动页 + 关窗标记」。
        // 落盘未启动 = 「保存并关闭」链无法推进。关窗标记必须在**每一个**
        // 拒绝出口作废（收在本函数一处，不靠调用方各自补条件）：留着它，用户
        // 随后任意一次成功的 Ctrl+S 都会走到 Saved 分支把窗口突然关掉。
        let (task, started) = self.save_page(self.active_tab, false);
        if !started {
            self.pending_close = false;
        }
        task
    }

    /// 单个标签页的自动保存是否就绪：已命名、有未存改动、
    /// 无在途 IO、不与手动保存互斥、本页没有挂起任务。
    pub(crate) fn tab_autosave_ready(&self, idx: usize) -> bool {
        // 待载入页没有在内存里的正文：自动保存若把它当成普通脏页写盘，
        // 会用空文档覆盖源文件——必须先排除。
        if self.tabs[idx].is_deferred() {
            return false;
        }
        self.settings.autosave_enabled
            && self.tabs[idx].dirty
            && self.tabs[idx].path.is_some()
            && self.active_load.is_none()
            && !self.busy
            && !self.tabs[idx].autosave_inflight
            // issue #8：只读页不是「晚点再写」而是「这次不许写」。只堵 Ctrl+S
            // 不够——编辑后 2 秒防抖窗内按 Ctrl+R 上锁，那次写盘照样会落
            // （`update/find.rs` 的同族注释早就把这条列为已知危险）。
            && !self.tabs[idx].editor.borrow().read_only
    }

    /// 编辑后调用：遍历全部标签页，把所有就绪页各排一个「睡满防抖窗 →
    /// 落盘 → 回报版本」的专用任务（P5/P10 同构的 OS 线程桥接）。
    ///
    /// 至多每页一个挂起（autosave_inflight 去重）；任务醒来落盘的是
    /// **调度时刻**的快照——若期间又有编辑，版本守卫会保持置脏，
    /// 本次编辑结束后由新任务覆盖最新内容（最终一致）。
    pub(super) fn maybe_schedule_autosave(&mut self) -> Task<Message> {
        if !self.settings.autosave_enabled || self.io_channel_busy() {
            return Task::none();
        }
        let mut tasks = Vec::new();
        for idx in 0..self.tabs.len() {
            if !self.tab_autosave_ready(idx) {
                continue;
            }
            let Some(path) = self.tabs[idx].path.clone() else {
                continue;
            };
            let doc = self.tabs[idx].editor.borrow().doc.clone();
            let version = self.tabs[idx].version;
            // 落盘配置随任务快照下发：保存编码、外部修改比对戳、防抖窗
            // （后台线程无 &Settings/&Tab 可用）。**不含备份模式**——自动保存
            // 不做写前备份，见 `autosave::write_to_disk`
            //
            // M1/E2：自动保存与手动保存共用同一份有效编码解析（显式偏好 >
            // 源编码事实 > 标签兜底 > UTF-8）；UTF-16LE/BE 已是可写目标，
            // 不再跳过整页。
            let enc = crate::autosave::autosave_encoding(&self.tabs[idx]);
            let task = AutosaveTask {
                encoding: enc,
                expected_stamp: self.tabs[idx].file_stamp,
                delay: std::time::Duration::from_secs(u64::from(self.settings.autosave_delay_secs)),
                lang: self.lang(),
            };
            self.tabs[idx].autosave_inflight = true;
            // P146：带走发起页 id 与调度时刻的代次——回报按 id 归页；
            // 醒来代次不符即作废（见 drive_autosave_once）
            let tab_id = self.tabs[idx].id;
            let gen = self.tabs[idx].autosave_gen.clone();
            let my_gen = gen.load(std::sync::atomic::Ordering::Relaxed);
            self.tabs[idx].autosave_inflight_gen = Some(my_gen);
            tasks.push(Task::perform(
                async move {
                    drive_autosave_once(tab_id, path, doc, version, gen, my_gen, task).await
                },
                |message| message,
            ));
        }
        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }

    pub(super) fn record_recent(&mut self, path: &Path) {
        self.settings.push_recent(path);
        self.persist_settings();
    }

    /// P32：把指定页的当前光标/滚动写进最近文件记忆（未命名页无路径跳过），
    /// 任一页有实际变化才落盘一次 config.toml。
    pub(crate) fn remember_tab_views(&mut self, indices: &[usize]) {
        let mut changed = false;
        for &idx in indices {
            // 待载入页的编辑器是空的：记住它会把最近文件的光标记忆清零。
            if self.tabs.get(idx).is_none_or(|t| t.is_deferred()) {
                continue;
            }
            let Some(path) = self.path_of_tab(idx) else {
                continue;
            };
            let ed = self.tabs[idx].editor.borrow();
            let view = editpad_core::RecentView {
                line: ed.cursor.line,
                col: ed.cursor.col,
                scroll_top: ed.scroll_top,
            };
            drop(ed);
            changed |= self.settings.set_recent_view(&path, view);
        }
        if changed {
            self.persist_settings();
        }
    }
}

/// 手动保存的后台工作体（与 `start_save` 分离，便于直接验证历史捕获/回滚）。
/// 先捕获旧版到文件历史，再按预期戳写盘；历史问题只写入投递槽，绝不让保存
/// 失败；保存失败（含外部改动冲突）时尽力撤回刚捕获的版本。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn drive_manual_save(
    path: PathBuf,
    doc: editpad_core::Document,
    encoding: editpad_core::TextEncoding,
    expected: editpad_core::ExpectedStamp,
    lang: editpad_core::Lang,
    history_store: Option<editpad_core::file_history::FileHistoryStore>,
    history_slot: Option<std::sync::Arc<std::sync::Mutex<Option<String>>>>,
    history_path: PathBuf,
) -> (Result<editpad_core::EncodeNotice, String>, bool) {
    let rollback = match history_store {
        Some(store) => {
            let (captured, err) = crate::file_history::capture_before_write(&store, &history_path);
            if let Some(err) = err {
                if let Some(slot) = history_slot {
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(err);
                    }
                }
            }
            captured
        }
        None => None,
    };
    let (saved, conflict): (Result<editpad_core::EncodeNotice, String>, bool) =
        match editpad_core::save_document_with_encoding_checked(&path, &doc, encoding, expected) {
            Ok(notice) => (Ok(notice), false),
            Err(editpad_core::CoreError::ChangedOnDisk { .. }) => (Err(String::new()), true),
            Err(error) => (Err(error.message(lang)), false),
        };
    if saved.is_err() {
        if let Some(captured) = rollback {
            captured.rollback();
        }
    }
    (saved, conflict)
}
