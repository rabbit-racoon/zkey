//! 打印 `hid-translator` 典型序列产出的帧 hex（**翻译层的单一事实输出口**）
//!
//! 用法：
//!   cargo run -p hid-translator --example dump_translation
//!
//! 用途：把输出直接粘进 `firmware/send_frame.py --hex "..."` 做设备侧验证（阶段 4.9 真机交叉），
//! 保证「发给固件的字节」与「`serial-protocol` / 单测里验证过的字节」是同一份。
//!
//! 覆盖：Ctrl+C 四帧、`Move(1000,0)` 拆帧 8 段、`Move(300,-200)` 3 段、滚轮 `+1/-1`、
//! 左键 down/up、`reset()` 的 RELEASE_ALL、媒体键（开/关两种配置）。

use hid_translator::{
    vk::{VK_A, VK_C, VK_LCONTROL, VK_MEDIA_PLAY_PAUSE, VK_VOLUME_UP},
    Config, FrameBatch, InputEvent, KeyEvent, MouseButton, MouseEvent, Translator,
};

fn main() {
    let mut rows: Vec<(String, Vec<String>)> = Vec::new();

    // ---------- 键盘：Ctrl+C 组合键（契约决策 5：C 帧 mod=0x00）----------
    let mut t = Translator::new(Config::default());
    let mut ctrl_c = Vec::new();
    ctrl_c.extend(to_vec(t.translate(InputEvent::Key(KeyEvent::Down {
        vk: VK_LCONTROL,
        extended: false,
    }))));
    ctrl_c.extend(to_vec(t.translate(InputEvent::Key(KeyEvent::Down {
        vk: VK_C,
        extended: false,
    }))));
    ctrl_c.extend(to_vec(t.translate(InputEvent::Key(KeyEvent::Up {
        vk: VK_C,
        extended: false,
    }))));
    ctrl_c.extend(to_vec(t.translate(InputEvent::Key(KeyEvent::Up {
        vk: VK_LCONTROL,
        extended: false,
    }))));
    rows.push(("Ctrl+C (4 frames)".into(), hexes(&ctrl_c)));

    // ---------- 鼠标：大位移拆帧（PC 端拆，非固件钳位）----------
    let mut t = Translator::new(Config::default());
    let mv1000 = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 1000, dy: 0 }));
    rows.push(("Move(1000,0) -> 8 segments".into(), hexes(&to_vec(mv1000))));

    let mut t = Translator::new(Config::default());
    let mv300 = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 300, dy: -200 }));
    rows.push(("Move(300,-200) -> 3 segments".into(), hexes(&to_vec(mv300))));

    // ---------- 鼠标：滚轮（±120 / notch）----------
    let mut t = Translator::new(Config::default());
    let w_up = t.translate(InputEvent::Mouse(MouseEvent::Wheel { delta: 120 }));
    rows.push(("Wheel +1".into(), hexes(&to_vec(w_up))));
    let w_dn = t.translate(InputEvent::Mouse(MouseEvent::Wheel { delta: -120 }));
    rows.push(("Wheel -1".into(), hexes(&to_vec(w_dn))));

    // ---------- 鼠标：左键 down/up ----------
    let mut t = Translator::new(Config::default());
    let lb_down = t.translate(InputEvent::Mouse(MouseEvent::Button {
        button: MouseButton::Left,
        down: true,
    }));
    let lb_up = t.translate(InputEvent::Mouse(MouseEvent::Button {
        button: MouseButton::Left,
        down: false,
    }));
    let mut lb = Vec::new();
    lb.extend(to_vec(lb_down));
    lb.extend(to_vec(lb_up));
    rows.push(("Left button down/up".into(), hexes(&lb)));

    // ---------- reset()：RELEASE_ALL ----------
    let mut t = Translator::new(Config::default());
    // 先按住几个键，再 reset 验证 RELEASE_ALL 产出
    t.translate(InputEvent::Key(KeyEvent::Down {
        vk: VK_LCONTROL,
        extended: false,
    }));
    t.translate(InputEvent::Key(KeyEvent::Down {
        vk: VK_A,
        extended: false,
    }));
    let r = t.reset();
    rows.push(("reset() -> RELEASE_ALL".into(), hexes(&to_vec(r))));

    // ---------- 媒体键：默认关闭（不产帧）vs 启用（产 CONSUMER）----------
    let mut t_off = Translator::new(Config::default()); // enable_consumer=false
    let media_off = t_off.translate(InputEvent::Key(KeyEvent::Down {
        vk: VK_VOLUME_UP,
        extended: false,
    }));
    rows.push((
        "Media VolUp (consumer OFF)".into(),
        if media_off.is_empty() {
            vec!["<no frame; dropped_consumer=1>".into()]
        } else {
            hexes(&to_vec(media_off))
        },
    ));

    let mut t_on = Translator::new(Config {
        enable_consumer: true,
        ..Config::default()
    });
    let media_on = t_on.translate(InputEvent::Key(KeyEvent::Down {
        vk: VK_MEDIA_PLAY_PAUSE,
        extended: false,
    }));
    rows.push(("Media Play/Pause (consumer ON)".into(), hexes(&to_vec(media_on))));

    // ---------- 输出 ----------
    println!("hid-translator translation frames (frame = AA|CMD|LEN|PAYLOAD|CHK)");
    println!("------------------------------------------------------------------------------");
    for (name, hx) in &rows {
        println!("{:36} {}", name, hx.join("  "));
    }
    println!("------------------------------------------------------------------------------");
    println!(
        "total scenarios: {}   total frames: {}",
        rows.len(),
        rows.iter().map(|(_, v)| v.len()).sum::<usize>()
    );
}

fn to_vec(batch: FrameBatch) -> Vec<hid_translator::Encoded> {
    batch.iter().cloned().collect()
}

fn hexes(frames: &[hid_translator::Encoded]) -> Vec<String> {
    frames.iter().map(|e| e.as_hex()).collect()
}
