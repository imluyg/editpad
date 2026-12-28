//! 查找相关浮层与面板：查找/替换浮层、查找全部结果面板、在文件中查找
//! 面板，以及浮层位置钳制助手。
//!
//! （P159 自 view.rs 的 impl 块拆出，纯移动零行为变更。）

use super::*;
use iced::widget::column;

impl Editpad {
    /// L-19（第 215 轮）：命中数封顶时的状态栏后缀；未截断时是空串。
    ///
    /// 两个渲染点（「查找全部」面板标题、查找浮层的计数）共用这一份——
    /// 不给"一处明示、另一处不说"留可表达的空间（本仓口径分叉的老形状）。
    /// 上限值也从 `FIND_HITS_CAP` 取，文案里不另抄一个数。
    pub(crate) fn hits_capped_suffix(&self) -> String {
        if self.matches.capped() {
            editpad_core::fmt_hits_capped(self.lang(), crate::editor::FIND_HITS_CAP)
        } else {
            String::new()
        }
    }

    /// 「无匹配」那一句也要带上「结果可能不完整」。
    ///
    /// 生产侧的 `capped` 说的是**扫描本身提前收工**这件事，命中为 0 时它照样可能为真：
    /// 整词模式下前 `FIND_HITS_CAP` 格全被词界判据滤掉、真正的词形命中排在截断点之后，
    /// 这时只说一句"无匹配"＝在最容易骗人的那种输入上把"我没扫完"这件事咽掉
    /// （`view/scans.rs` 的注释明写"方向上宁多报不漏报"，L-19 立这句的就是它）。
    /// 两处显示（查找全部面板标题／浮层计数）共用本函数，不再各写一份判分支。
    pub(crate) fn no_match_label(&self) -> String {
        format!(
            "{}{}",
            self.t(editpad_core::Key::FindNoMatch),
            self.hits_capped_suffix()
        )
    }

    pub(super) fn find_all_panel(&self, uipx: f32, uifont: iced::Font) -> Element<'_, Message> {
        let total = self.matches.hits().len();
        let scanning = self.find_scanning();
        let shown = total.min(FIND_ALL_MAX_ROWS);
        // 标题行：文本 width(Fill) 把关闭按钮推到右缘
        let header = row![
            text(if scanning {
                self.t(editpad_core::Key::FindSearching).to_owned()
            } else if total == 0 {
                self.no_match_label()
            } else {
                // L-19：扫到上限就明示"列表可能不完整"，不让用户以为看全了
                format!(
                    "{}{}",
                    editpad_core::fmt_match_total(self.lang(), total),
                    self.hits_capped_suffix()
                )
            })
            .size(uipx)
            .font(uifont)
            .width(Fill),
            button(text("×").size(uipx).font(uifont))
                .style(chrome_button_style)
                .on_press(Message::FindAllToggled),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([4, 10]);

        let mut rows = column![].spacing(0).width(Fill);
        if shown > 0 {
            let editor = self.cur_handle.borrow();
            for i in 0..shown {
                let m = self.matches.hits()[i];
                let raw = editor.line_text(m.line);
                let excerpt = match_excerpt(&raw, m.col, FIND_ALL_EXCERPT_COLS);
                rows = rows.push(
                    button(
                        text(format!("{}:{}  {}", m.line + 1, m.col + 1, excerpt))
                            .size(uipx)
                            .font(uifont)
                            .width(Fill),
                    )
                    .width(Fill)
                    .padding([3, 10])
                    .style(chrome_menu_item_style)
                    // 扫描在途时命中表是上一轮的快照：行置灰，判据与
                    // `FindAllGoto` 臂逐字相同（点下去只会得到「查找中…」）。
                    .on_press_maybe(
                        (!self.busy && !self.find_scanning()).then_some(Message::FindAllGoto(i)),
                    ),
                );
            }
        }
        if total > shown {
            rows = rows.push(
                text(format!(
                    "{}{}{}{}{}",
                    self.t(editpad_core::Key::FindAllShownPrefix),
                    shown,
                    self.t(editpad_core::Key::FindAllShownTotalMiddle),
                    total,
                    self.t(editpad_core::Key::FindAllShownTotalSuffix),
                ))
                .size(uipx)
                .font(uifont),
            );
        }
        // 高度按窗口钳制：小窗不溢出、大窗不占满（浮层卡片同策略）
        let h = (self.viewport_size.1 * 0.35).clamp(120.0, 300.0);
        container(
            column![header, rule::horizontal(1), scrollable(rows)]
                .spacing(0)
                .width(Fill),
        )
        .width(Fill)
        .height(h)
        .into()
    }
    /// A8：「在文件中查找」结果面板——与查找全部面板同槽停靠（互斥
    /// 由装配处的 fif_visible 裁决）。文件头分组行（相对路径 + 命中数）
    /// 与可点命中行（行:列 + 扫描时预计算的摘录）。显示行数与查找全
    /// 部面板同量级封顶，超出明示。
    pub(super) fn find_in_files_panel(
        &self,
        uipx: f32,
        uifont: iced::Font,
    ) -> Element<'_, Message> {
        let scanning = self.fif_scan.is_some();
        let total_files = self.fif_results.len();
        let total_hits: usize = self.fif_results.iter().map(|f| f.hits.len()).sum();
        let title = if scanning {
            format!(
                "{}{}{}",
                self.t(editpad_core::Key::ScanProgressPrefix),
                self.fif_progress.load(std::sync::atomic::Ordering::Relaxed),
                self.t(editpad_core::Key::ScanProgressSuffix)
            )
        } else if self.fif_failed > 0 {
            // 「无匹配」只能留给真的扫完的文件：有文件因正则运行期错误没跑完
            // 时说无匹配，就是这条修复要消灭的那个假象（N-15）
            editpad_core::fmt_fif_failed(self.lang(), self.fif_failed)
        } else if total_hits == 0 {
            self.t(editpad_core::Key::DirNoMatch).to_owned()
        } else {
            editpad_core::fmt_fif_panel_title(self.lang(), total_files, total_hits, false)
        };
        let header = row![
            text(if self.fif_truncated && self.fif_failed == 0 {
                // 失败分支的句子已自陈「结果不完整」，不再叠第二条后缀
                format!("{title}{}", self.t(editpad_core::Key::FifReachedCapSuffix))
            } else {
                title
            })
            .size(uipx)
            .font(uifont)
            .width(Fill),
            button(text("×").size(uipx).font(uifont))
                .style(chrome_button_style)
                .on_press(Message::FindInFilesToggled),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([4, 10]);

        let mut rows = column![].spacing(0).width(Fill);
        if let Some(preview) = &self.fif_replace_preview {
            rows = rows.push(
                text(editpad_core::fmt_fif_replace_preview(
                    self.lang(),
                    preview.files,
                    preview.replacements,
                    preview.skipped,
                    preview.failed,
                ))
                .size(uipx)
                .font(uifont),
            );
        }
        if let Some(applied) = &self.fif_replace_applied {
            // 已经发生的落盘结果：与预览摘要分开显示，重扫之后仍留着
            rows = rows.push(
                text(editpad_core::fmt_fif_replace_applied(
                    self.lang(),
                    applied.files,
                    applied.replacements,
                    applied.skipped,
                    applied.failed,
                ))
                .size(uipx)
                .font(uifont),
            );
            // 失败文件逐条列出（封顶后由总数兜底）：只报数量没法让人去修
            if !applied.failed_paths.is_empty() {
                let base = self.fif_dir.as_deref().unwrap_or(std::path::Path::new(""));
                let names: Vec<String> = applied
                    .failed_paths
                    .iter()
                    .map(|p| p.strip_prefix(base).unwrap_or(p).display().to_string())
                    .collect();
                rows = rows.push(
                    text(editpad_core::fmt_fif_replace_failed(
                        self.lang(),
                        &names,
                        applied.failed,
                    ))
                    .size(uipx)
                    .font(uifont),
                );
            }
        }
        if !scanning && self.find_query.is_empty() {
            rows = rows.push(
                text(self.t(editpad_core::Key::FifQueryEmpty))
                    .size(uipx)
                    .font(uifont),
            );
        } else if !scanning {
            let mut budget = FIND_ALL_MAX_ROWS;
            'outer: for (fi, fh) in self.fif_results.iter().enumerate() {
                let rel = fh
                    .path
                    .strip_prefix(self.fif_dir.as_deref().unwrap_or(std::path::Path::new("")))
                    .unwrap_or(&fh.path)
                    .display()
                    .to_string();
                rows = rows.push(
                    text(editpad_core::fmt_file_hits(
                        self.lang(),
                        &rel,
                        fh.hits.len(),
                    ))
                    .size(uipx)
                    .font(uifont),
                );
                for (hi, h) in fh.hits.iter().enumerate() {
                    if budget == 0 {
                        break 'outer;
                    }
                    budget -= 1;
                    rows = rows.push(
                        button(
                            text(format!(
                                "{}:{}  {}",
                                h.pos.line + 1,
                                h.pos.col + 1,
                                h.excerpt
                            ))
                            .size(uipx)
                            .font(uifont)
                            .width(Fill),
                        )
                        .width(Fill)
                        .padding([3, 10])
                        .style(chrome_menu_item_style)
                        .on_press(Message::FifGoto(fi, hi)),
                    );
                }
            }
            if budget == 0 {
                rows = rows.push(
                    text(format!(
                        "{}{}{}",
                        self.t(editpad_core::Key::FindAllShownPrefix),
                        FIND_ALL_MAX_ROWS,
                        self.t(editpad_core::Key::FindAllShownSuffix)
                    ))
                    .size(uipx)
                    .font(uifont),
                );
            }
        }
        let h = (self.viewport_size.1 * 0.35).clamp(120.0, 300.0);
        container(
            column![header, rule::horizontal(1), scrollable(rows)]
                .spacing(0)
                .width(Fill),
        )
        .width(Fill)
        .height(h)
        .into()
    }
    /// P150：查找/替换**轻浮层**——窗口居中定宽卡片（[`FIND_CARD_W`]），
    /// **无背板**：不遮正文、可继续编辑；Esc 或 × 关闭（用户点单：
    /// 查找 UI 不再占据下方整条，改到窗口中间且不要太宽）。
    ///
    /// 承载全部查找部件：①查询行（输入框带稳定 Id——Ctrl+F 后自动聚焦）；
    /// ②开关与计数行；③替换行（A8 目录模式换为目录/浏览行）；④面板开关行；
    /// ⑤结果面板（查找全部 / 目录命中，同槽互斥）——挂在浮层内下半区、
    /// 面板自身限高滚动。
    pub(super) fn find_overlay(&self, uipx: f32, uifont: iced::Font) -> Element<'_, Message> {
        let total = self.matches.hits().len();
        // P10：扫描在途时明确显示状态，按钮基于过期结果禁用
        let scanning = self.find_scanning();
        let position_label = if scanning {
            self.t(editpad_core::Key::FindSearching).to_owned()
        } else if total == 0 {
            self.no_match_label()
        } else {
            match self.match_idx {
                Some(i) => {
                    // L-19：浮层计数同样带后缀，与面板标题共用一份（不会一处说不完整）
                    format!(
                        "{}{}",
                        editpad_core::fmt_find_counter(self.lang(), Some(i), total),
                        self.hits_capped_suffix()
                    )
                }
                None => {
                    format!(
                        "{}{}",
                        editpad_core::fmt_find_counter(self.lang(), None, total),
                        self.hits_capped_suffix()
                    )
                }
            }
        };
        let has_matches = !scanning && !self.matches.is_empty();
        // A8：FIF 开态下文档导航按钮禁用（命中表是另一套数据源）
        let doc_nav = !self.fif_visible;
        // P153：淡出系数（1.0 = 不淡出）。卡片背板、输入框、按钮、复选框
        // 共用同一系数——控件自带底色（输入框主题底 / 按钮白底 / 勾选点缀色），
        // 只压背板会留下「实心白块浮在淡卡片上」的口径分裂。
        let dim = find_dim_factor(self.find_dimmed);
        // P153：纯文本标签（无底色）的淡出用色——None = 不淡出（不设色，
        // 保持 iced 默认文字样式）。
        let label_color = find_label_color(&self.theme(), dim);

        // 拖动条（用户点单）：按住卡片顶部这条即可拖走浮层，双击复位到
        // 默认位置。`on_move`/`on_release` 挂在整层（见函数尾部，且**只在
        // 拖动期间挂**）——按下只有这里捕获，其它位置点击照旧穿透到正文。
        let grip_text = text(self.t(editpad_core::Key::FindGrip))
            .size(uipx * 0.8)
            .font(uifont)
            .width(Fill)
            .align_x(iced::alignment::Horizontal::Center);
        let grip = mouse_area(
            container(match label_color {
                Some(c) => grip_text.color(c).into(),
                None => Element::from(grip_text),
            })
            .width(Fill)
            .padding([0, 0]),
        )
        .interaction(iced::mouse::Interaction::Grab)
        .on_press(Message::FindDragStart)
        .on_double_click(Message::FindDragReset);

        // ①查询行：P150 起输入框带 Id（打开查找栏即聚焦，修前焦点留正文）
        let query_row = row![
            text_input(
                self.t(editpad_core::Key::FindQueryPlaceholder),
                &self.find_query
            )
            .id(find_input_widget_id())
            .size(uipx)
            .font(uifont)
            .on_input(Message::FindQueryChanged)
            .on_submit(Message::FindNext)
            .style(move |theme, status| find_input_style(theme, status, dim))
            .width(Fill),
            button(
                text(self.t(editpad_core::Key::FindPrev))
                    .size(uipx)
                    .font(uifont)
            )
            .style(move |theme, status| find_button_style(theme, status, dim))
            .on_press_maybe(doc_nav.then_some(Message::FindPrev)),
            button(
                text(self.t(editpad_core::Key::FindNext))
                    .size(uipx)
                    .font(uifont)
            )
            .style(move |theme, status| find_button_style(theme, status, dim))
            .on_press_maybe(doc_nav.then_some(Message::FindNext)),
            button(text("×").size(uipx).font(uifont))
                .style(move |theme, status| find_button_style(theme, status, dim))
                .on_press(Message::FindToggled),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        // ②开关与计数行
        // P153：命中计数是纯文本、无底色可压 alpha——淡出时显式设色
        //（含「无匹配」「查找中…」，用户复报它们不跟着变淡）
        let position_widget = text(position_label).size(uipx).font(uifont);
        let position_text: Element<'_, Message> = match label_color {
            Some(c) => position_widget.color(c).into(),
            None => position_widget.into(),
        };
        let options_row = row![
            checkbox(self.case_sensitive)
                .label(self.t(editpad_core::Key::FindCaseSensitive))
                .text_size(uipx)
                .font(uifont)
                .style(move |theme, status| find_checkbox_style(theme, status, dim))
                .on_toggle(Message::CaseToggled),
            // P70：正则模式开关（.* 是各编辑器通用的正则图标语义）
            checkbox(self.regex_enabled)
                .label(self.t(editpad_core::Key::FindRegexMode))
                .text_size(uipx)
                .font(uifont)
                .style(move |theme, status| find_checkbox_style(theme, status, dim))
                .on_toggle(Message::RegexToggled),
            // 整词匹配：命中前后均非词字符（正则模式下不参与——扫描与
            // 替换路径均按 regex 分支先行返回）
            checkbox(self.whole_word)
                .label(self.t(editpad_core::Key::FindWholeWord))
                .text_size(uipx)
                .font(uifont)
                .style(move |theme, status| find_checkbox_style(theme, status, dim))
                .on_toggle(Message::WholeWordToggled),
            // P123：命中计数（扫描在途给动态反馈；0 处也如实显示）
            position_text,
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        // ③替换行 / A8 目录行（两模式互斥）
        // 预览按钮：结果非空、扫描/预览/落盘都不在途才可用（预览只读，不落盘）
        let can_preview = !self.fif_results.is_empty()
            && self.fif_scan.is_none()
            && self.fif_preview_scan.is_none()
            && self.fif_apply_scan.is_none();
        // 「全部替换」只在预览给出可写文件后才出现——没有预览数字的批量写盘
        // 不允许存在（设计 §8 / R-30）
        let apply_visible = self
            .fif_replace_preview
            .as_ref()
            .is_some_and(|p| p.files > 0 && !p.targets.is_empty());
        let can_apply = apply_visible
            && !self.busy
            && self.fif_scan.is_none()
            && self.fif_preview_scan.is_none()
            && self.fif_apply_scan.is_none();
        let third_row: Element<'_, Message> = if self.fif_visible {
            let dir_text = match &self.fif_dir {
                Some(d) => d.display().to_string(),
                None => self.t(editpad_core::Key::FifDirUnnamed).to_owned(),
            };
            let dir_label = text(self.t(editpad_core::Key::FindDir).to_owned())
                .size(uipx)
                .font(uifont);
            let dir_label: Element<'_, Message> = match label_color {
                Some(c) => dir_label.color(c).into(),
                None => dir_label.into(),
            };
            let dir_path = text(dir_text).size(uipx).font(uifont);
            let dir_path: Element<'_, Message> = match label_color {
                Some(c) => dir_path.color(c).into(),
                None => dir_path.into(),
            };
            let scan_label = text(if self.fif_scan.is_some() {
                format!(
                    "{}{}{}",
                    self.t(editpad_core::Key::ScanProgressPrefix),
                    self.fif_progress.load(std::sync::atomic::Ordering::Relaxed),
                    self.t(editpad_core::Key::ScanProgressSuffix)
                )
            } else {
                String::new()
            })
            .size(uipx)
            .font(uifont);
            let scan_label: Element<'_, Message> = match label_color {
                Some(c) => scan_label.color(c).into(),
                None => scan_label.into(),
            };
            let dir_row = row![
                dir_label,
                // 长路径裁剪显示：不撑破定宽卡片（取舍：卡片内不可横向滚动）
                container(dir_path).width(Fill).clip(true),
                button(
                    text(self.t(editpad_core::Key::FindBrowse))
                        .size(uipx)
                        .font(uifont)
                )
                .style(move |theme, status| find_button_style(theme, status, dim))
                .on_press(Message::FifBrowseFolder),
                scan_label,
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            // 替换行：替换串与普通替换共用同一个字段。先「预览替换」只算
            // 次数、不写盘；预览给出可写文件后才出现「全部替换」（逐文件
            // .bak + 原子保存，见设计 §8 / R-30）。
            let mut replace_row = row![
                text_input(
                    self.t(editpad_core::Key::ReplaceQueryPlaceholder),
                    &self.replace_query
                )
                .size(uipx)
                .font(uifont)
                .on_input(Message::ReplaceQueryChanged)
                .style(move |theme, status| find_input_style(theme, status, dim))
                .width(Fill),
                button(
                    text(self.t(editpad_core::Key::FifPreviewReplace))
                        .size(uipx)
                        .font(uifont)
                )
                .style(move |theme, status| find_button_style(theme, status, dim))
                .on_press_maybe(can_preview.then_some(Message::FifPreviewReplace)),
            ];
            if apply_visible {
                replace_row = replace_row.push(
                    button(
                        text(self.t(editpad_core::Key::FindReplaceAll))
                            .size(uipx)
                            .font(uifont),
                    )
                    .style(move |theme, status| find_button_style(theme, status, dim))
                    .on_press_maybe(can_apply.then_some(Message::FifReplaceAll)),
                );
            }
            let replace_row = replace_row.spacing(8).align_y(Alignment::Center);
            let filter_row = row![
                text_input(
                    self.t(editpad_core::Key::FifIncludePlaceholder),
                    &self.fif_include
                )
                .size(uipx)
                .font(uifont)
                .on_input(Message::FifIncludeChanged)
                .style(move |theme, status| find_input_style(theme, status, dim))
                .width(Fill),
                text_input(
                    self.t(editpad_core::Key::FifExcludePlaceholder),
                    &self.fif_exclude
                )
                .size(uipx)
                .font(uifont)
                .on_input(Message::FifExcludeChanged)
                .style(move |theme, status| find_input_style(theme, status, dim))
                .width(Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            column![dir_row, filter_row, replace_row]
                .spacing(6)
                .width(Fill)
                .into()
        } else {
            row![
                text_input(
                    self.t(editpad_core::Key::ReplaceQueryPlaceholder),
                    &self.replace_query
                )
                .size(uipx)
                .font(uifont)
                .on_input(Message::ReplaceQueryChanged)
                .style(move |theme, status| find_input_style(theme, status, dim))
                .width(Fill),
                // P70：正则模式替换当前 = 对命中做 $1 展开替换
                button(
                    text(self.t(editpad_core::Key::FindReplaceCurrent))
                        .size(uipx)
                        .font(uifont)
                )
                .style(move |theme, status| find_button_style(theme, status, dim))
                .on_press_maybe(has_matches.then_some(if self.regex_enabled {
                    Message::ReplaceCurrentRegex
                } else {
                    Message::ReplaceCurrent
                })),
                // 扫描在途时禁用：此刻的全文快照可能是过期的
                button(
                    text(self.t(editpad_core::Key::FindReplaceAll))
                        .size(uipx)
                        .font(uifont)
                )
                .style(move |theme, status| find_button_style(theme, status, dim))
                .on_press_maybe((!scanning).then_some(Message::ReplaceAll)),
                // A7：对全部打开的标签页替换。禁用条件与「全部替换」同一条
                // （扫描在途时全文快照可能过期）；只读页会被跳过并在状态栏点名。
                button(
                    text(self.t(editpad_core::Key::FindReplaceAllTabs))
                        .size(uipx)
                        .font(uifont)
                )
                .style(move |theme, status| find_button_style(theme, status, dim))
                .on_press_maybe((!scanning).then_some(Message::ReplaceAllInTabs)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        };

        // ④面板开关行
        let panel_row = row![
            // 第 62 轮：查找全部结果面板开关（扫描在途/无命中时禁用；
            // A8：FIF 开态禁用——两套面板同槽互斥）
            button(
                text(self.t(editpad_core::Key::FindFindAll))
                    .size(uipx)
                    .font(uifont)
            )
            .style(move |theme, status| find_button_style(theme, status, dim))
            .on_press_maybe((has_matches && doc_nav).then_some(Message::FindAllToggled),),
            // A8：在文件中查找模式开关（F12 同义入口）
            button(
                text(if self.fif_visible {
                    self.t(editpad_core::Key::FindInFilesExit)
                } else {
                    self.t(editpad_core::Key::FindInFilesMode)
                })
                .size(uipx)
                .font(uifont)
            )
            .style(move |theme, status| find_button_style(theme, status, dim))
            .on_press(Message::FindInFilesToggled),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut card_body = column![grip, query_row, options_row, third_row, panel_row]
            .spacing(8)
            .width(Fill);
        // ⑤结果面板：查找全部 / 目录命中（同槽互斥，面板自身限高滚动）
        if self.find_all_visible && !self.fif_visible {
            card_body = card_body
                .push(rule::horizontal(1))
                .push(self.find_all_panel(uipx, uifont));
        }
        if self.fif_visible {
            card_body = card_body
                .push(rule::horizontal(1))
                .push(self.find_in_files_panel(uipx, uifont));
        }

        // 定宽 + 小窗钳制；高度按窗口钳制（结果面板内部滚动承接溢出）
        let card_w = FIND_CARD_W.min((self.viewport_size.0 - 32.0).max(320.0));
        // P153：点过正文（find_dimmed）后整框转半透明——背板换淡出色，
        // 卡片内文字/控件沿用原样式按同一 alpha 淡出。
        let card_style = if self.find_dimmed {
            popup_card_dim_style
        } else {
            popup_card_style
        };
        let card = opaque(
            container(card_body)
                .width(card_w)
                .max_height((self.viewport_size.1 - 48.0).max(160.0))
                .padding(10)
                .style(card_style),
        );
        // P153：卡片（含拖动条、空白处，**以及输入框/按钮本身**）接住左键
        // 按下 → 半透明态复位。必须用 [`crate::press_observer::PressObserver`]
        // 而非 `mouse_area`：输入框/按钮会捕获按下事件，`mouse_area` 在内容
        // 已捕获时不再自查（上游 `MouseArea::update` 的 `is_event_captured`
        // 早退），导致「点半透明框里的输入框不恢复」（用户复报）。
        // 观察层同时**消费**该按下——否则会继续下传给正文自绘控件，正文
        // 重新持焦并请求 IME，拼音组字串在查找框与正文各画一份（P151 症状
        // 复现，用户复报「旧 bug 又回来了」）。
        let card = PressObserver::new(card, Message::FindBoxPressed).into_element();
        // 位置由应用层持有（用户点单：浮层遮住目标行要能拖开）：
        // 默认 = 窗口中间偏上（名义高度参与居中），拖动后 = 钳制过的左上角。
        // 整层挂 `on_move`/`on_release` 追踪拖动：该层**不设 on_press**，
        // 点击照旧穿透到正文；`ButtonReleased` 上游不捕获（只发消息），
        // 所以正文拖拽/滚动条拖动不受影响。
        // P209：`on_move` **只在拖动期间挂**——整窗 Fill×Fill 的移动事件
        // 每来一条就是一次全窗 tiny-skia 栅格化，而面板开着时鼠标在正文
        // 里扫来扫是常态（空闲 CPU 的头号来源）。`on_release` 保持常挂：
        // 按下与松开可能落在同一次事件批里（视图重建还没发生），此时若
        // 监听位还没挂上就再也收不到松开，浮层会粘在光标上——宁可每拍
        // 一次点击的开销，也不赌那个窗口。
        // 用的时候再钳一次：拖动只在拖动那一刻按当时的视口钳制，之后窗口
        // 缩小/还原会把旧坐标变成"窗外"——`find_visible` 还是真，屏上却什么都
        // 没有（Ctrl+F 关开回到同一坐标），查找/替换整个不可用。
        let pos = self
            .find_pos
            .map(|p| self.clamp_find_pos(p))
            .unwrap_or_else(|| self.default_find_pos());
        let area = mouse_area(
            container(card)
                .width(Fill)
                .height(Fill)
                .align_x(iced::alignment::Horizontal::Left)
                .align_y(iced::alignment::Vertical::Top)
                .padding(Padding {
                    top: pos.y,
                    right: 0.0,
                    bottom: 0.0,
                    left: pos.x,
                }),
        )
        .on_release(Message::FindDragEnd);
        if self.find_drag.is_some() {
            area.on_move(Message::FindCursorMoved).into()
        } else {
            area.into()
        }
    }
    /// 查找浮层默认位置（窗口中间偏上；卡片高度按名义值 [`FIND_CARD_NOMINAL_H`]
    /// 参与居中——真实高度随结果面板开合变化，取名义值即可，且便于拖动钳制）。
    pub(crate) fn default_find_pos(&self) -> Point {
        let (w, h) = self.viewport_size;
        let card_w = FIND_CARD_W.min((w - 32.0).max(320.0));
        Point::new(
            ((w - card_w) * 0.5).max(8.0),
            ((h - FIND_CARD_NOMINAL_H) * 0.5).max(8.0),
        )
    }
    /// 拖动钳制：左上角留在窗口内（右下按名义尺寸留边，拖不出视野）。
    pub(crate) fn clamp_find_pos(&self, p: Point) -> Point {
        let (w, h) = self.viewport_size;
        let card_w = FIND_CARD_W.min((w - 32.0).max(320.0));
        Point::new(
            p.x.clamp(8.0, (w - card_w - 8.0).max(8.0)),
            p.y.clamp(8.0, (h - FIND_CARD_NOMINAL_H - 8.0).max(8.0)),
        )
    }
}
