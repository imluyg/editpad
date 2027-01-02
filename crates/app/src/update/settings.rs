//! 设置域消息处理（自 update.rs 拆出，纯移动零行为变更）。
//!
//! 承载设置弹窗各行控件、界面语言与字体切换、设置落盘。

use super::*;

impl Editpad {
    /// 关闭设置弹窗的**唯一出口**（P367，池 ④）：连带作废「等一个组合键」的录键态。
    ///
    /// 缺陷形状＝"清理点全在弹窗里面"：`hotkey_capture` 原本的清除点只有 Esc 取消、
    /// 提交成功、恢复默认三条，都在弹窗可见时才够得着；而关掉弹窗还有开关消息、点背板、
    /// 进 busy（P366 那份 `Backdrop` 名单）、打开列编辑器（互斥关闭）这些**外面**的出路，
    /// 每一条都把录键态留在场上。录键拦截排在热键表**之前**（`update/edit.rs`），于是
    /// 用户回到正文按下的下一个空闲组合键不执行本行动作，而是被当成"要绑定的键"当场
    /// 改写那条动作的键位并落盘——他既看不见弹窗，也看不出键位已经变了。
    pub(crate) fn close_settings_dialog(&mut self) {
        // 幂等闸（与 `close_column_editor` 同款）：`enter_busy` 对 `Backdrop::ALL`
        // 八个变体**无条件**各调一次 close，弹窗本来不在场时下面那句
        // `focus_editor()` 会夺走查找栏（它不在那份名单里）正拿着的焦点。
        let was_open = std::mem::replace(&mut self.settings_visible, false);
        if self.hotkey_capture.take().is_some() {
            // 状态栏那句"按下要绑定的组合键"是本态自己写的，作废它就在这里收
            self.clear_status();
        }
        if was_open {
            // P151：弹窗把焦点交给了搜索框，关掉就要还回正文（否则 IME 在正文里失效）
            self.focus_editor();
        }
    }

    // ---------- domain methods (round 81 Phase 1: update() split) ----------
    /// 域：设置/字体/热键。臂体自原 update() 逐字搬移，零行为变更。
    pub(super) fn update_settings(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::SettingsShowWhitespaceToggled(value) => {
                self.settings.show_whitespace = value;
                for tab in &self.tabs {
                    tab.editor
                        .borrow_mut()
                        .set_invisibles(value, self.settings.show_line_endings);
                }
                self.persist_settings();
                Task::none()
            }
            Message::SettingsShowLineEndingsToggled(value) => {
                self.settings.show_line_endings = value;
                for tab in &self.tabs {
                    tab.editor
                        .borrow_mut()
                        .set_invisibles(self.settings.show_whitespace, value);
                }
                self.persist_settings();
                Task::none()
            }
            // 第 73 轮 ⑯：自动换行开关——全局默认变更只影响「跟随全局」
            // 的页（P134：有本页覆盖的页保持其覆盖，C7）
            Message::SettingsWordWrapToggled(value) => {
                self.settings.word_wrap = value;
                for tab in &self.tabs {
                    let effective = tab.wrap_override.unwrap_or(value);
                    tab.editor.borrow_mut().set_word_wrap(effective);
                }
                self.persist_settings();
                Task::none()
            }
            // P132：缩进参考线 / 右缘标尺——全标签页即时生效（纯绘制开关）
            Message::SettingsIndentGuidesToggled(value) => {
                self.settings.indent_guides = value;
                for tab in &self.tabs {
                    tab.editor.borrow_mut().set_indent_guides(value);
                }
                self.persist_settings();
                Task::none()
            }
            // P322：粘贴缩进对齐——纯偏好，不碰渲染层也不碰文档模型，
            // 所以只写设置并落盘；生效点在 `Message::Pasted` 那一个入口。
            Message::SettingsPasteAlignIndentToggled(value) => {
                self.settings.paste_align_indent = value;
                self.persist_settings();
                Task::none()
            }
            // P449（路线图 B11）：打字自动补齐括号——与上一条同口径：纯偏好，
            // 不碰渲染层也不碰文档模型，生效点在 `apply_edit` 的 TypedPair 臂，
            // 所以不往每页 EditorCore 镜像一份（镜像就是第二份真值）
            Message::SettingsAutoPairToggled(value) => {
                self.settings.auto_pair_brackets = value;
                self.persist_settings();
                Task::none()
            }
            // P458（语言适配档5）：回车补一档——与上一条同口径：纯偏好，生效点在
            // `apply_edit` 的 `E::Enter` 臂，不往每页 EditorCore 镜像。
            // 关着时那一臂走的是 `editor.enter()`，与引入本功能前逐字节相同。
            Message::SettingsSmartIndentToggled(value) => {
                self.settings.smart_indent = value;
                self.persist_settings();
                Task::none()
            }
            // B12：变更历史边条——纯绘制开关，与参考线同口径全标签页即时生效。
            // `set_change_strip(false)` 会清缓存，所以"关→开"之间发生过保存
            // 也不会吐旧标记。
            Message::SettingsChangeStripToggled(value) => {
                self.settings.change_history_strip = value;
                for tab in &self.tabs {
                    tab.editor.borrow_mut().set_change_strip(value);
                }
                self.persist_settings();
                Task::none()
            }
            Message::SettingsEdgeColumnDelta(delta) => {
                let next = (self.settings.edge_column as i32 + delta)
                    .clamp(0, editpad_core::settings::MAX_EDGE_COLUMN as i32)
                    as u32;
                self.settings.edge_column = next;
                for tab in &self.tabs {
                    tab.editor.borrow_mut().set_edge_column(next);
                }
                self.persist_settings();
                Task::none()
            }
            // M2/I1/I2：缩进偏好——写配置、落盘，并把解析后的页面生效值下发给
            // 所有已开页；只改 EditorCore 的设置字段，不碰文档/脏态/撤销栈/渲染。
            Message::SettingsTabWidthDelta(delta) => {
                use editpad_core::settings::{MAX_TAB_WIDTH, TAB_WIDTH_AUTO};
                let next = (self.settings.tab_width as i32 + delta)
                    .clamp(TAB_WIDTH_AUTO as i32, MAX_TAB_WIDTH as i32)
                    as u8;
                self.settings.tab_width = next;
                self.sync_tab_settings_to_tabs();
                // 落盘成功才报档位；失败时 persist_settings 已写错误，不能盖掉。
                if self.persist_settings() {
                    let shown = if next == TAB_WIDTH_AUTO {
                        self.t(editpad_core::Key::TabBehaviorAuto).to_owned()
                    } else {
                        next.to_string()
                    };
                    let hint = format!("{}{shown}", self.t(editpad_core::Key::StTabWidthFeedback));
                    self.set_status(hint);
                }
                Task::none()
            }
            Message::SettingsTabBehaviorCycled => {
                self.settings.tab_behavior = self.settings.tab_behavior.next();
                self.sync_tab_settings_to_tabs();
                if self.persist_settings() {
                    let label = self.t(match self.settings.tab_behavior {
                        editpad_core::settings::TabBehavior::Auto => {
                            editpad_core::Key::TabBehaviorAuto
                        }
                        editpad_core::settings::TabBehavior::Tabs => {
                            editpad_core::Key::TabBehaviorTabs
                        }
                        editpad_core::settings::TabBehavior::Spaces => {
                            editpad_core::Key::TabBehaviorSpaces
                        }
                    });
                    let hint = format!(
                        "{}{label}",
                        self.t(editpad_core::Key::StTabBehaviorFeedback)
                    );
                    self.set_status(hint);
                }
                Task::none()
            }
            // P316 同款包装：命令只做「取下一档」再交回既有设置臂，
            // 落盘与范围规则只有一处实现。
            Message::CycleTabWidth => {
                let next = editpad_core::settings::next_common_tab_width(self.settings.tab_width);
                let delta = next as i32 - self.settings.tab_width as i32;
                self.update(Message::SettingsTabWidthDelta(delta))
            }
            Message::CycleTabBehavior => self.update(Message::SettingsTabBehaviorCycled),
            Message::HotkeyCaptureStarted(id) => {
                self.hotkey_capture = Some(id);
                let lang = self.lang();
                let name = HOTKEY_ACTIONS
                    .iter()
                    .find(|a| a.id == id)
                    .map(|a| a.desc.text(lang))
                    .unwrap_or("");
                self.set_status(editpad_core::fmt_wrapped(
                    lang,
                    editpad_core::Key::StHotkeyCapturePromptPrefix,
                    name,
                    editpad_core::Key::StHotkeyCapturePromptSuffix,
                ));
                Task::none()
            }
            Message::HotkeyCaptureKey(combo) => self.commit_hotkey_capture(combo),
            Message::HotkeyCaptureCancel => {
                self.hotkey_capture = None;
                self.clear_status();
                Task::none()
            }
            Message::HotkeysResetAll => {
                self.settings.hotkeys.clear();
                let saved = self.persist_settings();
                self.hotkey_capture = None;
                if saved {
                    self.set_status(self.t(editpad_core::Key::StHotkeysDefault).to_owned());
                }
                Task::none()
            }
            // ---------- 外观 ----------
            Message::ThemeToggled => {
                // 快捷切换始终落到显式浅/深，不把用户困在“跟随系统”的循环里
                let target_dark = !self.dark_mode;
                self.settings.set_theme(target_dark);
                self.persist_settings();
                self.refresh_theme();
                Task::none()
            }
            // 设置页主题按钮：浅色 → 深色 → 跟随系统
            Message::ThemePreferenceToggled => {
                let next = match self.settings.theme.as_str() {
                    editpad_core::settings::THEME_LIGHT => editpad_core::settings::THEME_DARK,
                    editpad_core::settings::THEME_DARK => editpad_core::settings::THEME_SYSTEM,
                    _ => editpad_core::settings::THEME_LIGHT,
                };
                self.settings.set_theme_mode(next);
                self.persist_settings();
                self.refresh_theme();
                Task::none()
            }
            Message::SystemThemeChanged(mode) => {
                self.system_dark = matches!(mode, iced::theme::Mode::Dark);
                if self.settings.is_system() {
                    self.refresh_theme();
                }
                Task::none()
            }
            Message::HighContrastChanged(colors) => {
                self.high_contrast = colors;
                self.refresh_theme();
                Task::none()
            }
            Message::ReduceMotionChanged(reduce) => {
                self.reduce_motion = reduce;
                self.refresh_theme();
                Task::none()
            }
            // P155：界面语言选择（下拉框）——与 P154 的循环按钮同一条链路，
            // 只多一层「目标语言」入参。三件事一起发生：界面**文案**换语言
            // （view 层每帧按 `Settings.language` 取文，无需额外失效）、
            // UI 字体族重解析、设置落盘。已选中同一语言 = no-op。
            Message::LanguageOptionSelected(opt) => {
                if opt.lang == self.settings.language {
                    return Task::none();
                }
                self.apply_language(opt.lang);
                Task::none()
            }
            // P154 兼容入口：循环切换（下拉框上线后仅测试路径使用）
            Message::LanguageToggled => {
                let cur = self.settings.language;
                let next = editpad_core::Lang::ALL
                    .iter()
                    .copied()
                    .cycle()
                    .skip_while(|l| *l != cur)
                    .nth(1)
                    .unwrap_or(editpad_core::Lang::ZhCn);
                self.apply_language(next);
                Task::none()
            }
            // P134（C7）：全局默认字号（设置步进器入口）——「跟随全局」
            // 的页全部生效；有本页覆盖的页保持其覆盖
            Message::FontSizeDelta(delta) => {
                let next = editor::normalize_font_size(self.display_font_size() + delta);
                self.settings.font_size = next;
                self.persist_settings();
                for tab in &self.tabs {
                    if tab.font_size_override.is_none() {
                        tab.editor.borrow_mut().set_font_size(next);
                    }
                }
                Task::none()
            }
            // P313：字号复位（Ctrl+Shift+0 与「查看 → 重置缩放」同一个入口）。
            // 增量只有运行期知道，故复用上面那条全局链路而不复制它的循环
            Message::ZoomResetDefault => {
                let delta = editor::FONT_SIZE_DEFAULT - self.display_font_size();
                self.update(Message::FontSizeDelta(delta))
            }
            // ---------- P316：三条无默认键的翻转（菜单与命令面板共用入口） ----------
            // 只做"读现值取反"再交回既有那条带参消息——落盘、下发、状态栏
            // 反馈全部留在原处一份实现，不在这里重抄一遍
            Message::ToggleWordWrap => {
                let next = !self.settings.word_wrap;
                self.update(Message::SettingsWordWrapToggled(next))
            }
            Message::ToggleWhitespace => {
                let next = !self.settings.show_whitespace;
                self.update(Message::SettingsShowWhitespaceToggled(next))
            }
            Message::ToggleLineEndings => {
                let next = !self.settings.show_line_endings;
                self.update(Message::SettingsShowLineEndingsToggled(next))
            }
            // ---------- P134：每页显示覆盖（C7） ----------
            Message::TabFontSizeDelta(delta) => {
                // Ctrl+滚轮：当前页覆盖字号——不动全局默认、不落盘
                //（随会话快照保存）；normalize 与全局链路同一 clamp 规则
                let cur = self
                    .tab()
                    .font_size_override
                    .unwrap_or(self.settings.font_size);
                let next = editor::normalize_font_size(cur + delta);
                let tab = self.tab_mut();
                tab.font_size_override = Some(next);
                tab.editor.borrow_mut().set_font_size(next);
                self.set_status(format!(
                    "{}{next:.0}{}{:.0}{}",
                    self.t(editpad_core::Key::StTabFontSizePrefix),
                    self.t(editpad_core::Key::StTabFontSizeMiddle),
                    self.settings.font_size,
                    self.t(editpad_core::Key::StTabFontSizeSuffix)
                ));
                Task::none()
            }
            Message::TabFontSizeReset => {
                let global = editor::normalize_font_size(self.settings.font_size);
                // 无本页覆盖时字号本来就是这个全局值：什么都没重置，不能回
                // 「已重置」。命令面板与自赋热键没有菜单项的 disabled 闸，旧
                // 实现会在这条可达路径上谎报成功；如实报告当前跟随值即可。
                if self.tab().font_size_override.is_none() {
                    self.set_status(format!(
                        "{}{global:.0}",
                        self.t(editpad_core::Key::StTabFontAlreadyGlobal)
                    ));
                    return Task::none();
                }
                let tab = self.tab_mut();
                tab.font_size_override = None;
                tab.editor.borrow_mut().set_font_size(global);
                self.set_status(format!(
                    "{}{global:.0}",
                    self.t(editpad_core::Key::StTabFontReset)
                ));
                Task::none()
            }
            Message::TabWrapOverrideToggled => {
                // 三态循环：跟随全局 → 本页开 → 本页关 → 跟随全局
                let next = match self.tab().wrap_override {
                    None => Some(true),
                    Some(true) => Some(false),
                    Some(false) => None,
                };
                let effective = next.unwrap_or(self.settings.word_wrap);
                let tab = self.tab_mut();
                tab.wrap_override = next;
                tab.editor.borrow_mut().set_word_wrap(effective);
                // 命令面板与自赋热键没有菜单勾选可看：每次真实切换都把
                // 落入的那一档写进状态栏，三种文案复用菜单既有键。
                let hint = self.t(match next {
                    None => editpad_core::Key::MenuTabWrapFollow,
                    Some(true) => editpad_core::Key::MenuTabWrapOn,
                    Some(false) => editpad_core::Key::MenuTabWrapOff,
                });
                self.set_status(hint.to_owned());
                Task::none()
            }
            // ---------- 设置弹窗（P27） ----------
            Message::SettingsToggled => {
                // busy（加载/保存中）禁开，与工具栏其余按钮同一守卫语义
                if self.busy {
                    return Task::none();
                }
                if self.settings_visible {
                    // P367：关弹窗走唯一出口（连带作废录键态），别在这里各写一遍
                    self.close_settings_dialog();
                    // P47：关弹窗顺带清搜索词，下次打开回到分类浏览
                    self.settings_search.clear();
                    return Task::none();
                }
                self.settings_visible = true;
                // 第 64 轮用户点单：每次进入设置默认落在第一分类，
                // 不记忆上次浏览位置（P51 撤销）
                self.settings_page = SettingsPage::default();
                // P151 那把钥匙：弹窗一开就把键盘焦点交给搜索框。缺这一句时
                // 焦点仍在正文，打进去的字经 `listen_with` 的 `Status::Ignored`
                // → 热键表 → `EditOp::InsertText`＝用户以为在搜设置项，实际在改文档。
                self.focus_text_field(crate::view::settings_search_widget_id())
            }
            // P47：侧栏分类导航——点分类即离开搜索态（同款语义）。
            // 第 64 轮用户点单：分类位置不再持久化（P51 撤销），每次打开
            // 设置都回到第一分类；弹窗打开期间导航照常。
            Message::SettingsPageSelected(page) => {
                self.settings_page = page;
                self.settings_search.clear();
                Task::none()
            }
            Message::SettingsSearchChanged(query) => {
                self.settings_search = query;
                Task::none()
            }
            Message::SettingsAutosaveToggled(value) => {
                self.settings.autosave_enabled = value;
                let autosave = if value {
                    // 关闭时只作废旧代次、把 inflight 槽位留给旧任务醒来解除；
                    // 若用户立刻重新开启，旧任务还带着原来那段长睡眠，旧开启
                    // 分支见 inflight=true 就不排新任务，关掉再打开仍要等旧防抖
                    // 睡满。这里先释放 owner 已落后于当前代次的陈旧槽位：它的
                    // 任务注定 Superseded，放掉后新任务可立即按当前延时排上；
                    // owner 仍等于当前代次的真实在途任务不动（避免重叠）。
                    for tab in &mut self.tabs {
                        let stale_owner = tab.autosave_inflight
                            && tab.autosave_inflight_gen.is_some_and(|owner| {
                                owner != tab.autosave_gen.load(std::sync::atomic::Ordering::Relaxed)
                            });
                        if stale_owner {
                            tab.autosave_inflight = false;
                            tab.autosave_inflight_gen = None;
                        }
                    }
                    // 反向缺口：关闭期间编辑出来的脏页在重新开启时必须立即
                    // 起身排一轮防抖。旧实现只改字段+落盘，协助用户“停手后
                    // 自动保存”的任务要等下一次编辑才排；用户开启后就此停手
                    // ＝已命名未保存正文永远停在内存。
                    self.maybe_schedule_autosave()
                } else {
                    // 关闭＝立刻撤销**已经睡下**的防抖保存：旧实现只改开关，
                    // 在途任务醒来仍按调度时旧代次写盘并清脏，等于用户刚关掉
                    // 自动保存，它还在替他把旧快照覆写回磁盘。推进每页代次，
                    // 醒来走 Superseded；Superseded 的 maybe_schedule_autosave
                    // 见开关已关不会再排。
                    for tab in &mut self.tabs {
                        tab.invalidate_autosave();
                    }
                    Task::none()
                };
                self.persist_settings();
                autosave
            }
            Message::SettingsAutosaveDelayDelta(delta) => {
                let next = (self.settings.autosave_delay_secs as i64 + delta as i64).clamp(
                    editpad_core::settings::MIN_AUTOSAVE_DELAY_SECS as i64,
                    editpad_core::settings::MAX_AUTOSAVE_DELAY_SECS as i64,
                ) as u32;
                let changed = next != self.settings.autosave_delay_secs;
                self.settings.autosave_delay_secs = next;
                self.persist_settings();
                if !changed || !self.settings.autosave_enabled {
                    return Task::none();
                }
                // 已经睡下的旧任务带着旧 delay：延长时它会提前落盘，缩短时
                // 它仍按旧长睡眠。让出槽位并作废旧代次，立即按新延时重排；
                // 旧任务迟到的回报凭 my_gen 对不上而被忽略，不会清掉新任务。
                let mut replaced = false;
                for tab in &mut self.tabs {
                    if tab.autosave_inflight {
                        tab.invalidate_autosave();
                        tab.autosave_inflight = false;
                        tab.autosave_inflight_gen = None;
                        replaced = true;
                    }
                }
                if replaced {
                    self.maybe_schedule_autosave()
                } else {
                    Task::none()
                }
            }
            Message::SettingsRememberRecentToggled(value) => {
                self.settings.remember_recent_files = value;
                // P20：关闭开关即清空存量列表（只关开关不清数据等于没关）
                if !value {
                    self.settings.clear_recent_files();
                }
                self.persist_settings();
                Task::none()
            }
            Message::SettingsSnapshotsToggled(value) => {
                self.settings.enable_snapshots = value;
                self.persist_settings();
                Task::none()
            }
            // 文件历史：关开关只停新捕获，**不清空**已有历史；
            // 删除历史只走独立的「清空全部历史」确认。
            Message::SettingsFileHistoryToggled(value) => {
                self.settings.enable_file_history = value;
                self.persist_settings();
                Task::none()
            }
            // 第 64 轮 ⑭：备份模式三态循环（none→simple→timestamped）
            Message::SettingsBackupModeToggled => {
                use editpad_core::settings::{
                    BACKUP_MODE_NONE, BACKUP_MODE_SIMPLE, BACKUP_MODE_TIMESTAMPED,
                };
                self.settings.backup_mode = if self.settings.backup_mode == BACKUP_MODE_SIMPLE {
                    BACKUP_MODE_TIMESTAMPED
                } else if self.settings.backup_mode == BACKUP_MODE_TIMESTAMPED {
                    BACKUP_MODE_NONE
                } else {
                    BACKUP_MODE_SIMPLE
                }
                .to_owned();
                if self.persist_settings() {
                    self.set_status(match self.settings.backup_mode.as_str() {
                        BACKUP_MODE_SIMPLE => {
                            self.t(editpad_core::Key::StBackupSimpleShort).to_owned()
                        }
                        BACKUP_MODE_TIMESTAMPED => self
                            .t(editpad_core::Key::StBackupTimestampedShort)
                            .to_owned(),
                        _ => self.t(editpad_core::Key::StBackupOffShort).to_owned(),
                    });
                }
                Task::none()
            }
            Message::SettingsRememberSessionToggled(value) => {
                self.settings.remember_session = value;
                self.persist_settings();
                Task::none()
            }
            Message::SettingsExitModeToggled => {
                use editpad_core::settings::{EXIT_MODE_ASK, EXIT_MODE_SNAPSHOT};
                self.settings.exit_mode = if self.settings.exit_mode == EXIT_MODE_SNAPSHOT {
                    EXIT_MODE_ASK
                } else {
                    EXIT_MODE_SNAPSHOT
                }
                .to_string();
                self.persist_settings();
                Task::none()
            }
            Message::SettingsIntervalDelta(delta) => {
                let next = (self.settings.snapshot_interval_secs as i64 + delta as i64).clamp(
                    editpad_core::settings::MIN_SNAPSHOT_INTERVAL_SECS as i64,
                    editpad_core::settings::MAX_SNAPSHOT_INTERVAL_SECS as i64,
                ) as u32;
                self.settings.snapshot_interval_secs = next;
                self.persist_settings();
                Task::none()
            }
            // ---------- 字体选择（P34） ----------
            Message::SettingsFontSelected(name) => {
                // 名字来自启动期枚举清单，必然可解析；仍走统一解析保持
                // 「设置值 ↔ 生效值」同源（清单为空的异常环境会回退默认）
                self.settings.set_font_family(Some(name));
                self.active_font_family = effective_font_family(
                    self.settings.font_family.as_deref(),
                    &self.available_fonts,
                )
                .map(leak_font_family);
                self.persist_settings();
                Task::none()
            }
            Message::SettingsFontReset => {
                self.settings.set_font_family(None);
                self.active_font_family = None;
                self.persist_settings();
                Task::none()
            }
            Message::FontFilterChanged(filter) => {
                self.font_filter = filter;
                Task::none()
            }
            Message::CopyDiagnosticsRequested => {
                let report = crate::diagnostics::report(self.diagnostics_dir().as_deref());
                self.set_status(self.t(editpad_core::Key::StDiagnosticsCopied).to_owned());
                self.clip_write(report)
            }
            Message::OpenLogFolderRequested => {
                let Some(dir) = self.diagnostics_dir() else {
                    self.set_status_error(
                        self.t(editpad_core::Key::StLogFolderUnavailable).to_owned(),
                    );
                    return Task::none();
                };
                if std::fs::create_dir_all(&dir).is_err()
                    || super::open_external(&dir.to_string_lossy()).is_err()
                {
                    self.set_status_error(
                        self.t(editpad_core::Key::StLogFolderUnavailable).to_owned(),
                    );
                } else {
                    self.set_status(self.t(editpad_core::Key::StLogFolderOpened).to_owned());
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }
}
