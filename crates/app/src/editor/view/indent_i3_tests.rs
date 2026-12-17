//! M2/I3：真实无头像素/行布局护栏（只有 view 子模块能直接造 EditorView）。
use super::*;
use editpad_core::settings::TabBehavior;

const PW: u32 = 440;
const PH: u32 = 300;
const EX: f32 = 20.0;
const EY: f32 = 20.0;
const EW: f32 = 400.0;
const EH: f32 = 260.0;

fn handle_with(doc: &str, width: usize, guides: bool) -> EditorHandle {
    let handle = EditorHandle::default();
    {
        let mut c = handle.borrow_mut();
        c.set_tab_settings(width, TabBehavior::Auto);
        c.reset_document(editpad_core::Document::from_str(doc));
        c.set_viewport_width(EW);
        c.set_viewport_height(EH);
        c.set_indent_guides(guides);
    }
    handle
}

fn render(handle: &EditorHandle) -> tiny_skia::Pixmap {
    let mut view = EditorView {
        core: handle.clone(),
        font: BODY_FONT,
        zoom_accum: 0.0,
    };
    let mut renderer = iced::Renderer::new(BODY_FONT, Pixels(16.0));
    let mut tree = Tree::empty();
    let limits = layout::Limits::new(Size::new(EW, EH), Size::new(EW, EH));
    let node = view.layout(&mut tree, &renderer, &limits);
    let node = node.translate(iced::Vector::new(EX, EY));
    let lyt = Layout::new(&node);
    let mut pixels = tiny_skia::Pixmap::new(PW, PH).expect("pixmap");
    pixels.fill(tiny_skia::Color::from_rgba8(255, 255, 255, 255));
    let mut mask = tiny_skia::Mask::new(PW, PH).expect("mask");
    let viewport_rect = Rectangle::with_size(Size::new(PW as f32, PH as f32));
    let viewport = iced_graphics::Viewport::with_physical_size(Size::new(PW, PH), 1.0);
    let damage = vec![viewport_rect];
    view.draw(
        &tree,
        &mut renderer,
        &Theme::Light,
        &iced::advanced::renderer::Style::default(),
        lyt,
        mouse::Cursor::Unavailable,
        &viewport_rect,
    );
    renderer.draw(
        &mut pixels.as_mut(),
        &mut mask,
        &viewport,
        &damage,
        Color::WHITE,
    );
    pixels
}

fn dark(p: tiny_skia::PremultipliedColorU8) -> bool {
    p.red() < 100 && p.green() < 100 && p.blue() < 100
}

fn leftmost_dark(pix: &tiny_skia::Pixmap, x0: u32, y0: u32, y1: u32) -> Option<u32> {
    for x in x0..pix.width() {
        for y in y0..y1.min(pix.height()) {
            if pix.pixel(x, y).is_some_and(dark) {
                return Some(x);
            }
        }
    }
    None
}

/// 真实绘制出来的 X 字形必须落在当前生效宽度算出的制表位上，
/// 而且同一页面改宽度后下一帧立即移动（行布局 memo/注入表失效）。
#[test]
fn i3_headless_tab_glyph_moves_with_effective_width_and_live_update() {
    let (first_x_width4, gutter, char_w, lh) = {
        let mut results = Vec::new();
        let mut metrics = None;
        for width in [2usize, 4, 8] {
            let handle = handle_with("\t\tX", width, false);
            let pix = render(&handle);
            let c = handle.borrow();
            let (gutter, char_w, lh) = (c.gutter_width(), c.char_width(), c.line_height());
            metrics = Some((gutter, char_w, lh));
            let x_start = (EX + gutter + char_w).round() as u32;
            let y0 = EY.round() as u32;
            let y1 = (EY + lh).ceil() as u32;
            let got = leftmost_dark(&pix, x_start, y0, y1).expect("正文里的 X 应有深色墨迹");
            let expected = EX + gutter + 2.0 * width as f32 * char_w;
            assert!(
                (got as f32 - expected).abs() <= 3.0,
                "宽度 {width}: X 墨迹左缘应在 {expected:.1}px，实得 {got}px（gutter={gutter}, char_w={char_w}）"
            );
            results.push((width, got));
        }
        assert!(
            results[0].1 < results[1].1 && results[1].1 < results[2].1,
            "2/4/8 列必须逐档右移：{results:?}"
        );
        let (gutter, char_w, lh) = metrics.unwrap();
        (results[1].1, gutter, char_w, lh)
    };
    let _ = first_x_width4;

    // 同一页：4 列渲染过一帧后改 8 列，下一帧行布局必须重算并移动。
    let handle = handle_with("\t\tX", 4, false);
    let before = render(&handle);
    let got4 = leftmost_dark(
        &before,
        (EX + gutter + char_w).round() as u32,
        EY.round() as u32,
        (EY + lh).ceil() as u32,
    )
    .expect("4 列 X 墨迹");
    handle.borrow_mut().set_tab_settings(8, TabBehavior::Auto);
    let after = render(&handle);
    let got8 = leftmost_dark(
        &after,
        (EX + gutter + char_w).round() as u32,
        EY.round() as u32,
        (EY + lh).ceil() as u32,
    )
    .expect("8 列 X 墨迹");
    let moved = got8 as f32 - got4 as f32;
    // 两个 Tab：4 列时 X 在第 8 列，8 列时在第 16 列，相差 8 个列宽。
    assert!(
        (moved - 8.0 * char_w).abs() <= 3.0,
        "4→8 列 X 应再右移 8 个列宽（{:.1}px），实移 {:.1}px（{got4}→{got8}）",
        8.0 * char_w,
        moved
    );
    // 新布局下点击 X 的左半必须命中 X（字符索引 2：两个 Tab 各 8 列后是第 3 个字符）。
    let hit = handle
        .borrow()
        .hit_test(gutter + 16.0 * char_w + 0.25 * char_w, lh * 0.5);
    assert_eq!(
        hit,
        CursorPos { line: 0, col: 2 },
        "8 列布局下点击必须按新 xs 命中"
    );
}

/// 缩进参考线也吃同一份页面宽度：2/4/8 列下第一根线落在 W 列处。
#[test]
fn i3_headless_indent_guides_move_to_new_tab_stops() {
    for width in [2usize, 4, 8] {
        let on_handle = handle_with("\t\tX", width, true);
        let off_handle = handle_with("\t\tX", width, false);
        let on = render(&on_handle);
        let off = render(&off_handle);
        let c = on_handle.borrow();
        let (gutter, char_w, lh) = (c.gutter_width(), c.char_width(), c.line_height());
        let y0 = EY.round() as u32;
        let y1 = (EY + lh).ceil() as u32;
        let mut first_diff = None;
        'scan: for x in (EX + gutter).round() as u32..PW.min((EX + EW).round() as u32) {
            for y in y0..y1 {
                if on.pixel(x, y) != off.pixel(x, y) {
                    first_diff = Some(x);
                    break 'scan;
                }
            }
        }
        let got = first_diff.expect("开参考线必须产生可见墨迹差异");
        let expected = EX + gutter + width as f32 * char_w;
        assert!(
            (got as f32 - expected).abs() <= 2.5,
            "宽度 {width}: 第一根参考线应在 {expected:.1}px，实得 {got}px"
        );
    }
}
