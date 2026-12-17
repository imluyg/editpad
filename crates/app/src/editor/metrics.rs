//! CJK 双宽字符的列宽换算 + 列宽运行时实测（P42）
//! （P68 自 editor.rs 拆出，纯移动零行为变更）。

use iced::advanced::text::{self as core_text, Paragraph as _, Renderer as _};
use iced::{alignment, Color, Font, Pixels, Point, Rectangle, Size};

// ---------- CJK 双宽字符的列宽换算 ----------
//
// 等宽假设下：普通字符占 1 列，CJK/全角占 2 列，Tab 展开到下一个
// 制表位（P14，仅显示层——文档里存的仍是真实 `\t` 字符）。
// 覆盖常用区间（CJK 统一表意、扩展A、兼容、假名、谚文、全角符号）。

/// 制表位间距（显示列）。
pub(crate) const TAB_STOP_COLS: usize = 4;

/// P45：`max_line_cols` 惰性收敛的冷却窗——缩短编辑后在 500ms 内最多
/// 全量重算一次（50MB 文档约 50~100ms），连续删除不会每次付出 O(n)。
pub(crate) const RECOMPUTE_MAX_COLS_COOLDOWN: std::time::Duration =
    std::time::Duration::from_millis(500);

/// ⑤（第 183 轮）：几何变化后折行索引**分摊**对账的每次行数上限。
/// 与 P45 同一命题：整文档一次是 O(字符数)（实测 debug profile 5000 行 75 ms、
/// 60000 行 976 ms，release 约其 1/5~1/10），而改宽是逐帧事件，逐帧一次全量
/// 会把拖拽变成逐帧几十毫秒卡顿。按本步长摊到若干帧，一帧只付约 1000 行的
/// 断点重算；未收敛的窗口里 `clamp_scroll` 不按虚低总数钳制（同 P154 口径）。
pub(crate) const WRAP_RECONCILE_STEP: usize = 1000;

/// 字符是否按「全宽（2 列）」计。
///
/// 基础段来自 Unicode East Asian Width W/F 并集；**第 40 轮按等宽 CJK 字体
/// 实测补充**：以下符号段在 NSimSun（P33 默认钉字）内真实渲染为 2 列全宽，
/// 旧表按 1 列计 → 光标压在这些字符中间且后续逐字符累计漂移
/// （对照测试 `wide_classification_matches_real_glyph_advance` 是护栏）。
/// 取舍：默认正文 = CJK 等宽字体，按全宽分类；用户 P34 另选纯西文等宽字体
/// 时这些字符将反向有 ~1 列误差，属「非等宽/CJK 外字体列对齐漂移」已知取舍。
pub(crate) fn is_wide(c: char) -> bool {
    matches!(
        c as u32,
        0x00A1..=0x00BF // ¡¢£¤¥¦§¨©ª«¬®¯°±²³´µ¶·¸¹º»¼½¾¿（CJK 字体全宽）
            | 0x00D7 // × 乘号
            | 0x00F7 // ÷ 除号
            | 0x1100..=0x115F
            | 0x2014..=0x2027 // — ― ‖ ‘ ’ ‚ ‛ “ ” „ ‟ † ‡ • … ‰/引号族
            | 0x2030..=0x203B // ‰ ‱ ′ ″ ‴ ※ 等
            | 0x2100..=0x213A // ℃ ℅ № 等字母符号
            | 0x2190..=0x21FF // ← ↑ → ↓ ↔ 等箭头
            | 0x2200..=0x22FF // ∀ ∂ ∑ ≈ ≠ ≤ ≥ 等数学符号
            | 0x2500..=0x25FF // ─ │ ┌ ┐ └ ┘ ├ ┤ ▀ ▄ █ ■ □ ◆ 制表/块/几何
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    )
}

/// 字符 `c` 位于显示列 `col` 时占据的宽度（列数）——旧默认 4 列入口
/// （测试与没有页面上下文的纯函数用；生产渲染/导航改读页面生效宽度的
/// [`char_cols_with_width`]）。
#[cfg(test)]
pub(crate) fn char_cols(c: char, col: usize) -> f32 {
    char_cols_with_width(c, col, TAB_STOP_COLS)
}

/// M2/I1：显式给定制表位宽度的字符宽度纯函数。
///
/// 非 Tab 字符仍按既有等宽假设（CJK/全角 2 列、其余 1 列），与宽度无关；
/// Tab 的列推进统一走 core 的 [`editpad_core::indent::tab_stop_advance`]。
/// `char_cols` 只是传 `TAB_STOP_COLS` 的旧入口，默认结果不变（仅测试构建）。
pub(crate) fn char_cols_with_width(c: char, col: usize, tab_width: usize) -> f32 {
    match c {
        '\t' => editpad_core::indent::tab_stop_advance(col, tab_width) as f32,
        _ => {
            if is_wide(c) {
                2.0
            } else {
                1.0
            }
        }
    }
}

/// P132（路线图 C4）：行首缩进的**显示列数**（缩进参考线定位用）。
/// 口径与渲染制表位同源：空格计 1 列、Tab 跳到下一个 `tab_width` 制表位——
/// 只统计行首连续空白（首个非空白字符即止；宽字符属内容，一律不算缩进）。
///
/// P278：入参为字符迭代器而非 `&str`，因为绘制层每可见行都要问一次这件
/// 事——喂 rope 的零拷贝字符流（`EditorCore::line_leading_indent_cols`）
/// 就只扫行首那几个字符，喂整行字符串则要先物化几千字符。
/// 遇到首个非空白即止，故行尾换行符天然终结扫描，纯空白行也越不到下一行
/// 的缩进上去。
pub(crate) fn leading_indent_cols_of_with_width(
    chars: impl Iterator<Item = char>,
    tab_width: usize,
) -> usize {
    let tab_width = tab_width.max(1);
    let mut col = 0usize;
    for ch in chars {
        match ch {
            ' ' => col += 1,
            '\t' => col += editpad_core::indent::tab_stop_advance(col, tab_width),
            _ => break,
        }
    }
    col
}

/// 旧默认 4 列入口（仅测试/无页面上下文用）。
#[cfg(test)]
pub(crate) fn leading_indent_cols_of(chars: impl Iterator<Item = char>) -> usize {
    leading_indent_cols_of_with_width(chars, TAB_STOP_COLS)
}

/// [`display_cols_chars_with_width`] 的 `&str` 门面（算式只有那一份）。
/// 调用方手上已经有整行文本时用它；只想知道一行多宽时**别**为它先物化整行，
/// 直接喂字符流（见 `EditorCore::line_body_chars`）。
pub(crate) fn display_cols_with_width(text: &str, tab_width: usize) -> f32 {
    display_cols_chars_with_width(text.chars(), tab_width)
}

/// 文本的显示列数（1 列 = `EditorCore::char_width` 像素）——吃字符流。
///
/// 第 207 轮（场景①「打开 50MB 单行日志」）：这里原先只有一个 `&str` 版本，
/// 于是"量一行有多宽"必须先物化整行；单行文档里"整行"就是整份文件，打开一次
/// 要多抄一份。改成字符流口径（`Document::chars_from` 零拷贝），算式只留这一份。
pub(crate) fn display_cols_chars_with_width(
    text: impl Iterator<Item = char>,
    tab_width: usize,
) -> f32 {
    let mut col = 0usize;
    for c in text {
        col += char_cols_with_width(c, col, tab_width) as usize;
    }
    col as f32
}

/// 旧默认 4 列入口（仅测试用）。
#[cfg(test)]
pub(crate) fn display_cols_chars(text: impl Iterator<Item = char>) -> f32 {
    display_cols_chars_with_width(text, TAB_STOP_COLS)
}

/// 第 `col` 个字符之前的字符所占显示宽度（以列宽为单位）；`col` 为字符索引。
pub(crate) fn prefix_width_with_width(text: &str, col: usize, tab_width: usize) -> f32 {
    let mut width = 0f32;
    for (i, c) in text.chars().enumerate() {
        if i >= col {
            break;
        }
        width += char_cols_with_width(c, width as usize, tab_width);
    }
    width
}

/// 旧默认 4 列入口（仅测试用）。
#[cfg(test)]
pub(crate) fn prefix_width(text: &str, col: usize) -> f32 {
    prefix_width_with_width(text, col, TAB_STOP_COLS)
}

/// 关态横向剔除的左右安全余量（字符数）。见 [`visible_window_of_xs`]。
pub(crate) const H_CLIP_MARGIN_CHARS: usize = 64;

/// 关态横向剔除的窗口求解（纯函数；单测见 `edit_tests` 的 `h_clip_*` 批）。
///
/// `xs` = 该行字形起点表，`shape_row_xs` 口径：`xs[i]` 为第 i 个字符左缘，
/// 末项 = 行尾 x，故 `xs.len() == 字符数 + 1` 且单调不减。
/// 返回**可能上屏**的字符区间 `[lo, hi)`，坐标 `x_from`/`x_to` 以行首为基准。
///
/// **为什么要留余量**：窗口内的子串是独立 shaping 的，边界处与整行 shaping
/// 可能有连字/字距差异（`Shaping::Advanced` 的固有性质，与本仓高亮 run 逐段
/// 绘制同源——那些边界一直在画）。把边界推到可视区外 `margin_chars` 个字符，
/// 差异就落在文本层的裁剪带里，上屏零区别；窗口位置本身取自 `xs`，
/// 故可见字符的落点与整行绘制逐像素一致。
pub(crate) fn visible_window_of_xs(
    xs: &[f32],
    x_from: f32,
    x_to: f32,
    margin_chars: usize,
) -> (usize, usize) {
    if xs.len() < 2 {
        return (0, 0);
    }
    let lens = xs.len() - 1;
    // 区间无效（含 NaN / 反向）时宁可不剔——退化为整行，恒安全
    if !(x_from.is_finite() && x_to.is_finite()) || x_to <= x_from {
        return (0, lens);
    }
    // 最后一个左缘 ≤ x_from 的字符横跨可视区左界，必须保留；它左边的一切整体可弃
    let left = xs.partition_point(|&v| v <= x_from);
    let lo = left.saturating_sub(1 + margin_chars);
    // 左缘 ≥ x_to 的字符起不再需要（切片右开，故该索引本身即 hi）
    let right = xs.partition_point(|&v| v < x_to);
    let hi = right.saturating_add(margin_chars).clamp(lo, lens);
    (lo, hi)
}

/// P443：`text` 的前 `n` 个字符的**字节**终点（`n ≥` 字符数 ⇒ `text.len()`）。
/// 前缀 shaping 要按字符数取一片，但不能在字符中间切开 UTF-8 序列。
pub(crate) fn char_prefix_end(text: &str, n: usize) -> usize {
    text.char_indices()
        .nth(n)
        .map(|(i, _)| i)
        .unwrap_or(text.len())
}

/// P443：一行只 shape「够本帧用」的那段前缀——超长行（压缩文件／单行日志／长 CSV）
/// 整行进 cosmic-text 是滚动帧里最大的一颗（现量：20 000 字/行时**每滚一屏
/// 256 ms**，而前缀 124 字恒 ~0.5 ms，release 档）。
///
/// 先按列模型估一个前缀长度 `want`，再用**现量**判据确认它真的盖到了本帧视口右缘
/// `band_right`（`xs.last()`），盖不住就按倍扩展、直到盖住或扩成整行——所以
/// 不依赖「一个字符有几个像素」这类字体假设，比例字体／全宽字符／连字都照样成立。
///
/// 返回的表就是 [`shape_row_xs_with_width`] 对该前缀的输出：`xs.len() - 1` = 表能定位到第几
/// 个字符（调用方按这个数判"够不够"）。扩到整行时与改前逐字节同一条路径。
pub(crate) fn shape_row_xs_covering_with_width(
    font: Font,
    size: f32,
    text: &str,
    want: usize,
    band_right: f32,
    lens: usize,
    tab_width: usize,
) -> Option<Vec<f32>> {
    let mut n = want;
    loop {
        let table =
            shape_row_xs_with_width(font, size, &text[..char_prefix_end(text, n)], tab_width)?;
        let covered = table.len().saturating_sub(1);
        // 三条收口：盖住了右缘／已经数到行尾／已经扩成整行（= 既有口径）
        if table.last().copied().unwrap_or(0.0) >= band_right || covered >= lens || n >= lens {
            return Some(table);
        }
        n = (n.saturating_mul(2).max(n + 1)).min(lens);
    }
}

/// 旧默认 4 列的覆盖前缀 shaping 入口（仅测试/无页面上下文用；生产走 `_with_width`）。
#[cfg(test)]
pub(crate) fn shape_row_xs_covering(
    font: Font,
    size: f32,
    text: &str,
    want: usize,
    band_right: f32,
    lens: usize,
) -> Option<Vec<f32>> {
    shape_row_xs_covering_with_width(font, size, text, want, band_right, lens, TAB_STOP_COLS)
}

/// P453：用**上一版**的行布局表推出这一版的（单行纯插入/纯删除之后的增量）。
///
/// 动机（第 410 轮量）：开态超长行每键要把整行重新 shaping——release 20 000 字符
/// **4.16 ms**／100 000 字符 **21.56 ms**，60fps 预算在 100k 档直接击穿。而单行
/// 插入/删除只改变改动点之后的**位置**，等宽纯文本里那些位置整体平移一个常量。
///
/// 三条充分条件（任一不成立返回 `None`，调用方回退整行 shaping，行为与改前逐字相同）：
/// 1. **旧表步长全等**（= 等宽纯文本）：连字/Tab/全角字形会让相邻差不等，
///    当场出局——这也是"连字夹具必须回退"那条护栏的机制；
/// 2. 串长差就是改动幅度（= 纯插入或纯删除，不含等长替换）；
/// 3. 插入段自身 shaping 宽恰为 `k × 行步长`（插进来的不能是宽字符/Tab）。
///
/// 输出与整行 shaping 的差只在浮点累加（≤1e-4 px 量级），护栏断到 0.01 px。
pub(crate) fn patch_row_layout(
    old: &[f32],
    text: &str,
    col: usize,
    font: Font,
    size: f32,
    tab_width: usize,
) -> Option<Vec<f32>> {
    if old.len() < 2 {
        return None;
    }
    let old_lens = old.len() - 1;
    let new_lens = text.chars().count();
    if new_lens == old_lens || col > old_lens {
        return None;
    }
    // ① 等宽前提：**步长从表自身取**（不用 `char_width()`——那是画布侧实测的
    // 平均列宽，可能与某行字形的真实 advance 差一点点，用它当判据会让这条捷径
    // 在真等宽行上静默失效）。连字/Tab/全角字形会让某一步不等，当场出局。
    let step = old[1] - old[0];
    if step <= 0.0 || !old.windows(2).all(|w| (w[1] - w[0] - step).abs() <= 0.01) {
        return None;
    }
    let mut out = Vec::with_capacity(new_lens + 1);
    if new_lens > old_lens {
        let k = new_lens - old_lens;
        if col + k > new_lens || k > 64 {
            return None;
        }
        let inserted: String = text.chars().skip(col).take(k).collect();
        // ③ 插入段的真实宽必须是 k × 行步长
        let t = shape_row_xs_with_width(font, size, &inserted, tab_width)?;
        let w = *t.last()? - t.first().copied().unwrap_or(0.0);
        if t.len() != k + 1 || (w - k as f32 * step).abs() > 0.01 {
            return None;
        }
        let delta = k as f32 * step;
        out.extend_from_slice(&old[..=col]);
        for j in 1..=k {
            out.push(old[col] + j as f32 * step);
        }
        out.extend(old[col + 1..].iter().map(|x| x + delta));
    } else {
        let k = old_lens - new_lens;
        if col + k > old_lens {
            return None;
        }
        let delta = old[col] - old[col + k];
        out.extend_from_slice(&old[..=col]);
        out.extend(old[col + k + 1..].iter().map(|x| x + delta));
    }
    (out.len() == new_lens + 1).then_some(out)
}

/// 统计待插入文本的「换行单元数」与末行列数（P9）：行界按**读侧全集**数
/// （[`editpad_core::line_break_units`] 同一条判据，R-22），切行复用
/// [`editpad_core::for_each_line`] 那一份实现。
///
/// 历史：旧实现 `split('\n')` 只认 LF，CRLF 文本入文后光标列漂移一格（P9 修）；
/// 再往前行界只含 `\r\n`/`\r`/`\n` 三种，而编辑器（ropey `unicode_lines`）把
/// VT/FF/NEL/LS/PS 也算行界 ⇒ 粘贴含这些字符的文本时末行行号少算、书签平移漂一格。
pub(crate) fn measure_insertion(text: &str) -> (usize, usize) {
    let mut lines = 0usize;
    let mut tail_cols = 0usize;
    editpad_core::for_each_line(text, |idx, body| {
        lines = idx;
        tail_cols = body.chars().count();
    });
    (lines, tail_cols)
}

// ---------- 列宽实测（P42） ----------
//
// 列模型的「1 列多宽」必须与真实字形 advance 一致，光标/点击/选区才贴合
// 文字。固定假设（字号×0.5625）按 Consolas 估算，换字体即漂移（NSimSun
// 0.5em → 每字符 +1px）；治本 = 控件层用排版段落实测，见
// [`EditorView::ensure_measured_char_width`]。

/// 实测采样字符数（'0' 的重复次数；样本越大舍入误差越小，成本可忽略）。
const MEASURE_SAMPLE_CHARS: usize = 16;

/// P42：实测列宽有效性校验。等宽字体的 ASCII advance 应落在字号的
/// [0.3, 0.9] 倍（Consolas≈0.55、NSimSun/更纱=0.5、MS Gothic≈0.5）；
/// 超出区间视为测量异常（字体未就绪/排版未生效等），保持固定假设。
pub(crate) fn validate_measured_char_width(w: f32, font_size: f32) -> Option<f32> {
    if !w.is_finite() || w <= 0.0 || font_size <= 0.0 {
        return None;
    }
    let ratio = w / font_size;
    if (0.3..=0.9).contains(&ratio) {
        Some(w)
    } else {
        None
    }
}

/// 字形簇起点（**字节**）→ 字符序号的增量映射（C1）。
///
/// cosmic-text 的 `g.start` 是**字节**偏移，而 `xs` 按**字符**索引。字形按簇序
/// 输出，于是"从上一个字节位置数到这一个"就够了——总步数 = 行字节数。改前逐个
/// 字形从行首回数是 O(行长²)：release 实测 2 万字符/行时 `shape_row_xs` 11.27 ms
/// 里 9.84 ms 花在这一步（判据与读数见 `shaping_long_lines_indexes_glyph_starts_in_one_pass`）。
///
/// 簇序倒退理论上不出现（上游布局引擎按簇序给 glyph）；真出现时退回"从行首回数"
/// 的旧算式，逐字等价——这条退路不是死代码，它有单独用例
/// （`cluster_cursor_falls_back_when_a_start_goes_backwards`）。
pub(crate) struct ClusterCursor {
    /// 已经数到过的字节位置（UTF-8 边界）。
    byte: usize,
    /// 该字节位置对应的字符序号。
    char_idx: usize,
}

impl ClusterCursor {
    pub(crate) fn new() -> Self {
        Self {
            byte: 0,
            char_idx: 0,
        }
    }

    /// 第 `byte` 个字节处对应的字符序号；`byte` 必须落在字符边界上
    /// （旧算式同一条前提：不在边界上就 panic，`shaping_multibyte_lines_`
    /// 那条用例钉着这个形状）。
    pub(crate) fn index_of(&mut self, text: &str, byte: usize) -> usize {
        let byte = byte.min(text.len());
        if byte >= self.byte {
            let steps = text[self.byte..byte].chars().count();
            #[cfg(test)]
            {
                CLUSTER_INDEX_STEPS.with(|c| c.set(c.get() + steps));
            }
            self.char_idx += steps;
            self.byte = byte;
            self.char_idx
        } else {
            let steps = text[..byte].chars().count();
            #[cfg(test)]
            {
                CLUSTER_INDEX_STEPS.with(|c| c.set(c.get() + steps));
            }
            steps
        }
    }
}

#[cfg(test)]
thread_local! {
    /// 测试构建专用：`ClusterCursor` 累计数过的字符数——O(行长) 契约的判据。
    static CLUSTER_INDEX_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 测试构建专用：取走并清零字形起点换算的累计字符步数。
#[cfg(test)]
pub(crate) fn take_cluster_index_steps() -> usize {
    CLUSTER_INDEX_STEPS.with(|c| c.replace(0))
}

/// P329：任何"把 `Font::MONOSPACE` 解析成具体字形"的动作之前，先保证产品那次
/// 启动期钉字（P33）已经发生——幂等、进程内一次，`Once` 让并发调用者阻塞到写完。
///
/// 生产里 `Editpad::new` 早在首帧之前钉过，所以这里通常是一次原子的"已完成"快检；
/// 把它写成结构而不是顺序约定，是因为**无头渲染用例并行**：改前
/// `tests/settings.rs::font_pin_smoke_call_twice_is_safe` 会在进程级改写
/// `Family::Monospace` 的解析目标，它先跑与否决定后面所有按 `BODY_FONT` 渲染的
/// 用例读到哪一套字（本机实测：未钉 Cascadia Mono 24px = 14.0625，钉了
/// NSimSun = 12.0 ⇒ 同一份像素断言在两套字形下各算一次）。
#[inline]
fn ensure_mono_face() {
    crate::fonts::apply_default_cjk_mono_pin();
}

/// P42：用排版段落实测等宽列宽（像素/字符）。
///
/// 段落构造即完成 shaping（cosmic-text 走全局 font_system——P33 钉字/
/// P34 选字自动生效），无需 renderer 实例；参数与正文绘制完全同款
/// （Shaping::Advanced + Wrapping::None，见 draw 的 fill_text 调用），
/// 保证量出来的就是画出来的。任何异常返回 None（保持固定假设）。
pub(crate) fn measure_char_width(font: Font, size: f32) -> Option<f32> {
    let total = measure_text_width(font, size, &"0".repeat(MEASURE_SAMPLE_CHARS))?;
    if !(total.is_finite() && total > 0.0) {
        return None;
    }
    Some(total / MEASURE_SAMPLE_CHARS as f32)
}

/// P150：任意短串的排版宽度（像素）——同源段落（同 font/字号/Shaping::
/// Advanced/Wrapping::None），供行号文本盒宽度契约核对使用（行号盒宽
/// 必须严格大于文本真实宽度，否则上游丢掉末位字形）。
/// 空串返回 None；任何异常同样返回 None。
pub(crate) fn measure_text_width(font: Font, size: f32, text: &str) -> Option<f32> {
    if text.is_empty() || !(size.is_finite() && size > 0.0) {
        return None;
    }
    ensure_mono_face(); // P329：解析目标必须先与产品一致，见函数上方
    let paragraph =
        <iced::Renderer as core_text::Renderer>::Paragraph::with_text(core_text::Text {
            content: text,
            bounds: Size::new(f32::INFINITY, f32::INFINITY),
            size: Pixels(size),
            line_height: core_text::LineHeight::Absolute(Pixels(size * 1.375)),
            font,
            align_x: core_text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: core_text::Shaping::Advanced,
            wrapping: core_text::Wrapping::None,
        });
    let total = paragraph.min_bounds().width;
    (total.is_finite() && total > 0.0).then_some(total)
}

/// 第 40 轮根治：对单行文本按与正文绘制**完全同源**的段落（同 font/字号/
/// Shaping::Advanced/Wrapping::None）做 shaping，收集每个字符起点的真实
/// 像素 x。`xs[i]` = 第 i 个字符左缘，末项 = 行尾 x（= 段落总宽）。
///
/// * 字形选择（P33 钉字/P34 用户字体/逐字回退）、连字、分数宽度
///   （如 ▀ 15.01px）全部来自 cosmic-text 同一布局引擎——光标/选区/点击
///   按此定位即与绘制零误差，静态列模型的任何假设破缺都不再累计漂移。
///   Tab 的展开不交给 cosmic 的默认 8 列，见 [`shape_row_xs_with_width`]；
/// * `glyph.cluster` = 字符起始字节偏移（cosmic-text 0.15）；同簇多字形
///   （连字）取最左 x；输出做单调兜底防御乱序；
/// * 空行/量度失败返回可用的最小布局或 None（调用方回退列模型）。
///
/// 旧默认 4 列入口（仅测试/无页面上下文用；生产走 `_with_width`）。
#[cfg(test)]
pub(crate) fn shape_row_xs(font: Font, size: f32, text: &str) -> Option<Vec<f32>> {
    shape_row_xs_with_width(font, size, text, TAB_STOP_COLS)
}

/// M2/I3：按页面生效制表位宽度 shaping 一行文本。
///
/// cosmic-text 的 `Buffer` 默认把 `\t` 排成 **8** 个空格且 iced 的 `Text`
/// 没有暴露 per-paragraph tab width；本函数不依赖那个隐式默认：按 `\t` 把行切成
/// 非 Tab 片段，分别用同一段落管线 shape（无 Tab 文本与旧路径逐字节相同），
/// 再把片段起点按 `tab_width × 空格 advance` 的绝对制表位排布。
/// 返回表与旧口径相同：`xs[i]` = 第 i 个原字符左缘，末项 = 行尾。
pub(crate) fn shape_row_xs_with_width(
    font: Font,
    size: f32,
    text: &str,
    tab_width: usize,
) -> Option<Vec<f32>> {
    if !(size.is_finite() && size > 0.0) {
        return None;
    }
    if !text.contains('\t') {
        return shape_row_xs_plain(font, size, text);
    }
    ensure_mono_face();
    let tab_width = tab_width.max(1);
    let space_w = measure_text_width(font, size, " ")
        .or_else(|| measure_char_width(font, size))
        .unwrap_or(size * 0.5625);
    if !(space_w.is_finite() && space_w > 0.0) {
        return None;
    }
    let tab_px = tab_width as f32 * space_w;
    let total_chars = text.chars().count();
    let mut out = vec![0.0f32; total_chars + 1];
    let mut base_x = 0.0f32;
    let mut orig_char = 0usize;
    let mut segment_start = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if ch != '\t' {
            continue;
        }
        if byte_idx > segment_start {
            append_plain_segment(
                font,
                size,
                &text[segment_start..byte_idx],
                &mut base_x,
                &mut orig_char,
                &mut out,
            )?;
        }
        // 当前 Tab 在原始字符序里的位置 = 前面已消费的字符数。
        out[orig_char] = base_x;
        // 与 cosmic-text 的 tab 调整式同形：按实际排版 x 落到下一个
        // `tab_width × 空格 advance` 的绝对倍数（非等宽/回退字形也不靠猜）。
        let mut next = ((base_x / tab_px).floor() + 1.0) * tab_px;
        if !next.is_finite() || next <= base_x {
            next = base_x + tab_px;
        }
        base_x = next;
        orig_char += 1;
        out[orig_char] = base_x;
        segment_start = byte_idx + 1;
    }
    if segment_start < text.len() {
        append_plain_segment(
            font,
            size,
            &text[segment_start..],
            &mut base_x,
            &mut orig_char,
            &mut out,
        )?;
    }
    (orig_char == total_chars).then_some(out)
}

/// 把一段**无 Tab**文本按同一 shaping 管线排好，并按原字符序接到 `out`。
/// 段首的 x 由调用方给出的绝对 `base_x` 偏移。
fn append_plain_segment(
    font: Font,
    size: f32,
    segment: &str,
    base_x: &mut f32,
    orig_char: &mut usize,
    out: &mut [f32],
) -> Option<()> {
    if segment.is_empty() {
        return Some(());
    }
    let xs = shape_row_xs_plain(font, size, segment)?;
    let seg_chars = segment.chars().count();
    let end = xs.last().copied().unwrap_or(0.0);
    let start = *orig_char;
    for k in 0..=seg_chars {
        if start + k < out.len() {
            out[start + k] = *base_x + xs.get(k).copied().unwrap_or(end);
        }
    }
    *base_x += end;
    *orig_char += seg_chars;
    Some(())
}

/// 无 Tab 文本的原始 shaping 路径（与 I3 前逐字节相同）。
fn shape_row_xs_plain(font: Font, size: f32, text: &str) -> Option<Vec<f32>> {
    if !(size.is_finite() && size > 0.0) {
        return None;
    }
    ensure_mono_face(); // P329：字形选择必须与产品同一口径（见 ensure_mono_face）
    if text.is_empty() {
        return Some(vec![0.0]);
    }
    let paragraph =
        <iced::Renderer as core_text::Renderer>::Paragraph::with_text(core_text::Text {
            content: text,
            bounds: Size::new(f32::INFINITY, f32::INFINITY),
            size: Pixels(size),
            line_height: core_text::LineHeight::Absolute(Pixels(size * 1.375)),
            font,
            align_x: core_text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: core_text::Shaping::Advanced,
            wrapping: core_text::Wrapping::None,
        });
    let mut xs = vec![0.0f32];
    // C1：字形按**簇序**输出 ⇒ 字节起点→字符序号用单调游标，总步数 = 行字节数。
    // 逐个字形写 `text[..g.start].chars().count()` 是 O(行长²)：release 实测
    // 2 万字符一行 `shape_row_xs` 11.27 ms 里 **9.84 ms** 花在这一步
    // （判据与读数见 `shaping_long_lines_indexes_glyph_starts_in_one_pass`）。
    let mut clusters = ClusterCursor::new();
    for run in paragraph.buffer().layout_runs() {
        for g in run.glyphs.iter() {
            // cosmic-text 0.15：g.start = run 起始字符索引 + rustybuzz
            // cluster（**字节**偏移，见 shape.rs `start_run + info.cluster`）
            // ——对多字节字符必须按字节回切计数；整行单 run 时 start_run=0，
            // start 即纯字节偏移。绘制位置 = g.x + g.x_offset×字号
            // （physical() 仅多做像素取整 ≤0.5px，取逻辑口径三处自洽）。
            let x = g.x + g.x_offset * g.font_size;
            let char_idx = clusters.index_of(text, g.start);
            if char_idx >= xs.len() {
                xs.resize(char_idx + 1, x);
            }
            // 同簇多字形（连字断点）取最左起点
            if x < xs[char_idx] {
                xs[char_idx] = x;
            }
        }
    }
    // 行尾 x = 段落总宽（与整行绘制同源；覆盖末字符无字形/尾随空白）
    xs.push(paragraph.min_bounds().width);
    // 单调兜底：布局引擎按簇序输出，理论已单调；防御性收敛
    for i in 1..xs.len() {
        if xs[i] < xs[i - 1] {
            xs[i] = xs[i - 1];
        }
    }
    Some(xs)
}

/// 字形墨迹在行盒内的纵向范围：上边距 + 墨迹高（px，P88 残影根治 +
/// P89 居中勘误）。
///
/// 光标/选区等「行盒装饰」矩形本按行盒顶（y = 视觉行 × 行高）绘制，而
/// 字形墨迹在行盒（行高 = 字号 × 1.375）内按字体度量下浮 1~6px——
/// 实测（经完整绘制链路）：CJK 等宽钉字上边距 ≈ 4px、拉丁等宽 ≈ 6px、
/// 无钉字回退字体更高。行盒顶对齐时装饰的顶部悬墨落在首行上方空带，
/// 即用户截图的「黑点/色带残影」（P88 根因，headless 测试因字体
/// 管线差异测不出——此前 P42 只实测了列宽，漏了纵轴）。P88 只把装饰
/// 顶边下移到墨迹顶，高度仍 = 行盒高：单选一字时带底悬出行盒下缘、
/// 字被顶在带顶（用户复报「没居中」）——故本函数额外扫描墨迹**底行**，
/// 把「上边距 + 墨迹高」一并交给调用方，选区/列块带按墨迹盒垂直居中
/// （见 `EditorCore::decoration_inset`）。
///
/// 实现：用与正文绘制**完全同源**的渲染管线（同 font/字号/行高/
/// Shaping::Advanced + tiny-skia 光栅化）把采样行画到离屏像素图，
/// 扫描字形墨迹的最高/最低行。采样串用 CJK 字符：捕获钉字/回退后的
/// CJK 字形度量（正文混排的主字体）；渲染失败/参数无效返回 None
/// （调用方保持默认 0 / 整行高 = 旧行为，恒安全）。
pub(crate) fn measure_ink_box(font: Font, size: f32) -> Option<(f32, f32)> {
    if !(size.is_finite() && size > 0.0) {
        return None;
    }
    ensure_mono_face(); // P329：墨迹盒量的就是钉字之后的那一套字形（见 ensure_mono_face）
    let (w, h) = (160u32, 48u32);
    let mut renderer = iced::Renderer::new(font, Pixels(size));
    renderer.fill_text(
        core_text::Text {
            content: "中中中中中中中中".to_string(),
            bounds: Size::new(f32::INFINITY, f32::INFINITY),
            size: Pixels(size),
            line_height: core_text::LineHeight::Absolute(Pixels(size * 1.375)),
            font,
            align_x: core_text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: core_text::Shaping::Advanced,
            wrapping: core_text::Wrapping::None,
        },
        Point::ORIGIN,
        Color::BLACK,
        Rectangle::with_size(Size::new(w as f32, h as f32)),
    );
    let mut pixels = tiny_skia::Pixmap::new(w, h)?;
    pixels.fill(tiny_skia::Color::from_rgba8(255, 255, 255, 255));
    let mut mask = tiny_skia::Mask::new(w, h)?;
    let viewport = iced_graphics::Viewport::with_physical_size(Size::new(w, h), 1.0);
    let damage = vec![Rectangle::with_size(Size::new(w as f32, h as f32))];
    renderer.draw(
        &mut pixels.as_mut(),
        &mut mask,
        &viewport,
        &damage,
        Color::WHITE,
    );
    // 只扫行盒高度内的墨迹（超出视为异常：字体未就绪 → 顶 0 / 整行高
    // 保守回退，装饰保持行盒顶对齐的旧观感）
    let lh = size * 1.375;
    let scan_rows = (lh as i32).clamp(1, h as i32);
    let row_has_ink = |y: i32| -> bool {
        for x in 0..w as i32 {
            if let Some(p) = pixels.pixel(x as u32, y as u32) {
                if p.red() < 250 || p.green() < 250 || p.blue() < 250 {
                    return true;
                }
            }
        }
        false
    };
    let mut top = None;
    for y in 0..scan_rows {
        if row_has_ink(y) {
            top = Some(y);
            break;
        }
    }
    let Some(top) = top else {
        return Some((0.0, lh));
    };
    let mut bottom = top;
    for y in (top..scan_rows).rev() {
        if row_has_ink(y) {
            bottom = y;
            break;
        }
    }
    Some((top as f32, (bottom - top + 1) as f32))
}
