//! 视图层：应用主视图组装与各浮层/面板渲染（P158 自单文件 `view.rs` 拆为目录，
//! 纯移动零行为变更）。
//!
//! 本文件保留：
//! * 字体与语言 helper——`theme` / `ui_font` / `body_font` / `display_font_size` /
//!   `lang` / `t`，渲染层各处共用；
//! * **`view()` 主入口**——整棵应用视图树的组装，含菜单栏、标签条、正文区、
//!   状态栏与各浮层的叠加次序；
//! * 「查找全部」结果面板助手与浮层几何常量（`FIND_*`）、`enc_label`、
//!   `match_excerpt`、`PaletteEntry`。
//!
//! 分域 impl 见子模块：
//! * `overlays`——标签右键菜单、顶部菜单栏与各下拉菜单、命令面板、列编辑器对话框；
//! * `find_panel`——查找/替换浮层、查找全部结果面板、在文件中查找面板；
//! * `lifecycle`——窗口关闭与退出、退出前落盘、窗口标题；
//! * `restore`——会话恢复；`snapshots`——心跳快照；`scans`——扫描调度；
//! * `find_ops`——命中跳转与替换；`tab_menu`——标签右键面板。
//!
//! 约定：子模块里的私有方法经 `pub(super)` 跨文件可见；共享导入在本文件
//! **`pub(crate)` 再导出**（私有 `use` 不跨模块传递）。**`column` 宏是例外**——
//! 宏经 glob 再导出会与 prelude 撞名（E0659：`column` is ambiguous），故它
//! 不进枢纽，由用到它的子模块各自显式 `use iced::widget::column;`。

pub(crate) use super::*;
use iced::widget::column;

// 按域拆分的 impl 块（纯移动零行为变更；私有方法经 pub(super) 跨文件可见）
mod bookmarks_panel;
mod find_ops;
mod find_panel;
mod lifecycle;
// P259：抬到 `pub(crate)` 只为让 headless 用例能读到编码表与卡片高度算法
// （弹层本身只有 GUI 看得见，能测的就是这条几何关系）。
pub(crate) mod overlays;
mod restore;
mod scans;
// L-19：把查找扫描的执行体露给测试——测试与 `schedule_find_scan` 调同一份，
// 不在测试里重抄一遍探测/封顶逻辑（那正是本仓反复的"第二份口径"）。
// 只在测试构建里存在：生产构建没用它，留着会被 `unused_imports` 判红。
#[cfg(test)]
pub(crate) use scans::run_find_scan;
mod snapshots;
pub(crate) use snapshots::SnapshotProtection;
mod tab_menu;

/// 状态栏自适应断点：按**可用视口宽度**决定保留多少非关键信息。
/// 右侧的行尾 / 编码 / 语法三个按钮是文件身份与保存入口，任何断点下都必须
/// 保留；先让位的应是长路径，其次才是固定宽度的选区占位。
pub(crate) const STATUS_BAR_FULL_MIN_WIDTH: f32 = 1180.0;
pub(crate) const STATUS_BAR_MEDIUM_MIN_WIDTH: f32 = 1000.0;
pub(crate) const STATUS_BAR_FULL_PATH_WIDTH: f32 = 280.0;
pub(crate) const STATUS_BAR_MEDIUM_PATH_WIDTH: f32 = 120.0;
pub(crate) const STATUS_BAR_FULL_SELECTION_WIDTH: f32 = 110.0;

/// 状态栏布局参数。固定宽度的路径与空选区占位在窄窗里最占地方：中等宽度
/// 缩路径并让选区按实际文案占宽；小于断点后隐藏路径行，把全部宽度让给
/// 统计组和右侧身份按钮。`viewport_width <= 0` 是尚未收到 Resize 的测试
/// 夹具默认值，保持原宽布局以免凭空的零宽改变既有视图树。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StatusBarLayout {
    /// `None` = 不绘制路径；`Some(w)` = 定宽 w（超长尾部截断）。
    pub(crate) path_width: Option<f32>,
    /// `None` = 不用固定占位容器，有选区时按文案自然宽度占位。
    pub(crate) selection_width: Option<f32>,
    pub(crate) spacing: u32,
}

impl StatusBarLayout {
    pub(crate) fn for_viewport_width(width: f32) -> Self {
        if !width.is_finite() || width <= 0.0 || width >= STATUS_BAR_FULL_MIN_WIDTH {
            Self {
                path_width: Some(STATUS_BAR_FULL_PATH_WIDTH),
                selection_width: Some(STATUS_BAR_FULL_SELECTION_WIDTH),
                spacing: 12,
            }
        } else if width >= STATUS_BAR_MEDIUM_MIN_WIDTH {
            Self {
                path_width: Some(STATUS_BAR_MEDIUM_PATH_WIDTH),
                selection_width: None,
                spacing: 6,
            }
        } else {
            Self {
                path_width: None,
                selection_width: None,
                spacing: 6,
            }
        }
    }
}

pub(crate) use super::chrome_styles::{
    chrome_button_style, chrome_menu_item_active_style, chrome_menu_item_style, menubar_text_style,
    tab_close_style, tab_label_style, tab_pill_style,
};

impl Editpad {
    /// 设置偏好与当前系统明暗合成的生效明暗档。
    pub(crate) fn resolved_dark_mode(&self) -> bool {
        match self.settings.theme.as_str() {
            editpad_core::settings::THEME_DARK => true,
            editpad_core::settings::THEME_SYSTEM => self.system_dark,
            _ => false,
        }
    }

    /// 应用主题；高对比度由系统配色生成自定义 palette，显式浅/深主题保持原样。
    pub(crate) fn theme(&self) -> Theme {
        if let Some(colors) = self.high_contrast {
            colors.theme()
        } else if self.dark_mode {
            Theme::Dark
        } else {
            Theme::Light
        }
    }

    /// 重新解析主题并下发外观与无障碍状态到所有页面；Markdown 预览代次
    /// 同时推进，避免高对比度切换只换 palette 却命中旧的块/widget 缓存。
    pub(crate) fn refresh_theme(&mut self) {
        self.dark_mode = self.resolved_dark_mode();
        let high_contrast = self.high_contrast.is_some();
        let reduce_motion = self.reduce_motion;
        for tab in &mut self.tabs {
            let mut ed = tab.editor.borrow_mut();
            ed.apply_highlight_theme(self.dark_mode);
            ed.set_high_contrast(high_contrast);
            ed.set_reduce_motion(reduce_motion);
        }
        self.md_preview_seq
            .set(self.md_preview_seq.get().wrapping_add(1));
    }

    /// 设置里归一后的当前字号（显示与按钮可用性判断都用它）。
    pub(crate) fn display_font_size(&self) -> f32 {
        editor::normalize_font_size(self.settings.font_size)
    }

    /// P154：UI 字形族（菜单栏/工具栏/标签栏/状态栏/查找框/设置弹窗/命令
    /// 面板等**除正文与预览之外**的一切文字）。
    ///
    /// 族由界面语言决定（启动期解析、切语言即重解析，见
    /// [`crate::fonts::pick_ui_font_family`]）；未命中任何候选 → None，
    /// 此时回落 [`Font::DEFAULT`]（iced 默认无衬线），不引入失败模式。
    /// 与正文字体完全解耦：改正文不再影响 UI，改语言不再影响正文。
    pub(crate) fn ui_font(&self) -> Font {
        match self.ui_font_family {
            Some(name) => fonts::family_font(name),
            None => Font::DEFAULT,
        }
    }

    /// P155：当前界面语言（全部用户可见文案的取值依据）。
    ///
    /// 单一来源 = `Settings.language`（P155 起是 [`editpad_core::Lang`]
    /// 枚举）。视图层每帧现取即可：`Lang` 是 `Copy`，且切语言只改这一个
    /// 字段，不存在「两处语言状态失步」的可能。
    pub(crate) fn lang(&self) -> editpad_core::Lang {
        self.settings.language
    }

    /// P155：取一条界面文案（`Key::text` 的薄封装，只为让视图层的调用
    /// 短一点：`self.t(Key::MenuFile)`）。
    pub(crate) fn t(&self, key: editpad_core::Key) -> &'static str {
        key.text(self.settings.language)
    }

    /// 档3：状态栏最右那段「本页是什么语言」。无高亮（纯文本路径）⇒ `—`，
    /// 与编码那一格的空态同一个形状（这两段都是"文件身份"，不是消息）。
    ///
    /// 抽成方法而不是写在 `view()` 里：视图树夹具读得到几何、读不到文本，
    /// 但这句话本身（"未识别语言时到底显示什么"）得能被用例钉住——与
    /// [`Self::palette_empty_label`] 同一条理由。
    pub(crate) fn status_syntax_label(&self) -> String {
        self.cur_handle
            .borrow()
            .highlight_syntax_name()
            .unwrap_or_else(|| "—".to_owned())
    }

    /// 当前页的常驻编辑模式徽标（状态栏显示）：覆写、只读、文件监视。
    ///
    /// 这三种状态此前只在切换瞬间往状态栏写一句文字，下一次编辑、保存或
    /// 别的提示一来就消失，用户随后打字时已看不出自己处于覆写/只读/监视。
    /// 徽标每帧从当前页的真实状态现取，打字不把它清掉；换文档令编辑器复位
    /// `overwrite` 时它会同步消失，不再出现“模式悄悄没了”的不可见切换。
    /// 只读与监视按页保留各自状态，切页/切回自然跟当前页走。
    ///
    /// 顺序固定为 覆写 → 只读 → 监视；短标签保证状态栏在最小窗口宽度仍放得下。
    pub(crate) fn status_mode_badges(&self) -> Vec<&'static str> {
        let mut badges = Vec::new();
        {
            let editor = self.cur_handle.borrow();
            if editor.overwrite {
                badges.push(self.t(editpad_core::Key::StatusOverwriteBadge));
            }
            if editor.read_only {
                badges.push(self.t(editpad_core::Key::StatusReadOnlyBadge));
            }
        }
        if self.tab().monitor {
            badges.push(self.t(editpad_core::Key::StatusMonitorBadge));
        }
        badges
    }

    /// 正文字形族（P34 换装点，**只作用于正文与 Markdown 预览**）。
    /// 生效族名 Some → 以 `Family::Name` 引用（系统字体已在 fontdb 里，
    /// 无需装载字节）；None / 未配置 → 默认等宽（P33 的 CJK 钉字仍生效）。
    /// iced 排版缓存按 Font 值做键——运行期换族即换键，无陈旧缓存问题。
    /// P154 拆分：本体不再供 UI 使用（UI 走 [`Self::ui_font`]）。
    pub(crate) fn body_font(&self) -> Font {
        match self.active_font_family {
            Some(name) => Font {
                family: iced::font::Family::Name(name),
                ..editor::BODY_FONT
            },
            None => editor::BODY_FONT,
        }
    }

    // ---------- 周期快照心跳（P31） ----------

    // ---------- 关窗流（P29 快照直退） ----------

    // ---------- 启动会话恢复（P30） ----------

    // ---------- 查找 / 替换内部逻辑 ----------

    // ---------- 展示辅助 ----------

    // 设置面板渲染（settings_panel/sidebar/content/row_widget/stepper/font_picker 等 8 方法）已迁往 settings_ui.rs（第 82 轮 Phase 2a）

    pub(crate) fn view(&self) -> Element<'_, Message> {
        // P22 第三批：当前页是否为 Markdown（决定预览按钮可用性）
        let is_markdown =
            self.cur_handle.borrow().highlight_syntax_name().as_deref() == Some("Markdown");
        // P33/P36：UI 全部控件与正文同族，字号固定不随正文缩放——
        // Ctrl+滚轮（P48）与设置面板只调节文件内容；P34：族随设置切换
        let uipx = editor::ui_font_px();
        let uifont = self.ui_font();

        // 第 69 轮：顶部菜单栏——整条包 mouse_area 跟踪指针作浮层锚点（仿标签条
        // P39 模式）；展开的菜单以高亮态标示。功能项自工具栏收编迁移（见各
        // menubar_panel）。
        // 第 76 轮（用户点单）：按钮改纯文字扁平（menubar_text_style，
        // 无背景无边框无凸起），行高压缩（按钮 padding [1,8] + 行内
        // padding [0,4]）——看起来不像按钮、更紧凑。
        // 数组长度即 `MENU_BAR_SLOTS`：合并/新增菜单必须同步改那处常量，
        // 否则这里编译不过（曾出现条带越界点击弹出错位菜单）。
        let menu_names: [editpad_core::Key; crate::chrome::MENU_BAR_SLOTS] = [
            editpad_core::Key::MenuFile,
            editpad_core::Key::MenuEdit,
            editpad_core::Key::MenuView,
            editpad_core::Key::MenuSettings,
        ];
        let mut menubar_inner = row![].spacing(4);
        for (idx, name) in menu_names.iter().enumerate() {
            let open = self.menu_bar_open == Some(idx);
            menubar_inner = menubar_inner.push(
                button(text(self.t(*name)).size(uipx).font(uifont))
                    .padding([1, 8])
                    .style(move |theme, status| menubar_text_style(theme, status, open))
                    .on_press_maybe((!self.busy).then_some(Message::MenuToggled(idx))),
            );
        }
        let menubar = mouse_area(menubar_inner.padding([0, 4])).on_move(Message::MenubarHovered);

        // 第 70 轮：工具栏整体移除——打开/保存/查找/设置全部由顶部菜单
        // 栏承载（用户裁决：与文件菜单重复）；置脏指示由标签页 ● 前缀
        // （P21）与标题栏承担。查找/替换快捷入口 = Ctrl+F 与编辑菜单。

        // P21 标签条：恒显示（单页也给出「当前文件名」的可见反馈）。
        // 点击切换；置脏页带 ● 前缀；活动页加 ▸ 指示；固定页加 📌（P28）。
        // P28：按钮外包 mouse_area 捕获右键弹菜单——MouseArea 先把事件
        // 交给子组件，左键被 button 捕获后自身跳过，故切换不受影响；
        // 右键无人捕获，落到 on_right_press。
        // P39：整条标签条再包一层 mouse_area 跟踪指针位置（浮层菜单
        // 锚点数据源；只在标签条悬停时产生消息，量级可忽略）。
        let mut body = column![menubar, rule::horizontal(1)];
        // issue #8：单文件窗口整条标签条不渲染（含右端「+」新建按钮与空白双击
        // 入口），菜单栏保留。「窗口形态」的唯一开关就是这里。
        if !self.launch.single_file {
            // P100 勘误：P98 把「空白双击」命中面从 Fill 占位按钮改到外层
            // mouse_area 时，strip Row 默认 Shrink 宽——外层鼠标区只盖住
            // 标签本身，右侧空白不在命中面内，双击无消息。补 width(Fill)
            // 让整条标签条横贯窗口（无任何 Fill 高子项，P98 的半窗回归
            // 不会重现），外层 on_double_click 全覆盖右侧空白。
            let mut strip = row![].spacing(2).padding([4, 6]).width(Fill);
            // 注：窗口标题栏图标见 [`crate::window_title_icon`]（main.rs）；
            // 标签条保持纯文本前缀（▸ 活动 / ● 置脏 / 📌 固定，P21/P28
            // 语义，用户点名「标签栏黑点保持原样」不动）。
            for (i, tab) in self.tabs.iter().enumerate() {
                // P55：就地重命名——该页的标签按钮替换为输入框 + ✓/× 微型按钮
                // （Enter 等价 ✓；Esc 走 BarsDismissed 取消）
                if self.renaming_tab == Some(tab.id) {
                    strip = strip.push(
                        row![
                            text_input(
                                self.t(editpad_core::Key::RenamePlaceholder),
                                &self.rename_input
                            )
                            .id(rename_input_id()) // P64：与聚焦操作同源
                            .size(uipx)
                            .font(uifont)
                            .on_input(Message::TabRenameInputChanged)
                            .on_submit(Message::TabRenameCommitted)
                            .width(150),
                            button(text("✓").size(uipx).font(uifont))
                                .padding([2, 7])
                                .style(chrome_button_style)
                                .on_press(Message::TabRenameCommitted),
                            button(text("×").size(uipx).font(uifont))
                                .padding([2, 7])
                                .style(chrome_button_style)
                                .on_press(Message::TabRenameCancelled),
                        ]
                        .spacing(2)
                        .align_y(Alignment::Center),
                    );
                    continue;
                }
                let marker = if i == self.active_tab { "▸ " } else { "  " };
                let pin = if tab.pinned { "📌 " } else { "" };
                // 后台页正在装载：行不画在用户眼前，但这一页要有标记可寻
                let loading = if self.tab_is_loading(tab.id) {
                    "⟳ "
                } else {
                    ""
                };
                // 待载入页：正文仍在快照里，点击会先尝试按内存预算载入。
                let pending = if tab.is_deferred() { "⏳ " } else { "" };
                // P168：页签名走当前界面语言——此前 display_name() 硬编码
                // 中文，英文界面下标签仍是「未命名N」（状态栏/重命名占位
                // 已是 UntitledN，同屏混排，用户复报）。
                let tab_label = tab.display_name_in(self.lang());
                // P57：页签换中性样式——活动页淡底描边、非活动透明悬停淡染
                let active = i == self.active_tab;
                // P112：页签 = 「胶囊容器 + 文字按钮 + × 关闭按钮」。
                // 胶囊底画在容器上（活动/悬停染色），内部两个按钮全透明
                // 扁平——若底色由两个按钮各自画会露接缝；悬停数据源 =
                // 指针进出页签的 TabHovered（纯 UI 态）。× 与右键菜单
                // 「关闭」同消息同口径（置脏弹确认条、busy 置灰），固定
                // 页不渲染 ×（豁免口径与菜单一致）；文字按钮仍承接
                // SwitchTab（含 P65 双击重命名）。
                let closeable = !tab.pinned;
                let mut pill = row![button(
                    text(format!("{marker}{pin}{loading}{pending}{}", tab_label))
                        .size(uipx)
                        .font(uifont),
                )
                .padding(Padding {
                    top: 2.0,
                    right: if closeable { 4.0 } else { 10.0 },
                    bottom: 2.0,
                    left: 10.0,
                })
                .style(tab_label_style)
                .on_press_maybe((!self.busy).then_some(Message::SwitchTab(i))),]
                .align_y(Alignment::Center);
                if closeable {
                    pill = pill.push(
                        button(text("×").size(uipx).font(uifont))
                            .padding([2, 8])
                            .style(tab_close_style)
                            .on_press_maybe((!self.busy).then_some(Message::CloseTabAt(i))),
                    );
                }
                let hovered = self.hovered_tab == Some(i);
                let pill_area = mouse_area(
                    container(pill).style(move |theme| tab_pill_style(theme, active, hovered)),
                )
                .on_enter(Message::TabHovered(Some(i)))
                .on_exit(Message::TabHovered(None))
                .on_right_press(Message::TabContextMenu(i));
                // 中键关闭（主流浏览器/编辑器手感）；置脏确认与固定页
                // 豁免由 CloseTabAt 处理器统一判定，busy 守卫与 × 按钮同口径
                let pill_area = if self.busy {
                    pill_area
                } else {
                    pill_area.on_middle_press(Message::CloseTabAt(i))
                };
                strip = strip.push(pill_area);
            }
            // 右端常驻「+」：标签条不换行、不滚动，放在最后一个标签之后会随
            // 页数增多被顶出可视区；`space().width(Fill)` 把按钮固定在右缘。
            strip = strip.push(iced::widget::space().width(Fill));
            strip = strip.push(
                button(text("+").size(uipx).font(uifont))
                    .padding([2, 8])
                    .style(chrome_button_style)
                    .on_press_maybe((!self.busy).then_some(Message::NewTab)),
            );
            // 第 76 轮（用户点单）：标签条右侧空白区双击新建标签页——
            // 命中面就是整条标签条本身（外层 mouse_area 的 on_double_click）：
            // 标签按钮/重命名输入框会先消费左键（iced 事件委托语义，P28
            // 同款），空白区无子组件消费 → 双击判定落在外层。因此**不**
            // 需要额外的 Fill 按钮占位（此前版本用 Space(Fill, Fill) 撑高
            // 了标签条、占半窗——已移除）。双击现有标签不触发（其 click
            // 被 button 消费），与 P65 重命名互不干扰。
            body = body.push(
                mouse_area(strip)
                    .on_move(Message::CursorMoved)
                    .on_double_click(Message::TabStripBlankPressed),
            );
        }

        // 中间主区域：Markdown 预览面板 或 自绘虚拟化编辑器
        // P34：两路都按设置的字形族渲染（预览属内容渲染随族切换；
        // 画布经 view_with_font 每帧传参，无跨帧同步状态）
        let content_font = self.body_font();
        if self.preview_visible && is_markdown {
            // O-6：解析结果按「页 id + 内容版本 + 正文纪元 + 字节数 + 行数」缓存。签名
            // 一致时不再 `doc.to_text()` 拷全文、不再 `parse_markdown` 全量
            // 重解析，只重建 widget 树（即时模式每帧本就要重建）。
            // 版本不足以单独作键：`Tab::version` 只在真实改动时 +1、装载不
            // 回卷。⚠️ P469 勘误：原来这句话下面的那两个"O(1) 文档指纹"被当成能挡住
            // 「同一未编辑页被换成等长文件」，实测挡不住——等字节、等行数的一次外部
            // 重载三个分量照旧 ⇒ 预览停在上一版且不自愈。真正的那一维是
            // `content_epoch`（`invalidate_highlight_span` 是全部正文突变的唯一汇点，
            // `reset_document` 也经它，P162）。两个指纹留着当第二道闸，各自 O(1)。
            // 键含页 id：切页不得沿用别页的块表。
            // 整个构建在缓存的可变借用内完成——`markdown_preview_element`
            // 返回 `Element<'static>`（逐 span 克隆文本），引用不带出借用期。
            let tab = &self.tabs[self.active_tab];
            let key: crate::md_preview::MdPreviewKey = {
                let core = tab.editor.borrow();
                (
                    tab.id,
                    tab.version,
                    core.content_epoch,
                    core.doc.text_len_bytes(),
                    core.doc.line_count(),
                )
            };
            // 相对路径链接的基准目录＝本页所在目录（未落盘的页没有基准 ⇒
            // 相对链接只作文字、不给可点外观）。
            let doc_dir: Option<std::path::PathBuf> = tab
                .path
                .as_ref()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()));
            // P454：截断提示要报"本档多大"——O(1) 的文档字节数，与解析无关。
            let doc_bytes = {
                let editor = tab.editor.borrow();
                editor.doc.text_len_bytes()
            };
            let preview = {
                let mut cache = self.md_preview_cache.borrow_mut();
                // 第 316 轮：解析缓存**按页留几槽**（单槽时切一次标签页＝整篇重解一遍），
                // 命中就把那一槽提到最前 ⇒ `cache[0]` 始终是屏幕上这一版的块表。
                if let Some(at) = cache.iter().position(|(k, _)| *k == key) {
                    if at > 0 {
                        let slot = cache.remove(at);
                        cache.insert(0, slot);
                    }
                } else {
                    // 换版还不许的这一帧**不必付全篇重解析**：改前只有 widget 树的换版
                    // 被 300 ms 节流管住，`to_text()`＋`parse_markdown` 一直在窗口外面——
                    // 连打 30 键现量＝整篇重解析 31 次（353 KB 那档一次 4.05 ms）。
                    // 跳过时继续用 `cache[0]`：旧树自足（每个 span 的文本都已克隆成 owned
                    // Fragment），画的是本页上一版而不是错内容。
                    // 例外＝屏幕上不是这一页（含首帧没槽）：那不许等窗口，别页的块表一张
                    // 也不许借，借了就是把另一篇文档渲在这一页的预览里。
                    let on_screen = cache.first().map(|(k, _)| k.0);
                    if !on_screen.is_some_and(|id| id == key.0)
                        || md_preview_can_swap(self.md_preview_swap_at.get())
                    {
                        note_parse();
                        // P454：只解析**前缀**——建树只用到额度内的块，整篇物化 +
                        // 整篇解析对大档是纯白付（10 MB 档 release 227 ms）。
                        // 文档大小另存一份给截断提示（O(1)，不依赖解析）。
                        let cap = crate::md_preview::md_preview_source_cap();
                        let text = {
                            let editor = tab.editor.borrow();
                            crate::md_preview::md_preview_source(&editor.doc, cap)
                        };
                        let blocks =
                            std::rc::Rc::new(editpad_core::markdown::parse_markdown(&text));
                        cache.insert(0, (key, blocks));
                        cache.truncate(MD_PREVIEW_CACHE_SLOTS);
                        // 每一遍重建都发一个新号：`MdCached` 的依赖指纹光看块表指针不成立
                        // （旧 Rc 一释放，分配器很可能把同一地址给下一份等长 Vec）
                        self.md_preview_seq.set(self.md_preview_seq.get() + 1);
                    }
                }
                // P408：预览树交给 `MdCached` 缓存——依赖（块表＋字号＋主题＋字形族＋
                // 基准目录）不变就复用上一次的 widget，`Rich` 的排版缓存因此跨帧存活。
                let shown = cache.first().expect("上一步刚确保证非空").1.clone();
                let headings = crate::md_preview::md_preview_headings(&shown);
                let anchors_hash = crate::md_preview::md_outline_stamp(&headings);
                let px = self.display_font_size();
                let theme = self.theme();
                let base = content_font;
                let dir = doc_dir.clone();
                // 截断提示是界面文案（随语言切换）⇒ 它同时是**建树入参**与**复用键的一维**
                let trunc_note = self.t(editpad_core::Key::MdPreviewTruncated);
                let copy_label = self.t(editpad_core::Key::StMdCodeCopied);
                let copy_label = if copy_label.contains("复制") {
                    "复制"
                } else {
                    "Copy"
                };
                let render = md_render_stamp(
                    px,
                    self.dark_mode,
                    self.active_font_family,
                    dir.as_deref(),
                    trunc_note,
                    copy_label,
                    anchors_hash,
                );
                let key_hash = md_preview_key(
                    self.md_preview_seq.get(),
                    Rc::as_ptr(&shown) as usize,
                    render,
                );
                // P408：预览树**握在应用状态里**跨帧复用——只有依赖（块表＋字号＋主题＋
                // 字形族＋链接基准目录）变了才重建；`Rich` 的排版缓存活在 widget 实例上，
                // 复用实例才不再逐帧重折整篇字。
                let tree = md_preview_tree_for(
                    &self.md_preview_tree,
                    &self.md_preview_swap_at,
                    key_hash,
                    tab.id,
                    || {
                        markdown_preview_element(
                            &shown,
                            px,
                            base,
                            theme,
                            dir.as_deref(),
                            render,
                            &self.md_block_cache,
                            trunc_note,
                            doc_bytes,
                            &self.md_preview_geometry,
                            copy_label,
                        )
                    },
                );
                let preview_core: Element<'static, Message> = Element::new(MdCached::new(tree));
                // 大纲只覆盖实际显示的预算内标题；窄窗口让出这一列保证预览可读。
                if headings.is_empty()
                    || self.viewport_size.0 < crate::md_preview::MD_OUTLINE_MIN_WIDTH
                {
                    preview_core
                } else {
                    let active =
                        crate::md_preview::md_outline_active(&headings, &self.md_preview_geometry);
                    let mut outline = column![].spacing(1).padding([8, 4]);
                    for (idx, h) in headings.iter().enumerate() {
                        let label = crate::md_preview::md_outline_title(&h.title, 20);
                        let style = if active == Some(idx) {
                            chrome_menu_item_active_style
                        } else {
                            chrome_menu_item_style
                        };
                        let btn = button(text(label).size(13.0).font(content_font).width(Fill))
                            .width(Fill)
                            .padding([3, 4])
                            .style(style)
                            .on_press(Message::MdJumpToHeading {
                                block: h.block,
                                slug: h.slug.clone(),
                            });
                        let depth = h.level.saturating_sub(1).min(5) as u16 * 8;
                        outline = outline
                            .push(container(btn).padding(Padding::default().left(depth as f32)));
                    }
                    let outline_col = scrollable(outline)
                        .id("md-outline-scroll")
                        .width(iced::Length::Fixed(crate::md_preview::MD_OUTLINE_WIDTH))
                        .height(Fill);
                    row![outline_col, rule::vertical(1), preview_core]
                        .spacing(0)
                        .width(Fill)
                        .height(Fill)
                        .into()
                }
            };
            // P407 分栏：开预览不再把正文整块摘掉——左半继续可编辑、右半实时跟着
            // 变（改前 `if preview_visible` 走预览、`else` 才走正文，"边写边看"这条
            // 最常用手势根本做不到）。两个容器都 width/height Fill ⇒ 等分，
            // 1px 竖线是两块的分界（不是可拖的分隔条，那要新增"栏宽"这份状态）。
            body = body.push(
                row![
                    container(self.cur_handle.view(content_font))
                        .width(Fill)
                        .height(Fill),
                    rule::vertical(1),
                    container(preview).width(Fill).height(Fill),
                ]
                .spacing(0)
                .width(Fill),
            );
        } else {
            body = body.push(self.cur_handle.view(content_font));
        }

        // 进度行只画在**属主页**上：恢复链与后台页装载不抢焦点，若无条件按
        // 活动页渲染，用户会在自己正看的文档下面看到另一个文件的进度条。
        if self.progress_belongs_to_active() {
            if let Some((bytes_read, total_bytes)) = self.progress {
                let name = self
                    .active_load
                    .as_ref()
                    .and_then(|j| j.path.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let percent = if total_bytes == 0 {
                    0
                } else {
                    // 128 位中间量：不让 "bytes×100" 在极端档回绕
                    (bytes_read as u128 * 100 / total_bytes as u128).min(100)
                };
                body = body.push(
                    row![
                        text(format!(
                            "{}{}",
                            self.t(editpad_core::Key::StOpeningPrefix),
                            name
                        ))
                        .size(uipx)
                        .font(uifont),
                        container(progress_bar(
                            0.0..=total_bytes.max(1) as f32,
                            bytes_read as f32
                        ))
                        .width(Fill),
                        text(format!(
                            "{percent}%  {} / {} KB",
                            bytes_read / 1024,
                            total_bytes.max(1) / 1024
                        ))
                        .size(uipx)
                        .font(uifont),
                        button(
                            text(self.t(editpad_core::Key::ButtonCancel))
                                .size(uipx)
                                .font(uifont)
                        )
                        .padding([2, 10])
                        .style(chrome_button_style)
                        .on_press(Message::CancelLoad),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .padding([6, 10]),
                );
            }
        }

        if self.recents_visible {
            let mut panel = column![].spacing(2).padding([4, 10]);
            if self.settings.recent_files.is_empty() {
                panel = panel.push(
                    text(self.t(editpad_core::Key::RecentsEmpty))
                        .size(uipx)
                        .font(uifont)
                        .color([0.5, 0.5, 0.5]),
                );
            }
            for entry in &self.settings.recent_files {
                panel = panel.push(
                    button(container(text(entry).size(uipx).font(uifont)).width(Fill))
                        .width(Fill)
                        .style(chrome_menu_item_style)
                        .on_press_maybe(
                            (!self.busy).then_some(Message::RecentSelected(entry.clone())),
                        ),
                );
            }
            // 第 64 轮：会话内「上次关闭」栈非空时，置顶提供一键恢复
            if !self.closed_stack.is_empty() {
                panel = panel.push(
                    button(
                        container(
                            text(format!(
                                "{}{}{}",
                                self.t(editpad_core::Key::RecentReopenPrefix),
                                self.closed_stack[0]
                                    .file_name()
                                    .map(|n| n.display().to_string())
                                    .unwrap_or_else(|| self.closed_stack[0].display().to_string()),
                                self.t(editpad_core::Key::RecentReopenSuffix)
                            ))
                            .size(uipx)
                            .font(uifont),
                        )
                        .width(Fill),
                    )
                    .width(Fill)
                    .style(chrome_menu_item_style)
                    .on_press_maybe((!self.busy).then_some(Message::ReopenLastClosedFile)),
                );
            }
            // P20 隐私出口：一键抹掉 config.toml 里的全部历史路径
            if !self.settings.recent_files.is_empty() {
                panel = panel.push(
                    row![
                        button(
                            text(self.t(editpad_core::Key::RecentsClear))
                                .size(uipx)
                                .font(uifont)
                        )
                        .padding([2, 8])
                        .style(chrome_button_style)
                        .on_press_maybe((!self.busy).then_some(Message::RecentsCleared)),
                        text(self.t(editpad_core::Key::RecentsClearHint))
                            .size(uipx)
                            .font(uifont)
                            .color([0.5, 0.5, 0.5]),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            body = body.push(rule::horizontal(1)).push(panel);
        }

        // P150：查找/替换/结果面板不再作为底部停靠行挤占正文——改由
        // view 尾部的居中轻浮层承载（find_overlay + Stack 组装处）。
        // 正文可用面积不再随查找栏开关变化。

        if self.goto_visible {
            body = body.push(rule::horizontal(1)).push(
                row![
                    text(self.t(editpad_core::Key::GotoTitle))
                        .size(uipx)
                        .font(uifont),
                    text_input(self.t(editpad_core::Key::GotoPlaceholder), &self.goto_input)
                        .id(goto_input_widget_id()) // P151 同款：聚焦操作要与它同源
                        .size(uipx)
                        .font(uifont)
                        .on_input(Message::GotoInputChanged)
                        .on_submit(Message::GotoSubmit)
                        .width(140),
                    button(
                        text(self.t(editpad_core::Key::GotoButton))
                            .size(uipx)
                            .font(uifont)
                    )
                    .style(chrome_button_style)
                    .on_press(Message::GotoSubmit),
                    button(text("×").size(uipx).font(uifont))
                        .style(chrome_button_style)
                        .on_press(Message::GotoToggled),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .padding([6, 10]),
            );
        }

        // P27 设置弹窗：P40 起为居中浮层模态（见 view 尾部 Stack 组装），
        // 不再内嵌推进 body 列。

        // 未保存关闭确认条：置于状态区域上方
        if self.confirm_visible {
            let deferred_dirty = self.tabs.iter().filter(|t| t.is_deferred()).count();
            let mut confirm_text = self.t(editpad_core::Key::CloseConfirmDirty).to_owned();
            if deferred_dirty > 0 {
                confirm_text.push(' ');
                confirm_text.push_str(&editpad_core::fmt_deferred_close_warn(
                    self.lang(),
                    deferred_dirty,
                ));
            }
            body = body.push(rule::horizontal(1)).push(
                row![
                    text(confirm_text).size(uipx).font(uifont),
                    button(
                        text(self.t(editpad_core::Key::ButtonSaveAndClose))
                            .size(uipx)
                            .font(uifont)
                    )
                    .padding([4, 12])
                    .style(chrome_button_style)
                    .on_press_maybe((!self.busy).then_some(Message::ConfirmSaveAndClose)),
                    button(
                        text(self.t(editpad_core::Key::ButtonDiscardChanges))
                            .size(uipx)
                            .font(uifont)
                    )
                    .padding([4, 12])
                    .style(chrome_button_style)
                    .on_press(Message::DiscardAndClose),
                    button(
                        text(self.t(editpad_core::Key::ButtonCancel))
                            .size(uipx)
                            .font(uifont)
                    )
                    .padding([4, 12])
                    .style(chrome_button_style)
                    .on_press(Message::CancelClose),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .padding([6, 10]),
            );
        }

        // P21 标签页关闭确认：骨架版仅提供「放弃更改并关闭」出口，
        // 想保留改动请先 Ctrl+S（完整保存后关闭随 P21 完整版补齐）
        if let Some(idx) = self.close_confirm_idx() {
            let deferred = self.tabs.get(idx).is_some_and(|t| t.is_deferred());
            // 未命名页没有归属路径：按钮文案改为〔另存为并关闭〕，点击先开
            // 另存为对话框；已命名页沿用〔保存并关闭〕。
            let untitled = self.tabs.get(idx).is_some_and(|t| t.path.is_none());
            let save_label = if untitled {
                editpad_core::Key::ButtonSaveAsAndClose
            } else {
                editpad_core::Key::ButtonSaveAndClose
            };
            // 待载入页还没有可保存的正文：不提供「保存并关闭」，只留
            // 〔放弃更改并关闭〕与〔取消〕，并在文案里说清后果。
            let title = if deferred {
                editpad_core::fmt_deferred_tab_close_warn(self.lang(), idx.saturating_add(1))
            } else {
                format!(
                    "{}{}{}",
                    self.t(editpad_core::Key::TabIndexDirtyPrefix),
                    idx.saturating_add(1),
                    self.t(editpad_core::Key::TabIndexDirtyMiddle),
                )
            };
            let mut bar = row![
                text(title).size(uipx).font(uifont),
                button(
                    text(self.t(editpad_core::Key::ButtonDiscardAndClose))
                        .size(uipx)
                        .font(uifont)
                )
                .padding([4, 12])
                .style(chrome_button_style)
                .on_press(Message::ConfirmCloseTabDiscard(idx)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .padding([6, 10]);
            if !deferred {
                // P21 完整版：已命名页可直接「保存并关闭」；未命名页改走
                // 另存为对话框（成功后同样关闭）
                bar = bar.push(
                    button(text(self.t(save_label)).size(uipx).font(uifont))
                        .padding([4, 12])
                        .style(chrome_button_style)
                        .on_press_maybe(
                            // S-1：idx 由页 id 现地解析（close_confirm_idx），恒在界内；
                            // 这里的 get 只当保险，不再是防陈旧下标越界的兜底
                            (!self.busy && self.tabs.get(idx).is_some())
                                .then_some(Message::CloseTabSave(idx)),
                        ),
                );
            }
            bar = bar.push(
                button(
                    text(self.t(editpad_core::Key::ButtonCancel))
                        .size(uipx)
                        .font(uifont),
                )
                .padding([4, 12])
                .style(chrome_button_style)
                .on_press(Message::CancelCloseTab),
            );
            body = body.push(rule::horizontal(1)).push(bar);
        }

        // P28 批量关闭确认条：关闭其他/右侧的目标中有置脏页时弹一次，
        // 确认后统一放弃并移除（固定页本就不在目标列表内）
        if let Some(targets) = &self.batch_close_confirm {
            // P213：targets 是页 id（数量 = 条数，置脏数按 id 现地查）
            let total = targets.len();
            let dirty = targets
                .iter()
                .filter(|&&id| self.tabs.iter().any(|t| t.id == id && t.dirty))
                .count();
            // 批量放弃同样会丢弃尚未载入的未保存页：单独点名，避免用户
            // 以为只是关掉普通脏页。
            let deferred = targets
                .iter()
                .filter(|&&id| self.tabs.iter().any(|t| t.id == id && t.is_deferred()))
                .count();
            let mut batch_text = format!(
                "{}{}{}{}{}",
                self.t(editpad_core::Key::BatchCloseConfirmPrefix),
                total,
                self.t(editpad_core::Key::BatchCloseConfirmMiddle),
                dirty,
                self.t(editpad_core::Key::BatchCloseConfirmMiddle2),
            );
            if deferred > 0 {
                batch_text.push(' ');
                batch_text.push_str(&editpad_core::fmt_deferred_close_warn(
                    self.lang(),
                    deferred,
                ));
            }
            body = body.push(rule::horizontal(1)).push(
                row![
                    text(batch_text).size(uipx).font(uifont),
                    button(
                        text(self.t(editpad_core::Key::ButtonDiscardAndClose))
                            .size(uipx)
                            .font(uifont)
                    )
                    .padding([4, 12])
                    .style(chrome_button_style)
                    .on_press(Message::ConfirmBatchCloseDiscard),
                    button(
                        text(self.t(editpad_core::Key::ButtonCancel))
                            .size(uipx)
                            .font(uifont)
                    )
                    .padding([4, 12])
                    .style(chrome_button_style)
                    .on_press(Message::CancelBatchCloseTabs),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .padding([6, 10]),
            );
        }

        // 待载入页操作提示条：预算不足 / 单页超限 / 读取失败 / 丢弃二次确认。
        // 提示按页 id 定位目标；目标页已不在（或被移除、已载入）时不渲染。
        if let Some(prompt) = self.deferred_prompt {
            if let Some(tab) = self
                .tabs
                .iter()
                .find(|t| t.id == prompt.tab_id && t.is_deferred())
            {
                use crate::state::DeferredPromptKind;
                let lang = self.lang();
                let name = tab.display_name_in(lang);
                let retry = || {
                    (
                        self.t(editpad_core::Key::ButtonDeferredRetry).to_owned(),
                        Message::DeferredLoadRequested(prompt.tab_id),
                    )
                };
                let discard = || {
                    (
                        self.t(editpad_core::Key::ButtonDeferredDiscard).to_owned(),
                        Message::DeferredDiscardRequested(prompt.tab_id),
                    )
                };
                let dismiss = || {
                    (
                        self.t(editpad_core::Key::ButtonDismissPrompt).to_owned(),
                        Message::DeferredPromptDismissed,
                    )
                };
                let (message, actions): (String, Vec<(String, Message)>) = match prompt.kind {
                    DeferredPromptKind::OverBudget => (
                        format!(
                            "{name}：{}",
                            editpad_core::fmt_deferred_over_budget(
                                lang,
                                prompt.estimate_bytes,
                                prompt.used_bytes,
                                crate::session::MULTI_TAB_MEM_CAP_BYTES,
                            )
                        ),
                        vec![retry(), discard(), dismiss()],
                    ),
                    DeferredPromptKind::SingleOverBudget => (
                        format!(
                            "{name}：{}",
                            editpad_core::fmt_deferred_single_over(
                                lang,
                                prompt.estimate_bytes,
                                crate::session::MULTI_TAB_MEM_CAP_BYTES,
                            )
                        ),
                        vec![
                            (
                                self.t(editpad_core::Key::ButtonDeferredLoadAnyway)
                                    .to_owned(),
                                Message::DeferredLoadAnyway(prompt.tab_id),
                            ),
                            discard(),
                            dismiss(),
                        ],
                    ),
                    DeferredPromptKind::ReadFailed => (
                        format!("{name}：{}", editpad_core::fmt_deferred_read_failed(lang)),
                        vec![retry(), discard(), dismiss()],
                    ),
                    DeferredPromptKind::DiscardConfirm => (
                        format!(
                            "{name}：{}",
                            editpad_core::fmt_deferred_discard_confirm(lang)
                        ),
                        vec![
                            (
                                self.t(editpad_core::Key::ButtonDeferredConfirmDiscard)
                                    .to_owned(),
                                Message::DeferredDiscardConfirmed(prompt.tab_id),
                            ),
                            dismiss(),
                        ],
                    ),
                };
                let mut bar = row![text(message).size(uipx).font(uifont)]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .padding([6, 10]);
                for (label, msg) in actions {
                    bar = bar.push(
                        button(text(label).size(uipx).font(uifont))
                            .padding([4, 12])
                            .style(chrome_button_style)
                            .on_press(msg),
                    );
                }
                body = body.push(rule::horizontal(1)).push(bar);
            }
        }

        // M1/E3：脏页按编码重开确认。确认前不读盘；取消只撤确认，保留原状态。
        if let Some((tab_id, encoding)) = self.reopen_encoding_confirm {
            if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
                body = body.push(rule::horizontal(1)).push(
                    row![
                        text(format!(
                            "{}{}{}{}{}",
                            self.t(editpad_core::Key::ReopenEncodingConfirmPrefix),
                            tab.display_name_in(self.lang()),
                            self.t(editpad_core::Key::ReopenEncodingConfirmMiddle),
                            encoding.label(),
                            self.t(editpad_core::Key::ReopenEncodingConfirmSuffix),
                        ))
                        .size(uipx)
                        .font(uifont),
                        button(
                            text(self.t(editpad_core::Key::ButtonDiscardAndReopen))
                                .size(uipx)
                                .font(uifont)
                        )
                        .padding([4, 12])
                        .style(chrome_button_style)
                        .on_press_maybe((!self.busy).then_some(Message::ConfirmEncodingReopen)),
                        button(
                            text(self.t(editpad_core::Key::ButtonCancel))
                                .size(uipx)
                                .font(uifont)
                        )
                        .padding([4, 12])
                        .style(chrome_button_style)
                        .on_press(Message::CancelEncodingReopen),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .padding([6, 10]),
                );
            }
        }

        // 手动「从磁盘重新加载」遇到脏页：先确认再丢弃缓冲。确认前不读盘，
        // 取消或 Esc 只撤确认，未保存正文、撤销栈与自动保存代次原样保留。
        if let Some(tab_id) = self.reload_confirm {
            if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
                body = body.push(rule::horizontal(1)).push(
                    row![
                        text(format!(
                            "{}{}{}",
                            self.t(editpad_core::Key::ReloadConfirmPrefix),
                            tab.display_name_in(self.lang()),
                            self.t(editpad_core::Key::ReloadConfirmSuffix),
                        ))
                        .size(uipx)
                        .font(uifont),
                        button(
                            text(self.t(editpad_core::Key::ButtonDiscardAndReload))
                                .size(uipx)
                                .font(uifont)
                        )
                        .padding([4, 12])
                        .style(chrome_button_style)
                        .on_press_maybe((!self.busy).then_some(Message::ConfirmReloadFromDisk)),
                        button(
                            text(self.t(editpad_core::Key::ButtonCancel))
                                .size(uipx)
                                .font(uifont)
                        )
                        .padding([4, 12])
                        .style(chrome_button_style)
                        .on_press(Message::CancelReloadFromDisk),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .padding([6, 10]),
                );
            }
        }

        // P50/P52 外部修改提示条：队列首页展示，聚合时带总数与「全部忽略」。
        // P220：队列里是页 id，按 id 找页——关掉任意一页只会让**下标**左移，
        // 按 id 才能继续指当初那一页；id 解析不到（页已关）才跳过。
        if let Some(queue) = self.external_change.as_ref() {
            if let Some(first) = queue.first().copied() {
                if let Some(tab) = self.tabs.iter().find(|t| t.id == first) {
                    if tab.path.is_some() {
                        let total = queue.len();
                        let mut bar = row![
                            text(if total > 1 {
                                format!(
                                    "{}{}{}{}{}",
                                    self.t(editpad_core::Key::TabHeaderPrefix),
                                    tab.display_name_in(self.lang()),
                                    self.t(editpad_core::Key::ExternalModifiedFilesPrefix),
                                    total,
                                    self.t(editpad_core::Key::ExternalModifiedFilesSuffix),
                                )
                            } else {
                                format!(
                                    "{}{}{}",
                                    self.t(editpad_core::Key::TabHeaderPrefix),
                                    tab.display_name_in(self.lang()),
                                    self.t(editpad_core::Key::ExternalModifiedOneSuffix),
                                )
                            })
                            .size(uipx)
                            .font(uifont),
                            button(
                                text(self.t(editpad_core::Key::ButtonReload))
                                    .size(uipx)
                                    .font(uifont)
                            )
                            .padding([4, 12])
                            .style(chrome_button_style)
                            .on_press(Message::ConfirmExternalReload(first)),
                            button(
                                text(self.t(editpad_core::Key::ButtonIgnore))
                                    .size(uipx)
                                    .font(uifont)
                            )
                            .padding([4, 12])
                            .style(chrome_button_style)
                            .on_press(Message::IgnoreExternalChange(first)),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .padding([6, 10]);
                        if total > 1 {
                            bar = bar.push(
                                button(
                                    text(self.t(editpad_core::Key::ButtonIgnoreAll))
                                        .size(uipx)
                                        .font(uifont),
                                )
                                .padding([4, 12])
                                .style(chrome_button_style)
                                .on_press(Message::IgnoreAllExternalChanges),
                            );
                        }
                        body = body.push(rule::horizontal(1)).push(bar);
                    }
                }
            }
        }

        // 大文档保护边界：16–256 MB 尚无 base 时走低频整页首写（空闲或
        // 持续编辑满时限），已有 base 后改走每拍增量段（`Incremental`，
        // 不再显示这条“可能丢最近修改”的提醒）；超过 256 MB 不写周期快照。
        // 两种边界都持续说明并给出一键保存出口；正常退出仍会写入快照。
        let large_hint = match self.snapshot_protection() {
            SnapshotProtection::LowFrequency => Some(editpad_core::Key::StLargePageLowFrequency),
            SnapshotProtection::Oversized => Some(editpad_core::Key::StLargePageNoHeartbeat),
            _ => None,
        };
        if let Some(hint) = large_hint {
            let save_label = if self.tab().path.is_some() {
                editpad_core::Key::MenuSave
            } else {
                editpad_core::Key::TabSaveAs
            };
            body = body.push(rule::horizontal(1)).push(
                row![
                    text(self.t(hint)).size(uipx).font(uifont),
                    button(text(self.t(save_label)).size(uipx).font(uifont))
                        .padding([4, 12])
                        .style(chrome_button_style)
                        .on_press(Message::SaveRequested),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .padding([6, 10]),
            );
        }

        // P30 崩溃恢复一次性提示条：上次未正常收尾（崩溃/P31 心跳中间态）。
        // 「恢复」按快照全量重建；「丢弃」连快照一起丢。数据原封留在磁盘，
        // 不裁决就一直挂着——与「未保存确认条」同级的强提醒语义。
        // P364（池 ①）：当前标签页有未保存改动时，「恢复」会把它们整体换掉，
        // 所以第一下点击只把这一条改写成「会替换掉这些改动」的口径＋加重按钮
        // 文案，第二下才真替换（`accept_session_recover` 里判）。
        if self.recover_prompt.is_some() && !self.recover_prompt_hidden {
            let (title_key, restore_key) = if self.recover_append_only {
                (
                    editpad_core::Key::RestorePendingTitle,
                    editpad_core::Key::ButtonRestoreAlongside,
                )
            } else if self.recover_overwrite_ok {
                (
                    editpad_core::Key::RestoreOverwriteWarn,
                    editpad_core::Key::ButtonDiscardAndRestore,
                )
            } else {
                (
                    editpad_core::Key::RestoreTitle,
                    editpad_core::Key::ButtonRestore,
                )
            };
            body = body.push(rule::horizontal(1)).push(
                row![
                    text(self.t(title_key)).size(uipx).font(uifont),
                    button(text(self.t(restore_key)).size(uipx).font(uifont))
                        .padding([4, 12])
                        .style(chrome_button_style)
                        .on_press(Message::SessionRecoverAccepted),
                    button(
                        text(self.t(editpad_core::Key::ButtonDiscard))
                            .size(uipx)
                            .font(uifont)
                    )
                    .padding([4, 12])
                    .style(chrome_button_style)
                    .on_press(Message::SessionRecoverDiscarded),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .padding([6, 10]),
            );
        }

        if !self.status.is_empty() {
            // 错误（红色 ⚠）与普通信息（主题文字色，无警号）区分渲染：
            // 信息持久化后满屏红字会放大无关紧要的提示
            let palette = self.theme().palette();
            let (icon, color) = if self.status_is_error {
                if self.high_contrast.is_some() {
                    // 高对比度只信系统字色；错误语义由 ⚠ 前缀承担，不靠红绿
                    let Color { r, g, b, .. } = palette.text;
                    ("⚠ ", [r, g, b])
                } else {
                    ("⚠ ", [0.9, 0.25, 0.25])
                }
            } else {
                let Color { r, g, b, .. } = palette.text;
                ("", [r, g, b])
            };
            body = body.push(
                container(
                    text(format!("{icon}{}", self.status))
                        .size(uipx)
                        .font(uifont)
                        .color(color),
                )
                .padding([4, 10]),
            );
        }

        let cursor = self.cur_handle.borrow().cursor;
        // P67：行尾短标签（主导行尾随文档实时读取）
        let eol = eol_label(self.cur_handle.borrow().doc.line_ending());
        // 第 70 轮：状态栏再排——文件路径移到**最左**并定宽截断（超长
        // 加省略号），随后竖线分隔：路径 │ 统计组(弹性吸收) │ 右组
        // （选区定宽/行尾/编码）。两条竖线位置固定，两侧互不影响。
        // ⚠️ 第 71 轮勘误：竖线禁用 rule::vertical——iced 0.14 的
        // vertical rule 在 Row 内长度默认 Fill，会把整条状态栏撑满剩余
        // 高度（用户实测截图暴露）；改为 1px 定宽定高的 container 竖条。
        let palette = self.theme().palette();
        let sep_color = Color {
            a: 0.30,
            ..palette.text
        };
        // 第 76 轮：状态栏行高与顶部菜单栏一致压缩（竖条 20→14px 随行高
        // 同缩；整行 padding [6,10]→[1,8]）
        let sep_v = move || -> Element<'_, Message> {
            container(text(""))
                .width(1)
                .height(14)
                .style(move |_: &Theme| container::Style {
                    background: Some(Background::Color(sep_color)),
                    ..container::Style::default()
                })
                .into()
        };
        let (doc_chars, line_count, sel_chars, cur_off) = {
            let ed = self.cur_handle.borrow();
            (
                ed.doc.text_len(),
                ed.doc.line_count(),
                ed.selection_display_len(),
                ed.cursor_offset(),
            )
        };
        let path_full = self
            .tab()
            .path
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| format!("({})", self.tab().base_name_in(self.lang())));
        let path_show = {
            const MAX: usize = 40;
            let chars: Vec<char> = path_full.chars().collect();
            if chars.len() > MAX {
                format!("…{}", chars[chars.len() - MAX..].iter().collect::<String>())
            } else {
                path_full.clone()
            }
        };
        let status_layout = StatusBarLayout::for_viewport_width(self.viewport_size.0);
        let mut status_bar = row![];
        if let Some(path_w) = status_layout.path_width {
            // 中等宽度只放得下 120px：固定截尾 40 字符的串再被裁掉右端，
            // 会把最有用的文件名裁没。这里改显 basename；宽窗仍沿用带完整
            // 尾部路径的「…」串。
            let path_text = if path_w < STATUS_BAR_FULL_PATH_WIDTH {
                self.tab()
                    .path
                    .as_deref()
                    .and_then(|p| p.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path_show.clone())
            } else {
                path_show.clone()
            };
            status_bar = status_bar.push(text(path_text).size(uipx).font(uifont).width(path_w));
            status_bar = status_bar.push(sep_v());
        }
        status_bar = status_bar
            .push(
                text(format!(
                    "{}: {doc_chars}",
                    self.t(editpad_core::Key::StatusLength)
                ))
                .size(uipx)
                .font(uifont),
            )
            .push(
                text(format!(
                    "{}: {line_count}",
                    self.t(editpad_core::Key::StatusLines)
                ))
                .size(uipx)
                .font(uifont),
            )
            .push(
                text(format!(
                    "{}: {}",
                    self.t(editpad_core::Key::StatusLine),
                    cursor.line + 1
                ))
                .size(uipx)
                .font(uifont),
            )
            .push(
                text(format!(
                    "{}: {}",
                    self.t(editpad_core::Key::StatusColumn),
                    cursor.col + 1
                ))
                .size(uipx)
                .font(uifont),
            )
            .push(
                text(format!(
                    "{}: {cur_off}",
                    self.t(editpad_core::Key::StatusPosition)
                ))
                .size(uipx)
                .font(uifont),
            );
        // 快照保护徽标（阶段 1）：让“当前置脏页是否会被周期心跳接住”成为
        // 常驻信息；大页空闲/无周期保护的原因由提示条给出具体动作。
        if let Some(badge) = self.snapshot_protection_badge() {
            status_bar = status_bar.push(text(format!("● {badge}")).size(uipx).font(uifont));
        }
        // 编辑模式徽标（B1）：不只是一次性状态文字，必须常驻到模式真正改变。
        // 放在统计组末尾、弹性段之前；纯文本标签不抢点击，窄窗也先于右侧
        // 文件身份按钮保留，用户随时能看出覆写/只读/监视是否仍开着。
        for badge in self.status_mode_badges() {
            status_bar = status_bar.push(text(format!("● {badge}")).size(uipx).font(uifont));
        }
        status_bar = status_bar
            // 弹性段吸收中部余量：左右两组竖线位置恒定
            .push(text("").width(Fill))
            .push(sep_v());
        if let Some(sel_w) = status_layout.selection_width {
            // 宽窗保留固定选区占位：选与不选都不推动右侧按钮。
            status_bar = status_bar.push(
                container(
                    text(match sel_chars {
                        Some(n) => editpad_core::fmt_selection(self.lang(), n),
                        None => String::new(),
                    })
                    .size(uipx)
                    .font(uifont),
                )
                .width(sel_w)
                .align_x(iced::alignment::Horizontal::Right),
            );
        } else if let Some(n) = sel_chars {
            // 窄窗不预留空选区的大块空白：有选区才按文案自然宽占位。
            status_bar = status_bar.push(
                text(editpad_core::fmt_selection(self.lang(), n))
                    .size(uipx)
                    .font(uifont),
            );
        }
        status_bar = status_bar
            .push(
                button(text(eol).size(uipx).font(uifont))
                    .padding([1, 6])
                    .style(chrome_button_style)
                    .on_press_maybe((!self.busy).then_some(Message::ToggleEolMenu)),
            )
            .push(
                button(
                    text(if self.tab().encoding_label.is_empty() {
                        "—".to_owned()
                    } else {
                        self.tab().encoding_label.clone()
                    })
                    .size(uipx)
                    .font(uifont),
                )
                .padding([1, 6])
                .style(chrome_button_style)
                .on_press_maybe((!self.busy).then_some(Message::ToggleEncodingMenu)),
            )
            // 档3：本页语法（点它 = 打开「切换语法」面板）。与 EOL/编码同族——
            // 都是「这个文件是什么」的身份位。名字自然宽：它只在换语言那一格变宽窄，
            // 不在打字/选区的每一帧变，所以不会让右组抖动。
            .push(
                button(text(self.status_syntax_label()).size(uipx).font(uifont))
                    .padding([1, 6])
                    .style(chrome_button_style)
                    .on_press_maybe(
                        (!self.busy)
                            .then_some(Message::PaletteToggled(crate::state::PaletteMode::Syntax)),
                    ),
            )
            .spacing(status_layout.spacing)
            .align_y(Alignment::Center)
            .padding([1, 8]);
        body = body.push(rule::horizontal(1)).push(status_bar);

        // P39/P40：浮层经 Stack 叠加——首层（正文）定尺寸，顶层浮在
        // 其上、不占布局空间（iced_widget-0.14.2 Stack 语义），正文可用
        // 面积不再被菜单/设置弹窗挤占。opaque 背板捕获层内点击，
        // 防止点菜单外的落穿透到正文。
        let base: Element<'_, Message> = container(body).width(Fill).height(Fill).into();
        let mut layered = Stack::new().push(base);
        // 第 69 轮：顶部菜单栏浮层（最上层优先渲染）
        if let Some(idx) = self.menu_bar_open {
            layered = layered.push(self.menubar_overlay(idx));
        }
        if let Some(idx) = self.tab_context_menu {
            if idx < self.tabs.len() {
                layered = layered.push(self.context_menu_overlay(idx));
            }
        }
        // P308：正文右键菜单（在查找卡片/设置弹窗之下——它们仍可在其上操作）
        if self.editor_context_menu {
            layered = layered.push(self.editor_context_menu_overlay());
        }
        // P150：查找/替换轻浮层（居中定宽、无背板、可继续编辑；Esc/× 关闭）
        if self.find_visible {
            layered = layered.push(self.find_overlay(uipx, uifont));
        }
        // P318：书签列表面板（非模态卡片；卡片外点击照旧落回正文，Esc 收起）
        if self.bookmarks_visible {
            layered = layered.push(self.bookmarks_panel(uipx, uifont));
        }
        if self.settings_visible {
            layered = layered.push(self.settings_overlay());
        }
        // P129：命令面板/快速标签切换浮层（顶部居中卡片）
        if self.palette_visible {
            layered = layered.push(self.palette_overlay());
        }
        // B9：列编辑器对话框（居中模态；与设置/面板互斥由 update 保证）
        if self.column_editor_visible {
            layered = layered.push(self.column_editor_overlay());
        }
        // P398：文档统计卡片（只读居中模态；互斥同上）
        if self.stats_visible {
            layered = layered.push(self.stats_overlay());
        }
        // P67：状态栏编码/行尾弹出菜单（互斥，update 层保证）
        if self.encoding_menu {
            layered = layered.push(self.encoding_menu_overlay());
        }
        if self.eol_menu {
            layered = layered.push(self.eol_menu_overlay());
        }
        layered.into()
    }

    // ---------- 浮层弹窗（P39/P40） ----------

    // ---------- 第 69 轮：顶部菜单栏浮层 ----------

    // 第 62 轮：「查找全部」结果面板（停靠式，非浮层）——数据源 =
    // 查找后台扫描的全量命中表，重扫刷新自动跟随。渲染行数封顶
    // FIND_ALL_MAX_ROWS：chrome 行按钮无虚拟化，10 万级命中全量
    // 渲染会拖垮帧率，超出部分明示截断提示。
    //
    // ---------- P129：命令面板 / 快速标签切换 ----------

    // settings_overlay 已迁往 settings_ui.rs（第 82 轮 Phase 2a）
}

// ---------- 「查找全部」结果面板助手（第 62 轮） ----------

/// P155：编码弹出菜单的条目文案（`以 UTF-8 保存` / `Save as UTF-8`）。
/// 编码名本身是事实数据，不翻译；只包装语言相关的动词与语序。
fn enc_label(lang: editpad_core::Lang, enc: &str) -> String {
    format!(
        "{}{}{}",
        editpad_core::Key::SaveAsEncodingPrefix.text(lang),
        enc,
        editpad_core::Key::SaveAsEncodingSuffix.text(lang)
    )
}

/// 结果面板渲染行数封顶：chrome 行按钮无虚拟化，超出部分在面板尾部
/// 明示截断（提示细化关键词），避免超大命中集拖垮每帧构建。
pub(crate) const FIND_ALL_MAX_ROWS: usize = 500;
/// 单条结果的摘录字符数上限（以命中列为窗心向两侧取半）。
const FIND_ALL_EXCERPT_COLS: usize = 96;

// ---------- 查找轻浮层（P150） ----------

/// 查找浮层定宽（px）：用户点单「出现在窗口中间、不要太宽」（小窗自动
/// 钳制到窗口宽 − 32）。修前查找 UI 是整宽停靠在编辑器下方的行。
const FIND_CARD_W: f32 = 560.0;
/// 查找浮层名义高度（px）：仅用于「默认位置取窗口中间」与拖动钳制——
/// 真实高度随结果面板开合变化，用名义值即可，无需回读布局。
const FIND_CARD_NOMINAL_H: f32 = 170.0;
/// 查找输入框的稳定 Id：打开查找栏（Ctrl+F / 菜单 / 工具栏）后据此
/// 自动聚焦——修前打开查找栏不转移焦点，打字直接落进正文文档。
pub(crate) const FIND_INPUT_ID: &str = "editpad-find-input";

/// 查询框的组件 Id（`.id(..)` 与聚焦操作共用同一值；iced 0.14 的
/// [`iced::advanced::widget::Id`] 只能由 `&'static str` 构造）。
pub(crate) fn find_input_widget_id() -> iced::advanced::widget::Id {
    iced::advanced::widget::Id::new(FIND_INPUT_ID)
}

/// 「转到行」输入框的稳定 Id：与 [`FIND_INPUT_ID`] 同一把钥匙（P151）。
/// 没有它，开栏后焦点仍在正文，打进去的数字与回车经 `listen_with` 的
/// `Status::Ignored` 变成 `KeyPressed` → 热键表 → `InsertText`，
/// **正文被写上「120⏎」**。
pub(crate) const GOTO_INPUT_ID: &str = "editpad-goto-input";

/// 跳转框的组件 Id（`.id(..)` 与聚焦操作同源，与 [`find_input_widget_id`] 同理）。
pub(crate) fn goto_input_widget_id() -> iced::advanced::widget::Id {
    iced::advanced::widget::Id::new(GOTO_INPUT_ID)
}

/// 设置弹窗搜索框的稳定 Id（P151 那把钥匙：弹窗一开就把焦点交给它）。
///
/// 缺陷形状与查找栏同一条：弹窗开着而焦点仍在正文时，打进去的字经
/// `listen_with` 的 `Status::Ignored` → 热键表 → `EditOp::InsertText`，
/// 用户以为在搜设置项，实际在改文档。而设置弹窗是整窗模态——焦点被点走
/// （上游 `text_input` 在框外点击时清 `is_focused`）之后**一个写动作都不该**
/// 落到正文，所以 `apply_edit` 另有一道「弹窗在场拒收改内容动作」的写入闸
/// （判决与只读锁同一份 `edit_op_mutates`，见那里的注释）。
pub(crate) const SETTINGS_SEARCH_ID: &str = "editpad-settings-search";

/// 设置搜索框的组件 Id（`.id(..)` 与聚焦操作同源，与 [`find_input_widget_id`] 同理）。
pub(crate) fn settings_search_widget_id() -> iced::advanced::widget::Id {
    iced::advanced::widget::Id::new(SETTINGS_SEARCH_ID)
}

/// 列编辑器对话框四个输入框的稳定 Id（P151 那把钥匙剩下的第五个框）。
///
/// 为什么四个都要、而不是只给"开栏那一个"：`text_input` **只有拿到 Id 才能被
/// 程序化聚焦**，而用户在框之间移动靠的是鼠标点击后继续打字——没有 Id 的那些框
/// 一旦对话栏被别的东西夺走焦点就再也接不回来。开栏时按模式聚焦其中一个
/// （见 `update/find.rs` 的 `ColumnEditorToggled`）。
const CE_START_ID: &str = "editpad-ce-start";
const CE_STEP_ID: &str = "editpad-ce-step";
const CE_PAD_WIDTH_ID: &str = "editpad-ce-pad-width";
const CE_TEXT_ID: &str = "editpad-ce-text";

pub(crate) fn ce_start_widget_id() -> iced::advanced::widget::Id {
    iced::advanced::widget::Id::new(CE_START_ID)
}

pub(crate) fn ce_step_widget_id() -> iced::advanced::widget::Id {
    iced::advanced::widget::Id::new(CE_STEP_ID)
}

pub(crate) fn ce_pad_width_widget_id() -> iced::advanced::widget::Id {
    iced::advanced::widget::Id::new(CE_PAD_WIDTH_ID)
}

pub(crate) fn ce_text_widget_id() -> iced::advanced::widget::Id {
    iced::advanced::widget::Id::new(CE_TEXT_ID)
}

/// 结果面板行摘录：剥行尾 → 以命中列为窗心取最多 `max_cols` 个字符，
/// 两端截断处补省略号 `…`。纯函数便于单测。
pub(crate) fn match_excerpt(line_text: &str, col: usize, max_cols: usize) -> String {
    // 剥行尾走 core 唯一实现（认全异体行界），与 `EditorCore::line_text` 同口径
    let body = editpad_core::trim_line_breaks(line_text);
    let chars: Vec<char> = body.chars().collect();
    let col = col.min(chars.len());
    if chars.len() <= max_cols {
        return chars.into_iter().collect();
    }
    // 内窗预算：两端截断各占 1 位省略号（单端截断时另一侧多还 1 位）
    let take = max_cols - 2;
    let mut start = col.saturating_sub(take.div_ceil(2));
    let end = (start + take).min(chars.len());
    if end == chars.len() {
        // 尾部没截：把省下的右侧预算回填给头部
        start = start.saturating_sub(take - (end - start));
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

/// P129：命令面板条目——命令模式带 command_id（经 dispatch_action
/// 执行），标签模式带 tab_index（SwitchTab 执行），P319 剪贴板历史模式
/// 带 clip_index（ClipPick 执行），档3 语法模式带 syntax_index（SyntaxPick 执行，
/// 下标取自 [`editpad_core::available_syntax_names`] 的排序结果）。
///
/// ⚠️ 条目只携带**下标与展示串**，绝不携带正文：`palette_all_entries` 每帧
/// 重建这个 Vec，把几兆的历史文本抄进条目就是每帧抄几兆。
#[derive(Clone)]
pub(crate) struct PaletteEntry {
    pub(crate) command_id: Option<&'static str>,
    pub(crate) tab_index: Option<usize>,
    pub(crate) clip_index: Option<usize>,
    pub(crate) syntax_index: Option<usize>,
    /// M1/E3：按编码重开模式下指向 `TextEncoding::ALL` 的稳定下标。
    pub(crate) encoding_index: Option<usize>,
    /// 档3b：语法模式表头那一条「自动判定」——它不带任何下标，
    /// 也不借 `command_id`（那条路会被 P321 的「面板内赋键」当成注册表动作）。
    pub(crate) clears_syntax: bool,
    /// 标题模式：目标标题的 `(顶层块下标, slug)`；执行前仍由滚动处理校验是否过期。
    pub(crate) heading: Option<(usize, String)>,
    /// 围栏语言模式：要写进开栏信息串的 token；空串表示纯文本（不标语言）。
    pub(crate) code_language: Option<String>,
    /// 文件历史模式：恢复指定版本或清空此文件历史。
    pub(crate) history_action: Option<crate::state::HistoryPaletteAction>,
    pub(crate) title: String,
    pub(crate) detail: String,
}
