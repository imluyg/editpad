//! 设置写盘恢复成功后，不能继续挂着上一次的红色「保存设置失败」。
//!
//! 反过来：成功写盘是后台收尾，不能顺手清掉用户当前看到的无关错误（例如
//! 文件保存失败）；一旦别的状态接管了状态栏，设置失败提示的归属也须作废。
use super::*;
use editpad_core::Key;

fn broken_settings_target(tag: &str) -> std::path::PathBuf {
    let blocker = scratch_dir(tag).join("not-a-directory");
    std::fs::write(&blocker, "x").unwrap();
    blocker.join("config.toml")
}

#[test]
fn a_later_successful_settings_save_clears_the_previous_settings_failure_status() {
    let mut app = Editpad::default();
    app.settings_path_override = Some(broken_settings_target("settings-recovery-bad"));
    dispatch(&mut app, Message::ThemeToggled);
    assert!(app.status_is_error);
    assert!(app.status.starts_with(app.t(Key::StSettingsSaveFailed)));

    let good = scratch_dir("settings-recovery-good").join("config.toml");
    app.settings_path_override = Some(good.clone());
    dispatch(&mut app, Message::ThemeToggled);
    assert!(good.exists(), "第二次写盘应真正成功");
    assert!(
        app.status.is_empty(),
        "已恢复落盘后旧设置失败提示不能常驻：{:?}",
        app.status
    );
    assert!(!app.status_is_error);
    assert!(!app.find_status);
}

#[test]
fn a_successful_settings_save_does_not_clear_an_unrelated_error() {
    let mut app = Editpad::default();
    let good = scratch_dir("settings-recovery-unrelated").join("config.toml");
    app.settings_path_override = Some(good.clone());
    app.set_status_error("文件保存失败：磁盘已满");
    dispatch(&mut app, Message::ThemeToggled);
    assert!(good.exists(), "设置写盘本身成功");
    assert_eq!(app.status, "文件保存失败：磁盘已满");
    assert!(app.status_is_error, "无关错误必须原样保留");
}

#[test]
fn once_another_error_takes_the_status_bar_a_later_save_success_leaves_it_alone() {
    let mut app = Editpad::default();
    app.settings_path_override = Some(broken_settings_target("settings-recovery-override-bad"));
    dispatch(&mut app, Message::ThemeToggled);
    assert!(app.status_is_error);
    app.set_status_error("文件保存失败：接管状态栏");
    let good = scratch_dir("settings-recovery-override-good").join("config.toml");
    app.settings_path_override = Some(good.clone());
    dispatch(&mut app, Message::ThemeToggled);
    assert!(good.exists());
    assert_eq!(app.status, "文件保存失败：接管状态栏");
    assert!(
        app.status_is_error,
        "接管后的错误不属于设置保存，不得被清掉"
    );
}

#[test]
fn a_normal_info_taking_the_status_bar_is_not_cleared_by_a_later_settings_success() {
    let mut app = Editpad::default();
    app.settings_path_override = Some(broken_settings_target("settings-recovery-info-bad"));
    dispatch(&mut app, Message::ThemeToggled);
    assert!(app.status_is_error);
    app.set_status("已复制路径".to_owned());
    let good = scratch_dir("settings-recovery-info-good").join("config.toml");
    app.settings_path_override = Some(good.clone());
    dispatch(&mut app, Message::ThemeToggled);
    assert!(good.exists());
    assert_eq!(
        app.status, "已复制路径",
        "普通信息已接管状态栏，设置后台写成功不得清它"
    );
    assert!(!app.status_is_error);
}
