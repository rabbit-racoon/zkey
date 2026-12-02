//! 阶段 7.5 的临时 harness：只跑「串口链路线程 ↔ Runtime」，不接钩子/热键/托盘（7.6/7.7）。
//!
//! 用法（**先关 `idf.py monitor`**，COM3 独占）：
//! ```text
//! cargo run -p pc-remote --example serial_smoke          # 默认跑 20 秒
//! cargo run -p pc-remote --example serial_smoke -- 60    # 跑 60 秒
//! ```
//!
//! 手动验收（docs/phase7.md §7.5）：
//! ① 启动 → `opened COM3 (baud 460800)`，状态 → `ConnectedIdle`；
//! ② 拔 USB → 状态回 `Disconnected`，串口线程进入退避（日志 `link down`）；
//! ③ 插回 USB → 自动重连，回到 `ConnectedIdle`（无需重启本程序）。

use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use pc_remote::runtime::{AppEvent, Host, Runtime};
use pc_remote::serial_worker::{
    self, RxStatus, SerialIo, WorkerConfig, WriteStatus,
};
use serial_protocol::Encoded;
use state_machine::{State, TrayState};

/// 把 `Runtime` 的动作打到 stdout，并把帧写进真实串口。
struct LogHost {
    io: SerialIo,
    frames: u64,
    lost_writes: u64,
}

impl Host for LogHost {
    fn write_frame(&mut self, f: &Encoded) {
        self.frames += 1;
        if let WriteStatus::Lost = self.io.write_frame(f) {
            self.lost_writes += 1;
        }
    }
    fn set_hooks(&mut self, on: bool) {
        println!("  hooks {}", if on { "on" } else { "off" });
    }
    fn update_tray(&mut self, s: TrayState) {
        println!("  tray  {s:?}");
    }
    fn heartbeat(&mut self, on: bool) {
        println!("  beat  {}", if on { "start" } else { "stop" });
    }
}

fn main() {
    let secs: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    println!("serial_smoke (phase 7.5)：跑 {secs}s，先关 idf.py monitor");

    let (tx, rx) = mpsc::sync_channel::<AppEvent>(256);
    let cfg = WorkerConfig::default();
    let (worker, rx_port) = match serial_worker::spawn_serial_worker(cfg, tx) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("起串口线程失败：{e}");
            return;
        }
    };

    let mut rt = Runtime::new();
    let mut host = LogHost {
        io: SerialIo::new(),
        frames: 0,
        lost_writes: 0,
    };
    let mut last = rt.state();

    let start = Instant::now();
    'outer: while start.elapsed() < Duration::from_secs(secs) {
        let now = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);

        // ① 串口线程移交过来的句柄（长持，绝不反复开关）
        match rx_port.try_recv() {
            Ok(h) => {
                println!("opened {} (baud {})", h.name, cfg.baud);
                host.io.install(h);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => break 'outer,
        }

        // ② 汇聚事件（本步只有链路相关的几种）
        let mut events: Vec<AppEvent> = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }

        // ③ 上行字节 → LinkEvent → AppEvent
        match host.io.poll_rx() {
            RxStatus::Idle => {}
            RxStatus::Events(evs) => {
                for e in evs {
                    print!("  rx {e:?}");
                    if let serial_com::link::LinkEvent::BleLink {
                        connected,
                        encrypted,
                    } = e
                    {
                        println!("  (BLE connected={connected} encrypted={encrypted})");
                    } else {
                        println!();
                    }
                    events.push(AppEvent::Link(e));
                }
            }
            RxStatus::Lost => {
                println!("  rx LOST → 关句柄 + 通知串口线程重连");
                host.io.drop_port();
                worker.notify_lost();
            }
        }

        // ④ 心跳：该发 PING 就发；写不出去 = 断线
        if !serial_worker::maybe_ping(&rt, &mut host.io, now) && host.io.has_port() {
            println!("  ping LOST → 关句柄 + 通知串口线程重连");
            host.io.drop_port();
            worker.notify_lost();
        }
        serial_worker::collect_heartbeat(&mut rt, now, &mut events);

        // ⑤ 交给编排内核
        for ev in events {
            println!("{ev:?}");
            let _ = rt.handle(ev, &mut host, now);
        }

        let s = rt.state();
        if s != last {
            println!("state {:?} → {:?}", last, s);
            last = s;
        }

        thread::sleep(Duration::from_millis(2));
    }

    println!(
        "结束：state={:?} frames={} lost_writes={} dropped={}",
        rt.state(),
        host.frames,
        host.lost_writes,
        host.io.dropped()
    );
    if rt.state() == State::Disconnected {
        println!("（未连上设备属正常：先确认 COM3 没被 idf.py monitor 占用）");
    }
    drop(worker); // stop + join
}
