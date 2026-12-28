//! 配置写盘失败必须留在状态栏；随后产生的成功回声不能把它盖成「成功」。
//!
//! P347 把 `persist_settings` 的写失败回传做出来了，但多个调用方随后无条件
//! `set_status(成功文案)`：错误日志被覆盖、status_is_error 归零，用户以为设置
//! 已保存，下次启动才发现偏好全部回默认。用「设置目标父路径是普通文件」
//! 稳定注入写盘失败，逐条验证内存操作生效但错误提示必须保留。
use super::*;
use editpad_core::{Key, Lang};

fn install_broken_settings_path(app: &mut Editpad, tag: &str) -> std::path::PathBuf {
    let blocker = scratch_dir(tag).join("not-a-directory");
    std::fs::write(&blocker, "x").unwrap();
    let target = blocker.join("config.toml");
    app.settings_path_override = Some(target.clone());
    target
}

fn assert_save_error_kept(app: &Editpad, what: &str) {
    assert!(
        app.status_is_error,
        "{what}：写盘失败的错误态被成功回声盖掉了，实得 {:?}",
        app.status
    );
    assert!(
        app.status.starts_with(app.t(Key::StSettingsSaveFailed)),
        "{what}：状态栏必须是保存设置失败，实得 {:?}",
        app.status
    );
}

#[test]
fn preference_echoes_do_not_cover_a_real_save_failure() {
    let mut app = Editpad::default();
    install_broken_settings_path(&mut app, "settings-save-prefs");

    app.set_status("哨兵".to_owned());
    dispatch(&mut app, Message::SettingsBackupModeToggled);
    assert_save_error_kept(&app, "备份模式三态循环");

    app.set_status("哨兵".to_owned());
    dispatch(&mut app, Message::RecentsCleared);
    assert_save_error_kept(&app, "清空最近文件");
    assert!(
        app.settings.recent_files.is_empty(),
        "内存里的最近列表仍应清空"
    );

    app.settings
        .hotkeys
        .insert("save".to_owned(), "Ctrl+Shift+1".to_owned());
    app.hotkey_capture = Some("save");
    app.set_status("哨兵".to_owned());
    dispatch(&mut app, Message::HotkeysResetAll);
    assert_save_error_kept(&app, "恢复默认热键");
    assert!(app.settings.hotkeys.is_empty(), "内存热键仍应恢复默认");
    assert!(app.hotkey_capture.is_none(), "录键态必须退出，不能停在半途");
}

#[test]
fn switching_language_keeps_save_error_visible_while_ui_language_still_changes() {
    let mut app = Editpad::default();
    install_broken_settings_path(&mut app, "settings-save-language");
    dispatch(
        &mut app,
        Message::LanguageOptionSelected(editpad_core::LangOption {
            lang: Lang::En,
            ui: Lang::ZhCn,
        }),
    );
    assert_eq!(app.settings.language, Lang::En, "内存/界面语言仍即时切换");
    assert_save_error_kept(&app, "切换界面语言");
}

#[test]
fn syntax_override_and_auto_restore_keep_save_errors() {
    let mut app = loaded_txt_app();
    install_broken_settings_path(&mut app, "settings-save-syntax");
    let index = editpad_core::available_syntax_names()
        .iter()
        .position(|n| *n == "Rust")
        .expect("语法清单必须有 Rust");
    dispatch(&mut app, Message::SyntaxPick(index));
    assert_eq!(
        app.settings.syntax_overrides.get("txt").map(String::as_str),
        Some("Rust"),
        "内存覆盖仍生效"
    );
    assert_save_error_kept(&app, "手动指定本页语法");

    dispatch(&mut app, Message::SyntaxAutoDetect);
    assert!(!app.settings.syntax_overrides.contains_key("txt"));
    assert_save_error_kept(&app, "恢复自动语法判定");
}

#[test]
fn recording_a_new_hotkey_keeps_save_error_visible_and_still_exits_capture() {
    let mut app = Editpad::default();
    install_broken_settings_path(&mut app, "settings-save-hotkey");
    app.hotkey_capture = Some("save");
    dispatch(
        &mut app,
        Message::HotkeyCaptureKey("Ctrl+Shift+1".to_owned()),
    );
    assert_eq!(
        app.settings.hotkeys.get("save").map(String::as_str),
        Some("Ctrl+Shift+1"),
        "内存映射照常提交"
    );
    assert!(app.hotkey_capture.is_none(), "录键态要退出");
    assert_save_error_kept(&app, "录键改绑保存");
}

#[test]
fn renaming_a_tab_keeps_save_error_visible_after_the_disk_rename_succeeds() {
    let (mut app, _) = loaded_real_file_app("settings-save-rename");
    install_broken_settings_path(&mut app, "settings-save-rename-bad");
    app.renaming_tab = Some(app.tabs[0].id);
    app.rename_input = "renamed.txt".to_owned();
    dispatch(&mut app, Message::TabRenameCommitted);
    assert_eq!(
        app.tab()
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str()),
        Some("renamed.txt"),
        "磁盘改名与页路径迁移本身应成功"
    );
    assert_save_error_kept(&app, "标签页重命名后的最近列表落盘");
}
