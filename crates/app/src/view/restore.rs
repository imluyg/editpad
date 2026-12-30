//! 会话恢复：启动恢复、清单解析、逐页装载与占位页收尾、崩溃恢复确认。
//!
//! （P158 自 view.rs 拆出，纯移动零行为变更。）

use super::*;

/// 从快照恢复成功（未降级）后，把恢复出的文档登记为该页的已提交影子与账目：
/// 下次编辑即可走增量段；没有 base 的（旧清单/节流页）没有可复用的提交态。
/// 恢复页的 `version` 从 0 起算，账目版本随它对齐，一拍内不会误入选。
fn adopt_restored_snapshot(
    tab: &mut Tab,
    meta: &editpad_core::snapshot::SessionTab,
    shadow: &editpad_core::Document,
) {
    let Some(base) = meta.file.clone() else {
        return;
    };
    tab.heartbeat_snap = Some((tab.version, base));
    tab.snapshot_journal = meta.journal.clone();
    tab.snapshot_shadow = Some(shadow.clone());
}

impl Editpad {
    /// 启动时会话恢复入口：开关任一关闭 = 空白启动（存量会话清场，
    /// 「只关开关不清数据等于没关」沿用 P20 先例）；清单缺失/损坏/空页
    /// = 无会话；clean_exit=false（上次异常退出，P31 心跳的中间态即此
    /// 形态）= 弹一次性恢复提示等用户裁决；否则静默全量还原。
    pub(crate) fn boot_restore(&mut self) -> Task<Message> {
        if !session_restore_allowed(
            self.settings.enable_snapshots,
            self.settings.remember_session,
        ) {
            // enable_snapshots=false 的清场已在 new() 做过；这里补上
            // remember_session=false 的清场。issue #8：清场也走 `session_dir()`——
            // Secondary 拿到 None，不会替 Primary 清会话。
            if !self.settings.remember_session {
                if let Some(dir) = self.session_dir() {
                    editpad_core::snapshot::clear_session(&dir);
                }
            }
            return Task::none();
        }
        match self.session_dir() {
            Some(dir) => self.restore_from_dir(&dir),
            None => Task::none(),
        }
    }

    /// 带命令行文件启动时的旧会话入口：不替换刚打开的文件，只把仍有未保存
    /// 内容的旧会话挂成待恢复提示；用户点“追加恢复”后才并入当前标签页。
    ///
    /// 必须在 `boot_cli_kickoff` 之前调用：提示挂起后心跳与快照直退都会冻结，
    /// 旧清单和页文件不会被随后启动的会话提交覆盖。只有 Primary 且快照开关
    /// 都开启时才读取，Secondary 绝不碰 Primary 的快照。
    pub(crate) fn offer_pending_session_on_cli_start(&mut self) {
        if !self.launch.restores_session()
            || !session_restore_allowed(
                self.settings.enable_snapshots,
                self.settings.remember_session,
            )
        {
            return;
        }
        let Some(dir) = self.session_dir() else {
            return;
        };
        let manifest = match editpad_core::snapshot::read_manifest_checked(&dir) {
            editpad_core::snapshot::ManifestRead::Good(manifest) => manifest,
            editpad_core::snapshot::ManifestRead::Absent => return,
            editpad_core::snapshot::ManifestRead::Broken { raw, .. } => {
                // 与无参数启动同口径：坏清单先留档，不能随心跳静默覆盖。
                let kept = editpad_core::snapshot::preserve_broken_manifest(&dir, &raw);
                crate::diagnostics::log(crate::diagnostics::Event::SessionManifestBroken {
                    had_raw: !raw.is_empty(),
                    archived: kept.is_some(),
                });
                let hint = match kept {
                    Some(path) => path.display().to_string(),
                    None => dir.display().to_string(),
                };
                self.set_status_error(editpad_core::fmt_suffix(
                    self.lang(),
                    editpad_core::Key::StSessionManifestBroken,
                    &hint,
                ));
                return;
            }
        };
        if manifest.tabs.is_empty() {
            return;
        }
        // 正常退出但仍有置脏页的快照也要提供入口：只恢复干净的旧标签列表
        // 对刚打开的文件没有价值，反而会制造重复页，因此不打扰。
        let has_unsaved = !manifest.clean_exit || manifest.tabs.iter().any(|tab| tab.dirty);
        if !has_unsaved {
            return;
        }
        self.recover_prompt = Some(manifest);
        self.recover_prompt_hidden = false;
        self.recover_overwrite_ok = false;
        self.recover_append_only = true;
    }

    /// 从注入的快照目录执行恢复决策。生产路径经 [`Self::boot_restore`]；
    /// 测试注入项目内目录，避免触碰真实 %APPDATA%（同 P29 先例）。
    pub(crate) fn restore_from_dir(&mut self, dir: &Path) -> Task<Message> {
        // P348（池 ⑪）：**坏清单不再等于「没有会话」**。旧形状是一条早退把两种
        // 情形并成静默空白启动，而坏清单那种情况下崩前未保存的页文件还躺在
        // 目录里，唯一能对上「哪一页是哪个文件」的线索就是这份读不出的清单
        // 本身——下一次会话提交会覆写它。⇒ 先留档，再把留档路径告诉用户。
        // 留档用复制而非改名：`session.toml` 归写侧管，读侧不动它的存在性。
        let manifest = match editpad_core::snapshot::read_manifest_checked(dir) {
            editpad_core::snapshot::ManifestRead::Good(manifest) => manifest,
            editpad_core::snapshot::ManifestRead::Absent => {
                return Task::none(); // 没有会话 = 正常空白启动，不打扰用户
            }
            editpad_core::snapshot::ManifestRead::Broken { raw, .. } => {
                let kept = editpad_core::snapshot::preserve_broken_manifest(dir, &raw);
                crate::diagnostics::log(crate::diagnostics::Event::SessionManifestBroken {
                    had_raw: !raw.is_empty(),
                    archived: kept.is_some(),
                });
                // 连原文都没读到（读文件本身就失败）时，能给的最后一线索是目录
                let hint = match kept {
                    Some(path) => path.display().to_string(),
                    None => dir.display().to_string(),
                };
                self.set_status_error(editpad_core::fmt_suffix(
                    self.lang(),
                    editpad_core::Key::StSessionManifestBroken,
                    &hint,
                ));
                return Task::none();
            }
        };
        if manifest.tabs.is_empty() {
            return Task::none();
        }
        if !manifest.clean_exit {
            // 孤儿检测 = 崩溃恢复入口（§3 P30 第 2 条）：弹一次性提示，
            // 数据原封留在磁盘，等用户选择恢复或丢弃
            self.recover_prompt = Some(manifest);
            self.recover_prompt_hidden = false;
            self.recover_overwrite_ok = false;
            self.recover_append_only = false;
            return Task::none();
        }
        self.restore_from_manifest(dir, &manifest)
    }

    /// 按清单重建标签页（P30 主路径）：
    /// * 未命名页与置脏命名页从快照**同步**还原内容——v1 一律信快照
    ///   （§3 P30 第 3 条，主流编辑器「所见即所得」），不从磁盘重载覆盖；
    /// * 干净命名页建占位页排队，逐个经既有加载管线回填（失败跳过不阻断）；
    /// * 未命名编号延续单调性；激活页最后切换；
    /// * 内存护栏在规划期整体截断（先保激活页）。
    pub(crate) fn restore_from_manifest(
        &mut self,
        dir: &Path,
        manifest: &editpad_core::snapshot::SessionManifest,
    ) -> Task<Message> {
        self.restore_from_manifest_mode(dir, manifest, false)
    }

    /// 追加恢复：保留当前所有标签页，把旧会话的页追加到末尾。用于带文件
    /// 参数启动时用户选择“追加恢复”；队列下标整体后移当前页数。
    pub(crate) fn restore_from_manifest_append(
        &mut self,
        dir: &Path,
        manifest: &editpad_core::snapshot::SessionManifest,
    ) -> Task<Message> {
        self.restore_from_manifest_mode(dir, manifest, true)
    }

    fn restore_from_manifest_mode(
        &mut self,
        dir: &Path,
        manifest: &editpad_core::snapshot::SessionManifest,
        append: bool,
    ) -> Task<Message> {
        let (kept, dropped) = plan_restore_order(manifest, dir, MULTI_TAB_MEM_CAP_BYTES);
        if append {
            self.restore_dropped += dropped;
        } else {
            self.restore_dropped = dropped;
            self.restore_failed = 0;
            self.restore_degraded = 0;
        }

        let mut tabs: Vec<Tab> = Vec::with_capacity(kept.len());
        let mut queue: Vec<RestoreLoad> = Vec::new();
        let base_offset = if append { self.tabs.len() } else { 0 };
        let mut next_untitled = if append {
            self.untitled_next.max(manifest.next_untitled).max(2)
        } else {
            2u64
        };
        if append {
            if let Some(max_used) = self.tabs.iter().filter_map(|t| t.untitled_num).max() {
                next_untitled = next_untitled.max(max_used.saturating_add(1));
            }
        }
        let mut used_untitled: std::collections::HashSet<u64> = if append {
            self.tabs.iter().filter_map(|t| t.untitled_num).collect()
        } else {
            std::collections::HashSet::new()
        };

        for &i in &kept {
            let meta = &manifest.tabs[i];
            // 旧会话里干净的已命名页若已经在当前窗口打开，重复追加只会
            // 制造同名标签；脏页（哪怕同名）必须保留，否则会丢未存内容。
            if append
                && meta.file.is_none()
                && !meta.dirty
                && meta.path.as_deref().is_some_and(|p| {
                    self.tabs
                        .iter()
                        .any(|t| t.path.as_deref() == Some(Path::new(p)))
                })
            {
                continue;
            }
            let mut tab = self.fresh_tab();
            // P134：每页显示覆盖随会话恢复（C7）——fresh_tab 落的是全局
            // 有效值，此处按清单覆盖并回填编辑器（三个分支共用同一占位
            // 页编辑器；Loaded 路径不触碰换行/字号，无需再补发）
            tab.wrap_override = meta.wrap_override;
            tab.font_size_override = meta.font_size_override;
            // ⚠️ 编码相关的两个字段**不在这里**回填：`restore_placeholder_ready`
            // 拿 `encoding_label.is_empty()` 当"这一格还是没被填过的占位页"的旁证
            // 之一，在此统一写标签会把排队装载链卡住（实测连红两条既有恢复用例）。
            // 只在内容来自快照的那条分支里回填，见下方 `(Some(path), Some(_))`。
            {
                let mut ed = tab.editor.borrow_mut();
                ed.set_word_wrap(tab.wrap_override.unwrap_or(self.settings.word_wrap));
                ed.set_font_size(editor::normalize_font_size(
                    tab.font_size_override.unwrap_or(self.settings.font_size),
                ));
            }
            match (&meta.path, meta.file.as_deref()) {
                // ---- 未命名页：内容只可能来自快照 ----
                (None, _) => {
                    tab.untitled_num = meta.untitled_num;
                    if let Some(n) = meta.untitled_num {
                        next_untitled = next_untitled.max(n.saturating_add(1));
                    }
                    if meta.dirty {
                        let report = editpad_core::snapshot::read_page_report(dir, meta);
                        match report.document {
                            Some(doc) => {
                                let shadow = doc.clone();
                                {
                                    let mut ed = tab.editor.borrow_mut();
                                    ed.reset_document(doc);
                                    // P38：快照内容不是磁盘内容，不得当落盘
                                    // 基线——否则撤销回快照态会错误清脏，
                                    // 未存改动在零询问退出后静默丢失
                                    ed.clear_saved_baseline();
                                    ed.restore_view(
                                        meta.cursor_line,
                                        meta.cursor_col,
                                        meta.scroll_top,
                                        meta.scroll_left,
                                    );
                                    // 内容嗅探让未命名草稿同样享受配色。
                                    // 这里刻意用不带手动表的 `resolve_language`（不是漏改）：
                                    // 档3b 的表按路径取键，未命名页没有键可查，
                                    // 换成 `resolve_language_with` 结果恒等。
                                    let sample = head_sample(&ed.doc);
                                    ed.set_language_by_name(
                                        editpad_core::resolve_language(None, &sample).as_deref(),
                                    );
                                }
                                tab.dirty = true;
                                // 卡 3：段缺失/损坏时仍恢复有效前缀，但只算降级；
                                // 降级页的旧 base/journal 不再可信，账目留空等下一拍整页重写。
                                if report.degraded {
                                    self.restore_degraded += 1;
                                } else {
                                    adopt_restored_snapshot(&mut tab, meta, &shadow);
                                }
                            }
                            None => {
                                // 快照缺失/损坏：内容已不可得——留空页继续，
                                // 计入失败汇总（单页失败不阻断，§3 P30 第 6 条）
                                self.restore_failed += 1;
                            }
                        }
                    }
                }
                // ---- 置脏命名页：信快照（所见即所得） ----
                (Some(path), Some(_)) => {
                    let report = editpad_core::snapshot::read_page_report(dir, meta);
                    match report.document {
                        Some(doc) => {
                            let shadow = doc.clone();
                            {
                                let mut ed = tab.editor.borrow_mut();
                                ed.reset_document(doc);
                                // P38：同未命名页——快照 ≠ 磁盘，基线保守置空，
                                // 撤销回快照态不得清脏（磁盘还是旧内容）
                                ed.clear_saved_baseline();
                                ed.restore_view(
                                    meta.cursor_line,
                                    meta.cursor_col,
                                    meta.scroll_top,
                                    meta.scroll_left,
                                );
                                let sample = head_sample(&ed.doc);
                                ed.set_language_by_name(
                                    editpad_core::resolve_language_with(
                                        &self.settings.syntax_overrides,
                                        Some(Path::new(path)),
                                        &sample,
                                    )
                                    .as_deref(),
                                );
                            }
                            tab.path = Some(PathBuf::from(path));
                            // P260：编码标签按清单回填。改前这里写死
                            // `tab.encoding_label = "UTF-8"`——那个字符串说的是"快照在
                            // 内存里怎么表示"，而 app 的转码知情判据要的是"磁盘上那份
                            // 文件是什么编码"（`main.rs::transcode_notice`：原编码为空
                            // **或**与目标相同 ⇒ 不提示）。于是 GBK 文件崩一次再保存时
                            // "原编码 == 目标编码"恒成立 ⇒ 那句「知情权随下次保存归一」
                            // 结构性放不出来，文件被无声转码且没有回退路径。
                            // 旧清单没有这个字段 ⇒ 兜回改前的 `"UTF-8"`，不给恢复链引入
                            // 新的可见变化（状态栏编码位不会突然变空）。
                            tab.encoding_label = meta
                                .encoding_label
                                .clone()
                                .unwrap_or_else(|| "UTF-8".to_owned());
                            // M1/E2：从清单里的编码标签重建源编码 + BOM 事实
                            // （自动可打开的全部编码——含 UTF-8(BOM) 与带 BOM 的
                            // UTF-16——都能由标签完整反查；无 BOM UTF-16 是 E3
                            // 强制重开才引入的来源，届时再单独入清单字段）。
                            tab.source_encoding =
                                editpad_core::TextEncoding::from_label(&tab.encoding_label);
                            // 用户显式选过的保存目标编码一并存活：恢复后直接按原编码
                            // 存回去，连"提示他要转码"都不需要（什么都没转）。
                            tab.save_encoding = meta
                                .save_encoding
                                .as_deref()
                                .and_then(editpad_core::SaveEncoding::from_label);
                            // P444：磁盘比对戳带回恢复链。清单里有就照清单里那份记
                            // ——那正是「我们这份未保存改动落在哪一版磁盘内容之上」，
                            // 于是崩期间文件被第三方改过时，本会话第一次写盘（显式保存
                            // 或自动保存）都会被既有守卫拦下、送进 P52 提示条交裁决；
                            // 清单没有（旧清单、纪元前的 mtime）则退化成按恢复时刻的
                            // 现盘戳记，此后直到文件再次被改动都不提示，但仍比改前的
                            // 「不记＝永不拦」前进一格。
                            // ⚠️ 只能写在快照命中的这一支：排队走加载管线的那两支由
                            // Loaded 归页时重记戳（update/file.rs），而
                            // `restore_placeholder_ready` 的占位判据不含本戳。
                            tab.file_stamp = meta
                                .disk_stamp
                                .and_then(editpad_core::snapshot::disk_stamp_from_record)
                                .or_else(|| crate::file_stamp(Path::new(path)));
                            tab.dirty = true;
                            if report.degraded {
                                self.restore_degraded += 1;
                            } else {
                                adopt_restored_snapshot(&mut tab, meta, &shadow);
                            }
                        }
                        None => {
                            // 快照读不出（半截写盘等）：退化为按干净命名页
                            // 从磁盘加载——内容退回上次保存态的现实兜底，
                            // 但未存改动确实丢了，计入失败汇总如实告知
                            self.restore_failed += 1;
                            queue.push(RestoreLoad {
                                path: PathBuf::from(path),
                                tab: base_offset + tabs.len(),
                                cursor_line: meta.cursor_line,
                                cursor_col: meta.cursor_col,
                                scroll_top: meta.scroll_top,
                                scroll_left: meta.scroll_left,
                            });
                        }
                    }
                }
                // ---- 干净命名页：占位 + 排队走既有加载管线 ----
                (Some(path), None) => {
                    if meta.dirty {
                        // P31 超限节流页（置脏但心跳从未落其内容）：
                        // 退回磁盘上次保存态，未存改动不可得——如实入汇总
                        self.restore_failed += 1;
                    }
                    queue.push(RestoreLoad {
                        path: PathBuf::from(path),
                        tab: base_offset + tabs.len(),
                        cursor_line: meta.cursor_line,
                        cursor_col: meta.cursor_col,
                        scroll_top: meta.scroll_top,
                        scroll_left: meta.scroll_left,
                    });
                }
            }
            if append && tab.path.is_none() {
                // 当前窗口可能已经占用同名未命名序号；旧会话里的号在不冲突时
                // 保留，冲突时另取一个未占用号，内容与光标都不受影响。
                let desired = tab.untitled_num;
                let number = match desired {
                    Some(n) if !used_untitled.contains(&n) => n,
                    _ => {
                        let mut n = next_untitled.max(1);
                        while used_untitled.contains(&n) {
                            n += 1;
                        }
                        n
                    }
                };
                tab.untitled_num = Some(number);
                used_untitled.insert(number);
                next_untitled = next_untitled.max(number.saturating_add(1));
            }
            tabs.push(tab);
        }

        if append {
            let old_active = self.active_tab;
            self.tabs.extend(tabs);
            // 现有不变量保证 tabs 非空；这里仍兜底，避免异常状态越界。
            if self.tabs.is_empty() {
                let tab = self.fresh_tab();
                self.tabs.push(tab);
            }
            // 不抢走用户当前打开的文件：追加的恢复页留在后面，活动页保持。
            self.active_tab = old_active.min(self.tabs.len() - 1);
        } else {
            self.tabs = tabs;
            // P147：全部页超内存护栏被规划放弃时 `kept` 为空——必须补一个
            // 空页保持「tabs 恒非空」不变式，否则下方 tabs[active_tab] 直接
            // 越界（启动即崩，需手删快照目录才能恢复；触发场景：退出快照无
            // 单页上限，文档编辑超 256MB 后正常退出，或干净页被外部增大）
            if self.tabs.is_empty() {
                let tab = self.fresh_tab();
                self.tabs.push(tab);
            }
            // 激活页最后还原，而且**按保留集里的新位置**解析。内存护栏可以把激活页
            // **之前**的页整页弃掉（`plan_restore_order`＝先装激活页、其余按下标升序，
            // 最后再把 `kept` 排序 ⇒ 落地顺序是清单下标的**子集**，不是同一串下标）。
            // 改前这一句拿清单原始下标直接 `.min(len-1)`：第 0 页被弃而激活页本是第 1 页时，
            // `active_tab` 指到清单第 2 页那份文档——选中的标签、标题栏与 `cur_handle`
            // 一起错位，用户第一下键入落进他没选过的那一页（第 366 轮那条「判据只写在
            // 汇点、没写在源头」的同族：`tabs` 已经换了一套坐标，当前页却还在问旧坐标）。
            // 清单的 `active` 越界、或激活页**自己**超护栏被弃 ⇒ `position` 给不出落点，
            // 一律落回第一页（改前那种情形指到**最后一页**＝随机指向某页）。
            self.active_tab = kept.iter().position(|&i| i == manifest.active).unwrap_or(0);
        }
        self.cur_handle = self.tabs[self.active_tab].editor.clone();
        // 编号计数取「清单值」与「实际用号+1」的较大者
        next_untitled = next_untitled.max(manifest.next_untitled);
        self.untitled_next = next_untitled;

        if append {
            self.restore_queue.extend(queue);
            // 旧清单不能再当当前会话的提交基线；尽快写出包含两边页面的新清单。
            self.touch_manifest_stale();
        } else {
            self.restore_queue = queue;
        }
        self.begin_restore_load()
    }

    /// 尚未落地的恢复页数 = 队列里排着的 + 已登记为在途的那一个。
    /// S-3：这原先是个手写计数器（`restore_pending`），一增一减地另记一份账，
    /// 生产代码零读者、只有测试在断言它。改成从队列与在途任务派生之后，
    /// 「计数器与队列不同步」这类账目漂移就没有载体了。
    /// 在途的那个用 `restore_views` 判定（只有恢复链的加载任务在里面）。
    /// M11 起它有了**生产读者**：`shift_restore_queue_after_removal` 用它判断
    /// "恢复链是否真到头了"（队列可能被关页的 retain 抽空，而不是被结算排空），
    /// 归零那一刻才交付汇总。S-3 那次把它改成派生量的理由同样支持这件事——
    /// 拿派生量当判据，就不会出现"计数器与队列不同步"那类漏口。
    pub(crate) fn restore_outstanding(&self) -> usize {
        let inflight = self
            .active_load
            .as_ref()
            .is_some_and(|job| self.restore_views.contains_key(&job.id));
        self.restore_queue.len() + usize::from(inflight)
    }

    /// 恢复链：载入队列中的下一个命名页（队列空则收尾出汇总）。
    /// 与用户打开的区别：绝不切焦点、不做逐次内存守卫（规划期已整体
    /// 截断）、登记待还原视图供 Loaded 回填光标滚动。
    pub(crate) fn begin_restore_load(&mut self) -> Task<Message> {
        // 队列语义必须 FIFO（remove(0) 而非 pop()）：加载顺序 = 清单下标
        // 顺序，占位页与排队项的下标对应关系才不会错位（LIFO 会让
        // 「失败移除」作用在错误的页上——回归测试现场抓过）
        if self.restore_queue.is_empty() {
            self.finish_restore_summary();
            return Task::none();
        }
        let entry = self.restore_queue.remove(0);
        if self.io_channel_busy() {
            // 载入通道被占用（理论不可达：恢复链独占调度）：塞回队首等下轮
            self.restore_queue.insert(0, entry);
            return Task::none();
        }
        let id = self.register_load_job(entry.path, entry.tab, false);
        self.restore_views.insert(
            id,
            (
                entry.cursor_line,
                entry.cursor_col,
                entry.scroll_top,
                entry.scroll_left,
            ),
        );
        Task::none()
    }

    /// 恢复链的一步收尾：队列排空时出汇总状态。
    /// 返回是否需要续排下一页（Loaded 处理器据此链接任务）。
    pub(crate) fn settle_restore_step(&mut self) -> bool {
        if self.restore_queue.is_empty() {
            self.finish_restore_summary();
            false
        } else {
            true
        }
    }

    /// 恢复收尾汇总：只有出现值得告知的情况才打扰状态栏
    /// （失败页/截断页）；全部成功则保持安静，界面本身即是恢复事实。
    ///
    /// **交付即消费**：函数末尾把 `restore_failed`／`restore_dropped` 清零，所以
    /// 这条汇总天然只说一次——多个出口（结算排空、链子中途中断、关页把队列抽空）
    /// 可以同时叫它，不必担心重复出声。
    pub(crate) fn finish_restore_summary(&mut self) {
        let mut notes: Vec<String> = Vec::new();
        if self.restore_failed > 0 {
            notes.push(editpad_core::fmt_restore_note(
                self.lang(),
                self.restore_failed,
                false,
            ));
        }
        if self.restore_degraded > 0 {
            // 降级 ≠ 失败：正文已回到 base + 有效前缀，但可能丢掉最后几个
            // 拍；必须明确告知，不能与「完全恢复」混作一团。
            notes.push(format!(
                "{}{}",
                self.restore_degraded,
                self.t(editpad_core::Key::StSessionRestoreDegradedSuffix)
            ));
        }
        if self.restore_dropped > 0 {
            notes.push(editpad_core::fmt_restore_note(
                self.lang(),
                self.restore_dropped,
                true,
            ));
        }
        if self.restore_failed > 0 || self.restore_degraded > 0 || self.restore_dropped > 0 {
            crate::diagnostics::log(crate::diagnostics::Event::SessionRestorePartial {
                failed: self.restore_failed,
                degraded: self.restore_degraded,
                dropped: self.restore_dropped,
            });
        }
        if !notes.is_empty() {
            self.set_status(editpad_core::fmt_suffix(
                self.lang(),
                editpad_core::Key::StSessionRestored,
                &notes.join(self.t(editpad_core::Key::ListSeparator)),
            ));
        }
        self.restore_failed = 0;
        self.restore_degraded = 0;
        self.restore_dropped = 0;
    }

    /// 移除第 idx 个恢复占位页，并把队列中大于 idx 的目标下标整体前移
    /// （页面移除后，后续排队页的下标随之左移）。仅当该页仍是空净无名
    /// 占位页才动手——防误删恢复期间用户产生的内容。
    pub(crate) fn drop_restore_placeholder(&mut self, idx: usize) {
        let placeholder_ok = self.tabs.get(idx).is_some_and(|t| {
            t.path.is_none()
                && !t.dirty
                && t.untitled_num.is_none()
                && t.encoding_label.is_empty()
                && t.editor.borrow().doc.is_empty()
        });
        if !placeholder_ok {
            return;
        }
        self.tabs.remove(idx);
        // 占位页也走同一收口（不变量见 Editpad::ensure_nonempty_tabs）：
        // 恢复期间删掉唯一占位页而队列尚有后续时，不能让 tabs 变空。
        // 补位页同样要有「未命名N」，与 NewTab/打开占位页一致。
        if let Some(last) = self.ensure_nonempty_tabs() {
            self.assign_untitled_num(last);
        }
        // 占位页被抽掉后其后的页整体左移，标签条上按裸下标找页的三份瞬态
        // 全部换锚。这条出路此前连悬停态都没清（另两条清了），所以作废
        // 同样收进漏斗本身，不由调用侧各写一份。
        self.clear_index_addressed_tab_ui();
        // 两条按页 id 记账的名单（外部改动队列／批量关闭条）同样对账（判据见
        // `Editpad::reap_dead_pages_from_id_keyed_prompts`）
        self.reap_dead_pages_from_id_keyed_prompts();
        // P382：平移动作原本只有这一条出路手写了一份（`close_tab_now`／
        // `close_tabs_now` 两条用户关页漏斗一次都没写过）⇒ 收成与
        // `realign_active_after_removal` 同一条纪律的一份。这一条路上队列里不会有
        // 指向 `idx` 的项（那一项已出队成在途任务），所以"作废目标页被移掉的那一条"
        // 在这里是空操作，两条出路的语义仍然各自成立。
        self.shift_restore_queue_after_removal(&[idx]);
        // S-1：恢复在途时用户可能已弹起关闭确认条。这条移除路径过去只平移
        // restore_queue 的下标，没管确认条——其前的占位页被移除后，条子会整体
        // 左移落到相邻页上，〔放弃并关闭〕于是清空并关掉用户根本没选过的页。
        // 存页 id 之后收口只需一句，且新增移除路径不会再漏。
        self.dismiss_close_confirm_if_gone();
        // active_tab 可能越界：与 tabs 对齐并同步别名。P368：占位页在**当前页之前**
        // 被抽掉时，活动页下标要跟着左移——恢复期间活动页由清单指定，被移除的正是
        // 前面某个加载失败的占位页，不跟着移就会让选中的落到下一页
        self.realign_active_after_removal(&[idx]);
        // P369（池 ⑤）：这条出路原本是三处 `tabs.remove` 里唯一不作废命中表的那一条
        // ——其余关页路径都在调用侧手写了一句 `cancel_find_scan()`，而这一条没人写
        // ⇒ 恢复期丢掉一页之后，`matches` 还是外地那张表，Enter／下一步／
        // 「替换当前(正则)」就拿着旧坐标在当下页里动。作废动作现收进三条漏斗本身。
        self.cancel_find_scan();
    }

    /// 目标页是否仍是待填充的恢复占位页（防串写护栏）：恢复期间用户
    /// 关页/新建页会让队列下标漂移，宁可丢弃结果也不能覆盖用户内容。
    pub(crate) fn restore_placeholder_ready(&self, idx: usize) -> bool {
        self.tabs.get(idx).is_some_and(|t| {
            t.path.is_none()
                && !t.dirty
                && t.untitled_num.is_none()
                && t.encoding_label.is_empty()
                && t.editor.borrow().doc.is_empty()
        })
    }

    /// 崩溃恢复提示条「恢复」：按暂存清单全量重建（含脏页内容）。
    ///
    /// P364（池 ①）：这条链原本直接 `self.tabs = tabs` 整体替换，而提示条挂着
    /// 的那段时间里用户照常能敲字、开文件（可达性由 P339 那轮证明过）——于是
    /// 那一下点击把**当前**未保存的东西一起丢掉，既不问也不留线索。现在：
    /// 有未保存改动时第一次点击只把提示条换成「会替换掉这些改动」的口径，
    /// 第二次（同一个按钮再按一次）才真替换。判据用 [`Self::any_dirty`]，
    /// 与关窗确认、关页确认同一口径——干净页的内容在磁盘上，换掉不丢东西。
    /// 真替换时被丢掉的页**走关页漏斗**（[`Self::close_tabs_now`]）：在途自动
    /// 保存作废（P146：关页不作废就会被写盘复活到已经放弃的那一页）、进「上次
    /// 关闭」记忆栈、光标/滚动回写最近文件、确认条与悬停态收口、清单代次推进。
    pub(crate) fn accept_session_recover(&mut self, dir: Option<PathBuf>) -> Task<Message> {
        if self.recover_prompt.is_none() {
            return Task::none();
        }
        let append = self.recover_append_only;
        let Some(dir) = dir else {
            // 目录没了：无从恢复；数据仍在磁盘原处，本次空白起步
            // （原语义：提示条就此收起，不做任何替换）
            self.recover_prompt = None;
            self.recover_prompt_hidden = false;
            self.recover_overwrite_ok = false;
            self.recover_append_only = false;
            return Task::none();
        };
        // 追加模式不替换当前页，因此不需要“会丢掉未保存改动”的二次确认。
        if !append && !self.recover_overwrite_ok && self.any_dirty() {
            self.recover_overwrite_ok = true;
            return Task::none();
        }
        self.recover_overwrite_ok = false;
        let Some(manifest) = self.recover_prompt.take() else {
            return Task::none();
        };
        self.recover_prompt_hidden = false;
        self.recover_append_only = false;
        if append {
            return self.restore_from_manifest_append(&dir, &manifest);
        }
        let current: Vec<usize> = (0..self.tabs.len()).collect();
        self.close_tabs_now(&current);
        self.restore_from_manifest(&dir, &manifest)
    }

    /// 「丢弃」= 连快照一起丢（P29 放弃语义同族）：清场后空白起步，
    /// 防止下次启动把已放弃的内容再次当会话恢复回来。
    pub(crate) fn discard_session_recover(&mut self, dir: Option<PathBuf>) -> Task<Message> {
        // P378（第 286 轮，第三路扫描头名）：〔丢弃〕丢的是**崩前那一份会话**，
        // 不是整个快照目录。原先这里调 `clear_session`＝`remove_dir_all`：提示挂着
        // 期间心跳照常把当前会话提交过（P339 那条），那一下连带删掉当前会话的页文件
        // 与清单，而各页内存里的 `heartbeat_snap` 仍指着刚被删掉的文件名 ⇒ 下一次
        // 提交写出「清单说有、磁盘没有」的记录，当前会话的崩溃保护静默失效。
        let discarded = self.recover_prompt.take();
        self.recover_prompt_hidden = false;
        self.recover_overwrite_ok = false;
        self.recover_append_only = false;
        if let (Some(dir), Some(manifest)) = (dir, discarded.as_ref()) {
            // P383（池 N6）：删除失败不再被吞。提示条照旧收起（用户已经表过态，
            // 留着只会让他以为点错了按钮），但**部分失败必须出声**：清单删掉了而
            // 页文件没删掉＝他弃掉的那份正文还躺在盘上；反过来清单没删掉＝下次启动
            // 同一份会话又弹一次。两种都和他刚做的那个动作不一致，静默就是撒谎。
            let outcome = editpad_core::snapshot::discard_session(&dir, manifest);
            if outcome.left > 0 {
                self.set_status_error(format!(
                    "{}{}",
                    outcome.left,
                    self.t(editpad_core::Key::StDiscardLeftSuffix)
                ));
            }
        }
        Task::none()
    }
}
