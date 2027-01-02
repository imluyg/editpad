//! 浮层与菜单渲染：标签右键菜单、顶部菜单栏与各下拉菜单、命令面板、
//! 列编辑器对话框、状态栏弹出菜单。
//!
//! （P159 自 view.rs 的 impl 块拆出，纯移动零行为变更。）

use super::*;
use iced::widget::column;

/// P319：剪贴板历史条目在面板里显示多少个字符（超出补省略号）。
/// 与命令面板 detail 的 48 字符截断同一族：展示侧封顶，存储侧不截断。
const CLIP_PREVIEW_CHARS: usize = 60;

/// P155：菜单项文案组装——「（✓ ）<当前语言的主标签>  <键位提示>」。
///
/// 键位提示（`Ctrl+S` 之类）是**快捷键字面量**，不随界面语言变化，
/// 故与翻译无关；勾选前缀按开关态决定。抽出这一处是为了让菜单项
/// 在两种语言下排版一致（标签与键位之间恒为两个空格）。
/// P308 起菜单栏与正文右键菜单共用。
fn item_label(
    lang: editpad_core::Lang,
    key: editpad_core::Key,
    checked: bool,
    combo: Option<&str>,
) -> String {
    let mut s = String::with_capacity(48);
    if checked {
        s.push_str("✓ ");
    }
    s.push_str(key.text(lang));
    if let Some(combo) = combo {
        s.push_str("  ");
        s.push_str(combo);
    }
    s
}

impl Editpad {
    /// 菜单项的键位提示走**生效值**：用户重映射到别的键后立刻显示新键，
    /// 旧默认键已让出、不再出现在菜单里；动作没有默认键且尚未赋值时无后缀。
    /// 口径与命令面板键位列、设置热键页、运行期分发共用 `effective_combos`。
    pub(crate) fn action_item_label(
        &self,
        key: editpad_core::Key,
        checked: bool,
        action_id: &str,
    ) -> String {
        let combo = crate::hotkeys::primary_effective_combo(&self.settings.hotkeys, action_id);
        item_label(self.lang(), key, checked, combo.as_deref())
    }
    /// P39：标签右键菜单浮层——整窗透明背板（点击即收起）+ 锚在指针
    /// 位置、贴边钳制后的菜单卡片。opaque 双层防穿透：背板捕获菜单外
    /// 点击不落到正文，卡片捕获卡片内空白处点击不触发背板关闭。
    /// P43：卡片高度按窗口钳制（小窗口不溢出、不盖满全屏），内容超高
    /// 时内部滚动——与设置弹窗同款适配策略。
    pub(super) fn context_menu_overlay(&self, idx: usize) -> Element<'_, Message> {
        let vh = self.viewport_size.1;
        let card_h = ctx_menu_card_h(vh);
        let (ax, ay) = clamp_menu_anchor(self.menu_anchor, self.viewport_size, CTX_MENU_W, card_h);
        let card = opaque(
            // P56：宽度必须定宽 CTX_MENU_W——P46 的 Shrink 修法在 iced
            // 布局下不成立（Fill 子控件在 Shrink 测量中会撑到窗口宽，
            // 用户截图实测卡片 ~970px）；定宽与贴边钳制共用同一常量，
            // 估宽即实宽，不再有漂移
            container(
                scrollable(self.tab_context_panel(idx))
                    .height(card_h)
                    .width(CTX_MENU_W),
            )
            .padding(4)
            .style(popup_card_style),
        );
        mouse_area(
            container(card)
                .width(Fill)
                .height(Fill)
                .align_x(iced::alignment::Horizontal::Left)
                .align_y(iced::alignment::Vertical::Top)
                .padding(Padding {
                    top: ay,
                    right: 0.0,
                    bottom: 0.0,
                    left: ax,
                }),
        )
        .on_press(Message::TabContextMenuClosed)
        .on_right_press(Message::TabContextMenuClosed)
        .into()
    }
    /// P308：正文右键菜单浮层——背板、锚点钳制、卡片样式与标签右键菜单
    /// 完全同款（同一套 `menu_anchor` / `clamp_menu_anchor` / 高度适配）。
    pub(super) fn editor_context_menu_overlay(&self) -> Element<'_, Message> {
        let vh = self.viewport_size.1;
        let card_h = ctx_menu_card_h(vh);
        let (ax, ay) = clamp_menu_anchor(self.menu_anchor, self.viewport_size, CTX_MENU_W, card_h);
        let card = opaque(
            container(
                scrollable(self.editor_context_panel())
                    .height(card_h)
                    .width(CTX_MENU_W),
            )
            .padding(4)
            .style(popup_card_style),
        );
        mouse_area(
            container(card)
                .width(Fill)
                .height(Fill)
                .align_x(iced::alignment::Horizontal::Left)
                .align_y(iced::alignment::Vertical::Top)
                .padding(Padding {
                    top: ay,
                    right: 0.0,
                    bottom: 0.0,
                    left: ax,
                }),
        )
        .on_press(Message::EditorContextMenuClosed)
        .on_right_press(Message::EditorContextMenuClosed)
        .into()
    }

    /// 菜单里「这一页允许改写吗」的唯一判据：busy 或未解锁只读都算不许。
    /// 收成一份是因为本仓反复出事的形状就是「两把尺子各守一头」——正文右键菜单
    /// 与状态栏行尾弹菜单问的是同一件事，必须同一个答案。
    pub(crate) fn menu_writable(&self) -> bool {
        !self.busy && !self.cur_handle.borrow().read_only
    }

    /// 行尾弹菜单里「转换为 `target`」这一项该不该灰掉：这一页不许改写才灰。
    /// 抽成方法是为了让 headless 用例能把三态列表格。
    ///
    /// ⚠️ 改前这里还多问一句 `doc.line_ending() == target`（＝主导那一档）而把它
    /// 灰掉，理由是「转换无处可转」。那条预测对**混合行尾**的文件是错的：主导是
    /// CRLF 而夹着几行 LF 的文件恰恰最需要〔转换为 CRLF〕，而这一项被永久灰掉＝
    /// 用户唯一能清掉那几个散行 LF 的办法是先转 LF 再转回来。判"有没有可转的东西"
    /// 是汇点的活（`update/file.rs` 拿 `normalize` 的产物与正文逐字比对），
    /// 面侧不预测：点下去真无处可转时它会如实报「已是 X」，比一颗永远按不动的
    /// 按钮诚实。
    ///
    /// 它盯不到「有人在 [`Self::eol_menu_overlay`] 里绕过它另写一个判据」——
    /// 叠层里的按钮 `ViewTree::click` 打不到（设施边界见 `tests/bookmarks_panel.rs`
    /// 的 `open_panel_renders_one_row_area_per_listed_bookmark` 注释，同 P259 在
    /// `tests/chrome.rs` 里申报的那半），逐条点击的接线留手测。
    pub(crate) fn eol_item_disabled(&self, _target: editpad_core::LineEnding) -> bool {
        !self.menu_writable()
    }

    /// P308：正文右键菜单面板。菜单项一律经 [`Message::EditorCtxCommand`]
    /// 转交**既有**消息（零新编辑逻辑）：busy 时全灰，只读页只留纯读取与导航项
    /// （判据 [`Self::menu_writable`]）。文案全部复用既有语言键
    /// （`Menu*` 与 `Hk*` 两族），不新增 i18n 条目。
    ///
    /// ⚠️ 旧注释写的「守卫口径与菜单栏一致」**不成立**：[`Self::menubar_panel`]
    /// 只判 `busy`，同一句动作在菜单栏里是亮着的（按下去由 `apply_edit` 总闸拒收
    /// ⇒ 不改数据，只是两处观感不一致）。菜单栏那一片置灰按「改内容／纯导航」
    /// 分族还没做，登记在台账。
    pub(super) fn editor_context_panel(&self) -> Element<'_, Message> {
        use editpad_core::Key as K;
        let uipx = editor::ui_font_px();
        let uifont = self.ui_font();
        let lang = self.lang();
        let interactive = !self.busy;
        // 只读页：改内容与撤销/重做一律拒收（与 Ctrl+R 的拒绝口径一致）
        let writable = self.menu_writable();
        let named = self.tab().path.is_some();
        let hits = self.cur_handle.borrow().has_find_hits();
        let item = |label: String, msg: Option<Message>| {
            button(container(text(label).size(uipx).font(uifont)).width(Fill))
                .width(Fill)
                .padding([5, 10])
                .style(chrome_menu_item_style)
                .on_press_maybe(msg)
        };
        // 菜单项 = 「收起自身 + 转交」，故每项只需包一层
        let cmd = |msg: Message| Some(Message::EditorCtxCommand(Box::new(msg)));
        let edit = |op: crate::editor::EditOp| cmd(Message::Edit(op));
        column![
            item(
                self.action_item_label(K::MenuUndo, false, "undo"),
                edit(EditOp::Undo).filter(|_| writable)
            ),
            item(
                self.action_item_label(K::MenuRedo, false, "redo"),
                edit(EditOp::Redo).filter(|_| writable)
            ),
            rule::horizontal(1),
            item(
                self.action_item_label(K::MenuCut, false, "cut"),
                cmd(Message::CutRequested).filter(|_| writable)
            ),
            item(
                self.action_item_label(K::MenuCopy, false, "copy"),
                cmd(Message::CopyRequested).filter(|_| interactive)
            ),
            item(
                self.action_item_label(K::MenuPaste, false, "paste"),
                cmd(Message::PasteRequested).filter(|_| writable)
            ),
            item(
                self.action_item_label(K::MenuSelectAll, false, "select_all"),
                edit(EditOp::SelectAll).filter(|_| interactive)
            ),
            rule::horizontal(1),
            item(
                self.action_item_label(K::HkDelLine, false, "del_line"),
                edit(EditOp::DeleteLines).filter(|_| writable)
            ),
            item(
                self.action_item_label(K::HkDupLine, false, "dup_line"),
                edit(EditOp::DuplicateLines).filter(|_| writable)
            ),
            item(
                self.action_item_label(K::MenuToggleComment, false, "toggle_line_comment"),
                edit(EditOp::ToggleLineComment).filter(|_| writable)
            ),
            item(
                self.action_item_label(K::HkBookmarkToggle, false, "bookmark_toggle"),
                edit(EditOp::ToggleBookmark).filter(|_| interactive)
            ),
            rule::horizontal(1),
            item(
                self.action_item_label(K::MenuFind, false, "find"),
                cmd(Message::FindToggled).filter(|_| interactive)
            ),
            item(
                self.action_item_label(K::MenuGoto, false, "goto"),
                cmd(Message::GotoToggled).filter(|_| interactive)
            ),
            // P312（C11）：跳转历史。空栈时点了给一句状态栏提示（不静默）
            item(
                item_label(lang, K::MenuNavBack, false, Some("Alt+←")),
                edit(EditOp::NavBack).filter(|_| interactive)
            ),
            item(
                item_label(lang, K::MenuNavForward, false, Some("Alt+→")),
                edit(EditOp::NavForward).filter(|_| interactive)
            ),
            item(
                self.action_item_label(K::FifTitle, false, "find_in_files"),
                cmd(Message::FindInFilesToggled).filter(|_| interactive)
            ),
            // P310（A6）：命中↔书签联动。只在有命中时放行（否则点了只会
            // 得到一句「当前没有查找命中」，不如直接灰掉）
            item(
                self.action_item_label(K::MenuMarkHitLines, false, "mark_hit_lines"),
                edit(EditOp::MarkHitLinesAsBookmarks).filter(|_| interactive && hits)
            ),
            item(
                self.action_item_label(K::MenuCopyHitLines, false, "copy_hit_lines"),
                edit(EditOp::CopyHitLines).filter(|_| interactive && hits)
            ),
            rule::horizontal(1),
            item(
                self.action_item_label(K::TabCopyPath, false, "copy_file_path"),
                cmd(Message::CopyFilePath(None)).filter(|_| interactive && named)
            ),
        ]
        .spacing(2)
        .padding([4, 6])
        .into()
    }

    /// 菜单栏浮层：整窗透明背板 + 锚在触发按钮槽位下方的卡片。
    ///
    /// 第 70 轮修订（用户反馈「弹窗会移动」）：
    /// * 锚点读**展开瞬间冻结**的 menubar_anchor，且 x 对齐到按钮槽位
    ///   左缘（menubar_slot_idx 反推）——同一菜单无论点按钮哪个部位、
    ///   展开期间鼠标怎么动，浮层位置恒定；
    /// * 背板 on_move 跟踪指针 + on_press 时若落在菜单栏条带内 → 视为
    ///   点击另一菜单（MenuToggled 切换，主流横移手感），否则收起。
    pub(super) fn menubar_overlay(&self, idx: usize) -> Element<'_, Message> {
        const W: f32 = 240.0;
        let card_h = ctx_menu_card_h(self.viewport_size.1).min(380.0);
        // 锚点 x 对齐到按钮槽位左缘；反推越界（正常不会发生：展开的 idx 就
        // 来自同一个锚点）时退回本菜单自身的槽位
        let slot = menubar_slot_idx(self.menubar_anchor.0).unwrap_or(idx);
        let slot_x = MENU_BAR_LEFT + slot as f32 * MENU_SLOT_W;
        let (ax, ay) = clamp_menu_anchor((slot_x, MENU_BAR_H), self.viewport_size, W, card_h);
        let ay = ay.max(MENU_BAR_H); // 永不遮住菜单栏本身
        let card = opaque(
            container(scrollable(self.menubar_panel(idx)).width(W).height(card_h))
                .padding(4)
                .style(popup_card_style),
        );
        mouse_area(
            container(card)
                .width(Fill)
                .height(Fill)
                .align_x(iced::alignment::Horizontal::Left)
                .align_y(iced::alignment::Vertical::Top)
                .padding(Padding {
                    top: ay,
                    right: 0.0,
                    bottom: 0.0,
                    left: ax,
                }),
        )
        .on_move(Message::MenubarHovered)
        .on_press(Message::MenubarPressed)
        .into()
    }
    /// 第 `idx` 个菜单的面板内容。全部复用既有消息（零新编辑逻辑）；
    /// 守卫口径与原工具栏按钮一致（busy / dirty / is_markdown）。
    pub(super) fn menubar_panel(&self, idx: usize) -> Element<'_, Message> {
        let uipx = editor::ui_font_px();
        let uifont = self.ui_font();
        let interactive = !self.busy;
        let item = |label: String, msg: Option<Message>| {
            button(container(text(label).size(uipx).font(uifont)).width(Fill))
                .width(Fill)
                .padding([5, 10])
                .style(chrome_menu_item_style)
                // 统一包一层：先收起菜单再执行。右键菜单早有 EditorCtxCommand
                // 这个唯一出口，顶部菜单此前把裸消息直接发下去，弹窗后面的
                // 菜单就留在原处（关闭弹窗后还挡着一次点击）。
                .on_press_maybe(msg.map(|m| Message::MenubarCommand(Box::new(m))))
        };
        // P155：菜单项文案组装见 [`item_label`]（P308 起正文右键菜单共用）。
        let lang = self.lang();
        let sep = || rule::horizontal(1);
        let is_markdown =
            self.cur_handle.borrow().highlight_syntax_name().as_deref() == Some("Markdown");
        // P310：命中↔书签两条菜单项的放行判据
        let hits = self.cur_handle.borrow().has_find_hits();
        let mut panel = column![].spacing(2).padding([4, 6]);
        match idx {
            // ---------- 文件 ----------
            0 => {
                panel = panel
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuNew, false, "new_tab"),
                        interactive.then_some(Message::NewTab),
                    ))
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuOpen, false, "open"),
                        interactive.then_some(Message::OpenRequested),
                    ))
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuSave, false, "save"),
                        (interactive && self.tab().dirty).then_some(Message::SaveRequested),
                    ))
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuSaveAs, false, "save_as"),
                        interactive.then_some(Message::SaveAsRequested),
                    ))
                    // P402：全部保存（任一页置脏时才可点；未命名页在汇总里点名）
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuSaveAll, false, "save_all"),
                        (interactive && self.tabs.iter().any(|t| t.dirty))
                            .then_some(Message::SaveAllRequested),
                    ))
                    // 本地文件历史：仅当前页有路径且本窗口提供存储时可点。
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::HkFileHistory,
                            false,
                            "file_history",
                        ),
                        (interactive
                            && self.tab().path.is_some()
                            && self.file_history_store().is_some())
                        .then_some(Message::PaletteToggled(
                            crate::state::PaletteMode::FileHistory,
                        )),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::HkFileRestorePrevious,
                            false,
                            "file_restore_previous",
                        ),
                        (interactive
                            && self.tab().path.is_some()
                            && self.file_history_store().is_some())
                        .then_some(Message::FileRestorePrevious),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuReopenWithEncoding,
                            false,
                            "reopen_with_encoding",
                        ),
                        (interactive && self.tab().path.is_some())
                            .then_some(Message::ReopenEncodingMenu),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::ButtonReload,
                            false,
                            "reload_from_disk",
                        ),
                        (interactive && self.tab().path.is_some())
                            .then_some(Message::ReloadFromDisk),
                    ))
                    .push(sep())
                    .push(item(
                        format!(
                            "{}{}",
                            self.action_item_label(
                                editpad_core::Key::MenuReopenClosed,
                                false,
                                "reopen_closed_tab",
                            ),
                            if self.closed_stack.is_empty() {
                                self.t(editpad_core::Key::RecentsEmpty)
                            } else {
                                ""
                            }
                        ),
                        (!self.busy && !self.closed_stack.is_empty())
                            .then_some(Message::ReopenLastClosedFile),
                    ))
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuRecents, false, "recents"),
                        interactive.then_some(Message::RecentsToggled),
                    ));
            }
            // ---------- 编辑 ----------
            1 => {
                panel = panel
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuUndo, false, "undo"),
                        interactive.then_some(Message::Edit(EditOp::Undo)),
                    ))
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuRedo, false, "redo"),
                        interactive.then_some(Message::Edit(EditOp::Redo)),
                    ))
                    .push(sep())
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuCut, false, "cut"),
                        interactive.then_some(Message::CutRequested),
                    ))
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuCopy, false, "copy"),
                        interactive.then_some(Message::CopyRequested),
                    ))
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuPaste, false, "paste"),
                        interactive.then_some(Message::PasteRequested),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuSelectAll,
                            false,
                            "select_all",
                        ),
                        interactive.then_some(Message::Edit(EditOp::SelectAll)),
                    ))
                    .push(sep())
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuFind, false, "find"),
                        interactive.then_some(Message::FindToggled),
                    ))
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuGoto, false, "goto"),
                        interactive.then_some(Message::GotoToggled),
                    ))
                    // P310（A6）：命中↔书签联动，无命中时灰掉
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuMarkHitLines,
                            false,
                            "mark_hit_lines",
                        ),
                        (interactive && hits)
                            .then_some(Message::Edit(EditOp::MarkHitLinesAsBookmarks)),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuCopyHitLines,
                            false,
                            "copy_hit_lines",
                        ),
                        (interactive && hits).then_some(Message::Edit(EditOp::CopyHitLines)),
                    ))
                    .push(sep())
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuInsertDateTime,
                            false,
                            "insert_date_time",
                        ),
                        interactive.then_some(Message::Edit(EditOp::InsertDateTime)),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuToggleComment,
                            false,
                            "toggle_line_comment",
                        ),
                        interactive.then_some(Message::Edit(EditOp::ToggleLineComment)),
                    ))
                    .push(sep())
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuColumnEditor,
                            false,
                            "column_editor",
                        ),
                        interactive.then_some(Message::ColumnEditorToggled),
                    ))
                    // P398：全角/半角互转（中文标点与代码符号的常见卫生动作）
                    .push(sep())
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuToHalfwidth,
                            false,
                            "tool_to_halfwidth",
                        ),
                        interactive.then_some(Message::Edit(EditOp::ConvertWidth(
                            editpad_core::toolkit::Width::Half,
                        ))),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuToFullwidth,
                            false,
                            "tool_to_fullwidth",
                        ),
                        interactive.then_some(Message::Edit(EditOp::ConvertWidth(
                            editpad_core::toolkit::Width::Full,
                        ))),
                    ))
                    // P399：中文排版两件（补空格、半角标点转全角）
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuCjkSpacing,
                            false,
                            "tool_cjk_spacing",
                        ),
                        interactive.then_some(Message::Edit(EditOp::SpaceCjkLatin)),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuCjkPunctuation,
                            false,
                            "tool_cjk_punct",
                        ),
                        interactive.then_some(Message::Edit(EditOp::NormalizeCjkPunctuation)),
                    ))
                    // 第 401 轮：按分隔符对齐（表格 / 键值对的列对齐）
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuAlignColumns,
                            false,
                            "tool_align_columns",
                        ),
                        interactive.then_some(Message::Edit(EditOp::AlignColumns)),
                    ))
                    // 第 403 轮：把 CSV/TSV/竖线文本转成 Markdown 表格
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuMdTable,
                            false,
                            "tool_md_table",
                        ),
                        interactive.then_some(Message::Edit(EditOp::ToMarkdownTable)),
                    ));
            }
            // ---------- 查看 ----------
            2 => {
                let step = editor::FONT_ZOOM_STEP;
                panel = panel
                    .push(item(
                        item_label(
                            lang,
                            editpad_core::Key::MenuZoomIn,
                            false,
                            Some(editpad_core::Key::ComboWheel.text(lang)),
                        ),
                        interactive.then_some(Message::FontSizeDelta(step)),
                    ))
                    .push(item(
                        item_label(
                            lang,
                            editpad_core::Key::MenuZoomOut,
                            false,
                            Some(editpad_core::Key::ComboWheel.text(lang)),
                        ),
                        interactive.then_some(Message::FontSizeDelta(-step)),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuZoomReset,
                            false,
                            "zoom_reset",
                        ),
                        interactive.then_some(Message::ZoomResetDefault),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuThemeToggle,
                            false,
                            "toggle_theme",
                        ),
                        interactive.then_some(Message::ThemeToggled),
                    ))
                    .push(sep())
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuShowWhitespace,
                            self.settings.show_whitespace,
                            "toggle_whitespace",
                        ),
                        interactive.then_some(Message::ToggleWhitespace),
                    ))
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuShowLineEndings,
                            self.settings.show_line_endings,
                            "toggle_line_endings",
                        ),
                        interactive.then_some(Message::ToggleLineEndings),
                    ))
                    // 第 73 轮 ⑯：自动换行开关（查看菜单入口，与设置页同消息）
                    // P316：三条"翻转当前态"都改走包装消息——菜单与命令面板
                    // 共用一份取反逻辑（`dispatch_action` 是纯函数拿不到现值）
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuWordWrap,
                            self.settings.word_wrap,
                            "toggle_word_wrap",
                        ),
                        interactive.then_some(Message::ToggleWordWrap),
                    ))
                    // P134（C7）：本页自动换行三态循环——跟随全局/本页开/
                    // 本页关；有覆盖时全局项旁标注（标签条目自身即状态显示）
                    .push(item(
                        match self.tab().wrap_override {
                            None => self.action_item_label(
                                editpad_core::Key::MenuTabWrapFollow,
                                false,
                                "tab_wrap_override",
                            ),
                            Some(true) => self.action_item_label(
                                editpad_core::Key::MenuTabWrapOn,
                                true,
                                "tab_wrap_override",
                            ),
                            Some(false) => self.action_item_label(
                                editpad_core::Key::MenuTabWrapOff,
                                false,
                                "tab_wrap_override",
                            ),
                        },
                        interactive.then_some(Message::TabWrapOverrideToggled),
                    ))
                    // P134（C7）：本页字号重置——仅在有覆盖时可用
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuTabFontReset,
                            false,
                            "tab_font_reset",
                        ),
                        (interactive && self.tab().font_size_override.is_some())
                            .then_some(Message::TabFontSizeReset),
                    ))
                    // 原「视图」菜单并入：MD 预览按当前语法门控（最近文件
                    // 面板与文件菜单的「最近文件」重复，不再单列）
                    .push(sep())
                    .push(item(
                        if self.preview_visible {
                            self.action_item_label(
                                editpad_core::Key::MenuPreviewClose,
                                false,
                                "markdown_preview",
                            )
                        } else {
                            self.action_item_label(
                                editpad_core::Key::MenuPreview,
                                false,
                                "markdown_preview",
                            )
                        },
                        (interactive && is_markdown).then_some(Message::PreviewToggled),
                    ))
                    // P398：文档统计（只读卡片；行数/字符/汉字/单词/段落）
                    .push(sep())
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuDocStats, false, "doc_stats"),
                        interactive.then_some(Message::StatsToggled),
                    ));
            }
            // ---------- 设置 ----------
            _ => {
                let backup_mode = match self.settings.backup_mode.as_str() {
                    editpad_core::settings::BACKUP_MODE_SIMPLE => {
                        self.t(editpad_core::Key::BackupSimpleShort)
                    }
                    editpad_core::settings::BACKUP_MODE_TIMESTAMPED => {
                        self.t(editpad_core::Key::BackupTimestampedShort)
                    }
                    _ => self.t(editpad_core::Key::BackupOff),
                };
                let backup_label = format!(
                    "{}：{backup_mode}",
                    self.t(editpad_core::Key::MenuBackupMode)
                );
                let backup_label = match crate::hotkeys::primary_effective_combo(
                    &self.settings.hotkeys,
                    "toggle_backup_mode",
                ) {
                    Some(combo) => format!("{backup_label}  {combo}"),
                    None => backup_label,
                };
                panel = panel
                    .push(item(
                        self.action_item_label(
                            editpad_core::Key::MenuOpenSettings,
                            false,
                            "open_settings",
                        ),
                        interactive.then_some(Message::SettingsToggled),
                    ))
                    .push(item(
                        backup_label,
                        interactive.then_some(Message::SettingsBackupModeToggled),
                    ))
                    .push(item(
                        self.action_item_label(editpad_core::Key::MenuManual, false, "show_help"),
                        interactive.then_some(Message::OpenManual),
                    ));
            }
        }
        panel.into()
    }
    /// 面板全部条目（未过滤）：命令模式 = 注册表全量；标签模式 = 当前
    /// 会话全部页；P319 剪贴板模式 = 会话内历史（预览 + 规模，不带全文）。
    /// title 参与模糊匹配，detail 仅展示。
    pub(crate) fn palette_all_entries(&self) -> Vec<crate::view::PaletteEntry> {
        match self.palette_mode {
            crate::state::PaletteMode::Commands => palette_commands(self.lang())
                .into_iter()
                .map(|c| PaletteEntry {
                    command_id: Some(c.id),
                    tab_index: None,
                    clip_index: None,
                    syntax_index: None,
                    encoding_index: None,
                    clears_syntax: false,
                    heading: None,
                    code_language: None,
                    history_action: None,
                    title: c.title.to_owned(),
                    detail: self.palette_combo_detail(c.id),
                })
                .collect(),
            crate::state::PaletteMode::Tabs => self
                .tabs
                .iter()
                .enumerate()
                .map(|(i, t)| PaletteEntry {
                    command_id: None,
                    tab_index: Some(i),
                    clip_index: None,
                    syntax_index: None,
                    encoding_index: None,
                    clears_syntax: false,
                    heading: None,
                    code_language: None,
                    history_action: None,
                    title: t.display_name_in(self.lang()),
                    detail: t
                        .path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| self.t(editpad_core::Key::TabUnsaved).to_owned()),
                })
                .collect(),
            // P319：会话内剪贴板历史。条目只带预览与规模——
            // 本函数每帧重建，把全文抄进条目就是每帧抄一遍全文。
            crate::state::PaletteMode::Clipboard => self
                .clip_history
                .iter()
                .enumerate()
                .map(|(i, t)| PaletteEntry {
                    command_id: None,
                    tab_index: None,
                    clip_index: Some(i),
                    syntax_index: None,
                    encoding_index: None,
                    clears_syntax: false,
                    heading: None,
                    code_language: None,
                    history_action: None,
                    title: self.clip_preview(t),
                    detail: self.clip_meta(t),
                })
                .collect(),
            // 档3：语法表。表头一条是退路（档3b），后面才是 79 门语言。
            // 数据源就是 core 那一份排序表（下标即执行参数，跨帧稳定），
            // detail 只给本页那一项标一句「当前」。
            crate::state::PaletteMode::Syntax => {
                let mut entries = vec![PaletteEntry {
                    command_id: None,
                    tab_index: None,
                    clip_index: None,
                    syntax_index: None,
                    encoding_index: None,
                    clears_syntax: true,
                    heading: None,
                    code_language: None,
                    history_action: None,
                    detail: self.syntax_override_key_note(),
                    title: self.t(editpad_core::Key::PaletteAutoSyntax).to_owned(),
                }];
                entries.extend(
                    editpad_core::available_syntax_names()
                        .into_iter()
                        .enumerate()
                        .map(|(i, name)| PaletteEntry {
                            command_id: None,
                            tab_index: None,
                            clip_index: None,
                            syntax_index: Some(i),
                            encoding_index: None,
                            clears_syntax: false,
                            heading: None,
                            code_language: None,
                            history_action: None,
                            detail: self.current_syntax_note(&name),
                            title: name,
                        }),
                );
                entries
            }
            // M1/E3：九种「按编码重新打开」目标。下标取自公开稳定表，
            // 跨帧一致；当前页有效编码标一句「当前」。
            crate::state::PaletteMode::ReopenEncoding => {
                let current = self.tab().effective_encoding();
                editpad_core::TextEncoding::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(i, enc)| PaletteEntry {
                        command_id: None,
                        tab_index: None,
                        clip_index: None,
                        syntax_index: None,
                        encoding_index: Some(i),
                        clears_syntax: false,
                        heading: None,
                        code_language: None,
                        history_action: None,
                        title: enc.label().to_owned(),
                        detail: if enc == current {
                            self.t(editpad_core::Key::PaletteCurrentSyntax).to_owned()
                        } else {
                            String::new()
                        },
                    })
                    .collect()
            }
            // 标题模式：数据源是当前预览块表的顶层标题索引；不跨页/不读旧标题。
            crate::state::PaletteMode::Headings => {
                let headings = self.palette_md_headings();
                headings
                    .into_iter()
                    .map(|h| {
                        let indent = "　".repeat(h.level.saturating_sub(1).min(5));
                        let shown = if h.title.is_empty() {
                            h.slug.clone()
                        } else {
                            h.title.clone()
                        };
                        PaletteEntry {
                            command_id: None,
                            tab_index: None,
                            clip_index: None,
                            syntax_index: None,
                            encoding_index: None,
                            clears_syntax: false,
                            heading: Some((h.block, h.slug)),
                            code_language: None,
                            history_action: None,
                            title: format!("{indent}{shown}"),
                            detail: "#".repeat(h.level),
                        }
                    })
                    .collect()
            }
            // 围栏语言模式：纯文本 + 常用语言别名，选中后写进开栏的信息串。
            crate::state::PaletteMode::CodeLang => {
                let mut entries = vec![PaletteEntry {
                    command_id: None,
                    tab_index: None,
                    clip_index: None,
                    syntax_index: None,
                    encoding_index: None,
                    clears_syntax: false,
                    heading: None,
                    code_language: Some(String::new()),
                    history_action: None,
                    title: self.t(editpad_core::Key::MdCodePlainText).to_owned(),
                    detail: "text".to_owned(),
                }];
                entries.extend(crate::md_preview::MD_CODE_LANGUAGES.iter().map(
                    |(token, label)| PaletteEntry {
                        command_id: None,
                        tab_index: None,
                        clip_index: None,
                        syntax_index: None,
                        encoding_index: None,
                        clears_syntax: false,
                        heading: None,
                        code_language: Some((*token).to_owned()),
                        history_action: None,
                        title: (*label).to_owned(),
                        detail: (*token).to_owned(),
                    },
                ));
                entries
            }
            // 文件历史：打开时现读的一份版本列表（不在渲染时读盘）。
            // 最新在前；第一条是清空此文件历史，每个版本各给「恢复」与
            // 「只读查看副本」一行。
            crate::state::PaletteMode::FileHistory => {
                let mut entries = Vec::new();
                if !self.history_versions.is_empty() {
                    entries.push(PaletteEntry {
                        command_id: None,
                        tab_index: None,
                        clip_index: None,
                        syntax_index: None,
                        encoding_index: None,
                        clears_syntax: false,
                        heading: None,
                        code_language: None,
                        history_action: Some(crate::state::HistoryPaletteAction::ClearFile),
                        title: self.t(editpad_core::Key::HistoryClearFileEntry).to_owned(),
                        detail: String::new(),
                    });
                    for v in &self.history_versions {
                        let time = crate::file_history::format_history_time(v.captured_unix_ms);
                        let detail = format!("{} B", v.bytes);
                        entries.push(PaletteEntry {
                            command_id: None,
                            tab_index: None,
                            clip_index: None,
                            syntax_index: None,
                            encoding_index: None,
                            clears_syntax: false,
                            heading: None,
                            code_language: None,
                            history_action: Some(crate::state::HistoryPaletteAction::Restore(
                                v.version_id.clone(),
                            )),
                            title: format!(
                                "{}{time}",
                                self.t(editpad_core::Key::HistoryRestoreEntry)
                            ),
                            detail: detail.clone(),
                        });
                        entries.push(PaletteEntry {
                            command_id: None,
                            tab_index: None,
                            clip_index: None,
                            syntax_index: None,
                            encoding_index: None,
                            clears_syntax: false,
                            heading: None,
                            code_language: None,
                            history_action: Some(crate::state::HistoryPaletteAction::Preview(
                                v.version_id.clone(),
                            )),
                            title: format!(
                                "{}{time}",
                                self.t(editpad_core::Key::HistoryPreviewEntry)
                            ),
                            detail,
                        });
                    }
                }
                entries
            }
        }
    }

    /// 当前预览块表的标题列表；没有预览缓存时为空（打开面板前会先开预览）。
    fn palette_md_headings(&self) -> Vec<editpad_core::md_outline::MdHeading> {
        self.md_preview_cache
            .borrow()
            .first()
            .map(|(_, blocks)| crate::md_preview::md_preview_headings(blocks))
            .unwrap_or_default()
    }

    /// 表头那条「自动判定」的 detail：说清它取消的是**哪一类**文件的指定
    /// （`h`、`.env`、`dockerfile`……与写入口径同一个函数，不另起一份规则）。
    /// 未命名页没有"类"可记 ⇒ 空串；执行它仍把本页收回自动判定。
    fn syntax_override_key_note(&self) -> String {
        let path = self.tab().path.clone();
        editpad_core::syntax_override_write_key(path.as_deref()).unwrap_or_default()
    }

    /// 语法模式条目的 detail：本页当前生效的语法标一句「当前」，其余留空。
    ///
    /// 为什么不写"这门语言管哪些扩展名"：一门语言在内置表里声明的扩展名可以有
    /// 十几个（Ruby 就带了 30 来个），窄列放不下、放下也读不完。
    fn current_syntax_note(&self, name: &str) -> String {
        let cur = self.cur_handle.borrow().highlight_syntax_name();
        match cur.as_deref() {
            Some(cur) if cur == name => self.t(editpad_core::Key::PaletteCurrentSyntax).to_owned(),
            _ => String::new(),
        }
    }
    /// P319：一条历史的单行预览——前 [`CLIP_PREVIEW_CHARS`] 个字符，
    /// 换行折成 `⏎`、制表折成 `⇥`、`\r` 丢掉（面板一行只显示一行）。
    /// 超出则补一个省略号，所以「预览里没有 ⏎」等价于「这条本来就一行」。
    pub(crate) fn clip_preview(&self, text: &str) -> String {
        let mut out = String::new();
        let mut clipped = false;
        for (n, ch) in text.chars().enumerate() {
            if n >= CLIP_PREVIEW_CHARS {
                clipped = true;
                break;
            }
            match ch {
                '\n' => out.push('⏎'),
                '\r' => {}
                '\t' => out.push('⇥'),
                c => out.push(c),
            }
        }
        if clipped {
            out.push('…');
        }
        out
    }
    /// P320：面板的键位列 = **生效**键位的首个（窄列放不下同义键串），一个都没有
    /// 显 `—`。口径与设置页同源（[`crate::hotkeys::effective_combos`]）：改前这里
    /// 读 `default_combo_of`（只看注册表默认值），于是用户把 `Ctrl+S` 重映射成
    /// `F10` 之后面板仍写 `Ctrl+S`——而面板正是「忘了这招按什么」时去看的地方，
    /// 报一个错键比留空更糟。
    fn palette_combo_detail(&self, id: &str) -> String {
        HOTKEY_ACTIONS
            .iter()
            .find(|a| a.id == id)
            .map(|a| effective_combos(&self.settings.hotkeys, a))
            .and_then(|combos| combos.first().map(|combo| combo.to_string()))
            .unwrap_or_else(|| "—".to_owned())
    }
    /// P321：面板底部那行手势提示。只在命令模式给——标签模式没有"给命令赋键"
    /// 这件事，写上去就是假提示。抽成方法（与 [`Self::palette_empty_label`] 同理）：
    /// 视图树夹具读得到几何、读不到文本，这句"哪个模式说哪句话"得有地方能被钉。
    pub(crate) fn palette_hint_line(&self) -> Option<&'static str> {
        match self.palette_mode {
            crate::state::PaletteMode::Commands => Some(self.t(editpad_core::Key::PaletteHintKeys)),
            _ => None,
        }
    }
    /// P319：面板空态那句话。剪贴板模式说"还没复制过"而不是"搜不到"——
    /// 第一次开这个面板必然两手空空，报"无匹配"会让人以为面板坏了。
    /// 抽成方法而非写在绘制里，是因为视图树夹具读不到文本、只读得到几何，
    /// 这句"哪个模式说哪句话"的裁决得有地方能被用例钉住。
    pub(crate) fn palette_empty_label(&self) -> &'static str {
        match self.palette_mode {
            crate::state::PaletteMode::Clipboard => self.t(editpad_core::Key::ClipHistoryEmpty),
            crate::state::PaletteMode::Headings => self.t(editpad_core::Key::StMdNoHeadings),
            crate::state::PaletteMode::FileHistory => self.t(editpad_core::Key::HistoryPanelEmpty),
            _ => self.t(editpad_core::Key::PaletteNoMatch),
        }
    }
    /// P319：一条历史的规模摘要「N 行 · M 字节」。字节按**实际 UTF-8 长度**
    /// （与逐出侧同一个口径）；行数按**编辑器的行界全集**数——见函数体注释。
    pub(crate) fn clip_meta(&self, text: &str) -> String {
        use editpad_core::Key as K;
        // 「N 行」说的是"粘回编辑器会得到几行"，而编辑器的行界是七个字符的全集
        // （定案 R-11／R-22）。旧写法 `text.lines().count()` 只认 LF 与 CRLF ⇒
        // 含 VT/FF/NEL/LS/PS 的那条历史报成 1 行、粘出来是三行（同族：P396 修的
        // 是「已复制命中行，共 0」，那是 CR-only 文档上同一把窄尺子的另一头）。
        // 剥掉末尾行界再数：与 `lines()` 一致，尾随换行不多算一行（逐格对照见用例）。
        // ⚠️ 只减**一个**：`"a\n\n"` 是两行（`["a", ""]`），把末尾所有行界都剥掉
        // 再 +1 会得到 1（旧实现正是这么算的）。
        let lines = if text.is_empty() {
            0
        } else {
            let total = editpad_core::line_break_units(text);
            let ends_with_break = text
                .chars()
                .next_back()
                .is_some_and(editpad_core::is_line_break);
            total + 1 - usize::from(ends_with_break)
        };
        format!(
            "{lines} {} · {} {}",
            self.t(K::ClipUnitLines),
            text.len(),
            self.t(K::ClipUnitBytes)
        )
    }
    /// 面板过滤条目（fuzzy_filter 稳定降序）。查询串对 title 与 detail
    /// 拼接匹配——命令可用 id 片段检索（如 readonly），标签可用路径检索。
    pub(crate) fn palette_filtered(&self) -> Vec<PaletteEntry> {
        let pairs: Vec<(PaletteEntry, String)> = self
            .palette_all_entries()
            .into_iter()
            .map(|e| {
                let hay = format!("{} {}", e.title, e.detail);
                (e, hay)
            })
            .collect();
        fuzzy_filter(&pairs, &self.palette_input)
            .into_iter()
            .map(|(e, _)| e)
            .collect()
    }
    /// P321：当前选中条目的**命令 id**（标签行／剪贴板行／空列表 ⇒ None）。
    /// 下标算式与 [`Self::palette_execute`] 同一条，不在这里另起一份口径。
    pub(crate) fn palette_selected_command_id(&self) -> Option<&'static str> {
        let entries = self.palette_filtered();
        if entries.is_empty() {
            return None;
        }
        let idx = self.palette_idx.min(entries.len() - 1);
        entries[idx].command_id
    }
    /// 执行当前选中条目并关闭面板。命令经 dispatch_action 复用既有
    /// 映射（空修饰键——Shift 选区透传不适用面板执行）；标签模式直接
    /// SwitchTab；P319 剪贴板模式投 ClipPick（**存储**下标，过滤只改了
    /// 显示顺序，不改历史本身的次序）；列表为空时 no-op（面板保持打开）。
    pub(crate) fn palette_execute(&mut self) -> Task<Message> {
        let entries = self.palette_filtered();
        if entries.is_empty() {
            return Task::none();
        }
        let idx = self.palette_idx.min(entries.len() - 1);
        let entry = &entries[idx];
        let msg = if let Some(action) = entry.history_action.clone() {
            Some(match action {
                crate::state::HistoryPaletteAction::Restore(version_id) => {
                    Message::HistoryRestoreRequested(version_id)
                }
                crate::state::HistoryPaletteAction::Preview(version_id) => {
                    Message::HistoryPreviewRequested(version_id)
                }
                crate::state::HistoryPaletteAction::ClearFile => {
                    Message::FileHistoryClearRequested(crate::state::HistoryClearScope::ThisFile)
                }
            })
        } else if entry.clears_syntax {
            Some(Message::SyntaxAutoDetect)
        } else if let Some((block, slug)) = entry.heading.clone() {
            Some(Message::MdJumpToHeading { block, slug })
        } else if let Some(lang) = entry.code_language.clone() {
            Some(Message::Edit(crate::editor::EditOp::MarkdownCodeBlockLang(
                lang,
            )))
        } else {
            match (
                entry.command_id,
                entry.tab_index,
                entry.clip_index,
                entry.syntax_index,
                entry.encoding_index,
            ) {
                (Some(id), ..) => dispatch_action(id, keyboard::Modifiers::empty()),
                (_, Some(i), ..) => Some(Message::SwitchTab(i)),
                (_, _, Some(i), ..) => Some(Message::ClipPick(i)),
                (_, _, _, Some(i), _) => Some(Message::SyntaxPick(i)),
                (_, _, _, None, Some(i)) => editpad_core::TextEncoding::ALL
                    .get(i)
                    .copied()
                    .map(Message::ReopenEncodingWith),
                _ => None,
            }
        };
        self.palette_visible = false;
        // 历史面板的版本列表只属于打开时那一页，收起即作废缓存。
        if self.palette_mode == crate::state::PaletteMode::FileHistory {
            self.history_versions.clear();
        }
        // P151：面板关闭即把输入焦点还给正文（否则中文输入法在正文里失效）
        self.focus_editor();
        match msg {
            Some(m) => self.update(m),
            None => Task::none(),
        }
    }
    /// 面板浮层：顶部居中卡片 = 查询输入框 + 过滤结果（选中行 ▶ 标记，
    /// 滑动窗口最多 12 行保证选中可见）。opaque 背板点击即收起，
    /// 卡片自身 opaque 防穿透（右键菜单同款双层）。
    pub(super) fn palette_overlay(&self) -> Element<'_, Message> {
        let uipx = editor::ui_font_px();
        let uifont = self.ui_font();
        let entries = self.palette_filtered();
        let total = entries.len();
        let sel = self.palette_idx.min(total.saturating_sub(1));
        let win_start = sel.saturating_sub(11);
        let mut rows = column![].spacing(0).width(Fill);
        if total == 0 {
            let empty = self.palette_empty_label();
            rows = rows.push(text(empty).size(uipx).font(uifont).width(Fill));
        }
        for (i, e) in entries.iter().enumerate().skip(win_start).take(12) {
            let marker = if i == sel { "▶ " } else { "　 " };
            let detail: String = if e.detail.chars().count() > 48 {
                let t: String = e.detail.chars().take(47).collect();
                format!("{t}…")
            } else {
                e.detail.clone()
            };
            rows = rows.push(
                button(
                    text(format!("{marker}{}　{}", e.title, detail))
                        .size(uipx)
                        .font(uifont)
                        .width(Fill),
                )
                .width(Fill)
                .padding([3, 10])
                .style(chrome_menu_item_style)
                .on_press(Message::PalettePick(i)),
            );
        }
        let mut col = column![
            text_input(
                self.t(editpad_core::Key::PalettePlaceholder),
                &self.palette_input
            )
            .id(palette_input_id())
            .size(uipx)
            .font(uifont)
            .on_input(Message::PaletteInputChanged)
            .on_submit(Message::PaletteExecute)
            .padding([4, 8]),
            rule::horizontal(1),
            scrollable(rows).height(360.0),
        ]
        .spacing(4)
        .padding(6)
        .width(Fill);
        // P321：底部一行手势提示。F4 是这轮新加的动作，不写出来就等于没加——
        // 面板里"这条命令没有键"恰恰是它 most 需要被发现的那一刻。
        if let Some(hint) = self.palette_hint_line() {
            col = col.push(text(hint).size(uipx * 0.85).font(uifont));
        }
        let card = opaque(container(col).width(560).style(popup_card_style));
        mouse_area(
            container(card)
                .width(Fill)
                .height(Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(iced::alignment::Vertical::Top)
                .padding(Padding {
                    top: 64.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
        )
        .on_press(Message::PaletteToggled(self.palette_mode))
        .into()
    }
    /// B9：列编辑器对话框——整窗背板（点击关闭）+ 居中卡片（设置弹窗
    /// P40 同款结构、命令面板同款 opaque 防穿透）。文本/序号两模式。
    ///
    /// 键盘归属（接了 P151 那把钥匙之后才是下面这样，此前四框无 `Id`、开栏不
    /// 聚焦 ⇒ 打字**全部落进正文**，而列块态打字＝逐行替换）：每个输入框都挂
    /// 稳定 `Id` 并与开栏时的聚焦操作同源，字符键因此被聚焦的那个框吃掉；
    /// Enter 走 `.on_submit(ColumnEditorConfirmed)`＝与已上线四个框一致。
    /// ⚠️ Escape 由上游 `text_input` **无条件吃掉**（先让框失焦），第一下关不掉
    /// 对话框＝四个已上线框同样的事实；`update/edit.rs` 的拦截臂只在焦点
    /// 不在框里时（例如刚按过那一下 Esc）才接得到这一键。
    /// 数值输入以字符串承载、确认时统一校验。
    pub(super) fn column_editor_overlay(&self) -> Element<'_, Message> {
        let uipx = editor::ui_font_px();
        let uifont = self.ui_font();
        let d = &self.column_editor;
        let text_input_w = |placeholder: &'static str,
                            value: &str,
                            id: iced::advanced::widget::Id,
                            msg: fn(String) -> Message| {
            text_input(placeholder, value)
                // 与 `focus_text_field(..)` 同源的那把钥匙（P151 同口径）：没有
                // `.id(..)` 的输入框既不能被程序化聚焦，也就接不住开栏后的第一次打字
                .id(id)
                .size(uipx)
                .font(uifont)
                .width(Fill)
                .on_input(msg)
                // Enter 由控件产出确认＝与已上线那四个框一致（它们全都带
                // `.on_submit`）；不设这一句 Enter 不会被捕获、退到
                // `update/edit.rs` 的拦截臂兜底
                .on_submit(Message::ColumnEditorConfirmed)
                .padding([3, 8])
        };
        let mode_btn = |label: &str, active: bool| {
            button(
                text(format!("{} {label}", if active { "●" } else { "○" }))
                    .size(uipx)
                    .font(uifont),
            )
            .padding([3, 10])
            .style(chrome_button_style)
            .on_press(Message::ColumnEditorModeToggled)
        };
        fn labeled<'a>(
            label: &str,
            control: impl Into<iced::Element<'a, Message>>,
            uipx: f32,
            uifont: iced::Font,
        ) -> iced::Element<'a, Message> {
            row![
                text(label.to_owned()).size(uipx).font(uifont),
                control.into(),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .width(Fill)
            .into()
        }
        let mut body = column![].spacing(8).width(Fill);
        body = body.push(
            row![
                text(self.t(editpad_core::Key::ColumnEditorTitle))
                    .size(uipx)
                    .font(uifont)
                    .width(Fill),
                button(text("×").size(uipx).font(uifont))
                    .padding([1, 6])
                    .style(chrome_button_style)
                    .on_press(Message::ColumnEditorToggled),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        body = body.push(
            row![
                mode_btn(self.t(editpad_core::Key::CeModeText), !d.number_mode),
                mode_btn(self.t(editpad_core::Key::CeModeNumber), d.number_mode)
            ]
            .spacing(6),
        );
        if d.number_mode {
            body = body
                .push(labeled(
                    self.t(editpad_core::Key::CeStart),
                    text_input_w(
                        self.t(editpad_core::Key::CeStartHint),
                        &d.start,
                        crate::view::ce_start_widget_id(),
                        Message::ColumnEditorStartChanged,
                    ),
                    uipx,
                    uifont,
                ))
                .push(labeled(
                    self.t(editpad_core::Key::CeStep),
                    text_input_w(
                        self.t(editpad_core::Key::CeStepHint),
                        &d.step,
                        crate::view::ce_step_widget_id(),
                        Message::ColumnEditorStepChanged,
                    ),
                    uipx,
                    uifont,
                ))
                .push(labeled(
                    self.t(editpad_core::Key::CeBase),
                    button(
                        text(match d.base {
                            editor::NumBase::Dec => self.t(editpad_core::Key::CeBaseDec).to_owned(),
                            editor::NumBase::Hex => self.t(editpad_core::Key::CeBaseHex).to_owned(),
                            editor::NumBase::Bin => self.t(editpad_core::Key::CeBaseBin).to_owned(),
                            editor::NumBase::Oct => self.t(editpad_core::Key::CeBaseOct).to_owned(),
                        })
                        .size(uipx)
                        .font(uifont),
                    )
                    .padding([3, 10])
                    .style(chrome_button_style)
                    .on_press(Message::ColumnEditorBaseCycled),
                    uipx,
                    uifont,
                ))
                .push(labeled(
                    self.t(editpad_core::Key::CePadWidth),
                    text_input_w(
                        self.t(editpad_core::Key::CePadHint),
                        &d.pad_width,
                        crate::view::ce_pad_width_widget_id(),
                        Message::ColumnEditorWidthChanged,
                    ),
                    uipx,
                    uifont,
                ));
            if d.base == editor::NumBase::Hex {
                body = body.push(
                    iced::widget::Checkbox::new(d.hex_upper)
                        .label(self.t(editpad_core::Key::CeHexUpper))
                        .font(uifont)
                        .text_size(uipx)
                        .on_toggle(|_| Message::ColumnEditorHexUpperToggled),
                );
            }
        } else {
            body = body.push(labeled(
                self.t(editpad_core::Key::CeModeText),
                text_input_w(
                    self.t(editpad_core::Key::CeTextContent),
                    &d.text,
                    crate::view::ce_text_widget_id(),
                    Message::ColumnEditorTextChanged,
                ),
                uipx,
                uifont,
            ));
        }
        // 目标块实时反馈：行数提示替代打开守卫的二次检查
        let rows_info = match self.cur_handle.borrow().active_block() {
            Some((r0, r1, _, _)) => format!(
                "{}{}{}",
                self.t(editpad_core::Key::CeTargetBlockPrefix),
                r1 - r0 + 1,
                self.t(editpad_core::Key::CeTargetBlockSuffix)
            ),
            None => self.t(editpad_core::Key::CeNoBlockWarn).to_owned(),
        };
        body = body.push(text(rows_info).size(uipx).font(uifont));
        body = body.push(
            row![
                button(
                    text(self.t(editpad_core::Key::ButtonOk))
                        .size(uipx)
                        .font(uifont)
                )
                .padding([3, 14])
                .style(chrome_button_style)
                .on_press(Message::ColumnEditorConfirmed),
                button(
                    text(self.t(editpad_core::Key::ButtonCancel))
                        .size(uipx)
                        .font(uifont)
                )
                .padding([3, 14])
                .style(chrome_button_style)
                .on_press(Message::ColumnEditorToggled),
            ]
            .spacing(8),
        );
        let card = opaque(
            container(body)
                .padding(14)
                .width(420)
                .style(popup_card_style),
        );
        mouse_area(
            container(card)
                .width(Fill)
                .height(Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(Alignment::Center)
                .padding(16),
        )
        .on_press(Message::ColumnEditorToggled)
        .into()
    }
    /// P398：文档统计卡片——居中只读模态（与列编辑器同款整窗背板 + 卡片）。
    ///
    /// 读数在打开那一刻算好（[`crate::state::StatsSnapshot`]），这里只渲染；
    /// 卡片开着时正文改不了，所以不存在"每帧重算 O(n)"的问题。
    pub(super) fn stats_overlay(&self) -> Element<'_, Message> {
        let uipx = editor::ui_font_px();
        let uifont = self.ui_font();
        // 标签列宽按**英文最长的那条**留够（Characters (no whitespace) 实测约
        // 195px）：190 时它会把数值挤到同一行黏在一起（真机实测踩到）。
        // 数值列定宽右对齐，各行的小数点/末位才能对齐。
        let stat_row = |label: &str, value: usize| -> Element<'_, Message> {
            row![
                text(label.to_owned()).size(uipx).font(uifont).width(260),
                container(text(value.to_string()).size(uipx).font(uifont))
                    .width(90)
                    .align_x(iced::alignment::Horizontal::Right),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        };
        let mut body = column![].spacing(4).width(Fill);
        body = body.push(
            row![
                text(self.t(editpad_core::Key::StatsTitle))
                    .size(uipx)
                    .font(uifont)
                    .width(Fill),
                button(text("×").size(uipx).font(uifont))
                    .padding([1, 6])
                    .style(chrome_button_style)
                    .on_press(Message::StatsToggled),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        if let Some(snapshot) = self.stats_snapshot {
            let d = snapshot.doc;
            body = body
                .push(stat_row(self.t(editpad_core::Key::StatusLines), d.lines))
                .push(stat_row(
                    self.t(editpad_core::Key::StatsNonBlankLines),
                    d.non_blank_lines,
                ))
                .push(stat_row(self.t(editpad_core::Key::StatsChars), d.chars))
                .push(stat_row(
                    self.t(editpad_core::Key::StatsCharsNoSpace),
                    d.chars_no_space,
                ))
                .push(stat_row(self.t(editpad_core::Key::StatsHan), d.han))
                .push(stat_row(self.t(editpad_core::Key::StatsWords), d.words))
                .push(stat_row(
                    self.t(editpad_core::Key::StatsParagraphs),
                    d.paragraphs,
                ))
                .push(rule::horizontal(1))
                .push(
                    text(self.t(editpad_core::Key::StatsSelection))
                        .size(uipx)
                        .font(uifont),
                );
            match snapshot.selection {
                Some((sel, rows)) => {
                    body = body
                        .push(stat_row(
                            self.t(editpad_core::Key::StatsSelectionLines),
                            rows,
                        ))
                        .push(stat_row(self.t(editpad_core::Key::StatsChars), sel.chars))
                        .push(stat_row(self.t(editpad_core::Key::StatsHan), sel.han))
                        .push(stat_row(self.t(editpad_core::Key::StatsWords), sel.words));
                }
                None => {
                    body = body.push(
                        text(self.t(editpad_core::Key::StatsNoSelection))
                            .size(uipx)
                            .font(uifont),
                    );
                }
            }
            body = body.push(
                text(self.t(editpad_core::Key::StatsNote))
                    .size(uipx * 0.85)
                    .font(uifont),
            );
        }
        body = body.push(
            row![button(
                text(self.t(editpad_core::Key::ButtonClose))
                    .size(uipx)
                    .font(uifont)
            )
            .padding([3, 14])
            .style(chrome_button_style)
            .on_press(Message::StatsToggled),]
            .spacing(8),
        );
        let card = opaque(
            container(body)
                .padding(14)
                .width(520)
                .style(popup_card_style),
        );
        mouse_area(
            container(card)
                .width(Fill)
                .height(Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(iced::alignment::Vertical::Center)
                .padding(16),
        )
        .on_press(Message::StatsToggled)
        .into()
    }

    /// P67：状态栏弹出菜单的通用浮层骨架——背板点击关闭 + 右下角贴
    /// 状态栏上缘的定宽卡片（锚点按窗口尺寸现算，无需指针跟踪）。
    fn status_menu_overlay<'a>(
        &self,
        card_w: f32,
        card_h: f32,
        panel: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let ax = (self.viewport_size.0 - card_w - 12.0).max(8.0);
        // 底缘贴状态栏上方（状态栏高 ≈ 32px），小窗口钳到 8px
        let ay = (self.viewport_size.1 - card_h - 36.0).max(8.0);
        let card = opaque(
            container(panel)
                .width(card_w)
                .height(card_h)
                .padding(STATUS_MENU_CARD_PAD)
                .style(popup_card_style),
        );
        mouse_area(
            container(card)
                .width(Fill)
                .height(Fill)
                .align_x(iced::alignment::Horizontal::Left)
                .align_y(iced::alignment::Vertical::Top)
                .padding(Padding {
                    top: ay,
                    right: 0.0,
                    bottom: 0.0,
                    left: ax,
                }),
        )
        .on_press(Message::BarsDismissed)
        .into()
    }
    /// P67/M1-E2：编码弹出菜单——九种目标编码，未命名页禁用（无路径可写）。
    pub(super) fn encoding_menu_overlay(&self) -> Element<'_, Message> {
        const W: f32 = 200.0;
        const ITEM_H: f32 = 32.0;
        let uipx = editor::ui_font_px();
        let uifont = self.ui_font();
        let named = self.tab().path.is_some();
        let item = |label: &str, enc: editpad_core::SaveEncoding| {
            button(text(label.to_owned()).size(uipx).font(uifont).width(Fill))
                .width(Fill)
                .padding([6, 10])
                .style(chrome_menu_item_style)
                .on_press_maybe(named.then_some(Message::SaveWithEncoding(enc)))
        };
        // 目标编码全集见 [`ENCODING_MENU_ITEMS`]。**菜单条目与卡片高度同源
        // 于那一张表**——P259 的教训：编码从 3 种扩到 7 种时卡片高度没跟着改，
        // 后四种被剪在固定 height 容器外，整半功能在界面上摸不到。
        const SPACING: f32 = 2.0;
        let items: Vec<Element<'_, Message>> = ENCODING_MENU_ITEMS
            .iter()
            .map(|(label, enc)| item(&enc_label(self.lang(), label), *enc).into())
            .collect();
        let reopen = button(
            text(self.t(editpad_core::Key::MenuReopenWithEncoding))
                .size(uipx)
                .font(uifont)
                .width(Fill),
        )
        .width(Fill)
        .padding([6, 10])
        .style(chrome_menu_item_style)
        .on_press_maybe((named && !self.busy).then_some(Message::ReopenEncodingMenu));
        let panel = column(items).spacing(SPACING).push(reopen);
        self.status_menu_overlay(
            W,
            status_menu_card_h(
                ENCODING_MENU_ITEMS.len() + ENCODING_MENU_EXTRA_ROWS,
                ITEM_H,
                SPACING,
            ),
            panel.into(),
        )
    }
    /// P67：行尾弹出菜单——当前主导行尾标头 + 两个转换项（已是目标、或这一页
    /// 锁定只读则禁用）。转换为可撤销的文档编辑，拒收闸在 `update/file.rs`，
    /// 这里只是让它看着就点不动。
    pub(super) fn eol_menu_overlay(&self) -> Element<'_, Message> {
        const W: f32 = 220.0;
        const ITEM_H: f32 = 32.0;
        let uipx = editor::ui_font_px();
        let uifont = self.ui_font();
        let current = self.cur_handle.borrow().doc.line_ending();
        let item = |label: &str, target: editpad_core::LineEnding| {
            let disabled = self.eol_item_disabled(target);
            button(text(label.to_owned()).size(uipx).font(uifont).width(Fill))
                .width(Fill)
                .padding([6, 10])
                .style(chrome_menu_item_style)
                .on_press_maybe((!disabled).then_some(Message::ConvertEol(target)))
        };
        let panel = column![
            text(format!(
                "{}{}",
                self.t(editpad_core::Key::EolCurrentPrefix),
                eol_label(current)
            ))
            .size(uipx)
            .font(uifont),
            item(
                &format!(
                    "{}{}{}",
                    self.t(editpad_core::Key::ConvertEolPrefix),
                    "CRLF",
                    self.t(editpad_core::Key::ConvertEolCrLfSuffix)
                ),
                editpad_core::LineEnding::CrLf
            ),
            item(
                &format!(
                    "{}{}{}",
                    self.t(editpad_core::Key::ConvertEolPrefix),
                    "LF",
                    self.t(editpad_core::Key::ConvertEolLfSuffix)
                ),
                editpad_core::LineEnding::Lf,
            ),
        ]
        .spacing(4);
        self.status_menu_overlay(W, ITEM_H * 2.0 + 28.0, panel.into())
    }
}

/// `Editpad::status_menu_overlay` 里卡片容器的内边距。**必须与卡片高度算法共用**：
/// 高度按条目数算时漏掉这份内边距，最后一项就会被剪在卡片外。
pub(crate) const STATUS_MENU_CARD_PAD: f32 = 4.0;

/// 编码弹层的全部目标编码——**菜单条目与卡片高度唯一的共同来源**。
///
/// 放成模块级 `const` 就是为了让 headless 用例能拿到条目数去核对卡片高度
/// （见 `tests/chrome.rs` 的 `status_menu_card_height_covers_*`）：原先条目
/// 长在 `column![]` 里、高度写死 `ITEM_H * 3.0 + 12.0`，两处之间没有任何
/// 结构联系，加一项就剪一项。
pub(crate) const ENCODING_MENU_ITEMS: &[(&str, editpad_core::SaveEncoding)] = &[
    ("UTF-8", editpad_core::SaveEncoding::Utf8),
    ("UTF-8(BOM)", editpad_core::SaveEncoding::Utf8Bom),
    ("GBK", editpad_core::SaveEncoding::Gbk),
    // P127：CJK 传统编码扩展（无法映射字符照旧按数值实体写入）
    ("Big5", editpad_core::SaveEncoding::Big5),
    ("Shift_JIS", editpad_core::SaveEncoding::ShiftJis),
    ("EUC-JP", editpad_core::SaveEncoding::EucJp),
    ("EUC-KR", editpad_core::SaveEncoding::EucKr),
    // M1/E2：UTF-16 宽编码写入目标（均带 BOM；由 E1 的 core 写盘能力支撑）
    ("UTF-16LE", editpad_core::SaveEncoding::Utf16Le),
    ("UTF-16BE", editpad_core::SaveEncoding::Utf16Be),
];

/// 编码菜单里除九个“以该编码保存”条目之外的行数：末尾一条
///「按编码重新打开…」入口。卡片高度必须把它算进去，避免像 P259 那样被剪掉。
pub(crate) const ENCODING_MENU_EXTRA_ROWS: usize = 1;

/// 状态栏弹层卡片的**固定高度**：条目数 × 行高 + (条目数-1) × 间距 + 上下内边距。
///
/// 为什么单列成一个函数：卡片容器是固定 `height` 且**没有** `scrollable`
/// （见 `Editpad::status_menu_overlay` 的构造），所以"高度写死、条目加多"这一类
/// 脱钩不会报错，只会把多出来的条目**剪到卡片外面**——而锚点是
/// `vh - card_h - 36`，被剪的部分正好压到状态栏和窗口下缘之外，表现为
/// "点了没反应"。实测踩过一次：编码菜单从 3 项扩到 7 项（P127 补 Big5 /
/// Shift_JIS / EUC-JP / EUC-KR）时高度仍是 `ITEM_H * 3.0 + 12.0 = 108px`，
/// 后四项整个摸不到 ⇒ 等于 P127 那半功能在界面上不存在（P259）。
/// 现在高度一律由"构建条目用的那个集合"推导，两者结构上无法再脱钩。
pub(crate) fn status_menu_card_h(items: usize, item_h: f32, spacing: f32) -> f32 {
    let n = items.max(1) as f32;
    n * item_h + (n - 1.0) * spacing + STATUS_MENU_CARD_PAD * 2.0
}
