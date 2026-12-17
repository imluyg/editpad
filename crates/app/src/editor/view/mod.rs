//! 控件实现：`EditorView` 的布局/事件/绘制（P66 三层裁剪）与主题配色。
//!
//! （P68 自 editor.rs 拆出；P160 再按域拆为目录，均为纯移动零行为变更。）
//!
//! 本文件保留 [`EditorView`] 本体、它的固有方法，以及 **`impl Widget`**——
//! 后者含 `draw` 1385 行 / `update` 529 行，是编辑器渲染的主战场；**trait impl
//! 不可拆分**，故仍在此处。拆分 `draw` 需先为其十余个共享局部量（colors /
//! font / lh / char_w / scroll_left / gutter_w …）设计一个上下文结构体，属重构
//! 而非搬运，另议。
//!
//! 分域文件：`font`（字体与字号换算，项经 `pub use` 再导出以保
//! `editor::view::*` 对外路径不变）、`paint`（绘制原语）、`colors`（配色常量与
//! 主题派生）、`tests`（原 view_tests.rs，已随目录迁入）。

use iced::advanced::{
    input_method,
    layout::{self, Layout},
    renderer::{self, Renderer as _},
    text::{self as core_text, Renderer as _},
    widget::Tree,
    Clipboard, Shell, Widget,
};
use iced::{
    alignment, border::Radius, mouse, window, Color, Element, Font, Length, Pixels, Point,
    Rectangle, Size, Theme,
};

use super::core::{
    lighten, luminance, CursorPos, EditOp, EditorCore, EditorHandle, ImeCommit, CARET_WIDTH,
    SCROLL_LINES_PER_NOTCH,
};
use super::metrics::{
    char_cols_with_width, display_cols_with_width, measure_char_width, measure_ink_box,
    shape_row_xs_with_width,
};
// M2/I3：旧默认 4 列的纯函数/包装入口只服务既有测试与无页面上下文夹具。
#[cfg(test)]
use super::metrics::{shape_row_xs, TAB_STOP_COLS};
use super::scrollbars::{
    mark_y_for_row, resolve_mark_click, HScrollbar, MarkTarget, VScrollbar, MARK_HEIGHT,
    MARK_WIDTH, SCROLLBAR_EDGE_INSET, SCROLLBAR_THUMB_THICKNESS, SCROLLBAR_WIDTH,
};
use super::wrap::pixel_breaks;
use super::wrap::segment_index as wrap_segment_index;
use super::{
    BOOKMARK_DOT, BOOKMARK_STRIP, CHANGE_STRIP_W, GUTTER_FONT_SCALE, GUTTER_MIN, TEXT_LAYER_INSET,
};

// P160：按域拆出的自由项（纯移动零行为变更）。font 的项经 `pub use` 再导出，
// 以维持 `editor::view::*` 对外路径不变（editor/mod.rs 有 `pub use view::*`）。
mod colors;
mod font;
mod paint;
use colors::*;
pub use font::*;
use paint::*;

impl super::core::EditorHandle {
    /// 构造可加入视图树的自绘控件。
    ///
    /// P34：字形族由调用方按设置传入——控件每帧重建，天然跟随运行期
    /// 切换，无需在 EditorCore 里维护同步状态（「下标 + 长期别名」教训
    /// 的反面教材：能靠每帧传参的状态就不要落库）。
    /// 默认语义 = [`BODY_FONT`]（P33 的 CJK 钉字仍生效）。
    pub fn view(&self, font: Font) -> Element<'_, crate::Message> {
        Element::new(EditorView {
            core: self.clone(),
            font,
            zoom_accum: 0.0,
        })
    }
}

// ---------- 字体一致性（P33） ----------
//
// 正文与 UI 的单一换装点：画布、行号栏、UI 控件全部引用 BODY_FONT，
// 字号全部从正文字号推导——P34（字体选择设置）落地时只需替换常量。

// ---------- 控件实现 ----------

struct EditorView {
    core: EditorHandle,
    /// 本帧正文/行号栏使用的字形族（P34；默认 = [`BODY_FONT`]）。
    font: Font,
    /// P48：Ctrl+滚轮缩放的触控板累积器（Pixels 增量折算行数，满 1 行
    /// 发一步后清零；滚轮 Lines 增量不经过它）。
    zoom_accum: f32,
}

impl EditorView {
    /// P42：确保列宽与真实字形一致——首帧（或字体/字号变更后）用排版
    /// 段落实测 advance 并注入 EditorCore。按 (字体, 字号) 键去重：
    /// 同键不重测（无论成败，失败保持固定假设，不每帧空转）；
    /// P34 切字 / A±改字号（set_font_size 只做比例折算）换键重测校准。
    ///
    /// 调用点 = 控件 `layout`（每帧最先执行，早于任何 update 事件与
    /// draw），保证键盘/鼠标事件到达时 char_width 已是实测值。
    fn ensure_measured_char_width(&self) {
        let gutter_font = self.core.borrow().gutter_font();
        // P154：键含行号字体——只换 UI/行号字体（正文字体不变）时也必须重测
        // 行号字宽与墨迹盒，否则用旧族量出的宽度画新族字形（P150 的老坑）。
        let key = (self.font, self.core.borrow().font_size(), gutter_font);
        {
            let core = self.core.borrow();
            if core.metric_key == Some(key) {
                return;
            }
        }
        // 先记键再量：即使本帧量度失败也不再重试（换字体/字号才换键）
        self.core.borrow_mut().metric_key = Some(key);
        if let Some(w) = measure_char_width(self.font, key.1) {
            self.core.borrow_mut().set_measured_char_width(w);
        }
        // P150：行号栏字宽按**行号字号 + 行号字体**单独实测——行号文本盒宽度
        // 不再依赖「正文字宽 × 13/16」的线性折算（比例字体下折算会偏窄，
        // 上游随即丢掉末位字形）。P154：字体取本帧行号族（未下发 = 正文字体）。
        let gutter_face = gutter_font.unwrap_or(self.font);
        if let Some(w) = measure_char_width(gutter_face, key.1 * GUTTER_FONT_SCALE) {
            self.core.borrow_mut().set_gutter_char_width(w);
        }
        // P88/P89：同键顺带实测字形墨迹盒（上边距 + 墨迹高）——光标/
        // 选区纵向对齐基准（P89 起选区带按墨迹盒居中，需成对注入）。
        // 失败保持默认（顶 0 / 整行高 = 旧行为，恒安全）。行号栏纵向对齐
        // 用**行号族**量（P154：换行号字体后数字在行盒里的落位随之校正）。
        if let Some((off, ink_h)) = measure_ink_box(self.font, key.1) {
            self.core.borrow_mut().set_ink_box(off, ink_h);
        }
    }

    /// 第 40 轮：可见行真实字形布局注入——对可见行做与正文绘制同源的
    /// shaping，把每个字符起点的真实像素 x 注入 EditorCore（先清后注，
    /// 无陈旧残留；行内容/字体/字号/滚动变化后下一帧自动对齐）。
    ///
    /// 成本：每帧对可见行（~50 行）各做一次段落 shaping（microsecond 级，
    /// 与既有绘制塑造同量级），换来的是一劳永逸的「光标/点击/选区与字形
    /// 零误差」——不再依赖任何静态列宽假设（主流编辑器的 DirectWrite
    /// glyph placement 同款思路）。
    fn refresh_row_layouts(&self) {
        // P162：memo 化注入——(字体, 字号, 内容纪元) 键控，命中行零
        // shaping 零文本读取；语义与旧「每帧全量先清后注」等价
        // （行内容/字体/字号变化后键自然失配，下一帧自动重算）。
        let mut core = self.core.borrow_mut();
        core.refresh_visible_row_layouts(self.font);
    }

    /// S-5 第七步：背景与行号栏底这两枚 quad 自 `draw` 提成方法（A 层，逐字搬移）。
    ///
    /// 两色都由调用方传入（`palette.background`／`colors.gutter_bg` 都是本帧只读量，
    /// 方法内不解析主题，保持「本帧量由调用方算好再传」的口径）。
    ///
    /// 护栏：`headless_backdrop_paints_background_and_gutter_strip`——第①步实测
    /// 把这两枚 quad 整块短路掉时既有 574 条应用层用例**全绿**（画满整个控件的东西
    /// 没人管），所以先立判据再搬。
    fn draw_backdrop(
        &self,
        renderer: &mut iced::Renderer,
        bounds: Rectangle,
        bg: Color,
        gutter_bg: Color,
        gutter_w: f32,
    ) {
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                ..renderer::Quad::default()
            },
            bg,
        );
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    width: gutter_w,
                    ..bounds
                },
                ..renderer::Quad::default()
            },
            gutter_bg,
        );
    }

    /// S-5 第三步：书签琥珀圆点自 `draw` 提成方法（A 层，逐字搬移）。
    /// 这块只需 4 个共享量，故仍走显式传参而非 `DrawFrame`——小结构参数化
    /// 更清楚，`DrawFrame` 留给正文/选区那种十几量的大块。
    /// 护栏：`headless_bookmark_dot_ink_lives_in_gutter_strip`（实测把圆点短路
    /// 成"一颗都不画"它会红，所以这块外提是有主的）。
    fn draw_bookmark_dots(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        lh: f32,
    ) {
        // 书签墨迹（第 60 轮）：左侧条带内的琥珀圆点，只为带书签的可见行
        // 画（is_bookmarked O(log n)/行）；在 A 层掩码内，半可见行的越界
        // 半圆被硬裁，与行号/正文同受控件边界约束
        // 第 73 轮 ⑯：软换行开态圆点锚定逻辑行**首段**的视觉行
        let (bk_first, bk_last) = core.visible_range();
        for line in bk_first..=bk_last {
            if !core.is_bookmarked(line) {
                continue;
            }
            let v = core.visual_row_of(line, 0);
            let y = bounds.y + (v as f32 - core.scroll_top) * lh;
            if !band_visible(bounds, lh, y) {
                continue;
            }
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: bounds.x + (BOOKMARK_STRIP - BOOKMARK_DOT) * 0.5,
                        y: y + (lh - BOOKMARK_DOT) * 0.5,
                        width: BOOKMARK_DOT,
                        height: BOOKMARK_DOT,
                    },
                    border: iced::Border {
                        radius: Radius::from(BOOKMARK_DOT * 0.5),
                        ..iced::Border::default()
                    },
                    ..renderer::Quad::default()
                },
                colors.bookmark,
            );
        }
    }

    /// B12：变更历史行边条。条带**最左缘** [`CHANGE_STRIP_W`] 宽的竖条，
    /// 按行画：实色＝相对落盘基线改过／新增的行，淡色＝同一变更块内本身没变
    /// 的那一段（撤销回来的位置）。数据来自 [`EditorCore::change_mark_at`]
    /// （带双纪元缓存，绘制这一路不做全文扫描）。
    ///
    /// 数据来自 [`EditorCore::change_mark_at`]（带双纪元缓存，绘制这一路不做
    /// 全文扫描）。**开关只在那里判一次**——这里不再重复一道 `change_strip`
    /// 早退：两处守同一件事，第二处永远没有看守者，变异探针也分不出谁在起作用
    /// （第 234 轮就是这么把"双保险"抓出来的）。
    ///
    /// 为什么在书签圆点**之前**画：圆点在条带内居中（左边界 x=2.0），边条贴
    /// 左缘（x∈[0,2)）——一格都不重叠，谁也不挡谁。行锚定与书签同款（软换行
    /// 开态锚逻辑行**首段**的视觉行），半行越界由 A 层掩码硬裁。
    ///
    /// 护栏：`headless_change_strip_ink_sits_on_changed_rows_only`
    /// （把 `change_mark_at` 短路成"永远 None"它会红，所以这块绘制是有主的）。
    fn draw_change_strip(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        lh: f32,
    ) {
        let (cs_first, cs_last) = core.visible_range();
        for line in cs_first..=cs_last {
            let Some(kind) = core.change_mark_at(line) else {
                continue;
            };
            let v = core.visual_row_of(line, 0);
            let y = bounds.y + (v as f32 - core.scroll_top) * lh;
            if !band_visible(bounds, lh, y) {
                continue;
            }
            let color = match kind {
                editpad_core::MarkKind::Changed => colors.change_mark,
                editpad_core::MarkKind::RevertedGap => colors.change_gap,
            };
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: bounds.x,
                        y,
                        width: CHANGE_STRIP_W,
                        height: lh,
                    },
                    ..renderer::Quad::default()
                },
                color,
            );
        }
    }

    /// S-5 第二步：主光标 / 附加光标 / 拖拽落点竖线自 `draw` 提成方法。
    /// 函数体逐字搬移；开头一段 `let` 把 `DrawFrame` 的字段还原成原名，
    /// 好让搬过来的代码不必改一个字（`reflow` 由 `Option<ReflowLayout>`
    /// 变成 `Option<&ReflowLayout>`，字段访问经自动解引用等价）。
    /// S-5 第十二步第四段：开态（软换行开）逐视觉段的正文绘制自 `draw` 提出。
    ///
    /// S-5 的**最后一块**。做法与 `draw_body_wrap_off` 完全一致：方法开头把 `f.*`
    /// 解回原来的局部名，于是方法体与原分支逐行同形；等价性用反向归一 `diff` 复核
    /// （改名清单见下）。本分支不碰 `scroll_left`（`text_x0` 里已扣减过），故不绑定。
    ///
    /// 护栏：这一块是全文件被判据盯得最密的区域（折行段绘制、组字三段式、P118
    /// 首段滚出视口、Phase 2 查找联动、横向剔除窗口…），第①步把方法摘掉后
    /// 红了一整批，见日常档。
    fn draw_body_wrap_on(&self, renderer: &mut iced::Renderer, f: &DrawFrame<'_>) {
        let core = f.core;
        let bounds = f.bounds;
        let colors = f.colors;
        let lh = f.lh;
        let text_x0 = f.text_x0;
        let gutter_w = f.gutter_w;
        let body_clip = f.body_clip;
        let gutter_layer = f.gutter_layer;
        let body_font = self.font;
        let gutter_font = core.gutter_font().unwrap_or(body_font);
        let palette_text = f.palette_text;
        let display_right_edge = f.display_right_edge;
        let preedit_w = f.preedit_w;
        let preedit_text = f.preedit_text;
        let reflow = f.reflow;
        let total = core.visual_rows_total();
        if total > 0 {
            let first_v = (core.scroll_top.floor() as i64).max(0) as u32;
            let rows_v = (core.viewport_h / lh).ceil() as u32 + 1;
            // 组字行重排多出的段数也纳入可见范围（后续行下移 k）
            let k_vis = reflow.as_ref().map_or(0, |r| r.k.max(0) as u32);
            let last_v = first_v
                .saturating_add(rows_v)
                .saturating_add(k_vis)
                .min(total - 1);
            // P118：组字行整行重排的绘制挂在其**首个被迭代到的段**上，
            // 恒绘一次——修前挂在段 0（行号段）上，行号滚出视口顶后
            // 循环只遇到段 ≥1、逐段 continue，组字行视口内部分整体
            // 空白（用户截图：行号不可见时打字，上方文字全部消失）
            let mut reflow_painted = false;
            for v in first_v..=last_v {
                let (line, seg, seg_start, seg_end) = core.locate_visual(v);
                // 后续逻辑行整体下移：该行原首段之前的一切（含组字
                // 行本身的旧表段）不动；组字行由首段全量重排绘制
                let y_off =
                    reflow.as_ref().map_or(
                        0.0f32,
                        |r| {
                            if line > r.line {
                                r.k as f32
                            } else {
                                0.0
                            }
                        },
                    );
                let y = bounds.y + (v as f32 + y_off - core.scroll_top) * lh;
                if !band_visible(bounds, lh, y) {
                    continue;
                }
                // 行号数字：仅逻辑行首段（设计 §4.1）。算法复刻关态
                // （左缘 + Default 对齐，P66附 口径；数字仍右对齐于
                // 行号栏右缘 − GUTTER_MIN）
                if seg == 0 {
                    // P456：行号在自己的子层里画（掩码＝行号栏），正文档不到
                    renderer.start_layer(gutter_layer);
                    self.draw_gutter_number(
                        renderer,
                        core,
                        bounds,
                        colors,
                        gutter_font,
                        lh,
                        gutter_w,
                        line,
                        y,
                    );
                    renderer.end_layer();
                }
                // P115 续：组字行（含空行）由重排全量绘制——首个被迭代
                // 到的段负责整行（新段逐段裁视口外，P118：不要求段 0
                // 在视口内），其余旧表段跳过
                if reflow.as_ref().is_some_and(|r| r.line == line) {
                    if !reflow_painted {
                        reflow_painted = true;
                        let rtext = core.line_text_ref(line);
                        let rruns = core.highlight_runs(line, &rtext);
                        if let Some(r) = &reflow {
                            for (bi, &bs) in r.breaks.iter().enumerate() {
                                let be =
                                    r.breaks.get(bi + 1).copied().unwrap_or(r.s.chars().count());
                                if be <= bs {
                                    continue;
                                }
                                let yv =
                                    bounds.y + (r.v0 as f32 + bi as f32 - core.scroll_top) * lh;
                                if !band_visible(bounds, lh, yv) {
                                    continue;
                                }
                                paint_composed_segment(
                                    renderer,
                                    core,
                                    body_font,
                                    text_x0,
                                    yv,
                                    &r.s,
                                    &r.s_xs,
                                    bs,
                                    be,
                                    r.col_p,
                                    r.pel,
                                    palette_text,
                                    colors.preedit_text,
                                    &rruns,
                                    bounds,
                                );
                            }
                        }
                    }
                    continue;
                }
                let text = core.line_text_ref(line);
                let lens = core.line_display_len(line);
                // P115 勘误：插槽判断须在空行检查**之前**——空行
                // （新文档/空白行输入）与行尾组字是老浮层实现本可
                // 显示、三段式嵌入行绘制后会被整行跳过（用户复报
                // 「组字直接没了」）；空行只有段 0 且无正文
                let pre_slot: Option<(&str, usize, f32)> =
                    preedit_text.as_deref().zip(preedit_w).and_then(|(p, w)| {
                        (core.cursor.line == line && core.cursor.col <= lens).then_some((
                            p,
                            core.cursor.col,
                            w,
                        ))
                    });
                if seg_start >= lens {
                    // 空行/幻影行：仅首段且无正文——组字画在段首，
                    // 可显示宽 = 整段预算（子层硬裁到折行边界）
                    if let Some((p, _, w)) = pre_slot {
                        let zone = Rectangle {
                            x: text_x0,
                            y: bounds.y,
                            width: (display_right_edge - text_x0).max(0.0),
                            height: bounds.height,
                        };
                        renderer.start_layer(zone);
                        if w > 0.0 {
                            renderer.fill_text(
                                core_text::Text {
                                    content: p.to_owned(),
                                    bounds: Size::new(f32::INFINITY, lh),
                                    size: Pixels(core.font_size()),
                                    line_height: core_text::LineHeight::Absolute(Pixels(lh)),
                                    font: body_font,
                                    align_x: core_text::Alignment::Default,
                                    align_y: alignment::Vertical::Top,
                                    shaping: core_text::Shaping::Advanced,
                                    wrapping: core_text::Wrapping::None,
                                },
                                Point::new(text_x0, y),
                                colors.preedit_text,
                                bounds,
                            );
                        }
                        renderer.end_layer();
                    }
                    continue;
                }
                let runs = core.highlight_runs(line, &text);
                if let Some((p, col_p, w)) = pre_slot {
                    // 段内命中：col_p 在本段 [seg_start, seg_end)；行尾
                    // （末段 col==seg_end==lens）也在本段画——中间段尾
                    // col==seg_end 由下一段段首处理（避免双画）
                    let hit = seg_start <= col_p
                        && (col_p < seg_end || (col_p == seg_end && seg_end == lens));
                    if hit {
                        let rel = core.px_of_len(line, &text, col_p, lens)
                            - core.px_of_len(line, &text, seg_start, lens);
                        // 段尾可用 = 折行预算 − 段内起点（段末字符右缘
                        // ≤ 预算不贴满，P96；空行/段尾整宽按预算计）
                        let remain = (display_right_edge - text_x0 - rel).max(0.0);
                        let vis = w.min(remain);
                        paint_text_slice(
                            renderer,
                            core,
                            body_font,
                            text_x0,
                            y,
                            line,
                            seg_start,
                            &text,
                            seg_start,
                            col_p,
                            0.0,
                            palette_text,
                            &runs,
                            body_clip,
                        );
                        // 组字 + 被挤出的后文放进「组字插入区」子层：
                        // fill_text 的 clip 参数受 iced 文本缓存「首次
                        // 绘制锁定」不可依赖（同内容先前以控件矩形缓存
                        // 后，此处的窄 clip 不生效）——改用层掩码硬裁，
                        // 右缘 = 折行边界（P115：后文被推到边界处截断，
                        // 不再画进滚动条槽位/控件右缘）
                        // P456：组字插入区也不许越过行号栏右缘（与 body_clip 求交）
                        let zone_left = (text_x0 + rel).max(body_clip.x);
                        let zone = Rectangle {
                            x: zone_left,
                            y: bounds.y,
                            width: (display_right_edge - zone_left).max(0.0),
                            height: bounds.height,
                        };
                        renderer.start_layer(zone);
                        if vis > 0.0 {
                            renderer.fill_text(
                                core_text::Text {
                                    content: p.to_owned(),
                                    bounds: Size::new(f32::INFINITY, lh),
                                    size: Pixels(core.font_size()),
                                    line_height: core_text::LineHeight::Absolute(Pixels(lh)),
                                    font: body_font,
                                    align_x: core_text::Alignment::Default,
                                    align_y: alignment::Vertical::Top,
                                    shaping: core_text::Shaping::Advanced,
                                    wrapping: core_text::Wrapping::None,
                                },
                                Point::new(text_x0 + rel, y),
                                colors.preedit_text,
                                body_clip,
                            );
                        }
                        paint_text_slice(
                            renderer,
                            core,
                            body_font,
                            text_x0,
                            y,
                            line,
                            seg_start,
                            &text,
                            col_p,
                            seg_end,
                            rel + vis,
                            palette_text,
                            &runs,
                            body_clip,
                        );
                        renderer.end_layer();
                        continue;
                    }
                }
                paint_text_slice(
                    renderer,
                    core,
                    body_font,
                    text_x0,
                    y,
                    line,
                    seg_start,
                    &text,
                    seg_start,
                    seg_end,
                    0.0,
                    palette_text,
                    &runs,
                    body_clip,
                );
            }
        }
    }

    /// S-5 第十二步第三段：关态（软换行不开）逐逻辑行的正文绘制自 `draw` 提出。
    ///
    /// 这是 `draw` 里最后两块之一。本方法体与原 `else` 分支逐行对应，只做了
    /// **标识符替换**（`core`→`f.core`、`bounds`→`f.bounds`、`colors`→`f.colors`、
    /// `lh`→`f.lh`、`text_x0`→`f.text_x0`、`gutter_w`→`f.gutter_w`、
    /// `scroll_left`→`f.scroll_left`、`palette.text`→`f.palette_text`、
    /// `preedit_text`/`preedit_w`/`preedit_clip`→`f.*`、`body_font`→`self.font`
    /// ——后两者本就同值），没有任何逻辑改写；等价性用「把上述替换反向归一后
    /// 与 `git show HEAD` 原文 `diff`」机械复核，不靠眼睛（做法同第 169 轮的
    /// 三角核对：搬家用的 `comm -23` 在这种替换下会堆满噪声，不作证据）。
    ///
    /// `gutter_font` 同理在方法内按 `draw` 头部同一公式现算
    /// （`core.gutter_font().unwrap_or(本帧字形族)`），不新增字段。
    fn draw_body_wrap_off(&self, renderer: &mut iced::Renderer, f: &DrawFrame<'_>) {
        let core = f.core;
        let bounds = f.bounds;
        let colors = f.colors;
        let lh = f.lh;
        let text_x0 = f.text_x0;
        let gutter_w = f.gutter_w;
        let scroll_left = f.scroll_left;
        let body_font = self.font;
        let gutter_font = core.gutter_font().unwrap_or(body_font);
        let palette_text = f.palette_text;
        let body_clip = f.body_clip;
        let gutter_layer = f.gutter_layer;
        let preedit_clip = f.preedit_clip;
        let preedit_w = f.preedit_w;
        let (first, last) = core.visible_range();
        for line in first..=last {
            let y = bounds.y + (line as f32 - core.scroll_top) * lh;
            // P66：只跳过完全在视口外的行；上下缘的半可见行照常绘制，
            // 越界部分由图层掩码裁掉（P59 时代的「不完整行跳过」退役——
            // 那是整行对齐的前提，也是行号钉死的共谋）
            if !band_visible(bounds, lh, y) {
                continue;
            }

            // 行号数字：口径与 P66附/P150/P154 那串历史一起搬进
            // `draw_gutter_number`（开态分支用的是同一份代码，第 169 轮去重）。
            // P456：行号在自己的子层里画（掩码＝行号栏），正文档不到
            renderer.start_layer(gutter_layer);
            self.draw_gutter_number(
                renderer,
                core,
                bounds,
                colors,
                gutter_font,
                lh,
                gutter_w,
                line,
                y,
            );
            renderer.end_layer();

            let text = core.line_text_ref(line);
            let lens = core.line_display_len(line);
            // P115 勘误：插槽判断先在空行检查前（空行组字须画，见开态
            // 同款注释——新文档/空白行输入是老浮层的常见场景）
            let pre_slot: Option<(&str, usize, f32)> =
                f.preedit_text.as_deref().zip(preedit_w).and_then(|(p, w)| {
                    (core.cursor.line == line && core.cursor.col <= lens).then_some((
                        p,
                        core.cursor.col,
                        w,
                    ))
                });
            if text.is_empty() {
                // 空行：组字画在行首（col 必 0；clip = 控件右缘，关态
                // 无折行边界，超视口部分由掩码硬裁、可水平滚动）
                if let Some((p, _, w)) = pre_slot {
                    if w > 0.0 {
                        renderer.fill_text(
                            core_text::Text {
                                content: p.to_owned(),
                                bounds: Size::new(f32::INFINITY, lh),
                                size: Pixels(core.font_size()),
                                line_height: core_text::LineHeight::Absolute(Pixels(lh)),
                                font: body_font,
                                align_x: core_text::Alignment::Default,
                                align_y: alignment::Vertical::Top,
                                shaping: core_text::Shaping::Advanced,
                                wrapping: core_text::Wrapping::None,
                            },
                            Point::new(text_x0, y),
                            colors.preedit_text,
                            preedit_clip,
                        );
                    }
                }
                continue;
            }
            let runs = core.highlight_runs(line, &text);
            // P115：本行含组字插入点 → 三段式（关态无折行约束，后文整体
            // 右移组字实测宽；超视口部分由 B 层掩码硬裁，可水平滚动查看）
            if let Some((p, col_p, w)) = pre_slot {
                let rel = core.px_of_len(line, &text, col_p, lens);
                paint_text_slice(
                    renderer,
                    core,
                    body_font,
                    text_x0,
                    y,
                    line,
                    0,
                    &text,
                    0,
                    col_p,
                    0.0,
                    palette_text,
                    &runs,
                    body_clip,
                );
                renderer.fill_text(
                    core_text::Text {
                        content: p.to_owned(),
                        bounds: Size::new(f32::INFINITY, lh),
                        size: Pixels(core.font_size()),
                        line_height: core_text::LineHeight::Absolute(Pixels(lh)),
                        font: body_font,
                        align_x: core_text::Alignment::Default,
                        align_y: alignment::Vertical::Top,
                        shaping: core_text::Shaping::Advanced,
                        wrapping: core_text::Wrapping::None,
                    },
                    Point::new(text_x0 + rel, y),
                    colors.preedit_text,
                    body_clip,
                );
                paint_text_slice(
                    renderer,
                    core,
                    body_font,
                    text_x0,
                    y,
                    line,
                    0,
                    &text,
                    col_p,
                    lens,
                    rel + w,
                    palette_text,
                    &runs,
                    body_clip,
                );
                continue;
            }
            // 关态横向剔除：只 shape 可能上屏的字符窗口（行长 4000 而视口
            // 只装得下 ~60 字符时的主要帧成本）。屏幕 x = text_x0 + 行首基准
            // px，故文本层裁剪带 [bounds.x, bounds.x + bounds.width] 对应
            // 行首基准 [scroll_left - gutter_w, scroll_left + bounds.width
            // - gutter_w]（含压在进行号栏下方的左段——旧口径本就整行绘制，
            // 那部分一直会上屏，只是被层掩码裁掉）。
            let (wlo, whi, wlo_px) = core.h_clip_window(
                line,
                &text,
                lens,
                scroll_left - gutter_w,
                scroll_left + bounds.width - gutter_w,
            );
            // 无 runs 分支整片一片、落点全靠 dx；有 runs 分支逐 run 从行级
            // 布局取绝对像素——此时 dx 必须为 0，否则整行右移一个窗口宽。
            let dx = if runs.is_empty() { wlo_px } else { 0.0 };
            paint_text_slice(
                renderer,
                core,
                body_font,
                text_x0,
                y,
                line,
                0,
                &text,
                wlo,
                whi,
                dx,
                palette_text,
                &runs,
                body_clip,
            );
        }
    }

    /// S-5 第十二步第二段：组字行「插入重排」的**预计算**自 `draw` 提出（P115 续）。
    ///
    /// 合成串 S = 前文 + 组字 + 后文，按真实字形宽（`shape_row_xs` 与正文同源）
    /// 与折行预算重断行；被挤出的后文**换行**到下段（修前在折行边界截断 →
    /// 行尾大片空白，用户复报）；`k` = 该行视觉段数增量，后续逻辑行绘制整体
    /// 下移；shape 失败回退调用方旧三段式/空行逻辑（`pre_slot` 分支仍在）；
    /// 关态不重排（右移 + 可滚动，既有口径）。
    ///
    /// 护栏：`headless_preedit_reflow_wraps_tail_and_shifts_following_lines`
    /// （第①步现证：把本预计算短路成恒 `None` 后，全量 796 条只红它一条 ⇒
    /// 有主，但不厚——P118 那条名字含 reflow 的用例竟不红，见日档备注）。
    /// 与 `draw` 的唯一差异是最外层 `let reflow: Option<ReflowLayout> =` 换成了
    /// 返回表达式，函数体 40 行逐字照抄。
    fn compute_reflow(
        &self,
        core: &EditorCore,
        body_font: Font,
        preedit_text: &Option<String>,
        text_x0: f32,
        display_right_edge: f32,
    ) -> Option<ReflowLayout> {
        // `preedit_reflow_off`：测试专用的同帧 oracle（恒 None ⇒ 回退 `pre_slot`
        // 三段式），用来证 P118 那条用例真能分辨两支；生产构建恒 false。
        if core.wrap_enabled() && !core.preedit_reflow_off() {
            preedit_text.as_deref().and_then(|p| {
                let rl = core.cursor.line;
                if rl >= core.doc.line_count() {
                    return None;
                }
                let rtext = core.line_text_ref(rl);
                let rlens = core.line_display_len(rl);
                let col_p = core.cursor.col.min(rlens);
                let pel = p.chars().count();
                let s: String = rtext
                    .chars()
                    .take(col_p)
                    .chain(p.chars())
                    .chain(rtext.chars().skip(col_p))
                    .collect();
                if s.is_empty() {
                    return None;
                }
                let s_xs =
                    shape_row_xs_with_width(body_font, core.font_size(), &s, core.tab_width)?;
                // P268：长度契约要按**读者实际索引到的位置**来判，不是"非空"就行。
                // 三个读者都取"组字尾"那个位置：`s_xs[(col_p+pel).min(字符数)]`
                // （光标定位，见 `draw_carets`）与 `s_xs[ul_lo] / s_xs[ul_hi]`
                // （组字下划线），最大索引 = 合成流字符数 = `rlens + pel`。
                // 而 `shape_row_xs` 在**行尾字符发不出字形**时给出的表短一格：
                // 实测 U+200D、组合符 U+0301、变体选符 U+FE0F、音乐符号 U+1D165
                // 四种都产出 `len == chars`（字体栈没覆盖就不留条目，末位那条
                // `push` 只补到"最后一个有字形字符 + 1"）。
                // 旧判据只挡 `len < 2` ⇒ 那种帧直接 index 越界 panic——
                // **输入法组字过程中整个编辑器崩掉**。
                // 这里返回 None 即走既有的 `pre_slot` 三段式回退（P118 那条同帧
                // oracle 守着的路径）：观感退一步，但不崩、不画错。
                if s_xs.len() < rlens + pel + 1 {
                    return None;
                }
                let budget = (display_right_edge - text_x0).max(1.0);
                let breaks = pixel_breaks(&s_xs, budget, &s);
                let old_segs = core.segments_of_line(rl, &rtext).len() as isize;
                let k = (breaks.len() as isize - old_segs).max(0);
                Some(ReflowLayout {
                    line: rl,
                    col_p,
                    pel,
                    s,
                    s_xs,
                    breaks,
                    k,
                    v0: core.line_visual_base(rl),
                })
            })
        } else {
            None
        }
    }

    /// S-5 第十二步第一段：行号数字绘制**去重**。`draw` 的开态与关态两条分支
    /// 原本各有一份**逐字相同**的 20 行代码（第 169 轮取证：`git show HEAD` 取出
    /// 两段、去掉注释与缩进后 `diff` 为空，唯一差异是一行注释）。这里合成一个
    /// 方法、两处调用——是去重不是搬家，故搬运账目另用「两段代码逐行相同」那条
    /// diff 证明，`comm -23` 那种集合差分证明不了"两份变一份"。
    ///
    /// 护栏（两份各有看守，第①步分别短路验过）：
    /// * 开态那份单独摘掉 ⇒ `p150_two_digit_line_number_keeps_last_glyph` 红；
    /// * 两份一起摘掉 ⇒ 另加 `p66_gutter_ink_moves_with_smooth_scroll` 红。
    ///
    /// 口径沿革（P66附／P150／P154）都在下面这段注释里，别再抄回调用点。
    #[allow(clippy::too_many_arguments)]
    fn draw_gutter_number(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        gutter_font: Font,
        lh: f32,
        gutter_w: f32,
        line: usize,
        y: f32,
    ) {
        // P66附 改「计算左缘 + Default 对齐」。上游把 Cached 文本的损伤矩形存为
        // Rectangle::new(position, size)——Right 对齐时 position 是右缘、矩形向
        // 右展开，而字形实际向左展开 → 损伤区永远错位到字形右侧空白带，部分
        // 重绘时数字不被重绘（用户截图：滚动后行号滞后一帧/序号重复，内容却
        // 总是新鲜——Default 对齐的内容矩形方向正确）。数字是 ASCII 等宽
        // （P42 实测 char_w，行号字号按 GUTTER_FONT_SCALE 线性折算），左缘可
        // 精确计算：num_x + num_w = 行号栏右缘 − GUTTER_MIN，视觉仍是右对齐。
        // P150：盒宽改用「行号字号实测字宽 × 位数 + GUTTER_NUM_SLACK」——线性
        // 折算与盒宽等于文本宽度都会让上游丢掉末位字形（用户复现：自定义比例
        // 字体 + 24px 下 10/11/12 只画出首位）。
        let num = (line + 1).to_string();
        let digits = num.chars().count();
        let num_w = digits as f32 * core.gutter_char_width();
        let num_x = bounds.x + gutter_w - GUTTER_MIN - num_w;
        renderer.fill_text(
            core_text::Text {
                content: num,
                bounds: Size::new(core.gutter_number_box_w(digits), lh),
                size: Pixels(core.font_size() * GUTTER_FONT_SCALE),
                line_height: core_text::LineHeight::Absolute(Pixels(lh)),
                // P154：行号用行号族（未下发 = 正文字体）
                font: gutter_font,
                align_x: core_text::Alignment::Default,
                align_y: alignment::Vertical::Top,
                shaping: core_text::Shaping::Basic,
                wrapping: core_text::Wrapping::None,
            },
            Point::new(num_x, y),
            colors.gutter_text,
            bounds,
        );
    }

    /// S-5 第十一步：输入法下划线（C 层）自 `draw` 提成方法（函数体逐字搬移）。
    ///
    /// 参数名一律沿用 `draw` 里那些局部的名字，为的是让函数体**一个字都不必改**；
    /// 唯一的例外是最外层判据：局部 `preedit_text` 没有传进来，改用
    /// `preedit_w.is_some()`——两者恒等，因为 `preedit_w` 正是
    /// `preedit_text.as_deref().map(measure_preedit_w)`，非空组字串必得 `Some`。
    ///
    /// 没走 `DrawFrame`：那个结构体在本块**之后**才构造，为了让本块用上它而把构造
    /// 点上移，等于给一次纯搬运添进"求值次序变了"这个变量，不划算。
    ///
    /// 护栏：开态（重排逐段）`headless_preedit_reflow_wraps_tail_and_shifts_following_lines`；
    /// 关态（原段口径）`headless_preedit_underline_inks_in_wrap_off_state`——后者是
    /// 第 168 轮第②步现补的，此前整块短路只红开态那一条。
    #[allow(clippy::too_many_arguments)]
    fn draw_preedit_underline(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        lh: f32,
        text_x0: f32,
        preedit_w: Option<f32>,
        reflow: Option<&ReflowLayout>,
    ) {
        // 输入法下划线：与组字占位同门控同口径——默认 = 原段口径（caret.x +
        // preedit_visual_w 可显示宽）；组字重排存在时**逐段**绘制：组字
        // 串跨越多段（自动换行折到下段）时，每段的组字部分都有下划线
        // （用户复报「下一行的换行没有下划线」，Word 系组字折行同款）
        if preedit_w.is_some() {
            // P164：帧首已实测（此处必有 Some）
            let w = preedit_w.unwrap_or_default();
            if let Some(r) = &reflow {
                let s1 = (r.col_p + r.pel).min(r.s.chars().count());
                for (bi, &bs) in r.breaks.iter().enumerate() {
                    let be = r.breaks.get(bi + 1).copied().unwrap_or(r.s.chars().count());
                    // 段内组字区间 [max(bs, col_p), min(be, col_p+pel))
                    let ul_lo = bs.max(r.col_p);
                    let ul_hi = be.min(s1);
                    if ul_hi <= ul_lo {
                        continue;
                    }
                    let x = text_x0 + (r.s_xs[ul_lo] - r.s_xs[bs]);
                    let vis = (r.s_xs[ul_hi] - r.s_xs[ul_lo]).max(0.0);
                    if vis <= 0.0 {
                        continue;
                    }
                    let y = bounds.y + (r.v0 as f32 + bi as f32 - core.scroll_top) * lh;
                    if band_visible(bounds, lh, y) {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle {
                                    x,
                                    y: y + lh - 3.0,
                                    width: vis,
                                    height: 2.0,
                                },
                                ..renderer::Quad::default()
                            },
                            colors.preedit_underline,
                        );
                    }
                }
            } else if !core.preedit_ul_off() {
                let caret = core.caret_rect_relative();
                let row_top_y = caret.y - core.ink_offset;
                let in_view = caret.y + lh > 0.0 && caret.y < core.viewport_h;
                if in_view {
                    let vis = core.preedit_visual_w(core.cursor.col, w);
                    if vis > 0.0 {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle {
                                    x: bounds.x + caret.x,
                                    y: bounds.y + row_top_y + lh - 3.0,
                                    width: vis,
                                    height: 2.0,
                                },
                                ..renderer::Quad::default()
                            },
                            colors.preedit_underline,
                        );
                    }
                }
            }
        }
    }

    /// S-5 第十步：不可见字符标记（第 64 轮）自 `draw` 提成方法（A 层，逐字搬移）。
    ///
    /// 护栏：`headless_invisibles_marks_toggle_frame_diff`（第①步现证：短路本块后
    /// 恰好它一条红）。块内 `visible_range()` 原样留在方法里，搬运不改求值次序。
    #[allow(clippy::too_many_arguments)]
    fn draw_invisibles(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        lh: f32,
        char_w: f32,
        gutter_w: f32,
        scroll_left: f32,
    ) {
        // 不可见字符覆盖标记（第 64 轮）：空格=字符格中央小点、制表符=
        // 格内短横、行尾=右端短竖标。纯 A 层 quad 叠加，不改文本布局与
        // 命中测试；x 优先取实测行布局 row_x（O(1)），该行布局未就绪则
        // 整行跳过（滞后一帧出现，可接受）。可见行外剔除与书签同款。
        // 第 73 轮 ⑯：软换行开态标记逐视觉段定位（字符所在段 = 视觉行）；
        // 行尾标只在逻辑行末段画（设计 §4.1）。关态整行单段，恒等退化。
        if core.show_whitespace || core.show_line_endings {
            let mark = colors.invisibles;
            // 空白标记绘制（闭包收纳 A 层 quad 分支，两态共用）
            let draw_ws_mark =
                |renderer: &mut iced::Renderer, y: f32, cx: f32, ch: char, adv: usize| match ch {
                    ' ' => renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle {
                                x: cx + char_w * 0.5 - 1.0,
                                y: y + lh * 0.62,
                                width: 2.0,
                                height: 2.0,
                            },
                            ..renderer::Quad::default()
                        },
                        mark,
                    ),
                    '\t' => {
                        let w = (adv as f32 * char_w * 0.6).max(3.0);
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle {
                                    x: cx + char_w * 0.3,
                                    y: y + lh * 0.55,
                                    width: w,
                                    height: 1.5,
                                },
                                ..renderer::Quad::default()
                            },
                            mark,
                        )
                    }
                    _ => {}
                };
            let (iv_first, iv_last) = core.visible_range();
            for line in iv_first..=iv_last {
                let text = core.line_text_ref(line);
                let lens = core.line_display_len(line);
                if core.wrap_enabled() {
                    let breaks = core.segments_of_line(line, &text);
                    let base = core.line_visual_base(line);
                    // 最后可见段（视口下缘内的段序上限，供空白标记截断）
                    let max_vis_seg = {
                        let mut m = 0usize;
                        for (s, _) in breaks.iter().enumerate() {
                            // ⚠️ `<` 必须与左操作数同行（换行会被解析器
                            // 当成 f32 的泛型参数开始）
                            if ((base + s as u32) as f32)
                                < (core.scroll_top + core.viewport_h / lh + 1.0)
                            {
                                m = s;
                            } else {
                                break;
                            }
                        }
                        m
                    };
                    if core.show_line_endings {
                        // 行尾短竖标只在逻辑行末段画
                        let last_seg = breaks.len() - 1;
                        if last_seg <= max_vis_seg {
                            let v = base + last_seg as u32;
                            let y = bounds.y + (v as f32 - core.scroll_top) * lh;
                            if band_visible(bounds, lh, y) {
                                let cols = core.line_display_len(line);
                                if let Some(x) = core.row_x(line, cols) {
                                    // 段相对：x 减末段起点像素（续行左缘）
                                    let x_rel =
                                        x - core.px_of_len(line, &text, breaks[last_seg], lens);
                                    renderer.fill_quad(
                                        renderer::Quad {
                                            bounds: Rectangle {
                                                x: bounds.x + gutter_w + x_rel - scroll_left
                                                    + char_w * 0.25,
                                                y: y + lh * 0.25,
                                                width: 2.0,
                                                height: lh * 0.45,
                                            },
                                            ..renderer::Quad::default()
                                        },
                                        mark,
                                    );
                                }
                            }
                        }
                    }
                    if core.show_whitespace {
                        // ⚠️ 两个计数器各管各的（P267）：`col` 是**显示列**，只喂给
                        // `char_cols` 的制表位算式和标记宽度；`idx` 是**字符序**，
                        // 喂给 `row_x` 与 `wrap_segment_index`——`row_x` 查的
                        // `xs` 表按字符索引（`core.rs` 的 `xs[col.min(last)]`），
                        // 用显示列去查在 CJK（每字进 2 列）或制表符（跳到制表位）
                        // 之后会一路右偏，最远被钳到行末。
                        let mut col = 0usize;
                        for (idx, ch) in text.chars().enumerate() {
                            if ch == '\n' || ch == '\r' {
                                break;
                            }
                            let adv = char_cols_with_width(ch, col, core.tab_width) as usize;
                            // 字符所在段 → 其视觉行（段序随 idx 非降，
                            // 越过最后可见段的字符直接截断）
                            let seg = wrap_segment_index(&breaks, idx, lens);
                            if seg > max_vis_seg {
                                break;
                            }
                            let y = bounds.y + ((base + seg as u32) as f32 - core.scroll_top) * lh;
                            if band_visible(bounds, lh, y) {
                                if let Some(x) = core.row_x(line, idx) {
                                    // 段相对：续行字符标记从段起点起排
                                    let cx = bounds.x + gutter_w + x
                                        - core.px_of_len(line, &text, breaks[seg], lens)
                                        - scroll_left;
                                    // 开态的横向成本天然被段预算封顶（一段 ≤ 折行
                                    // 预算 ≤ 视口宽），故只需与关态共用同一计数口径
                                    #[cfg(test)]
                                    if matches!(ch, ' ' | '\t') {
                                        core.count_ws_mark();
                                    }
                                    draw_ws_mark(renderer, y, cx, ch, adv);
                                }
                            }
                            col += adv;
                        }
                    }
                    continue;
                }
                let y = bounds.y + (line as f32 - core.scroll_top) * lh;
                if !band_visible(bounds, lh, y) {
                    continue;
                }
                if core.show_whitespace {
                    // P267：与开态那份同病同治——`idx` 查表、`col` 只管制表位与
                    // 标记宽度。**两侧都要改**，这是本仓第 6 次"分叉只守一边"。
                    //
                    // 第 183 轮：横向剔除。改前这一圈对**整行**每个字符都查一次
                    // `row_x` 并递交一枚 quad，而视口只装得下几十字符——屏外的
                    // quad 照样进层栈、照样被 tiny-skia 栅格化。窗口口径直接复用
                    // 正文那份 `h_clip_window`（含四条「宁可不剔」退路，以及测试期
                    // 的老口径开关 `h_clip_off`），故标记与字形永远同带。
                    // `col` 仍须从行首逐字符累计（Tab 的制表位依赖段内列），但窗口
                    // 之外不再查表、不再递交。
                    let lens = core.line_display_len(line);
                    // 老口径开关只切**本圈**，不与正文的 `h_clip_off` 混用：
                    // 两个一起切，差分就把两件事糊成一条（判据须断在被改动的差异上）
                    let (wlo, whi, _) = if core.ws_clip_off() {
                        (0usize, lens, 0.0f32)
                    } else {
                        core.h_clip_window(
                            line,
                            &text,
                            lens,
                            scroll_left - gutter_w,
                            scroll_left + bounds.width - gutter_w,
                        )
                    };
                    let mut col = 0usize;
                    for (idx, ch) in text.chars().enumerate() {
                        if ch == '\n' || ch == '\r' || idx >= whi {
                            break;
                        }
                        let adv = char_cols_with_width(ch, col, core.tab_width) as usize;
                        if idx >= wlo {
                            if let Some(x) = core.row_x(line, idx) {
                                let cx = bounds.x + gutter_w + x - scroll_left;
                                // 只数真会上一屏的那两类（闭包对别的字符是空操作），
                                // 免得计数名字超出它量到的东西
                                #[cfg(test)]
                                if matches!(ch, ' ' | '\t') {
                                    core.count_ws_mark();
                                }
                                draw_ws_mark(renderer, y, cx, ch, adv);
                            }
                        }
                        col += adv;
                    }
                }
                if core.show_line_endings {
                    // 行尾短竖标：行内容右端再让出四分之一格
                    let cols = core.line_display_len(line);
                    if let Some(x) = core.row_x(line, cols) {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle {
                                    x: bounds.x + gutter_w + x - scroll_left + char_w * 0.25,
                                    y: y + lh * 0.25,
                                    width: 2.0,
                                    height: lh * 0.45,
                                },
                                ..renderer::Quad::default()
                            },
                            mark,
                        );
                    }
                }
            }
        }
    }

    /// S-5 第九步：缩进参考线（P132/C4）自 `draw` 提成方法（A 层，函数体逐字搬移）。
    ///
    /// 护栏：`headless_indent_guides_ink_at_tab_stops_and_toggle_off`（第①步现证：
    /// 两块一起短路 ⇒ 恰好红它和右缘标尺那条）。块内那句 `visible_range()` 按原样
    /// 留在方法里——搬运不改求值次序（第 158 轮第 2 条教训）。
    #[allow(clippy::too_many_arguments)]
    fn draw_indent_guides(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        lh: f32,
        char_w: f32,
        gutter_w: f32,
        scroll_left: f32,
    ) {
        // 缩进参考线（P132，路线图 C4）：行首缩进制表位倍数处的淡竖线，
        // 画在正文之下（A 层）。每个可见逻辑行各自绘制（覆盖本行行盒
        // 高度，连续同缩进行自然连成一条）；制表位倍数 ≤ 行首缩进列数
        // 才画（与制表位/Tab↔空格转换同源口径）。软换行开态锚定逻辑行
        // 首段（行首空白恒在段 0），x 只含空白字符（全半宽）故按列模型
        // 换算精确，无字形布局依赖。
        if core.indent_guides {
            let (g_first, g_last) = core.visible_range();
            let tab = core.tab_width;
            for line in g_first..=g_last {
                let cols = core.line_leading_indent_cols(line);
                if cols < tab {
                    continue;
                }
                let v = core.visual_row_of(line, 0);
                let y = bounds.y + (v as f32 - core.scroll_top) * lh;
                if !band_visible(bounds, lh, y) {
                    continue;
                }
                let mut g = tab;
                while g <= cols {
                    let x = bounds.x + gutter_w + g as f32 * char_w - scroll_left;
                    if x >= bounds.x + gutter_w - 1.0 {
                        // 不画进行号栏（参考线属正文区）
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle {
                                    x,
                                    y,
                                    width: 1.0,
                                    height: lh,
                                },
                                ..renderer::Quad::default()
                            },
                            colors.indent_guide,
                        );
                    }
                    g += tab;
                }
            }
        }
    }

    /// S-5 第九步：右缘标尺（P132/C5）自 `draw` 提成方法（A 层，逐字搬移）。
    ///
    /// 护栏：`headless_edge_ruler_ink_at_column_and_toggle_off`。
    #[allow(clippy::too_many_arguments)]
    fn draw_edge_ruler(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        char_w: f32,
        gutter_w: f32,
        scroll_left: f32,
    ) {
        // 右缘标尺（P132，路线图 C5）：固定显示列处的纵向辅助线（0=关），
        // 画在正文之下、横贯整个正文区高度；随横向滚动移动（它标记的是
        // 文档列而非屏幕位置），滚出行号栏右侧即被剔除。
        if core.edge_column > 0 {
            let x = bounds.x + gutter_w + core.edge_column as f32 * char_w - scroll_left;
            if x >= bounds.x + gutter_w && x < bounds.x + bounds.width {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x,
                            y: bounds.y,
                            width: 1.0,
                            height: bounds.height,
                        },
                        ..renderer::Quad::default()
                    },
                    colors.edge_ruler,
                );
            }
        }
    }

    /// S-5 第八步：链接悬停下划线（P133）自 `draw` 提成方法（A 层，函数体逐字搬移）。
    ///
    /// 护栏：`headless_link_hover_underline_ink_under_token`（第①步实测：把本块与
    /// 括号匹配块一起短路 ⇒ 恰好红这两条）。参数表与 `draw_block_highlight` 同构。
    #[allow(clippy::too_many_arguments)]
    fn draw_link_hover(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        lh: f32,
        char_w: f32,
        gutter_w: f32,
        scroll_left: f32,
    ) {
        // 链接悬停下划线（P133，路线图 E2）：悬停 token 下方 1.5px 线
        //（与括号匹配/预编辑下划线同族）。折行开态按视觉段拆分（URL 可
        // 能跨段，几何与命中高亮同款：段相对 x、与控件边界求交）。
        if let Some((line, c0, c1)) = core.link_hover {
            let text = core.line_text_ref(line);
            let lens = core.line_display_len(line);
            let (c0, c1) = (c0.min(lens), c1.min(lens));
            if c0 < c1 {
                let underline_y =
                    |row: f32| -> f32 { bounds.y + (row - core.scroll_top) * lh + lh - 3.0 };
                let mut draw_piece = |x: f32, w: f32, row: f32| {
                    let Some(rect) = Rectangle {
                        x: bounds.x + gutter_w + x - scroll_left,
                        y: underline_y(row),
                        width: w.max(char_w * 0.4),
                        height: 1.5,
                    }
                    .intersection(&bounds) else {
                        return;
                    };
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: rect,
                            ..renderer::Quad::default()
                        },
                        colors.link_underline,
                    );
                };
                if core.wrap_enabled() {
                    let base_v = core.line_visual_base(line);
                    let breaks = core.segments_of_line(line, &text);
                    for (s, &seg_start) in breaks.iter().enumerate() {
                        let seg_end = breaks.get(s + 1).copied().unwrap_or(lens);
                        let cs = c0.max(seg_start);
                        let ce = c1.min(seg_end);
                        if ce <= cs {
                            continue;
                        }
                        let row = base_v as f32 + s as f32;
                        if !row_visible(bounds, lh, core.scroll_top, row) {
                            continue;
                        }
                        let seg_base = core.px_of_len(line, &text, seg_start, lens);
                        let x0 = core.px_of_len(line, &text, cs, lens) - seg_base;
                        let x1 = core.px_of_len(line, &text, ce, lens) - seg_base;
                        draw_piece(x0, x1 - x0, row);
                    }
                } else {
                    let row = line as f32;
                    if row_visible(bounds, lh, core.scroll_top, row) {
                        let x0 = core.px_of_len(line, &text, c0, lens);
                        let x1 = core.px_of_len(line, &text, c1, lens);
                        draw_piece(x0, x1 - x0, row);
                    }
                }
            }
        }
    }

    /// S-5 第八步：括号匹配下划线（第 61 轮）自 `draw` 提成方法（A 层，逐字搬移）。
    ///
    /// 护栏：`headless_bracket_underline_ink_at_matched_pair`。
    #[allow(clippy::too_many_arguments)]
    fn draw_bracket_match(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        lh: f32,
        char_w: f32,
        gutter_w: f32,
        scroll_left: f32,
    ) {
        // 括号匹配高亮（第 61 轮）：光标邻接括号时，两侧括号各画一条
        // 2px 下划线（A 层 quad，随掩码裁剪；查询带光标键控缓存，
        // 命中帧零扫描）。括号恒 ASCII 单列，宽 = char_w。
        if let Some((boff, other)) = core.bracket_match() {
            for off in [boff, other] {
                let line = core.doc.char_to_line(off);
                let col = off - core.doc.line_to_char(line);
                let text = core.line_text_ref(line);
                let lens = core.line_display_len(line);
                let x = core.px_of_len(line, &text, col, lens);
                // 第 73 轮 ⑯：折行开态 y 经视觉行映射（括号可能落在非
                // 首段，画错行即画到别的逻辑行上——设计 §4.8），x 走
                // 段相对（续行左缘起排）
                let (v, seg_base) = if core.wrap_enabled() {
                    let breaks = core.segments_of_line(line, &text);
                    let seg = wrap_segment_index(&breaks, col.min(lens), lens);
                    let base = core.line_visual_base(line);
                    (
                        base + seg as u32,
                        core.px_of_len(line, &text, breaks[seg], lens),
                    )
                } else {
                    (line as u32, 0.0)
                };
                let y = bounds.y + (v as f32 - core.scroll_top) * lh;
                if !band_visible(bounds, lh, y) {
                    continue;
                }
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: bounds.x + gutter_w + (x - seg_base) - scroll_left,
                            y: y + lh - 2.0,
                            width: char_w.max(2.0),
                            height: 2.0,
                        },
                        ..renderer::Quad::default()
                    },
                    colors.bracket,
                );
            }
        }
    }

    /// S-5 第四步：列块高亮自 `draw` 提成方法（A 层，函数体逐字搬移）。
    ///
    /// 与书签圆点同款：本块只用 7 个本帧只读量，显式传参比塞进 `DrawFrame`
    /// 更清楚——`DrawFrame` 要等 `text_x0`/`preedit_w`/`reflow` 都算完才构造得出来，
    /// 而列块高亮在 A 层、远早于那一刻。`char_w` 也走显式传参而非在方法内
    /// `core.char_width()`，保持「本帧量由调用方算好再传」的既有口径（第 2 条教训）。
    ///
    /// 护栏：`headless_block_selection_highlight_frame_diff`（第①步实测把本块
    /// 短路成"一颗都不画"它会红，所以这块外提是有主的）。
    #[allow(clippy::too_many_arguments)]
    fn draw_block_highlight(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        lh: f32,
        char_w: f32,
        gutter_w: f32,
        scroll_left: f32,
    ) {
        // 第 67 轮 ⑮：列块高亮——逐行画 [c0, c1) 段 quad，颜色与单选区
        // 同族（互斥状态不会同帧出现）。短行自动到行尾：x1 取该行实际
        // 列宽 min(c1) 的像素。P89：y 与选区同款按墨迹盒居中。
        if let Some((r0, r1, c0, c1)) = core.active_block() {
            for line in r0..=r1 {
                let y = bounds.y + (line as f32 - core.scroll_top) * lh + core.decoration_inset();
                if !band_visible(bounds, lh, y) {
                    continue;
                }
                let text = core.line_text_ref(line);
                let cols = core.line_display_len(line);
                let x0 = core.px_of_len(line, &text, c0.min(cols), cols);
                let x1 = core.px_of_len(line, &text, c1.min(cols).max(c0.min(cols)), cols);
                // B9 Phase 1：零宽插入列（c0==c1）画 2px 竖指示条而非
                // 0.4 列宽的窄带——「在此列插入」的锚需要与有宽块可区分
                let width = if c1 == c0 {
                    CARET_WIDTH
                } else {
                    (x1 - x0).max(char_w * 0.4)
                };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: bounds.x + gutter_w + x0 - scroll_left,
                            y,
                            width,
                            height: lh,
                        },
                        ..renderer::Quad::default()
                    },
                    colors.selection,
                );
            }
        }
    }

    /// S-5 第五步：查找命中底色自 `draw` 提成方法（A 层，函数体逐字搬移）。
    ///
    /// 与列块同款走显式传参：`DrawFrame` 在本块之后才构造得出来。`vis_first`／
    /// `vis_last` 由调用方算好传入（`visible_range()` 的结果在 `draw` 里被多处共用，
    /// 方法内再算一次等于把同一帧的量取两遍）。
    ///
    /// 护栏：开态 `wrap_find_highlight_paints_on_the_hit_visual_segment`＋关态
    /// `find_highlight_paints_only_the_hit_span_when_wrap_off`。⚠️ 关态那条是
    /// **第 162 轮现补的**：本块有开态／关态两份拆段循环，第①步实测把整块短路时
    /// 全量只有开态一条红——关态分支此前无人看守（O-1 那条断的是取串次数上界，
    /// 短路只会让次数更小，恒不红）。
    #[allow(clippy::too_many_arguments)]
    fn draw_find_hits(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        lh: f32,
        char_w: f32,
        gutter_w: f32,
        scroll_left: f32,
        vis_first: usize,
        vis_last: usize,
    ) {
        // 查找命中高亮（P123）：查找栏开态的全部命中在视口内上底色。
        // 画在选区**之前**——当前命中的选区带覆盖其底色，当前/非当前
        // 命中自然区分（主流编辑器同款层次）。几何与选区绘制同款：
        // 折行开态逐视觉段分段、墨迹盒居中、与控件边界求交；命中表是
        // 后台扫描快照，编辑后至下一次扫描完成前位置可能漂移（可接受，
        // 主流同口径），绘制时对超界行列做钳制防御。
        if !core.find_hl.is_empty() {
            // P296：先按视口行区间把候选收到一段连续窗口里，再逐条过精确判据。
            // 窗口只是**取候选**的方式，下面那句 `hit.line > vis_last || …` 仍是
            // 唯一的裁决，所以收窄与否不可能改变画出来的东西。
            let (hit_lo, hit_hi) = core.find_hit_window(vis_first, vis_last);
            for hit in &core.find_hl.hits()[hit_lo..hit_hi] {
                #[cfg(test)]
                core.find_hit_checks.set(core.find_hit_checks.get() + 1);
                // 命中片段一律从 `hit.line` 起向**后**展开（`match_line_pieces`
                // 每步至少吃掉 1 字符，故末片行号 ≤ hit.line + len_chars）。
                // 据此可在拆片之前先否掉整个不在视口内的命中。
                if hit.line > vis_last || hit.line + hit.len_chars < vis_first {
                    continue;
                }
                for (line, c0, c1) in core.match_line_pieces(hit) {
                    if c1 <= c0 {
                        continue; // 零宽命中画不出底色
                    }
                    if line < vis_first || line > vis_last {
                        continue; // 视口外的整行片段：不必取串即可否掉
                    }
                    let text = core.line_text_ref(line);
                    let lens = core.line_display_len(line);
                    let (c0, c1) = (c0.min(lens), c1.min(lens));
                    if c1 <= c0 {
                        continue;
                    }
                    // 起点行不在视口内且命中不跨行 → 快速剔除
                    if core.wrap_enabled() {
                        let base = core.line_visual_base(line) as f32;
                        let breaks = core.segments_of_line(line, &text);
                        for (s, &seg_start) in breaks.iter().enumerate() {
                            let seg_end = breaks.get(s + 1).copied().unwrap_or(lens);
                            let cs = c0.max(seg_start);
                            let ce = c1.min(seg_end);
                            if ce <= cs {
                                continue;
                            }
                            let row = base + s as f32;
                            if !row_visible(bounds, lh, core.scroll_top, row) {
                                continue;
                            }
                            let seg_base = core.px_of_len(line, &text, seg_start, lens);
                            let x0 = core.px_of_len(line, &text, cs, lens) - seg_base;
                            let x1 = core.px_of_len(line, &text, ce, lens) - seg_base;
                            let Some(rect) = Rectangle {
                                x: bounds.x + gutter_w + x0 - scroll_left,
                                y: bounds.y
                                    + (row - core.scroll_top) * lh
                                    + core.decoration_inset(),
                                width: (x1 - x0).max(char_w * 0.4),
                                height: lh,
                            }
                            .intersection(&bounds) else {
                                continue;
                            };
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: rect,
                                    ..renderer::Quad::default()
                                },
                                colors.find,
                            );
                        }
                    } else {
                        let row = line as f32;
                        if !row_visible(bounds, lh, core.scroll_top, row) {
                            continue;
                        }
                        let x0 = core.px_of_len(line, &text, c0, lens);
                        let x1 = core.px_of_len(line, &text, c1, lens);
                        let Some(rect) = Rectangle {
                            x: bounds.x + gutter_w + x0 - scroll_left,
                            y: bounds.y + (row - core.scroll_top) * lh + core.decoration_inset(),
                            width: (x1 - x0).max(char_w * 0.4),
                            height: lh,
                        }
                        .intersection(&bounds) else {
                            continue;
                        };
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: rect,
                                ..renderer::Quad::default()
                            },
                            colors.find,
                        );
                    }
                }
            }
        }
    }

    /// S-5 第六步：选区高亮自 `draw` 提成方法（A 层，函数体逐字搬移）。
    ///
    /// 这块本体是 `draw` 里的一个**闭包** `paint_selection`（捕获十余个本帧量），
    /// 外提时把「收集 span」与「逐 span 绘制」整段一起搬进来、闭包原样保留在方法内
    /// ——它对 `renderer` 的可变借用止于方法末尾，不与 `draw` 后续图层冲突。
    /// 与前三块同款走显式传参（`DrawFrame` 在本块之后才构造得出来）。
    ///
    /// 护栏（第 163 轮第①步现证：摘掉本块 ⇒ 两条红）：
    /// `o1_every_visible_line_keeps_its_selection_band` 与
    /// `headless_single_char_selection_band_centered_on_glyph_ink`；
    /// 「span 列表是否含附加光标」这一步由第 174 轮 `388d960` 的
    /// `s5_extra_cursor_word_selection_inks_on_its_own_row` 守（夹具明写主光标
    /// 不带选区，蓝带只能来自附加光标）。
    #[allow(clippy::too_many_arguments)]
    fn draw_selections(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        lh: f32,
        char_w: f32,
        gutter_w: f32,
        scroll_left: f32,
        vis_first: usize,
        vis_last: usize,
    ) {
        // 选区高亮：只画与视口相交的视觉行（双宽感知）。
        // 第 73 轮 ⑯：软换行开态逐视觉段画 [cs, ce) 子区间（跨段选区
        // 分段着色，段间空隙 = 折行边界天然不画）；关态走既有逻辑行路径。
        // B10 Phase 2：附加光标词选区（Ctrl+M 产生）与主选区同管线——
        // 统一收集为有序 (start, end) 对后逐个绘制（设计 §3.4）
        let mut sel_spans: Vec<(CursorPos, CursorPos)> = Vec::new();
        if let Some((s, e)) = core.ordered_selection() {
            sel_spans.push((s, e));
        }
        for ec in core.extra_cursors.iter() {
            if let Some(a) = ec.anchor {
                let span = if (a.line, a.col) <= (ec.cursor.line, ec.cursor.col) {
                    (a, ec.cursor)
                } else {
                    (ec.cursor, a)
                };
                sel_spans.push(span);
            }
        }
        let mut paint_selection = |sel_start: CursorPos, sel_end: CursorPos| {
            let last_line = core.doc.line_count().saturating_sub(1);
            // O-1：循环界先与视口求交（同上——超集求交 + 保留逐行精筛，绘制
            // 结果不变）。改前 `sel_start.line..=sel_end.line` 在 Ctrl+A 上是
            // 「全文档行数 × 整行取串」，改后与视口行数同阶。
            let lo = sel_start.line.max(vis_first);
            let hi = sel_end.line.min(last_line).min(vis_last);
            for line in lo..=hi {
                let text = core.line_text_ref(line);
                let lens = core.line_display_len(line);
                let start_col = if line == sel_start.line {
                    sel_start.col
                } else {
                    0
                };
                let end_col = if line == sel_end.line {
                    sel_end.col
                } else {
                    lens
                };
                if end_col <= start_col {
                    continue;
                }
                if core.wrap_enabled() {
                    let base = core.line_visual_base(line) as f32;
                    let breaks = core.segments_of_line(line, &text);
                    for (s, &seg_start) in breaks.iter().enumerate() {
                        let seg_end = breaks.get(s + 1).copied().unwrap_or(lens);
                        let cs = start_col.max(seg_start);
                        let ce = end_col.min(seg_end);
                        if ce <= cs {
                            continue;
                        }
                        let row = base + s as f32;
                        if !row_visible(bounds, lh, core.scroll_top, row) {
                            continue;
                        }
                        // 段相对：续行从文本区左缘起排
                        let seg_base = core.px_of_len(line, &text, seg_start, lens);
                        let x0 = core.px_of_len(line, &text, cs.min(lens), lens) - seg_base;
                        let x1 = core.px_of_len(line, &text, ce.min(lens), lens) - seg_base;
                        // P59：选区矩形与控件边界求交（quad 无任何裁剪）
                        // P88：y 下移字形墨迹上边距——行盒顶对齐会让选区
                        // 带顶悬在首行上方空带（用户截图「色带残影」）
                        // P89：改为按字形墨迹盒**居中**（带高仍 = 行盒高，
                        // 多行选区带带相接不断裂；P88 只顶对齐会让带底
                        // 悬出行盒下缘、单选字被顶在带顶不居中）
                        let Some(rect) = Rectangle {
                            x: bounds.x + gutter_w + x0 - scroll_left,
                            y: bounds.y + (row - core.scroll_top) * lh + core.decoration_inset(),
                            width: (x1 - x0).max(char_w),
                            height: lh,
                        }
                        .intersection(&bounds) else {
                            continue;
                        };
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: rect,
                                ..renderer::Quad::default()
                            },
                            colors.selection,
                        );
                    }
                    continue;
                }
                let row = line as f32;
                if !row_visible(bounds, lh, core.scroll_top, row) {
                    continue;
                }
                let x0 = core.px_of_len(line, &text, start_col.min(lens), lens);
                let x1 = core.px_of_len(line, &text, end_col.min(lens), lens);
                // P59：选区矩形与控件边界求交——部分可见行的高亮不再越界
                // （quad 无任何裁剪，越界部分会压标签条/状态栏）
                // P88/P89：与折行分支同款——y 从墨迹上边距改为按墨迹
                // 盒居中（带高仍 = 行盒高，单字选区字居中）
                let Some(rect) = Rectangle {
                    x: bounds.x + gutter_w + x0 - scroll_left,
                    y: bounds.y + (row - core.scroll_top) * lh + core.decoration_inset(),
                    width: (x1 - x0).max(char_w),
                    height: lh,
                }
                .intersection(&bounds) else {
                    continue;
                };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: rect,
                        ..renderer::Quad::default()
                    },
                    colors.selection,
                );
            }
        };
        for (sel_start, sel_end) in sel_spans {
            paint_selection(sel_start, sel_end);
        }
    }

    fn draw_carets(&self, renderer: &mut iced::Renderer, f: &DrawFrame<'_>) {
        let core = f.core;
        let bounds = f.bounds;
        let colors = f.colors;
        let lh = f.lh;
        let text_x0 = f.text_x0;
        let gutter_w = f.gutter_w;
        let scroll_left = f.scroll_left;
        let preedit_w = f.preedit_w;
        let reflow = f.reflow;

        // 光标竖线（静止期按闪烁相位隐现；活动窗口期内常显）。
        // P59：光标行不在可视范围（滚轮滚走）时不绘制，杜绝越界墨迹；
        // P66：半可见行的光标也绘制，与正文行同规则
        // P115：组字中光标画在组字**可显示尾**（后文右移起点）——
        // 与主流编辑器「光标随组字前进」观感一致；重排存在时按合成流
        // 组字尾所在段定位（可能随重排折到下一段）
        let caret = core.caret_rect_relative();
        let caret_in_view = caret.y + caret.height > 0.0 && caret.y < core.viewport_h;
        // ⑧（第 185 轮）：组字期间主光标竖线**不画**（`caret_visible()` 见非空
        // preedit 恒 false，P115 口径），用户看得见的是那条组字带的**右端**；
        // 下面这对坐标正是带右端（重排在下一段时也跟着换段）。把它记给 IME，
        // 候选框就落在看得见的位置上——改前 IME 侧在 `Widget::update` 里只能拿
        // 提交态的 `caret_rect_relative()`，于是候选框停在**组字串开头**，差一整
        // 个拼音串的宽，重排时还高一段。绘制与锚点共用同一份算式，不再分叉。
        let composing = core.preedit.as_deref().is_some_and(|p| !p.is_empty());
        let mut ime_anchor = None;
        if (core.caret_visible() && caret_in_view) || composing {
            let (cx, cy) = if let Some(r) = &reflow {
                let s1 = (r.col_p + r.pel).min(r.s.chars().count());
                match reflow_seg_of(&r.breaks, s1) {
                    Some(bj) => {
                        let x = text_x0 + (r.s_xs[s1] - r.s_xs[r.breaks[bj]]);
                        let y = bounds.y
                            + (r.v0 as f32 + bj as f32 - core.scroll_top) * lh
                            + core.ink_offset;
                        (x, y)
                    }
                    None => (bounds.x + caret.x + 0.0, bounds.y + caret.y),
                }
            } else {
                // P164：帧首已实测，直接消费
                let pre_dx =
                    preedit_w.map_or(0.0f32, |w| core.preedit_visual_w(core.cursor.col, w));
                (bounds.x + caret.x + pre_dx, bounds.y + caret.y)
            };
            if composing {
                ime_anchor = Some((cx - bounds.x, cy - bounds.y));
            }
            if core.caret_visible() && caret_in_view {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: cx,
                            y: cy,
                            width: caret.width,
                            height: caret.height,
                        },
                        ..renderer::Quad::default()
                    },
                    colors.caret,
                );
            }
        }
        // ⑧：无论本帧结论如何都落一遍（非组字帧恒 None，IME 侧回到精确的提交态）
        core.set_ime_anchor(ime_anchor);

        // B10 多光标：附加光标竖线（与主光标同闪同色；caret_rect_at
        // 重入几何，视口剔除同款口径）。组字偏移/折行重排只属主光标
        // （IME 锚主光标，设计 §3.7），附加光标恒走基础几何。
        if core.caret_visible() && core.has_multi() {
            for pos in core.all_cursors() {
                if pos == core.cursor {
                    continue; // 主光标已在上方绘制（含组字偏移）
                }
                let r = core.caret_rect_at(pos);
                let in_view = r.y + r.height > 0.0 && r.y < core.viewport_h;
                if in_view {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle {
                                x: bounds.x + r.x,
                                y: bounds.y + r.y,
                                width: r.width,
                                height: r.height,
                            },
                            ..renderer::Quad::default()
                        },
                        colors.caret,
                    );
                }
            }
        }

        // P135：拖拽落点指示器——插入点竖线（拖拽中恒显不闪烁，颜色
        // 同光标；折行开态按所在视觉段段相对定位）
        if let Some(d) = &core.dnd {
            if d.started {
                let text = core.line_text_ref(d.drop.line);
                let drop_lens = core.line_display_len(d.drop.line);
                let v = core.visual_row_of(d.drop.line, d.drop.col);
                let y = bounds.y + (v as f32 - core.scroll_top) * lh;
                if y >= bounds.y - lh && y <= bounds.y + bounds.height {
                    let x_rel = if core.wrap_enabled() {
                        let (_, _, s0, _) = core.locate_visual(v);
                        core.px_of_len(d.drop.line, &text, d.drop.col, drop_lens)
                            - core.px_of_len(d.drop.line, &text, s0, drop_lens)
                    } else {
                        core.px_of_len(d.drop.line, &text, d.drop.col, drop_lens)
                    };
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle {
                                x: bounds.x + gutter_w + x_rel - scroll_left,
                                y,
                                width: 1.5,
                                height: lh,
                            },
                            ..renderer::Quad::default()
                        },
                        colors.caret,
                    );
                }
            }
        }
    }

    /// S-5 第一步：两根滚动条与 P131 刻度条的绘制自 `draw` 提成方法。
    /// 函数体逐字搬移、零行为变更；`sb`/`hsb` 由调用方传入本帧测量结果
    /// （P59 把测量提前到裁剪层之前，绘制与折行预算共用同一结果）。
    /// 调用点仍在 C 层内、`end_layer` 之前，绘制次序与原先一致。
    fn draw_scrollbars(
        &self,
        renderer: &mut iced::Renderer,
        core: &EditorCore,
        bounds: Rectangle,
        colors: &EditorColors,
        sb: &VScrollbar,
        hsb: &HScrollbar,
    ) {
        // 垂直滚动条：内容超出视口才绘制（覆盖在正文右缘之上）。
        // P53：按活动淡入淡出——闲置滑块自动隐藏，不再常驻遮挡行尾；
        // alpha≈0 时整条跳绘（含命中门控，隐藏即不可点）
        if sb.needed {
            let sb_alpha = core.scrollbar_visibility();
            if sb_alpha > 0.004 {
                let track_color = Color {
                    a: colors.scrollbar_track.a * sb_alpha,
                    ..colors.scrollbar_track
                };
                let thumb_color = Color {
                    a: colors.scrollbar_thumb.a * sb_alpha,
                    ..colors.scrollbar_thumb
                };
                let track_rect = Rectangle {
                    x: bounds.x + bounds.width - SCROLLBAR_EDGE_INSET - SCROLLBAR_WIDTH,
                    y: bounds.y + sb.track_y,
                    width: SCROLLBAR_WIDTH,
                    height: sb.track_h,
                };
                let mut track_quad = renderer::Quad::default();
                track_quad.bounds = track_rect;
                track_quad.border.radius = Radius::from(SCROLLBAR_WIDTH / 2.0);
                renderer.fill_quad(track_quad, track_color);

                let thumb = sb.thumb_rect(bounds.width);
                let mut thumb_quad = renderer::Quad::default();
                thumb_quad.bounds = Rectangle {
                    x: bounds.x + thumb.x,
                    y: bounds.y + thumb.y,
                    ..thumb
                };
                thumb_quad.border.radius = Radius::from(SCROLLBAR_WIDTH / 2.0);
                renderer.fill_quad(thumb_quad, thumb_color);

                // P131 标记条：命中（橙）与书签（琥珀）刻度画在轨道上
                //（thumb 之上——thumb 半透明不遮挡刻度），随条淡入淡出
                //（刻度属于滚动条的一部分，闲置隐藏与条一致）。位置 =
                // 视觉行口径换算（软换行开态经 WrapIndex，禁逻辑行直乘行
                // 高），右对齐贴轨道内缘、y 居中于换算点。
                let hit_marks = core.scrollbar_hit_marks();
                let bm_marks = core.scrollbar_bookmark_marks();
                if !hit_marks.is_empty() || !bm_marks.is_empty() {
                    let mark_x = bounds.x + bounds.width - SCROLLBAR_EDGE_INSET - MARK_WIDTH;
                    let mut mark_quad = renderer::Quad::default();
                    mark_quad.bounds = Rectangle {
                        x: mark_x,
                        width: MARK_WIDTH,
                        height: MARK_HEIGHT,
                        y: 0.0,
                    };
                    for &(row, _) in &bm_marks {
                        mark_quad.bounds.y = bounds.y + mark_y_for_row(row, sb) - MARK_HEIGHT * 0.5;
                        renderer.fill_quad(
                            mark_quad,
                            Color {
                                a: colors.bookmark.a * sb_alpha,
                                ..colors.bookmark
                            },
                        );
                    }
                    for &(row, _) in &hit_marks {
                        mark_quad.bounds.y = bounds.y + mark_y_for_row(row, sb) - MARK_HEIGHT * 0.5;
                        renderer.fill_quad(
                            mark_quad,
                            Color {
                                a: FIND_MARK_COLOR.a * sb_alpha,
                                ..FIND_MARK_COLOR
                            },
                        );
                    }
                }
            }
        }

        // 水平滚动条（P13）：内容超宽才绘制（覆盖在正文下缘之上）。
        // P45：行程统一走「列模型 ∪ 真实行宽」口径，与滚动钳制一致。
        // P54：与竖直条共用活动戳，同款淡入淡出（横向滚动点亮，闲置淡出）。
        // P59：测量已提前到裁剪层之前。
        if hsb.needed {
            let sb_alpha = core.scrollbar_visibility();
            if sb_alpha > 0.004 {
                let track_color = Color {
                    a: colors.scrollbar_track.a * sb_alpha,
                    ..colors.scrollbar_track
                };
                let thumb_color = Color {
                    a: colors.scrollbar_thumb.a * sb_alpha,
                    ..colors.scrollbar_thumb
                };
                let track_rect = Rectangle {
                    x: bounds.x + hsb.track_x,
                    y: bounds.y + bounds.height - SCROLLBAR_EDGE_INSET - SCROLLBAR_THUMB_THICKNESS,
                    width: hsb.track_w,
                    height: SCROLLBAR_THUMB_THICKNESS,
                };
                let mut track_quad = renderer::Quad::default();
                track_quad.bounds = track_rect;
                track_quad.border.radius = Radius::from(SCROLLBAR_THUMB_THICKNESS / 2.0);
                renderer.fill_quad(track_quad, track_color);

                let thumb = hsb.thumb_rect(bounds.height);
                let mut thumb_quad = renderer::Quad::default();
                thumb_quad.bounds = Rectangle {
                    x: bounds.x + thumb.x,
                    y: bounds.y + thumb.y,
                    ..thumb
                };
                thumb_quad.border.radius = Radius::from(SCROLLBAR_THUMB_THICKNESS / 2.0);
                renderer.fill_quad(thumb_quad, thumb_color);
            }
        }
    }
}

/// S-5：`draw` 各分块共用的**本帧只读量**。
///
/// 为什么要有它：这些原先都是 `draw` 的局部变量，块与块之间只能靠同作用域
/// 共享，于是外提任何一块都要十几个参数（决策记录 S-5 记的「十余个共享量」
/// 就是这个），提取动作一多签名先失控。收进一个结构体后，外提方法只多一个
/// `f: &DrawFrame`。
///
/// ⚠️ 只放**只读**量：绘制期间要写回 `core` 的事（行布局注入、折行预留翻转）
/// 一律留在 `draw` 头部做完再构造本结构体——结构体持有 `&EditorCore`，
/// 与 `Ref` 共存期内的任何 `borrow_mut` 都会 panic。
struct DrawFrame<'a> {
    core: &'a EditorCore,
    bounds: Rectangle,
    colors: &'a EditorColors,
    /// 正文前景色 = `theme.palette().text`。`theme` 只是 `draw` 的入参，
    /// 提不出到方法里，故把这一帧解析出的颜色放进上下文（只读量）。
    palette_text: Color,
    lh: f32,
    text_x0: f32,
    gutter_w: f32,
    scroll_left: f32,
    /// 组字串的裁剪盒（与 `display_right_edge` 同门控）。
    preedit_clip: Rectangle,
    /// P456：正文可画区（控件去掉行号栏）——文本切片与正文 quad 的裁剪盒。
    body_clip: Rectangle,
    /// P456：行号栏矩形——行号数字各自套一层，掩码只到这一栏。
    gutter_layer: Rectangle,
    /// 本帧「文字可画到哪儿」的右界：开态 = 折行边界，关态 = 控件右缘。
    /// 第 172 轮随开态分支外提才加上——字段等有读者时再加（`-D warnings`
    /// 的 dead_code 会拦下提前扩的上下文）。
    display_right_edge: f32,
    preedit_w: Option<f32>,
    /// 存引用而非克隆：方法里 `preedit_text.as_deref()` 的写法与 `draw` 里逐字相同。
    preedit_text: &'a Option<String>,
    reflow: Option<&'a ReflowLayout>,
}

/// A3（第 420 轮）：**屏幕空间可见带的唯一判据**——一段（行盒顶 `y`、高 `lh`）还占着
/// 控件的哪一块吗。
///
/// 全仓「这一行/这一段在屏上吗」只准走这两个函数：
/// * [`band_visible`]：调用方自己算好 `y`（可含 `decoration_inset()`、折行段偏移等行内平移）；
/// * [`row_visible`]：行号口径 `y = bounds.y + (row - scroll_top)·lh` 的便捷入口。
///
/// 判据必须与正文绘制同源：滚动位置是**小数**（平滑滚动/触控板），`scroll_top = 86611.6`
/// 时第 86611 行仍有 0.4 行在屏上——按 `row < scroll_top` 去筛就会把这一行的选区带／
/// 命中底色／链接下划线整条吃掉（用户现场：Ctrl+A 快速滑动后最上面那半行只有字没有蓝带）。
/// 等价性由 `band_visible_matches_both_inline_forms_on_a_truth_grid` 逐格钉住。
fn band_visible(bounds: Rectangle, lh: f32, y: f32) -> bool {
    y + lh > bounds.y && y < bounds.y + bounds.height
}

/// 一行（或一个视觉段）在屏上吗：`band_visible` 的行号口径入口（P455 的判据本体）。
fn row_visible(bounds: Rectangle, lh: f32, scroll_top: f32, row: f32) -> bool {
    band_visible(bounds, lh, bounds.y + (row - scroll_top) * lh)
}

impl Widget<crate::Message, Theme, iced::Renderer> for EditorView {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        // P42：每帧最先校准列宽（实测 advance 注入，键相同即跳过）
        self.ensure_measured_char_width();
        // 第 40 轮：可见行真实字形布局注入——光标/点击/选区按字形位置定位。
        // 每帧重建（先清后注），无陈旧残留；行内容编辑后下一帧自动对齐。
        self.refresh_row_layouts();
        layout::Node::new(limits.resolve(Length::Fill, Length::Fill, Size::INFINITE))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        _style: &iced::advanced::renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        // P329：字形落笔之前保证产品的启动期钉字已发生（幂等、进程内一次、
        // 已完成时只是一次原子快检）。度量侧同一条口径见 `metrics::ensure_mono_face`。
        // 这一处不是为生产加的（`Editpad::new` 早于首帧钉好），而是让**无头渲染用例**
        // 不再取决于"这一帧之前有没有别的测试先钉过"——改前同一份 BODY_FONT 像素断言
        // 会在 Cascadia Mono 与 NSimSun 之间随机切换（14.0625 vs 12.0 @24px）。
        crate::fonts::apply_default_cjk_mono_pin();
        let core = self.core.borrow();
        // P34：本帧字形族来自构造入参（默认 = BODY_FONT）
        let body_font = self.font;
        let palette = theme.palette();
        let colors = EditorColors::resolve(theme);
        let lh = core.line_height();
        let char_w = core.char_width();
        // P13：横向滚动偏移——正文/选区/光标的文档系坐标统一扣减它，
        // 行号栏固定不动（与主流编辑器一致）
        let scroll_left = core.scroll_left;
        let gutter_w = core.gutter_width();
        // P456：正文可画区 = 控件去掉行号栏。横向滚动时正文/选区/光标都会滑到
        // 行号栏**下面**——图层掩码与文本 clip 必须都按这一块收，否则文字和色带
        // 盖在行号数字上（用户现场：横向滚过之后行号与正文叠成一团）。
        // 行号数字自己走独立的 clip（见 draw_gutter_number），不受这块影响。
        let body_clip = Rectangle {
            x: bounds.x + gutter_w,
            y: bounds.y,
            width: (bounds.width - gutter_w).max(0.0),
            height: bounds.height,
        };
        // 行号自带一层（掩码 = 行号栏）：正文层收窄到行号栏右侧之后，行号仍要
        // 能画满自己那一栏，且绝不能反过来被正文档住。
        let gutter_layer = Rectangle {
            x: bounds.x,
            y: bounds.y,
            width: gutter_w.max(0.0),
            height: bounds.height,
        };

        // P59：滚动条测量提前（与绘制共用同一结果）。
        // 第 73 轮 ⑯：垂直行程按视觉行总数；软换行开态水平行程置 0
        // （hscroll 隐藏，needed 恒 false）
        // P116 续：needed 加**滞回死区**（见下）——垂直行程在惰性收敛期
        // 可能低估（不可见行暂记 1 段），needed 直判会在边界逐帧翻转
        // （滚动条反复出现/消失、段落不停出现消失，用户复报）。
        let sb = core.vscrollbar(bounds.height);
        // ↑ 绘制／按下命中／悬停点亮／拖拽反解／光标形状五处共用这一份算式
        //   （`EditorCore::vscrollbar`）：滞回把 `needed` 抬回 true 时，退化几何
        //   必须一起改，否则画出来的条点不动。滞回判定本身是纯函数，穷尽测试在
        //   scrollbars 侧用例里。
        let (hcontent_px, hview_px) = if core.wrap_enabled() {
            (0.0, (bounds.width - gutter_w).max(0.0))
        } else {
            // 关态 = 既有口径（列模型 ∪ 真实行宽）
            (core.content_width_px(), (bounds.width - gutter_w).max(0.0))
        };
        let hsb = HScrollbar::measure(hcontent_px, hview_px, bounds.width, core.scroll_left);

        // P99：软换行折行预算跟随垂直滚动条 needed——内容超出视口
        // （滚动条必然出现）时按滚动条可视带宽让位，折行文本在滑块
        // 左侧收尾，行尾字符不再被盖住/显得截断；放得下（无滚动条）
        // 时零预留全宽贴边（P95 口径保留）。翻转于本帧正文绘制前生效：
        // 预算变化经 WrapCache 同步键整表重置，可见行在下方绘制循环内
        // 惰性重算（v1 已披露的收敛模型，滚动范围下一帧对齐）。
        // 滚动条绘制与 reserve 共用滞回后的 needed，观感一致。
        drop(core);
        self.core.borrow_mut().set_wrap_sb_reserve(sb.needed);
        let core = self.core.borrow();

        // P66：三兄弟图层实现真裁剪。上游 Cached 文本分支用「声明的
        // 裁剪盒」冒充实际字形范围做 is_within 快路径（engine.rs）——层
        // 覆盖整控件时恒真、掩码被跳过，半可见行的字形会越界上屏。
        // 对策：quad 层用全尺寸 bounds（draw_quad 的层掩码可靠）；文本
        // 层四周内缩 TEXT_LAYER_INSET，迫使快路径判假、强制走掩码路径，
        // 越界字形被硬裁掉；光标/滚动条压顶层恢复全尺寸。层序 = 绘制序：
        // 选区(底) → 正文/行号 → 光标/预编辑下划线/滚动条(顶)。
        renderer.start_layer(bounds);

        // 背景与行号栏（S-5 第七步外提为 `draw_backdrop`，逐字搬移）
        self.draw_backdrop(
            renderer,
            bounds,
            palette.background,
            colors.gutter_bg,
            gutter_w,
        );

        // B12：变更历史边条（贴条带最左缘，与书签圆点同域不重叠，先画后点）
        self.draw_change_strip(renderer, &core, bounds, &colors, lh);
        self.draw_bookmark_dots(renderer, &core, bounds, &colors, lh);

        // P456：正文系的 quad（链接下划线/参考线/标尺/命中/选区/列块/括号/
        // 不可见字符）全部套在**正文可画区**子层里——横向滚动时它们会跟正文
        // 一起滑到行号栏下面，旧口径的层掩码是整控件，色带就盖在行号上。
        renderer.start_layer(body_clip);

        // 链接悬停下划线（S-5 第八步外提为 `draw_link_hover`，逐字搬移）
        self.draw_link_hover(
            renderer,
            &core,
            bounds,
            &colors,
            lh,
            char_w,
            gutter_w,
            scroll_left,
        );

        // 缩进参考线（S-5 第九步外提为 `draw_indent_guides`，逐字搬移）
        self.draw_indent_guides(
            renderer,
            &core,
            bounds,
            &colors,
            lh,
            char_w,
            gutter_w,
            scroll_left,
        );

        // 右缘标尺（S-5 第九步外提为 `draw_edge_ruler`，逐字搬移）
        self.draw_edge_ruler(
            renderer,
            &core,
            bounds,
            &colors,
            char_w,
            gutter_w,
            scroll_left,
        );

        // 绘制成本按视口规模结算（O-1）：书签/参考线/不可见字符/正文四个
        // 循环一开始就吃 `visible_range()`，唯有下面两处按「选区规模 /
        // 命中总数」跑——整行取串、`chars().count()`、BIT 前缀都发生在剔除
        // **之前**，于是 Ctrl+A 或大量命中时帧成本随文档线性增长。
        // 这里把循环界与 visible_range 求交，**循环内原有的逐行 row 精筛
        // 一律保留**：visible_range 按 `ceil(视口行数) + 1` 外扩，是精筛通过
        // 集合的超集（`lh` 与本行高同源，见 :194），故剔除是纯成本收敛、
        // 绘制结果逐像素不变。
        let (vis_first, vis_last) = core.visible_range();

        // 查找命中底色（P123，S-5 第五步外提为 `draw_find_hits`，逐字搬移）。
        // 护栏：开态／关态各一条两帧差分（见 `draw_find_hits` 文档注释）。
        self.draw_find_hits(
            renderer,
            &core,
            bounds,
            &colors,
            lh,
            char_w,
            gutter_w,
            scroll_left,
            vis_first,
            vis_last,
        );

        // 选区高亮（S-5 第六步外提为 `draw_selections`，逐字搬移）
        self.draw_selections(
            renderer,
            &core,
            bounds,
            &colors,
            lh,
            char_w,
            gutter_w,
            scroll_left,
            vis_first,
            vis_last,
        );

        // 第 67 轮 ⑮：列块高亮（S-5 第四步外提为 `draw_block_highlight`，逐字搬移）
        self.draw_block_highlight(
            renderer,
            &core,
            bounds,
            &colors,
            lh,
            char_w,
            gutter_w,
            scroll_left,
        );

        // 括号匹配下划线（S-5 第八步外提为 `draw_bracket_match`，逐字搬移）
        self.draw_bracket_match(
            renderer,
            &core,
            bounds,
            &colors,
            lh,
            char_w,
            gutter_w,
            scroll_left,
        );

        // 不可见字符标记（S-5 第十步外提为 `draw_invisibles`，逐字搬移）
        self.draw_invisibles(
            renderer,
            &core,
            bounds,
            &colors,
            lh,
            char_w,
            gutter_w,
            scroll_left,
        );
        // 正文子层收口（行号栏里的条带/圆点仍在外面那层）
        renderer.end_layer();
        // A 层（quad）收口
        renderer.end_layer();

        // B 层：文本专用，四周内缩 TEXT_LAYER_INSET——层边界严格小于
        // 传入的 clip 参数，上游 is_within 快路径必然判假、掩码强制生效，
        // 半可见行越出控件边界的字形被硬裁（P66 行号随滚动的根基）
        // P456：文本层的左缘改到**行号栏右侧**——横向滚动时正文滑到行号栏
        // 下面，旧口径层掩码是整控件，字就盖在行号上（用户现场）。行号自己
        // 在 gutter_layer 子层里画，不受这里收窄影响。
        let text_layer = Rectangle {
            x: body_clip.x + TEXT_LAYER_INSET,
            y: bounds.y + TEXT_LAYER_INSET,
            width: (body_clip.width - 2.0 * TEXT_LAYER_INSET).max(0.0),
            height: (bounds.height - 2.0 * TEXT_LAYER_INSET).max(0.0),
        };
        renderer.start_layer(text_layer);

        // 文本与行号：只为可见行调用排版（虚拟化的核心）；启用高亮时按语法分色
        // 第 73 轮 ⑯：软换行开态改逐**视觉行**（折行段独立 shape，
        // P46 的 INFINITY bounds 对段依然成立，且段长天然 ≤ 视口，
        // 「超宽行 shaping 封顶」问题消失）；关态走既有逐逻辑行路径
        // （恒等退化，由既有像素批守护）
        // P115：组字串作为「虚拟插入文本」参与行绘制（前文+组字+后文
        // 三段式）——行中组字时后文被推开、光标跟到组字尾（用户复报
        // 组字与已有文字重叠/光标不前进）。display_right_edge：
        // 开态 = 折行边界（P114 让位后预算），关态 = 控件右缘。
        let preedit_text: Option<String> = core.preedit.clone().filter(|s| !s.is_empty());
        // P164：组字实测宽每帧只 shape 一次。此前折行/关态两分支的
        // pre_slot、下划线（C 层）与光标偏移定位各自调用
        // measure_preedit_w，一帧最多对同一段组字串做 3 次完整段落
        // shaping——组字期每击键帧白付两份（组字串是瞬态、同一帧内
        // 宽度不会变）。
        let preedit_w = preedit_text
            .as_deref()
            .map(|p| measure_preedit_w(body_font, core.font_size(), p, core.tab_width));
        let display_right_edge = if core.wrap_enabled() {
            bounds.x + gutter_w + core.wrap_max_px() - core.scroll_left
        } else {
            bounds.x + bounds.width
        };
        let preedit_clip = Rectangle {
            x: bounds.x,
            y: bounds.y,
            width: (display_right_edge - bounds.x).max(0.0),
            height: bounds.height,
        };
        let text_x0 = bounds.x + gutter_w - scroll_left;
        // P115 续：组字行「插入重排」预计算（仅折行开态）——合成串
        // （前文+组字+后文）按真实字形宽与折行预算重断行，被挤出的
        // 后文**换行**到下段（修前在折行边界截断 → 行尾大片空白，用户
        // 复报）；k = 该行视觉段数增量，后续逻辑行绘制整体下移；shape
        // 失败回退下方旧三段式/空行逻辑（pre_slot 分支仍在）；关态
        // 不重排（右移+可滚动，既有口径）
        let reflow =
            self.compute_reflow(&core, body_font, &preedit_text, text_x0, display_right_edge);
        // S-5 第十二步第三段：本帧上下文**上移到这里**构造（原先在 C 层、正文两份
        // 分支之后才构造，所以正文块根本用不上它）。构造点前移是安全的：`draw` 里
        // 最后一次 `borrow_mut`（`set_wrap_sb_reserve`）远在本行之前，而 `f` 只持
        // `&EditorCore` 与若干只读量 ⇒ 与在途 `Ref` 共存期内不会再有可变借用。
        // 新增的三个字段都是本帧只读量（见结构体定义处的逐条注释）；`char_w`／
        // `display_right_edge` 等开态分支真正要用时再加——加了没人读会被
        // `-D warnings` 的 dead_code 直接拦下（本轮就被拦过一次）。
        let f = DrawFrame {
            core: &core,
            bounds,
            colors: &colors,
            palette_text: palette.text,
            lh,
            text_x0,
            gutter_w,
            scroll_left,
            preedit_clip,
            body_clip,
            gutter_layer,
            display_right_edge,
            preedit_w,
            preedit_text: &preedit_text,
            reflow: reflow.as_ref(),
        };
        if core.wrap_enabled() {
            // 开态逐视觉段绘制（S-5 第十二步第四段外提为 `draw_body_wrap_on`）
            self.draw_body_wrap_on(renderer, &f);
        } else {
            // 关态逐逻辑行绘制（S-5 第十二步第三段外提为 `draw_body_wrap_off`）
            self.draw_body_wrap_off(renderer, &f);
        }

        // 组字串文字已并入 B 层正文三段式绘制（P115）：前文 + 组字（正文
        // 同色，y = 行盒顶基准，clip 到折行边界）+ 后文右移组字可显示
        // 宽。下划线归 C 层压顶，宽度与组字**可显示宽**一致（P115：
        // 开态到段尾为止，与正文占位同口径）。

        // B 层（文本）收口
        renderer.end_layer();

        // C 层：压顶四边形——预编辑下划线、光标竖线、滚动条
        renderer.start_layer(bounds);
        // P456：下划线与光标同样只在正文可画区里画（横向滚动时它们会滑到行号栏下）
        renderer.start_layer(body_clip);

        // 输入法下划线（S-5 第十一步外提为 `draw_preedit_underline`，逐字搬移）
        self.draw_preedit_underline(
            renderer,
            &core,
            bounds,
            &colors,
            lh,
            text_x0,
            preedit_w,
            reflow.as_ref(),
        );

        self.draw_carets(renderer, &f);

        // 正文子层收口（滚动条仍压在最外层）
        renderer.end_layer();

        self.draw_scrollbars(renderer, &core, bounds, &colors, &sb, &hsb);

        // C 层（压顶 quad）收口
        renderer.end_layer();
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, crate::Message>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();

        // 输入法常开：winit 在 Windows 上默认禁用 IME。
        // 每次事件都续约请求（运行时在下一帧 RedrawRequested 时消费），
        // 候选框始终跟随光标；预编辑串由本控件内联绘制，故不传给系统浮窗。
        // P151：**仅当正文持有输入焦点时**才请求——查找/替换、标签重命名、
        // 命令面板等文本框接管输入时若仍请求，候选框会在两处跳，且同一
        // 组字事件被两处消费（用户复现：预编辑串在查找框与正文各画一份）。
        if self.core.borrow().focused {
            let core = self.core.borrow();
            let caret = core.ime_anchor_rect();
            // ⑧（第 185 轮）：锚点走 `ime_anchor_rect()`——组字中它就是这一帧
            // **画出来的**插入点（组字带右端，重排时随重排换段），非组字帧恒等于
            // 精确的提交态几何。改前这里直接用 `caret_rect_relative()`，候选框于是
            // 停在**组字串开头**，差一整个拼音串的宽。
            // ⚠️ 本行调用点自身没有看守（`Widget::update` 里要构造 `Shell`，无头
            // 测试到不了）——与 P272 那条"方法有人守、接线没人守"同型，已记 §2。
            let ime: input_method::InputMethod = input_method::InputMethod::Enabled {
                cursor: Rectangle {
                    x: bounds.x + caret.x,
                    y: bounds.y + caret.y,
                    ..caret
                },
                purpose: input_method::Purpose::Normal,
                preedit: None,
            };
            shell.request_input_method(&ime);
        }

        match event {
            // 每帧把真实视口尺寸同步给核心（可见行数/滚动夹紧依赖它）
            iced::Event::Window(window::Event::RedrawRequested(_)) => {
                {
                    let mut core = self.core.borrow_mut();
                    core.set_viewport_height(bounds.height);
                    core.set_viewport_width(bounds.width);
                    // P12：可见区缺档超内联预算 → 通知应用层安排后台分批补建。
                    // 重复发布无害（应用层对同代在途任务幂等跳过）；铺建推进/
                    // 编辑换代后由下一帧重新评估，无需额外状态。
                    if core.needs_paving() {
                        shell.publish(crate::Message::HighlightPaveNeeded);
                    }
                }
            }

            // 跟踪修饰键（P13）：滚轮事件不携带修饰键，
            // Shift+滚轮横向滚动只能靠这里维护的最近状态
            iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(mods)) => {
                self.core.borrow_mut().mods = *mods;
            }

            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                // P2 焦点裁决：点在编辑区内=接管焦点；点在区外（查找框/工具栏）
                // =交出焦点。必须在越界 early-return 之前完成，否则收不到区外点击。
                let inside = cursor.position_over(bounds).is_some();
                self.core.borrow_mut().pointer_focus(inside);
                let Some(pos) = cursor.position_over(bounds) else {
                    return;
                };
                // P153：正文内容被按下 → 应用层据此把查找浮层转半透明。
                // 只有**未被上层消费**的按下才会走到这里：查找卡片（栈顶
                // 独立层）由 PressObserver 消费落在卡片内的按下，故点查找
                // 框不会让浮层淡出、也不会夺走正文的焦点归属判定。
                shell.publish(crate::Message::EditorBodyPressed);

                // 滚动条优先于文本命中：落在交互区则进入拖拽/轨道跳转，
                // 不触发文本选区。垂直条优先判定，右下角归属垂直条。
                // P53：淡出隐藏中的竖直条不拦截点击（点击落到正文）——
                // 悬停会先点亮它（见 CursorMoved），点之前必然可见。
                {
                    let core = self.core.borrow();
                    let sb = core.vscrollbar(bounds.height);
                    let (local_x, local_y) = (pos.x - bounds.x, pos.y - bounds.y);
                    if sb.hits(local_x, local_y, bounds.width) && core.scrollbar_visibility() > 0.05
                    {
                        // P131：刻度解析只在「非滑块」时才需要——滑块抓取
                        // 仍最优先；命中/书签刻度是精确目标，优先于轨道
                        // 粗定位跳转。
                        let (hit_marks, bm_marks) =
                            if local_y >= sb.thumb_y && local_y <= sb.thumb_y + sb.thumb_h {
                                (Vec::new(), Vec::new())
                            } else {
                                // 视觉行 → 轨道 y（与绘制同源换算）
                                let to_ys = |marks: &[(u32, usize)]| {
                                    marks
                                        .iter()
                                        .map(|&(row, i)| (mark_y_for_row(row, &sb), i))
                                        .collect::<Vec<_>>()
                                };
                                (
                                    to_ys(&core.scrollbar_hit_marks()),
                                    to_ys(&core.scrollbar_bookmark_marks()),
                                )
                            };
                        drop(core);
                        let mut core = self.core.borrow_mut();
                        core.touch_scrollbar_activity();
                        if local_y >= sb.thumb_y && local_y <= sb.thumb_y + sb.thumb_h {
                            core.scrollbar_grab = Some(local_y - sb.thumb_y);
                        } else if let Some(target) =
                            resolve_mark_click(&hit_marks, &bm_marks, local_y)
                        {
                            core.dragging = false; // 绝不因此进入文本拖选
                            match target {
                                // 书签刻度：跳到该行行首（jump_to_line 收口
                                // 打断组/清 goal/ensure_visible）
                                MarkTarget::Bookmark(line) => {
                                    core.jump_to_line(line + 1);
                                    drop(core);
                                    shell.publish(crate::Message::EditorNavChanged);
                                }
                                // 命中刻度：与查找全部面板点击同口径
                                //（busy/扫描中守卫由 FindAllGoto 处理器把关）
                                MarkTarget::Hit(idx) => {
                                    drop(core);
                                    shell.publish(crate::Message::FindAllGoto(idx));
                                }
                            }
                            shell.request_redraw();
                            shell.capture_event();
                            return;
                        } else {
                            core.scroll_top = sb.scroll_for_track_click(local_y);
                            core.clamp_scroll();
                            core.scrollbar_grab = Some(sb.thumb_h * 0.5);
                        }
                        core.dragging = false; // 绝不因此进入文本拖选
                        shell.request_redraw();
                        shell.capture_event();
                        return;
                    }

                    // 水平滚动条（P13）：下缘窄带，交互语义与垂直条对称。
                    // P45：行程口径与钳制一致（列模型 ∪ 真实行宽）。
                    // P54：淡出隐藏中同样不拦截点击（与垂直条同款门控）。
                    let hsb = HScrollbar::measure(
                        core.hscroll_content_px(),
                        (bounds.width - core.gutter_width()).max(0.0),
                        bounds.width,
                        core.scroll_left,
                    );
                    if hsb.hits(local_x, local_y, bounds.height)
                        && core.scrollbar_visibility() > 0.05
                    {
                        drop(core);
                        let mut core = self.core.borrow_mut();
                        core.touch_scrollbar_activity();
                        if local_x >= hsb.thumb_x && local_x <= hsb.thumb_x + hsb.thumb_w {
                            core.hscrollbar_grab = Some(local_x - hsb.thumb_x);
                        } else {
                            core.scroll_left = hsb.scroll_for_track_click(local_x);
                            core.clamp_scroll_horizontal();
                            core.hscrollbar_grab = Some(hsb.thumb_w * 0.5);
                        }
                        core.dragging = false;
                        shell.request_redraw();
                        shell.capture_event();
                        return;
                    }

                    // 未命中任何滚动条：走普通文本按下流程
                    // P133：Ctrl+点击链接优先于文本选区（无 Ctrl / 非链接
                    // 回落普通流程）；命中即消费，不移动光标
                    if core.mods.control() && pos.x - bounds.x >= core.gutter_width() {
                        let hit = core.hit_test(pos.x - bounds.x, pos.y - bounds.y);
                        if let Some((_, _, target)) = core.resolve_link_at(hit.line, hit.col) {
                            drop(core);
                            shell.publish(crate::Message::LinkClicked(target));
                            shell.capture_event();
                            return;
                        }
                    }
                    drop(core);
                    // B10 多光标：Alt+Click（无 Shift）= 加/移除附加光标；
                    // B10 二期「选区镜像同步」：Alt+双击/三击 = 那个词/那行
                    // 正文连选区一起进集合（Alt+Shift 仍走建块；先于 dnd
                    // 候选——Alt 语义优先，选区内按下也不启动拖拽）。
                    // 只读页放行（纯导航态）。
                    {
                        let mut core = self.core.borrow_mut();
                        if core.mods.alt() && !core.mods.shift() {
                            let hit = core.hit_test(pos.x - bounds.x, pos.y - bounds.y);
                            // 连击计数与普通点击**共用**（点单的取舍）：代价是
                            // 「Alt+点后紧跟一次普通点」会被判成双击＝选词并折叠
                            // 多光标，收益是零新状态、且与不按 Alt 的双击同一词口径。
                            let count = core.register_click(hit, std::time::Instant::now());
                            let tap = if count >= 3 {
                                super::ExtraTap::Line
                            } else if count == 2 {
                                super::ExtraTap::Word
                            } else {
                                super::ExtraTap::Point
                            };
                            let changed = core.tap_extra_cursor(hit, tap);
                            drop(core);
                            if changed {
                                shell.publish(crate::Message::EditorNavChanged);
                                shell.request_redraw();
                            }
                            shell.capture_event();
                            return;
                        }
                    }
                    // 池 ⑨：Alt+Shift 建块要排在 dnd 候选**之前**。上面 B10 那段注释
                    // 一直写着「Alt+Shift 仍走建块；先于 dnd 候选」，实际次序却是反的：
                    // 在已选中的文本上做这个手势，按下先被 dnd 拦成拖拽候选，建块永远
                    // 轮不到（无选区时 dnd 不起，才勉强走到建块那支——同一只手勢两种
                    // 结果）。＝P307 那条"连击裁决必须在 dnd 之前"的兄弟格。
                    {
                        let mut core = self.core.borrow_mut();
                        if core.mods.contains(iced_mods_alt_shift()) {
                            let hit = core.hit_test(pos.x - bounds.x, pos.y - bounds.y);
                            core.begin_block_select(hit);
                            drop(core);
                            shell.publish(crate::Message::EditorNavChanged);
                            shell.request_redraw();
                            shell.capture_event();
                            return;
                        }
                    }
                    // P307：连击裁决——必须在 dnd 候选**之前**。双击落在已经
                    // 选中的词上（用户对同一个词再双击一次）若先被 dnd 拦下，
                    // 选词就永远不成立。Shift+点击同理先接。
                    // Alt 与 Alt+Shift 都到不了这里：前者被上面 Alt+Click 分支接走，
                    // 后者被更前面的建块分支接走（池 ⑨）。
                    {
                        let mut core = self.core.borrow_mut();
                        let hit = core.hit_test(pos.x - bounds.x, pos.y - bounds.y);
                        if core.mods.shift() {
                            core.extend_selection_to(hit);
                            drop(core);
                            shell.publish(crate::Message::EditorNavChanged);
                            shell.request_redraw();
                            shell.capture_event();
                            return;
                        } else {
                            let count = core.register_click(hit, std::time::Instant::now());
                            let selected = match count {
                                2 => core.select_word_at(hit),
                                3 => core.select_line_at(hit),
                                _ => false,
                            };
                            if selected {
                                drop(core);
                                shell.publish(crate::Message::EditorNavChanged);
                                shell.request_redraw();
                                shell.capture_event();
                                return;
                            }
                        }
                    }
                    // P135（B8）：选区内左键按下 = 拖拽候选——不动光标
                    // 不清选区；超阈值成拖拽，原地释放由 ButtonReleased
                    // 按普通点击兜底
                    {
                        let mut core = self.core.borrow_mut();
                        if core.begin_dnd_press(pos.x - bounds.x, pos.y - bounds.y) {
                            drop(core);
                            shell.capture_event();
                            return;
                        }
                    }
                    {
                        let mut core = self.core.borrow_mut();
                        let hit = core.hit_test(pos.x - bounds.x, pos.y - bounds.y);
                        // 普通点击退出块态（与单选区互斥）；B10：折叠多光标
                        // （普通点击 = 重置为单光标，主流口径）
                        core.clear_block();
                        core.collapse_multi();
                        core.end_click_drag(); // P307：单击回落逐字符拖选
                        core.note_nav_origin(); // P312：点击落点前，先记旧位置
                        core.dragging = true;
                        core.anchor = None;
                        core.cursor = hit;
                        core.break_typing(); // P37：点击落点打断组
                        core.clear_vertical_goal(); // 第 73 轮 ⑯：点击 = 非竖向操作
                    }
                    shell.publish(crate::Message::EditorNavChanged);
                    shell.request_redraw();
                    shell.capture_event();
                }
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let Some(pos) = cursor.position_over(bounds) else {
                    // P133：移出控件清悬停下划线（否则离开后残留）
                    let mut core = self.core.borrow_mut();
                    if core.link_hover.take().is_some() {
                        core.last_link_probe = None;
                        drop(core);
                        shell.request_redraw();
                    }
                    return;
                };
                let mut core = self.core.borrow_mut();

                // P53：悬停进入竖直滚动条命中区 → 提前点亮（淡出隐藏时
                // 先可见再可点）；拖拽中随移动续期，条不中途消失。
                // P54：水平条同款（命中区在下缘窄带）。
                {
                    let sb = core.vscrollbar(bounds.height);
                    let hsb = HScrollbar::measure(
                        core.hscroll_content_px(),
                        (bounds.width - core.gutter_width()).max(0.0),
                        bounds.width,
                        core.scroll_left,
                    );
                    let (local_x, local_y) = (pos.x - bounds.x, pos.y - bounds.y);
                    if sb.hits(local_x, local_y, bounds.width)
                        || hsb.hits(local_x, local_y, bounds.height)
                        || core.scrollbar_grab.is_some()
                        || core.hscrollbar_grab.is_some()
                    {
                        core.touch_scrollbar_activity();
                    }
                }

                // 垂直滚动条拖拽中：按抓取偏移反解 scroll_top
                if let Some(grab) = core.scrollbar_grab {
                    // 必须与绘制同一份几何：`range_lines = 0` 的退化档会把滚动位置
                    // 恒算成 0（＝拖到一半跳回文档顶），P272 ⑦ 在绘制侧修过的那半
                    let sb = core.vscrollbar(bounds.height);
                    core.scroll_top = sb.scroll_for_thumb_y(pos.y - bounds.y - grab);
                    core.clamp_scroll();
                    drop(core);
                    shell.request_redraw();
                    shell.capture_event();
                    return;
                }

                // 水平滚动条拖拽中（P13）：按抓取偏移反解 scroll_left。
                // P45：行程口径与钳制一致（列模型 ∪ 真实行宽）
                if let Some(grab) = core.hscrollbar_grab {
                    let hsb = HScrollbar::measure(
                        core.hscroll_content_px(),
                        (bounds.width - core.gutter_width()).max(0.0),
                        bounds.width,
                        core.scroll_left,
                    );
                    core.scroll_left = hsb.scroll_for_thumb_x(pos.x - bounds.x - grab);
                    core.clamp_scroll_horizontal();
                    drop(core);
                    shell.request_redraw();
                    shell.capture_event();
                    return;
                }

                // 第 67 轮 ⑮：列块拖拽中——更新对角（复用贴缘自动推进），
                // 与普通拖选互斥，走完即返回
                if core.block_dragging {
                    let (dx_cols, dy_lines) = core.edge_scroll_delta(
                        pos.x - bounds.x,
                        pos.y - bounds.y,
                        bounds.width,
                        bounds.height,
                    );
                    if dx_cols != 0.0 {
                        core.scroll_by_columns(dx_cols);
                    }
                    if dy_lines != 0.0 {
                        core.scroll_by_lines(dy_lines);
                    }
                    let hit = core.hit_test(pos.x - bounds.x, pos.y - bounds.y);
                    core.update_block_select(hit);
                    drop(core);
                    shell.publish(crate::Message::EditorNavChanged);
                    shell.request_redraw();
                    return;
                }

                // P133：链接悬停探测——非拖拽/非滚动条交互态才探测；
                // (line, col) 未变则跳过（探测含路径存在性 stat，鼠标移动
                // 事件高频须去抖）。跨度变化才重绘（普通悬停零重绘开销）。
                if !core.is_dragging()
                    && !core.block_dragging
                    && core.scrollbar_grab.is_none()
                    && core.hscrollbar_grab.is_none()
                {
                    let probe = core.hit_test(pos.x - bounds.x, pos.y - bounds.y);
                    if core.last_link_probe != Some((probe.line, probe.col)) {
                        core.last_link_probe = Some((probe.line, probe.col));
                        let detected = if pos.x - bounds.x < core.gutter_width() {
                            None
                        } else {
                            core.resolve_link_at(probe.line, probe.col)
                                .map(|(c0, c1, _)| (probe.line, c0, c1))
                        };
                        if core.link_hover != detected {
                            core.link_hover = detected;
                            drop(core);
                            shell.request_redraw();
                            return;
                        }
                    }
                }

                // P135：拖拽移动/复制选区——候选态超阈值成拖拽，拖拽中
                // 更新落点 + 贴缘自动推进（阈值内仍是候选，走后续路径）
                if core.dnd.is_some() && core.update_dnd(pos.x - bounds.x, pos.y - bounds.y) {
                    drop(core);
                    shell.request_redraw();
                    shell.capture_event();
                    return;
                }

                if !core.is_dragging() {
                    return;
                }
                // 打磨：拖选贴近视口上下/左右缘时自动推进视口，
                // 选区可延伸到可见范围之外（事件驱动，随鼠标移动推进）
                let (dx_cols, dy_lines) = core.edge_scroll_delta(
                    pos.x - bounds.x,
                    pos.y - bounds.y,
                    bounds.width,
                    bounds.height,
                );
                if dx_cols != 0.0 {
                    core.scroll_by_columns(dx_cols);
                }
                if dy_lines != 0.0 {
                    core.scroll_by_lines(dy_lines);
                }
                let hit = core.hit_test(pos.x - bounds.x, pos.y - bounds.y);
                // P307：双击/三击之后的拖动按整词、整行边界扩展选区。逐字符
                // 粒度（普通拖选）下 apply_click_drag 恒返回 false，原样落到
                // 下面的既有路径。
                if core.apply_click_drag(hit) {
                    drop(core);
                    shell.publish(crate::Message::EditorNavChanged);
                    shell.request_redraw();
                    return;
                }
                if core.cursor != hit {
                    // 拖选：锚点固定在按下时的位置（即移动前的光标）
                    if core.anchor.is_none() {
                        core.anchor = Some(core.cursor);
                    }
                    core.cursor = hit;
                    core.break_typing(); // P37：拖选延伸打断组
                    core.ensure_visible_pub();
                    drop(core);
                    shell.publish(crate::Message::EditorNavChanged);
                    shell.request_redraw();
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let mut core = self.core.borrow_mut();
                // 第 67 轮 ⑮：块拖拽收尾——空块自动清除，有效块保留
                core.finish_block_select();
                core.dragging = false;
                core.end_click_drag(); // P307：按词/按行粒度只活在一次按下—释放内
                core.scrollbar_grab = None;
                core.hscrollbar_grab = None;
                // P135：拖拽释放分流——拖拽中 = 执行（copy 随 Ctrl），
                // 走 apply_edit 管线；候选态 = 普通点击语义补齐
                if let Some(d) = core.dnd.take() {
                    if d.started {
                        let copy = core.mods.control();
                        drop(core);
                        shell.publish(crate::Message::Edit(EditOp::DropSelection {
                            line: d.drop.line,
                            col: d.drop.col,
                            copy,
                        }));
                        shell.publish(crate::Message::EditorNavChanged);
                        shell.request_redraw();
                        shell.capture_event();
                    } else {
                        core.cursor = d.drop;
                        core.anchor = None;
                        core.break_typing();
                        core.clear_vertical_goal();
                        drop(core);
                        shell.publish(crate::Message::EditorNavChanged);
                        shell.request_redraw();
                        shell.capture_event();
                    }
                }
            }
            // P135：非左键按下取消拖拽会话（右键菜单/中键不与拖拽并存）。
            // P308：右键同时就地弹正文上下文菜单——锚点用窗口系绝对坐标，
            // 与标签右键菜单同一套钳制逻辑。
            iced::Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                let right = matches!(*button, mouse::Button::Right);
                {
                    let mut core = self.core.borrow_mut();
                    core.cancel_dnd();
                    // 右键落在正文上 = 正文是要操作的对象（焦点随之归属）
                    if right {
                        core.pointer_focus(cursor.position_over(bounds).is_some());
                    }
                }
                if right && cursor.position_over(bounds).is_some() {
                    if let Some(p) = cursor.position() {
                        shell.publish(crate::Message::EditorContextMenu(p.x, p.y));
                        shell.capture_event();
                    }
                }
            }
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if !cursor.is_over(bounds) {
                    return;
                }
                // P48：Ctrl+滚轮 = 正文字号缩放（P36 设计口径的落地：只动
                // 文件内容，UI 控件字号固定）。经 FontSizeDelta 走应用层的
                // clamp/当前页生效/落盘链路，与设置面板步进同一手感
                // （FONT_ZOOM_STEP）；触控板 Pixels 增量按行高折算累积，
                // 满一格发一步。事件捕获，不再参与滚动。
                if self.core.borrow().mods.control() {
                    let lh = self.core.borrow().line_height().max(1e-3);
                    let (lines, is_pixels) = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => (*y, false),
                        mouse::ScrollDelta::Pixels { y, .. } => (*y / lh, true),
                    };
                    let (accum, step) = wheel_zoom_step(self.zoom_accum, lines, is_pixels);
                    self.zoom_accum = accum;
                    if step != 0.0 {
                        // P134（C7）：Ctrl+滚轮改走「当前页覆盖」语义——
                        // 全局默认由设置面板步进器承担，不再被缩放改写
                        shell.publish(crate::Message::TabFontSizeDelta(
                            FONT_ZOOM_STEP * step.signum(),
                        ));
                    }
                    shell.request_redraw();
                    shell.capture_event();
                    return;
                }
                // P3：winit 0.30 Windows 上滚轮上推上报 LineDelta(y=+1)，其 changelog
                // 明确「positive Y means moving the content down」（视口向文档头走）；
                // scroll_by_lines 内部已是 scroll_top -= lines，这里再取负就会方向反转。
                // P13：Shift+滚轮改走横向（Windows 惯例，winit 不代做换轴，
                // 修饰键靠 KeyModifiersChanged 维护的最近状态）；触控板的
                // 原生横向分量（x≠0）也直接横滚。
                let (dx_cols, dy_lines, shift) = {
                    let core = self.core.borrow();
                    match delta {
                        mouse::ScrollDelta::Lines { x, y } => (
                            *x * SCROLL_LINES_PER_NOTCH,
                            *y * SCROLL_LINES_PER_NOTCH,
                            core.mods.shift(),
                        ),
                        mouse::ScrollDelta::Pixels { x, y } => (
                            *x / core.char_width().max(1e-3),
                            *y / core.line_height().max(1e-3),
                            core.mods.shift(),
                        ),
                    }
                };
                if shift {
                    self.core.borrow_mut().scroll_by_columns(dy_lines);
                } else {
                    let mut core = self.core.borrow_mut();
                    if dx_cols != 0.0 {
                        core.scroll_by_columns(dx_cols);
                    }
                    core.scroll_by_lines(dy_lines);
                }
                shell.request_redraw();
                shell.capture_event();
            }

            // 输入法：组字过程（预编辑串内联显示）与上屏。
            // P2：事件会被广播给所有控件，只有本控件持有焦点时才消费并捕获；
            // 否则原样放行，让真正持有焦点的控件（查找框等）处理。
            iced::Event::InputMethod(input_method::Event::Preedit(content, _range)) => {
                if self.core.borrow_mut().ime_preedit(content.clone()) {
                    shell.request_redraw();
                    shell.capture_event();
                }
            }
            iced::Event::InputMethod(input_method::Event::Commit(text)) => {
                match self.core.borrow_mut().ime_commit(text) {
                    ImeCommit::Ignored => {} // 焦点在别处：不捕获
                    ImeCommit::Consumed(inserted) => {
                        // 统一走应用层编辑入口：获得加载期守卫（active_load）
                        // 与置脏/撤销语义；不再直接 insert_str 绕过 apply_edit
                        if let Some(text) = inserted {
                            shell.publish(crate::Message::Edit(EditOp::InsertText(text)));
                        }
                        shell.request_redraw();
                        shell.capture_event();
                    }
                }
            }
            _ => {}
        }
    }

    /// P133：指针手势——悬停链接 = 手型（优先级最高），正文 = 文本 I 型
    /// （iced 默认 None；主流编辑器同款 affordance）。
    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        if let Some(pos) = cursor.position_over(bounds) {
            let core = self.core.borrow();
            // P135：拖拽中 = 抓取手势（优先级最高）
            if core.dnd.as_ref().is_some_and(|d| d.started) {
                return mouse::Interaction::Grabbing;
            }
            // 链接悬停：手型（行号栏内不算——那里没有链接）
            if core.link_hover.is_some() && pos.x - bounds.x >= core.gutter_width() {
                return mouse::Interaction::Pointer;
            }
            // 滚动条命中区的光标语义要与按下/拖拽同一份几何，否则死区里
            // 「条看得见、指针是 I 型、点下去落到正文」三件事会同时成立
            let sb = core.vscrollbar(bounds.height);
            // 滚动条上：拖拽中给 Grabbing，悬停给 Grab；正文仍是文本光标
            if sb.hits(pos.x - bounds.x, pos.y - bounds.y, bounds.width) {
                return if core.scrollbar_grab.is_some() {
                    mouse::Interaction::Grabbing
                } else {
                    mouse::Interaction::Grab
                };
            }
            // 水平滚动条（P13）同款指针语义（行程口径见拖拽路径）
            let hsb = HScrollbar::measure(
                core.hscroll_content_px(),
                (bounds.width - core.gutter_width()).max(0.0),
                bounds.width,
                core.scroll_left,
            );
            if hsb.hits(pos.x - bounds.x, pos.y - bounds.y, bounds.height) {
                return if core.hscrollbar_grab.is_some() {
                    mouse::Interaction::Grabbing
                } else {
                    mouse::Interaction::Grab
                };
            }
        }
        if cursor.is_over(bounds) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::None
        }
    }
}

/// Alt+Shift 修饰组合（第 67 轮 ⑮ 列块拖拽的触发判定）。
fn iced_mods_alt_shift() -> iced::keyboard::Modifiers {
    iced::keyboard::Modifiers::ALT | iced::keyboard::Modifiers::SHIFT
}

#[cfg(test)]
mod indent_i3_tests;
#[cfg(test)]
mod tests;
