use super::chrome_styles::*;
use super::settings_ui::*;
use super::*;
use iced::futures::{executor::block_on, StreamExt};

/// P301：夹具代做后台扫描线程那一步。`FindScanDone` 的载荷是**造好的**命中表
/// （「能否按行二分」那趟 O(表长) 判序随表算完，生产里发生在扫描线程），
/// 不再是裸命中向量——所以喂结果前都要过这一道。
fn scanned(hits: Vec<editpad_core::MatchPos>) -> crate::editor::FindHitTable {
    // 夹具默认"没触顶"：要测封顶的格子自己走生产扫描入口（L-19）
    crate::editor::FindHitTable::new(hits, false)
}

/// 落盘夹具目录：`%TEMP%\editpad-app-tests\<tag>-<pid>`（P212 纠注释——
/// 原文写「项目内落盘目录：系统 TEMP 在部分沙箱下不可写」，与代码相反；
/// autosave.rs 的同款假注释已随体检项 E-7 改过，这处是它的出处）。
fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("editpad-app-tests")
        .join(format!("{tag}-{}", std::process::id()));
    fs_create_dir_all(&dir);
    // P290：夹具地基隔离。目录名按进程 ID 拼，而 Windows **会回收 PID**——上一次运行
    // 留下的文件会被下次运行当成"本次改名成功了"（实测：`rename_commit_...` 用例
    // 因残留 `renamed-b.txt` 命中 `update/file.rs:913` 的"目标已存在"分支而静默拒绝
    // 改名，磁盘侧三条断言却被残留替着通过，只有内存 path 那条红）。
    // 只清**子项**、不动目录本身：若某条用例故意把这条路径占成文件（E-7 那类
    // `remove_dir_all` 恒失败的情形），`read_dir` 报错即静默跳过，行为与改前一致。
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let _ = std::fs::remove_dir_all(&p);
            } else {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    dir
}

/// P220：外部改动提示条队列存的是**页 id**（下标会随关页漂移）。
/// 测试里仍按下标写「本该是哪几页」，由本函数换算成 id——换算发生在
/// 断言那一刻，所以调用点必须保证「那一页此刻还在该下标上」；不保证的
/// 地方改为在识别出该页时先把 id 存进局部变量。
fn prompt_ids(app: &Editpad, idxs: &[usize]) -> Option<Vec<u64>> {
    Some(idxs.iter().map(|&i| app.tabs[i].id).collect())
}

/// std::fs 的薄封装（避免测试里到处 use std::fs）。
fn fs_create_dir_all(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
}

#[test]
fn panic_message_handles_known_payloads() {
    use editpad_core::Lang;
    assert_eq!(panic_message(&"字符串字面量", Lang::ZhCn), "字符串字面量");
    assert_eq!(
        panic_message(&(String::from("堆上字符串")), Lang::ZhCn),
        "堆上字符串"
    );
    assert_eq!(panic_message(&42_i32, Lang::ZhCn), "未知原因");
    // A8＝P377 那一族剩下的最后一格：兜底那句改走键表 ⇒ 英文侧另有文案
    assert_eq!(panic_message(&42_i32, Lang::En), "unknown reason");
    // 正面对照：认得的载荷两语言下同值——那是 panic 抛出的原文，翻译它才是假话
    assert_eq!(panic_message(&"boom", Lang::En), "boom");
    // 兜底之外没有汉字漏网（英文界面拼出的那句失败说明整条要干净）
    let en = panic_message(
        &std::collections::HashMap::<String, String>::new(),
        Lang::En,
    );
    assert!(
        !en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
        "英文侧兜底文案不许有汉字，实际 {en:?}"
    );
}

/// 测试内派发：显式丢弃 Task（update 的返回值仅运行时消费）
///（自 editor.rs 迁入：多个域文件共用，见第 85 轮 Phase 3a）
fn dispatch(app: &mut Editpad, message: Message) {
    let _ = app.update(message);
}

/// 测试便捷：默认（无重映射）热键分发（自 settings.rs 迁入，多域共用）。
fn handle_key_defaults(key: keyboard::Key, mods: keyboard::Modifiers) -> Option<Message> {
    handle_key(key, mods, &std::collections::HashMap::new())
}

/// 构造一个已按 .txt 加载完成的应用（纯文本路径）（自 file.rs 迁入，多域共用）。
fn loaded_txt_app() -> Editpad {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/note.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("base"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    app
}

/// 构造「真实落盘文件 + 已按该文件加载完成」的应用：
/// `file_stamp` 为真实磁盘戳，供外部修改守卫测试使用（自 file.rs 迁入）。
fn loaded_real_file_app(tag: &str) -> (Editpad, PathBuf) {
    let path = scratch_dir(tag).join("note.txt");
    std::fs::write(&path, "base").unwrap();
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("base"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    (app, path)
}

/// 构造 N 页应用：页 0 置脏（内容 "d0"），其余干净；返回应用（自 tabs.rs 迁入）。
fn app_with_tabs(n: usize) -> Editpad {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("d0".into())));
    for _ in 1..n {
        dispatch(&mut app, Message::NewTab);
    }
    app
}

/// 把规范组合串解析回 (修饰键, 按键)——热键表与分发一致性的驱动器
///（自 settings.rs 迁入，多域共用）。
fn parse_combo_for_test(combo: &str) -> (keyboard::Modifiers, keyboard::Key) {
    use iced::keyboard::{self, key::Named};
    let mut mods = keyboard::Modifiers::empty();
    let mut tokens = combo.split('+').map(str::trim).rev();
    let key_name = tokens
        .next()
        .unwrap_or_else(|| panic!("空组合键 {combo:?}"));
    for tok in tokens {
        mods |= match tok {
            "Ctrl" => keyboard::Modifiers::CTRL,
            "Shift" => keyboard::Modifiers::SHIFT,
            other => panic!("未知修饰键 {other:?}"),
        };
    }
    let key = match key_name {
        "Tab" => keyboard::Key::Named(Named::Tab),
        "Home" => keyboard::Key::Named(Named::Home),
        "End" => keyboard::Key::Named(Named::End),
        // 第 57 轮行操作热键引入方向键组合
        "Up" => keyboard::Key::Named(Named::ArrowUp),
        "Down" => keyboard::Key::Named(Named::ArrowDown),
        "Left" => keyboard::Key::Named(Named::ArrowLeft),
        "Right" => keyboard::Key::Named(Named::ArrowRight),
        "PageUp" => keyboard::Key::Named(Named::PageUp),
        "PageDown" => keyboard::Key::Named(Named::PageDown),
        "Insert" => keyboard::Key::Named(Named::Insert),
        "Delete" => keyboard::Key::Named(Named::Delete),
        // P122：Ctrl+Backspace 删到词首（与 combo_string/normalize_combo
        // 白名单同步）
        "Backspace" => keyboard::Key::Named(Named::Backspace),
        // P313：三个符号键的规范名解析回符号字符（注册表写名字、
        // combo_string 报的是按下实际得到的字符，两边必须对得上）
        "Plus" => keyboard::Key::Character("+".into()),
        "Minus" => keyboard::Key::Character("-".into()),
        "Equal" => keyboard::Key::Character("=".into()),
        // 第 315 轮 C0：反引号（Markdown 行内代码）——注册表写名字，
        // combo_string 报的是按下实际得到的字符，两边必须对得上
        "Backquote" => keyboard::Key::Character("`".into()),
        // 第 60 轮：书签导航引入裸/Shift 功能键组合
        name if name.len() >= 2 && name.starts_with('F') => {
            let n: u8 = name[1..]
                .parse()
                .unwrap_or_else(|_| panic!("测试解析器未支持的键名 {name:?}"));
            assert!((1..=12).contains(&n), "测试解析器未支持的键名 {name:?}");
            keyboard::Key::Named(match n {
                1 => Named::F1,
                2 => Named::F2,
                3 => Named::F3,
                4 => Named::F4,
                5 => Named::F5,
                6 => Named::F6,
                7 => Named::F7,
                8 => Named::F8,
                9 => Named::F9,
                10 => Named::F10,
                11 => Named::F11,
                _ => Named::F12,
            })
        }
        single if single.chars().count() == 1 => {
            keyboard::Key::Character(single.to_ascii_lowercase().into())
        }
        other => panic!("测试解析器未支持的键名 {other:?}"),
    };
    (mods, key)
}

// 生产视图树夹具（让用例跑用户真正看到的那棵树；见该文件头部说明）。
// 经 `pub(crate) use` 引出，各域测试文件通过 `use super::*` 直接可用。
mod view_tree;
pub(crate) use view_tree::ViewTree;

// P449（路线图 B11）：打字自动补齐括号——默认关／光标落在中间／只越过自己补的那一个／
// 整对删不碰手打的／打字不碎组／跳转历史不受牵连／非按键生产者原样
mod auto_pair;
mod bookmarks_panel;
mod chrome;
// P319：会话内剪贴板历史（记账／取用／面板预览）
mod clip_history;
// P308：正文右键菜单 + P307 连击选择的视图树接线核对
mod ctx_menu;
// B12：变更历史行边条的应用层接线（开关下发/新页继承/设置页行与控件/两向落盘）
mod change_strip;
mod editor;
mod file;
mod find;
// issue #8：启动模式（--read-only / --new-instance / --single-file）
mod launch;
// P310（A6）：查找命中 ↔ 书签联动的应用层核对
mod hits;
// P312（C11）：Alt+←/→ 跳转历史的键位通道与只读守卫
mod nav;
// P316：无默认键的命令（面板可见 + 点了要能动）
mod palette_cmds;
// P322：多行粘贴按光标行缩进对齐（默认关／目标取自哪一行／列块与多光标不动）
mod paste_indent;
// 第 239 轮：文档以中文为准 ⇒ 两份 README 的结构必须齐步
//（英文多出一节／一条功能而中文没跟，就红在这里）
mod readmes;
mod robustness;
mod session;
mod settings;
// 档5：回车补一档（默认关；这里只钉接线那几格，判据用例在 core 的 indent 里）
mod smart_indent;
// 档3：手动指定本页语法（状态栏语言位 + 面板第四模式；选它不写正文、只读页可用）
mod switch_syntax;
mod tabs;
// P313：键盘字号缩放与热键符号语法
mod zoom;
