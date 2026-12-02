//! 手动测试 harness（阶段 7.3）：真实建托盘 + 非阻塞泵 + 打印托盘动作。
//!
//! **必须在真实 Windows 桌面会话里跑**（无头/CI 建不出系统托盘）。
//!
//! ```text
//! cargo run -p tray --example show_tray
//! ```
//!
//! 验收清单（docs/phase7.md §7.3）：
//! ① 屏幕右下角出现图标（可能被折叠进「隐藏的图标」三角，需展开）
//! ② 右键 → 出现「接管手机 / 释放控制 / 状态(灰) / 退出」四项
//! ③ 点击各项 → 终端打印 `>>> Capture` / `>>> Release` / `>>> Quit`
//! ④ tooltip 随状态轮转变化（每 2 秒切一态，循环四态）
//! ⑤ 点「退出」→ 进程干净结束、图标消失
//!
//! ⚠️ 跑之前确认没有其它实例占用托盘（重复运行会有多个同名图标）。

use std::time::{Duration, Instant};

use tray::{
    state_tooltip, Tray, TrayAction, TrayState, TRAY_ICON_H, TRAY_ICON_RGBA, TRAY_ICON_W,
};

/// 演示用的状态轮转顺序（覆盖 plan §5.2 的四态）。
const DEMO_STATES: [TrayState; 4] = [
    TrayState::Disconnected,
    TrayState::ConnectedIdle,
    TrayState::Capturing,
    TrayState::Released,
];

/// 每态停留时长（秒）。
const STATE_PERIOD_SECS: u64 = 2;

fn main() {
    // 托盘必须在**有事件循环的线程**创建——本 harness 就是主线程，符合要求。
    let mut tray = match Tray::new() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("创建托盘失败：{e:?}");
            std::process::exit(1);
        }
    };
    println!("托盘已创建：右下角（或「隐藏的图标」三角）");
    println!(
        "图标来源：编译期内嵌 {}x{} RGBA（{} B），运行时零外部资源",
        TRAY_ICON_W,
        TRAY_ICON_H,
        TRAY_ICON_RGBA.len()
    );
    println!("右键菜单：接管手机 / 释放控制 / 状态(灰) / 退出");
    println!("每 {} 秒轮转一次状态，Ctrl-C 或菜单「退出」结束\n", STATE_PERIOD_SECS);

    let start = Instant::now();
    let mut idx: usize = 0;
    println!("state -> {:?} | {}", DEMO_STATES[0], state_tooltip(DEMO_STATES[0]));

    loop {
        // ① 非阻塞泵（tray-icon 要求） ② 排空动作 ③ 定时轮转状态 ④ 让出 CPU
        tray.pump_once();

        for a in tray.poll_actions() {
            println!(">>> {a:?}");
            if a == TrayAction::Quit {
                println!("收到 Quit，退出（Drop 会隐藏并释放图标）");
                return;
            }
            // Capture/Release 在本 harness 里只打印——真实状态迁移由阶段 7.4 的
            // `pc-remote` Runtime 用 state-machine 兑现。
        }

        let elapsed = start.elapsed().as_secs();
        let want = (elapsed / STATE_PERIOD_SECS) as usize % DEMO_STATES.len();
        if want != idx {
            idx = want;
            let s = DEMO_STATES[idx];
            tray.set_state(s);
            println!("state -> {s:?} | {}", state_tooltip(s));
        }

        std::thread::sleep(Duration::from_millis(20));
    }
}
