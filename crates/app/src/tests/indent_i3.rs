//! M2/I3：渲染几何接入页面生效宽度（先红后绿）。
//!
//! 先用纯函数/列模型护栏锁住 2/4/8 列下 Tab 落点、命中、最大列宽、
//! 折行与缓存失效；真实像素/参考线护栏在 view/indent_i3_tests.rs。
use crate::editor::metrics::{measure_char_width, shape_row_xs_with_width};
use crate::editor::{wrap_breaks_with_width, CursorPos, EditorCore, BODY_FONT};
use editpad_core::settings::TabBehavior;

fn approx(got: f32, want: f32, what: &str) {
    assert!((got - want).abs() <= 0.75, "{what}: got {got}, want {want}");
}

#[test]
fn i3_shaped_tab_stops_follow_explicit_widths() {
    let size = 16.0f32;
    let cw = measure_char_width(BODY_FONT, size).expect("char width");
    for width in [2usize, 3, 4, 8] {
        let xs = shape_row_xs_with_width(BODY_FONT, size, "\tX\tY", width).expect("shape");
        assert_eq!(xs.len(), 5, "宽度 {width}: 每个原字符一个起点 + 行尾");
        approx(xs[0], 0.0, "行首");
        approx(
            xs[1],
            width as f32 * cw,
            &format!("宽度 {width}: 第一个 Tab 后 X 的起点"),
        );
        approx(
            xs[2],
            (width as f32 + 1.0) * cw,
            &format!("宽度 {width}: 第二个 Tab 字符的起点"),
        );
        let before_second_tab = width + 1;
        let after_second_tab = (before_second_tab / width + 1) * width;
        approx(
            xs[3],
            after_second_tab as f32 * cw,
            &format!("宽度 {width}: 第二个 Tab 后 Y 的起点"),
        );
        approx(
            xs[4],
            (after_second_tab as f32 + 1.0) * cw,
            &format!("宽度 {width}: 行尾"),
        );
        // CJK 占 2 列：Tab 仍按整行绝对显示列落到下一个 W 的倍数。
        let mixed = shape_row_xs_with_width(BODY_FONT, size, "中\tX", width).expect("shape mixed");
        let after = 2 + (width - (2 % width));
        approx(
            mixed[2],
            after as f32 * cw,
            &format!("宽度 {width}: 中文后的 Tab 落点"),
        );
        approx(
            mixed[3],
            (after as f32 + 1.0) * cw,
            &format!("宽度 {width}: 中文+Tab 后的 X 行尾"),
        );
    }
    // 默认旧入口（无宽参数）也必须是 4 列，而不是宇宙文本宿主默认的 8 列。
    let xs = crate::editor::metrics::shape_row_xs(BODY_FONT, size, "\tX").expect("shape default");
    approx(xs[1], 4.0 * cw, "默认 4 列");
}

#[test]
fn i3_core_px_hit_maxcols_and_guide_columns_follow_page_width() {
    for width in [2usize, 4, 8] {
        let mut c = EditorCore::default();
        c.set_tab_settings(width, TabBehavior::Auto);
        c.set_viewport_width(800.0);
        c.set_viewport_height(400.0);
        c.reset_document(editpad_core::Document::from_str("\tX\n\t  y"));
        let cw = c.char_width();
        approx(
            c.px_of_len(0, "\tX", 1, 2),
            width as f32 * cw,
            &format!("宽度 {width}: 列模型回退的 X 起点"),
        );
        assert_eq!(
            c.max_line_display_cols(),
            width + 3,
            "宽度 {width}: 最宽行宽度必须按页面宽度重算"
        );
        assert_eq!(
            c.line_leading_indent_cols(1),
            width + 2,
            "宽度 {width}: 参考线缩进列"
        );
        let hit = c.hit_test(c.gutter_width() + (width as f32 + 0.25) * cw, 1.0);
        assert_eq!(
            hit,
            CursorPos { line: 0, col: 1 },
            "宽度 {width}: 点击 Tab 后的 X 左半必须命中 X"
        );
    }

    // 改宽度不换文档：最大列宽/缩进列/命中立即按新宽度重算。
    let mut c = EditorCore::default();
    c.reset_document(editpad_core::Document::from_str("\tX"));
    assert_eq!(c.max_line_display_cols(), 5);
    c.set_tab_settings(8, TabBehavior::Auto);
    assert_eq!(
        c.max_line_display_cols(),
        9,
        "4→8 必须重算最大列宽（不能只升不降/保留旧值）"
    );
    assert_eq!(c.line_leading_indent_cols(0), 8);
    c.set_tab_settings(2, TabBehavior::Auto);
    assert_eq!(c.max_line_display_cols(), 3, "8→2 必须收缩最大列宽");
    assert_eq!(c.line_leading_indent_cols(0), 2);
}

#[test]
fn i3_wrap_cache_recomputes_when_page_tab_width_changes() {
    let body = "\tX\tX\tX\tX\tX\tX\tX\tX\tX\tX";
    let mut c = EditorCore::default();
    c.set_viewport_width(220.0);
    c.set_viewport_height(300.0);
    c.reset_document(editpad_core::Document::from_str(body));
    c.set_word_wrap(true);
    let max_cols = c.wrap_max_cols();
    let expected4 = wrap_breaks_with_width(body, max_cols, 4);
    assert_eq!(*c.segments_of_line(0, body), expected4, "默认 4 列折行");
    let n4 = expected4.len();
    c.set_tab_settings(2, TabBehavior::Auto);
    let expected2 = wrap_breaks_with_width(body, max_cols, 2);
    let got2 = (*c.segments_of_line(0, body)).clone();
    assert_eq!(got2, expected2, "4→2 折行索引必须按新宽度重算");
    c.set_tab_settings(8, TabBehavior::Auto);
    let expected8 = wrap_breaks_with_width(body, max_cols, 8);
    let got8 = (*c.segments_of_line(0, body)).clone();
    assert_eq!(got8, expected8, "2→8 折行索引必须按新宽度重算");
    let n2 = got2.len();
    let n8 = got8.len();
    assert!(
        n2 < n4 && n4 < n8,
        "同一行 Tab 更宽必须折成更多段：2列={n2} 4列={n4} 8列={n8}"
    );
}

/// 注入真实行布局（`refresh_visible_row_layouts`，与绘制同源）后再折行：
/// 断点必须走像素路径读宽，且同页 4→8 后重新 shaping/分行，而不是沿用旧 xs。
#[test]
fn i3_real_tab_layout_wrap_rebuilds_rows_when_width_changes() {
    let text = "\tX\tX\tX\tX\tX\tX";
    let mut c = EditorCore::default();
    c.set_tab_settings(4, TabBehavior::Auto);
    c.set_viewport_width(190.0);
    c.set_viewport_height(220.0);
    c.reset_document(editpad_core::Document::from_str(text));
    c.set_word_wrap(true);
    c.refresh_visible_row_layouts(BODY_FONT);
    assert!(
        c.trusted_xs(0, text).is_some(),
        "夹具自证：真实行布局已注入"
    );
    let breaks4 = (*c.segments_of_line(0, text)).clone();
    let rows4 = c.visual_rows_total();
    assert_eq!(
        rows4 as usize,
        breaks4.len(),
        "整行 memo 若无行数变化，视觉行数应等于像素断点段数"
    );
    let want4 =
        crate::editor::pixel_breaks(c.trusted_xs(0, text).expect("xs4"), c.wrap_max_px(), text);
    assert_eq!(breaks4, want4, "4 列：真实布局折行必须按注入 xs 的像素预算");

    c.set_tab_settings(8, TabBehavior::Auto);
    c.refresh_visible_row_layouts(BODY_FONT);
    assert!(
        c.trusted_xs(0, text).is_some(),
        "8 列：改宽后必须重新注入布局"
    );
    let breaks8 = (*c.segments_of_line(0, text)).clone();
    let rows8 = c.visual_rows_total();
    let want8 =
        crate::editor::pixel_breaks(c.trusted_xs(0, text).expect("xs8"), c.wrap_max_px(), text);
    assert_eq!(breaks8, want8, "8 列：真实布局折行必须按新 xs 的像素预算");
    assert_eq!(rows8 as usize, breaks8.len());
    assert!(
        rows8 > rows4,
        "同一行 6 个 Tab 分组：8 列折行数应多于 4 列（rows4={rows4}, rows8={rows8}, breaks4={breaks4:?}, breaks8={breaks8:?}）"
    );
}
