//! M2/I1：可配置缩进的设置界面、可重映射命令与显式宽度纯函数护栏。
//!
//! I1 不接入编辑与渲染：这里只要求新设置可读写、可发现、可执行，
//! 并让纯函数在 1/2/3/4/8 列真值表上给出可验证的结果。

use super::*;
use editpad_core::lang::{ROW_TAB_BEHAVIOR, ROW_TAB_WIDTH};
use editpad_core::settings::{TabBehavior, MAX_TAB_WIDTH, MIN_TAB_WIDTH, TAB_WIDTH_AUTO};

#[test]
fn i1_indent_rows_are_on_the_appearance_page_with_controls_in_both_languages() {
    let app = Editpad::default();
    for lang in [editpad_core::Lang::ZhCn, editpad_core::Lang::En] {
        let rows: Vec<SettingsRow> = settings_rows(lang).collect();
        for (key, needle) in match lang {
            editpad_core::Lang::ZhCn => [(ROW_TAB_WIDTH, "宽度"), (ROW_TAB_BEHAVIOR, "tab")],
            editpad_core::Lang::En => [(ROW_TAB_WIDTH, "width"), (ROW_TAB_BEHAVIOR, "tab")],
        } {
            let row = rows
                .iter()
                .find(|r| r.key == key)
                .unwrap_or_else(|| panic!("{lang:?} 缺少设置行 {key}"));
            assert_eq!(row.page, SettingsPage::Appearance, "{key} 应在外观页");
            assert!(!row.title.trim().is_empty() && !row.desc.trim().is_empty());
            let lower = format!("{} {}", row.title, row.desc).to_lowercase();
            assert!(
                lower.contains(&needle.to_lowercase()),
                "{key} 文案需可搜索：{lower}"
            );
        }
    }
    for key in [ROW_TAB_WIDTH, ROW_TAB_BEHAVIOR] {
        assert!(
            app.rows_for(SettingsPage::Appearance)
                .iter()
                .any(|r| r.key == key),
            "外观页实际渲染清单必须含 {key}"
        );
        assert!(
            app.settings_row_control(key).is_some(),
            "{key} 必须有设置控件，不能只写配置文件"
        );
    }
    let zh_width = settings_rows(editpad_core::Lang::ZhCn)
        .find(|r| r.key == ROW_TAB_WIDTH)
        .unwrap();
    assert!(
        settings_search_hit("制表符", &zh_width.title, &zh_width.desc)
            || settings_search_hit("缩进", &zh_width.title, &zh_width.desc),
        "中文搜索应能找到该设置行"
    );
    let en_width = settings_rows(editpad_core::Lang::En)
        .find(|r| r.key == ROW_TAB_WIDTH)
        .unwrap();
    assert!(settings_search_hit(
        "width",
        &en_width.title,
        &en_width.desc
    ));
    assert!(
        !en_width
            .title
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
        "英文标题不得夹中文：{}",
        en_width.title
    );
}

#[test]
fn i1_width_delta_changes_settings_persists_and_leaves_document_history_alone() {
    let dir = scratch_dir("m2-i1-width");
    let config = dir.join("config.toml");
    let mut app = Editpad::default();
    app.settings_path_override = Some(config.clone());
    let before_text = app.tabs[0].editor.borrow().doc.to_text();
    let before_undo = app.tabs[0].editor.borrow().undo_stack.len();
    let before_dirty = app.tabs[0].dirty;
    assert_eq!(app.settings.tab_width, TAB_WIDTH_AUTO);
    assert_eq!(app.settings.effective_tab_width(), 4);

    // 下限方向不越过「自动」；向上可逐列到达 16 并持久化。
    dispatch(&mut app, Message::SettingsTabWidthDelta(-1));
    assert_eq!(app.settings.tab_width, TAB_WIDTH_AUTO);
    for expected in MIN_TAB_WIDTH..=MAX_TAB_WIDTH {
        dispatch(&mut app, Message::SettingsTabWidthDelta(1));
        assert_eq!(app.settings.tab_width, expected);
        assert_eq!(app.settings.effective_tab_width(), expected as usize);
        assert_eq!(
            editpad_core::Settings::load_from(&config).tab_width,
            expected,
            "每次步进都必须落盘：{expected}"
        );
    }
    dispatch(&mut app, Message::SettingsTabWidthDelta(100));
    assert_eq!(app.settings.tab_width, MAX_TAB_WIDTH);
    dispatch(&mut app, Message::SettingsTabWidthDelta(-100));
    assert_eq!(
        app.settings.tab_width, TAB_WIDTH_AUTO,
        "负向大跨步回到自动档"
    );
    assert_eq!(app.settings.effective_tab_width(), 4);
    assert_eq!(
        editpad_core::Settings::load_from(&config).tab_width,
        TAB_WIDTH_AUTO
    );

    // 命令循环只走常用档：自动 → 2 → 4 → 8 → 自动。
    for (expected, effective) in [(2u8, 2usize), (4, 4), (8, 8), (TAB_WIDTH_AUTO, 4)] {
        dispatch(&mut app, Message::CycleTabWidth);
        assert_eq!(app.settings.tab_width, expected);
        assert_eq!(app.settings.effective_tab_width(), effective);
        assert_eq!(
            editpad_core::Settings::load_from(&config).effective_tab_width(),
            effective
        );
    }
    // 手改的自定义宽度不在循环档里：下一次命令回自动，不擅自改写成相邻档。
    dispatch(&mut app, Message::SettingsTabWidthDelta(3));
    assert_eq!(app.settings.tab_width, 3);
    dispatch(&mut app, Message::CycleTabWidth);
    assert_eq!(app.settings.tab_width, TAB_WIDTH_AUTO);

    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), before_text);
    assert_eq!(app.tabs[0].editor.borrow().undo_stack.len(), before_undo);
    assert_eq!(app.tabs[0].dirty, before_dirty);
}

#[test]
fn i1_tab_behavior_cycles_and_persists_auto_tabs_spaces() {
    let dir = scratch_dir("m2-i1-behavior");
    let config = dir.join("config.toml");
    let mut app = Editpad::default();
    app.settings_path_override = Some(config.clone());
    assert_eq!(app.settings.tab_behavior, TabBehavior::Auto);
    for expected in [TabBehavior::Tabs, TabBehavior::Spaces, TabBehavior::Auto] {
        dispatch(&mut app, Message::SettingsTabBehaviorCycled);
        assert_eq!(app.settings.tab_behavior, expected);
        assert_eq!(
            editpad_core::Settings::load_from(&config).tab_behavior,
            expected,
            "形态切换必须落盘：{expected:?}"
        );
    }
    // 命令包装消息走同一条链路：一圈后回到自动。
    dispatch(&mut app, Message::CycleTabBehavior);
    assert_eq!(app.settings.tab_behavior, TabBehavior::Tabs);
    assert_eq!(
        editpad_core::Settings::load_from(&config).tab_behavior,
        TabBehavior::Tabs
    );
    dispatch(&mut app, Message::CycleTabBehavior);
    assert_eq!(app.settings.tab_behavior, TabBehavior::Spaces);
    dispatch(&mut app, Message::CycleTabBehavior);
    assert_eq!(app.settings.tab_behavior, TabBehavior::Auto);
}

#[test]
fn i1_indent_actions_are_discoverable_assignable_and_dispatch_to_the_same_messages() {
    use crate::hotkeys::{dispatch_action, palette_commands, HOTKEY_ACTIONS};
    use iced::keyboard::Modifiers;
    let expected = [
        ("cycle_tab_width", "CycleTabWidth"),
        ("cycle_tab_behavior", "CycleTabBehavior"),
    ];
    for (id, _variant) in expected {
        let action = HOTKEY_ACTIONS
            .iter()
            .find(|a| a.id == id)
            .unwrap_or_else(|| panic!("注册表缺少可重映射动作 {id}"));
        assert!(
            action.default_combos.is_empty(),
            "{id} 首版不入默认键表，不能挤占既有组合"
        );
        for lang in editpad_core::Lang::ALL {
            let title = action.desc.text(lang);
            assert!(!title.trim().is_empty(), "{id} 在 {lang:?} 下缺说明");
            assert!(
                palette_commands(lang)
                    .iter()
                    .any(|c| c.id == id && c.title == title),
                "{id} 必须进入命令面板（{lang:?}）"
            );
        }
        assert!(!action.desc.text(editpad_core::Lang::ZhCn).trim().is_empty());
    }
    assert!(matches!(
        dispatch_action("cycle_tab_width", Modifiers::empty()),
        Some(Message::CycleTabWidth)
    ));
    assert!(matches!(
        dispatch_action("cycle_tab_behavior", Modifiers::empty()),
        Some(Message::CycleTabBehavior)
    ));
    let app = Editpad::default();
    for (id, _) in expected {
        let entry = app
            .palette_all_entries()
            .into_iter()
            .find(|e| e.command_id == Some(id))
            .unwrap_or_else(|| panic!("命令面板没有 {id}"));
        assert_eq!(entry.detail, "—", "未赋键动作的键位占位应为破折号");
        assert!(!entry.title.trim().is_empty());
    }

    // 可赋键：经设置捕获写入映射后，真实按键分发到动作消息。
    let mut app = Editpad::default();
    let dir = scratch_dir("m2-i1-hotkeys");
    app.settings_path_override = Some(dir.join("config.toml"));
    for (id, combo, want_width, want_behavior) in [
        ("cycle_tab_width", "Ctrl+Shift+F11", true, false),
        ("cycle_tab_behavior", "Ctrl+Shift+F12", false, true),
    ] {
        dispatch(&mut app, Message::HotkeyCaptureStarted(id));
        dispatch(&mut app, Message::HotkeyCaptureKey(combo.to_owned()));
        assert_eq!(
            app.settings.hotkeys.get(id).map(String::as_str),
            Some(combo),
            "{id} 必须能赋键"
        );
        let (mods, key) = parse_combo_for_test(combo);
        let hit = handle_key(key, mods, &app.settings.hotkeys);
        assert_eq!(
            hit.as_ref()
                .is_some_and(|m| matches!(m, Message::CycleTabWidth)),
            want_width,
            "{id} 经 {combo} 应分发 CycleTabWidth"
        );
        assert_eq!(
            hit.as_ref()
                .is_some_and(|m| matches!(m, Message::CycleTabBehavior)),
            want_behavior,
            "{id} 经 {combo} 应分发 CycleTabBehavior"
        );
    }
}

#[test]
fn i1_pure_whitespace_helpers_obey_explicit_widths_1_2_3_4_8() {
    use crate::editor::metrics::{char_cols, char_cols_with_width, TAB_STOP_COLS};
    use crate::editor::{entab_leading_ws, expand_tabs_in};

    // 默认包装器保持原口径，不改任何现有渲染结果。
    assert_eq!(TAB_STOP_COLS, 4);
    for col in 0..=11 {
        assert_eq!(char_cols('\t', col), char_cols_with_width('\t', col, 4));
        assert_eq!(char_cols('a', col), char_cols_with_width('a', col, 4));
        assert_eq!(char_cols('中', col), char_cols_with_width('中', col, 4));
    }

    for width in [1usize, 2, 3, 4, 8] {
        for col in 0..=11usize {
            let want = width - (col % width);
            assert_eq!(
                char_cols_with_width('\t', col, width) as usize,
                want,
                "char_cols_with_width: 宽度 {width} 列 {col}"
            );
            assert_eq!(char_cols_with_width('a', col, width), 1.0);
            assert_eq!(char_cols_with_width('中', col, width), 2.0);
        }
        // 制表位列推进：Tab 落点总在 width 的整数倍。
        let expanded = expand_tabs_in("\t", false, width);
        assert_eq!(expanded, " ".repeat(width));
        let after_a = expand_tabs_in("a\tb", false, width);
        let want_after_a = width - (1 % width);
        assert_eq!(
            after_a,
            format!("a{}b", " ".repeat(want_after_a)),
            "expand_tabs_in 宽度 {width}"
        );
        // 宽字符占 2 列：Tab 从第 2 列推进到下一个 width 制表位。
        let after_wide = expand_tabs_in("中\tX", false, width);
        let want_wide = width - (2 % width);
        assert_eq!(
            after_wide,
            format!("中{}X", " ".repeat(want_wide)),
            "expand_tabs_in 宽字符 宽度 {width}"
        );
        // 行首模式只碰行首 Tab。
        assert_eq!(expand_tabs_in("a\tb", true, width), "a\tb");
        assert_eq!(
            expand_tabs_in(" \tb", false, width),
            format!("{}b", " ".repeat(1 + width - (1 % width))),
            "空格悬置后 Tab 补到下一制表位：宽度 {width}"
        );

        // 行首到一档的空格收拢成一个 Tab；不足一档不动。
        let full = " ".repeat(width);
        let full_with_x = format!("{full}X");
        let expect = if width >= 2 {
            "\tX".to_owned()
        } else {
            full_with_x.clone()
        };
        assert_eq!(
            entab_leading_ws(&full_with_x, width),
            expect,
            "宽度 {width}"
        );
        let extra2 = format!("{}X", " ".repeat(width + 2));
        let expect_extra = match width {
            1 => extra2.clone(),
            2 => "\t\tX".to_owned(),
            _ => "\t  X".to_owned(),
        };
        assert_eq!(
            entab_leading_ws(&extra2, width),
            expect_extra,
            "宽度 {width}"
        );
        // 既有 Tab 原样保留；首个非空白之后的空格与 Tab 不碰。
        assert_eq!(entab_leading_ws(" \t X", width), " \t X");
        assert_eq!(entab_leading_ws("a    b", width), "a    b");
    }
}
