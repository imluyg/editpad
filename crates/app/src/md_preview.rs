use super::*;
// `column!` 宏在 glob 链与宏前奏之间有歧义（E0659 实测），需本文件
// 显式导入消歧（settings_ui.rs 同款先例；main.rs 枢纽组不 export column）。
use iced::widget::column;
use iced::widget::text::{Fragment, Rich, Span as TextSpan};
use std::path::Path;
// 链接点击的目标类型与正文链接共用一套（main.rs 枢纽组不含它，故显式导入；
// 见 `crate::editor::links`）。
use crate::editor::LinkTarget;

use editpad_core::markdown::{MdAlign, MdBlock, MdSpan};
use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse;
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree};
use iced::advanced::{Clipboard, Shell};
use iced::Event;

/// 预览的配色：全部从主题 palette 派生（浅/深两套都能读，改主题不瞎）。
///
/// 改前三处颜色是写死的浅色主题字面量（`[0.12,0.36,0.6]` 等），深色主题下
/// 代码段与引用几乎看不见——与 `popup_card_style`（chrome.rs）同一口径重写。
pub(crate) struct MdInk {
    text: Color,
    code: Color,
    code_bg: Color,
    quote: Color,
    link: Color,
    box_border: Color,
    /// 高对比度：预览不用淡化/混色与语法色，只用系统前景与背景。
    high_contrast: bool,
}

impl MdInk {
    fn of(theme: Theme) -> Self {
        let p = theme.palette();
        if matches!(theme, Theme::Custom(_)) {
            return Self {
                text: p.text,
                code: p.text,
                code_bg: p.background,
                quote: p.text,
                link: p.primary,
                box_border: p.text,
                high_contrast: true,
            };
        }
        Self {
            text: p.text,
            code: mix(p.text, p.primary, 0.6),
            code_bg: mix(p.background, p.text, 0.07),
            quote: mix(p.text, p.background, 0.3),
            link: p.primary,
            box_border: mix(p.background, p.text, 0.18),
            high_contrast: false,
        }
    }
}

/// 按系数 `t` 混两色（0＝全 a，1＝全 b）。
fn mix(a: Color, b: Color, t: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
}

/// 把解析出的块级元素排成**会换行**的只读预览列（滚动容器包裹）。
///
/// O-6：收已解析的块表而非源文本——解析结果的缓存归调用方（见
/// `App::md_preview_cache`），本函数只负责每帧重建 widget 树（即时模式本就
/// 每帧重建）。
///
/// 排版改走 `Rich`（一段落＝一个富文本段）：改前每个块排成 `row![]`，块内
/// 每个样式段是**独立的 text 控件**——一段里只要出现行内标记，后面的段就拿
/// 不到宽度（实测 1280 宽视口下整列只按内容自然宽收缩、每块恒一行 19.5px，
/// 长段落直接横着跑出窗口）。Rich 让所有段在同一段落里流动并按词换行。
///
/// `font_size` = 当前正文字号：预览排版随 Ctrl+滚轮缩放（P36 口径：
/// 预览属文件内容渲染故跟随；工具栏等 UI 控件不跟随）。
/// `base` = 正文字形族（P34）；**代码段与代码块恒用等宽族**——比例字体的
/// 代码块失去对齐，这不是「随设置切换」该覆盖的范围。
/// `doc_dir` = 当前页所在目录，用于解析相对路径链接（`[图](./a.png)`）。
/// `block_cache` = **按块**复用的上一帧树（见下面的复用说明）。
/// `render` = 本帧的渲染上下文戳（[`md_render_stamp`]）：块指纹只数内容，
/// 上下文换了必须把整份旧树作废（P468），否则换主题那一帧是空转。
// 参数就是这份渲染上下文（块表＋字号／字体／配色／文档目录／上下文戳／块缓存／文案），
// 与下面 `build_block` 同形。本仓对"渲染上下文就是这么多参数"的既有处理是先例那样的
// `#[allow(clippy::too_many_arguments)]`（`build_block` 与 `editor::view` 里那几个绘制函数），
// 这里加 `render` 一维后越过阈值，沿同一处理而不是把上下文塞进元组凑数。
/// 预览滚动容器的稳定 Id（大纲/锚点滚动操作按它定位）。
pub(crate) const MD_PREVIEW_SCROLL_ID: &str = "md-preview-scroll";
/// 窗口窄于此宽度时让出大纲列，优先保证正文/预览的可读宽度。
pub(crate) const MD_OUTLINE_MIN_WIDTH: f32 = 960.0;

/// 围栏语言选择面板：`(写进围栏的 token, 面板显示名)`。所有 token 必须能被
/// `editpad_core::resolve_fence_language` 认出（回归逐项验证）。
pub(crate) const MD_CODE_LANGUAGES: &[(&str, &str)] = &[
    ("rust", "Rust"),
    ("python", "Python"),
    ("javascript", "JavaScript"),
    ("json", "JSON"),
    ("yaml", "YAML"),
    ("toml", "TOML"),
    ("xml", "XML"),
    ("html", "HTML"),
    ("css", "CSS"),
    ("bash", "Bash"),
    ("shell", "Shell"),
    ("powershell", "PowerShell"),
    ("sql", "SQL"),
    ("c", "C"),
    ("cpp", "C++"),
    ("java", "Java"),
    ("go", "Go"),
    ("ruby", "Ruby"),
    ("php", "PHP"),
    ("lua", "Lua"),
    ("dockerfile", "Dockerfile"),
    ("makefile", "Makefile"),
    ("markdown", "Markdown"),
    ("diff", "Diff"),
    ("ini", "INI"),
    ("log", "Log"),
];
pub(crate) const MD_OUTLINE_WIDTH: f32 = 160.0;

/// 当前预算内实际会排进预览的块数（大纲与锚点都只看这一段）。
pub(crate) fn md_preview_fit_count(blocks: &[MdBlock]) -> usize {
    md_preview_fit(blocks, md_preview_budget())
        .0
        .min(blocks.len())
}

/// 顶层标题索引，只覆盖实际显示的预算内块。
pub(crate) fn md_preview_headings(blocks: &[MdBlock]) -> Vec<editpad_core::md_outline::MdHeading> {
    let fit = md_preview_fit_count(blocks);
    editpad_core::md_outline::heading_anchors(&blocks[..fit])
}

/// 锚点集合的渲染上下文指纹：增删标题/改 slug 时必须让含锚点链接的块重新建树。
pub(crate) fn md_outline_stamp(headings: &[editpad_core::md_outline::MdHeading]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for item in headings {
        item.slug.hash(&mut h);
    }
    h.finish()
}

/// 大纲里的标题按显示宽度截断（CJK/全角按 2 列），超宽加省略号。
pub(crate) fn md_outline_title(title: &str, max_cols: usize) -> String {
    let mut used = 0usize;
    let mut out = String::new();
    for c in title.chars() {
        let w = if c.is_ascii() { 1 } else { 2 };
        if used + w + 1 > max_cols {
            out.push('…');
            return out;
        }
        used += w;
        out.push(c);
    }
    out
}

#[derive(Default)]
struct MdGeometryInner {
    offsets: Vec<f32>,
    fit: usize,
    scroll_y: f32,
    max_scroll: f32,
}

/// 预览顶层块布局后的 y 坐标（由 `MdBlockProbe` 每次布局写入）。
#[derive(Clone, Default)]
pub(crate) struct MdGeometry(std::rc::Rc<std::cell::RefCell<MdGeometryInner>>);

impl std::fmt::Debug for MdGeometry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MdGeometry({} 块)", self.0.borrow().offsets.len())
    }
}

impl MdGeometry {
    fn store(&self, node: &layout::Node, fit: usize) {
        let offsets: Vec<f32> = node
            .children()
            .iter()
            .take(fit)
            .map(|child| child.bounds().y.max(0.0))
            .collect();
        let mut inner = self.0.borrow_mut();
        inner.offsets = offsets;
        inner.fit = fit;
    }
    /// 记录预览当前滚动位置与最大可滚距离（由 scrollable 的 on_scroll 回传）。
    pub(crate) fn set_scroll(&self, y: f32, max_scroll: f32) {
        if !y.is_finite() || !max_scroll.is_finite() {
            return;
        }
        let mut inner = self.0.borrow_mut();
        inner.scroll_y = y.max(0.0);
        inner.max_scroll = max_scroll.max(0.0);
    }
    pub(crate) fn fit(&self) -> usize {
        self.0.borrow().fit
    }
    pub(crate) fn offset(&self, block: usize) -> Option<f32> {
        self.0.borrow().offsets.get(block).copied()
    }
}

/// 当前应高亮的大纲项下标：滚动位置所在的最后一个标题；滚到底时选最后一个，
/// 让末尾因内容不足而无法顶到视口上沿的标题也能被标出。
pub(crate) fn md_outline_active(
    headings: &[editpad_core::md_outline::MdHeading],
    geometry: &MdGeometry,
) -> Option<usize> {
    if headings.is_empty() {
        return None;
    }
    let inner = geometry.0.borrow();
    if inner.max_scroll > 0.5 && inner.scroll_y >= inner.max_scroll - 0.5 {
        return Some(headings.len() - 1);
    }
    let mut active = 0usize;
    for (i, h) in headings.iter().enumerate() {
        match inner.offsets.get(h.block).copied() {
            Some(y) if y <= inner.scroll_y + 1.0 => active = i,
            Some(_) => break,
            None => {}
        }
    }
    Some(active)
}

/// 透传布局的探针：只记录 column 直接子块的 y，不改绘制/事件/缓存。
struct MdBlockProbe {
    inner: Element<'static, Message>,
    geometry: MdGeometry,
    fit: usize,
}

impl MdBlockProbe {
    fn new(inner: Element<'static, Message>, fit: usize, geometry: MdGeometry) -> Self {
        Self {
            inner,
            geometry,
            fit,
        }
    }
}

impl widget::Widget<Message, Theme, iced::Renderer> for MdBlockProbe {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.inner.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner.as_widget()));
    }
    fn size(&self) -> iced::Size<iced::Length> {
        self.inner.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self
            .inner
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        self.geometry.store(&node, self.fit);
        node
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.inner
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation)
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        self.inner.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        )
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.inner.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.inner.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        )
    }
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn markdown_preview_element(
    blocks: &[MdBlock],
    font_size: f32,
    base: Font,
    theme: Theme,
    doc_dir: Option<&Path>,
    render: u64,
    block_cache: &MdBlockCacheSlot,
    trunc_template: &'static str,
    doc_bytes: usize,
    geometry: &MdGeometry,
    copy_label: &'static str,
) -> Element<'static, Message> {
    // 自定义高对比度主题也按实际前后景亮度判定明暗，不能只看内置枚举。
    let dark = crate::editor::luminance(theme.palette().text)
        > crate::editor::luminance(theme.palette().background);
    let ink = MdInk::of(theme);
    // 整次建树共享一份着色额度（见 `MdColorBudget`）
    let color_budget = MdColorBudget(std::cell::Cell::new(MD_COLOR_LINE_BUDGET));
    note_build();
    // 预览字号相对正文默认 16px 的既有比例
    let scaled = |px: f32| px * (font_size / 16.0);

    // 第 318 轮：**整篇都排**这件事的价钱量出来了——布局一份 `Rich` 约花 0.2 MB／KB
    // 正文（691 KB 的台账＝161 MB、首帧约 1.4 s），且约 95% 落在 `layout` 里。
    // 所以先按**正文字节额度**裁一刀：额度外的块根本不建树，末尾挂一行提示
    // （先例＝同文件的 `MD_COLOR_LINE_BUDGET`，那份按行给额度，这份按字节给）。
    let (fit, used, _parsed_total) = md_preview_fit(blocks, md_preview_budget());
    let shown = &blocks[..fit];
    let anchors: std::collections::HashSet<String> = md_preview_headings(blocks)
        .into_iter()
        .map(|h| h.slug)
        .collect();

    // ── 按块复用（P412）────────────────────────────────────────────────────
    // 外层整棵树的缓存（`App::md_preview_tree`）只管"内容没变的帧"；换版那一帧
    // 以前总是整棵重建，实测成本随**块数**走（README×10＝1421 块 133 ms；
    // 1500 个小代码块 347 ms）。这里再叠一层按块缓存：块的内容指纹没变就直接
    // 复用上一帧那一棵（`MdCached` 包住，widget 实例跨帧存活 ⇒ 里面的 `Rich`
    // 排版缓存也活着），只有指纹变了的区间才重建。
    // 前后各裁一段公共区：在文末敲一个字 ⇒ 只有那一个块重建；插入一个新块会让
    // 下标整体右移，但**从尾部数过来的公共后缀**仍然对得上，所以也不会全重建。
    // P468：渲染上下文（主题／字号／字形族／链接目录／截断文案）换了 ⇒ 旧树整份作废。
    // 内容指纹只数正文，而 `build_block` 把上面那些都烘进了 widget 实例；不查这一维，
    // 换主题那一帧虽然重进本函数却一个块都不重建＝空转，屏上仍是旧色旧字号。
    {
        let mut held = block_cache.0.borrow_mut();
        if held.0 != Some(render) {
            held.0 = Some(render);
            held.1.clear();
        }
    }
    let fps: Vec<u64> = shown.iter().map(md_block_fingerprint).collect();
    let mut next: Vec<MdBlockRow> = Vec::with_capacity(blocks.len());
    {
        let guard = block_cache.0.borrow();
        let old = guard.1.as_slice();
        let mut lo = 0usize;
        while lo < fps.len() && lo < old.len() && old[lo].0 == fps[lo] {
            lo += 1;
        }
        let mut hi = 0usize;
        while hi + lo < fps.len()
            && hi + lo < old.len()
            && old[old.len() - 1 - hi].0 == fps[fps.len() - 1 - hi]
        {
            hi += 1;
        }
        let suffix = fps.len() - hi; // 尾段在 fps 里的起点
                                     // 按**文档顺序**走，而不是「先拷前缀、再建中段、再拷后缀」：着色额度
                                     // 是有顺序的消耗品——复用的块不重建、也不领额度，但它屏上那几行已经
                                     // 着色，必须照样记回去。否则只重建中段时那个块拿到满额度，整篇着色
                                     // 行数顶破上限，且与「整篇重建」的产出色数不一致（换主题一趟就变样）。
        for i in 0..fps.len() {
            let reuse = if i < lo {
                Some(i)
            } else if i >= suffix {
                Some(old.len() - hi + (i - suffix))
            } else {
                None
            };
            if let Some(index) = reuse {
                let (fingerprint, tree, spent) = &old[index];
                color_budget.charge(*spent);
                next.push((*fingerprint, tree.clone(), *spent));
            } else {
                let before = color_budget.remaining();
                let tree: MdTree = Rc::new(std::cell::RefCell::new(Some(build_block(
                    &shown[i],
                    &scaled,
                    base,
                    &ink,
                    dark,
                    doc_dir,
                    &color_budget,
                    None,
                    copy_label,
                    &anchors,
                ))));
                next.push((fps[i], tree, before - color_budget.remaining()));
            }
        }
    }
    block_cache.0.borrow_mut().1 = next.clone();

    let mut col = column![].spacing(10).padding(14);
    for (_, tree, _) in next {
        col = col.push(Element::new(MdCached::new(tree)));
    }
    // 额度用尽：把"没画完"这件事**说出来**——静默截断会被当成预览坏了。
    if fit < blocks.len() {
        let note = md_preview_trunc_note(trunc_template, used, doc_bytes);
        let note_el: Element<'static, Message> = md_paragraph(
            vec![plain_span(Fragment::Owned(note), base, Some(ink.quote))],
            scaled(15.0),
            Alignment::Center,
        )
        .into();
        col = col.push(note_el);
    }
    let probed = Element::new(MdBlockProbe::new(col.into(), fit, geometry.clone()));
    scrollable(container(probed).width(Fill))
        .id(MD_PREVIEW_SCROLL_ID)
        .height(Fill)
        .on_scroll(|viewport| {
            let offset = viewport.absolute_offset();
            Message::MdPreviewScrolled {
                y: offset.y,
                max_y: (viewport.content_bounds().height - viewport.bounds().height).max(0.0),
            }
        })
        .into()
}

/// 列表项行首那个**记号**：勾选框与序号**都要**。
///
/// 改前这是一份 `match (task, order)`，把 `task` 排在 `order` 前面 ⇒
/// `1. [x] 第一项` 在预览里只剩 `☑ 第一项`，一列没有号的框（真窗口眼验抓到的）。
/// GFM 的口径是「有序列表项里带任务框」，两件事各占一格：GitHub 画成 `1. ☑ 第一项`。
/// 无序项仍是 `• `／`☐ `，任务框顶掉圆点而不顶掉序号。
pub(crate) fn list_marker(task: Option<bool>, order: Option<usize>) -> String {
    let check = match task {
        Some(true) => "☑ ",
        Some(false) => "☐ ",
        None => "",
    };
    match order {
        Some(n) => format!("{n}. {check}"),
        None if !check.is_empty() => check.to_owned(),
        None => "• ".to_owned(),
    }
}

/// 一个块 → 一棵独立的 widget 树（按块缓存的最小单位，见
/// [`markdown_preview_element`] 里的复用说明）。
///
/// `tint` ＝这一块的正文着色（引用块内部传 `ink.quote`，其余 `None`＝主题墨色）。
/// 递归用：引用块内部现在是**块**，每块都要带着引用的颜色再走一遍这里。
// 参数就是这份渲染上下文（字号／字体／配色／文档目录／着色额度／引用色），与
// `editor::view` 里那几个绘制函数同形——本仓已有 `#[allow(clippy::too_many_arguments)]` 的先例。
#[allow(clippy::too_many_arguments)]
fn build_block(
    block: &MdBlock,
    scaled: &dyn Fn(f32) -> f32,
    base: Font,
    ink: &MdInk,
    dark: bool,
    doc_dir: Option<&Path>,
    color_budget: &MdColorBudget,
    tint: Option<Color>,
    copy_label: &'static str,
    anchors: &std::collections::HashSet<String>,
) -> Element<'static, Message> {
    note_block_build();
    let prose = scaled(15.0);
    match block {
        MdBlock::Heading { level, spans } => {
            let px = match level {
                1 => scaled(26.0),
                2 => scaled(23.0),
                3 => scaled(20.0),
                4 => scaled(18.0),
                5 => scaled(17.0),
                _ => scaled(16.0),
            };
            md_paragraph(
                to_text_spans(spans, base, ink, true, tint, doc_dir, anchors),
                px,
                Alignment::Start,
            )
            .into()
        }
        MdBlock::Paragraph { spans } => md_paragraph(
            to_text_spans(spans, base, ink, false, tint, doc_dir, anchors),
            prose,
            Alignment::Start,
        )
        .into(),
        MdBlock::ListItem {
            order,
            indent,
            task,
            spans,
            source_line,
        } => {
            let indent_px = (*indent as f32).min(6.0) * scaled(16.0);
            let body = md_paragraph(
                to_text_spans(spans, base, ink, false, tint, doc_dir, anchors),
                prose,
                Alignment::Start,
            );
            let inner: Element<'static, Message> = match (*task, *source_line) {
                (Some(done), Some(line)) => {
                    // 真实可点的复选框：消息携带原始行号与期望状态，执行前再校验。
                    let glyph = if done { "☑" } else { "☐" };
                    let check = button(text(glyph).size(prose).font(base).color(if done {
                        ink.link
                    } else {
                        ink.quote
                    }))
                    .padding([0, 3])
                    .style(crate::chrome_styles::chrome_button_style)
                    .on_press(Message::Edit(
                        crate::editor::EditOp::MarkdownTaskAt {
                            line,
                            expected: done,
                        },
                    ));
                    let mut r = row![].spacing(2).align_y(Alignment::Start);
                    if let Some(n) = order {
                        r = r.push(text(format!("{n}. ")).size(prose).font(base));
                    }
                    r = r.push(check);
                    r = r.push(Element::from(body));
                    r.width(Fill).into()
                }
                _ => {
                    let marker = list_marker(*task, *order);
                    let mut line = vec![plain_span(Fragment::Owned(marker), base, None)];
                    line.extend(to_text_spans(
                        spans, base, ink, false, tint, doc_dir, anchors,
                    ));
                    md_paragraph(line, prose, Alignment::Start).into()
                }
            };
            if indent_px == 0.0 {
                inner
            } else {
                container(inner)
                    .padding(Padding::from([0.0, indent_px]))
                    .into()
            }
        }
        MdBlock::Quote { depth, blocks } => {
            // 深度条挨着排（"▌▌ "），中间不空格——空一格读起来像两段引用。
            // 内部现在是**块**：每一块前面各挂自己的那根条，并且都带着引用的墨色
            // （`tint`），所以引用里的列表项／标题既不再是记号原文，也不会掉回正文颜色。
            let bar = format!("{} ", "▌".repeat(*depth));
            let inner_tint = tint.or(Some(ink.quote));
            let mut col = column![].spacing(2);
            for inner in blocks {
                let lead = md_paragraph(
                    vec![plain_span(
                        Fragment::Owned(bar.clone()),
                        base,
                        Some(ink.quote),
                    )],
                    prose,
                    Alignment::Start,
                )
                .width(iced::Length::Shrink);
                col = col.push(
                    row![
                        lead,
                        // 内部块吃掉剩余宽度（`Element` 自己没有 `.width`，套一层容器）
                        Element::from(
                            container(build_block(
                                inner,
                                scaled,
                                base,
                                ink,
                                dark,
                                doc_dir,
                                color_budget,
                                inner_tint,
                                copy_label,
                                anchors,
                            ))
                            .width(Fill),
                        )
                    ]
                    .spacing(2),
                );
            }
            col.into()
        }
        MdBlock::CodeBlock { lines, lang } => {
            let body = Rich::with_spans(code_block_spans_with(
                lines,
                lang.as_deref(),
                base,
                dark,
                color_budget,
                ink.high_contrast.then_some(ink.text),
            ))
            .size(scaled(14.0))
            .width(Fill)
            // 代码不该把整词推到下一行：长 token 按字形断开
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph);
            let bg = ink.code_bg;
            let border = ink.box_border;
            // 代码正文的规范复制载荷：非空块末尾补一个换行（与主流 Markdown 复制一致）。
            let mut copy_text = lines.join("\n");
            if !copy_text.is_empty() {
                copy_text.push('\n');
            }
            let header = row![
                text(lang.clone().unwrap_or_else(|| "text".to_owned()))
                    .size(scaled(12.0))
                    .font(base)
                    .color(ink.quote),
                iced::widget::space().width(Fill),
                button(text(copy_label).size(scaled(12.0)).font(base))
                    .padding([1, 6])
                    .style(crate::chrome_styles::chrome_button_style)
                    .on_press(Message::MdCopyCode(copy_text)),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .width(Fill);
            let inner = column![header, body].spacing(4).width(Fill);
            container(inner)
                .padding([6, 10])
                .width(Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(bg)),
                    border: Border {
                        color: border,
                        width: 1.0,
                        radius: Radius::from(4.0),
                    },
                    ..container::Style::default()
                })
                .into()
        }
        MdBlock::Table {
            align,
            header,
            rows,
        } => {
            // 列宽按内容的最大显示宽度给受限权重（1–8）：短列不浪费、长列多占。
            let cols = header
                .len()
                .max(rows.iter().map(Vec::len).max().unwrap_or(0));
            let cell_w = |cell: &Vec<MdSpan>| -> usize {
                cell.iter()
                    .map(|s| {
                        s.text
                            .chars()
                            .map(|c| if c.is_ascii() { 1 } else { 2 })
                            .sum::<usize>()
                    })
                    .sum()
            };
            let weights: Vec<u16> = (0..cols)
                .map(|c| {
                    let w = header.get(c).map(cell_w).unwrap_or(0).max(
                        rows.iter()
                            .filter_map(|r| r.get(c))
                            .map(cell_w)
                            .max()
                            .unwrap_or(0),
                    );
                    ((w / 6).clamp(1, 8)) as u16
                })
                .collect();
            let mut table = column![].spacing(2);
            table = table.push(md_table_row(
                header,
                align,
                &weights,
                base,
                ink,
                doc_dir,
                scaled(15.0),
                true,
                anchors,
            ));
            for row_cells in rows {
                table = table.push(md_table_row(
                    row_cells,
                    align,
                    &weights,
                    base,
                    ink,
                    doc_dir,
                    scaled(15.0),
                    false,
                    anchors,
                ));
            }
            table.into()
        }
        MdBlock::Rule => rule::horizontal(2).into(),
        MdBlock::Footnotes { items } => {
            // 注脚区一条一行，行首的上标编号与正文里那个标记同源（`superscript_digits`）
            let mut col = column![].spacing(2);
            for note in items {
                let mut line = vec![plain_span(
                    Fragment::Owned(format!(
                        "{} ",
                        editpad_core::markdown::superscript_digits(note.number)
                    )),
                    base,
                    Some(ink.quote),
                )];
                line.extend(to_text_spans(
                    &note.spans,
                    base,
                    ink,
                    false,
                    None,
                    doc_dir,
                    anchors,
                ));
                col = col.push(md_paragraph(line, prose, Alignment::Start));
            }
            col.into()
        }
    }
}

/// 块的**内容指纹**：同一篇里内容没变的块复用上一帧那棵树。
fn md_block_fingerprint(block: &MdBlock) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    block.hash(&mut h);
    h.finish()
}

/// 截断提示那一行的文案（P454 从 `markdown_preview_element` 里提出来，好单测）。
///
/// `{A}` = 额度内**真排了多少正文**（块表字节）；`{B}` = **本档的磁盘字节数**
/// ——后者在"只解析前缀"之后不能再用块表总和（会系统性偏小），而用户读这句
/// 话时想问的正是"这文件多大"。两个数都是 O(1) 就能拿到，不依赖解析。
pub(crate) fn md_preview_trunc_note(template: &str, used: usize, doc_bytes: usize) -> String {
    let kb = |n: usize| format!("{} KB", n.div_ceil(1024));
    template
        .replace("{A}", &kb(used))
        .replace("{B}", &kb(doc_bytes))
}

/// 预览一次最多排多少**正文字节**（第 318 轮现量：布局成本约 0.2 MB／KB 正文，
/// 691 KB 的台账开一次预览＝161 MB、首帧约 1.4 s）。额度外的块**不建树**，
/// 末尾挂一行 `Key::MdPreviewTruncated` 提示。与 `MD_COLOR_LINE_BUDGET` 同一族。
pub(crate) const MD_PREVIEW_TEXT_BUDGET: usize = 96 * 1024;

/// 预览解析的**源文本**上限＝额度的倍数（P454）。
///
/// 建树只用到额度内的块，所以整篇物化 + 整篇解析都是白付：第 412 轮量到
/// 10 MB 档整篇解析 release **227 ms**、161 MB 档按同系数外推约 3.6 s，而
/// 96 KB 额度的块表在第 1 MB 左右就已经装满了。渲染文本字节 ≤ 源文本字节
/// （Markdown 记号会被吃掉），实测 1 MB 源 ≈ 578 KB 渲染文本（≈0.55），故取
/// **8×** 额度＝768 KB 源文本，等于给"渲染文本 ≥ 1/8 源文本"留足余量。
pub(crate) const MD_PREVIEW_SOURCE_FACTOR: usize = 8;

/// 本帧预览**最多解析多少源字节**（P454）。测试构建可拧额度，故这里跟着走。
pub(crate) fn md_preview_source_cap() -> usize {
    md_preview_budget().saturating_mul(MD_PREVIEW_SOURCE_FACTOR)
}

/// 预览要解析的源文本：文档不超过额度上限就整篇给（与改前逐字相同），
/// 超过就只取前 `cap` 字节对应的那截（按字符边界切）。
pub(crate) fn md_preview_source(doc: &editpad_core::Document, cap: usize) -> String {
    if doc.text_len_bytes() <= cap {
        doc.to_text()
    } else {
        doc.slice_text(0, doc.byte_to_char(cap))
    }
}

#[cfg(test)]
thread_local! {
    /// 测试里把额度调小／调大，让"截断发生了没有"能被**确定性地**盯住——
    /// 不靠造 100 KB 的夹具（同 `MD_SWAP_WINDOW_MS` 的口径）。用例结束要还原。
    pub(crate) static MD_PREVIEW_BUDGET_BYTES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MD_PREVIEW_TEXT_BUDGET) };
}

/// 当前生效的预览额度（测试可拧）。
fn md_preview_budget() -> usize {
    #[cfg(test)]
    let budget = MD_PREVIEW_BUDGET_BYTES.with(|c| c.get());
    #[cfg(not(test))]
    let budget = MD_PREVIEW_TEXT_BUDGET;
    budget
}

/// 一个块落着的**正文字节**（引用块与表格要往里走；代码块算每一行）。
fn md_block_text_len(block: &MdBlock) -> usize {
    let spans = |list: &Vec<editpad_core::markdown::MdSpan>| -> usize {
        list.iter().map(|s| s.text.len()).sum()
    };
    match block {
        MdBlock::Heading { spans: s, .. } | MdBlock::Paragraph { spans: s } => spans(s),
        MdBlock::ListItem { spans: s, .. } => spans(s),
        MdBlock::Quote { blocks, .. } => blocks.iter().map(md_block_text_len).sum(),
        MdBlock::CodeBlock { lang, lines } => {
            lang.as_ref().map(String::len).unwrap_or(0)
                + lines.iter().map(String::len).sum::<usize>()
        }
        MdBlock::Table { header, rows, .. } => {
            header.iter().map(spans).sum::<usize>()
                + rows
                    .iter()
                    .map(|r| r.iter().map(spans).sum::<usize>())
                    .sum::<usize>()
        }
        MdBlock::Footnotes { items } => items.iter().map(|i| spans(&i.spans)).sum(),
        MdBlock::Rule => 0,
    }
}

/// 额度内排得下**前几个块**：`(块数, 已排字节, 全文字节)`。
///
/// 两条边界都是现量逼出来的：
/// * **至少排一个块**——整页空白比截断更糟（用户会以为预览坏了）；
/// * **使累计到达额度的那一块也照排**——HANDOFF.md 的第二块（§0 那一行 82K 字符）自己
///   就有约 246 KB，若"一超就不排"，96 KB 的额度下预览只剩一个标题＝等于没有。
///   ⇒ 代价上界是「额度 ＋ 一块」，不是「额度」。
///
/// 全文字节要过完所有块才算得出（提示行里要报"本档多大"，中途 break 就会报错数）。
pub(crate) fn md_preview_fit(blocks: &[MdBlock], budget: usize) -> (usize, usize, usize) {
    let lens: Vec<usize> = blocks.iter().map(md_block_text_len).collect();
    let total: usize = lens.iter().sum();
    let mut used = 0usize;
    let mut fit = 0usize;
    for len in &lens {
        used += len;
        fit += 1;
        // 累计**首次到达**额度就收手，而到达的那一块已经算在里面
        // ⇒ 额度为 0 时也只排一块；额度大到装得下全文则一路排完
        if used >= budget {
            break;
        }
    }
    (fit, used, total)
}

/// 一行表格：按列的填充权重分配宽度、按分隔行的 `:---:` 对齐，表头整行带底色。
#[allow(clippy::too_many_arguments)]
fn md_table_row(
    cells: &[Vec<MdSpan>],
    align: &[MdAlign],
    weights: &[u16],
    base: Font,
    ink: &MdInk,
    doc_dir: Option<&Path>,
    px: f32,
    header: bool,
    anchors: &std::collections::HashSet<String>,
) -> Element<'static, Message> {
    let mut r = row![].spacing(8);
    for (idx, cell) in cells.iter().enumerate() {
        let a = match align.get(idx).copied().unwrap_or(MdAlign::Left) {
            MdAlign::Left => Alignment::Start,
            MdAlign::Center => Alignment::Center,
            MdAlign::Right => Alignment::End,
        };
        let w = iced::Length::FillPortion(weights.get(idx).copied().unwrap_or(1));
        r = r.push(
            md_paragraph(
                to_text_spans(cell, base, ink, header, None, doc_dir, anchors),
                px,
                a,
            )
            .width(w),
        );
    }
    if !header {
        return r.into();
    }
    let bg = ink.code_bg;
    container(r)
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            ..container::Style::default()
        })
        .into()
}

/// 一段富文本（整段按词换行、块内样式连续流动）。
fn md_paragraph(
    spans: Vec<TextSpan<'static, LinkTarget>>,
    px: f32,
    align: Alignment,
) -> Rich<'static, LinkTarget, Message> {
    Rich::with_spans(spans)
        .size(px)
        .width(Fill)
        .align_x(align)
        .width(Fill)
        .on_link_click(Message::LinkClicked)
}

/// 一个不带样式的 span（列表符号、引用竖条这类渲染器自己加的前缀）。
fn plain_span<'a>(
    text: Fragment<'a>,
    font: Font,
    color: Option<Color>,
) -> TextSpan<'a, LinkTarget> {
    let mut span = TextSpan::new(text);
    span.font = Some(font);
    span.color = color;
    span
}

/// core 的行内段 → Rich 的 span：粗／斜／代码／删除线／链接／图片各落一格。
fn to_text_spans(
    spans: &[MdSpan],
    base: Font,
    ink: &MdInk,
    bold_all: bool,
    color: Option<Color>,
    doc_dir: Option<&Path>,
    anchors: &std::collections::HashSet<String>,
) -> Vec<TextSpan<'static, LinkTarget>> {
    use iced::font::{Style as FontStyle, Weight};

    let mut out = Vec::with_capacity(spans.len());
    for span in spans {
        let is_code = span.is_code();
        let text = if span.is_image() {
            // 图片不加载外部资源：显示标记 + 替代文字（无替代文字时用文件名）
            let alt = if span.text.is_empty() {
                link_file_name(span.link.as_deref())
            } else {
                span.text.clone()
            };
            format!("▣ {alt}")
        } else {
            span.text.clone()
        };
        let mut ts = TextSpan::new(Fragment::Owned(text));
        ts.font = Some(Font {
            family: if is_code {
                Font::MONOSPACE.family
            } else {
                base.family
            },
            weight: if bold_all || span.is_bold() {
                Weight::Bold
            } else {
                Weight::Normal
            },
            style: if span.is_italic() {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..base
        });
        ts.color = Some(match (span.is_link(), color) {
            (true, _) => ink.link,
            (false, Some(c)) => c,
            (false, None) => {
                if is_code {
                    ink.code
                } else {
                    ink.text
                }
            }
        });
        ts.underline = span.is_link();
        ts.strikethrough = span.is_strike();
        // 只有真能打开的目标才挂 link：坏链不该长得像能点的东西
        ts.link = span.link.as_deref().and_then(|dest| {
            if dest.starts_with('#') {
                editpad_core::md_outline::anchor_for_dest(dest, anchors).map(LinkTarget::Anchor)
            } else {
                md_link_target(dest, doc_dir)
            }
        });
        out.push(ts);
    }
    out
}

/// 从链接目标取文件名（图片没有替代文字时的兜底显示）。
fn link_file_name(dest: Option<&str>) -> String {
    dest.and_then(|d| d.split(['#', '?']).next())
        .map(|p| {
            Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "图片".to_owned())
}

/// 把 Markdown 的链接目标解析成与正文链接**同一套**可点目标（P133 口径）。
///
/// * scheme 形态（http/https/ftp/file/mailto）→ 交系统打开，**查询串是目标本身的一部分**
///   （`[搜](https://e.io/s?q=md)` 点下去就得是带 `?q=md` 那一个）。改前 `#` 与 `?`
///   一起当切点 ⇒ 浏览器收到被砍掉半截的 URL，而编辑器那半（`editor::links`）只剥尾部
///   标点、查询串一路保留＝同一件事的两把尺；
/// * 其余按文件路径处理：相对路径以**当前文档所在目录**为基准，且必须存在
///   （与 `editor::links` 一致——存在性一票否决，避免把 `2026/09/02` 这类
///   日期当路径）；
/// * `#锚点` 与空目标 → 锚点那一刀**照旧切**（既有契约：`https://e.io/a#frag` 只开到
///   `.../a`；文档内锚点则不给可点外观，预览没有滚动定位）；空目标同样 `None`。
pub(crate) fn md_link_target(dest: &str, doc_dir: Option<&Path>) -> Option<LinkTarget> {
    let head = dest.split('#').next().filter(|s| !s.is_empty())?;
    if head.starts_with("http://")
        || head.starts_with("https://")
        || head.starts_with("ftp://")
        || head.starts_with("file://")
        || head.starts_with("mailto:")
    {
        return Some(LinkTarget::Url(head.to_owned()));
    }
    // 非 scheme＝按本地路径处理，只有这一支才切 `?`：`notes.md?q=1` 的本意就是
    // `notes.md`（Windows 文件名也不允许 `?`），这一格行为一字未动
    let head = head.split('?').next().filter(|s| !s.is_empty())?;
    let path = Path::new(head);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        doc_dir?.join(path)
    };
    if resolved.exists() {
        Some(LinkTarget::File {
            path: resolved,
            line: None,
        })
    } else {
        None
    }
}

/// **渲染上下文**的指纹：字号＋明暗＋字形族＋链接基准目录＋截断提示文案。
///
/// P468：这一份是**唯一**那份"上下文维度"的清单——外层整树的键（[`md_preview_key`]）
/// 与内层的按块复用（[`MdBlockCacheSlot`]）都问它。两处各列一份就是本仓反复被抓的
/// "两份判据各说各话"：换主题那一帧外层确实重进了建树函数，内层却只认内容指纹，
/// 把旧配色的块原样搬回来＝重建成一趟空转，屏上仍是旧色旧字号。
///
/// 记文案而不是记 `Lang` 枚举：措辞改了也一样要重画。
pub(crate) fn md_render_stamp(
    font_size: f32,
    dark: bool,
    family: Option<&'static str>,
    dir: Option<&Path>,
    trunc_note: &'static str,
    copy_label: &'static str,
    anchors_hash: u64,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    font_size.to_bits().hash(&mut h);
    dark.hash(&mut h);
    family.hash(&mut h);
    dir.map(|p| p.display().to_string()).hash(&mut h);
    trunc_note.hash(&mut h);
    // 复制按钮的可见文案也烘进缓存树：切换界面语言必须让旧树失效。
    copy_label.hash(&mut h);
    anchors_hash.hash(&mut h);
    h.finish()
}

/// 预览缓存的依赖指纹（[`MdCached`] 的比对键）＝内容身份＋渲染上下文戳。
///
/// `seq` 是**必要**的一维，不能只靠块表指针：旧 Rc 一被释放，分配器很可能把同一
/// 地址给下一份等长 Vec ⇒ 光看指针会把"新文档"认成"没变"，预览停在陈内容。
/// 上下文那五维不在这里重列一遍，一律取自 [`md_render_stamp`]（P468）。
pub(crate) fn md_preview_key(seq: u64, blocks_ptr: usize, render: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    seq.hash(&mut h);
    blocks_ptr.hash(&mut h);
    render.hash(&mut h);
    h.finish()
}

/// 预览换版的节流窗口（毫秒）：距上一次换版不足这么久就**继续用旧树**。
///
/// 为什么还要这一道：`Rich` 的排版缓存活在 widget 实例上，P408 的复用把"没改动的帧"
/// 降到约 1 ms，但**内容一变仍要整棵重建**（实测 353 KB 那档约 600 ms）⇒ 左边打字、
/// 右边预览就是每键一卡顿。节流后一次连打最多每窗口换版一次。
///
/// ⚠️ **停手后的最后一版靠谁补**：没为它新订定时链（那要新增 Message），换版靠既有
/// 拍子再跑一次 `view()`＝光标闪烁拍（`editor::CARET_BLINK_MS`＝530 ms，聚焦且在编辑
/// 态时在订）或快照心跳拍（默认 10 s）⇒ 落地时延 ≈ 窗口＋一拍（约 0.3～0.8 s）。
/// 若停手后立刻失焦（闪烁拍被撤销、心跳又关着），预览会停在上一版直到下一条消息
/// 进来——这一条无头测不到（订阅时序），登记为眼验项。300 ms ≈ "还跟手"的上限。
pub(crate) const MD_PREVIEW_SWAP_MS: u64 = 300;

/// 预览**解析缓存**留几槽（按最近使用淘汰，见 `view` 的预览分支）。
///
/// 为什么要有槽：单槽时切一次标签页＝整篇重新拷一遍再重解一遍（两篇大 .md 来回
/// 对照是日常手势，第 316 轮的现量就是这条）。
/// 为什么不是一页一槽无限留：一块表约等于正文那么大，留着就是内存换时间——
/// 4 槽够放"手上正在对照的几篇"，再多收益不再涨。
pub(crate) const MD_PREVIEW_CACHE_SLOTS: usize = 4;

#[cfg(test)]
thread_local! {
    /// 测试里把窗口调 0（立刻换）或极大（永不换），让节流能被**确定性地**盯住——
    /// 不靠 sleep（本仓口径：耗时读数在忙机器假红、温热假绿）。
    pub(crate) static MD_SWAP_WINDOW_MS: std::cell::Cell<u64> =
        const { std::cell::Cell::new(MD_PREVIEW_SWAP_MS) };
}

/// 现在是否允许换预览版。`last`＝上一次换版的时刻（`None`＝还没换过 ⇒ 允许）。
pub(crate) fn md_preview_can_swap(last: Option<std::time::Instant>) -> bool {
    #[cfg(test)]
    let window = MD_SWAP_WINDOW_MS.with(|c| c.get());
    #[cfg(not(test))]
    let window = MD_PREVIEW_SWAP_MS;
    match last {
        None => true,
        Some(t) => window == 0 || t.elapsed() >= std::time::Duration::from_millis(window),
    }
}

/// 取本帧该用的预览树：键没变⇒复用；键变了但**还是这一页**且还在节流窗口里⇒继续用旧树；
/// 换了页⇒立刻换树（旧树是另一篇文档，P467）。
///
/// 旧树是**自足**的（`markdown_preview_element` 把每个 span 的文本克隆成 owned
/// Fragment），所以即使旧块表已经被释放，旧树仍能把上一版内容完整画出来——
/// 节流期间预览落后 ≤ 一个窗口，而不是画错或 panic。
pub(crate) fn md_preview_tree_for(
    holder: &MdTreeSlot,
    swap_at: &std::cell::Cell<Option<std::time::Instant>>,
    want: u64,
    page: u64,
    build: impl FnOnce() -> Element<'static, Message>,
) -> MdTree {
    let mut held = holder.0.borrow_mut();
    match held.as_mut() {
        Some((k, _, slot)) if *k == want => slot.clone(),
        // P467：变了的那一位是**页**时不许等窗口——旧树画的是另一篇文档，
        // 沿用就是把乙页的正文显示在甲页的预览里。解析缓存那一侧早有同一条例外
        // （"别页的块表一张也不许借"），这里补的是它在树级别的对应物。
        Some((_, p, slot)) if *p == page && !md_preview_can_swap(swap_at.get()) => slot.clone(),
        _ => {
            let built = Rc::new(std::cell::RefCell::new(Some(build())));
            *held = Some((want, page, built.clone()));
            swap_at.set(Some(std::time::Instant::now()));
            built
        }
    }
}

// 预览树真正被构建的次数——成本契约要**看得见**，不能靠量耗时断言（忙机器假红、
// 温热假绿，本仓已两次因此把成本契约改成计数／同一性）。用 `thread_local` 而非
// 全局原子：测试线程各跑各的，全局计数会被并发用例串味。
#[cfg(test)]
thread_local! {
    pub(crate) static MD_BUILD_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// **按块**建树的次数（P412 的尺子：改了尾部一个块，就不该把整篇都重建）。
    pub(crate) static MD_BLOCK_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// **整篇重解析**的次数（第 316 轮的尺子：缓存键一变就 `to_text()` 拷全文＋
    /// `parse_markdown` 全量重跑，这份成本落在**每一个打字帧**上，而换版节流只管
    /// widget 树，管不到它）。
    pub(crate) static MD_PARSE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_build() {
    MD_BUILD_COUNT.with(|c| c.set(c.get() + 1));
}

#[cfg(test)]
fn note_block_build() {
    MD_BLOCK_BUILDS.with(|c| c.set(c.get() + 1));
}

/// 记一笔「这一帧付了一次全篇重解析」。调用点在 `view` 的预览分支里。
#[cfg(test)]
pub(crate) fn note_parse() {
    MD_PARSE_COUNT.with(|c| c.set(c.get() + 1));
}

#[cfg(not(test))]
#[inline]
fn note_build() {}

#[cfg(not(test))]
#[inline]
fn note_block_build() {}

#[cfg(not(test))]
#[inline]
pub(crate) fn note_parse() {}

/// 解析缓存的签名＝`(页 id, Tab::version, 正文纪元, 字节数, 行数)`。
///
/// 起名字放在这一侧，是为了让"构造键"（`view` 的预览分支）与"声明槽位"
/// （`state::MdPreviewCache`）**不再各写一遍元组**——P469 补 `content_epoch`
/// 那一维时，两处元组当场不一致，是编译器拦下来的；写在一个名字上就不用指望编译器。
/// 各分量的理由见 `state::MdPreviewCache` 的说明。
pub(crate) type MdPreviewKey = (u64, u64, u64, usize, usize);

/// 预览的按块复用行 `(内容指纹, 树, 该块吃掉的着色行数)`。
///
/// 第三格是额度账：复用的块不重建、也不再向 [`MdColorBudget`] 领额度，但它
/// 屏上那几行确实已经着色，必须按文档顺序记回去（见
/// [`markdown_preview_element`] 里的复用说明）。
/// 起别名是因为 `RefCell<(Option<u64>, Vec<(u64, MdTree, usize)>)>` 这串会把
/// `clippy::type_complexity` 顶起来（第 338 轮 `block_tests` 那张手势表同款处理：
/// 改形状，不加 `#[allow]`）。
type MdBlockRow = (u64, MdTree, usize);
type MdBlockCacheInner = (Option<u64>, Vec<MdBlockRow>);

/// 按块缓存的那一排树 `(上一帧的渲染上下文, (内容指纹, 树, 着色行数)[])`，下标＝块序。
///
/// P468：那块"上下文"是必需的——内容指纹只数正文，而建树还吃字号／明暗／字形族／
/// 链接基准目录。少了这一维，换主题那一帧虽然重进了建树函数，12 个块却全部命中
/// 旧指纹、原样 clone 回来＝重建成一趟空转，屏上仍是旧配色。
/// 包一层同样是为了 `Debug`（`Editpad` derive(Debug)，而 `Element` 没有）。
#[derive(Clone)]
pub(crate) struct MdBlockCacheSlot(pub std::cell::RefCell<MdBlockCacheInner>);

impl Default for MdBlockCacheSlot {
    fn default() -> Self {
        Self(std::cell::RefCell::new((None, Vec::new())))
    }
}

impl std::fmt::Debug for MdBlockCacheSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MdBlockCacheSlot({} 块)", self.0.borrow().1.len())
    }
}

/// 把整棵预览树**缓存**在 widget 的 Tree 状态里，依赖不变就复用上一次的实例。
///
/// 为什么需要：即时模式每帧重建 widget，而 `Rich` 把排好的段落缓存**在 widget
/// 自己身上**——重建即丢失，于是预览开态的每一帧都把整篇重新折字。实测
/// （release／1280×800／只算布局）：预览**关**态 1.1 ms/帧（与文档大小无关，
/// 正文面本来就虚拟化），**开**态 59 ms（35 KB／143 块）→ 180 ms（105 KB／427 块）
/// → 600 ms（353 KB／1421 块）。空闲心跳每秒约 5 帧 ⇒ 大文档光"开着预览不动手"
/// 就吃掉每秒约 3 秒 CPU。
///
/// 做法抄上游 `iced_widget::lazy`（本仓没开 `lazy` 特性——它要拉 `ouroboros`，
/// 与"Cargo.lock 不新增包"的纪律冲突，故把这套委托自带一份；上游代码 Apache-2.0）。
/// 缓存的 `Element` 留在 `tree.state` 里 ⇒ 内部的排版缓存跨帧存活；依赖（块表
/// 指针＋字号＋字形族＋主题＋链接基准目录）一变就整棵重建。
///
/// ⚠️ 没实现 `overlay`（默认 `None`）：预览树里只有 Rich／container／text／
/// scrollable／rule，滚动条走 `draw`＋`update`，不是 overlay 组件。
/// 跨帧存活的预览树：`Rc` 里放**同一份**已构建 Element。
pub(crate) type MdTree = Rc<std::cell::RefCell<Option<Element<'static, Message>>>>;

/// 应用状态里那一格：依赖指纹＋树。
///
/// 包一层是因为 `Editpad` 整块 `derive(Debug)`，而 iced 的 `Element` 没有 `Debug`。
#[derive(Clone, Default)]
pub(crate) struct MdTreeSlot(pub std::cell::RefCell<Option<(u64, u64, MdTree)>>);

impl std::fmt::Debug for MdTreeSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MdTreeSlot({})", self.0.borrow().is_some())
    }
}

/// 把**已经建好**的预览树原样交给 iced，不再逐帧重建。
///
/// 病（实测，release／1280×800／只算布局）：预览**关**态 1.1 ms/帧（正文面本来就
/// 虚拟化，与文档大小无关），**开**态 59 → 180 → 600 ms 对应 35 KB／105 KB／353 KB。
/// 原因是即时模式每帧重建 widget，而 `Rich` 把排好的段落缓存**在 widget 自己身上**
/// ⇒ 重建即丢，每一帧都把整篇重新折字；空闲心跳每秒约 5 帧 ⇒ 353 KB 文档光"开着
/// 预览不动手"就吃掉每秒约 3 秒 CPU。
///
/// 做法与上游 `iced_widget::lazy` 同形（本仓没开 `lazy` 特性——它要拉 `ouroboros`，
/// 与"Cargo.lock 不新增包"的纪律冲突，故自带一份委托；上游代码 Apache-2.0）。
/// ⚠️ 关键差别：缓存**握在应用状态里**（`App::md_preview_tree`），不放在 widget 的
/// `Tree::state`——本轮先按上游那样放 Tree 状态，实测第一帧就被建了两次：`Tree::new`
/// 之前父层还会问 `children()`／`size()`，而父层是否把 `diff` 传导到本子节点并不由本
/// widget 保证（`ViewTree` 夹具里根本复现不出来）。握在状态里 ⇒ 只有"依赖变了"才会
/// 重建，与 iced 内部 diff 时序无关。
///
/// ⚠️ 没实现 `overlay`（默认 `None`）：预览树里只有 Rich／container／text／
/// scrollable／rule，滚动条走 `draw`＋`update`，不是 overlay 组件。
pub(crate) struct MdCached {
    inner: MdTree,
}

impl MdCached {
    pub(crate) fn new(inner: MdTree) -> Self {
        Self { inner }
    }
    fn with_element<T>(&self, f: impl FnOnce(&Element<'static, Message>) -> T) -> T {
        let held = self.inner.borrow();
        f(held.as_ref().expect("交给本 widget 的树必须已建好"))
    }

    fn with_element_mut<T>(&self, f: impl FnOnce(&mut Element<'static, Message>) -> T) -> T {
        let mut held = self.inner.borrow_mut();
        f(held.as_mut().expect("交给本 widget 的树必须已建好"))
    }
}

impl widget::Widget<Message, Theme, iced::Renderer> for MdCached {
    fn children(&self) -> Vec<Tree> {
        self.with_element(|element| vec![Tree::new(element.as_widget())])
    }

    fn diff(&self, tree: &mut Tree) {
        self.with_element(|element| tree.diff_children(std::slice::from_ref(&element.as_widget())));
    }

    fn size(&self) -> iced::Size<iced::Length> {
        self.with_element(|element| element.as_widget().size())
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.with_element_mut(|element| {
            element
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, limits)
        })
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.with_element_mut(|element| {
            element
                .as_widget_mut()
                .operate(&mut tree.children[0], layout, renderer, operation)
        })
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        self.with_element_mut(|element| {
            element.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            )
        })
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.with_element(|element| {
            element.as_widget().mouse_interaction(
                &tree.children[0],
                layout,
                cursor,
                viewport,
                renderer,
            )
        })
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.with_element(|element| {
            element.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            )
        })
    }
}

// ── 代码块着色 ────────────────────────────────────────────────────────────────

/// 一次建树里**还能着色多少行**的额度（1500 行 × 近似路径 ≈75 µs ⇒ 着色部分
/// 约 110 ms 封顶）。额度在 `markdown_preview_element` 里随建树新建，不在树上共享。
pub(crate) const MD_COLOR_LINE_BUDGET: usize = 1500;

pub(crate) struct MdColorBudget(pub std::cell::Cell<usize>);

/// 默认＝满额度（`Default` 不是 0：0 额度意味着"整篇不上色"，那是特例，
/// 要显式写 `MdColorBudget(Cell::new(0))`，测试里才这么用）。
impl Default for MdColorBudget {
    fn default() -> Self {
        Self(std::cell::Cell::new(MD_COLOR_LINE_BUDGET))
    }
}

impl MdColorBudget {
    /// 领走最多 `want` 行的着色额度，返回实际允许的行数（0＝整块素色）。
    pub(crate) fn take(&self, want: usize) -> usize {
        let left = self.0.get();
        let got = want.min(left);
        self.0.set(left - got);
        got
    }

    /// 记一笔**已经画在屏上**的着色行（复用的旧块）：不重建、但额度照算。
    pub(crate) fn charge(&self, spent: usize) {
        self.0.set(self.0.get().saturating_sub(spent));
    }

    /// 当前剩余额度。建一块前后取差＝该块实际吃掉的着色行数。
    pub(crate) fn remaining(&self) -> usize {
        self.0.get()
    }
}

/// 代码块＝整块一个富文本段，并试着按围栏 info 串上色。
///
/// 为什么值得做：代码块是 .md 里最常要"看清楚"的内容，此前预览里它是一行行素色
/// 文本，与正文无异。`core::highlight::Highlighter` 早就给正文编辑器产出逐行
/// `StyledRun`（颜色已按主题解算），预览复用零新依赖。
///
/// 认法：交给 core 的 `resolve_fence_language`——先扩展名（含本仓别名表，所以
/// `toml`／`dockerfile` 也认），再大小写不敏感的语法名（`Python`／`shell`）；
/// 都不中 ⇒ **整块素色**（不嗅探——语言是作者写明的，猜错比不猜更误导）。
///
/// 成本（实测，release）：3000 行的 ```rs 块走精确 `styled_line` 建树要 **596 ms**，
/// 同一块认不出语言（整块素色）只要 **2.4 ms** ⇒ 换版那一帧几乎全花在逐行 syntect
/// 解析上。两道闸：① 走 `styled_line_approx`（P61 的渐进上色，**不建检查点**、
/// 连续逐行 ≈75 µs，比精确路径快 2.7 倍；取舍＝跨 anchor 的前几行可能错色，
/// 而正文编辑器里那份仍是精确上色）；② 一次建树一个**总行数额度**
/// （[`MD_COLOR_LINE_BUDGET`]），额度用尽后的块整块素色 ⇒ 着色成本封顶。
#[cfg(test)]
pub(crate) fn code_block_spans(
    lines: &[String],
    lang: Option<&str>,
    base: Font,
    dark: bool,
    budget: &MdColorBudget,
) -> Vec<TextSpan<'static, LinkTarget>> {
    code_block_spans_with(lines, lang, base, dark, budget, None)
}

#[allow(clippy::too_many_arguments)]
fn code_block_spans_with(
    lines: &[String],
    lang: Option<&str>,
    base: Font,
    dark: bool,
    budget: &MdColorBudget,
    high_contrast: Option<Color>,
) -> Vec<TextSpan<'static, LinkTarget>> {
    let ink = MdInk::of(if dark { Theme::Dark } else { Theme::Light });
    // 先领额度：额度为 0 时连高亮器都不必构造
    let colored_allowed = if high_contrast.is_some() {
        0
    } else {
        budget.take(lines.len())
    };

    // 认法搬进 core（2026-10-16 档1）：这里曾自写一套「扩展名 + 首字母大写的名」，
    // 与 core 的别名表两套 ⇒ 围栏里 `toml`/`ini`/`log`/`dockerfile` 走不到别名，
    // `shell`/`console` 这类真名又因大小写敏感对不上，那些块整块素色。
    let mut hl = lang
        .filter(|_| high_contrast.is_none())
        .and_then(editpad_core::resolve_fence_language)
        .and_then(|name| editpad_core::LazyHighlighter::new_by_name(&name));
    if let Some(h) = hl.as_mut() {
        h.set_dark_mode(dark);
    }
    let text_color = high_contrast.unwrap_or(ink.text);
    let plain = [text_color.r, text_color.g, text_color.b, 1.0];
    let mut text_of = |idx: usize| lines.get(idx).cloned().unwrap_or_default();

    let mut spans: Vec<TextSpan<'static, LinkTarget>> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        let n = chars.len();
        // 逐字上色：run 覆盖到的字用 run 的颜色，没覆盖到的（含整块认不出语法时）
        // 用正文字色。**按列对齐**而不是直接铺 run——run 之间有缝隙时不丢字，
        // 也不会把同一个字重画两遍。
        let mut colored: Vec<[f32; 4]> = vec![plain; n];
        // 只有额度内的行上色；超出的行留在 `plain` 上（整块后半素色）
        if let Some(h) = hl.as_mut().filter(|_| idx < colored_allowed) {
            for r in h.styled_line_approx(idx, 0, line, lines.len(), &mut text_of) {
                if r.start_col >= n {
                    continue;
                }
                let to = r.end_col.min(n);
                for c in colored.iter_mut().take(to).skip(r.start_col) {
                    *c = r.color;
                }
            }
        }
        // 连续同色合并成一段（少几个 span，样式不变）
        let mut pieces: Vec<(String, [f32; 4])> = Vec::new();
        for (i, ch) in chars.iter().enumerate() {
            let c = colored[i];
            match pieces.last_mut() {
                Some((buf, last)) if *last == c => buf.push(*ch),
                _ => pieces.push((ch.to_string(), c)),
            }
        }
        let last_idx = pieces.len().saturating_sub(1);
        for (pi, (piece, c)) in pieces.into_iter().enumerate() {
            let content = if pi == last_idx {
                format!("{piece}\n") // 行尾换行：整块仍是一个段落节点
            } else {
                piece
            };
            let mut ts = TextSpan::new(Fragment::Owned(content));
            ts.font = Some(Font {
                family: Font::MONOSPACE.family,
                ..base
            });
            ts.color = Some(Color {
                r: c[0],
                g: c[1],
                b: c[2],
                a: c[3],
            });
            spans.push(ts);
        }
        if n == 0 {
            // 空行没有字符就没有段，但它必须占一行高
            let mut ts = TextSpan::new(Fragment::Owned("\n".to_owned()));
            ts.font = Some(Font {
                family: Font::MONOSPACE.family,
                ..base
            });
            ts.color = Some(ink.text);
            spans.push(ts);
        }
    }
    spans
}

#[cfg(test)]
mod anchor_link_tests {
    use super::*;
    use crate::editor::LinkTarget;

    #[test]
    fn known_headings_are_clickable_and_unknown_anchors_stay_plain() {
        let ink = MdInk::of(Theme::Light);
        let mut anchors = std::collections::HashSet::new();
        anchors.insert("章节".to_owned());
        let blocks = editpad_core::markdown::parse_markdown("[去](#章节) 和 [坏](#没有)\n");
        let MdBlock::Paragraph { spans } = &blocks[0] else {
            panic!("段落")
        };
        let out = to_text_spans(
            spans,
            iced::Font::MONOSPACE,
            &ink,
            false,
            None,
            None,
            &anchors,
        );
        let links: Vec<Option<LinkTarget>> = out.into_iter().map(|s| s.link).collect();
        assert!(links.contains(&Some(LinkTarget::Anchor("章节".to_owned()))));
        assert_eq!(
            links.iter().filter(|l| l.is_some()).count(),
            1,
            "未知锚点不可点：{links:?}"
        );
    }
}
