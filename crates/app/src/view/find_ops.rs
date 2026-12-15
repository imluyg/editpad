//! 查找操作：命中跳转、逐处步进、替换当前、复制标签路径。
//!
//! （P158 自 view.rs 拆出，纯移动零行为变更。）

use super::*;

impl Editpad {
    /// 第 62 轮：按索引跳到「查找全部」结果面板中的某一条命中。
    /// 与 [`Self::step_match`] 同一 select_span 口径（len_chars 自带
    /// 选区跨度），只是定位方式从光标相对序改为面板行号直选。
    pub(crate) fn goto_match_index(&mut self, index: usize) {
        let Some(pos) = self.matches.hits().get(index).copied() else {
            return;
        };
        self.match_idx = Some(index);
        self.cur_handle
            .borrow_mut()
            .select_span(pos.line, pos.col, pos.len_chars);
        self.set_find_status(editpad_core::fmt_match_counter(
            self.lang(),
            index + 1,
            self.matches.hits().len(),
        ));
    }

    /// 第 63 轮：复制某页的完整路径或文件名到剪贴板。
    /// `target`：None = 活动页（热键），Some(i) = 指定页（右键菜单）；
    /// 未命名页无路径可写，给状态栏提示不产生剪贴板写入。
    pub(crate) fn copy_tab_ident(
        &mut self,
        target: Option<usize>,
        full_path: bool,
    ) -> Task<Message> {
        let idx = target.unwrap_or(self.active_tab);
        let Some(tab) = self.tabs.get(idx) else {
            return Task::none();
        };
        let Some(path) = tab.path.clone() else {
            self.set_status(self.t(editpad_core::Key::StCopyPathUntitled).to_owned());
            return Task::none();
        };
        let payload = if full_path {
            path.display().to_string()
        } else {
            path.file_name()
                .map(|n| n.display().to_string())
                .unwrap_or_else(|| path.display().to_string())
        };
        self.set_status(editpad_core::fmt_suffix(
            self.lang(),
            editpad_core::Key::StCopied,
            &payload,
        ));
        // P319：路径/文件名也是"复制过的东西"——走同一个出口入历史，
        // 不让第六个写入点游离在记账之外。
        self.clip_write(payload)
    }

    pub(crate) fn step_match(&mut self, forward: bool) -> Task<Message> {
        // A8「目录模式下文档导航禁用」当时只做在按钮那一侧（`doc_nav` 置灰），
        // 而同一个动作还有两条腿没闸：查找框的 `on_submit`（Enter）与热键
        // `find_next`／`find_prev`——两条都直接落到本函数，而动的是**文档命中表**
        // ＝目录结果的另一套数据源。改前的后果分两支：命中表非空时 Enter 把正文
        // 的选区跳到文档里的某一处、状态栏跟着报「第 N/M 处匹配」（用户此刻在
        // 目录模式，根本没在导航文档）；命中表为空时更糟——下面那支懒触发直接
        // 排一次**文档**扫描，既把正文高亮铺到目录模式上，又点亮 `find_scanning()`，
        // 于是〔全部替换〕〔跨标签全部替换〕两条臂静默早退（它们的热键同样不闸）
        // ＝按了没反应也没一句话。
        // 口径与 [`Self::schedule_active_scan`] 共用同一份：**模式决定动作**，
        // 目录模式下这个入口做的就是这个模式自己的搜索，本函数只服务文档命中表。
        if self.fif_visible {
            return self.schedule_active_scan();
        }
        if self.busy || self.find_query.is_empty() {
            return Task::none();
        }
        // 扫描在途：不基于过期命中表跳转
        if self.find_scanning() {
            self.set_status(self.t(editpad_core::Key::FindSearching).to_owned());
            return Task::none();
        }
        if self.matches.is_empty() {
            // 懒触发：开栏即按 Enter 而扫描还没排队过时，先补一次扫描
            return self.schedule_find_scan();
        }

        // 「上一个」以选区起点为原点：光标/选区正落在某命中上时一步跳到
        // 上一处——以命中末尾为原点会让第一按重新选中当前命中（需两按）；
        // 「下一个」维持光标（命中末尾）原点不变
        let (origin_line, origin_col) = {
            let ed = self.cur_handle.borrow();
            if forward {
                let mut origin = (ed.cursor.line, ed.cursor.col);
                // 零宽命中（`b*`／`\b`／`^` 这类）选完之后光标就停在它自己的
                // 起点上，而原点判据是 `col >=` ⇒ 下一次 Enter 又把同一格当成
                // "下一个"＝永久卡住。`>=` 本身要留着：相邻命中（前一格末尾
                // 正好是后一格的起点）靠它才不会被跳过。所以只把"当前这一格
                // 是零宽且正压在光标上"的那一种情形推出一个字符。
                if let Some(i) = self.match_idx {
                    if let Some(m) = self.matches.hits().get(i) {
                        if m.len_chars == 0 && (m.line, m.col) == origin {
                            origin.1 += 1;
                        }
                    }
                }
                origin
            } else {
                let (start, _) = ed.ordered_selection().unwrap_or((ed.cursor, ed.cursor));
                (start.line, start.col)
            }
        };
        let index = if forward {
            editpad_core::next_from(self.matches.hits(), origin_line, origin_col)
        } else {
            editpad_core::prev_from(self.matches.hits(), origin_line, origin_col)
        };
        self.match_idx = index;

        if let (Some(i), Some(pos)) = (
            index,
            index.and_then(|i| self.matches.hits().get(i).copied()),
        ) {
            // P26：选区跨度直接用命中自带的 len_chars（扫描器产出的
            // 「选区显示跨度」口径），不再按当前输入现算查询长度——
            // 单行命中两者相等，跨行命中的正确性由数据自身保证，
            // 不依赖「命中表与输入框同步」这条时序假设
            self.cur_handle
                .borrow_mut()
                .select_span(pos.line, pos.col, pos.len_chars);
            self.set_find_status(editpad_core::fmt_match_counter(
                self.lang(),
                i + 1,
                self.matches.hits().len(),
            ));
        }
        Task::none()
    }

    pub(crate) fn replace_current(&mut self) -> Task<Message> {
        if self.busy || self.find_query.is_empty() {
            return Task::none();
        }
        let effective_query = unescape_query(&self.find_query);
        let effective_replacement = unescape_query(&self.replace_query);
        let hit_selected = {
            let editor = self.cur_handle.borrow();
            editor.selected_text().is_some_and(|selected| {
                // 不能只看「按主导行尾归一后的字符串是否相等」：查询里的 `\n`
                // 能命中选区里实际的 U+2028 / VT 等异体行界，归一后仍不相等，
                // 旧判据会把真实命中当成未选中而跳过。直接复用查找内核的 token
                // 口径核验整段选区，与面板是否高亮完全同源。
                editpad_core::literal_matches_whole_text(
                    &selected,
                    &effective_query,
                    self.case_sensitive,
                )
            })
        };

        if hit_selected {
            // P10：替换后命中表已过期，排队后台重扫；「跳到下一个」等重扫完成
            // 后由用户再按（旧行为是同步重扫后立即跳，会卡大文档 UI）
            return self.commit_replaced_selection(&effective_replacement);
        }
        // 没有可替换的选区：行为不变——跳到下一个匹配
        self.step_match(true)
    }
}
