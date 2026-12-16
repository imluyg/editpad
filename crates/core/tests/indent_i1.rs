//! M2/I1：可配置缩进的设置模型与纯函数接口护栏。
//!
//! I1 只交付「配置 + 可发现入口 + 显式参数的纯函数」：默认必须仍是
//! 「自动 / 显示 4 列」，显式宽度先只进入配置与纯函数，不改现有编辑或渲染。

use std::path::PathBuf;

use editpad_core::indent::{
    indent_unit_with, manual_indent_unit, tab_stop_advance, tab_stop_after, IndentUnit,
};
use editpad_core::settings::{
    normalize_tab_width, TabBehavior, MAX_TAB_WIDTH, MIN_TAB_WIDTH, TAB_WIDTH_AUTO,
};
use editpad_core::Settings;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("editpad-indent-i1-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

#[test]
fn i1_defaults_and_legacy_config_are_auto_with_a_four_column_display_width() {
    let def = Settings::default();
    assert_eq!(def.tab_width, TAB_WIDTH_AUTO, "默认宽度档必须是自动");
    assert_eq!(
        def.tab_behavior,
        TabBehavior::Auto,
        "默认 Tab 形态必须是自动"
    );
    assert_eq!(def.effective_tab_width(), 4, "自动档只用于显示 4 列");

    let dir = scratch("legacy");
    let path = dir.join("config.toml");
    std::fs::write(&path, "theme = \"dark\"\nsettings_version = 1\n").unwrap();
    let legacy = Settings::load_from(&path);
    assert_eq!(legacy.theme, "dark", "其余旧偏好必须照旧读出");
    assert_eq!(legacy.tab_width, TAB_WIDTH_AUTO, "缺字段必须读成自动");
    assert_eq!(legacy.tab_behavior, TabBehavior::Auto);
    assert_eq!(legacy.effective_tab_width(), 4);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn i1_width_range_and_behavior_normalize_and_roundtrip() {
    let cases = [
        (0u8, 0u8, 4usize, "auto"),
        (1, 1, 1, "auto"),
        (2, 2, 2, "tabs"),
        (3, 3, 3, "spaces"),
        (4, 4, 4, "tabs"),
        (8, 8, 8, "spaces"),
        (16, 16, 16, "auto"),
        (17, MAX_TAB_WIDTH, MAX_TAB_WIDTH as usize, "tabs"),
        (255, MAX_TAB_WIDTH, MAX_TAB_WIDTH as usize, "spaces"),
    ];
    assert_eq!(normalize_tab_width(0), TAB_WIDTH_AUTO);
    assert_eq!(normalize_tab_width(MIN_TAB_WIDTH), MIN_TAB_WIDTH);
    assert_eq!(normalize_tab_width(MAX_TAB_WIDTH), MAX_TAB_WIDTH);
    let dir = scratch("normalize");
    let path = dir.join("config.toml");
    for (configured, normalized, effective, behavior) in cases {
        std::fs::write(
            &path,
            format!(
                "settings_version = 1\ntheme = \"dark\"\ntab_width = {configured}\ntab_behavior = \"{behavior}\"\n"
            ),
        )
        .unwrap();
        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.tab_width, normalized, "配置原值 {configured}");
        assert_eq!(
            loaded.effective_tab_width(),
            effective,
            "配置原值 {configured}"
        );
        let expected = TabBehavior::from_code(behavior);
        assert_eq!(loaded.tab_behavior, expected);
        assert_eq!(loaded.theme, "dark", "归一不得连坐其余偏好");
        loaded.save_to(&path).unwrap();
        let reloaded = Settings::load_from(&path);
        assert_eq!(reloaded.tab_width, normalized, "写回再读必须稳定");
        assert_eq!(reloaded.tab_behavior, expected);
        assert_eq!(reloaded.effective_tab_width(), effective);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains(&format!("tab_width = {normalized}")), "{raw}");
    }
    std::fs::write(
        &path,
        "settings_version = 1\ntheme = \"dark\"\ntab_width = 8\ntab_behavior = \"sideways\"\n",
    )
    .unwrap();
    let bad_behavior = Settings::load_from(&path);
    assert_eq!(
        bad_behavior.tab_behavior,
        TabBehavior::Auto,
        "未知形态回自动"
    );
    assert_eq!(bad_behavior.tab_width, 8, "未知形态不得丢掉已设宽度");
    assert_eq!(bad_behavior.theme, "dark");

    // 类型写错：逐键回默认，其它字段仍保留。
    std::fs::write(
        &path,
        "settings_version = 1\ntheme = \"dark\"\ntab_width = \"wide\"\ntab_behavior = \"spaces\"\n",
    )
    .unwrap();
    let bad_type = Settings::load_from(&path);
    assert_eq!(bad_type.tab_width, TAB_WIDTH_AUTO, "错类型回自动宽度");
    assert_eq!(bad_type.effective_tab_width(), 4);
    assert_eq!(bad_type.tab_behavior, TabBehavior::Spaces);
    assert_eq!(bad_type.theme, "dark");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn i1_tab_stop_truth_table_covers_widths_1_2_3_4_8() {
    for width in [1usize, 2, 3, 4, 8] {
        for col in 0..=17usize {
            let advance = tab_stop_advance(col, width);
            assert_eq!(advance, width - (col % width), "宽度 {width} 列 {col}");
            assert!((1..=width).contains(&advance), "Tab 至少推进 1 列");
            assert_eq!(tab_stop_after(col, width), col + advance);
            assert_eq!(tab_stop_after(col, width) % width, 0);
        }
    }
    assert_eq!(tab_stop_advance(7, 0), 1, "非法 0 宽必须安全退到 1 列");
}

#[test]
fn i1_explicit_behavior_overrides_inference_while_auto_keeps_the_old_rules() {
    let tab_line = "\tfoo";
    let space_lines = ["  a", "      b"];
    for width in [1usize, 2, 3, 4, 8] {
        assert_eq!(
            manual_indent_unit(TabBehavior::Auto, width),
            IndentUnit::Tab,
            "自动档手动 Tab 仍是真实制表符"
        );
        assert_eq!(
            manual_indent_unit(TabBehavior::Tabs, width),
            IndentUnit::Tab
        );
        assert_eq!(
            manual_indent_unit(TabBehavior::Spaces, width),
            IndentUnit::Spaces(width)
        );
        assert_eq!(
            indent_unit_with(tab_line, [tab_line], TabBehavior::Spaces, width),
            IndentUnit::Spaces(width),
            "显式空格形态压过制表符起头这一推断"
        );
        assert_eq!(
            indent_unit_with("    ", space_lines, TabBehavior::Tabs, width),
            IndentUnit::Tab,
            "显式制表符形态压过文档空格风格"
        );
        assert_eq!(
            indent_unit_with("    ", space_lines, TabBehavior::Auto, width),
            IndentUnit::Spaces(2),
            "自动档保留文档主导步长推断"
        );
    }
    assert_eq!(
        indent_unit_with(tab_line, [tab_line], TabBehavior::Auto, 4),
        IndentUnit::Tab
    );
    assert_eq!(
        indent_unit_with("", ["plain"], TabBehavior::Auto, 4),
        IndentUnit::Spaces(4),
        "自动档无证据仍兜底 4"
    );
}
