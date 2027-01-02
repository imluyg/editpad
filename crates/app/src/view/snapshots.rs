//! 心跳快照：会话页元数据采集、快照计划与提交/回执。
//!
//! （P158 自 view.rs 拆出，纯移动零行为变更。）

use super::*;
use editpad_core::snapshot::{HeartbeatPage, HeartbeatWrite, SessionPage};

/// 当前活动页的崩溃快照保护状态（仅对置脏页有意义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnapshotProtection {
    /// 无未保存内容，无需快照保护。
    Clean,
    /// 快照/会话恢复开关关闭，或退出模式不是快照直退。
    Disabled,
    /// Secondary 窗口不参与会话快照。
    Secondary,
    /// 旧会话待裁决，心跳冻结。
    PendingRecovery,
    /// 超过常规心搏上限但仍在低频快照上限内：停止编辑后或连续编辑满时限写入。
    LowFrequency,
    /// 已建立 base 并进入增量模式的大页：每个有改动的心跳拍写增量段。
    Incremental,
    /// 超过低频快照的单页上限，只在正常退出时写入。
    Oversized,
    /// 进入下一拍心跳后会写入内容。
    Protected,
}

impl Editpad {
    /// 进入会话清单的页下标（当前页序）：只读历史副本是临时查看态，
    /// 不进入会话快照、心跳或崩溃恢复。
    pub(crate) fn session_tab_indices(&self) -> Vec<usize> {
        (0..self.tabs.len())
            .filter(|&i| self.tabs[i].history_preview.is_none())
            .collect()
    }

    /// 标签页下标 → 会话清单下标；历史副本不在清单中返回 None。
    pub(crate) fn session_manifest_index(&self, tab_idx: usize) -> Option<usize> {
        if self.tabs.get(tab_idx)?.history_preview.is_some() {
            return None;
        }
        Some(
            self.tabs[..tab_idx]
                .iter()
                .filter(|t| t.history_preview.is_none())
                .count(),
        )
    }

    /// 会话清单里的活动页下标；活动页恰好是历史副本时指向它前面的
    /// 普通页（没有则 0），下次启动从普通页继续。
    pub(crate) fn session_active_index(&self) -> usize {
        if let Some(i) = self.session_manifest_index(self.active_tab) {
            return i;
        }
        self.tabs[..self.active_tab.min(self.tabs.len())]
            .iter()
            .filter(|t| t.history_preview.is_none())
            .count()
            .saturating_sub(1)
    }

    /// 当前页的快照保护分类。判定顺序即提示优先级：干净页没有风险；
    /// 设置/启动模式整体关闭；待恢复会话会冻结心跳；最后才看单页大小。
    pub(crate) fn snapshot_protection(&self) -> SnapshotProtection {
        let tab = self.tab();
        if !tab.dirty {
            return SnapshotProtection::Clean;
        }
        if !self.settings.enable_snapshots
            || !self.settings.remember_session
            || self.settings.exit_mode != editpad_core::EXIT_MODE_SNAPSHOT
        {
            return SnapshotProtection::Disabled;
        }
        if !self.launch.restores_session() {
            return SnapshotProtection::Secondary;
        }
        if self.recover_prompt.is_some() {
            return SnapshotProtection::PendingRecovery;
        }
        // 过渡 Pin 页（刚载入、新快照还没写）：下一拍就会整页写，保护成立。
        if tab.pinned_snapshot.is_some() {
            return SnapshotProtection::Protected;
        }
        let bytes = tab.editor.borrow().doc.text_len_bytes() as u64;
        if bytes > editpad_core::snapshot::IDLE_HEARTBEAT_MAX_PAGE_BYTES {
            return SnapshotProtection::Oversized;
        }
        if bytes > editpad_core::snapshot::HEARTBEAT_MAX_PAGE_BYTES {
            // 已有 base 与已提交影子的页进入增量模式：每个拍到点写段，
            // 不再等空闲 30 s / 强制 180 s（与 heartbeat_plan 同一判据）。
            if tab.snapshot_shadow.is_some() && tab.heartbeat_snap.is_some() {
                return SnapshotProtection::Incremental;
            }
            return SnapshotProtection::LowFrequency;
        }
        SnapshotProtection::Protected
    }

    /// 状态栏常驻的快照保护徽标：置脏页至少给出“有/无周期快照保护”的
    /// 一眼可见状态；干净页不占位。原因细分由 [`Self::snapshot_protection`]
    /// 和超大页提示条负责。
    pub(crate) fn snapshot_protection_badge(&self) -> Option<&'static str> {
        match self.snapshot_protection() {
            SnapshotProtection::Clean => None,
            SnapshotProtection::Protected => {
                Some(self.t(editpad_core::Key::StatusSnapshotProtectedBadge))
            }
            SnapshotProtection::LowFrequency => {
                Some(self.t(editpad_core::Key::StatusSnapshotLowFrequencyBadge))
            }
            SnapshotProtection::Incremental => {
                Some(self.t(editpad_core::Key::StatusSnapshotIncrementalBadge))
            }
            SnapshotProtection::Disabled
            | SnapshotProtection::Secondary
            | SnapshotProtection::PendingRecovery
            | SnapshotProtection::Oversized => {
                Some(self.t(editpad_core::Key::StatusSnapshotUnprotectedBadge))
            }
        }
    }

    /// Tab → 清单页元数据的统一映射。`file` 由调用方决定：
    /// 退出流恒 None（全量重写）；心跳流对「版本未变的置脏页」预填
    /// 旧文件名（core 侧据此复用不重写）。
    pub(super) fn session_tab_metadata(
        t: &Tab,
        file: Option<String>,
        journal: Vec<String>,
    ) -> editpad_core::snapshot::SessionTab {
        let ed = t.editor.borrow();
        editpad_core::snapshot::SessionTab {
            path: t.path.as_ref().map(|p| p.display().to_string()),
            untitled_num: t.untitled_num,
            dirty: t.dirty,
            file,
            journal,
            cursor_line: ed.cursor.line,
            cursor_col: ed.cursor.col,
            scroll_top: ed.scroll_top,
            scroll_left: ed.scroll_left,
            // P134：每页显示覆盖随会话保存（C7）
            wrap_override: t.wrap_override,
            font_size_override: t.font_size_override,
            // P260：编码知情链也要随会话存活。空串是"未命名页/从未装载过文件"
            // 的既有表示（`Tab::default`），存成 None 免得清单里出现空字符串。
            encoding_label: (!t.encoding_label.is_empty()).then(|| t.encoding_label.clone()),
            save_encoding: t.save_encoding.map(|e| e.label().to_owned()),
            // P444：外部修改比对戳随会话存活。不带它时，恢复出来的脏页
            // `file_stamp` 恒为 None，而两道守卫都以「记录缺失 ⇒ 不判定」
            // 放行（P63 保存拦截、自动保存写前拒跳）——崩期间被第三方改过的
            // 文件会在第一次写盘时被无声覆盖。
            disk_stamp: t
                .file_stamp
                .and_then(editpad_core::snapshot::disk_stamp_to_record),
        }
    }

    /// 心跳选页：返回本轮需要写入内容的 (清单下标, 页 id, 版本, 文档世代)。
    ///
    /// * 小页（≤16 MB）：判定核心在 core 的 `heartbeat_page_selected`——
    ///   置脏 + 版本自上次快照有推进，整页重写；
    /// * 大页（16–256 MB）已有 base 与已提交影子：版本一变就入选，每个
    ///   拍都写增量段（不受「每拍至多一个大页整页写」限制）；后台按阈值
    ///   决定写段还是回退整页；
    /// * 大页尚无 base：沿用空闲 ≥30 s 或首次未快照改动 ≥180 s 的低频
    ///   选页，每拍至多带一页、写整页 base；成功后进入增量模式。
    pub(super) fn heartbeat_plan(&self, now: std::time::Instant) -> Vec<HeartbeatPlanEntry> {
        let mut plan = Vec::new();
        let mut idle_large: Option<(usize, std::time::Duration, u64, u64, u64)> = None;
        for (i, &tab_idx) in self.session_tab_indices().iter().enumerate() {
            let t = &self.tabs[tab_idx];
            // 待载入页没有在内存里的正文：它只作为 Pin 页挂引用
            // （见 build_heartbeat_pages），不参与选页与空闲判定。
            if t.deferred.is_some() {
                continue;
            }
            // 过渡 Pin 页：旧引用还挂着，但需要尽快写出新整页快照。
            // 下一拍直接整页写（忽略大小与空闲阈值），成功后释放旧引用。
            if t.dirty && t.pinned_snapshot.is_some() && t.heartbeat_snap.is_none() {
                plan.push(HeartbeatPlanEntry {
                    man_idx: i,
                    tab_id: t.id,
                    version: t.version,
                    epoch: t.doc_epoch,
                });
                continue;
            }
            let bytes = t.editor.borrow().doc.text_len_bytes() as u64;
            let last = t.heartbeat_snap.as_ref().map(|(v, _)| *v);
            if bytes <= editpad_core::snapshot::HEARTBEAT_MAX_PAGE_BYTES {
                if editpad_core::snapshot::heartbeat_page_selected(t.dirty, bytes, last, t.version)
                {
                    plan.push(HeartbeatPlanEntry {
                        man_idx: i,
                        tab_id: t.id,
                        version: t.version,
                        epoch: t.doc_epoch,
                    });
                }
                continue;
            }
            if !t.dirty {
                continue;
            }
            // 增量模式：base 与影子都在，版本一推进就每拍入选。超 256 MB
            // 的页仍在范围外（沿用「只在退出写」的旧口径）。
            if t.snapshot_shadow.is_some()
                && last.is_some()
                && last != Some(t.version)
                && bytes <= editpad_core::snapshot::IDLE_HEARTBEAT_MAX_PAGE_BYTES
            {
                plan.push(HeartbeatPlanEntry {
                    man_idx: i,
                    tab_id: t.id,
                    version: t.version,
                    epoch: t.doc_epoch,
                });
                continue;
            }
            let idle = t
                .last_content_change
                .map_or(std::time::Duration::MAX, |since| {
                    now.saturating_duration_since(since)
                });
            let unsnapshotted = t
                .large_unsnapshotted_since
                .map(|since| now.saturating_duration_since(since).as_secs());
            if editpad_core::snapshot::idle_heartbeat_page_selected(
                t.dirty,
                bytes,
                last,
                t.version,
                idle.as_secs(),
                unsnapshotted,
            ) && idle_large
                .as_ref()
                .is_none_or(|(_, best_idle, _, _, _)| idle > *best_idle)
            {
                idle_large = Some((i, idle, t.id, t.version, t.doc_epoch));
            }
        }
        if let Some((i, _, id, version, epoch)) = idle_large {
            plan.push(HeartbeatPlanEntry {
                man_idx: i,
                tab_id: id,
                version,
                epoch,
            });
        }
        plan
    }

    /// 组装全部页的心跳提交输入（逐页意图见 core `HeartbeatPage`）：
    /// * 入选的小页 / 尚无 base 的大页 → `Full` 写整页新 base；
    /// * 入选且已有 base 与影子的大页 → `Delta`，预填 base 与 journal，
    ///   影子随意图交给后台；
    /// * 未入选但账目显示版本未变的置脏页：预填 base 与 journal → 复用不重写；
    /// * 未入选的其余置脏页（超限节流/等待首次 base）：不预填 → 只记账；
    /// * 干净页只记元数据、不带文件引用。文档一律 rope 结构共享克隆（O(1)）。
    pub(super) fn build_heartbeat_pages(
        &self,
        plan: &[HeartbeatPlanEntry],
    ) -> Vec<editpad_core::snapshot::HeartbeatPage> {
        self.session_tab_indices()
            .into_iter()
            .enumerate()
            .map(|(idx, tab_idx)| {
                let t = &self.tabs[tab_idx];
                // 待载入页：只把原快照引用挂进新清单（Pin），不写内容、不读空编辑器。
                if let Some(deferred) = &t.deferred {
                    return HeartbeatPage {
                        page: SessionPage {
                            tab: deferred.meta.clone(),
                            doc: t.editor.borrow().doc.clone(),
                        },
                        write: HeartbeatWrite::Pin,
                    };
                }
                let planned = plan.iter().any(|p| p.man_idx == idx);
                // 过渡 Pin 页本轮未入选（例如仅因清单过期而补写清单）：
                // 继续把旧快照引用写进清单，等真正重写成功后再释放。
                if !planned && t.dirty && t.heartbeat_snap.is_none() && t.pinned_snapshot.is_some()
                {
                    return HeartbeatPage {
                        page: SessionPage {
                            tab: t.pinned_snapshot.clone().expect("上面已判 Some"),
                            doc: t.editor.borrow().doc.clone(),
                        },
                        write: HeartbeatWrite::Pin,
                    };
                }
                let bytes = t.editor.borrow().doc.text_len_bytes() as u64;
                let committed_refs = t
                    .heartbeat_snap
                    .as_ref()
                    .map(|(_, base)| (base.clone(), t.snapshot_journal.clone()));
                let (file, journal, write) = if planned {
                    let incremental = bytes > editpad_core::snapshot::HEARTBEAT_MAX_PAGE_BYTES
                        && t.snapshot_shadow.is_some()
                        && committed_refs.is_some();
                    match (incremental, committed_refs) {
                        (true, Some((base, journal))) => (
                            Some(base),
                            journal,
                            editpad_core::snapshot::HeartbeatWrite::Delta {
                                shadow: t.snapshot_shadow.clone().expect("incremental 判据已查"),
                            },
                        ),
                        _ => (
                            None,
                            Vec::new(),
                            editpad_core::snapshot::HeartbeatWrite::Full,
                        ),
                    }
                } else if t.dirty
                    && t.heartbeat_snap
                        .as_ref()
                        .is_some_and(|(version, _)| *version == t.version)
                {
                    match committed_refs {
                        Some((base, journal)) => (
                            Some(base),
                            journal,
                            editpad_core::snapshot::HeartbeatWrite::Reuse,
                        ),
                        None => (
                            None,
                            Vec::new(),
                            editpad_core::snapshot::HeartbeatWrite::Reuse,
                        ),
                    }
                } else {
                    (
                        None,
                        Vec::new(),
                        editpad_core::snapshot::HeartbeatWrite::Reuse,
                    )
                };
                editpad_core::snapshot::HeartbeatPage {
                    page: editpad_core::snapshot::SessionPage {
                        tab: Self::session_tab_metadata(t, file, journal),
                        doc: t.editor.borrow().doc.clone(),
                    },
                    write,
                }
            })
            .collect()
    }

    /// 心跳提交准备：无变化且清单不过期时返回 None（本轮零 IO）。
    pub(crate) fn prepare_heartbeat_commit(&self, dir: &Path) -> Option<HeartbeatPayload> {
        self.prepare_heartbeat_commit_at(dir, std::time::Instant::now())
    }

    /// 带可注入时钟的心跳准备（测试用）：大页空闲判据只读这个时刻。
    pub(crate) fn prepare_heartbeat_commit_at(
        &self,
        dir: &Path,
        now: std::time::Instant,
    ) -> Option<HeartbeatPayload> {
        // 崩前会话还没裁决（提示条可能显示中，也可能只是被 Esc 收起）：
        // `session.toml` 是旧页文件与恢复提示之间**唯一**的磁盘索引，不能
        // 用当前标签页写出的新清单覆盖它。提示条挂在内存里的清单无法跨
        // 进程存活；一旦覆盖，原崩前会话就只剩无人引用的孤儿页。
        // 因此待恢复期间冻结心跳；当前未保存页在关窗时走显式的保存/放弃确认，
        // 裁决完成后再恢复常规心跳。
        if self.recover_prompt.is_some() {
            return None;
        }
        let plan = self.heartbeat_plan(now);
        if plan.is_empty() && !self.manifest_stale() {
            return None;
        }
        Some(HeartbeatPayload {
            dir: dir.to_path_buf(),
            pages: self.build_heartbeat_pages(&plan),
            active: self.session_active_index(),
            next_untitled: self.untitled_next,
            lang: self.lang(),
            // 恢复提示挂着时上方已直接返回 None，不会走到这里。仍传空名单
            // 提醒调用方：待裁决期间正确的保护是「不覆盖消费旧清单的会话」，
            // 不是写一份新清单后顺手保住几个旧页文件（磁盘清单仍是单份）。
            keeping: Vec::new(),
            plan,
            rev: self.manifest_rev,
        })
    }

    /// 心跳回报落地（update 与测试同步入口共用的唯一出口）：
    ///
    /// 成功 → 清过期标记；对每个入选页按 **页 id + 文档世代** 核对后落账：
    /// `heartbeat_snap=(派发版本, 新 base)`、`snapshot_journal` 取新清单、
    /// `snapshot_shadow=派发时刻文档`。派发后在途编辑也不丢——账目记的是
    /// 派发时刻的已提交状态，下一拍 diff 旧影子到新 live 会把它补进新段。
    /// 未入选页只有在「置脏且版本与账目一致」时才保留账目（该页确实被新
    /// 清单复用）；转干净或版本对不上（清单已不再引用它的旧文件）则作废。
    /// 失败 → `heartbeat_snap` 与 journal 作废、影子保留到下一次成功（下一拍
    /// 走整页重试并刷新影子），状态栏留痕不无声吞掉。
    pub(crate) fn heartbeat_apply(&mut self, outcome: HeartbeatOutcome) {
        self.heartbeat_inflight = false;
        match outcome.result {
            Ok(manifest) => {
                // P146：只在「派发后清单没有再过期」时清过期标记——曾无条件
                // 清零：在途心跳期间关掉的页不在本次写出的清单里，标记被清
                // 后永不重写，崩溃恢复会把已关页连同旧内容复活。
                if outcome.rev == self.manifest_rev {
                    self.manifest_committed_rev = outcome.rev;
                }
                for entry in &outcome.plan {
                    // 页按 id 定位（在途关页只让下标左移，id 不会错位）；
                    // 清单项仍按派发时刻下标取——那份清单就是那一刻写的
                    let Some(tab) = self.tabs.iter_mut().find(|t| t.id == entry.tab_id) else {
                        continue; // 期间被关闭：放弃这条账目
                    };
                    // 期间整篇换过文档（重载/编码重开）：旧文档的成果不入账，
                    // 新文档的账目已由换文档路径清空，下一拍重新整页写。
                    if tab.doc_epoch != entry.epoch {
                        tab.clear_snapshot_account();
                        continue;
                    }
                    let committed_doc = outcome
                        .committed
                        .iter()
                        .find(|(man_idx, _)| *man_idx == entry.man_idx)
                        .map(|(_, doc)| doc.clone());
                    let base = manifest
                        .tabs
                        .get(entry.man_idx)
                        .and_then(|t| t.file.clone());
                    match (base, committed_doc) {
                        (Some(base), Some(doc)) => {
                            tab.heartbeat_snap = Some((entry.version, base));
                            tab.snapshot_journal = manifest.tabs[entry.man_idx].journal.clone();
                            tab.snapshot_shadow = Some(doc);
                            tab.large_unsnapshotted_since = None;
                            // 新快照已成功提交：过渡保护引用可以释放（旧文件
                            // 若不再被引用，由下一次提交的 GC 回收）。
                            tab.pinned_snapshot = None;
                        }
                        _ => tab.clear_snapshot_account(),
                    }
                }
                for tab in &mut self.tabs {
                    if outcome.plan.iter().any(|entry| entry.tab_id == tab.id) {
                        continue;
                    }
                    let reusable = tab.dirty
                        && tab
                            .heartbeat_snap
                            .as_ref()
                            .is_some_and(|(version, _)| *version == tab.version);
                    if !reusable {
                        tab.clear_snapshot_account();
                    }
                    if !tab.dirty {
                        // 已干净的页不再需要旧的过渡保护引用。
                        tab.pinned_snapshot = None;
                    }
                    if !tab.dirty || reusable {
                        tab.large_unsnapshotted_since = None;
                    }
                }
            }
            Err(error) => {
                crate::diagnostics::log(crate::diagnostics::Event::SnapshotWriteFailed {
                    phase: "heartbeat",
                });
                for tab in &mut self.tabs {
                    // 失败：`heartbeat_snap`/journal 照旧作废（下一拍不再把旧文件
                    // 当已提交账目复用）；影子保留到下一次成功或清脏/换文档——
                    // 没有 base 名不能追加段，下一次入选会走整页重写并刷新影子。
                    tab.heartbeat_snap = None;
                    tab.snapshot_journal.clear();
                }
                self.set_status_error(editpad_core::fmt_suffix(
                    self.lang(),
                    editpad_core::Key::StSnapshotHeartbeatFailed,
                    &error.to_string(),
                ));
            }
        }
    }

    /// 同步执行一次完整心跳周期——生产路径走异步 [`Self::drive_heartbeat`]，
    /// 本入口供测试端到端验证磁盘产物与账目回填（共用 prepare/apply 两半）。
    #[cfg(test)]
    pub(crate) fn run_heartbeat_cycle(&mut self, dir: &Path) -> Option<HeartbeatOutcome> {
        self.run_heartbeat_cycle_at(dir, std::time::Instant::now())
    }

    /// 可注入时钟的同步心跳周期（测试用）：用于验证大页空闲等待与选页。
    #[cfg(test)]
    pub(crate) fn run_heartbeat_cycle_at(
        &mut self,
        dir: &Path,
        now: std::time::Instant,
    ) -> Option<HeartbeatOutcome> {
        let payload = self.prepare_heartbeat_commit_at(dir, now)?;
        self.heartbeat_inflight = true;
        // 派发时刻的文档沿用为成功后的影子（与异步 drive_heartbeat 同口径）。
        let committed: Vec<(usize, editpad_core::Document)> = payload
            .plan
            .iter()
            .filter_map(|entry| {
                payload
                    .pages
                    .get(entry.man_idx)
                    .map(|page| (entry.man_idx, page.page.doc.clone()))
            })
            .collect();
        let result = editpad_core::snapshot::write_heartbeat_session(
            &payload.dir,
            &payload.pages,
            payload.active,
            payload.next_untitled,
            &payload.keeping,
        )
        .map_err(|e| e.message(self.lang()));
        let outcome = HeartbeatOutcome {
            plan: payload.plan,
            rev: payload.rev,
            committed,
            result,
        };
        self.heartbeat_apply(outcome.clone());
        Some(outcome)
    }
}
