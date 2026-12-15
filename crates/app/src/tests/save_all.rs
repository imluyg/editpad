//! P402：全部保存（文件菜单 / 命令面板）的应用层接线。
//!
//! 判据分两层：**串行推进**（上一页的 Saved 回报落定后才发下一页，任何时刻
//! 只有一次落盘在途）与**账目**（成功/失败/被拦下/未命名四档，收尾汇总成
//! 一句话）。真正的写盘次序（编码、写前备份、P63 外部改动守卫）由既有的
//! `save_page` 承担，本文件只钉「按谁的顺序、写几页、怎么说」。

use super::*;
use editpad_core::EncodeNotice;

/// 造 N 页「置脏且已命名」的标签页（路径只作归属，不落盘——写盘任务在本文件
/// 里一律用 Saved 回报模拟，与既有保存用例同一手法）。
fn app_with_dirty_pages(count: usize) -> Editpad {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("c0".into())));
    app.tabs[0].path = Some(PathBuf::from("C:/w/p0.txt"));
    for i in 1..count {
        dispatch(&mut app, Message::NewTab);
        dispatch(&mut app, Message::Edit(EditOp::InsertText(format!("c{i}"))));
        app.tabs[i].path = Some(PathBuf::from(format!("C:/w/p{i}.txt")));
    }
    app
}

fn complete_save(app: &mut Editpad, idx: usize) {
    let (id, version) = (app.tabs[idx].id, app.tabs[idx].version);
    dispatch(
        app,
        Message::Saved(id, version, Ok(EncodeNotice::default())),
    );
}

#[test]
fn save_all_walks_every_dirty_named_page_one_at_a_time() {
    let mut app = app_with_dirty_pages(3);
    dispatch(&mut app, Message::SaveAllRequested);
    assert!(app.busy, "第一页应立刻开始落盘");
    assert!(app.save_all.is_some(), "队列应登记在途");
    assert!(
        app.status.contains("正在保存第 1/3"),
        "开页就要报进度（长批量不报进度等于没反应），实得 {:?}",
        app.status
    );

    complete_save(&mut app, 0);
    assert!(!app.tabs[0].dirty, "第一页落定后清脏");
    assert!(app.busy, "第二页应紧接着开始（串行，不并发写盘）");
    assert_eq!(app.save_all.as_ref().map(|b| b.queue.len()), Some(1));
    assert!(
        app.status.contains("正在保存第 2/3"),
        "进度要跟着走，实得 {:?}",
        app.status
    );

    complete_save(&mut app, 1);
    assert!(app.busy, "第三页应接着开始");
    complete_save(&mut app, 2);

    assert!(!app.busy, "全部落定后必须退出忙态");
    assert!(app.save_all.is_none(), "批量账目收口后不留在场");
    assert!(app.tabs.iter().all(|t| !t.dirty), "三页都该干净");
    assert!(
        app.status.contains("已保存 3"),
        "状态栏要报一共存了几页，实得 {:?}",
        app.status
    );
}

#[test]
fn save_all_names_the_untitled_tabs_it_could_not_save() {
    let mut app = Editpad::default();
    // 第一页：未命名且置脏（只能另存为）；第二页：命名且置脏
    dispatch(&mut app, Message::Edit(EditOp::InsertText("dirty".into())));
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("dirty2".into())));
    let named = app.active_tab;
    app.tabs[named].path = Some(PathBuf::from("C:/w/named.txt"));

    dispatch(&mut app, Message::SaveAllRequested);
    assert!(app.busy, "命名页照常开写");
    complete_save(&mut app, named);

    assert!(app.save_all.is_none());
    assert!(app.tabs[0].dirty, "未命名页保持置脏（没有被偷偷丢掉）");
    assert!(
        app.status.contains("已保存 1") && app.status.contains("未命名"),
        "汇总要同时说清存了几页、哪些页需要另存为，实得 {:?}",
        app.status
    );
}

#[test]
fn save_all_skips_a_queued_page_that_was_closed_before_its_turn() {
    let mut app = app_with_dirty_pages(3);
    // 先把活动页挪回第一页，再让第三页（在队列里）被移除——模拟批量期间关页
    dispatch(&mut app, Message::SwitchTab(0));
    dispatch(&mut app, Message::SaveAllRequested);
    assert!(app.busy);
    let doomed = app.tabs[2].id;
    // 直接摘掉队列里那一页（等价于它在轮到自己之前被关掉；id 不会复用）
    app.tabs.remove(2);
    assert!(app.tabs.iter().all(|t| t.id != doomed));

    complete_save(&mut app, 0);
    assert!(app.busy, "第二页照常接着写");
    complete_save(&mut app, 1);
    assert!(!app.busy);
    assert!(app.save_all.is_none());
    assert!(
        app.status.contains("已保存 2"),
        "被关掉的那页既不写也不 panic，实得 {:?}",
        app.status
    );
}

/// 第 404 轮：全部保存拿到默认键 F10（裸功能键；本仓 F 家族都是命令键）。
#[test]
fn save_all_has_a_default_key_of_f10() {
    use iced::keyboard::{self, key::Named};
    let msg = handle_key_defaults(
        keyboard::Key::Named(Named::F10),
        keyboard::Modifiers::empty(),
    );
    assert!(
        matches!(msg, Some(Message::SaveAllRequested)),
        "F10 应触发全部保存，实得 {msg:?}"
    );
}

#[test]
fn save_all_refuses_to_start_while_a_save_is_already_running() {
    let mut app = app_with_dirty_pages(1);
    app.busy = true;
    dispatch(&mut app, Message::SaveAllRequested);
    assert!(app.save_all.is_none(), "不许叠第二份批量账目");
    assert!(
        app.status.contains("正在保存"),
        "忙态要说人话，实得 {:?}",
        app.status
    );
    assert!(app.tabs[0].dirty, "一页都没动");
}

#[test]
fn save_all_with_nothing_dirty_says_so_instead_of_reporting_zero() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::SaveAllRequested);
    assert!(app.save_all.is_none());
    assert!(app.status.contains("没有需要保存"), "实得 {:?}", app.status);
}

#[test]
fn save_all_keeps_going_after_a_page_fails_and_reports_the_reason() {
    let mut app = app_with_dirty_pages(2);
    dispatch(&mut app, Message::SaveAllRequested);
    let (id0, v0) = (app.tabs[0].id, app.tabs[0].version);
    dispatch(
        &mut app,
        Message::Saved(id0, v0, Err("拒绝访问".to_owned())),
    );
    assert_eq!(app.save_all.as_ref().map(|b| b.failed), Some(1));
    assert!(app.busy, "失败不打断队列，第二页照常开始");

    complete_save(&mut app, 1);
    assert!(app.save_all.is_none());
    assert!(
        app.status.contains("已保存 1") && app.status.contains("拒绝访问"),
        "汇总既要报成功页数，也要带上失败原因，实得 {:?}",
        app.status
    );
}

/// 批量保存的最后一行是汇总：某一页**显式改码**发生转码（GBK → UTF-8）时
/// 那句知情提示不能被汇总吞掉——否则用户永远不知道自己的文件在这次
/// 「全部保存」里换了编码。（未显式改码的页沿用源编码，不产生提示。）
#[test]
fn save_all_keeps_a_pages_transcode_notice_in_the_summary() {
    let mut app = app_with_dirty_pages(1);
    app.tabs[0].encoding_label = "GBK".to_owned();
    app.tabs[0].source_encoding = Some(editpad_core::TextEncoding::Gbk);
    app.tabs[0].save_encoding = Some(editpad_core::SaveEncoding::Utf8); // 显式改码才转码
    dispatch(&mut app, Message::SaveAllRequested);
    complete_save(&mut app, 0);
    assert!(
        app.status.contains("GBK") && app.status.contains("UTF-8"),
        "转码提示要并进汇总，实得 {:?}",
        app.status
    );
}

#[test]
fn save_all_counts_read_only_pages_and_saves_the_rest() {
    let mut app = app_with_dirty_pages(2);
    // 第一页上只读锁（Ctrl+R 的同一把锁）：save_page 会当场拒收
    dispatch(&mut app, Message::SwitchTab(0));
    dispatch(&mut app, Message::ToggleReadOnly);
    assert!(app.tabs[0].editor.borrow().read_only, "前提：第一页已上锁");

    dispatch(&mut app, Message::SaveAllRequested);
    assert_eq!(
        app.save_all.as_ref().map(|b| b.refused),
        Some(1),
        "只读页要记一笔「被拦下」"
    );
    assert!(app.busy, "第二页照常开始");

    complete_save(&mut app, 1);
    assert!(app.save_all.is_none());
    assert!(
        app.status.contains("已保存 1") && app.status.contains("被拦下"),
        "汇总要说清只读页没写，实得 {:?}",
        app.status
    );
    assert!(app.tabs[0].dirty, "被拦下的页内容一动不动");
}
