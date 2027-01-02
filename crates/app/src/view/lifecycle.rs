//! 应用生命周期：窗口关闭与退出、退出前落盘、窗口标题。
//!
//! （P158 自 view.rs 拆出，纯移动零行为变更。）

use super::*;

impl Editpad {
    /// 「放弃更改并关闭」：P21 聚合放弃 + P29 连快照一起丢
    /// （§3 P29 第 4 条——不清场的话，下次启动会把已放弃的内容
    /// 当会话恢复回来）。`snapshot_dir` 注入点同 [`Self::handle_close_request`]。
    pub(crate) fn discard_all_and_close(&mut self, snapshot_dir: Option<PathBuf>) -> Task<Message> {
        // P21：放弃关闭 = 全部标签页的未保存标记一并放弃
        for tab in &mut self.tabs {
            tab.dirty = false;
        }
        self.confirm_visible = false;
        // 恢复提示未裁决时，清场只清**当前**会话；崩前那份清单/页文件必须
        // 留给下次启动继续提示。要丢弃它，用户得先点提示条上的〔丢弃〕。
        if self.settings.enable_snapshots && self.recover_prompt.is_none() {
            if let Some(dir) = snapshot_dir {
                editpad_core::snapshot::clear_session(&dir);
            }
        }
        self.close_window()
    }

    /// 关窗请求处置：快照直退的前提 = 总开关开启 + 模式为快照 + 快照目录
    /// 可用；任一不满足即回退旧行为（置脏弹确认条 / 干净直接关）。
    ///
    /// `snapshot_dir` 由调用方解析传入——测试注入项目内目录，
    /// 避免触碰真实 %APPDATA%（None = 无目录可用，功能自动降级）。
    pub(crate) fn handle_close_request(
        &mut self,
        id: window::Id,
        snapshot_dir: Option<PathBuf>,
    ) -> Task<Message> {
        // 捕获主窗口 id（仅有的窗口），供后续 window::close 使用
        self.main_window = Some(id);
        // P102：窗口几何兜底落盘——最后一次拖动/拉伸可能仍在节流窗内，
        // 关窗前补写（门控 = 本会话确有几何变化：测试环境不发窗口事件，
        // 恒不触碰真实配置目录）
        if self.last_geometry_persist.is_some() {
            self.persist_settings();
        }
        // P32：关窗前把全部命名页的光标/滚动回写最近文件记忆
        // （快照直退与旧确认条两条路径都要覆盖；未命名页自然跳过）
        let all: Vec<usize> = (0..self.tabs.len()).collect();
        self.remember_tab_views(&all);
        // P30：remember_session 关闭 = 退出不写会话清单，回退旧确认条
        if !session_restore_allowed(
            self.settings.enable_snapshots,
            self.settings.remember_session,
        ) || self.settings.exit_mode != editpad_core::EXIT_MODE_SNAPSHOT
        {
            return self.confirm_or_close();
        }
        match snapshot_dir {
            Some(dir) => self.exit_via_snapshot(&dir),
            None => self.confirm_or_close(),
        }
    }

    /// 旧关窗行为（P29 前的原语义）：任一标签页置脏即弹确认（聚合口径）。
    pub(super) fn confirm_or_close(&mut self) -> Task<Message> {
        if self.any_dirty() {
            self.confirm_visible = true;
            Task::none()
        } else {
            self.close_window()
        }
    }

    /// P29 退出零询问：全部置脏页写内容快照 → 清单提交 → 直接关窗。
    ///
    /// 同步执行——关窗瞬间阻塞 UI 数百毫秒量级（50MB 分块写 ~200ms），
    /// 换取「快照必然反映最终状态」的无竞话语义；窗口即将关闭，用户无感。
    /// 干净页只记元数据（路径/光标/滚动），不产生内容文件；
    /// 失败降级：回退旧确认条（数据仍在内存不丢），状态栏留原因。
    pub(crate) fn exit_via_snapshot(&mut self, dir: &Path) -> Task<Message> {
        // 崩溃恢复提示还挂着时**不许**走快照直退：这里会用当前标签页覆盖清单，
        // 并 GC 掉提示持有的崩前页文件（2026-11-06 登记）。回退旧确认条：旧清单
        // 原封不动，当前未保存页仍按保存/放弃确认；下次启动还能继续弹恢复提示。
        // 要丢弃崩前会话，先点提示条上的〔丢弃〕。
        // 放在函数入口而不是只放 handle_close_request：保存并关闭的 Saved 臂也会
        // 调到这里（update/file.rs），只守关窗入口会漏掉那条路。
        if self.recover_prompt.is_some() {
            return self.confirm_or_close();
        }
        // 在途心跳先结束后再写最终清单：否则两笔写盘会并发，旧一拍可能
        // 在关窗后落地并覆盖 clean_exit=true 的最终状态。等待完成后由
        // HeartbeatDone 再调用本函数（此时 heartbeat_inflight 已清除）。
        if self.heartbeat_inflight {
            self.pending_snapshot_close = Some(dir.to_path_buf());
            return Task::none();
        }
        // 待载入页的正文不在内存里：退出流对它们只写 Pin（保留既有快照引用），
        // 其余页照旧全量重写。绝不能把空编辑器当成内容写进去。
        let pages: Vec<editpad_core::snapshot::HeartbeatPage> = self
            .session_tab_indices()
            .into_iter()
            .map(|idx| {
                let tab = &self.tabs[idx];
                if let Some(deferred) = &tab.deferred {
                    editpad_core::snapshot::HeartbeatPage {
                        page: editpad_core::snapshot::SessionPage {
                            tab: deferred.meta.clone(),
                            doc: tab.editor.borrow().doc.clone(),
                        },
                        write: editpad_core::snapshot::HeartbeatWrite::Pin,
                    }
                } else {
                    editpad_core::snapshot::HeartbeatPage {
                        page: editpad_core::snapshot::SessionPage {
                            tab: Self::session_tab_metadata(tab, None, Vec::new()),
                            doc: tab.editor.borrow().doc.clone(),
                        },
                        write: editpad_core::snapshot::HeartbeatWrite::Full,
                    }
                }
            })
            .collect();
        match editpad_core::snapshot::write_session_with_pins(
            dir,
            &pages,
            self.session_active_index(),
            self.untitled_next,
        ) {
            Ok(_) => {
                self.snapshot_exit_committed = true;
                self.clear_status();
                self.close_window()
            }
            Err(error) => {
                crate::diagnostics::log(crate::diagnostics::Event::SnapshotWriteFailed {
                    phase: "exit",
                });
                self.set_status_error(editpad_core::fmt_suffix(
                    self.lang(),
                    editpad_core::Key::StSessionSnapshotFailed,
                    // P377：CoreError 走键表（`to_string()` 那句恒中文）
                    &error.message(self.lang()),
                ));
                self.confirm_or_close()
            }
        }
    }

    /// 关闭主窗口；id 来自 close_requests 订阅的捕获。
    pub(crate) fn close_window(&self) -> Task<Message> {
        match self.main_window {
            Some(id) => window::close(id),
            None => Task::none(),
        }
    }

    pub(crate) fn title(&self) -> String {
        // P168：窗口标题走当前界面语言（此前硬编码中文，英文界面下
        // 标题栏「未命名N」与标签/状态栏的 UntitledN 混排）
        let name = self.tab().base_name_in(self.lang());
        if self.tab().dirty {
            format!("● {name} - Editpad")
        } else {
            format!("{name} - Editpad")
        }
    }

    /// 第 `idx` 页的另存为建议名。
    ///
    /// 从关闭确认条发起〔另存为并关闭〕时，用户可能在对话框开着期间切页，
    /// 建议名必须跟着**发起页**走，不是回报时刻的活动页。
    pub(crate) fn suggested_name_for(&self, idx: usize) -> String {
        let Some(tab) = self.tabs.get(idx) else {
            return String::new();
        };
        // 历史副本是按原文件名取的只读版本：另存为建议名沿用它，而不是
        // 退回「未命名.txt」。
        if let Some(preview) = &tab.history_preview {
            return preview.source_name.clone();
        }
        match tab.path.as_deref().and_then(Path::file_name) {
            Some(name) => name.to_string_lossy().into_owned(),
            // P25：未命名页的另存为建议名带序号并补扩展名
            None => match tab.untitled_num {
                Some(n) => format!("{}{n}.txt", editpad_core::untitled_prefix(self.lang())),
                None => format!("{}.txt", editpad_core::untitled_prefix(self.lang())),
            },
        }
    }
}
