//! 手动 harness：注册默认 Alt+Shift+Z（Capture）/ Alt+Shift+Q（Release），
//! 收到热键即在终端打印对应事件。用于验证 6.3 的 `RegisterHotKey` + 消息泵链路。
//!
//! 用法（Windows）：
//! ```bash
//! cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
//! cargo run -p hotkey --example show_hotkeys
//! # 在任意窗口按 Alt+Shift+Z → 打印 ">>> Capture"
//! # 按 Alt+Shift+Q → 打印 ">>> Release"
//! # 退出：Ctrl+C
//! ```
//! 注意：需先确保没有其他程序占用该组合键；若注册失败会打印明确错误而非静默。
//! A3 起注册走 `spec::DEFAULT_*`（单一事实来源），不再写死历史 Ctrl+Alt+Shift+K/Q。

fn main() {
    #[cfg(windows)]
    run();
    #[cfg(not(windows))]
    {
        eprintln!("show_hotkeys 需要 Windows（依赖 RegisterHotKey）。");
    }
}

#[cfg(windows)]
fn run() {
    use hotkey::{spec, HotkeySet};
    use state_machine::Event;

    println!(
        "注册全局热键：{}（Capture）/ {}（Release）",
        spec::DEFAULT_CAPTURE, spec::DEFAULT_RELEASE
    );
    println!("在任意窗口按下组合键即可触发；按 Ctrl+C 退出。");

    let set = match HotkeySet::register((spec::DEFAULT_CAPTURE, spec::DEFAULT_RELEASE)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("注册热键失败：{:?}", e);
            return;
        }
    };
    println!("已注册。等待热键...");

    // 消息泵阻塞运行；每条热键经 id_to_event 映射后回调打印。
    set.run(|ev: Event| match ev {
        Event::Capture => println!(">>> Capture"),
        Event::Release => println!(">>> Release"),
        other => println!(">>> 其他事件：{:?}", other),
    });
}
