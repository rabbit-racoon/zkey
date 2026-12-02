//! capture_to_serial —— 6.7 联合手动 harness（端到端预览版，阶段 7 编排层的前身）。
//!
//! 把 `input-hook`（键盘+鼠标）、`hotkey`（K/Q 全局热键，双保险）、`serial-com`（写 COM3）、
//! `state-machine`（状态机）、`hid-translator`（翻译）串起来：捕获态本机输入经过翻译后写入串口
//! （手机同步），K 进 Capturing、Q 回 Released。
//! 先 `--suppress false` 验转发（手机同步 + PC 也响应），再 `--suppress true` 验屏蔽（PC 不吃 + Q 可达）。
//!
//! K/Q 的两条入口：
//!
//! - 主路径：`input-hook` 的 LL 键盘钩子在钩子内识别 `Ctrl+Alt+Shift+K/Q` 并 `signal`（plan §3.4 硬要求）。
//! - 双保险：`hotkey` 的 `RegisterHotKey` 注册全局热键，在 LL 钩子因故未生效的未捕获态仍能触发 K/Q。
//!
//! 两入口共享同一 `Machine`，状态迁移幂等（Capturing 收 Capture / Released 收 Release 均 no-op），安全。
//!
//! 注意：跑之前先关 `idf.py monitor`（COM3 独占，见 phase5 附 4 / phase6 附 4）。
//!
//! 用法（Windows）：
//! ```bash
//! cargo run -p input-hook --example capture_to_serial -- --suppress false
//! cargo run -p input-hook --example capture_to_serial -- --suppress true
//! cargo run -p input-hook --example capture_to_serial -- --port COM3   # 强制端口
//! ```

use hid_translator::FrameBatch;
use hotkey::HotkeySet;
use input_hook::{install, HookOptions, HookSink};
use serial_com::link::ComLink;
use serial_com::port::SerialPortWriter;
use state_machine::{Effect, Effects, Event, Machine};
use std::sync::{Arc, Mutex};
use std::thread;

/// 多入口共享状态：键盘/鼠标钩子线程与热键线程都要访问 `Machine`（状态机）；
/// 写串口走 `ComLink` + `SerialPortWriter`。用 `Arc<Mutex<>>` 使两个入口安全共享。
struct Shared {
    machine: Machine,
    com: ComLink,
    writer: SerialPortWriter,
    /// 累计已写出的帧数（真机验收用：K/Q 之间打印总数，确认帧确实进了串口而不刷屏）。
    frame_count: usize,
}

/// 串口型 sink（供 `input-hook` 钩子线程调用）：is_capturing 回查状态机；emit_frames 逐帧写 COM3；
/// signal 喂状态机并兑现 Effects。持有 `Arc<Mutex<Shared>>` 以便与热键线程共享 `Machine`。
struct SerialSink {
    shared: Arc<Mutex<Shared>>,
}

impl HookSink for SerialSink {
    fn is_capturing(&self) -> bool {
        self.shared.lock().unwrap().machine.is_capturing()
    }

    fn emit_frames(&mut self, batch: &FrameBatch) {
        let mut g = self.shared.lock().unwrap();
        // 解构出两个不相交的可变借用：MutexGuard 的 Deref 字段借用无法自动 split，
        // 故显式解构 `&mut Shared` 拿到 `com`/`writer` 两个 disjoint 可变引用。
        let Shared {
            com,
            writer,
            frame_count,
            ..
        } = &mut *g;
        for f in batch.iter() {
            com.write_frame(writer, f);
            *frame_count += 1;
        }
    }

    fn signal(&mut self, ev: Event) {
        // 钩子线程内同步调用：machine 状态立即更新，下一键事件 is_capturing() 即反映最新态。
        let mut g = self.shared.lock().unwrap();
        let fx = g.machine.handle(ev);
        println!("[signal] {:?} -> serial frames written: {}", ev, g.frame_count);
        for e in fx.iter() {
            match e {
                // 手机端 RELEASE_ALL 帧已由钩子内 translator.reset() 产帧并经 emit_frames 写出；
                // 此处仅做日志/UI 意图，不重复动作（避免双发）。
                Effect::SendReleaseAll => println!("[effect] SendReleaseAll (frame already sent by hook)"),
                Effect::ResetTranslator => println!("[effect] ResetTranslator (already done in hook)"),
                Effect::EnableHooks => println!("[effect] EnableHooks"),
                Effect::DisableHooks => println!("[effect] DisableHooks"),
                Effect::UpdateTray(t) => println!("[effect] UpdateTray({:?})", t),
                Effect::StartHeartbeat | Effect::StopHeartbeat => { /* 阶段 7 才起心跳 */ }
            }
        }
    }
}

/// 热键入口的 Effect 兑现（与钩子入口共享同一 `Machine`，逻辑对称）。
fn log_effects(fx: &Effects) {
    for e in fx.iter() {
        match e {
            Effect::SendReleaseAll => println!("[hotkey] SendReleaseAll (NOTE: frame sent by hook if LL active)"),
            Effect::ResetTranslator => println!("[hotkey] ResetTranslator"),
            Effect::EnableHooks => println!("[hotkey] EnableHooks"),
            Effect::DisableHooks => println!("[hotkey] DisableHooks"),
            Effect::UpdateTray(t) => println!("[hotkey] UpdateTray({:?})", t),
            Effect::StartHeartbeat | Effect::StopHeartbeat => { /* 阶段 7 才起心跳 */ }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // 与 show_keyhook 同款解析：`--suppress`、`--suppress=true|false`、`--suppress true|false`。
    // 早期 `any(|a| a == "--suppress")` 的写法会把 `--suppress false` 误判为 true（真机验收暴露）。
    let mut suppress = false;
    let mut port: Option<String> = None;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        if a == "--suppress" {
            suppress = !matches!(it.next().map(|s| s.as_str()), Some("false") | Some("0"));
        } else if let Some(v) = a.strip_prefix("--suppress=") {
            suppress = !matches!(v, "false" | "0");
        } else if let Some(p) = a.strip_prefix("--port=") {
            port = Some(p.to_string());
        }
    }
    let opts = HookOptions {
        suppress,
        ..Default::default()
    };

    // 打开 COM3（先关 idf.py monitor！）。
    let sp = match port {
        Some(p) => serial_com::port::open_named(&p, 460800).expect("open_named failed"),
        None => serial_com::port::open_target(460800, Some(0x1001)).expect("open_target failed"),
    };
    println!(
        "opened {} (baud 460800). piping hooks to serial. suppress={}",
        sp.name().unwrap_or_default(),
        suppress
    );
    println!("  Ctrl+Alt+Shift+K = capture, Ctrl+Alt+Shift+Q = release, Ctrl+C to quit.");

    // ⚠️ 同 show_keyhook：串口已真实打开成功即代表 USB 已连接，需显式喂 `UsbConnected`
    // 让状态机离开 `Disconnected`（否则 `Event::Capture` 被判 no-op，K/Q 与键鼠转发全失效）。
    let mut machine = Machine::default();
    let fx = machine.handle(Event::UsbConnected);
    println!("[boot] UsbConnected -> effects: {:?}", fx);

    let shared = Arc::new(Mutex::new(Shared {
        machine,
        com: ComLink::new(),
        writer: SerialPortWriter::new(sp),
        frame_count: 0,
    }));

    let sink = Box::new(SerialSink {
        shared: Arc::clone(&shared),
    });

    // 热键双保险入口：独立线程跑消息泵（RegisterHotKey 关联调用线程的消息队列）。
    // LL 钩子内识别配置组合为主（plan §3.4），hotkey 作为「未捕获态补充」——LL 钩子失效时
    // 仍能触发。两入口共享同一 Machine，状态迁移幂等，安全。
    // A3：harness 用 A1 默认 spec（Alt+Shift+Z/Q）；生产由 config.toml 注入。
    let shared_hk = Arc::clone(&shared);
    thread::spawn(move || {
        match HotkeySet::register((
            hotkey::spec::DEFAULT_CAPTURE,
            hotkey::spec::DEFAULT_RELEASE,
        )) {
            Ok(hs) => {
                hs.run(move |ev| {
                    let mut g = shared_hk.lock().unwrap();
                    let fx = g.machine.handle(ev);
                    log_effects(&fx);
                });
            }
            Err(e) => eprintln!("[hotkey] register failed: {:?} (LL hook still handles K/Q)", e),
        }
    });

    match install(opts, sink) {
        Ok(_guard) => {
            println!("hooks installed. waiting (Ctrl+C to exit) ...");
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
