use super::tests::*;
use super::*;

// ---------- P453：单行编辑的增量行布局 ----------

fn wrap_on_line_core(text: &str) -> EditorCore {
    let mut c = core_with(text);
    c.set_viewport_width(600.0);
    c.set_viewport_height(300.0);
    c.set_word_wrap(true);
    c
}

/// 单行纯插入之后：①增量路径真被走到；②没有整行重 shaping；③结果与整行
/// shaping 逐值一致（≤0.01px，只剩浮点累加的差）。
#[test]
fn single_line_insert_patches_the_row_layout_without_reshaping() {
    let font = BODY_FONT;
    // 两档都钉：4 千（日常）与 10 万（第 410 轮量出的击穿档——整行 shaping
    // release 19.7ms）。浮点累加差随行长增长，故长档必须一起对拍。
    for len in [4_000usize, 100_000] {
        let mut c = wrap_on_line_core(&"x".repeat(len));
        c.refresh_visible_row_layouts(font);
        let _ = c.take_layout_shape_chars();
        let _ = c.take_patched_row_layouts();
        let off = c.doc.line_to_char(0) + len / 4;
        c.snapshot();
        c.doc.insert(off, "y");
        c.invalidate_highlight_span(off, Some((0, 0)));
        c.refresh_visible_row_layouts(font);
        assert_eq!(
            c.take_patched_row_layouts(),
            1,
            "增量路径没被走到（len={len}）"
        );
        assert_eq!(
            c.take_layout_shape_chars(),
            0,
            "还在整行重 shaping（增量没生效，len={len}）"
        );
        let text = c.line_text(0);
        let full = crate::editor::metrics::shape_row_xs(font, c.font_size, &text)
            .expect("整行 shaping 该成功");
        let got = &c.row_layouts[&0];
        assert_eq!(got.len(), full.len(), "表长必须与整行一致（len={len}）");
        for (i, (a, b)) in got.iter().zip(full.iter()).enumerate() {
            assert!(
                (a - b).abs() <= 0.01,
                "len={len} 第 {i} 格：增量 {a} vs 整行 {b}"
            );
        }
    }
}

/// 同一契约的删除格：删除 k 个字符后后缀整体左移 Δ（Δ 直接取旧表两格之差，
/// 不需要重新 shaping 被删掉的文本）。
#[test]
fn single_line_delete_patches_the_row_layout_without_reshaping() {
    let font = BODY_FONT;
    let mut c = wrap_on_line_core(&"x".repeat(4_000));
    c.refresh_visible_row_layouts(font);
    let _ = c.take_layout_shape_chars();
    let _ = c.take_patched_row_layouts();
    let off = c.doc.line_to_char(0) + 1_000;
    c.snapshot();
    c.doc.remove_range(off, off + 3);
    c.invalidate_highlight_span(off, Some((0, 0)));
    c.refresh_visible_row_layouts(font);
    assert_eq!(c.take_patched_row_layouts(), 1, "删除格没走增量");
    assert_eq!(c.take_layout_shape_chars(), 0, "删除后仍整行重 shaping");
    let text = c.line_text(0);
    let full = crate::editor::metrics::shape_row_xs(font, c.font_size, &text)
        .expect("整行 shaping 该成功");
    let got = &c.row_layouts[&0];
    for (i, (a, b)) in got.iter().zip(full.iter()).enumerate() {
        assert!((a - b).abs() <= 0.01, "第 {i} 格：增量 {a} vs 整行 {b}");
    }
}

/// 非等宽行（CJK 全宽 / Tab 制表位）必须**回退**整行 shaping——增量只是
/// 等宽纯文本的捷径，不是"所有行都近似一下"。
#[test]
fn patch_falls_back_when_the_line_is_not_uniform_width() {
    let font = BODY_FONT;
    for line in ["中".repeat(2_000), "a\tb ".repeat(500)] {
        let mut c = wrap_on_line_core(&line);
        c.refresh_visible_row_layouts(font);
        let _ = c.take_layout_shape_chars();
        let _ = c.take_patched_row_layouts();
        let off = c.doc.line_to_char(0) + 10;
        c.snapshot();
        c.doc.insert(off, "y");
        c.invalidate_highlight_span(off, Some((0, 0)));
        c.refresh_visible_row_layouts(font);
        assert_eq!(c.take_patched_row_layouts(), 0, "非等宽行不该走增量");
        assert!(
            c.take_layout_shape_chars() > 0,
            "回退之后必须真的整行 shaping（否则是啥也没干）"
        );
    }
}

/// 成帧之前来第二次编辑：旧表已是两键之前的，**不许**再拿来平移。
#[test]
fn a_second_edit_before_the_frame_falls_back_to_a_full_reshape() {
    let font = BODY_FONT;
    let mut c = wrap_on_line_core(&"x".repeat(4_000));
    c.refresh_visible_row_layouts(font);
    let _ = c.take_layout_shape_chars();
    let _ = c.take_patched_row_layouts();
    for _ in 0..2 {
        let off = c.doc.line_to_char(0) + 100;
        c.snapshot();
        c.doc.insert(off, "y");
        c.invalidate_highlight_span(off, Some((0, 0)));
    }
    c.refresh_visible_row_layouts(font);
    assert_eq!(
        c.take_patched_row_layouts(),
        0,
        "两次编辑之间没有成帧，不能平移"
    );
    assert!(c.take_layout_shape_chars() > 0, "必须回退到整行 shaping");
}

/// 关态超长行走的是**前缀表**（P443）：改动点之后的字符根本不在表里，
/// 不该也不能平移 ⇒ 增量条件里的 `want == lens` 把这一档排除在外。
#[test]
fn patch_only_applies_to_full_line_tables() {
    let font = BODY_FONT;
    let mut c = core_with(&"x".repeat(4_000));
    c.set_viewport_width(600.0);
    c.set_viewport_height(300.0);
    c.set_word_wrap(false);
    c.refresh_visible_row_layouts(font);
    let _ = c.take_layout_shape_chars();
    let _ = c.take_patched_row_layouts();
    let off = c.doc.line_to_char(0) + 10;
    c.snapshot();
    c.doc.insert(off, "y");
    c.invalidate_highlight_span(off, Some((0, 0)));
    c.refresh_visible_row_layouts(font);
    assert_eq!(c.take_patched_row_layouts(), 0, "前缀表不该走增量");
    assert!(c.take_layout_shape_chars() > 0);
}

// ---------- P452：update 期竖移也不走计数版 px_of ----------

/// 竖向移动（goal column 反解）改前每步 `line_text()` 整行物化一次、再让
/// `px_of()` 内部数一遍整行；现与光标几何同口径（memo + O(1) 行末判定）。
/// 判据取次数：预热之后整条路径的取串次数必须为 0（"带计数的旧入口"已只剩
/// 测试构建里那一份，生产侧用了就编译不过，见 `EditorCore::px_of` 的注）。
#[test]
fn vertical_move_reuses_the_line_text_memo() {
    let mut c = core_with(&format!("{}\n{}", "x".repeat(4_000), "y".repeat(4_000)));
    c.set_viewport_width(600.0);
    c.set_viewport_height(300.0);
    // 预热两行的整行 memo（正文绘制/行布局每帧本来就会取）
    let _ = c.line_text_ref(0);
    let _ = c.line_text_ref(1);
    let _ = c.take_line_text_calls();
    let target = c.vertical_target(Motion::Down, 10);
    assert!(target.is_some(), "夹具自证：两行文档向下该有目标行");
    assert_eq!(
        c.take_line_text_calls(),
        0,
        "竖向移动又物化了整行（memo 绕开了）"
    );
}
// P443 之后 core.rs 不再转手 `shape_row_xs`（排版侧改用
// `shape_row_xs_covering`），本文件这两处仍然要整行表当参照，直接从源头引。
use crate::editor::metrics::shape_row_xs;

// ---------- P33 字体一致性 ----------

#[test]
fn cjk_mono_candidates_pick_by_priority_with_loose_family_matching() {
    // 优先级：候选表顺序决定命中（更纱黑体 > Noto > NSimSun > …）
    let installed = [
        "Noto Sans Mono CJK SC".to_owned(),
        "Sarasa Mono SC".to_owned(),
    ];
    assert_eq!(pick_cjk_mono_family(&installed), Some("Sarasa Mono SC"));

    // 大小写与空白宽松匹配（fontdb 枚举出的族名形态不保证规范）
    let odd = ["  SARASA   MONO  sc ".to_owned(), "Consolas".to_owned()];
    assert_eq!(pick_cjk_mono_family(&odd), Some("Sarasa Mono SC"));

    // Windows 自带链：无用户自装字体时落到 NSimSun（新宋体）
    let builtin = ["Microsoft YaHei UI".to_owned(), "nsimsun".to_owned()];
    assert_eq!(pick_cjk_mono_family(&builtin), Some("NSimSun"));

    // 全部未命中（非 CJK 环境/极简系统）→ None，调用方保持现状零变化
    let none = ["Consolas".to_owned(), "Arial".to_owned()];
    assert_eq!(pick_cjk_mono_family(&none), None);
}

#[test]
fn cjk_candidate_table_entries_are_unique_and_exclude_simsun() {
    let mut seen: Vec<String> = Vec::new();
    for cand in CJK_MONO_CANDIDATES {
        let key = normalize_family(cand);
        assert!(!seen.contains(&key), "候选族名归一后重复：{cand}");
        seen.push(key);
    }
    // 刻意排除 SimSun（宋体）：其 ASCII 半宽非严格等宽，
    // 钉成主字体会破坏 P14 制表位/列映射假设
    assert!(CJK_MONO_CANDIDATES.iter().all(|c| *c != "SimSun"));
}

#[test]
fn ui_typography_constants_contract() {
    // P36 口径：UI 字号固定、不随正文字号缩放——Ctrl+滚轮（P48 落地）
    // 与设置面板步进只调节文件内容；固定基准与 iced 默认文本尺寸
    // (16px) 持平（第 25 轮「UI 14px」记录已勘误）
    assert_eq!(UI_FONT_BASE_PX, 16.0);
    assert!((ui_font_px() - UI_FONT_BASE_PX * UI_FONT_SCALE).abs() < f32::EPSILON);
    // 字形族口径：UI 与正文共用同一换装点（P34 落地时只需改 BODY_FONT）
    assert_eq!(BODY_FONT, Font::MONOSPACE);
    // P48：缩放单步增量单一来源（设置面板步进与 Ctrl+滚轮共用）
    assert_eq!(FONT_ZOOM_STEP, 2.0);
}

#[test]
fn wheel_zoom_step_counts_notches_and_accumulates_touchpad() {
    // 滚轮格：非零即一步，方向取符号；零增量不发
    assert_eq!(wheel_zoom_step(0.0, 1.0, false), (0.0, 1.0));
    assert_eq!(wheel_zoom_step(0.0, -1.0, false), (0.0, -1.0));
    assert_eq!(wheel_zoom_step(0.5, 0.0, false), (0.5, 0.0));
    // 触控板：折算行数累积，满 ±1 行发一步并清零
    //（用 2 的幂避免 f32 字面量精度噪声）
    assert_eq!(wheel_zoom_step(0.0, 0.25, true), (0.25, 0.0));
    assert_eq!(wheel_zoom_step(0.75, 0.25, true), (0.0, 1.0));
    assert_eq!(wheel_zoom_step(-0.75, -0.25, true), (0.0, -1.0));
    // 反向增量先抵消同向累积
    assert_eq!(wheel_zoom_step(0.75, -0.25, true), (0.5, 0.0));
}

#[test]
fn ensure_visible_keeps_cursor_on_fully_visible_row() {
    // P59：视口高非行高整倍数时底缘部分行不绘制——光标贴底必须
    // 收敛到完整可见行，否则贴底打字时光标所在行整行不可见
    let mut c = core_with(&"l\n".repeat(50));
    c.set_viewport_height(100.0); // 100/22 = 4.54 → 完整可见 4 行
    c.scroll_top = 10.0;
    c.cursor = CursorPos { line: 14, col: 0 };
    c.ensure_visible();
    let offset = c.cursor.line as f32 - c.scroll_top;
    assert!(
        offset >= 0.0 && (offset + 1.0) * c.line_height() <= 100.0 + 0.01,
        "光标行必须完整可见：scroll_top={} offset={offset}",
        c.scroll_top
    );
    // 顶侧同理：向上跳到视口上方的行，行首对齐即完整可见
    c.cursor = CursorPos { line: 2, col: 0 };
    c.ensure_visible();
    assert_eq!(c.scroll_top, 2.0, "顶侧跳转行首对齐");
}

#[test]
fn scrollbar_alpha_fades_after_idle_window() {
    // 闲置窗内（含边界）全显
    assert_eq!(scrollbar_alpha(0), 1.0);
    assert_eq!(scrollbar_alpha(SCROLLBAR_IDLE_MS), 1.0);
    // 窗后线性下降：中点 ≈ 0.5，末端归零
    let mid = scrollbar_alpha(SCROLLBAR_IDLE_MS + SCROLLBAR_FADE_MS / 2);
    assert!((mid - 0.5).abs() < 0.01, "淡出中点应约 0.5，实际 {mid}");
    assert_eq!(scrollbar_alpha(SCROLLBAR_IDLE_MS + SCROLLBAR_FADE_MS), 0.0);
    // 之后恒 0（不回弹）
    assert_eq!(
        scrollbar_alpha(SCROLLBAR_IDLE_MS + SCROLLBAR_FADE_MS * 10),
        0.0
    );
}

#[test]
fn scrollbar_visibility_touch_fade_and_refade() {
    let mut c = core_with("line1\nline2\n");
    let t0 = std::time::Instant::now();

    // 从未活动 → 恒隐藏
    c.sb_activity = None;
    assert_eq!(c.scrollbar_visibility_at(t0), 0.0);
    assert!(!c.scrollbar_fading_at(t0));

    // 刚活动 → 全显且不在淡出态
    c.sb_activity = Some(t0 - std::time::Duration::from_millis(100));
    assert_eq!(c.scrollbar_visibility_at(t0), 1.0);
    assert!(!c.scrollbar_fading_at(t0));

    // 闲置超窗 → 淡出进行中（alpha 半程 + 动画态上报）
    c.sb_activity = Some(
        t0 - std::time::Duration::from_millis((SCROLLBAR_IDLE_MS + SCROLLBAR_FADE_MS / 2) as u64),
    );
    let mid = c.scrollbar_visibility_at(t0);
    assert!((mid - 0.5).abs() < 0.02, "半程 alpha 应约 0.5，实际 {mid}");
    assert!(c.scrollbar_fading_at(t0), "淡出进行中必须报告动画态");

    // 淡出完成 → 隐藏且动画态结束（应用层据此停快拍）
    c.sb_activity = Some(
        t0 - std::time::Duration::from_millis((SCROLLBAR_IDLE_MS + SCROLLBAR_FADE_MS + 50) as u64),
    );
    assert_eq!(c.scrollbar_visibility_at(t0), 0.0);
    assert!(!c.scrollbar_fading_at(t0));

    // 淡出中再次活动 → 立即回全显（touch 重置计时）
    c.touch_scrollbar_activity();
    assert_eq!(c.scrollbar_visibility(), 1.0);
}

#[test]
fn scrolling_and_view_shifts_light_up_scrollbar() {
    let mut c = core_with(&"x\n".repeat(200));
    c.set_viewport_height(100.0);

    // 滚轮/滚动入口点亮
    c.sb_activity = None;
    c.scroll_by_lines(3.0);
    assert!(c.scrollbar_visibility() > 0.99, "滚动必须点亮滚动条");

    // 光标跳转引发视口移动同样点亮（ensure_visible 的条件触点）
    c.sb_activity = None;
    c.apply_motion(Motion::DocEnd, false);
    assert!(c.scrollbar_visibility() > 0.99, "视口随光标移动应点亮");

    // 行内移动不改变视口 → 不点亮（打字不无谓遮挡行尾）
    c.sb_activity = None;
    c.apply_motion(Motion::Left, false);
    assert_eq!(c.scrollbar_visibility(), 0.0, "视口未移动不得点亮");

    // P54：横向滚动同样点亮（水平条与竖直条共用活动戳）
    c.scroll_by_columns(5.0);
    assert!(c.scrollbar_visibility() > 0.99, "横向滚动应点亮滚动条");
}

#[test]
fn insert_advances_cursor_and_updates_lines() {
    let mut c = core_with("hello\nworld\n");
    c.cursor = CursorPos { line: 0, col: 5 };
    c.insert_str(",\neditpad");
    assert_eq!(c.doc.to_text(), "hello,\neditpad\nworld\n");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 7 });
}

#[test]
fn backspace_joins_lines_and_deletes_selection() {
    let mut c = core_with("ab\ncd\n");
    c.cursor = CursorPos { line: 1, col: 0 };
    c.backspace(); // 吃掉换行符
    assert_eq!(c.doc.to_text(), "abcd\n");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });

    c.reset_document(Document::from_str("abcd"));
    c.anchor = Some(CursorPos { line: 0, col: 1 });
    c.cursor = CursorPos { line: 0, col: 3 };
    c.backspace(); // 删除选区 "bc"
    assert_eq!(c.doc.to_text(), "ad");
    assert_eq!(c.anchor, None);
}

#[test]
fn delete_forward_removes_next_char() {
    let mut c = core_with("abc");
    c.delete_forward();
    assert_eq!(c.doc.to_text(), "bc");
}

#[test]
fn motions_respect_logical_lines() {
    let mut c = core_with("abc\nx\nlonger\n");
    c.cursor = CursorPos { line: 0, col: 3 };
    c.apply_motion(Motion::Right, false); // 折到下一行行首
    assert_eq!(c.cursor, CursorPos { line: 1, col: 0 });

    c.apply_motion(Motion::End, false);
    assert_eq!(c.cursor.col, 1);

    c.apply_motion(Motion::Down, false); // 到 "longer"，列被夹紧
    assert_eq!(c.cursor, CursorPos { line: 2, col: 1 });

    c.apply_motion(Motion::DocEnd, false);
    // 与主流编辑器一致：文档以换行结尾时，末尾停在最后的空行上
    assert_eq!(c.cursor, CursorPos { line: 3, col: 0 });
}

#[test]
fn undo_redo_roundtrip() {
    let mut c = core_with("");
    c.insert_str("第一版");
    c.insert_str("+第二版");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "第一版");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "");
    assert!(c.redo());
    assert_eq!(c.doc.to_text(), "第一版");
    assert!(c.redo());
    assert_eq!(c.doc.to_text(), "第一版+第二版");
    assert!(!c.redo()); // 到底了
}

// ---------- P42 列宽实测 ----------

#[test]
fn measured_char_width_overrides_and_rejects_invalid() {
    let mut c = core_with("hello");
    // 未实测：固定假设路径（既有契约）
    assert_eq!(c.char_width(), 9.0);

    // 合法实测值接管
    assert!(c.set_measured_char_width(8.0));
    assert_eq!(c.char_width(), 8.0);

    // 非法值全部拒绝且保持现状：非有限 / 非正 / 超出字号 [0.3,0.9] 倍
    for bad in [0.0, -8.0, f32::NAN, f32::INFINITY, 20.0, 3.0] {
        assert!(!c.set_measured_char_width(bad), "应拒绝 {bad}");
        assert_eq!(c.char_width(), 8.0);
    }
    // 倍率区间两端可接受（16px → [4.8, 14.4]）
    assert!(c.set_measured_char_width(4.8));
    assert!(c.set_measured_char_width(14.4));
}

#[test]
fn measured_char_width_drives_caret_and_hit_test() {
    let mut c = core_with("hello world");
    c.set_viewport_height(200.0);
    c.set_measured_char_width(8.0);
    let gutter = c.gutter_width();

    // 点击第 5 列中点之后 → col 5；光标 x = gutter + 5×8（贴合字形，
    // 旧假设 9px 时会漂到 gutter+45，压进后面的字符）
    let hit = c.hit_test(gutter + 5.0 * 8.0 + 1.0, 0.0);
    assert_eq!(hit, CursorPos { line: 0, col: 5 });
    c.cursor = hit;
    let caret_x = c.caret_rect_relative().x;
    assert!((caret_x - (gutter + 40.0)).abs() < 1e-3);

    // CJK 双宽列同样按实测列宽换算：点击第 2 列（第 1 个汉字占 0..16px）
    let mut zh = core_with("中文");
    zh.set_measured_char_width(8.0);
    let gutter = zh.gutter_width();
    let hit = zh.hit_test(gutter + 2.5 * 8.0, 0.0);
    assert_eq!(hit, CursorPos { line: 0, col: 1 });
    zh.cursor = hit;
    assert!((zh.caret_rect_relative().x - (gutter + 16.0)).abs() < 1e-3);
}

#[test]
fn set_font_size_rescales_measured_width() {
    let mut c = core_with("hello");
    assert!(c.set_measured_char_width(8.0));
    // 同一字体 advance 与字号线性：16px 实测 8.0 → 20px 应为 10.0
    c.set_font_size(20.0);
    assert_eq!(c.char_width(), 10.0);
    c.set_font_size(16.0);
    assert_eq!(c.char_width(), 8.0);
}

/// 量一段文本的真实 advance 宽（像素）：与正文绘制同款 cosmic-text
/// 段落参数（Shaping::Advanced + Wrapping::None），段落总宽。
fn measure_text_advance(font: Font, size: f32, text: &str) -> Option<f32> {
    if !(size.is_finite() && size > 0.0) {
        return None;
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
    let total = paragraph.min_bounds().width;
    if !(total.is_finite() && total > 0.0) {
        return None;
    }
    Some(total)
}

/// 量单个字符的真实 advance（像素/字符）：8 字符采样取均值。
fn measure_char_advance(font: Font, size: f32, ch: char) -> Option<f32> {
    if ch.is_control() {
        return None;
    }
    measure_text_advance(font, size, &ch.to_string().repeat(8)).map(|w| w / 8.0)
}

/// 端到端自洽（第 40 轮根治）：`shape_row_xs` 注入布局必须与真实 shaping
/// 逐前缀一致——光标/点击/选区按注入布局定位即与绘制同源零误差。
/// 历史沿革：早期断言对象是「列模型 vs 真实」——实测暴露 ★☆☀☁♠♥
/// （6 字符累计 49.8px）、✅ emoji（+14px）、▀▄█▌（分数宽度 15.01px）
/// 等不可静态修复的漂移源，故列模型仅作「未注入行」的回退兜底，
/// 其偏差在此作为文档输出（不再断言）。
#[test]
fn injected_row_layout_matches_real_shaping() {
    let Ok(mut font_system) = iced::advanced::graphics::text::font_system().write() else {
        return;
    };
    let families: Vec<String> = font_system
        .raw()
        .db_mut()
        .faces()
        .flat_map(|face| face.families.iter().map(|(n, _)| n.clone()))
        .collect();
    drop(font_system);
    let Some(family) = pick_cjk_mono_family(&families) else {
        return;
    };
    let font = Font {
        family: iced::font::Family::Name(family),
        ..Font::MONOSPACE
    };
    let Some(narrow) = measure_char_advance(font, 16.0, '0') else {
        return;
    };
    // 各行覆盖：纯 ASCII / 纯中文 / 混排 / 分数宽度块元素 / 未覆盖
    // 符号段 / emoji（回退字形）/ Tab / 常见日志行
    let lines: &[&str] = &[
        "abc123",
        "中文中文中文",
        "a中a中a",
        "──分割线──",
        "▀▄█▌",
        "→ 箭头 → ◆",
        "…省略…",
        "hello world 2026-08-25 12:00:00 INFO",
        "执行完毕：成功 ✅ 继续",
        "★☆☀☁♠♥",
        "x·y°C℃№×÷≈≠≤≥",
        "quite a long ascii line with many words to amplify any drift",
        "制表\t位\t\t测试",
    ];
    let mut worst = 0.0f32;
    let mut worst_line = String::new();
    for text in lines {
        let chars: Vec<char> = text.chars().collect();
        let Some(xs) = shape_row_xs(font, 16.0, text) else {
            continue;
        };
        assert_eq!(xs.len(), chars.len() + 1, "行 {text:?} 布局长度 = 字符数+1");
        // xs[k] = 第 k 字符起点 = 前 k 个字符的真实总宽（k=0 → 0）
        //
        // M2/I3 有意改判：`measure_text_advance` 是 iced/cosmic 的原生段落，
        // 它内部把 Tab 固定排成 8 个空格；产品自 I3 起按页面生效宽度（这里
        // 裸 `shape_row_xs` = 默认 4）排 Tab，不再沿用那个隐式 8 列。含 Tab
        // 的前缀/整行不能再用原生段落当 oracle，交给 `indent_i3` 的显式宽度
        // 真值表与像素护栏；本用例的独立 oracle 只覆盖不含 Tab 的文本。
        for (k, _ch) in chars.iter().enumerate() {
            if k > 0 && chars[..k].contains(&'\t') {
                continue;
            }
            let prefix: String = chars[..k].iter().collect();
            let Some(real) = measure_text_advance(font, 16.0, &prefix) else {
                continue;
            };
            let delta = (xs[k] - real).abs();
            if delta > worst {
                worst = delta;
                worst_line = text.to_string();
            }
            let k_p1 = k + 1;
            assert!(
                delta < 0.5,
                "行 {text:?} 第{k_p1}字符起点 {:.2}px ≠ 前 {k} 字符真实宽 {real:.2}px",
                xs[k]
            );
        }
        let raw_total = measure_text_advance(font, 16.0, text);
        if !text.contains('\t') {
            let Some(real_total) = raw_total else {
                continue;
            };
            let delta_tail = (xs[chars.len()] - real_total).abs();
            if delta_tail > worst {
                worst = delta_tail;
                worst_line = text.to_string();
            }
            assert!(
                delta_tail < 0.5,
                "行 {text:?} 行尾 注入 {:.2}px ≠ 真实 {real_total:.2}px",
                xs[chars.len()]
            );
        }
        // 文档输出：列模型在此行的偏差（说明「未注入回退」的兜底量级）
        // 含 Tab 行没有原生段落 oracle（它固定 8 列），文档输出取注入表自身行尾。
        let real_total = if text.contains('\t') {
            xs[chars.len()]
        } else {
            raw_total.unwrap_or(0.0)
        };
        let mut model_cols = 0f32;
        for ch in chars.iter() {
            let w = char_cols(*ch, model_cols as usize);
            model_cols += w;
        }
        let model: f32 = model_cols * narrow;
        eprintln!(
                "[文档] 行 {text:?} 列模型行宽 {model:.1}px vs 真实 {real_total:.1}px（偏差 {:.1}px，注入布局后光标不再受其影响）",
                (model - real_total).abs()
            );
    }
    eprintln!(
            "[对拍通过] 族={family}，'0'={narrow:.2}px：注入布局与真实排版逐前缀误差最大 {worst:.3}px（行 {worst_line:?}）"
        );
}

/// 第 40 轮：注入行级真实布局后，caret/选区/hit_test 全部按真实字形
/// 位置定位且互相往返一致（行含分数宽度/全宽/emoji 混合）；清空后
/// 回退列模型（既有行为不变）。
#[test]
fn row_layout_drives_caret_selection_and_hit_test() {
    let text = "★☆☀ 我✅a";
    let Some(xs) = shape_row_xs(BODY_FONT, 16.0, text) else {
        return;
    };
    let mut c = core_with(text);
    c.set_viewport_height(300.0);
    c.set_row_layout(0, xs.clone());
    let gutter = c.gutter_width();

    // caret：每列起点 x == 注入值（字形画在哪光标就在哪）
    for (col, x) in xs.iter().enumerate() {
        c.cursor = CursorPos { line: 0, col };
        let caret = c.caret_rect_relative();
        assert!(
            (caret.x - (gutter + *x)).abs() < 1e-3,
            "caret col={col} x={} 应为 {}",
            caret.x,
            gutter + xs[col]
        );
    }

    // hit_test：字符中点两侧往返（左半→k，右半→k+1）
    for k in 0..(xs.len() - 1) {
        let mid = (xs[k] + xs[k + 1]) * 0.5;
        let hit_left = c.hit_test(gutter + mid - 0.1, 0.0);
        let hit_right = c.hit_test(gutter + mid + 0.1, 0.0);
        assert_eq!(hit_left, CursorPos { line: 0, col: k }, "中点左 k={k}");
        assert_eq!(
            hit_right,
            CursorPos {
                line: 0,
                col: k + 1
            },
            "中点右 k={k}"
        );
    }
    // 行尾之后点击夹紧到行尾
    let tail = c.hit_test(gutter + xs.last().unwrap() + 40.0, 0.0);
    assert_eq!(
        tail,
        CursorPos {
            line: 0,
            col: xs.len() - 1
        }
    );
    // 行宽高水位（水平行程钳制的真实补充上界）
    assert!((c.max_row_width_px() - xs.last().unwrap()).abs() < 1e-3);
    assert_eq!(c.row_width_px(0), Some(xs.last().copied().unwrap()));

    // 清空 → 全部回退列模型（既有路径行为不变；P162 起清空内联在
    // refresh_visible_row_layouts，此处直接操作字段模拟）
    c.row_layouts.clear();
    c.max_row_width_px = 0.0;
    assert_eq!(c.max_row_width_px(), 0.0);
    assert_eq!(c.row_width_px(0), None);
    let caret = c.caret_rect_relative();
    let col = c.cursor.col.min(text.chars().count());
    let expect = gutter + prefix_width(text, col) * c.char_width();
    assert!((caret.x - expect).abs() < 1e-3, "清空后应回退列模型");
}

#[test]
fn hit_test_with_stale_layout_never_returns_column_beyond_line_length() {
    // 陈旧布局：行刚被改短，`row_layouts` 里还是旧长行的 xs。P45 的守卫只防
    // 「布局比文本短」（那种回退列模型），不防反向——文本比布局短时返回的列
    // 按旧长度算出，越出行长，再喂给不夹紧的编辑入口就落到别的字符/别的位置。
    let mut c = core_with("abc\ndefg\nhij");
    let stale_long_row: Vec<f32> = (0..=10).map(|k| k as f32 * 8.0).collect();
    c.row_layouts.insert(0, stale_long_row.into());

    let hit = c.hit_test(9_000.0, 0.0);
    assert_eq!(hit.line, 0, "y=0 应命中首行");
    assert!(
        hit.col <= c.line_display_len(0),
        "hit_test 不得返回超出行显示长的列：col {} > {}",
        hit.col,
        c.line_display_len(0)
    );
    // 点击行尾之外 = 落到该行末尾
    c.cursor = hit;
    c.insert_str("X");
    assert_eq!(
        c.doc.line_str(0).trim_end_matches(['\r', '\n']),
        "abcX",
        "陈旧布局下的点击应归到行尾，不得越界"
    );
}

/// 第 40 轮诊断：列模型分类（[`is_wide`]）与等宽 CJK 字体真实字形宽度
/// 逐字符对拍——光标压字/漂移的候选根因 = 分类与实际 advance 不符
/// （如制表绘图/块元素/箭头/数学符号在中文字体内多为全宽，却被判 1 列）。
/// 失败输出即修复清单；无 CJK 等宽字体环境时跳过（零断言）。
#[test]
fn wide_classification_matches_real_glyph_advance() {
    let Ok(mut font_system) = iced::advanced::graphics::text::font_system().write() else {
        return;
    };
    let families: Vec<String> = font_system
        .raw()
        .db_mut()
        .faces()
        .flat_map(|face| face.families.iter().map(|(n, _)| n.clone()))
        .collect();
    drop(font_system);
    let Some(family) = pick_cjk_mono_family(&families) else {
        return;
    };
    let font = Font {
        family: iced::font::Family::Name(family),
        ..Font::MONOSPACE
    };
    let Some(narrow) = measure_char_advance(font, 16.0, '0') else {
        return;
    };
    let cases: &[(char, &str)] = &[
        ('A', "ASCII 字母"),
        ('0', "ASCII 数字"),
        (',', "半角逗号"),
        (' ', "半角空格"),
        ('·', "间隔号 U+00B7"),
        ('我', "CJK 汉字"),
        ('，', "全角逗号 U+FF0C"),
        ('：', "全角冒号 U+FF1A"),
        ('！', "全角叹号 U+FF01"),
        ('　', "全角空格 U+3000"),
        ('「', "直角引号 U+300C"),
        ('、', "顿号 U+3001"),
        ('。', "句号 U+3002"),
        ('—', "破折号 U+2014"),
        ('…', "省略号 U+2026"),
        ('─', "制表横线 U+2500"),
        ('│', "制表竖线 U+2502"),
        ('├', "制表交叉 U+251C"),
        ('└', "制表拐角 U+2514"),
        ('█', "块元素 U+2588"),
        ('▀', "块元素 U+2580"),
        ('◆', "几何图形 U+25C6"),
        ('→', "箭头 U+2192"),
        ('←', "箭头 U+2190"),
        ('×', "乘号 U+00D7"),
        ('÷', "除号 U+00F7"),
        ('≈', "约等号 U+2248"),
        ('≠', "不等号 U+2260"),
        ('≤', "小于等于 U+2264"),
        ('≥', "大于等于 U+2265"),
        ('°', "度号 U+00B0"),
        ('№', "编号 U+2116"),
        ('℃', "摄氏度 U+2103"),
    ];
    let mut mismatches = Vec::new();
    for &(ch, label) in cases {
        let Some(w) = measure_char_advance(font, 16.0, ch) else {
            continue;
        };
        let ratio = w / narrow;
        let actual_wide = ratio >= 1.5;
        let expect_wide = is_wide(ch);
        if actual_wide != expect_wide {
            mismatches.push(format!(
                "U+{:04X} {label:<10} ratio={ratio:.2} 表判 {}列 实际 {}列",
                ch as u32,
                if expect_wide { 2 } else { 1 },
                if actual_wide { 2 } else { 1 },
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "列模型分类与等宽 CJK 字体真实字形不符（族={family}，'0' 宽 {narrow:.2}px）：\n{}",
        mismatches.join("\n")
    );
}

// （P68：ensure_measured_char_width_measures_and_dedups 横跨 view/core
// 两层，随构造方式迁往 view_tests.rs）

#[test]
fn ensure_visible_follows_cursor_jump() {
    let mut c = core_with(&(0..500).map(|i| format!("line{i}\n")).collect::<String>());
    c.jump_to_line(480);
    let (first, _) = c.visible_range();
    let cursor_row = 479.0;
    assert!(
        (cursor_row >= first as f32)
            && (cursor_row <= first as f32 + c.viewport_height() / c.line_height())
    );
}

#[test]
fn default_metrics_match_legacy_constants() {
    let c = core_with("");
    assert_eq!(c.font_size(), 16.0);
    // 与旧 LINE_HEIGHT/CHAR_WIDTH 常量完全一致，保证默认观感不变
    assert_eq!(c.line_height(), 22.0);
    assert_eq!(c.char_width(), 9.0);
}

// ---------- P45：超宽打字的滚动即时性与滚动条收敛 ----------

/// P45 回归 1：布局滞后（上一帧旧文本注入）时，光标水平位置必须回退
/// 列模型实时计算——否则超宽后新字符画在视口外（吞字）。
#[test]
fn typing_beyond_viewport_scrolls_immediately_despite_stale_layout() {
    let mut c = core_with("short");
    c.set_viewport_width(260.0); // 视口窄，容纳约 20 字符
                                 // 模拟「上一帧注入的是短文本布局」：行内容已变长、布局滞后
    c.set_row_layout(0, vec![0.0, 9.0, 18.0]); // 旧布局（2 字符 + 行尾）

    // 光标移到行尾并输入 40 字符（远超视口）
    let text = "x".repeat(40);
    c.cursor = CursorPos { line: 0, col: 5 };
    c.insert_str(&text); // 内部 ensure_visible → px_of 滞后回退列模型

    // 光标必须仍在视口内（行尾光标右缘允许探出内容末端 2px——
    // 通用编辑器语义：贴行尾绘制；clamp 以内容宽为上限截停滚动）
    let caret = c.caret_rect_relative();
    assert!(
        caret.x >= 0.0 && caret.x <= 260.0,
        "光标左缘必须仍在视口内（吞字回归），x={}",
        caret.x
    );
    let view_w = 260.0 - c.gutter_width();
    // 期望滚动 = ensure 目标（cx−view_w+2）与内容宽上限（405−view_w）取小
    let expect_scroll = ((405.0 - view_w + CARET_WIDTH).max(0.0)).min((405.0 - view_w).max(0.0));
    assert!(
        (c.scroll_left - expect_scroll).abs() < 1e-3,
        "视口应紧随光标右移：{}/{}",
        c.scroll_left,
        expect_scroll
    );
}

/// P45 回归 2：`px_of` 布局新鲜走真实字形位置、滞后回退列模型。
#[test]
fn px_of_prefers_fresh_layout_and_falls_back_when_stale() {
    let mut c = core_with("短行abcX");
    c.set_row_layout(0, vec![0.0, 16.0, 24.0, 32.0, 40.0, 48.0, 56.0]);
    // 布局新鲜（覆盖全部 6 字符 + 行尾）：真实字形位置
    assert_eq!(c.px_of(0, "短行abcX", 1), 16.0);
    assert_eq!(c.px_of(0, "短行abcX", 3), 32.0);
    assert_eq!(c.px_of(0, "短行abcX", 6), 56.0, "行尾 = 第 6 字符后");
    // 越界列按行文本长度夹紧（col 5 = 第 5 字符后 = 48）
    assert_eq!(c.px_of(0, "短行abcX", 99), 56.0);
    // 文本变长但布局未刷新（滞后）：回退列模型实时文本
    assert_eq!(
        c.px_of(0, "短行abcXXXX", 10),
        prefix_width("短行abcXXXX", 10) * c.char_width()
    );
}

/// O-2 护栏：`px_of` 与「调用方自带 lens」的 `px_of_len` 必须逐点相等——
/// 绘制热路径把整行字符计数搬到了调用方，语义不能随之下移。两轴都要走到：
/// 越界列（靠 lens 夹紧）与滞后布局（回退列模型实时文本）。
#[test]
fn px_of_len_matches_px_of_across_clamp_and_stale_cases() {
    let mut c = core_with("短行abcX");
    c.set_row_layout(0, vec![0.0, 16.0, 24.0, 32.0, 40.0, 48.0, 56.0]);
    for col in 0..12 {
        assert_eq!(
            c.px_of(0, "短行abcX", col),
            c.px_of_len(0, "短行abcX", col, 6),
            "新鲜布局 col {col} 两入口必须一致"
        );
    }
    // 布局比文本短（行刚变长、布局未刷新）：越界列回退列模型实时文本
    for col in 0..12 {
        assert_eq!(
            c.px_of(0, "短行abcXXXX", col),
            c.px_of_len(0, "短行abcXXXX", col, 10),
            "滞后布局 col {col} 两入口必须一致"
        );
    }
}

/// P45 回归 3：点击命中在布局滞后时回退列模型（点新字符不落旧行尾）。
#[test]
fn hit_test_falls_back_when_layout_stale() {
    // 布局滞后：注入的是旧文本（3 字符）布局，文档当前 6 字符
    let mut c = core_with("abcdef");
    c.set_viewport_height(200.0);
    c.set_row_layout(0, vec![0.0, 9.0, 18.0, 27.0]); // 旧布局（3 字符+行尾）
    let gutter = c.gutter_width();
    // 第 6 字符左半区（x∈[45,49.5)）：滞后回退列模型 → col 5
    let hit = c.hit_test(gutter + 49.0, 0.0);
    assert_eq!(hit, CursorPos { line: 0, col: 5 });
    // 行尾之后：夹紧新文本行尾（6）
    let hit_tail = c.hit_test(gutter + 100.0, 0.0);
    assert_eq!(hit_tail, CursorPos { line: 0, col: 6 });
    // 布局新鲜（6 字符布局注入）后同一点走真实路径，结果一致
    c.set_row_layout(0, vec![0.0, 9.0, 18.0, 27.0, 36.0, 45.0, 54.0]);
    let hit2 = c.hit_test(gutter + 49.0, 0.0);
    assert_eq!(hit2, CursorPos { line: 0, col: 5 }, "布局新鲜走真实路径");
}

/// O-4 护栏：纯打字插入**不得**触发「全量重扫行宽」。
///
/// 改前 `insert_str` 每开一个新打字组都经 `snapshot()` 无条件置 `max_cols_stale`，
/// 而纯插入只会让行变宽、`raise_max_line_cols` 已把新宽度并入高水位。⚠️ 成本
/// 落点比体检报告原述更靠近打字现场：`insert_str` 尾部的 `ensure_visible` 会
/// 当场走 `clamp_scroll_horizontal`，而首次插入时 `max_cols_checked` 为 None
/// （视为已过冷却窗）→ **每组第一个字符就全扫一遍**，之后每 500ms 再撞一次。
///
/// 断言用**取串次数**而非耗时（同 O-1 的理由），且度量点必须包住整个
/// `insert_str`——放在它之后清零就只会数到第二次扫描，用例会变成空的
/// （本轮第一次尝试正是栽在这里，改前改后都通过）。
#[test]
fn pure_typing_insert_does_not_trigger_full_width_rescan() {
    // 300 行文档：走了全量重扫就是 300 量级，与「只碰受影响行」的个位量级
    // 差两个数量级，判据与机器负载无关。
    let text: String = (0..300).map(|i| format!("row{i}\n")).collect();
    let mut c = core_with(&text);
    c.cursor = CursorPos { line: 1, col: 0 };
    c.take_line_text_calls();
    c.insert_str("a");
    let n = c.take_line_text_calls();
    assert!(
        n < 20,
        "纯插入一个字符却取串 {n} 次：全量重扫被武装了（O-4）"
    );
    assert!(
        !c.max_cols_stale,
        "纯插入不该武装全量重扫标记（O-4 的正题）"
    );
    assert_eq!(
        c.max_line_cols, 6,
        "复位标记不得牺牲水位正确性（row299 = 6 列）"
    );
    // P298（第 207 轮）：宽度那条链本身一颗整行都不许物化——直接问它，不借道
    // 编辑路径（编辑受影响那一行取串是正当用途，另有用例守它的量级）。
    c.take_line_text_calls();
    c.recompute_max_line_cols();
    assert_eq!(
        c.take_line_text_calls(),
        0,
        "全量宽度重算又去物化整行了：单行超长文档里那就是一份整文件副本"
    );
}

/// O-4 的反向半条：会**删内容**的两类插入（替换选区、覆写吃字）可能让行净
/// 变窄，标记必须原样保留，惰性全扫照旧发生。
///
/// ⚠️ 第 207 轮改判判据：这里原先数的是"整行取串次数 ≥ 200"，那是"全量收敛确实
/// 跑了一遍"的**代理**。代理随零拷贝改造一起消失了（收敛照跑，只是不再物化整行），
/// 于是换成被代理的那个事实本身——**窄化之后水位必须真的降下来**。
/// 水位不降＝没收敛＝这条契约破，形状与原断言一致，且不再依赖任何实现细节。
#[test]
fn narrowing_inserts_still_trigger_full_width_rescan() {
    // 每份夹具都把"最宽行"放在将被窄化的那一行：不收敛就会留一个过估的水位。
    let filler: String = (0..300).map(|i| format!("row{i}\n")).collect();
    // ① 替换选区 = 删旧内容 + 插新内容：行 0 从 60 列窄到 11 列
    let text = format!("{}\n{}", "x".repeat(60), filler);
    let mut c = core_with(&text);
    assert_eq!(c.max_line_cols, 60, "夹具自检：起始水位由行 0 抬高");
    c.cursor = CursorPos { line: 0, col: 60 };
    c.anchor = Some(CursorPos { line: 0, col: 10 });
    c.insert_str("y");
    assert_eq!(
        c.max_line_cols, 11,
        "选区替换后应仍走一次全量收敛（不能一并复位掉）：水位该从 60 降到 11"
    );
    // ② 覆写态把汉字换掉：行字符数不变而显示列变窄（30 個漢字 = 60 列 → 59 列）
    let text2 = format!("{}\n{}", "漢".repeat(30), filler);
    let mut o = core_with(&text2);
    assert_eq!(o.max_line_cols, 60, "夹具自检：起始水位由汉字行抬高");
    o.overwrite = true;
    o.cursor = CursorPos { line: 0, col: 0 };
    o.insert_str("a");
    assert_eq!(
        o.max_line_cols, 59,
        "覆写插入后应仍走一次全量收敛：60 列被换成 59 列，水位不降＝没收敛"
    );
}

/// P45 回归 4：缩短类编辑后 `max_line_cols` 过冷却窗收敛——水平滚动条
/// 不会常驻不消（旧取舍：只升不降）。
#[test]
fn max_line_cols_converges_after_shrinking_edits() {
    let mut c = core_with(&format!("{}\n短", "x".repeat(100)));
    c.set_viewport_width(400.0);
    assert!(c.max_line_cols >= 100, "长行抬高水位");

    // 删除 1 字符：ensure_visible→clamp 链上 stale 首次触发即收敛
    // （checked=None 视为已过冷却窗）
    c.cursor = CursorPos { line: 0, col: 100 };
    c.backspace();
    assert_eq!(c.max_line_cols, 99, "删除后水位即刻收敛到 99");
    assert!(!c.max_cols_stale, "收敛后清除标记");

    // 同一冷却窗内再删：限流生效，不立即全量重算（50MB 文档防每删
    // 一次 O(n)）——水位暂保持 99（过估 1 列，滚动条宽度误差可忽略）
    c.cursor = CursorPos { line: 0, col: 99 };
    c.backspace();
    assert!(c.max_cols_stale, "冷却窗内仍保持待收敛标记");
    assert!(c.max_line_cols >= 98, "限流期内不重算（旧高水位暂存）");

    // 越过冷却窗后任一钳制路径触发全量重算 → 收敛
    c.max_cols_checked = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    c.clamp_scroll_horizontal();
    assert!(!c.max_cols_stale, "收敛后清除标记");
    assert_eq!(c.max_line_cols, 98, "最宽行 = 收缩后的 98 字符行");

    // 整文档替换为短内容（再经编辑路径）→ 收敛到 2 列
    c.cursor = CursorPos { line: 0, col: 1 };
    c.select_all();
    c.replace_selection("短");
    c.max_cols_checked = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    c.clamp_scroll_horizontal();
    assert_eq!(c.max_line_cols, 2, "「短」= 2 列");

    // 再输入长内容：水位随输入即时抬高（不影响即时滚动行为）
    c.cursor = CursorPos { line: 0, col: 1 };
    c.insert_str(&"y".repeat(50));
    assert!(c.max_line_cols >= 50);
}

/// P45 回归 5：水平行程统一口径——真实行宽证据并入行程上限。
#[test]
fn content_width_merges_column_highwater_and_real_rows() {
    let mut c = core_with("a");
    c.set_row_layout(0, vec![0.0, 200.0]); // 注入超宽真实行（如全宽符号）
    assert_eq!(c.content_width_px(), 200.0, "真实行宽接管行程");
    c.row_layouts.clear();
    c.max_row_width_px = 0.0;
    assert_eq!(
        c.content_width_px(),
        c.max_line_cols as f32 * c.char_width(),
        "无注入回退列模型"
    );
}

/// P46 结论固化：bounds 宽度**不**影响 glyph 生成数量——cosmic-text 对
/// 无换行长行全量 shape（视口宽 bounds 与 INFINITY 出的字形一样多）；
/// 「41 字封顶」的截断不在 shape 层（headless 像素实验
/// `headless_render_shows_characters_beyond_old_viewport_bound`
/// 同证绘制层两版均无截断）。
#[test]
fn paragraph_shapes_all_glyphs_regardless_of_bounds() {
    let text: String = "字".repeat(41);
    let make = |bounds: Size| {
        <iced::Renderer as core_text::Renderer>::Paragraph::with_text(core_text::Text {
            content: text.as_str(),
            bounds,
            size: Pixels(16.0),
            line_height: core_text::LineHeight::Absolute(Pixels(22.0)),
            font: BODY_FONT,
            align_x: core_text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: core_text::Shaping::Advanced,
            wrapping: core_text::Wrapping::None,
        })
    };
    let glyphs = |p: &<iced::Renderer as core_text::Renderer>::Paragraph| {
        p.buffer()
            .layout_runs()
            .map(|run| run.glyphs.len())
            .sum::<usize>()
    };
    let limited_count = glyphs(&make(Size::new(570.0, 22.0)));
    let full_count = glyphs(&make(Size::new(f32::INFINITY, 22.0)));
    eprintln!(
        "[诊断] bounds=570px → {limited_count} 字形；bounds=∞ → {full_count} 字形（41 汉字）"
    );
    assert!(limited_count >= 41, "视口宽 bounds 也必须 shape 全部字形");
    assert!(full_count >= 41, "无限宽 bounds 必须 shape 全部字形");
    assert_eq!(limited_count, full_count, "bounds 不改变字形数量");
}

// ---------- P66 像素级平滑滚动：行号随动 ----------

#[test]
fn p66_fractional_scroll_top_survives_clamp() {
    // 触控板像素平滑的核心契约：小数滚动位不被吸附到整数行
    // （P59 的 round 曾把它钳成整数——用户看到「内容整行瞬跳、
    // 行号钉死在固定槽位」的直接根因）
    let mut c = core_with(&"l\n".repeat(200));
    c.set_viewport_height(220.0);

    c.scroll_by_lines(-2.5);
    assert!(
        (c.scroll_top - 2.5).abs() < 1e-4,
        "小数滚动位必须保留，实际 {}",
        c.scroll_top
    );

    c.scroll_by_lines(-0.4);
    c.clamp_scroll();
    assert!(
        (c.scroll_top - 2.9).abs() < 1e-4,
        "clamp 只钳范围不取整，实际 {}",
        c.scroll_top
    );

    // 头部越界仍归零；尾部超界仍钳到行程内（+1 行余量语义不变）
    c.scroll_top = -7.0;
    c.clamp_scroll();
    assert_eq!(c.scroll_top, 0.0);
}

// 渲染一帧编辑器画布（P66 对拍脚手架）：控件摆在 (50,60) 尺寸 600×300，
// 白色底。（注：原为某脚手架函数的文档，函数已随重构移除，降级为普通
// 注释保留背景信息。）

/// P46 诊断：滚动条出现阈值必须与「当前文档最宽行的真实像素宽」一致——
/// 实测列宽注入后，90 ASCII 字符（720px）在 800px 视口内**不**出现滚动条；
/// 未实测（9px 假设）或文档确有超宽行时出现。此测试钉住判定口径，
/// 防止任何一侧高估导致「文字还没占满右边滚动条就出现」。
#[test]
fn hscrollbar_threshold_matches_real_content_width() {
    // 90 ASCII 字符 × 实测 8px = 720px < 视口 800px → 不出现
    let mut c = core_with(&"x".repeat(90));
    c.set_viewport_width(800.0);
    c.set_measured_char_width(8.0);
    c.recompute_max_line_cols();
    assert_eq!(c.max_line_cols, 90);
    assert_eq!(c.content_width_px(), 720.0, "实测 8px 下行程=真实宽");
    let view = c.text_viewport_w();
    assert!(
        !HScrollbar::measure(c.content_width_px(), view, 800.0, 0.0).needed,
        "720px 内容在 800px 视口内不得出现滚动条"
    );
    // 同文档注入真实行宽（此处与列模型一致），口径不变
    c.set_row_layout(0, {
        let mut xs = Vec::with_capacity(91);
        for i in 0..=90 {
            xs.push(i as f32 * 8.0);
        }
        xs
    });
    assert_eq!(c.content_width_px(), 720.0);
    assert!(!HScrollbar::measure(c.content_width_px(), view, 800.0, 0.0).needed);
    // 超宽行（200 字符 = 1600px > 800）→ 出现
    c.insert_str(&"x".repeat(110)); // 90+110=200 字符
    assert_eq!(c.max_line_cols, 200);
    c.set_measured_char_width(8.0);
    let needed = HScrollbar::measure(c.content_width_px(), view, 800.0, 0.0).needed;
    assert!(needed, "1600px 内容在 800px 视口内必须出现滚动条");
    // 未实测（回退 9px 假设）：90→810px > 800 → 确实会出现（P42 未生效时的
    // 高估留痕——这正是「文字没占满滚动条就出现」的机制面之一）
    let mut c2 = core_with(&"x".repeat(90));
    c2.set_viewport_width(800.0);
    c2.recompute_max_line_cols();
    assert_eq!(c2.content_width_px(), 810.0);
    assert!(
        HScrollbar::measure(c2.content_width_px(), c2.text_viewport_w(), 800.0, 0.0).needed,
        "9px 假设下 810px > 800px 出现——文档化：实测注入后消失"
    );
}

#[test]
fn set_font_size_clamps_and_rescales_metrics() {
    use editpad_core::settings::{MAX_FONT_SIZE, MIN_FONT_SIZE};

    let mut c = core_with("hello\nworld\n");
    c.set_font_size(MAX_FONT_SIZE + 1.0); // 越上界被夹紧
    assert_eq!(c.font_size(), MAX_FONT_SIZE);
    c.set_font_size(MIN_FONT_SIZE - 1.0); // 越下界被夹紧
    assert_eq!(c.font_size(), MIN_FONT_SIZE);
    c.set_font_size(f32::NAN); // 非有限值回退默认
    assert_eq!(c.font_size(), 16.0);

    c.set_font_size(20.0);
    // 断言具体值：20 × 1.375 与 20 × 0.5625 均为二进制精确值
    assert_eq!(c.line_height(), 27.5);
    assert_eq!(c.char_width(), 11.25);

    // 字号变大后同样视口可见行数变少（用长文档避免被文档末尾夹平）
    let mut long = core_with(&(0..200).map(|i| format!("l{i}\n")).collect::<String>());
    long.set_viewport_height(220.0);
    long.set_font_size(16.0);
    let (_, last_16) = long.visible_range();
    long.set_font_size(MAX_FONT_SIZE);
    let (_, last_big) = long.visible_range();
    assert!(last_big < last_16, "字号变大后可见行应变少");
}

#[test]
fn set_font_size_keeps_cursor_visible() {
    let mut c = core_with(&(0..500).map(|i| format!("line{i}\n")).collect::<String>());
    c.set_viewport_height(400.0);
    c.set_font_size(24.0);
    c.jump_to_line(480);
    // 字号再调大也不得把光标挤出视口（ensure_visible 的不变量以浮点 scroll_top 表述）
    c.set_font_size(28.0);
    let cursor_row = 479.0;
    let rows_in_view = c.viewport_height() / c.line_height();
    assert!(c.scroll_top <= cursor_row, "光标行应在视口顶之下");
    assert!(
        cursor_row <= c.scroll_top + rows_in_view - 1.0 + 1e-3,
        "光标行应在视口底之上"
    );
}

// ---------- P3 滚轮方向契约 ----------

#[test]
fn scroll_by_lines_sign_contract_matches_winit() {
    // winit 约定：滚轮上推上报 LineDelta(y=+1)（"positive Y means moving the
    // content down"，即视口向文档头方向走）。控件层把 y×3 直接传给本方法，
    // 因此契约是：正数 → scroll_top 减小（看到更早的内容）；负数反之。
    let mut c = core_with(&(0..200).map(|i| format!("l{i}\n")).collect::<String>());
    c.set_viewport_height(220.0);
    c.scroll_top = 50.0;
    c.clamp_scroll();

    c.scroll_by_lines(3.0); // 滚轮上推一格
    assert!(
        (c.scroll_top - 47.0).abs() < 1e-4,
        "上推应向文档头滚动，实际 {}",
        c.scroll_top
    );

    c.scroll_by_lines(-6.0); // 滚轮下推两格
    assert!(
        (c.scroll_top - 53.0).abs() < 1e-4,
        "下推应向文档尾滚动，实际 {}",
        c.scroll_top
    );

    // 头部钳制：继续上推不得变负
    c.scroll_by_lines(100.0);
    assert_eq!(c.scroll_top, 0.0);
}

// ---------- P13 水平滚动 ----------

fn core_with_wide_line() -> EditorCore {
    // 一条 1000 列的超长行 + 若干短行：内容必然超出任何常规视口宽
    let mut c = core_with(&format!("{}\nshort\n", "x".repeat(1000)));
    c.set_viewport_width(400.0);
    c
}

#[test]
fn hscrollbar_geometry_mirrors_vertical_contract() {
    let char_w = 16.0 * 0.5625;
    let content_px = 1000.0 * char_w;

    // 内容不超宽 → 不需要水平滚动条
    let fit = HScrollbar::measure(100.0, 400.0, 800.0, 0.0);
    assert!(!fit.needed);
    assert!(!HScrollbar::measure(0.0, 400.0, 800.0, 0.0).needed);

    // 超宽 → 出现，滑块宽 ∝ 视口占比（未触底时）
    let sb = HScrollbar::measure(content_px, 400.0, 800.0, 0.0);
    assert!(sb.needed);
    let expect_w = (sb.track_w * 400.0 / content_px).clamp(THUMB_MIN_W, sb.track_w);
    assert!((sb.thumb_w - expect_w).abs() < 1e-3);
    assert!(sb.thumb_w > THUMB_MIN_W, "此比例下不应触底");

    // 极宽内容（20 万列）滑块触底到最小宽度
    let huge = HScrollbar::measure(200_000.0 * char_w, 400.0, 800.0, 0.0);
    assert_eq!(huge.thumb_w, THUMB_MIN_W);

    // 拖拽逆映射恒等；两端夹紧
    for &scroll in &[0.0f32, 100.0, 777.7] {
        let back =
            sb.scroll_for_thumb_x(sb.thumb_x + scroll / sb.range_px * (sb.track_w - sb.thumb_w));
        assert!(
            (back - scroll.min(sb.range_px)).abs() < 0.01,
            "scroll={scroll} 反解={back}"
        );
    }
    assert_eq!(sb.scroll_for_thumb_x(sb.track_x - 40.0), 0.0);
    assert!((sb.scroll_for_thumb_x(sb.track_x + sb.track_w) - sb.range_px).abs() < 1e-3);

    // 轨道点击把滑块中心对准点击处
    let click = sb.track_x + sb.track_w * 0.8;
    let scrolled = sb.scroll_for_track_click(click);
    let after = HScrollbar::measure(content_px, 400.0, 800.0, scrolled);
    let center_after = after.thumb_x + after.thumb_w / 2.0;
    assert!((center_after - click).abs() < 1.5);

    // 命中区只在下缘窄带
    assert!(!sb.hits(400.0, 700.0, 720.0), "中部不得算命中");
}

#[test]
fn wide_document_tracks_max_cols_and_enables_hscroll() {
    let mut c = core_with_wide_line();
    c.set_viewport_height(300.0);
    assert_eq!(c.max_line_display_cols(), 1000, "reset 时应精确重算最宽行");

    // 高水位只上调：编辑短行不缩水，编辑出更长的行要跟上
    c.cursor = CursorPos { line: 1, col: 5 };
    c.insert_str("yyyyyyyyyy"); // 短行 15 列，仍小于 1000
    assert_eq!(c.max_line_display_cols(), 1000);
    c.cursor = CursorPos { line: 2, col: 0 };
    c.insert_str(&"z".repeat(1200)); // 更长的新行
    assert_eq!(c.max_line_display_cols(), 1200);

    // 整体替换后精确重算（高水位回落）
    c.replace_whole_document(Document::from_str("tiny"));
    assert_eq!(c.max_line_display_cols(), 4);
}

#[test]
fn ensure_visible_follows_cursor_horizontally() {
    let mut c = core_with_wide_line();
    c.set_viewport_height(300.0);
    assert_eq!(c.scroll_left, 0.0);

    // 光标放到超长行末尾 → 视口右移让行尾可见
    c.cursor = CursorPos { line: 0, col: 1000 };
    c.ensure_visible_pub();
    assert!(c.scroll_left > 0.0, "行尾光标必须推动横向滚动");

    // 光标回到行首（Home/左移到 0 列）→ 视口回到最左
    c.cursor = CursorPos { line: 0, col: 0 };
    c.ensure_visible_pub();
    assert_eq!(c.scroll_left, 0.0, "第 0 列必须滚回左缘");

    // 手动横滚到中间再点视口内的位置 → 不打扰当前横向位置
    c.scroll_by_columns(50.0);
    let mid = c.scroll_left;
    c.cursor = CursorPos { line: 0, col: 60 };
    c.ensure_visible_pub();
    assert!(
        (c.scroll_left - mid).abs() < f32::EPSILON.max(mid * 1e-6),
        "可见范围内的光标不得扰动横向滚动"
    );
}

#[test]
fn scroll_by_columns_clamps_to_content_width() {
    let mut c = core_with_wide_line();
    c.clamp_scroll_horizontal();
    assert_eq!(c.scroll_left, 0.0, "空行程时保持 0");

    c.scroll_by_columns(-5000.0);
    assert_eq!(c.scroll_left, 0.0, "左向越界夹到 0");

    c.scroll_by_columns(f32::MAX / 2.0); // 巨量右滚 → 夹到最大行程
    let max_expected = (c.max_line_display_cols() as f32 * c.char_width()) - c.text_viewport_w();
    assert!(
        (c.scroll_left - max_expected).abs() < 1.0,
        "右缘应贴住最宽行"
    );
}

#[test]
fn hit_test_accounts_for_horizontal_scroll_offset() {
    let mut c = core_with_wide_line();
    c.set_viewport_height(300.0);
    // 同一文档坐标的列，在滚动前后用相差 scroll_left 的 x 点击应命中同列
    let gutter = c.gutter_width();
    let char_w = c.char_width();
    let target_col = 20usize;

    c.scroll_left = 0.0;
    let hit_unscrolled = c.hit_test(gutter + target_col as f32 * char_w + 1.0, 10.0);
    c.scroll_by_columns(30.0); // 视口右移 30 列
    let hit_scrolled = c.hit_test(gutter + (target_col as f32 - 30.0) * char_w + 1.0, 10.0);
    assert_eq!(hit_unscrolled.col, target_col);
    assert_eq!(
        hit_scrolled.col, target_col,
        "横滚后命中测试必须补偿 scroll_left"
    );
}

#[test]
fn caret_rect_shifts_by_scroll_left() {
    let mut c = core_with_wide_line();
    c.set_viewport_height(300.0);
    c.cursor = CursorPos { line: 0, col: 100 };
    c.ensure_visible_pub();
    let before = c.caret_rect_relative().x;

    c.scroll_by_columns(40.0);
    let after = c.caret_rect_relative().x;
    assert!(
        (before - after - 40.0 * c.char_width()).abs() < 1e-3,
        "光标矩形必须随横向滚动平移（IME 候选框与绘制共用此路径）"
    );
}

// ---------- 健壮性边界用例批 ----------

#[test]
fn oversized_line_number_jump_clamps_to_last_line() {
    // 「跳转到行」输入 usize::MAX / 手改配置等极端值不得 panic，
    // 必须夹紧到文档末行（ropey 越界是 panic 不是错误）
    let mut c = core_with("l1\nl2\nl3");
    c.jump_to_line(usize::MAX);
    assert_eq!(c.cursor.line, 2, "超大行号应落到末行");
    c.jump_to_line(0); // 0 与 1 等价（1 起）
    assert_eq!(c.cursor.line, 0);
    c.jump_to_line(2);
    assert_eq!(c.cursor.line, 1);

    // 带尾换行的文档：末行是换行后的空行，同样不得越界
    let mut trailing = core_with("l1\nl2\n");
    trailing.jump_to_line(usize::MAX);
    assert_eq!(trailing.cursor.line, 2);
}

#[test]
fn restore_view_places_cursor_and_scroll_without_side_effects() {
    // P30：会话恢复定位入口——越界夹紧、非有限滚动消毒、无撤销副作用
    let mut c = core_with("第一行\r\nsecond\r\n第三行");
    c.restore_view(usize::MAX, usize::MAX, f32::NAN, f32::INFINITY);
    assert_eq!(
        c.cursor,
        CursorPos { line: 2, col: 3 },
        "越界行列必须夹紧到文档末行末列（显示口径不计 \\r）"
    );
    assert_eq!(c.scroll_top, 0.0, "NaN/inf 滚动值消毒归零");
    assert_eq!(c.scroll_left, 0.0);

    // 负值被钳回左上角
    c.restore_view(1, 3, -5.0, -5.0);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 3 });
    assert_eq!(c.scroll_top, 0.0);
    assert_eq!(c.scroll_left, 0.0);

    // 无副作用：不进撤销栈、不置脏（undo/redo 栈保持为空）
    assert!(c.undo_stack.is_empty() && c.redo_stack.is_empty());

    // 空文档同样不得 panic（恢复一个空页的光标位置）
    let mut empty = core_with("");
    empty.restore_view(9, 9, 100.0, 100.0);
    assert_eq!(empty.cursor, CursorPos { line: 0, col: 0 });

    // 视口内有余量时合法值原样落位（31 行 + 120 列长行提供双向行程；
    // 视口压到 5 行高让纵向行程覆盖 20px；第 10 行是 3 字符的 "row"，
    // 超出列宽的请求同样按显示口径夹紧）
    let mut wide = core_with(&format!("{}\n{}", "x".repeat(120), "row\n".repeat(30)));
    wide.set_viewport_height(wide.line_height() * 5.0);
    wide.restore_view(10, 2, 20.0, 40.0);
    assert_eq!(wide.cursor, CursorPos { line: 10, col: 2 });
    assert!(
        (wide.scroll_top - 20.0).abs() < 1e-4,
        "行程内的纵向滚动应原样保留，实际 {}",
        wide.scroll_top
    );
    assert!(
        (wide.scroll_left - 40.0).abs() < 1e-4,
        "行程内的横向滚动应原样保留，实际 {}",
        wide.scroll_left
    );
}

#[test]
fn single_line_document_edges_are_noops_not_panics() {
    let mut c = core_with("only");
    assert_eq!(c.doc.line_count(), 1);

    // 文档首退格 / 文档尾 Delete：无变化不崩溃
    c.backspace();
    assert_eq!(c.doc.to_text(), "only");
    c.cursor = CursorPos { line: 0, col: 4 };
    c.delete_forward();
    assert_eq!(c.doc.to_text(), "only");

    // 行内移动到边界后继续同向移动被吸收
    c.apply_motion(Motion::DocEnd, false);
    c.apply_motion(Motion::Right, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 4 });
    c.apply_motion(Motion::DocStart, false);
    c.apply_motion(Motion::Left, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 0 });
}

#[test]
fn four_byte_emoji_survives_edit_roundtrip() {
    // 4 字节字符（U+1F680）在插入/撤销/保存口径下都是普通标量
    let mut c = core_with("");
    c.insert_str("发射🚀!");
    assert_eq!(c.doc.to_text(), "发射🚀!");
    assert_eq!(c.doc.text_len(), 4, "emoji 按 1 个 Unicode 标量计");

    c.insert_str("\n更多🛰内容\n");
    assert!(c.undo());
    assert_eq!(
        c.doc.to_text(),
        "发射🚀!",
        "撤销必须完整还原含 emoji 的状态"
    );

    // 分块原子保存往返（P19 路径对非 ASCII 同样透明）
    let dir = crate::test_scratch::dir("emoji-save");
    let target = dir.join("emoji.txt");
    editpad_core::save_document_atomic(&target, &c.doc).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "发射🚀!");
    std::fs::remove_dir_all(&dir).ok();
}

// ---------- 垂直滚动条 ----------

#[test]
fn scrollbar_hidden_when_content_fits() {
    // 内容不超视口 → 不需要滚动条（用户要求的核心行为）
    assert!(!VScrollbar::measure(10, 500.0, 22.0, 500.0, 0.0).needed);
    // 空文档 / 单行同样隐藏
    assert!(!VScrollbar::measure(0, 500.0, 22.0, 500.0, 0.0).needed);
    assert!(!VScrollbar::measure(1, 100.0, 22.0, 300.0, 0.0).needed);
}

#[test]
fn scrollbar_appears_on_overflow_with_proportional_thumb() {
    let (lines, lh, vh, wh) = (1000usize, 20.0, 400.0, 400.0);
    let sb = VScrollbar::measure(lines, vh, lh, wh, 0.0);
    assert!(sb.needed);

    // 滑块高度 = 视口占比 × 轨道高（未触底最小值时）
    let expect_h = (sb.track_h * vh / (lines as f32 * lh)).max(THUMB_MIN_H);
    assert!((sb.thumb_h - expect_h).abs() < 1e-3);
    assert!(sb.thumb_y >= sb.track_y);

    // 滚动到 clamp 允许的最大值（行数-可见行+1）→ 滑块应贴到轨道底部
    let max_scroll = lines as f32 - vh / lh + 1.0;
    let bot = VScrollbar::measure(lines, vh, lh, wh, max_scroll + 10.0);
    assert!(
        (bot.thumb_y + bot.thumb_h - (bot.track_y + bot.track_h)).abs() < 1e-2,
        "超出行程的 scroll_top 应被夹到滑块贴底"
    );
}

#[test]
fn thumb_drag_roundtrips_through_inverse_mapping() {
    let (lines, lh, vh, wh) = (2000usize, 22.0, 550.0, 800.0);
    for &scroll in &[0.0f32, 7.5, 123.4, 900.0] {
        let sb = VScrollbar::measure(lines, vh, lh, wh, scroll);
        assert!(sb.needed);
        // 滑块位置反解回 scroll_top 必须是恒等映射
        let back = sb.scroll_for_thumb_y(sb.thumb_y);
        assert!(
            (back - scroll.min(sb.range_lines)).abs() < 0.01,
            "scroll={scroll} 反解={back}"
        );
    }
    // 拖出上下边界都要夹紧
    let sb = VScrollbar::measure(lines, vh, lh, wh, 100.0);
    assert_eq!(
        sb.scroll_for_thumb_y(sb.track_y - 50.0),
        0.0,
        "拖过头=回到顶部"
    );
    let over = sb.scroll_for_thumb_y(sb.track_y + sb.track_h + 50.0);
    assert!((over - sb.range_lines).abs() < 1e-3, "拖到底=最大行程");
}

#[test]
fn track_click_centers_thumb_on_cursor() {
    let sb = VScrollbar::measure(1500usize, 660.0, 22.0, 660.0, 10.0);
    assert!(sb.needed);
    let click = sb.track_y + sb.track_h * 0.8;
    let scrolled = sb.scroll_for_track_click(click);
    // 点击后滑块中心应落在点击处附近（±1px）
    let after = VScrollbar::measure(1500usize, 660.0, 22.0, 660.0, scrolled);
    let center_after = after.thumb_y + after.thumb_h / 2.0;
    assert!(
        (center_after - click).abs() < 1.5,
        "点击 {click}，中心停在 {center_after}"
    );
}

#[test]
fn huge_document_keeps_grabbable_thumb_min_height() {
    // 50MB 场景：几十万行 → 视口占比极小，滑块不得小于可抓握的最小高度
    let sb = VScrollbar::measure(600_000usize, 800.0, 22.0, 800.0, 0.0);
    assert_eq!(sb.thumb_h, THUMB_MIN_H);
    // 最小滑块仍能覆盖完整行程
    let bottom = sb.scroll_for_thumb_y(sb.track_y + sb.track_h);
    assert!((bottom - sb.range_lines).abs() < 1e-3);
}

#[test]
fn scrollbar_flows_through_core_state() {
    // 经 EditorCore 的真实链路：设视口 → 推导 → 用逆映射模拟拖拽 → 夹紧
    let mut c = core_with(&"line\n".repeat(500));
    c.set_viewport_height(400.0);
    c.scroll_top = 12345.0; // 故意越界
    c.clamp_scroll();

    let sb = VScrollbar::measure(
        c.doc.line_count(),
        c.viewport_h,
        c.line_height(),
        400.0,
        c.scroll_top,
    );
    assert!(sb.needed);
    c.scroll_top = sb.scroll_for_thumb_y(sb.track_y + (sb.track_h - sb.thumb_h) * 0.5);
    c.clamp_scroll();
    assert!(c.scroll_top > 0.0 && c.scroll_top <= sb.range_lines);

    // 文档缩到视口内后滚动条消失
    c.reset_document(Document::from_str("short"));
    c.set_viewport_height(400.0);
    let sb = VScrollbar::measure(
        c.doc.line_count(),
        c.viewport_h,
        c.line_height(),
        400.0,
        c.scroll_top,
    );
    assert!(!sb.needed, "内容装得下就必须隐藏滚动条");

    // 命中区只在右侧窄带
    assert!(!sb.hits(798.0, 300.0, 800.0) || !sb.needed);
    assert!(
        !sb.hits(100.0, 300.0, 800.0),
        "正文区域不得算进滚动条命中区"
    );
}

// ---------- 光标闪烁 ----------

#[test]
fn caret_blink_phase_toggles_and_activity_forces_visible() {
    let mut c = core_with("hello");
    let t0 = std::time::Instant::now();
    assert!(c.caret_visible(), "初始相位可见");

    // 心跳翻转相位（P53 起按真实间隔门控：注入时钟逐拍推进 ~530ms）
    c.tick_blink_at(t0);
    assert!(!c.caret_visible(), "静止期应按相位隐没");
    c.tick_blink_at(t0 + std::time::Duration::from_millis(CARET_BLINK_MS));
    assert!(c.caret_visible());

    // 间隔不足一拍（P53 淡出动画的 33ms 快拍）：相位不得加速翻转
    c.tick_blink_at(t0 + std::time::Duration::from_millis(CARET_BLINK_MS + 33));
    assert!(c.caret_visible(), "快拍不得加速相位翻转");

    // 活动窗口：移动光标后 450ms 内无论相位都常显
    c.poke_caret();
    assert!(c.caret_visible());
    c.tick_blink_at(t0 + std::time::Duration::from_millis(CARET_BLINK_MS * 2)); // 相位翻到隐，但活动窗未过期
    assert!(c.caret_visible(), "活动窗口期内不得隐没");
}

#[test]
fn blink_tick_needed_tracks_whether_the_phase_is_on_screen() {
    // P279 契约：闪烁拍只在「这一拍有可能改变画面」时才留订阅——P117 之后
    // vendor 恒整视口栅格化，一条消息就是一整帧。判据两条：组字期应用光标
    // 根本不绘制（P167）⇒ 无事可做；滚动条淡出用同一条链驱动 ⇒ 必须留拍。
    let mut c = core_with("hello");
    let t0 = std::time::Instant::now();
    assert!(c.blink_tick_needed_at(t0), "无组字时闪烁链照常运行");

    c.ime_preedit("da pin yin".to_owned());
    assert!(
        !c.blink_tick_needed_at(t0),
        "组字期光标不画，这拍翻的相位没人看"
    );
    assert!(
        !c.caret_visible(),
        "同帧自证：判据报「不必」时光标确实不可见（否则就是摘掉了真在闪的链）"
    );

    // 淡出进行中：即使组字期也必须留拍（同一条链兼着动画驱动）
    c.sb_activity = Some(t0 - std::time::Duration::from_millis(SCROLLBAR_IDLE_MS as u64 + 5));
    assert!(c.scrollbar_fading_at(t0), "夹具自证：此刻确在淡出窗内");
    assert!(c.blink_tick_needed_at(t0), "淡出快拍不得因组字被摘");

    // 组字结束（上屏/取消都是一条消息，订阅随即重键）→ 恢复
    c.ime_preedit(String::new());
    assert!(c.blink_tick_needed_at(t0), "组字结束闪烁必须回来");
}

#[test]
fn caret_hidden_while_preedit_composing() {
    // P167：组字进行中应用光标恒隐藏——组字串自带插入点指示，应用光标
    // 叠画组字尾且随闪烁忽隐忽现，主流编辑器组字期均不显示文本光标
    // （用户对照截图复报「光标不对」）。空组字串不闸（等价无组字）。
    let mut c = core_with("hello");
    c.poke_caret();
    assert!(c.caret_visible(), "无组字时光标照常");

    c.ime_preedit("da pin yin".to_owned());
    assert!(!c.caret_visible(), "组字进行中光标必须隐藏");

    // 闪烁相位翻转、活动窗过期都不改变隐藏闸
    c.tick_blink_at(std::time::Instant::now());
    assert!(!c.caret_visible(), "组字中相位无关");

    // 组字结束（上屏/取消）光标恢复
    c.ime_preedit(String::new());
    assert!(c.caret_visible(), "组字结束后光标恢复");
}

#[test]
fn reduce_motion_keeps_caret_and_scrollbar_still_without_tick() {
    let mut c = core_with("hello");
    let t0 = std::time::Instant::now();
    c.blink_on = false;
    c.sb_activity = Some(t0 - std::time::Duration::from_secs(5));
    c.set_reduce_motion(true);

    assert!(c.caret_visible(), "减少动画时光标应常显，不按相位隐没");
    assert_eq!(c.scrollbar_visibility_at(t0), 1.0, "滚动条不再淡出");
    assert!(!c.scrollbar_fading_at(t0));
    assert!(!c.blink_tick_needed_at(t0), "只服务于动效的闪烁拍应停掉");
    c.tick_blink_at(t0 + std::time::Duration::from_millis(CARET_BLINK_MS * 2));
    assert!(c.caret_visible(), "即使收到迟到节拍也不得翻成隐藏相位");

    // 组字期间主光标仍隐藏，由组字串自己的插入点替代；系统偏好不能破坏这条语义。
    c.ime_preedit("pin".to_owned());
    assert!(!c.caret_visible());
    c.ime_preedit(String::new());

    c.set_reduce_motion(false);
    assert!(c.blink_tick_needed_at(std::time::Instant::now()));
    assert!(c.caret_visible(), "退出后先给一个完整活动窗，不立刻隐没");
    assert!(
        c.scrollbar_visibility() > 0.99,
        "退出后先可见再按原节奏淡出"
    );
}

// ---------- 拖选边缘自动滚动 ----------

#[test]
fn drag_edge_autoscroll_pushes_viewport_toward_pointer() {
    // 语义：行/列增量与 scroll_by_lines/columns 入参同号——
    // 顶缘 dy>0（向文档头）、底缘 dy<0（向文档尾）、左缘 dx<0、右缘 dx>0
    let probe = |x: f32, y: f32| {
        let c = core_with(&"x\n".repeat(50));
        c.edge_scroll_delta(x, y, 800.0, 600.0)
    };

    let (dx, dy) = probe(400.0, 10.0);
    assert!(dy > 0.0 && dx == 0.0, "顶缘应向文档头推进且无横向分量");

    let (dx, dy) = probe(400.0, 590.0);
    assert!(dy < 0.0 && dx == 0.0, "底缘应向文档尾推进");

    assert_eq!(probe(400.0, 300.0), (0.0, 0.0), "安全区中点无滚动");

    let (dx_l, _) = probe(8.0, 300.0);
    assert!(dx_l < 0.0, "左缘应向文档头方向横滚");
    let (dx_r, _) = probe(792.0, 300.0);
    assert!(dx_r > 0.0, "右缘应向文档尾方向横滚");
}

// ---------- 第 61 轮：括号匹配 ----------

#[test]
fn bracket_match_adjacency_and_none() {
    let mut c = core_with("()\nfoo\n");
    // 光标在 '(' 前：右侧字符优先
    c.cursor = CursorPos { line: 0, col: 0 };
    assert_eq!(c.bracket_match(), Some((0, 1)));
    // 光标在 ')' 后：左侧字符兜底
    c.cursor = CursorPos { line: 0, col: 2 };
    assert_eq!(c.bracket_match(), Some((1, 0)));
    // 光标在两括号之间：右侧 ')' 优先（停在括号前口径）
    c.cursor = CursorPos { line: 0, col: 1 };
    assert_eq!(c.bracket_match(), Some((1, 0)));
    // 无括号邻接
    c.cursor = CursorPos { line: 1, col: 1 };
    assert_eq!(c.bracket_match(), None);
    // 文档尾（光标偏移 == text_len）：左兜底仍可用（']' 配 '['）
    let mut d = core_with("x[]");
    d.cursor = CursorPos { line: 0, col: 3 };
    assert_eq!(d.bracket_match(), Some((2, 1)));
    // 孤立括号无配对 → None（"x{" 的 { 等不到闭括号，勘误初版用例：
    // 该场景正确答案就是 None）
    let mut e = core_with("x{");
    e.cursor = CursorPos { line: 0, col: 2 };
    assert_eq!(e.bracket_match(), None);
    // 空文档
    assert_eq!(core_with("").bracket_match(), None);
}

#[test]
fn bracket_match_multiline_nested_and_crlf() {
    // 跨行嵌套：外层 ( 配对到最后一行的 )
    let mut c = core_with("f(\n  g(1)\n)\n");
    c.cursor = CursorPos { line: 0, col: 2 };
    // 偏移口径：'f'0 '('1 '\n'2 '  '3,4 'g'5 '('6 '1'7 ')'8 '\n'9 ')'10
    assert_eq!(c.bracket_match(), Some((1, 10)));
    // 内层配对不受外层干扰（光标在 ')' 后 → 邻接括号在前：(8,6)）
    c.cursor = CursorPos { line: 1, col: 6 };
    assert_eq!(c.bracket_match(), Some((8, 6)));
    // CRLF 文档：\r 计 1 字符，配对偏移仍精确
    let mut d = core_with("a(\r\nb)\r\n");
    // 偏移：'a'0 '('1 '\r'2 '\n'3 'b'4 ')'5
    d.cursor = CursorPos { line: 0, col: 2 };
    assert_eq!(d.bracket_match(), Some((1, 5)));
    d.cursor = CursorPos { line: 1, col: 1 };
    assert_eq!(d.bracket_match(), Some((5, 1)));
    // 三种括号各自独立计数
    let mut e = core_with("([)]"); // 交叉不配平：'(' 向后扫先遇 ')' 归零
    e.cursor = CursorPos { line: 0, col: 0 };
    assert_eq!(
        e.bracket_match(),
        Some((0, 2)),
        "同对独立计数（主流朴素口径）"
    );
}

#[test]
fn bracket_jump_toggles_sides_and_noop_without_match() {
    let mut c = core_with("ab(cd)\n");
    // 光标在 '(' 前 → 跳到 ')' 后
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.jump_to_matching_bracket());
    assert_eq!(c.cursor, CursorPos { line: 0, col: 6 });
    // 再按：光标在 ')' 后 → 跳回 '(' 前（往返手感）
    assert!(c.jump_to_matching_bracket());
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
    // 无括号邻接：不动
    c.cursor = CursorPos { line: 0, col: 0 };
    assert!(!c.jump_to_matching_bracket());
    assert_eq!(c.cursor, CursorPos { line: 0, col: 0 });
    // 未配平：不动
    let mut d = core_with("(abc\n");
    d.cursor = CursorPos { line: 0, col: 0 };
    assert!(!d.jump_to_matching_bracket());
    // 跳转不产撤销快照（纯光标移动）
    assert!(c.undo_stack.is_empty());
}

#[test]
fn bracket_cache_invalidates_on_content_change_same_cursor() {
    let mut c = core_with("a()");
    c.cursor = CursorPos { line: 0, col: 2 }; // ( 与 ) 之间：右邻 ')' 在前
    assert_eq!(c.bracket_match(), Some((2, 1)));
    // 选区替换 ')' 为 'x'：光标原地不动、内容已变 → 不得吐陈旧缓存
    c.cursor = CursorPos { line: 0, col: 2 };
    c.anchor = Some(CursorPos { line: 0, col: 3 });
    c.insert_str("x");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 3 });
    // 光标回到原查询位（替换后列不变），文档已是 "a(x"
    c.cursor = CursorPos { line: 0, col: 2 };
    assert_eq!(
        c.bracket_match(),
        None,
        "同光标位内容已变，缓存必须已失效（invalidate 汇点清缓存）"
    );
}

#[test]
fn bracket_cache_invalidates_on_undo_redo_and_doc_replacement() {
    // 第 61 轮审查发现：undo/redo/reset_document/replace_whole_document
    // 四条整体换文路径旧实现直接调 highlight 失效、绕过
    // invalidate_highlight_from 汇点——光标键控的括号匹配缓存对
    // 「同位异文」吐陈旧结果（撤销落点恰为缓存键时高亮丢失/跳转失灵）。
    let mut c = core_with("(y)");
    c.cursor = CursorPos { line: 0, col: 1 };
    assert_eq!(c.bracket_match(), Some((0, 2)));
    // 打字改内容（常规路径本就清缓存）→ 移回同位再查（在新内容上重建缓存）
    c.cursor = CursorPos { line: 0, col: 2 };
    c.insert_str("z"); // 文档变 "(yz)"，光标落 col3
    c.cursor = CursorPos { line: 0, col: 2 };
    assert_eq!(c.bracket_match(), None, "新内容 (yz) 同位无匹配");
    // 撤销：内容回 "(y)"、快照光标恰落回缓存键 (0,2)——此时右邻恰是
    // ')' 自身，必须重算出 (2,0) 而非吐缓存里的 None
    assert!(c.undo());
    assert_eq!(
        c.bracket_match(),
        Some((2, 0)),
        "撤销后同光标位必须按恢复后的内容重算（缓存已随汇点清空）"
    );
    // 重做对称：回到 "(yz)" 同位 → None
    assert!(c.redo());
    assert_eq!(c.bracket_match(), None);

    // reset_document（加载文件/静默重载 P50 路径）：光标复位 (0,0)
    // 恰是常见缓存键
    let mut d = core_with("()");
    d.cursor = CursorPos { line: 0, col: 0 };
    assert_eq!(d.bracket_match(), Some((0, 1)));
    d.reset_document(editpad_core::Document::from_str("hello"));
    assert_eq!(d.cursor, CursorPos::default());
    assert_eq!(d.bracket_match(), None, "静默重载后不得吐旧文档的陈旧配对");

    // replace_whole_document（全部替换路径）：同样复位到 (0,0)
    let mut e = core_with("()");
    e.cursor = CursorPos { line: 0, col: 0 };
    assert_eq!(e.bracket_match(), Some((0, 1)));
    e.replace_whole_document(editpad_core::Document::from_str("world"));
    assert_eq!(e.bracket_match(), None, "全部替换后不得吐陈旧配对");
}

// ---------- 第 73 轮 ⑯：软换行（自动换行）接线 ----------
//
// 视口宽 300 → 列预算 = (300 − gutter(≈49))/9 ≈ 27 列（P95 起不预留
// 滚动条槽位）；行高 = 16×1.375 = 22px。开态后所有断言以
// wrap_max_cols() 实时取值推导，不硬编码字体度量。

/// 折行开态 core：两行各 50 字符 + 一行 70 字符（未尾行）。
fn wrap_core(text: &str) -> EditorCore {
    let mut c = core_with(text);
    c.set_viewport_width(300.0);
    c.set_viewport_height(220.0);
    c.set_word_wrap(true);
    c
}

/// 惰性收敛（v1 模型披露：enable/reset 后 BIT 暂记「每行一段」，
/// 行被查询才差值更新；生产里 draw 每帧遍历可见行即收敛）。
/// 本助手把全部行查询一遍，令 `visual_rows_total` 反映真实总值。
fn wrap_converge(c: &mut EditorCore) {
    let n = c.doc.line_count();
    for l in 0..n {
        let t = c.line_text(l);
        c.segments_of_line(l, &t);
    }
}

/// P293b 护栏：**来回滚**不许让同一行在一帧里被物化两次（逐出窗口的外扩量是拍的，
/// 这条就是它的仪表）。
///
/// 形状：先顺滚 12 屏、再原路退回 12 屏，每步按生产口径设窗口并问 14 行 ×2 次
/// （正文 + 选区带两个消费者）。一行只该物化一次 ⇒ 每步上界就是行数 14。
/// 实测（P293 之后的现行策略）：
///
/// - 每行 2000 字符：顺滚每步 14，退回每步 **0**（额度充裕，退回来的屏一条都不用重取）；
/// - 每行 20000 字符：顺滚每步 14，退回每步 14（额度紧 ⇒ 重取一次是地板），
///   其中一步 **3**（那一屏大部分还在表里）；**没有出现 28**。
///
/// 对照＝把逐出的筛选改成恒 `false`（等价于 P293 之前"满了就拒绝入表"）重跑：
/// 顺滚自第 8 步起、以及退回的每一步都出现 **28**，本用例当场红。
///
/// ⚠️ 别把退回时的 14 读成浪费：那是被顺滚的逐出清掉之后的**重取地板**，一行一次；
/// 真要降它得加大额度或改逐出策略，而加大额度是要按内存预算点单的决策，不是本用例的主张。
#[test]
fn p293b_pingpong_scroll_never_materializes_a_line_twice() {
    let rows = 14usize;
    for len in [2_000usize, 20_000] {
        let lines = 400usize;
        let text: String = (0..lines)
            .map(|i| format!("{i:05}{}\n", "x".repeat(len - 5)))
            .collect();
        let mut c = core_with(&text);
        assert_eq!(
            c.doc.line_count(),
            lines + 1,
            "夹具自检：{lines} 行带尾换行 ⇒ ropey 数到 {}+1（少了 `\\n` 就变成一整行，\
             越界早退不计入取串数，读数会假降为 0）",
            lines
        );
        c.set_viewport_width(600.0);
        c.set_viewport_height(300.0);
        let mut worst = 0usize;
        let mut per = Vec::new();
        for step in (0..12).chain(0..12) {
            let base = step * rows;
            c.memo_window = (base, base + rows);
            c.take_line_text_calls();
            for l in base..base + rows {
                let a = c.line_text_ref(l);
                let b = c.line_text_ref(l);
                assert_eq!(a.chars().count(), len, "夹具自检：第 {l} 行应有 {len} 字符");
                assert_eq!(a, b, "同一行两次取串口径必须一致");
            }
            let n = c.take_line_text_calls();
            worst = worst.max(n);
            per.push(n);
        }
        eprintln!("[P293b] len={len} 来回 24 步逐步取串 = {per:?}");
        assert!(
            worst <= rows,
            "来回滚中一步物化了 {worst} 次，超过行数上界 {rows}：同一行在一帧里被抄了两遍\
             （逐出窗口太紧，或额度又被人改小了）"
        );
    }
}

/// P293 护栏 A：本帧窗口由 `refresh_visible_row_layouts` 刷新（短行夹具，走生产通路）。
///
/// 窗口值是整行 memo 的**逐出依据**，它的生产写入点只有一处；这条把"写入点写的就是
/// `visible_range()`"钉住，好在 P293 那条策略测试可以不必每屏真去 shape 两万字符的行
/// （那会把一次测试跑成几分钟——第 200 轮的渲染版仪表就是这么超时的）。
#[test]
fn p293_frame_window_tracks_visible_range() {
    let text: String = (0..200).map(|i| format!("row-{i:03}\n")).collect();
    let mut c = core_with(&text);
    c.set_viewport_width(600.0);
    c.set_viewport_height(300.0);
    assert_eq!(c.memo_window, (0, 0), "新建 core 的窗口应当是零值");
    c.scroll_top = 50.0;
    c.refresh_visible_row_layouts(iced::Font::MONOSPACE);
    assert_eq!(
        c.memo_window,
        c.visible_range(),
        "刷新过一帧之后，逐出窗口必须等于本帧可见行区间"
    );
    assert!(c.memo_window.0 >= 50, "scroll_top=50 后窗口左缘应当跟着走");
}

/// P293 护栏 B：长行文档**连续滚过 16 屏**（全程不编辑 ⇒ memo 不整表清空），每屏的
/// 整行物化次数必须仍是"每行一次"。
///
/// 第 200 轮实测旧策略（越过字节封顶就**拒绝入表**）：每行 20000 字符时前 7 屏 **14**
/// 次、第 8 屏 **22**、此后**恒 28** —— 28 ＝ 这一屏的 14 行被两个消费者各抄一遍，
/// 而且不到下一次编辑绝不会自愈。P293 把"满了就拒绝"换成"满了就逐出窗口之外的行"。
///
/// 夹具自证两条（都是本轮自己被咬出来的，不是装饰）：
/// ① `doc.line_count()` 必须等于预期 —— 少写行尾 `\n` 会让整篇变成**一行**，而
///    `line_text_calls` 对越界行的早退**不自增** ⇒ 读数会**假降为 0**、看着像全命中
///    （第 199 轮那支被弃用的探针正是此因）；
/// ② 每行取回来必须真有 `len` 个字符，防"空串也算命中"把次数压下去。
#[test]
fn p293_long_line_scroll_keeps_one_fetch_per_line() {
    let rows = 14usize;
    for len in [2_000usize, 20_000] {
        let lines = 400usize;
        let text: String = (0..lines)
            .map(|i| format!("{i:05}{}\n", "x".repeat(len - 5)))
            .collect();
        let mut c = core_with(&text);
        assert_eq!(
            c.doc.line_count(),
            lines + 1,
            "夹具自检：{lines} 行带尾换行 ⇒ ropey 数到 {}+1（含末尾幻影行）。少了 `\\n` 就变成一整行，越界早退不计入取串数，读数会假降为 0",
            lines
        );
        c.set_viewport_width(600.0);
        c.set_viewport_height(300.0);
        let mut per = Vec::new();
        for screen in 0..16 {
            let base = screen * rows;
            // 生产里这一帧的窗口由 refresh_visible_row_layouts 写；此处照同一口径直接
            // 赋值，是为了不把一次单测跑成几分钟（见护栏 A：它钉的就是那个写入点）。
            c.memo_window = (base, base + rows);
            c.take_line_text_calls();
            for l in base..base + rows {
                let a = c.line_text_ref(l);
                let b = c.line_text_ref(l);
                assert_eq!(a, b, "同一行两次取串口径必须一致");
                assert_eq!(a.chars().count(), len, "夹具自检：第 {l} 行应有 {len} 字符");
            }
            per.push(c.take_line_text_calls());
        }
        eprintln!("[P293] len={len} 逐屏取串次数 = {per:?}（旧策略 20k 档是 14×7 → 22 → 28×8）");
        assert!(
            per.iter().all(|&n| n == rows),
            "长行滚动中出现非 {rows} 的逐屏次数：{per:?}——额度满了又在拒绝入表，\
             同一行被每个消费者各抄一遍"
        );
    }
}

#[test]
fn wrap_off_identity_toggle_and_visual_mapping_roundtrip() {
    let mut c = core_with("aa\nbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\ncc\n");
    c.set_viewport_width(300.0);
    c.set_viewport_height(220.0);
    // 关态恒等退化：视觉行 = 逻辑行（ropey 行数含尾部幻影行）
    assert!(!c.wrap_enabled());
    assert_eq!(c.visual_rows_total() as usize, c.doc.line_count());
    assert_eq!(c.visual_row_of(1, 40), 1);
    let (line, seg, s0, s1) = c.locate_visual(2);
    assert_eq!((line, seg, s0, s1), (2, 0, 0, 2));
    // 开启：长行折行
    c.set_word_wrap(true);
    wrap_converge(&mut c);
    let mc = c.wrap_max_cols();
    assert!((20..=30).contains(&mc), "300 宽列预算应≈25，实际 {mc}");
    let segs_line1 = c.line_visual_segments(1);
    assert!(segs_line1 == 2, "48 字符行应折 2 段，实际 {segs_line1}");
    // 1 + 2 + 1 + 幻影 1 = 5
    assert_eq!(c.visual_rows_total(), 1 + segs_line1 + 2);
    // 视觉行 → 逻辑行双向映射一致
    for v in 0..c.visual_rows_total() {
        let (line, _seg, s0, s1) = c.locate_visual(v);
        assert!(line < c.doc.line_count(), "幻影行也是合法视觉行");
        assert!(s0 <= s1);
        assert_eq!(c.visual_row_of(line, s0), v, "段首列映射回自身视觉行");
        if s1 > s0 {
            assert_eq!(c.visual_row_of(line, s1 - 1), v, "段末字符在同一视觉行");
        }
    }
    // 折行边界列属于下一段
    assert_eq!(
        c.visual_row_of(1, mc),
        1 + segs_line1 - 1,
        "段 2 起点在行 1 末段"
    );
    // 关闭恒等退化（含幻影行 4 逻辑行）
    c.set_word_wrap(false);
    assert_eq!(c.visual_rows_total(), 4);
    assert_eq!(c.visual_row_of(1, 40), 1);
}

#[test]
fn wrap_cjk_segments_follow_double_width_columns() {
    // 中×30 = 60 显示列；预算 mc → 双宽段断点 = mc/2 字符处。
    // 60/mc ≤ 3 → 恰 3 段（mc ∈ 20..=30 恒成立）
    let mut c = wrap_core("中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中\n");
    wrap_converge(&mut c);
    let mc = c.wrap_max_cols();
    assert!((20..=30).contains(&mc));
    assert_eq!(c.line_visual_segments(0), 3, "30 个双宽字符应折 3 段");
    assert_eq!(c.visual_rows_total(), 3 + 1, "3 段 + 幻影行 1 段");
    assert_eq!(c.visual_row_of(0, 0), 0);
    assert_eq!(c.visual_row_of(0, mc / 2 + 1), 1, "跨过段 1 起点（更宽列）");
    let (line, seg, s0, s1) = c.locate_visual(1);
    assert_eq!((line, seg), (0, 1));
    assert_eq!((s0, s1), (mc / 2, 2 * (mc / 2)), "段 1 覆盖双宽断点区间");
}

#[test]
fn wrap_max_cols_fills_viewport_without_hscroll_reservation() {
    // P95 用户点单：开态**不预留水平滚动条槽位**——列预算 = 正文区
    // 可视宽 ÷ 列宽（无 SCROLLBAR_ZONE_W+2 扣除），折行文本贴窗右缘，
    // 不再留出竖直空白带（水平条在软换行下恒隐藏）。
    // P115 用户点单叠加：行尾与文本区右缘恒留**一个汉字宽**（= 正
    // 文字号）——英文半宽行尾不再贴右缘、组字挤出后文有右缘缓冲。
    let mut c = wrap_core("1234567890\n");
    wrap_converge(&mut c);
    let mc = c.wrap_max_cols();
    let expect = ((c.text_viewport_w() - RIGHT_EDGE_HAN_GAP) / c.char_width())
        .floor()
        .max(1.0) as usize;
    assert_eq!(
        mc, expect,
        "开态列预算 = 可视宽 − 汉字宽余量（不预留滚动条槽位）"
    );
    assert!(mc >= 20, "300 宽视窗应有充足列数，实际 {mc}");
}

#[test]
fn wrap_pixel_breaks_fill_right_edge_on_nonuniform_advances() {
    // P96 用户点单根治：真实场景（探针日志：28px 字号、char_w=15.6）
    // 的 CJK 文本在列模型下段尾系统性留白 ~10%（汉字真实 28px 但
    // 列模型按 2×15.6=31.2px 计）——真实字形布局注入后必须按像素
    // 断行贴满右缘。本测试注入与真实场景同形的 xs（每汉字 28px）。
    let mut c = core_with(&"汉".repeat(40));
    c.set_viewport_width(1024.0);
    c.set_viewport_height(600.0);
    c.set_word_wrap(true);
    // 注入「真实字形」行布局：40 汉字 = 1120px，每字 28px
    let xs: Vec<f32> = (0..=40).map(|i| i as f32 * 28.0).collect();
    c.set_row_layout(0, xs.clone());
    let max_px = c.text_viewport_w(); // 1024 − gutter(49) = 975
    let breaks = c.segments_of_line(0, &c.line_text(0));
    // 段 0 恰容纳 floor(975/28)=34 个字（952 ≤ 975）
    assert_eq!(*breaks, vec![0, 34], "像素断行段 0 应到第 34 字符");
    let seg0_end_px = xs[34] - xs[0];
    assert!(
        max_px - seg0_end_px < 28.0,
        "段尾缺 {}px ≥ 一字符宽——未贴满右缘",
        max_px - seg0_end_px
    );
    // 断点全部尊重像素预算：任一段右缘 ≤ max_px（列模型对 28px 汉字
    // 按 2×char_w 计会超/欠预算，像素路径不受影响）
    let mut prev = 0usize;
    for &b in breaks.iter().skip(1) {
        assert!(xs[b] - xs[prev] <= max_px);
        prev = b;
    }
    assert!(xs[40] - xs[prev] <= max_px, "末段右缘不得超预算");
    // 视觉映射与像素断点自洽：40 字 → 2 段（无尾随换行 → 无幻影行）
    assert_eq!(c.line_visual_segments(0), 2);
    assert_eq!(c.visual_rows_total(), 2);
    // 光标/命中按段内真实 x 工作（段 1 起点 = 字符 34 → 像素 x 952）
    assert_eq!(c.visual_row_of(0, 35), 1);
    let gutter = c.gutter_width();
    let hit = c.hit_test(gutter + 28.0 * 5.0, c.line_height() * 1.5);
    assert_eq!(
        (hit.line, hit.col),
        (0, 39),
        "段 1 内命中第 5 个字 = 字符 39"
    );
}

#[test]
fn wrap_sb_reserve_shrinks_budget_only_when_set() {
    // P99 用户点单：折行文本贴满右缘后行尾字符被垂直滚动条盖住。
    // 修复 = 内容超出视口（滚动条 needed）时折行预算扣除滚动条
    // 可视带宽；放得下（无滚动条）时零预留全宽贴边（P95 口径
    // 不回归）。P115/P116 叠加：全宽口径 = 可视宽 − 一个汉字宽
    // （RIGHT_EDGE_HAN_GAP 固定 16px，不随字号膨胀）。
    let mut c = wrap_core("1234567890\n");
    wrap_converge(&mut c);
    assert!(!c.wrap_sb_reserve, "默认零预留（P95 贴边口径）");
    let full = (c.text_viewport_w() - RIGHT_EDGE_HAN_GAP).max(4.0);
    assert!((c.wrap_max_px() - full).abs() < 0.01);
    assert_eq!(
        c.wrap_max_cols(),
        (full / c.char_width()).floor().max(1.0) as usize
    );

    // 需要滚动条：预算 = 全宽 − 滚动条可视带宽（≥4px 防御不变）
    c.set_wrap_sb_reserve(true);
    assert!(c.wrap_sb_reserve);
    let reserved = (full - VERTICAL_SCROLLBAR_RESERVE).max(4.0);
    assert!(
        (c.wrap_max_px() - reserved).abs() < 0.01,
        "预留后像素预算必须扣除滚动条带宽"
    );
    assert_eq!(
        c.wrap_max_cols(),
        (reserved / c.char_width()).floor().max(1.0) as usize,
        "列模型回退与像素预算同口径"
    );
}

/// 死区里的滚动条几何必须与绘制那一份同源（`EditorCore::vscrollbar` 是唯一算式）。
///
/// 摆出来的状态＝软换行开、`wrap_sb_reserve` 还开着、内容比视口少两行：
/// `VScrollbar::measure` 直判 `needed = false`（放得下），而 P116 滞回判 `true`
/// （还在让位档）——这正是改前"绘制接了 `with_forced_needed`、命中／拖拽没接"
/// 会分叉的那一档：条画得出来却点不动，拖拽还会拿 `range_lines = 0` 把视图打回顶。
#[test]
fn vscrollbar_in_the_hysteresis_band_is_hit_testable_and_draggable() {
    const N: usize = 8; // 8 行正文 + 幻影末行 = 9 个视觉行
    let mut c = core_with(&"x\n".repeat(N));
    c.set_word_wrap(true);
    let lh = c.line_height();
    assert!(lh > 0.0, "夹具自证：行高可用");
    // 视口 = 11 行高 ⇒ 内容(9) 放得下（measure 直判 needed=false），
    // 而滞回带 = min(2, 11*0.5) = 2 ⇒ 9 >= 11-2 仍判"需要滚动条"
    c.set_viewport_height(lh * 11.0);
    c.set_wrap_sb_reserve(true);
    assert_eq!(
        c.scroll_content_lines(),
        N + 1,
        "夹具自证：短行不折不增段，视觉行数 = 逻辑行数含幻影末行"
    );

    let widget_w = 600.0f32;
    let sb = c.vscrollbar(lh * 11.0);
    assert!(sb.needed, "死区里条照旧在场（滞回把 needed 抬回 true）");
    assert!(
        sb.hits(widget_w - 1.0, sb.track_y + 1.0, widget_w),
        "画得出来的条必须点得动：命中判据与绘制同一份几何"
    );
    assert_eq!(sb.thumb_h, sb.track_h, "放得下时的诚实几何＝滑块铺满轨道");
    assert!(
        sb.range_lines >= 1.0,
        "行程不得归零，否则拖拽恒算出 scroll_top = 0（＝跳回文档顶），实得 {}",
        sb.range_lines
    );
    assert!(
        sb.scroll_for_thumb_y(sb.track_y + sb.thumb_h) > 0.0,
        "拖到底那一格要给出正行程，不能恒 0"
    );

    // 反面对照：同一份内容把让位关掉 ⇒ 滞回退出，条真的不该在场
    // （挡住"开态一律 forced needed = true"这种过宽修法）
    c.set_wrap_sb_reserve(false);
    let off = c.vscrollbar(lh * 11.0);
    assert!(
        !off.needed && !off.hits(widget_w - 1.0, off.track_y + 1.0, widget_w),
        "没让位又放得下＝条不该出现，实得 {off:?}"
    );
}

#[test]
fn wrap_sb_reserve_rebreaks_at_smaller_budget() {
    // P99 像素口径：预留后断点按更小预算重算——每段右缘 ≤ 「文本区宽 − 滚动条带」，行尾字符整体在滑块左侧收尾。
    // （真实字形场景：15.6px 半宽 → 975px 全宽、P115/P116 右缘汉字
    // 宽余量固定 16px → 959px 全宽 61 字符/段、946px 预留 60 字符/段。）
    let mut c = core_with(&"a".repeat(100));
    c.set_viewport_width(1024.0);
    c.set_viewport_height(600.0);
    c.set_word_wrap(true);
    let xs: Vec<f32> = (0..=100).map(|i| i as f32 * 15.6).collect();
    c.set_row_layout(0, xs.clone());
    let full = c.text_viewport_w() - RIGHT_EDGE_HAN_GAP;
    let breaks_full = c.segments_of_line(0, &c.line_text(0));
    assert_eq!(breaks_full[1], 61, "全宽预算 61 字符/段（951.6 ≤ 959）");
    c.set_wrap_sb_reserve(true);
    let breaks = c.segments_of_line(0, &c.line_text(0));
    assert!(
        breaks.len() >= breaks_full.len(),
        "预留后段宽更小：断点数不得少于全宽"
    );
    assert!(breaks[1] <= breaks_full[1], "首段断点不晚于全宽");
    assert_eq!(breaks[1], 60, "预留预算 60 字符/段（936 ≤ 946）");
    // 每段右缘（含末段）都不越出预留预算
    let mut prev = 0usize;
    for &b in breaks.iter().skip(1) {
        assert!(
            xs[b] - xs[prev] <= full - VERTICAL_SCROLLBAR_RESERVE + 0.01,
            "段右缘不得越出预留预算"
        );
        prev = b;
    }
    assert!(
        xs[100] - xs[prev] <= full - VERTICAL_SCROLLBAR_RESERVE + 0.01,
        "末段右缘不得越出预留预算"
    );
}

#[test]
fn wrap_font_zoom_rebreaks_against_current_glyph_widths() {
    // P116 用户复报：Ctrl+滚轮缩放字号后与折行适配不行——缩小时
    // 右侧偶发大片留白、放大时偶发超右缘不换行。根因 = 折行断点
    // 的 memo（键 = 代次 + 断行路径）不感知字号：缩放后行布局 xs
    // 已按新字号注入，但 memo 命中旧断点（旧字宽断点在新字宽下
    // 或让每段塞不满 → 留白，或胀破预算 → 超右缘）。本测试：wrap
    // 开态 220 字符行，16→32px 换字号（同字符数、xs 按新字宽
    // 注入）——断点必须整体重算：段数变多、每段右缘 ≤ 预算，
    // 且断点 ≠ 旧断言值（修前 memo 命中旧断点必挂）。
    let mut c = core_with(&"a".repeat(220));
    c.set_viewport_width(1024.0);
    c.set_viewport_height(600.0);
    c.set_word_wrap(true);
    // 16px 字形布局注入 + 查询（固化 memo）
    let xs16: Vec<f32> = (0..=220).map(|i| i as f32 * 8.86).collect();
    c.set_row_layout(0, xs16.clone());
    let breaks16 = c.segments_of_line(0, &c.line_text(0));
    let budget = c.wrap_max_px();
    assert!(breaks16.len() >= 2, "前提：16px 220 字符应 ≥2 段");
    // 缩放字号（模拟 Ctrl+滚轮/设置步进）：列宽比例折算 + 换度量键
    c.set_font_size(32.0);
    // 下一帧行布局按新字号注入（同字符数——长度校验无法发现字号
    // 变化，只能靠断点缓存失效）
    let xs32: Vec<f32> = (0..=220).map(|i| i as f32 * 17.72).collect();
    c.set_row_layout(0, xs32.clone());
    let breaks32 = c.segments_of_line(0, &c.line_text(0));
    eprintln!(
        "[P116] 16px 段数 {}（首段 {} 字符）→ 32px 段数 {}（首段 {} 字符），预算 {budget:.1}",
        breaks16.len(),
        breaks16[1],
        breaks32.len(),
        breaks32[1],
    );
    assert_ne!(
        breaks32, breaks16,
        "缩放后断点未重算（memo 命中旧字号断点：缩小留白/放大超右缘）"
    );
    assert!(
        breaks32.len() > breaks16.len(),
        "32px 每段容纳更少字符，段数应增加"
    );
    // 每段右缘（按新字宽 xs）不得越出预算
    let mut prev = 0usize;
    for &b in breaks32.iter().skip(1) {
        assert!(
            xs32[b] - xs32[prev] <= budget + 0.01,
            "新断点段右缘越出预算"
        );
        prev = b;
    }
    assert!(xs32[220] - xs32[prev] <= budget + 0.01, "末段右缘越出预算");
}

#[test]
fn wrap_stale_row_layout_on_document_swap_must_not_pin_memo() {
    // boot 折行事故（2026-08）：带文件启动时 CJK 长行整行不折、
    // 滚动不自愈（编辑/最大化才自愈）。链路 = 换文档帧的 layout
    // 先经 visible_range→locate_visual 用**上一帧布局**（此处手工
    // 注入 1 项脏 xs 模拟空文档残留）调 set_line 写 memo；原
    // locate_visual 不做长度校验，1 项 xs 被 pixel_breaks 截成
    // 「整行一段」固化——之后 xs 注入恢复也不自愈（memo 只认
    // gen）。修复 = 调用点统一 trusted_xs 对齐校验 + memo 记录
    // 断行路径（列模型↔像素互切即重算）。
    let mut c = core_with(&"汉".repeat(360));
    c.set_viewport_width(1024.0);
    c.set_viewport_height(600.0);
    c.set_word_wrap(true);
    // 换文档帧的脏布局：上一帧空文档的 line 0 布局 xs = [0.0]（1 项）
    c.set_row_layout(0, vec![0.0]);
    // layout 阶段的反解（visible_range 内部走 locate_visual）
    let _ = c.visible_range();
    // 本帧注入恢复正确布局：360 字 × 16px = 5760px ≫ 预算 975
    let xs: Vec<f32> = (0..=360).map(|i| i as f32 * 16.0).collect();
    c.set_row_layout(0, xs);
    assert!(
        c.line_visual_segments(0) > 1,
        "脏 xs 固化 memo：换文档帧后 CJK 长行整行不折"
    );
    assert!(c.visual_rows_total() > 1, "总视觉行数未随真实布局收敛");
}

#[test]
fn wrap_motion_vertical_uses_visual_rows_and_goal_column() {
    // 行 0：50 字符 → 2 段；行 1：70 字符 → 3 段。总视觉行 5。
    let mut c = wrap_core(&format!("{}\n{}\n", "a".repeat(50), "a".repeat(70)));
    wrap_converge(&mut c);
    let mc = c.wrap_max_cols();
    assert!((20..=30).contains(&mc));
    assert_eq!(
        c.visual_rows_total(),
        2 + 3 + 1,
        "行 0 两段 + 行 1 三段 + 幻影"
    );
    c.cursor = CursorPos { line: 0, col: 40 };
    // Down：视觉行 1 → 2（行 1 段 0）。goaI = 40 列像素，远超段尾
    // 25 列 → 钳到段末字符格（mc−1，不跳到下一视觉段）
    c.apply_motion(Motion::Down, false);
    assert_eq!(
        c.cursor,
        CursorPos {
            line: 1,
            col: mc - 1
        }
    );
    // goal 保持：再 Down → 行 1 段 1 [mc, 2mc)，goaI 落在列 40
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 40 });
    // goal 越段 2 起点 → 段起点 (2mc)
    c.apply_motion(Motion::Down, false);
    assert_eq!(
        c.cursor,
        CursorPos {
            line: 1,
            col: 2 * mc
        }
    );
    // 再 Down → 幻影行（与关态同口径：末行之后还有可导航的空行）
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 2, col: 0 });
    // 末视觉行再 Down 不动
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 2, col: 0 });
    // 原路返回：goal 保持 → (1,2mc) → (1,40) → (1,mc−1) → (0,40)
    c.apply_motion(Motion::Up, false);
    assert_eq!(
        c.cursor,
        CursorPos {
            line: 1,
            col: 2 * mc
        }
    );
    c.apply_motion(Motion::Up, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 40 });
    c.apply_motion(Motion::Up, false);
    assert_eq!(
        c.cursor,
        CursorPos {
            line: 1,
            col: mc - 1
        }
    );
    c.apply_motion(Motion::Up, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 40 });
    // 往返闭环：再 Down → (1, seg0) 段尾钳制（goal 仍 40 列像素）
    c.apply_motion(Motion::Down, false);
    assert_eq!(
        c.cursor,
        CursorPos {
            line: 1,
            col: mc - 1
        }
    );
    // 非竖向操作清 goal：Left 立即清（断言在 Down 之前）；随后 Down 的
    // 新 goal（23 列像素）落在目标段起点（25 列）之前 → 吸附段首
    c.apply_motion(Motion::Left, false);
    assert_eq!(c.cursor.col, mc - 2);
    assert_eq!(c.goal_px, None, "Left 后 goal 已清");
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: mc });
    // 关态竖向移动仍是逻辑行口径（回归）
    c.set_word_wrap(false);
    c.cursor = CursorPos { line: 0, col: 40 };
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 40 });
}

#[test]
fn wrap_hit_test_resolves_visual_row_to_segment_col() {
    let c = wrap_core(&format!("{}\nbb\n", "a".repeat(50)));
    let mc = c.wrap_max_cols();
    let char_w = c.char_width();
    let gutter = c.gutter_width();
    let lh = c.line_height();
    // 视觉行 0（逻辑行 0 段 0）段首
    let hit = c.hit_test(gutter, lh * 0.5);
    assert_eq!((hit.line, hit.col), (0, 0));
    // 视觉行 1 = 逻辑行 0 段 1：续行从文本区**左缘**起排——段首
    // 点击在 x=gutter（P96 左缘模型），段内第 5 字符在 +5 列
    let hit = c.hit_test(gutter, lh * 1.5);
    assert_eq!((hit.line, hit.col), (0, mc), "段 1 首字符（左缘起排）");
    let hit = c.hit_test(gutter + 5.0 * char_w, lh * 1.5);
    assert_eq!((hit.line, hit.col), (0, mc + 5), "段 1 中段第 5 字符");
    // 视觉行 2 = 逻辑行 1
    let hit = c.hit_test(gutter, lh * 2.5);
    assert_eq!((hit.line, hit.col), (1, 0));
    // 段外 x 越右 → 钳到段末（行 50 字符 = 段 1 末列 50）
    let hit = c.hit_test(gutter + 9999.0, lh * 1.5);
    assert_eq!((hit.line, hit.col), (0, 50), "段尾钳制应为行末");
}

/// 非末段的段尾空白区：光标必须留在**本视觉行**。列 s1 同时是下一段的
/// 起点，直接返回会让 `segment_index` 把光标画到下一行（视觉上凭空跳一行）；
/// 与竖向移动的段尾钳制同一条裁决。
#[test]
fn wrap_hit_past_a_non_final_segment_does_not_jump_to_the_next_row() {
    let c = wrap_core(&format!("{}\nbb\n", "a".repeat(50)));
    let mc = c.wrap_max_cols();
    let gutter = c.gutter_width();
    let lh = c.line_height();
    assert!(mc < 50, "夹具自证：这一行确实折了（mc={mc}）");

    // 视觉行 0 右侧的空白：旧实现返回 mc＝段 1 起点
    let hit = c.hit_test(gutter + 9999.0, lh * 0.5);
    assert_eq!(
        (hit.line, hit.col),
        (0, mc - 1),
        "非末段段尾应停在段内最后一格，不许等价于下一段起点"
    );
    // 反面对照：末段（视觉行 1）的段尾仍允许到行尾
    let hit = c.hit_test(gutter + 9999.0, lh * 1.5);
    assert_eq!((hit.line, hit.col), (0, 50), "末段段尾钳制应为行末");
}

#[test]
fn wrap_scroll_clamp_and_ensure_visible_use_visual_rows() {
    // 12 行 × 各 50 字符 → 24 视觉行；视口 3 行
    let doc: String = (0..12)
        .map(|_| "a".repeat(50))
        .collect::<Vec<_>>()
        .join("\n");
    let mut c = core_with(&doc);
    c.set_viewport_width(300.0);
    c.set_viewport_height(3.0 * 22.0);
    c.set_word_wrap(true);
    wrap_converge(&mut c);
    // 12 行 × 2 段（join 无尾随换行 → 无幻影）= 24 视觉行
    assert_eq!(c.visual_rows_total(), 24);
    // clamp 上限 = 24 − 3 = 21（+1 恰与关态「末行留白一行」口径一致）
    c.scroll_top = 9999.0;
    c.clamp_scroll();
    assert_eq!(c.scroll_top, 22.0);
    // ensure_visible：光标 (5,0) 视觉行 10 → scroll_top 收敛 8
    c.cursor = CursorPos { line: 5, col: 0 };
    c.scroll_top = 0.0;
    c.ensure_visible_pub();
    assert_eq!(c.scroll_top, 8.0);
    // visible_range 映射为覆盖视口的逻辑行（first+rows 边距窗口，
    // last=12 → 行 6，与关态口径一致）
    assert_eq!(c.visible_range(), (4, 6));
    // 关态恢复逻辑口径
    c.set_word_wrap(false);
    c.scroll_top = 9999.0;
    c.clamp_scroll();
    assert_eq!(c.scroll_top, 12.0 - 3.0 + 1.0);
}

#[test]
fn wrap_toggle_clears_block_locks_hscroll_and_rejects_block_select() {
    let mut c = core_with("aaaa\nbbbb\n");
    c.set_viewport_width(300.0);
    c.begin_block_select(CursorPos { line: 0, col: 1 });
    c.update_block_select(CursorPos { line: 1, col: 3 });
    assert!(c.active_block().is_some());
    assert!(c.block_dragging);
    // 开启瞬间：清块 + 锁水平滚动
    c.set_word_wrap(true);
    assert!(c.active_block().is_none());
    assert!(!c.block_dragging);
    assert_eq!(c.scroll_left, 0.0);
    c.scroll_left = 100.0;
    c.clamp_scroll_horizontal();
    assert_eq!(c.scroll_left, 0.0, "开态横向钳制恒锁 0");
    // 开态拒绝列块选择（设计 §4.10）
    c.begin_block_select(CursorPos { line: 0, col: 0 });
    assert!(c.active_block().is_none());
    assert!(!c.block_dragging);
    // 关态恢复可用
    c.set_word_wrap(false);
    c.begin_block_select(CursorPos { line: 0, col: 0 });
    assert!(c.block_dragging);
    c.finish_block_select();
}

#[test]
fn wrap_index_survives_edits_via_shared_invalidation() {
    let mut c = wrap_core(&format!("{}\n{}\n", "a".repeat(50), "a".repeat(50)));
    wrap_converge(&mut c);
    let mc = c.wrap_max_cols();
    assert!((20..=30).contains(&mc));
    assert_eq!(c.visual_rows_total(), 2 + 2 + 1, "两行各 2 段 + 幻影 1 段");
    // 行 1 拉长：50 → 56 字符（BIT 差值更新，段数随 mc 派生）
    c.cursor = CursorPos { line: 1, col: 46 };
    c.insert_str("cccccc");
    let segs1 = 56u32.div_ceil(mc as u32);
    assert!(segs1 > 2, "56 字符在 mc=27 时应折 3 段");
    assert_eq!(c.line_visual_segments(1), segs1);
    assert_eq!(c.visual_rows_total(), 2 + segs1 + 1);
    // 撤销（整体换文档，行数不变 → 代次失效；被查询行重算收敛）
    c.undo();
    let line1 = c.line_text(1);
    c.segments_of_line(1, &line1); // draw 同款懒惰收敛
    assert_eq!(c.visual_rows_total(), 2 + 2 + 1);
    // 插入换行 → 行数变化 → after_edit 整表重置，逐行收敛
    c.cursor = CursorPos { line: 1, col: 50 };
    c.insert_str("\n");
    assert_eq!(c.doc.line_count(), 4);
    for l in 0..4 {
        let text = c.line_text(l);
        c.segments_of_line(l, &text);
    }
    assert_eq!(
        c.visual_rows_total(),
        2 + 2 + 1 + 1,
        "行 0/1 各 2 段 + 空行 1 段 + 幻影 1 段"
    );
    // 编辑后的光标可见性按视觉行口径：视口 2 行 → (2,0) 视觉行 4
    // 收敛 scroll_top = 4 − 2 + 1 = 3
    c.set_viewport_height(2.0 * 22.0);
    c.scroll_top = 0.0;
    c.cursor = CursorPos { line: 2, col: 0 };
    c.ensure_visible_pub();
    assert_eq!(c.scroll_top, 3.0);
}

// ---------- P122：词级导航（Ctrl+←/→） ----------

#[test]
fn word_left_skips_ws_then_word_run() {
    let mut c = core_with("foo   bar");
    c.cursor = CursorPos { line: 0, col: 9 };
    c.apply_motion(Motion::WordLeft, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 6 }, "先落词首 bar");
    c.apply_motion(Motion::WordLeft, false);
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 0 },
        "跳过空白后整个 foo 一步到行首"
    );
}

#[test]
fn word_motion_crosses_line_boundaries() {
    let mut c = core_with("ab\n  cd");
    c.cursor = CursorPos { line: 1, col: 0 };
    c.apply_motion(Motion::WordLeft, false);
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 2 },
        "行首再往左 = 上一行行尾"
    );
    c.apply_motion(Motion::WordRight, false);
    assert_eq!(
        c.cursor,
        CursorPos { line: 1, col: 0 },
        "行尾再往右 = 下一行行首"
    );
    c.apply_motion(Motion::WordRight, false);
    assert_eq!(
        c.cursor,
        CursorPos { line: 1, col: 4 },
        "缩进内右移跳空白到词尾"
    );
}

#[test]
fn word_motion_steps_single_punctuation() {
    let mut c = core_with("ab.cd");
    c.cursor = CursorPos { line: 0, col: 5 };
    c.apply_motion(Motion::WordLeft, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 3 });
    c.apply_motion(Motion::WordLeft, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 }, "单个标点一步");
    c.apply_motion(Motion::WordLeft, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 0 });
}

#[test]
fn word_motion_treats_cjk_run_as_one_word() {
    let mut c = core_with("你好世界 abc");
    c.cursor = CursorPos { line: 0, col: 8 }; // 行尾
    c.apply_motion(Motion::WordLeft, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 5 }, "先落 abc 词首");
    c.apply_motion(Motion::WordLeft, false);
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 0 },
        "CJK 连续段整体一步"
    );
}

#[test]
fn word_motion_at_document_edge_is_noop() {
    let mut c = core_with("ab");
    c.cursor = CursorPos { line: 0, col: 0 };
    c.apply_motion(Motion::WordLeft, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 2 };
    c.apply_motion(Motion::WordRight, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
}

// ---------- P131：滚动条标记条数据源 ----------

#[test]
fn scrollbar_marks_dedupe_by_row_and_skip_dangling_bookmarks() {
    let mut c = core_with("aa\nbb\ncc\ndd\nee\n");
    // 命中表按扫描序（行升序）下发；行 1 两条命中 → 同视觉行去重留首个
    c.set_find_highlights(vec![
        editpad_core::MatchPos {
            line: 1,
            col: 0,
            len_chars: 1,
        },
        editpad_core::MatchPos {
            line: 1,
            col: 1,
            len_chars: 1,
        },
        editpad_core::MatchPos {
            line: 3,
            col: 0,
            len_chars: 1,
        },
    ]);
    assert_eq!(c.scrollbar_hit_marks(), vec![(1, 0), (3, 2)]);
    c.bookmarks.insert(0);
    c.bookmarks.insert(4);
    c.bookmarks.insert(99); // 悬空行号不参与（防御）
    assert_eq!(c.scrollbar_bookmark_marks(), vec![(0, 0), (4, 4)]);
}

#[test]
fn scrollbar_hit_marks_follow_visual_rows_when_wrap_on() {
    let mut c = wrap_core("0123456789012345678901234567890123456789\nsecond\n");
    wrap_converge(&mut c);
    let segs0 = c.line_visual_segments(0);
    assert!(segs0 >= 2, "40 字符行在窄视口应折 ≥2 段，实际 {segs0}");
    c.set_find_highlights(vec![editpad_core::MatchPos {
        line: 1,
        col: 0,
        len_chars: 1,
    }]);
    let marks = c.scrollbar_hit_marks();
    assert_eq!(marks.len(), 1);
    // 折行开态刻度 = 所在视觉行（行 1 基座 = 行 0 段数），禁逻辑行直乘
    assert_eq!(marks[0].0 as usize, c.line_visual_base(1) as usize);
    assert_eq!(marks[0].0 as usize, segs0 as usize);
}

#[test]
fn scrollbar_hit_marks_cap_for_draw_budget() {
    let text: String = (0..3000).map(|i| format!("x{i}\n")).collect();
    let mut c = core_with(&text);
    c.set_find_highlights(
        (0..3000)
            .map(|i| editpad_core::MatchPos {
                line: i,
                col: 0,
                len_chars: 1,
            })
            .collect(),
    );
    assert_eq!(
        c.scrollbar_hit_marks().len(),
        super::super::scrollbars::MARK_MAX_PER_KIND,
        "命中刻度应按 MARK_MAX_PER_KIND 封顶"
    );
}

/// P291：刻度换算在暖帧里不碰正文——成本契约，判据是次数不是耗时。
///
/// 现象：`scrollbar_hit_marks` 每帧按命中表**整表**换算视觉行（一帧最多
/// `MARK_MAX_PER_KIND`＝1000 次 `visual_row_of`），而这些命中行几乎都不在视口内。旧实现每次都先 `line_text`
/// 物化整行、再拿它去查折行 memo ⇒ 100 行 × 4000 字符的夹具上实测**每帧 1000 次
/// 整行拷贝（≈4 MB），拷完就丢**；另外每行还被 `chars().count()` 数两遍。
///
/// 四条断言各挡一种假绿：
/// ① 首帧 `> 0`＝这把尺子不是恒零的（否则②退化成空断言，口径同 P286）；
/// ② 暖帧 `== 0`＝契约本身；
/// ③ 两次刻度逐元素相等＝"没重算"不等于"没算对"；
/// ④ 换折行预算后重新 `> 0`＝惰性不是失忆，索引换代后该重取还得重取。
#[test]
fn p291_scrollbar_marks_do_not_reread_warm_lines() {
    let long = "x".repeat(4000);
    let text: String = (0..100).map(|_| format!("{long}\n")).collect();
    let mut c = wrap_core(&text);
    c.set_find_highlights(
        (0..1000)
            .map(|i| editpad_core::MatchPos {
                line: i % 100,
                col: 0,
                len_chars: 1,
            })
            .collect(),
    );

    let first = c.scrollbar_hit_marks();
    let cold = c.take_line_text_calls();
    let again = c.scrollbar_hit_marks();
    let warm = c.take_line_text_calls();

    assert!(
        cold > 0,
        "夹具自检：首帧必须真的取过串，否则暖帧那条是空断言"
    );
    assert_eq!(warm, 0, "暖帧换算刻度不该物化任何整行，实际取串 {warm} 次");
    assert_eq!(first, again, "换算结果必须与逐行重算时逐元素相同");
    assert_eq!(first.len(), 1000, "夹具自检：刻度真的算满了一千条");

    // 正对照：折行预算变 ⇒ 索引换代 ⇒ 同一批行必须重新取值
    c.set_viewport_width(260.0);
    let after = c.scrollbar_hit_marks();
    let refetch = c.take_line_text_calls();
    assert!(
        refetch > 0,
        "换代后必须重新取正文（惰性不等于失忆），实际 {refetch} 次"
    );
    assert_ne!(first, after, "预算变了，刻度所在视觉行就该变");
}

/// 第 206 轮 L-14 夹具：`lines` 行 × `line_len` 字符，命中表 `hits` 条均匀铺满
/// （每行 `hits/lines` 条、彼此不重叠、按 (行, 列) 升序＝后台扫描快照的真实形状）。
/// 三条夹具自证按第 199/200 轮那条仪表地雷写：计数类探针先断文档形状，行长与表长
/// 写错都会把读数**假降**。
fn marks_fixture(
    lines: usize,
    line_len: usize,
    hits: usize,
    hit_len: usize,
    wrap_on: bool,
) -> EditorCore {
    let row = "x".repeat(line_len);
    let text: String = (0..lines).map(|_| format!("{row}\n")).collect();
    let mut c = if wrap_on {
        wrap_core(&text)
    } else {
        core_with(&text)
    };
    assert_eq!(
        c.doc.line_count(),
        lines + 1,
        "夹具自检：行数（每行都带行尾换行 ⇒ rope 还记一记空末行）"
    );
    assert_eq!(c.line_display_len(0), line_len, "夹具自检：行长");
    let per_line = hits / lines;
    c.set_find_highlights(
        (0..hits)
            .map(|k| editpad_core::MatchPos {
                line: k / per_line,
                col: (k % per_line) * hit_len,
                len_chars: hit_len,
            })
            .collect(),
    );
    assert_eq!(c.find_hl.hits().len(), hits, "夹具自检：命中表长度");
    c
}

/// 改前那条算法（整表逐条问过 + 相邻去重 + 封顶），同帧 oracle 用。
fn marks_full_scan(c: &EditorCore) -> Vec<(u32, usize)> {
    let cap = super::super::scrollbars::MARK_MAX_PER_KIND;
    let mut out: Vec<(u32, usize)> = Vec::new();
    for (i, hit) in c.find_hl.hits().iter().enumerate() {
        if out.len() >= cap {
            break;
        }
        let row = c.visual_row_of(hit.line, hit.col);
        if out.last().is_none_or(|&(last_row, _)| last_row != row) {
            out.push((row, i));
        }
    }
    out
}

/// 三条形状：A＝长文档满命中、B＝单行＋换行开、C＝**场景①本体**（单行超长日志
/// 关换行挂着查找面板）。
const MARK_SHAPES: [(usize, usize, usize, usize, bool); 3] = [
    (10, 20_000, 50_000, 3, true),
    (1, 20_000, 5_000, 3, true),
    (1, 20_000, 20_000, 1, false),
];

/// P297 护栏（第 206 轮，L-14 结案）：滚动条命中刻度的每帧换算**次数**只随产出的
/// 刻度数，不随命中表长度。
///
/// 改前实测（debug、判据取次数）：A＝一帧换算 8_659 次产 1_000 颗刻度；B＝5_000 次
/// 产 577 颗；C＝**20_000 次只产 1 颗**。封顶 `MARK_MAX_PER_KIND` 只在"行数够多、
/// 刻度攒得满"时才早退，命中全落在少数行时封顶永远不触发——正是场景①＋③合体的形状。
#[test]
fn p297_scrollbar_marks_cost_scales_with_marks_not_hit_table() {
    for (lines, line_len, hits, hit_len, wrap_on) in MARK_SHAPES {
        let c = marks_fixture(lines, line_len, hits, hit_len, wrap_on);
        c.take_visual_row_calls();
        let marks = c.scrollbar_hit_marks();
        let calls = c.take_visual_row_calls();
        eprintln!(
            "[P297] {lines} 行 ×{line_len} 字符、{hits} 条命中、换行{} ⇒ 换算 {calls} 次 / 刻度 {} 条",
            if wrap_on { "开" } else { "关" },
            marks.len()
        );
        assert!(!marks.is_empty(), "夹具自检：一颗刻度都没有就是空断言");
        assert!(
            calls >= marks.len(),
            "读数自检：换算次数({calls})少于刻度数({})，两把尺子不同源",
            marks.len()
        );
        assert!(
            calls <= marks.len() * 2 + 4,
            "{hits} 条命中产 {} 颗刻度却换算 {calls} 次：仍在按命中表长度结算",
            marks.len()
        );
    }
}

/// P297 配套：快路径与"整表逐条问过"的旧算法**逐元素相等**（同帧 oracle 对拍），
/// 并断它确实少算了——不然相等只说明两条在跑同一段代码。
#[test]
fn p297_scrollbar_marks_equal_the_full_scan_oracle() {
    for (lines, line_len, hits, hit_len, wrap_on) in MARK_SHAPES {
        let c = marks_fixture(lines, line_len, hits, hit_len, wrap_on);
        c.take_visual_row_calls();
        let fast = c.scrollbar_hit_marks();
        let fast_calls = c.take_visual_row_calls();
        c.take_visual_row_calls();
        let slow = marks_full_scan(&c);
        let slow_calls = c.take_visual_row_calls();
        eprintln!(
            "[P297] 对拍 {lines} 行 ×{line_len}、{hits} 条：快路径 {fast_calls} 次 vs 旧算法 {slow_calls} 次，刻度 {} 条",
            fast.len()
        );
        assert_eq!(fast, slow, "跳扫后的刻度表与整表问过不该有差异");
        assert!(
            fast_calls <= slow_calls,
            "快路径换算 {fast_calls} 次反而多于旧算法 {slow_calls} 次"
        );
        if !wrap_on {
            // 场景①那一档：一行只有一个视觉行 ⇒ 旧算法把整表问完，快路径一次就跳到底
            assert!(
                fast_calls * 100 < slow_calls,
                "单行关换行档没省下东西：{fast_calls} vs {slow_calls}"
            );
        }
    }
}

// ---------- P134：折行视觉行 Home/End（路线图 C8） ----------

#[test]
fn wrap_home_end_operate_on_visual_row_and_logical_variants() {
    let mut c = wrap_core("0123456789012345678901234567890123456789\nsecond\n");
    wrap_converge(&mut c);
    let mc = c.wrap_max_cols();
    assert!(mc < 40, "测试前提：40 字符行应折多段（mc={mc}）");
    // 开态 End：第一段内 → 视觉段尾（≠ 逻辑行尾 40）
    c.cursor = CursorPos { line: 0, col: 3 };
    c.apply_motion(Motion::End, false);
    assert_eq!(c.cursor.col, mc, "开态 End 应到第一视觉段尾");
    // 开态 Home：段 1 内 → 所在视觉段首
    c.cursor = CursorPos {
        line: 0,
        col: mc + 5,
    };
    c.apply_motion(Motion::Home, false);
    assert_eq!(c.cursor.col, mc, "开态 Home 应到所在视觉段首");
    // Alt+Home/End：穿越折行段直达逻辑行边界
    c.cursor = CursorPos {
        line: 0,
        col: mc + 5,
    };
    c.apply_motion(Motion::LogicalHome, false);
    assert_eq!(c.cursor.col, 0, "LogicalHome 直达逻辑行首");
    c.apply_motion(Motion::LogicalEnd, false);
    assert_eq!(
        c.cursor.col,
        c.line_display_len(0),
        "LogicalEnd 直达逻辑行尾"
    );
    // 关态恒等退化（与 Home/End 同义）
    c.set_word_wrap(false);
    c.cursor = CursorPos { line: 0, col: 7 };
    c.apply_motion(Motion::Home, false);
    assert_eq!(c.cursor.col, 0);
    c.cursor = CursorPos { line: 0, col: 2 };
    c.apply_motion(Motion::End, false);
    assert_eq!(c.cursor.col, c.line_display_len(0));
}

// ---------- P162：可见行 shaping memo ----------

#[test]
fn row_layout_memo_reuses_on_unchanged_frame_and_recomputes_after_edit() {
    let mut c = core_with("hello\nworld");
    c.set_viewport_height(1000.0);
    c.set_viewport_width(800.0);

    // 首帧：可见行现算并回填 memo
    c.refresh_visible_row_layouts(BODY_FONT);
    assert_eq!(c.row_layouts.len(), 2, "两可见行都应有布局");
    assert_eq!(c.row_layout_memo.len(), 2, "现算行应回填 memo");
    let hello_xs = c.row_layouts[&0].clone();

    // 内容未变的下一帧：memo 命中，注入布局与首帧一致
    c.refresh_visible_row_layouts(BODY_FONT);
    assert_eq!(c.row_layouts[&0], hello_xs, "命中帧布局应与首帧一致");

    // 编辑第 0 行 → 唯一汇点自增纪元 → 该行键失配，下一帧按新内容重算
    let old_epoch = c.content_epoch;
    c.cursor = CursorPos { line: 0, col: 5 };
    c.insert_str("XY");
    assert_eq!(c.content_epoch, old_epoch + 1, "编辑必须自增内容纪元");
    c.refresh_visible_row_layouts(BODY_FONT);
    let lens = c.line_text(0).chars().count();
    assert_eq!(
        c.row_layouts[&0].len(),
        lens + 1,
        "编辑行布局长度应跟随新内容（字符数+1）"
    );
    // 未编辑行（纪元失配但键相同）命中复用，不丢布局
    assert_eq!(c.row_layouts[&1].len(), "world".chars().count() + 1);
}

#[test]
fn row_layout_memo_hit_shares_one_table_instead_of_copying_it() {
    // P277 契约（**次数/分配**命题，与机器负载无关）：memo 命中的行，本帧
    // `row_layouts` 与 memo 指向同一块字形表。上一那条用例只断言两帧**内容**
    // 相同，改前是 `Vec` 深拷贝——内容同样相同，所以它抓不到这次回退；
    // 本用例断的是分配同一性，改前必红（现算/命中两个分支都红）。
    let mut c = core_with("hello world\nsecond line here");
    c.set_viewport_height(1000.0);
    c.set_viewport_width(800.0);

    // 首帧：现算并回填 memo，注入本帧的那份就该是 memo 那一份
    c.refresh_visible_row_layouts(BODY_FONT);
    assert_eq!(c.row_layout_memo.len(), 2, "两可见行都应回填 memo");
    let table0 = std::rc::Rc::as_ptr(&c.row_layouts[&0]);
    assert!(
        std::ptr::eq(table0, std::rc::Rc::as_ptr(&c.row_layout_memo[&0].3)),
        "现算行注入本帧的布局应与 memo 同一块表，而不是复制一份"
    );
    // 探针自证：首帧确实取过串（否则下面「命中帧 0 次」是探针失效而非 memo 生效）
    assert!(
        c.take_line_text_calls() > 0,
        "探针失效：首帧一次整行取串都没有"
    );

    // 命中帧：零取串 + 零表复制
    c.refresh_visible_row_layouts(BODY_FONT);
    assert_eq!(
        c.take_line_text_calls(),
        0,
        "命中帧不该再整行取串（memo 未生效）"
    );
    assert!(
        std::ptr::eq(table0, std::rc::Rc::as_ptr(&c.row_layouts[&0])),
        "命中帧应共享 memo 那张表：闪烁/滚动帧每可见行深拷贝一遍就是白付的成本"
    );
}

#[test]
fn line_display_len_matches_line_text_without_going_through_it() {
    // P284：绘制路径每个可见行每帧要问 5~6 次"这行有多少字符"。改前每次都
    // 物化整行再逐字符数（20 行 × 2 万字符 = 每帧两百万步 + 20 次大字符串）。
    // 两头都要钉：
    // ① 口径与整行物化**逐格一致**（行尾四种形态 + 宽字符 + emoji + 越界），
    //    这一头由下面 `line_text` 对照钉；
    // ② 数长度不得再走 `line_text` 那条物化路径——由取串计数钩子钉。
    //    ⚠️ 该钩子只看得见 `EditorCore::line_text`，看不见直接调
    //    `Document::line_str` 的写法（第 187 轮探针实测就是这样漏的：改前的
    //    老实现走 `doc.line_str`，本断言照样绿）。所以它防的是"退回 app 层
    //    物化"这一类，另一类要靠 ① 与 core 侧的对拍用例兜。
    let doc = "短行\nlong\r\ncjk中文字\n\tempty\n\n最后一行无换行";
    let c = core_with(doc);
    for line in 0..4 {
        assert_eq!(
            c.line_display_len(line),
            c.line_text(line).chars().count(),
            "第 {line} 行的字符数须与整行物化口径一致"
        );
    }
    assert_eq!(
        c.line_display_len(4),
        0,
        "末行越界应为 0（与 line_text 空串同口径）"
    );

    // ②：改前形态（`line_text` + 数一遍）会让计数涨到 128。
    let big = format!("{}\nshort\n", "x".repeat(50_000));
    let c = core_with(&big);
    assert_eq!(c.line_display_len(0), 50_000);
    assert_eq!(c.line_display_len(1), 5);
    c.take_line_text_calls();
    for _ in 0..64 {
        let _ = c.line_display_len(0);
        let _ = c.line_display_len(1);
    }
    assert_eq!(
        c.take_line_text_calls(),
        0,
        "数长度不许经 `line_text` 物化整行"
    );
}

#[test]
fn row_layout_memo_misses_when_font_changes() {
    let mut c = core_with("abc");
    c.set_viewport_height(1000.0);
    c.set_viewport_width(800.0);
    c.refresh_visible_row_layouts(BODY_FONT);
    let first = c.row_layouts[&0].clone();

    // 换字体族：显式键失配必须整体重算（纪元未动也失效）
    let other = Font::with_name("Consolas");
    c.refresh_visible_row_layouts(other);
    assert_eq!(c.row_layout_memo[&0].0, other, "memo 键应记录新字体");
    assert_eq!(c.row_layouts[&0].len(), first.len(), "布局长度口径不变");
}

/// 第 242 轮（定案 R-11「读按全集」）：ropey 把 VT/FF/NEL/LS/PS 也算行界，
/// 而 core 里剥行尾的实现原先只认 `\n`/`\r` ⇒ 以异体结尾的行**多算一列**。
/// 用户可见的形状＝`abc<FF>xyz` 上按 End，光标站到 `xyz` 前面（看起来是下一行
/// 行首），随后打的字插进下一条正文。这里钉的是这条链上三个真实消费者，
/// 不是判据函数本身（那份对拍在 core `document::tests`）。
#[test]
fn exotic_line_break_ends_the_row_so_end_key_and_typing_stay_inside_the_body() {
    for (brk, label) in [
        ('\u{000B}', "VT"),
        ('\u{000C}', "FF"),
        ('\u{0085}', "NEL"),
        ('\u{2028}', "LS"),
        ('\u{2029}', "PS"),
    ] {
        let text = format!("abc{brk}xyz");
        let mut c = core_with(&text);
        // 前提自证：ropey 真把它切成两行——否则下面三格全是空转
        assert_eq!(
            c.doc.line_count(),
            2,
            "{label}：前提——ropey 应把 {label} 当行界"
        );
        // ① 长度：约 70 处列夹紧唯一的来源（`line_display_len` 就是它）
        assert_eq!(c.line_display_len(0), 3, "{label}：行正文只该 3 列");
        // ② 文本：绘制与取行正文的来源，不许带着行界字符
        assert_eq!(c.line_text(0), "abc", "{label}：正文里不该留下行界字符");
        // ③ 落点与插入：End 停在正文末尾，打字插进**这一行**
        c.cursor = CursorPos { line: 0, col: 0 };
        c.apply_motion(Motion::End, false);
        assert_eq!(
            c.cursor,
            CursorPos { line: 0, col: 3 },
            "{label}：End 越过正文末尾"
        );
        c.insert_str("X");
        assert_eq!(
            c.doc.line_str(0),
            format!("abcX{brk}"),
            "{label}：在行尾打字应留在本行，不该写进下一行"
        );
    }
}
