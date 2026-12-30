//! 心跳快照：会话页元数据采集、快照计划与提交/回执。
//!
//! （P158 自 view.rs 拆出，纯移动零行为变更。）

use super::*;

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
    /// 超过低频快照的单页上限，只在正常退出时写入。
    Oversized,
    /// 进入下一拍心跳后会写入内容。
    Protected,
}

impl Editpad {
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
        let bytes = tab.editor.borrow().doc.text_len_bytes() as u64;
        if bytes > editpad_core::snapshot::IDLE_HEARTBEAT_MAX_PAGE_BYTES {
            return SnapshotProtection::Oversized;
        }
        if bytes > editpad_core::snapshot::HEARTBEAT_MAX_PAGE_BYTES {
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
    ) -> editpad_core::snapshot::SessionTab {
        let ed = t.editor.borrow();
        editpad_core::snapshot::SessionTab {
            path: t.path.as_ref().map(|p| p.display().to_string()),
            untitled_num: t.untitled_num,
            dirty: t.dirty,
            file,
            journal: Vec::new(),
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

    /// 心跳选页：返回需要**重写内容**的 (派发时刻下标, 页 id, 派发时刻版本)
    /// 列表。判定核心在 core 的 [`editpad_core::snapshot::heartbeat_page_selected`]：
    /// 置脏 + 未超常规上限（按 rope 真实字节数）+ 版本自上次快照有推进；
    /// 大页另走空闲/强制低频谓词，每拍至多带一页。
    pub(super) fn heartbeat_plan(&self, now: std::time::Instant) -> Vec<(usize, u64, u64)> {
        let mut plan = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                let last = t.heartbeat_snap.as_ref().map(|(v, _)| *v);
                editpad_core::snapshot::heartbeat_page_selected(
                    t.dirty,
                    t.editor.borrow().doc.text_len_bytes() as u64,
                    last,
                    t.version,
                )
            })
            .map(|(i, t)| (i, t.id, t.version))
            .collect::<Vec<_>>();
        let mut idle_large: Option<(usize, std::time::Duration, u64, u64)> = None;
        for (i, t) in self.tabs.iter().enumerate() {
            if !t.dirty {
                continue;
            }
            let bytes = t.editor.borrow().doc.text_len_bytes() as u64;
            let idle = t
                .last_content_change
                .map_or(std::time::Duration::MAX, |since| {
                    now.saturating_duration_since(since)
                });
            let unsnapshotted = t
                .large_unsnapshotted_since
                .map(|since| now.saturating_duration_since(since).as_secs());
            let last = t.heartbeat_snap.as_ref().map(|(v, _)| *v);
            if editpad_core::snapshot::idle_heartbeat_page_selected(
                t.dirty,
                bytes,
                last,
                t.version,
                idle.as_secs(),
                unsnapshotted,
            ) && idle_large
                .as_ref()
                .is_none_or(|(_, best_idle, _, _)| idle > *best_idle)
            {
                idle_large = Some((i, idle, t.id, t.version));
            }
        }
        if let Some((i, _, id, version)) = idle_large {
            plan.push((i, id, version));
        }
        plan
    }

    /// 组装全部页的心跳提交输入（逐页意图见 core `HeartbeatPage`）：
    /// * 计划内的页 `rewrite=true` → 内容落新文件；
    /// * 计划外但账目显示版本未变的置脏页：预填旧文件名 → 复用不重写；
    /// * 计划外的其余置脏页（超限节流）：不预填 → 只记账不落内容；
    /// * 干净页只记元数据。文档一律 rope 结构共享克隆（O(1)）。
    pub(super) fn build_heartbeat_pages(
        &self,
        plan: &[(usize, u64, u64)],
    ) -> Vec<editpad_core::snapshot::HeartbeatPage> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(idx, t)| {
                let rewrite = plan.iter().any(|(i, _, _)| *i == idx);
                let reuse = t
                    .heartbeat_snap
                    .as_ref()
                    .filter(|(v, _)| !rewrite && *v == t.version)
                    .map(|(_, f)| f.clone());
                editpad_core::snapshot::HeartbeatPage {
                    page: editpad_core::snapshot::SessionPage {
                        tab: Self::session_tab_metadata(t, reuse),
                        doc: t.editor.borrow().doc.clone(),
                    },
                    write: if rewrite {
                        editpad_core::snapshot::HeartbeatWrite::Full
                    } else {
                        editpad_core::snapshot::HeartbeatWrite::Reuse
                    },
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
            active: self.active_tab,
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
    /// 成功 → 清过期标记，按派发时刻的计划逐页回填账目——
    /// 版本仍一致且仍置脏才记（期间编辑过/转干净/已关闭的页自然跳过，
    /// 其下一拍会重新入选或不再需要）；失败 → 全部账目作废（下一拍
    /// 全量重试），状态栏留痕不无声吞掉（P18 同款取舍）。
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
                for (man_idx, tab_id, version) in outcome.plan {
                    // 页按 id 定位（在途关页只让下标左移，id 不会错位）；
                    // 清单项仍按派发时刻下标取——那份清单就是那一刻写的
                    let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
                        continue; // 期间被关闭：放弃这条账目
                    };
                    let still_current = tab.dirty && tab.version == version;
                    if still_current {
                        if let Some(name) = manifest.tabs.get(man_idx).and_then(|t| t.file.clone())
                        {
                            tab.heartbeat_snap = Some((version, name));
                            tab.large_unsnapshotted_since = None;
                        }
                    } else if tab.dirty && tab.large_unsnapshotted_since.is_some() {
                        // 在途期间又产生了新版本：快照覆盖的是派发时版本，
                        // 强制窗口从本拍结束重新计，避免连续编辑时每拍都重写。
                        tab.large_unsnapshotted_since = Some(std::time::Instant::now());
                    }
                }
                for tab in &mut self.tabs {
                    if !tab.dirty
                        || tab
                            .heartbeat_snap
                            .as_ref()
                            .is_some_and(|(version, _)| *version == tab.version)
                    {
                        tab.large_unsnapshotted_since = None;
                    }
                }
            }
            Err(error) => {
                crate::diagnostics::log(crate::diagnostics::Event::SnapshotWriteFailed {
                    phase: "heartbeat",
                });
                for tab in &mut self.tabs {
                    tab.heartbeat_snap = None;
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
            result,
        };
        self.heartbeat_apply(outcome.clone());
        Some(outcome)
    }
}
