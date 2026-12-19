//! 命令面板／自赋热键切换缩进偏好后，状态栏必须回报落入的那一档。
//!
//! 缺陷：M2 新增的 cycle_tab_width / cycle_tab_behavior 只改 Settings 与
//! 编辑器生效值并落盘，不开设置弹窗时没有任何可见回声，用户无法确认当前
//! 制表符宽度是自动/2/4/8，或 Tab 行为是自动/制表符/空格。
use super::*;
use editpad_core::{settings::TabBehavior, Lang};

fn isolated_app(tag: &str) -> Editpad {
    let mut app = Editpad::default();
    app.settings_path_override = Some(scratch_dir(tag).join("config.toml"));
    app
}

#[test]
fn cycling_tab_width_and_behavior_reports_each_new_level_in_both_languages() {
    let mut app = isolated_app("tab-pref-feedback");
    for lang in [Lang::ZhCn, Lang::En] {
        app.settings.language = lang;
        // CycleTabWidth: 自动 → 2 → 4 → 8 → 自动（自动解析为 4 列）。
        assert_eq!(app.settings.tab_width, 0, "每轮从自动档开始");
        for (width, shown, effective) in [
            (2u8, "2", 2usize),
            (4, "4", 4),
            (8, "8", 8),
            (0, auto_label(lang), 4),
        ] {
            app.status = "哨兵".to_owned();
            dispatch(&mut app, Message::CycleTabWidth);
            assert_eq!(app.settings.tab_width, width);
            assert_eq!(
                app.cur_handle.borrow().tab_width,
                effective,
                "宽度要下发到当前页"
            );
            let expected = match lang {
                Lang::ZhCn => format!("制表符宽度：{shown}"),
                Lang::En => format!("Tab width: {shown}"),
            };
            assert_eq!(app.status, expected, "{lang:?} 宽度档 {width} 必须有回声");
        }

        // 直接走设置步进器（+1）同样回报当前值，并能在再按 −1 时回到自动。
        app.status = "哨兵".to_owned();
        dispatch(&mut app, Message::SettingsTabWidthDelta(1));
        assert_eq!(app.settings.tab_width, 1);
        assert_eq!(
            app.status,
            match lang {
                Lang::ZhCn => "制表符宽度：1",
                Lang::En => "Tab width: 1",
            }
        );
        dispatch(&mut app, Message::SettingsTabWidthDelta(-1));
        assert_eq!(app.settings.tab_width, 0);
        assert_eq!(
            app.status,
            match lang {
                Lang::ZhCn => "制表符宽度：自动",
                Lang::En => "Tab width: Auto",
            }
        );

        // CycleTabBehavior: 自动 → 制表符 → 空格 → 自动。
        assert_eq!(
            app.settings.tab_behavior,
            TabBehavior::Auto,
            "每轮从自动形态开始"
        );
        for (behavior, zh_shown, en_shown) in [
            (TabBehavior::Tabs, "制表符", "Tabs"),
            (TabBehavior::Spaces, "空格", "Spaces"),
            (TabBehavior::Auto, "自动", "Auto"),
        ] {
            app.status = "哨兵".to_owned();
            dispatch(&mut app, Message::CycleTabBehavior);
            assert_eq!(app.settings.tab_behavior, behavior);
            assert_eq!(
                app.cur_handle.borrow().tab_behavior,
                behavior,
                "形态要下发到当前页"
            );
            let expected = match lang {
                Lang::ZhCn => format!("Tab 行为：{zh_shown}"),
                Lang::En => format!("Tab behavior: {en_shown}"),
            };
            assert_eq!(app.status, expected, "{lang:?} 行为档必须显示当前形态");
        }
    }
}

fn auto_label(lang: Lang) -> &'static str {
    match lang {
        Lang::ZhCn => "自动",
        Lang::En => "Auto",
    }
}

#[test]
fn tab_preference_feedback_never_overwrites_a_settings_save_error() {
    let mut app = Editpad::default();
    let dir = scratch_dir("tab-pref-feedback-error");
    let blocker = dir.join("not-a-directory");
    std::fs::write(&blocker, "x").unwrap();
    // 父路径是普通文件，create_dir_all 必失败 ⇒ persist_settings 报错。
    app.settings_path_override = Some(blocker.join("config.toml"));
    app.status = "哨兵".to_owned();
    dispatch(&mut app, Message::CycleTabWidth);
    assert_eq!(app.settings.tab_width, 2, "内存偏好仍按操作切换");
    assert!(
        app.status_is_error,
        "落盘失败必须以错误态保留，不能被成功回声盖掉"
    );
    assert!(
        !app.status.contains("制表符宽度："),
        "失败时不得同时报宽度回声：{:?}",
        app.status
    );
}
