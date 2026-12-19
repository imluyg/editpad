//! 状态栏的一次性回声属于产生它的那一页：换页后不得挂在新页上冒充本次结果。
//!
//! 历史缺陷（B5）：set_active_tab 清掉旧页的命中表、列编辑器、右键菜单、
//! 编码/行尾菜单与统计卡片，却保留 status 与 status_is_error。页 A 的
//! 「保存失败」或「已重命名」切到页 B 仍原样显示，用户会误以为失败/成功属于 B。
use super::*;

#[test]
fn switching_tabs_clears_the_previous_pages_one_shot_status_only_on_real_change() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("页 A".into())));
    dispatch(&mut app, Message::NewTab);
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.active_tab, 1, "夹具：当前在页 B");

    // 切回页 A，留下一个错误态的一次性回声。
    dispatch(&mut app, Message::SwitchTab(0));
    app.set_status_error("保存失败：页 A 独占的错误");
    assert!(app.status_is_error && !app.status.is_empty());

    // 真换到页 B：旧页错误必须清掉，连错误标记也复位。
    dispatch(&mut app, Message::SwitchTab(1));
    assert_eq!(app.active_tab, 1);
    assert!(
        app.status.is_empty(),
        "换页后不得保留页 A 的错误：{:?}",
        app.status
    );
    assert!(!app.status_is_error, "空状态栏不得带着旧错误标记");

    // 普通成功回声同样是一次性的：页 B 留下它，切回 A 后必须消失。
    app.set_status("已重命名：只属于页 B".to_owned());
    assert!(!app.status_is_error);
    dispatch(&mut app, Message::SwitchTabNext);
    assert_eq!(app.active_tab, 0, "两页间 SwitchTabNext 应回到 A");
    assert!(
        app.status.is_empty(),
        "换页后不得保留页 B 的成功回声：{:?}",
        app.status
    );

    // 同页重复激活（含越界钳到当前页）不是换页：不应吞掉刚产生的结果。
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!".into())));
    app.set_status("当前页结果".to_owned());
    app.set_active_tab(0);
    assert_eq!(app.status, "当前页结果", "同下标激活不得清状态");
    // 越界下标钳到末页：当前已在末页时仍是同页，不当作换页。
    dispatch(&mut app, Message::SwitchTab(1));
    app.set_status("末页结果".to_owned());
    app.set_active_tab(usize::MAX);
    assert_eq!(app.active_tab, 1);
    assert_eq!(app.status, "末页结果", "越界钳到当前页也不得清状态");
}

/// 关闭活动页会直接重排当前页，不起 set_active_tab；旧页回声仍必须作废。
/// 关闭后台页时当前页身份没变，它的状态不能被连坐清掉。
#[test]
fn closing_the_active_tab_drops_its_status_but_closing_a_background_tab_keeps_current_status() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::NewTab);
    assert_eq!((app.tabs.len(), app.active_tab), (2, 1));
    app.set_status_error("页 B 保存失败");
    dispatch(&mut app, Message::CloseTabAt(1));
    assert_eq!(
        (app.tabs.len(), app.active_tab),
        (1, 0),
        "关掉活动页后落到邻页"
    );
    assert!(
        app.status.is_empty(),
        "被关掉的页留下的错误不得带到邻页：{:?}",
        app.status
    );
    assert!(!app.status_is_error, "旧错误标记必须复位");

    // 三页，活动页是末页；关掉后台页 0 只让下标左移，当前文档没换。
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::NewTab);
    assert_eq!((app.tabs.len(), app.active_tab), (3, 2));
    let active_id = app.tab().id;
    app.set_status("当前页结果".to_owned());
    dispatch(&mut app, Message::CloseTabAt(0));
    assert_eq!((app.tabs.len(), app.active_tab), (2, 1));
    assert_eq!(app.tab().id, active_id, "关闭前面的后台页后仍是同一页文档");
    assert_eq!(
        app.status, "当前页结果",
        "当前页身份未变，状态栏回声必须保留"
    );

    // 再关闭当前活动页：成功回声也必须随旧页一起作废。
    dispatch(&mut app, Message::CloseTabAt(1));
    assert_eq!(app.tabs.len(), 1);
    assert!(
        app.status.is_empty(),
        "关闭活动页后成功回声不得挂在幸存页：{:?}",
        app.status
    );
}
