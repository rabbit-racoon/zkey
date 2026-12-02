//! show_keyhook —— 6.4 / 6.5 手动 harness（打印版）。
//!
//! 安装键盘 + 鼠标 LL 钩子，把捕获到的事件与翻译出的帧 hex 打印到终端，**不接串口**，
//! 用于验证「分类 / 翻译 / 转发 / 屏蔽」逻辑（plan 阶段 6 验收①先不屏蔽验转发）。
//!
//! 用法（Windows）：
//! ```bash
//! cargo run -p input-hook --example show_keyhook -- --suppress false   # 先不屏蔽验转发
//! cargo run -p input-hook --example show_keyhook -- --suppress true    # 再屏蔽验 PC 不吃
//! cargo run -p input-hook --example show_keyhook                       # 省略即默认 false
//! ```
//! 按 `Ctrl+Alt+Shift+K` 进入捕获，`Ctrl+Alt+Shift+Q` 释放（Q 在屏蔽中仍透传），`Ctrl+C` 退出。

use hid_translator::FrameBatch;
use input_hook::{install, HookOptions, HookSink};
use state_machine::{Event, Machine};

/// 打印型 sink：把 is_capturing / 帧 / 信号都打到终端。
struct PrintSink {
    machine: Machine,
}

impl HookSink for PrintSink {
    fn is_capturing(&self) -> bool {
        self.machine.is_capturing()
    }

    fn emit_frames(&mut self, batch: &FrameBatch) {
        for f in batch.iter() {
            let hex: Vec<String> = f.as_slice().iter().map(|b| format!("{:02X}", b)).collect();
            println!("[frame] {}", hex.join(" "));
        }
    }

    fn signal(&mut self, ev: Event) {
        let fx = self.machine.handle(ev);
        println!("[signal] {:?} -> effects: {:?}", ev, fx);
    }
}

/// 解析 `--suppress` 开关，支持三种写法：
/// `--suppress`（裸，等价 true）、`--suppress=true|false`、`--suppress true|false`；缺省为 false。
///
/// 早期的实现写成 `args.any(|a| a == "--suppress")`，会把文档教的 `--suppress false`
/// 误判为 true（真机验收暴露），故这里显式解析取值。
fn parse_suppress() -> bool {
    let args: Vec<String> = std::env::args().collect();
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        if a == "--suppress" {
            return !matches!(it.next().map(|s| s.as_str()), Some("false") | Some("0"));
        }
        if let Some(v) = a.strip_prefix("--suppress=") {
            return !matches!(v, "false" | "0");
        }
    }
    false
}

fn main() {
    let suppress = parse_suppress();
    let opts = HookOptions {
        suppress,
        ..Default::default()
    };

    println!(
        "installing keyboard+mouse LL hooks (suppress={}) ...",
        suppress
    );
    println!("  Ctrl+Alt+Shift+K = capture (start controlling phone)");
    println!("  Ctrl+Alt+Shift+Q = release (Q still passes to PC, plan §3.4)");
    println!("  Ctrl+C to quit.");

    // ⚠️ 真机验收暴露：`Machine::default()` 起始为 `Disconnected`，而 `Event::Capture`
    // 在 `Disconnected` 下是 no-op（state-machine 语义「无 USB 不能捕获」），结果是按 K 无效、
    // `is_capturing()` 恒 false、键鼠一个帧都不产。harness 不做真实 USB 检测（那是阶段 7
    // 编排层的职责），故显式喂一次 `UsbConnected` 使状态机进入 `ConnectedIdle`。
    let mut machine = Machine::default();
    let fx = machine.handle(Event::UsbConnected);
    println!("[boot] UsbConnected -> effects: {:?}", fx);

    let sink = Box::new(PrintSink { machine });

    match install(opts, sink) {
        Ok(_guard) => {
            println!("hooks installed. waiting (Ctrl+C to exit) ...");
            // 主线程空转；钩子线程在后台跑消息泵。_guard 保活钩子，Drop 才卸载。
            loop {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
        Err(e) => {
            eprintln!("install failed: {:?}", e);
            std::process::exit(1);
        }
    }
}
