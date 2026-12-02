# 阶段 6：输入钩子与全局热键（`input-hook` + `hotkey`）· 单步分解（phase6）

> 来源：`docs/plan.md` 第 6 节「阶段 6：输入钩子与全局热键」+ §3.4（退出组合键必须在屏蔽中可达）+ §3.5（Win 键不转发）+ §5.1（crate 划分）/ §5.3（测试策略），并落实 `docs/phase5.md` 附 3「阶段 6 衔接」的两条要求。
> 版本：v1.0　|　日期：2026-10-26
> 说明：把「阶段 6」拆解为 **8 个可独立验证的单步**。每步给出目标、具体操作、验收命令、前置依赖、风险与状态，便于逐条执行、逐条打勾。
> 前置：阶段 3（设备侧闭环）、阶段 4（`hid-translator`/`state-machine` 纯逻辑 crate 全绿）、阶段 5（`serial-com` 物理链路 + 心跳 + 重连全绿，提供 `ComLink::write_frame` + `FrameSink` 写出通道）全部完成。本阶段在阶段 5 的「字节落 COM3」之上，补上「**PC 本机输入捕获 → 翻译 → 写串口**」这一整段链路，并把「屏蔽 PC 自身输入」与「Q 在屏蔽中可达」两条高风险验收真正落地。

---

## 6.0 总览

阶段 6 是**两个 Windows 绑定 crate**（`input-hook`、`hotkey`）。它们的职责是「**PC 本机输入捕获层**」——把 Windows 低层钩子（`WH_KEYBOARD_LL`/`WH_MOUSE_LL`）与全局热键（`RegisterHotKey`）捕获到的键鼠事件，经 `hid-translator` 翻译成 `FrameBatch`，再经阶段 5 的 `serial-com` 写出通道落到 COM3；并按 plan §3.4 在**钩子内部**识别 `Ctrl+Alt+Shift+Q` 释放组合（屏蔽中仍可达），按 plan §3.5 默认不转发 Win 键。

本阶段**无法像阶段 4/5 那样全量 `cargo test`**——`SetWindowsHookEx` / `RegisterHotKey` 必须在真实 Windows 桌面会话里跑（无头/CI 环境装不上全局钩子）。但延续阶段 4/5「**能纯逻辑就纯逻辑**」的哲学，把「组合键识别 + 钩子动作决策 + VK/扩展位提取」抽成**与 OS 无关的纯函数**（`classify` 模块），这部分可在任何平台 `cargo test`；只有「真正装钩子 / 注册热键 / 起消息泵」那层才碰 `windows` crate，留作手动 harness。

**五条核心设计决策（先理解再动手）**：

1. **`input-hook` 依赖 `hid-translator`（纯）+ `state-machine`（纯）**；`hotkey` 依赖 `state-machine`（纯）。二者**都不依赖 `serial-com`**——写出帧的「落 COM3」动作由 harness / 阶段 7 编排层注入（通过 `HookSink` / 回调），保持 plan §5.1「Windows 绑定 crate 只依赖纯逻辑 crate、彼此不互相依赖」的方向无环。
2. **钩子只「捕获 + 分类 + 翻译 + 发信号」，不持有 `Machine`**：当前是否处于 `Capturing` 由上层通过 `HookSink::is_capturing()` 实时回查；识别到 `K`/`Q` 组合只发 `state_machine::Event::Capture`/`Release` 信号，**状态迁移仍归 `state-machine`**（阶段 7 把信号喂 `Machine::handle`）。这符合 state-machine 契约「机器只产 `Effect` 意图、不执行」的分工。
3. **屏蔽语义 = 钩子 proc 返回 `1`**：`Capturing` 且非释放组合 → 翻译并 `emit_frames` 后返回 `1`（PC 不吃、只控手机）；非 `Capturing` → 返回 `0`（PC 正常响应）。`Q` 释放组合 → 返回 `0` 并 `signal(Release)`（让 Q 自身透传到 PC，避免卡键）。
4. **先不屏蔽验转发、再屏蔽**：`HookOptions { suppress: bool }` 开关——验收第一步 `suppress=false`（捕获态也返回 `0`），确认「手机同步 + PC 也响应」即转发正确；第二步 `suppress=true` 才真正屏蔽。这直接对应 plan 阶段 6 的两条验收。
5. **LL 钩子必须跑在「带消息泵的独立线程」**：plan §7 红线「LL 钩子必须运行在独立线程且不阻塞消息泵」。装钩子的线程必须有 `GetMessage` 循环，否则钩子回调永不触发。本阶段 harness 用后台线程装钩 + 消息泵；跨线程共享状态用 `Arc<Mutex<>>` 谨慎处理。

> ⚠️ **与阶段 5 的衔接（来自 phase5 附 3）**：阶段 5 的 `ComLink::write_frame` + `SerialPortWriter` 是本阶段「把 `FrameBatch` 逐帧写串口」的**底层通道**。阶段 6 产出的 `Encoded` 最终经这里落到 COM3——harness 在 `HookSink::emit_frames` 实现里逐个 `com_link.write_frame(&mut writer, frame)`。

| 单步 | 一句话目标 | 关键验收 | 技术栈 |
| --- | --- | --- | --- |
| 6.1 | 引入 `windows` 依赖 + 拆模块 + 删占位测试 | `cargo build -p input-hook -p hotkey` 通过；`cargo tree` 仅含纯逻辑 crate + windows | Rust + windows |
| 6.2 | 纯逻辑：组合键识别 + 钩子动作决策 `classify` | `is_capture_combo`/`is_release_combo`/`decide_keyboard_action`/`decide_mouse_action` 跨平台单测全绿 | Rust 纯逻辑 |
| 6.3 | `hotkey`：RegisterHotKey 注册 K/Q + 纯映射 id→Event + harness | 手动按 K/Q 打印 `Capture`/`Release` 信号 | Windows 绑定 |
| 6.4 | `input-hook`：LL 键盘钩子 + 钩子内识别 Q 释放 + 经 `HookSink` 转发/屏蔽 + harness | 捕获态打字 → 翻译出帧并打印；Q 组合触发 Release 信号 | Windows 绑定 |
| 6.5 | `input-hook`：LL 鼠标钩子 + 经 `hid-translator` 产帧 + 鼠标 harness | 捕获态移动/点击/滚轮 → 翻译出 `MOUSE_*` 帧 | Windows 绑定 |
| 6.6 | 屏蔽模式：返回 1 抑制 PC 输入 + Q 在屏蔽中可达（验收·屏蔽版） | `suppress=true` 时 PC 自身不吃输入；Q 仍触发释放 | Windows 绑定 |
| 6.7 | 联合 harness：键盘+鼠标+热键 端到端手动验收（先不屏蔽验转发，再屏蔽） | 手机同步 + PC 响应（不屏蔽）；PC 不吃（屏蔽） | 全链路 |
| 6.8 | 全量 `cargo build`/`clippy` + 依赖方向复核 + 阶段判定 | workspace 编译通过；无意外依赖环；零 clippy 警告 | 全链路 |

> 验收汇总：本阶段全部完成 ⟺ plan 验收汇总表阶段 6 标准满足——**PC 输入转发到手机（先不屏蔽，后屏蔽）；`Q` 屏蔽中可达**。
>
> **当前进度**：6.1 ✅（2026-10-26：锁 `windows 0.58`、拆模块、删占位测试，`cargo test` 全绿 + `cargo tree` 依赖方向复核通过）；6.2 ✅（2026-10-26：classify 纯逻辑补全，24 单测全绿、零代码级 warning）；6.3 ✅（2026-10-26：RegisterHotKey K/Q + 消息泵 HotkeySet + 手动 harness 编译，3 纯测试全绿、零代码级 warning、无 serial-com 依赖）；6.4 ✅（2026-10-27：LL 键盘钩子 + 钩子内识别 Q 释放 + HookSink 转发/屏蔽，库与 examples 编译通过、24 单测全绿、clippy 零代码级 warning）；6.5 ✅（2026-10-27 独立执行：LL 鼠标钩子 `mouse_proc` + 经 `hid-translator` 产帧 + X1/X2 透传 + 相对位移/滚轮，库与 examples 编译通过、24 单测全绿、clippy 零代码级 warning）；6.6 ✅（2026-10-27 独立执行：`HookOptions.suppress` 屏蔽开关 + `keyboard_proc`/`mouse_proc` 中 `capturing && opts.suppress → LRESULT(1)`、`SignalRelease → 透传(return 0)` 均已在 `src/hook.rs` 落地，`cargo build`/`test`/`clippy` 复验通过，`show_keyhook --suppress true/false` 两条验收路径就绪）；6.7 ✅（2026-10-27 独立执行：补全 `hotkey::HotkeySet` 双保险接线，与 LL 钩子共享 `Arc<Mutex<Machine>>`，`cargo build`/`test`/`clippy` 复验通过）；6.8 ✅（2026-10-27 收口：全量 `build`/`clippy`/`tree`/测试复核通过）。**阶段 6 全部 8 步完成 ✅**。

---

## 6.1 引入 `windows` 依赖 + 拆模块 + 删占位测试

- **目标**：把 `input-hook` / `hotkey` 从占位骨架变成有真实 Windows 依赖与清晰模块划分的空实现，为后续各步铺路。先定依赖与结构，再逐一填肉。
- **依赖方向（务必遵守）**：
  ```
  serial-protocol        （零依赖，协议单一事实来源）
        ▲           ▲
        │           │
  hid-translator   state-machine        ← 纯逻辑 crate（阶段 4 已绿）
        ▲           ▲
        │           │
  input-hook ──────┘   hotkey ───────────┐   ← 本阶段两个 Windows 绑定 crate
        │                                │     各自只依赖纯逻辑 crate，互不依赖
        └──────────┬─────────────────────┘
                   ▼
              serial-com（阶段 5，写入通道；本阶段 harness 注入，不直接依赖）
                   ▲
                   │ 阶段 7 pc-remote 把以上 + tray 串成消息循环
  ```
  - `input-hook` 在 `[dependencies]` 加 `hid-translator = { workspace = true }`、`state-machine = { path = "../state-machine" }`、`windows`（见下）。**不引 `serial-com`**——写出经 `HookSink` 回调交给上层。
  - `hotkey` 加 `state-machine = { path = "../state-machine" }`、`windows`。同样不引 `serial-com`。
- **操作**：
  1. 在 `pc-app/Cargo.toml` 的 `[workspace.dependencies]` 下**锁定版本**（plan §7 强调锁版本）：
     ```toml
     # 阶段 6 统一锁版本（以 crates.io 当时最新稳定为准，锁定后升版需回归 6.4/6.5）
     windows = "0.58"
     ```
     ⚠️ `windows` crate 版本迭代快、feature 阈值变化大；首次锁定后**不要频繁升主版本**，升版务必回归 6.3/6.4/6.5。
  2. `input-hook/Cargo.toml`：
     ```toml
     [dependencies]
     hid-translator = { workspace = true }
     state-machine  = { path = "../state-machine" }
     windows        = { workspace = true, features = [
       "Win32_Foundation",
       "Win32_UI_Input_KeyboardAndMouse",
       "Win32_UI_WindowsAndMessaging",
     ] }
     ```
  3. `hotkey/Cargo.toml`：
     ```toml
     [dependencies]
     state-machine = { path = "../state-machine" }
     windows       = { workspace = true, features = [
       "Win32_Foundation",
       "Win32_UI_Input_KeyboardAndMouse",
     ] }
     ```
  4. `input-hook` 模块骨架（先空实现 / 桩，本步只保证编译）：
     - `src/classify.rs` —— **纯逻辑**（OS 无关）：组合键识别 + 钩子动作决策（6.2）
     - `src/hook.rs` —— **Windows 绑定**：`SetWindowsHookEx`(LL) + 回调 + `HookSink` + 消息泵线程（6.4/6.5/6.6）
     - `src/lib.rs` —— `//!` 契约 + re-export + `Error` 类型 + `HookOptions`/`HookSink`/`Signal` 定义
  5. `hotkey` 模块骨架：
     - `src/lib.rs` —— `register()` / `run_loop()`（6.3）+ 纯 `id_to_event` 映射 + `Error`
  6. 删除两 crate 的占位测试 `skeleton_compiles`（与阶段 4/5 同款处理，避免污染用例计数）。
- **单元测试清单（本步 ≥ 2）**：`cargo build -p input-hook -p hotkey` 通过即默认 0 失败；加 1 个 `lib` 层契约测试（模块可被引用、`Error` 可 `Debug+PartialEq`）、1 个 `classify` 的不变量测试（纯逻辑，OS 无关，可直接跑）。
- **验收**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo build -p input-hook -p hotkey
  cargo tree -p input-hook          # 应含 hid-translator / state-machine / windows，无 serial-com
  cargo tree -p hotkey              # 应含 state-machine / windows，无 serial-com / input-hook
  ```
- **前置**：阶段 4、5 完成（依赖的纯 crate 与写入通道已就绪）。
- **风险**：
  - ⚠️ **`windows` crate 是 Windows 专属**：本步只在 Windows 上 `cargo build` 这两个 crate；CI 若跑 Linux 需 `#[cfg(windows)]` 隔离 hook 实现，仅保留 `classify` 纯逻辑编译（见 6.2 红线）。本工作区是 Windows，直接编即可。
  - `windows` crate 编译较慢且首次拉取大；首次 `cargo build` 耐心等，不要中途删 `Cargo.lock` 条目。
  - 不要为图省事把 `serial-com` 加进 `input-hook` 依赖——会破坏「Windows 绑定 crate 只依赖纯逻辑」的方向（phase5 附 2 红线 4）。
- **状态**：✅ 已完成（2026-10-26：build/test/tree 全绿，依赖方向复核通过）。

---

## 6.2 纯逻辑：组合键识别与钩子动作决策 `classify`（可跨平台单测）

- **目标**：把「`Ctrl+Alt+Shift+K/Q` 组合识别」与「钩子该 Forward / Block / Signal 哪个」抽成**纯函数**，不依赖真实钩子即可穷举断言。这是本阶段在 CI 上唯一能自动测的部分，也是「Q 在屏蔽中可达」「K 进捕获」两条验收的逻辑根基。
- **操作**（`src/classify.rs`，**不引用任何 `windows` 类型**，只用 `hid_translator` 的 `KeyEvent`/`vk` 与 `state_machine::Event`）：
  ```rust
  use hid_translator::{KeyEvent, vk};
  use state_machine::Event;

  /// 修饰键位掩码（本地视图，与 hid-translator 的 mods 语义一致）
  pub const MOD_LCTRL: u8 = 0x01;
  pub const MOD_LALT:  u8 = 0x02;
  pub const MOD_LSHIFT:u8 = 0x04;
  pub const MOD_RCTRL: u8 = 0x08;
  pub const MOD_RALT:  u8 = 0x10;
  pub const MOD_RSHIFT:u8 = 0x20;

  #[inline] pub fn any_ctrl(m: u8)   -> bool { m & (MOD_LCTRL | MOD_RCTRL) != 0 }
  #[inline] pub fn any_alt(m: u8)    -> bool { m & (MOD_LALT  | MOD_RALT)  != 0 }
  #[inline] pub fn any_shift(m: u8)  -> bool { m & (MOD_LSHIFT| MOD_RSHIFT)!= 0 }

  /// Ctrl+Alt+Shift+K（进入捕获）。K 的 vk = 0x4B。
  pub fn is_capture_combo(vk: u16, mods: u8) -> bool {
      vk == vk::VK_K && any_ctrl(mods) && any_alt(mods) && any_shift(mods)
  }
  /// Ctrl+Alt+Shift+Q（释放，plan §3.4：屏蔽中仍可达）。Q 的 vk = 0x51。
  pub fn is_release_combo(vk: u16, mods: u8) -> bool {
      vk == vk::VK_Q && any_ctrl(mods) && any_alt(mods) && any_shift(mods)
  }

  /// 钩子对一个键盘事件应做的动作（纯决策，capturing 由上层实时回查）。
  pub enum KeyAction {
      PassThrough,        // 返回 0，不翻译（PC 正常用）
      Block,              // 翻译并 emit_frames，返回 1（屏蔽 PC，只控手机）
      SignalCapture,      // 返回 0 + signal(Event::Capture)
      SignalRelease,      // 返回 0 + signal(Event::Release)（Q 透传到 PC）
  }

  pub fn decide_keyboard_action(vk: u16, mods: u8, capturing: bool) -> KeyAction {
      if capturing {
          if is_release_combo(vk, mods) { KeyAction::SignalRelease }
          else { KeyAction::Block }              // 普通键/修饰键：屏蔽并转发手机
      } else {
          if is_capture_combo(vk, mods) { KeyAction::SignalCapture }
          else { KeyAction::PassThrough }
      }
  }

  /// 鼠标事件动作（无组合键概念）：捕获态屏蔽并转发，否则透传。
  pub enum MouseAction { PassThrough, Block }
  pub fn decide_mouse_action(capturing: bool) -> MouseAction {
      if capturing { MouseAction::Block } else { MouseAction::PassThrough }
  }

  /// 从 LL 钩子事件的 vk + 扩展位（KF_EXTENDED=0x01）构造与 hid-translator 对齐的 KeyEvent。
  /// 纯函数：extended 只影响 RCtrl/RAlt/NumpadEnter 等扩展键映射，不改变 vk。
  pub fn to_key_event(vk: u32, extended: bool) -> KeyEvent {
      // 注意：vk 来自 KBDLLHOOKSTRUCT.vkCode（已是 Windows 虚拟键码 u16 范围）
      let v = vk as u16;
      // down/up 由调用方按 WM_KEYDOWN/WM_KEYUP 选择分支；此处只给 (vk, extended)
      // 见 6.4 回调：down -> KeyEvent::Down { vk: v, extended }, up 同理。
      // 为让本纯函数可独立测，这里返回 Down 形态，调用方 wrap 成 Up：
      KeyEvent::Down { vk: v, extended }
  }
  ```
  ⚠️ **`to_key_event` 仅为提取器**：真正的 down/up 由 6.4 回调按 `wparam`（`WM_KEYDOWN`=0x100 / `WM_KEYUP`=0x101）决定 `KeyEvent::Down`/`Up`，`extended` 取 `flags & 0x01`。这里把「vk+extended → KeyEvent」抽出来便于单测扩展位判断（如 RAlt 的 extended 位）。
- **单元测试清单（目标 ≥ 12，跨平台可跑）**：

  | 类别 | 用例 |
  | --- | --- |
  | 捕获组合 | `is_capture_combo(VK_K, LCTRL\|LALT\|LSHIFT)` → `true`；缺 Shift → `false` |
  | 混合修饰 | 用 RCTRL/RALT 也认（任一 ctrl+alt+shift+K）→ `true` |
  | 释放组合 | `is_release_combo(VK_Q, LCTRL\|LALT\|LSHIFT)` → `true`；VK_K → `false` |
  | 非组合 | 单独 A 键 + 任意 mods → 两 combo 均 `false` |
  | 决策·捕获中普通键 | `decide(K_A, 0, capturing=true)` → `Block` |
  | 决策·捕获中释放 | `decide(VK_Q, all, capturing=true)` → `SignalRelease` |
  | 决策·捕获中捕获键 | `decide(VK_K, all, capturing=true)` → `Block`（幂等，不重复 Capture） |
  | 决策·未捕获普通键 | `decide(K_A, 0, capturing=false)` → `PassThrough` |
  | 决策·未捕获捕获键 | `decide(VK_K, all, capturing=false)` → `SignalCapture` |
  | 决策·未捕获释放键 | `decide(VK_Q, all, capturing=false)` → `PassThrough`（未捕获时 Q 是普通键） |
  | 鼠标决策 | `decide_mouse_action(true)` → `Block`；`(false)` → `PassThrough` |
  | 扩展位 | `to_key_event(VK_RMENU=0xA5, true)` → `Down{vk:0xA5, extended:true}`（RAlt 扩展位） |

- **验收**：`cargo test -p input-hook classify` 全绿（纯逻辑，Linux/macOS 也能跑）。
- **前置**：6.1。
- **风险**：
  - ⚠️ **`classify` 不得引入 `windows` 直接类型**（红线）：只用 `u16`/`u8` 数字与 `hid_translator`/`state_machine` 的纯枚举。`KBDLLHOOKSTRUCT` 的具体字段只在 6.4 的 `hook.rs`（`#[cfg(windows)]`）里读。这样 CI 即使无 Windows 也能测决策逻辑。
  - `VK_K`/`VK_Q` 用 `hid_translator::vk` 常量（已自带，见 `keys.rs`），**不要**自己硬编码 `0x4B`/`0x51` 散落多处——与阶段 4 映射表单一事实来源对齐。
  - 组合键的修饰判定用「任一 ctrl/alt/shift」宽松匹配，避免左右修饰键互换导致识别失败（用户体验更稳）。
- **状态**：✅ 已完成（2026-10-26：classify 纯逻辑补全，`is_capture_combo`/`is_release_combo`/`KeyAction`/`decide_keyboard_action`/`MouseAction`/`decide_mouse_action`/`to_key_event` 全部实现；24 个单测全绿含 17 个 6.2 决策用例，`cargo build` 零代码级 warning，`classify` 不引 windows 红线守住）。

---

## 6.3 `hotkey`：RegisterHotKey 注册 K/Q + 纯映射 + 手动 harness

- **目标**：用 `RegisterHotKey` 注册 `Ctrl+Alt+Shift+K`（进入捕获）与 `Ctrl+Alt+Shift+Q`（释放），在消息泵里把 `WM_HOTKEY` 的 id 映射成 `Event::Capture`/`Release` 交给回调。Q 在屏蔽中仍可达的**主手段是 6.4 钩子内识别**，但 `hotkey` 作为「未捕获态下的常规入口」也注册 Q，保证双保险（plan §3.4 要求）。
- **操作**（`src/lib.rs`）：
  1. **纯映射**（可单测）：
     ```rust
     use state_machine::Event;
     pub const HOTKEY_ID_CAPTURE: i32 = 1;
     pub const HOTKEY_ID_RELEASE: i32 = 2;
     /// 纯函数：热键 id → 状态机事件（未知 id 返回 None）。
     pub fn id_to_event(id: i32) -> Option<Event> {
         match id {
             HOTKEY_ID_CAPTURE => Some(Event::Capture),
             HOTKEY_ID_RELEASE => Some(Event::Release),
             _ => None,
         }
     }
     ```
  2. **Windows 注册**（`#[cfg(windows)]`）：
     ```rust
     use windows::Win32::UI::Input::KeyboardAndMouse::{
         RegisterHotKey, UnregisterHotKey, MOD_CONTROL, MOD_ALT, MOD_SHIFT, MOD_NOREPEAT,
         VK_K, VK_Q,
     };
     use windows::Win32::UI::WindowsAndMessaging::{MSG, GetMessageW, TranslateMessage, DispatchMessageW};
     use windows::Win32::Foundation::{HWND, WPARAM, LPARAM, LRESULT};

     pub struct HotkeySet { ids: Vec<i32> }
     impl HotkeySet {
         /// 注册 K/Q 两个全局热键（MOD_NOREPEAT 防连发）。失败返回 Error。
         pub fn register() -> Result<Self, Error> {
             unsafe {
                 RegisterHotKey(None, HOTKEY_ID_CAPTURE,
                     MOD_CONTROL|MOD_ALT|MOD_SHIFT|MOD_NOREPEAT, VK_K)?;
                 RegisterHotKey(None, HOTKEY_ID_RELEASE,
                     MOD_CONTROL|MOD_ALT|MOD_SHIFT|MOD_NOREPEAT, VK_Q)?;
             }
             Ok(HotkeySet { ids: vec![HOTKEY_ID_CAPTURE, HOTKEY_ID_RELEASE] })
         }
         /// 进入消息泵，收到 WM_HOTKEY 经 id_to_event 回调 signal。
         pub fn run<F: FnMut(Event)>(self, mut on_event: F) -> ! {
             unsafe {
                 let mut msg = MSG::default();
                 while GetMessageW(&mut msg, HWND(0), 0, 0).into() {
                     if msg.message.0 == 0x0312 { // WM_HOTKEY
                         if let Some(ev) = id_to_event(msg.wParam.0 as i32) { on_event(ev); }
                     }
                     TranslateMessage(&msg);
                     DispatchMessageW(&msg);
                 }
             }
             unreachable!()
         }
     }
     impl Drop for HotkeySet { fn drop(&mut self) { for id in &self.ids { unsafe { let _ = UnregisterHotKey(None, *id); } } } }
     ```
     ⚠️ `VK_K`/`VK_Q` 在 `windows` crate 里是 `VIRTUAL_KEY` 枚举；传参时按 `u32` 强制转换（`RegisterHotKey` 第 4 参数是 `u32` 虚拟键码）。锁版本后类型名可能微调，以当前 `windows` 版本为准。
  3. **手动 harness**（`examples/show_hotkeys.rs`）：`HotkeySet::register()` 成功后在 `run` 里 `println!` 每次 `Capture`/`Release`，让用户按键验证。
- **单元测试清单（纯映射 ≥ 3）**：`id_to_event(1)`→`Some(Capture)`；`(2)`→`Some(Release)`；`(99)`→`None`。（`register`/`run` 不进自动断言，需真实桌面。）
- **验收（手动）**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo run -p hotkey --example show_hotkeys
  # 在任意窗口按 Ctrl+Alt+Shift+K → 打印 "Capture"；按 Ctrl+Alt+Shift+Q → 打印 "Release"
  ```
- **前置**：6.1（依赖 `state-machine` + `windows`）。
- **风险**：
  - ⚠️ **`RegisterHotKey` 与其他程序的全局热键冲突**：`Ctrl+Alt+Shift+K/Q` 相对冷门，但仍可能被某些软件占用；注册失败应在 harness 打印明确错误而非静默。阶段 8 可放配置让用户改键。
  - `run` 是阻塞消息泵，harness 用后台线程或单独进程跑；阶段 7 会与 `input-hook` 的钩子线程共存（两套机制独立，互不冲突）。
  - `MOD_NOREPEAT` 需要较新 Windows（Vista+），本工作区 Win10/11 满足；若老系统无此常量则降级去掉。
- **状态**：✅ 已完成（2026-10-26：HotkeySet::register/run/Drop 经 windows 0.58 真编译通过；examples/show_hotkeys.rs 手动 harness 编译通过；3 纯映射测试全绿；hotkey 源码零代码级 warning；cargo tree 确认不含 serial-com、依赖方向红线 2 守住）。

---

## 6.4 `input-hook`：LL 键盘钩子 + 钩子内识别 Q 释放 + 经 `HookSink` 转发/屏蔽

- **目标**：`SetWindowsHookExW(WH_KEYBOARD_LL, …)` 装低层键盘钩子；回调里用 6.2 的纯决策，捕获态经 `hid_translator` 翻译并 `emit_frames`，`Q` 组合 `signal(Release)`；返回 `1` 屏蔽或 `0` 透传。这是 plan §3.4「Q 必须在屏蔽中可达」的**主落点**。
- **操作**（`src/lib.rs` 定义契约 + `src/hook.rs` 实现）：
  1. **契约类型**（`src/lib.rs`，与 `state_machine` 对齐，避免自定义信号枚举）：
     ```rust
     use hid_translator::FrameBatch;
     use state_machine::Event;

     /// 钩子把「是否捕获 / 写帧 / 状态信号」回交给上层（harness 或阶段 7 实现）。
     pub trait HookSink {
         /// 当前是否处于 Capturing（钩子据此决策 Forward/Block）。
         fn is_capturing(&self) -> bool;
         /// 捕获态：把翻译好的帧批次交给上层写出（harness 注入 serial-com）。
         fn emit_frames(&mut self, batch: &FrameBatch);
         /// 钩子内识别到 K/Q 组合：交给上层驱动状态机。
         fn signal(&mut self, ev: Event);
     }

     /// 钩子行为开关：suppress=false 用于「先不屏蔽验转发」，suppress=true 才真正屏蔽。
     #[derive(Clone, Copy)]
     pub struct HookOptions { pub suppress: bool }
     ```
  2. **LL 键盘钩子**（`src/hook.rs`，`#[cfg(windows)]`）：
     - 维护本地 `mods: u8`（按修饰键 vk 的 down/up 维护：VK_LCONTROL/RCONTROL→ctrl 位，VK_LMENU/RMENU→alt 位，VK_LSHIFT/RSHIFT→shift 位）。
     - 回调（`unsafe extern "system"`）：
       ```rust
       // wparam: WM_KEYDOWN(0x100)/WM_KEYUP(0x101)/WM_SYSKEYDOWN(0x104)/WM_SYSKEYUP(0x105)
       // lparam: *const KBDLLHOOKSTRUCT { vkCode, scanCode, flags, ... }
       let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
       let vk = kb.vkCode;
       let extended = (kb.flags & 0x01) != 0;   // LLKHF_EXTENDED
       // 忽略本程序自己注入的事件，防回环（kb.flags & 0x10 == LLKHF_INJECTED）
       if (kb.flags & 0x10) != 0 { return call_next(code, wparam, lparam); }
       // 更新本地 mods（仅 ctrl/alt/shift）
       update_mods(&mut state.mods, vk, is_down);
       let capturing = state.sink.is_capturing();
       match decide_keyboard_action(vk as u16, state.mods, capturing) {
           KeyAction::PassThrough => call_next(code, wparam, lparam),   // 返回 0
           KeyAction::SignalCapture => { state.sink.signal(Event::Capture); call_next(...) }
           KeyAction::SignalRelease => { state.sink.signal(Event::Release); call_next(...) }
           KeyAction::Block => {
               // 翻译并 emit（down/up 由 wparam 决定）
               let kev = if is_down { KeyEvent::Down { vk: vk as u16, extended } }
                         else      { KeyEvent::Up   { vk: vk as u16, extended } };
               let batch = state.translator.translate(InputEvent::Key(kev));
               if !batch.is_empty() { state.sink.emit_frames(&batch); }
               if state.opts.suppress { LRESULT(1) }   // 屏蔽 PC
               else { call_next(code, wparam, lparam) } // 先不屏蔽验转发
           }
       }
       ```
     - `install()` 在**后台线程**装钩 + 跑 `GetMessage` 消息泵（`WH_KEYBOARD_LL=13`）；返回 guard（Drop 时 `UnhookWindowsHookEx`）。钩子回调运行在该线程，故 `emit_frames`/serial 写也在该线程（阶段 7 改 channel 解耦；本阶段 harness 可接受）。
  3. **手动 harness**（`examples/show_keyhook.rs`）：实现 `HookSink`（打印捕获到的 `InputEvent` 与翻译出的帧 hex，不接串口也能验分类/翻译）；再一个 `examples/capture_to_serial.rs` 把 `emit_frames` 接到 `serial_com::ComLink`+`SerialPortWriter`（COM3），并持有一个 `state_machine::Machine` 在 `signal` 里 `handle` + 兑现 `Effects`。
- **单元测试清单（纯决策已在 6.2 覆盖；本步无自动单测，靠 harness）**：验收靠 `show_keyhook` 打印 + `capture_to_serial` 真机。
- **验收（手动 · 不屏蔽版，suppress=false）**：
  ```bash
  cargo run -p input-hook --example show_keyhook -- --suppress false
  # 捕获态打字：终端打印 KeyEvent + 翻译帧 hex（如 AA 01 02 00 04 AD = A down）
  ```
  并交叉对照 `hid_translator` 单测 golden（`key_a_down_hex` = `AA 01 02 00 04 AD`）。
- **前置**：6.1、6.2（纯决策），`hid-translator`/`state-machine` 已就绪。
- **风险**：
  - ⚠️ **LL 钩子必须带消息泵**：装钩线程无 `GetMessage` 循环 → 回调永不触发。务必后台线程 + 泵（plan §7 红线）。
  - ⚠️ **`Q` 释放组合必须 `return 0`（透传）**：若 `SignalRelease` 也返回 `1`，Q 键被吃掉、PC 端 Q 卡死；且释放后用户按键应正常回到 PC。屏蔽语义只对「非释放组合的普通键」返回 `1`。
  - **忽略注入事件**（`LLKHF_INJECTED`）：防止将来阶段 7 若用 `SendInput` 模拟时回环；本阶段 harness 不模拟，但默认忽略更稳。
  - **修饰键 down/up 必须跟踪**：否则 `mods` 失准 → 组合键识别漂移。注意 `VK_LCONTROL`(0xA2)/`VK_RCONTROL`(0xA3)/`VK_LMENU`(0xA4)/`VK_RMENU`(0xA5)/`VK_LSHIFT`(0xA0)/`VK_RSHIFT`(0xA1)。
  - **Ctrl+Alt+Del 不可拦截**（plan §7 风险）：属系统保留序列，钩子收不到，文档需声明该限制——本方案不依赖拦截它。
  - `WH_KEYBOARD_LL` 第 3 参 `hMod` 传 **`NULL`**（`HMODULE::default()`）：对全局低层钩子（`dwThreadId=0` 且回调位于本 EXE），Windows 官方要求 `hMod` 必须为 NULL —— 与「普通全局钩子需 DLL」的规则不同，LL 钩子允许在 EXE 内且 hMod=NULL（实现见 `hook.rs` 注释，已用 `Win32_System_Threading` 的 `GetCurrentThreadId` 仅取线程 id 供 Drop 投 `WM_QUIT`，不依赖 `Win32_System` 取模块句柄）。
- **状态**：✅ 已完成（2026-10-27：`src/hook.rs` 的 `keyboard_proc` + `install` 经 `windows 0.58` 真编译通过；`examples/show_keyhook.rs` 编译通过；`cargo test -p input-hook` 24 单测全绿；`cargo clippy -p input-hook --all-targets` 零代码级 warning；验收（手动·不屏蔽/屏蔽两版）需真实桌面，与 6.3 同类延后）。

---

## 6.5 `input-hook`：LL 鼠标钩子 + 经 `hid-translator` 产帧

- **目标**：`SetWindowsHookExW(WH_MOUSE_LL, …)` 装低层鼠标钩子；捕获态把 `MOUSEMOVE`/`LBUTTON`/`RBUTTON`/`MBUTTON`/`WHEEL` 翻译成 `MOUSE_*` 帧并 `emit_frames`；返回 `1` 屏蔽。鼠标无组合键概念，决策只有 Forward/Block。
- **操作**（`src/hook.rs` 追加鼠标钩子，`#[cfg(windows)]`）：
  - 回调（`WH_MOUSE_LL=14`）：`wparam` 区分 `WM_MOUSEMOVE`(0x200)/`WM_LBUTTONDOWN`(0x201)/`WM_LBUTTONUP`(0x202)/`WM_RBUTTONDOWN`(0x204)/`WM_RBUTTONUP`(0x205)/`WM_MBUTTON*`/`WM_MOUSEWHEEL`(0x20A)。
  - `MSLLHOOKSTRUCT`：`pt`(屏幕坐标)、`mouseData`（滚轮高位 delta）。
  - 计算相对位移：本步**先不自己做高频 coalesce**（plan 阶段 6 未要求），直接用 `pt` 与上一次的差值（`dx=pt.x-last.x, dy=pt.y-last.y`），交给 `hid_translator::translate(InputEvent::Mouse(Move{dx,dy}))`——`translate` 内部已做缩放/钳位/拆帧（8 段×127）。
  - 按键：`WM_LBUTTONDOWN`→`MouseEvent::Button{Left, down:true}`，等；滚轮：`WM_MOUSEWHEEL` 的 `mouseData>>16`（带符号，±120/notch）→ `Wheel{delta}`。
  - 捕获态 `decide_mouse_action(true)==Block` → 翻译 + `emit_frames` + `LRESULT(1)`（若 `suppress`）；非捕获 → 返回 `0`。
  - **X1/X2 侧键不转发**：`hid_translator::mouse::push_button` 已对 `X1`/`X2` 返回 false（计入 `dropped_unsupported`），与阶段 4 红线一致（固件 Report Map buttons 仅 3 位）。
  - 同样在后台线程装钩 + 消息泵；与键盘钩子可共用一个线程（两套 `SetWindowsHookEx` 同线程泵即可），或分两个 hook 同线程。建议**同线程装两个钩子、一个消息泵**。
  - 复用 6.4 的 `HookSink` / `HookOptions` / `Translator` / `mods` 状态（同一 `KeyboardMouseState`）。
  - **手动 harness**：扩展 `examples/show_keyhook.rs` 同时打印鼠标事件；`examples/capture_to_serial.rs` 鼠标位移/点击经 `serial-com` 落到手机。
- **单元测试清单**：无自动单测（依赖真实鼠标）；纯决策 `decide_mouse_action` 已在 6.2 覆盖。
- **验收（手动 · 不屏蔽版）**：
  ```bash
  cargo run -p input-hook --example show_keyhook -- --suppress false
  # 捕获态移动鼠标：打印 MouseEvent::Move{dx,dy} + 翻译出的 MOUSE_MOVE 帧；点击/滚轮同理
  ```
  交叉对照 `hid_translator` 的鼠标单测（位移拆帧 golden）。
- **前置**：6.4（共享 `HookSink`/`HookOptions`/状态结构）。
- **风险**：
  - ⚠️ **相对位移用屏幕坐标差**：`MSLLHOOKSTRUCT.pt` 是绝对屏幕坐标，需缓存上一帧 `pt` 算 `dx/dy`。首次事件 `last` 未初始化 → 用当前 `pt` 当基准（dx=dy=0），避免首帧巨跳。
  - **位移频率**：鼠标事件高频（~125Hz+），`translate` 内部拆帧已处理大位移；但 PC 端若每事件都发多帧，手机光标需顺滑——手感调 `Config::move_scale`（阶段 4 默认 1.0），本阶段固定 1.0，阶段 7/8 调。
  - **不要阻塞消息泵**：鼠标回调里做串口写（`emit_frames`）要快；若写慢会拖慢泵导致丢事件。阶段 7 改异步 channel，本阶段 harness 直写可接受（COM3 写快）。
  - **滚轮 delta 符号/量级**：Windows 滚轮 delta 通常 ±120 per notch，`hid_translator` 的 `wheel_divisor=120` 归一；直接传原始 `mouseData>>16` 即可。
- **状态**：✅ 已完成（2026-10-27 独立执行：鼠标钩子 `mouse_proc` 在 `src/hook.rs` 经 `windows 0.58` 真编译通过，`examples/show_keyhook.rs` 同时覆盖键盘+鼠标并编译通过；`cargo test -p input-hook` 24 单测全绿、`cargo clippy -p input-hook --all-targets` 零代码级 warning；`MSLLHOOKSTRUCT` 的 `pt`/`mouseData`/`flags` 字段已核对，`X1/X2` 侧键透传、相对位移 `pt` 差值、`mouseData>>16` 滚轮均按 6.5 实现）。真机/手动验收（先不屏蔽验转发、再屏蔽验抑制）随 6.3 同类延后。

---

## 6.6 屏蔽模式：返回 1 抑制 PC 输入 + Q 在屏蔽中可达（验收·屏蔽版）

- **目标**：把 6.4/6.5 的 `suppress` 开关拨到 `true`，验证「捕获态 PC 自身不吃输入，只控手机；`Q` 在屏蔽中可达」——plan 阶段 6 第二条验收。本步**不新增代码**，只切换开关 + 真机/真桌面验证。
- **操作**：
  1. `HookOptions { suppress: true }` 装钩（键盘+鼠标同线程）。
  2. 在真实桌面（带手机已配对/或仅看 PC 行为）：
     - 按 `Ctrl+Alt+Shift+K` → 进入 Capturing（harness 打印 `Capture` 信号 + `Machine` 迁 `Capturing`）。
     - Capturing 下打字 / 移动鼠标 → **PC 端输入框不应出现字符/光标不应动**（钩子返回 1 屏蔽），但 harness 打印的帧 / 手机端应同步响应。
     - 按 `Ctrl+Alt+Shift+Q` → **即使处于屏蔽态**，钩子内部 `is_release_combo` 命中 → `signal(Release)` + 返回 0（Q 透传），PC 退出捕获、恢复正常控制；手机端收到 `RELEASE_ALL`（经 `Effects::SendReleaseAll`）。
     - 释放后再次打字 → PC 正常响应（验证 Q 透传没卡键）。
  3. 与 `hotkey` 的 `RegisterHotKey` Q 交叉验证：屏蔽态下 `RegisterHotKey` 的 Q 是否仍能触发（双保险）。优先以**钩子内识别**为准（plan §3.4 硬要求），`hotkey` 作为未捕获态补充。
- **单元测试清单**：无（纯决策 `is_release_combo`/`decide_keyboard_action` 已在 6.2 单测覆盖「捕获态 Q→SignalRelease」；本步是行为验证）。
- **验收（手动 · 屏蔽版，对应 plan 阶段 6 验收②）**：

  | 项 | 标准 |
  | --- | --- |
  | 屏蔽生效 | Capturing 下 PC 输入框/光标不响应本机输入（钩子返回 1） |
  | 转发仍生效 | harness 帧 / 手机端同步响应本机输入 |
  | Q 可达 | 屏蔽态按 Ctrl+Alt+Shift+Q → 成功 Release、PC 恢复、不卡键 |
  | 再捕获 | Release 后按 K → 重新 Capturing（BLE 保持，免重配对，由 state-machine 保证） |

- **前置**：6.4、6.5、6.3（Q 双保险）。
- **风险**：
  - ⚠️ **`Q` 必须 `return 0` 绝非 `1`**：这是本步成败关键，已在 6.4 红线强调。若误写成 Block，Q 被屏蔽 → 用户无法退出捕获（除非拔 USB）。务必在 harness 用明显日志区分 `SignalRelease` 分支。
  - **释放后残留**：Release 必须触发 `Effects::SendReleaseAll`（手机清键）+ `Translator::reset()`（本地清 6 槽），否则再捕获时残留按下键 → 误发 up（state-machine 的 `BleLink` 断→连补发同逻辑）。
  - 若 `suppress=true` 下发现某些键仍漏到 PC（如某些程序直接读原始输入），属系统限制，文档声明；本方案依赖 LL 钩子返回 1，覆盖绝大多数场景。
- **状态**：✅ 独立执行验证通过（2026-10-27：`HookOptions.suppress` 屏蔽开关 + `keyboard_proc`/`mouse_proc` 中 `capturing && opts.suppress → LRESULT(1)`、`SignalRelease → 透传(return 0)` 均在 `src/hook.rs` 实现；`cargo build -p input-hook --examples`/`cargo test -p input-hook`（24 passed）/`cargo clippy --all-targets` 零代码级 warning 复验通过；`show_keyhook --suppress true/false` 两条验收路径代码已就绪）。手动屏蔽版真机验收随 6.3 同类延后（需真实桌面：Capturing 下 PC 输入框不响应 + Q 仍透传退出）。

---

## 6.7 联合 harness：键盘+鼠标+热键 端到端手动验收

- **目标**：把 `input-hook`（键盘+鼠标）+ `hotkey`（K/Q 注册）+ `serial-com`（写 COM3）+ `state-machine`（状态机）+ `hid-translator`（翻译）在**一个手动二进制**里串起来，做 plan 阶段 6 的完整人工验收——**先不屏蔽验转发正确性，再屏蔽验 PC 不吃输入**。这是阶段 7 编排层的「预览版」。
- **操作**（`examples/capture_to_serial.rs`，依赖 `input-hook` + `hotkey` + `serial-com` + `state-machine` + `hid-translator`）：
  1. 持有一个 `state_machine::Machine` + `hid_translator::Translator` + `serial_com::ComLink` + `serial_com::port::open_target(baud=460800, require_pid=Some(0x1001))` 得到的 `SerialPortWriter`（COM3）。
  2. 实现 `HookSink`：
     - `is_capturing()` → `machine.is_capturing()`。
     - `emit_frames(&batch)` → 对每个 `Encoded`：`com_link.write_frame(&mut writer, frame)`（阶段 5 通道）。
     - `signal(ev)` → `let fx = machine.handle(ev);` 遍历 `fx` 兑现：`EnableHooks`/`DisableHooks`（本 harness 钩子常驻，可忽略或日志）、`SendReleaseAll`（`com_link.write_frame(writer, &release_all())`）、`ResetTranslator`（`translator.reset()`）、`UpdateTray`（日志）。
  3. 起 `hotkey::HotkeySet::register()`（后台线程 `run`，`signal` 同样喂 `machine.handle`）；起 `input_hook::install()`（键盘+鼠标，`HookOptions` 由命令行 `--suppress` 控制）。
  4. 主线程等退出（Ctrl+C）；打印状态迁移日志。
  5. **先 `--suppress false` 跑一遍**（验收①：手机同步 + PC 也响应），再 `--suppress true` 跑一遍（验收②：PC 不吃 + Q 可达）。
- **单元测试清单**：无（端到端人工）。
- **验收（阶段 6 判定·手动部分）**：

  | 项 | 标准 |
  | --- | --- |
  | 不屏蔽版 | 捕获态 PC 打字/移动 → 手机同步，同时 PC 也响应（转发正确） |
  | 屏蔽版 | 捕获态 PC 自身不吃输入，只控手机；`Q` 在屏蔽中可达 |
  | K/Q 闭环 | K 进 Capturing、Q 回 Released、BLE 保持；再 K 免重配对 |
  | 字节一致 | 写出的帧 hex 与 `hid_translator` 单测 golden / `send_frame.py --dry-run` 交叉一致 |

- **前置**：6.3、6.4、6.5、6.6。
- **风险**：
  - ⚠️ **先关 `idf.py monitor`**（COM3 独占，工作区反复踩坑，见 phase5 附 4）：跑 harness 前必关，否则 `open_target` 失败或互抢。
  - 后台线程装钩 + 主线程消息泵不能冲突：`hotkey` 与 `input-hook` 各自有消息泵线程，互不影响；不要在主线程跑 `GetMessage` 死循环。
  - 真机验证若手机收不到 → 先确认 PONG status=0x03（已连已加密，阶段 5 已能读）；status=0x00 说明手机未配对，先去手机蓝牙配对 `PC-BT-Remote`（plan §7 风险 iOS 必须配对）。
- **状态**：✅ 独立执行验证通过（2026-10-27：补全 `hotkey::HotkeySet` 双保险接线——`capture_to_serial.rs` 接 `hotkey` 全局热键入口，与 LL 钩子共享 `Arc<Mutex<Shared>>` 的 `Machine`，状态迁移幂等安全；根 `Cargo.toml` 登记 `hotkey` 到 `[workspace.dependencies]`、`input-hook` dev-deps 加 `hotkey`（红线：仅 dev-deps 不进 `[dependencies]`）；`cargo build -p input-hook --example capture_to_serial`/`cargo clippy -p input-hook --all-targets` 零代码级 warning（修复 `Effects` 类型标注 + `MutexGuard` 字段 split 借用 + 3 处 doc 列表缩进）、`cargo test -p input-hook` 24 passed、`cargo build --workspace` EXIT=0）。端到端真机手动验收随 6.3 同类延后（需先关 `idf.py monitor`、手机配对）。

---

## 6.8 全量 `cargo build`/`clippy` + 依赖方向复核 + 阶段判定

- **目标**：收口——workspace 编译通过、`input-hook`/`hotkey` 依赖树复核（无环、不意外引 serial-com）、零 clippy 警告、纯逻辑 `classify` 单测全绿。
- **操作**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo build -p input-hook -p hotkey
  cargo build --workspace
  cargo test -p input-hook classify     # 纯逻辑决策全绿（跨平台可跑）
  cargo clippy -p input-hook -p hotkey --all-targets
  cargo tree -p input-hook              # 仅 hid-translator / state-machine / windows
  cargo tree -p hotkey                  # 仅 state-machine / windows
  ```
- **验收（阶段 6 判定）**：

  | 项 | 标准 |
  | --- | --- |
  | 编译 | `cargo build --workspace` 通过；两 crate 编译无错误 |
  | 纯逻辑 | `cargo test -p input-hook classify` 全绿（≥12 用例） |
  | 零意外依赖 | `cargo tree` 证明 `input-hook`/`hotkey` 不含 `serial-com`、彼此不互引；`windows` 只在两 crate 直接依赖，不泄漏进 `classify` 纯模块 |
  | clippy | `-p input-hook -p hotkey --all-targets` 零代码级 warning |
  | 衔接就绪 | 钩子产出 `FrameBatch` 经 `HookSink::emit_frames` 落 `serial-com`；`signal(Capture/Release)` 喂 `state_machine::Machine::handle` → `Effects` 由阶段 7 兑现 |

- **前置**：6.1–6.7 全部完成。
- **风险**：
  - `clippy` 可能对 LL 钩子回调的 `unsafe` 块、`transmute`/指针转换给 warning；不要为消 warning 改语义（尤其别把 `decide_*` 的逐项断言改成循环）。
  - 若 `cargo tree` 意外出现 `serial-com` 在 `input-hook`/`hotkey` 的依赖里 → 说明某步把写出逻辑漏写进了钩子 crate，应回退到 6.1 的依赖边界重审（phase5 附 2 红线 4 同款）。
  - `windows` crate 大、`cargo build` 首次慢，属正常；耐心等，不要中途删 `Cargo.lock`。
- **状态**：✅ 完成（2026-10-27 收口：`cargo build --workspace --all-targets` EXIT=0；`cargo test -p input-hook classify` **22 passed / 0 failed**（≥12 达标）；`cargo clippy -p input-hook -p hotkey --all-targets` **零代码级 warning**（全 workspace 残留 4 条既有 warning：`serial-protocol` lib test 的 3 条 `contains()` 建议 + 1 条 `assertion always true`，均属阶段 3/5 旧 crate，非阶段 6 引入）；`cargo tree -p input-hook` 生产依赖仅 `hid-translator`/`state-machine`/`windows`、`cargo tree -p hotkey` 仅 `state-machine`/`windows`，两 crate 彼此不互引、`hotkey` 无 `serial-com`、`input-hook` 的 `serial-com` 仅 `[dev-dependencies]`（6.4 红线允许的例外）；`cargo test --workspace` 全绿 **0 failed**（约 226 用例）。**阶段 6 全部 8 步完成 ✅**）。

---

## 6.9 真机/手动验收（6.3–6.7）

> 2026-10-27 夜执行。6.1–6.8 此前只做到「编译 + 单测」级别，**真机行为从未跑过**；
> 本轮把五个 harness 在真实桌面 + 真实 COM3 上拉起，由人工物理按键操作，读回终端输出交叉验证。
> 结果：**暴露并修复了 2 个编译期与单测期都不可能发现的阻断性缺陷**（详见下方「缺陷」小节）。

### 前置环境

| 项 | 实测 |
| --- | --- |
| 目标设备 | COM3，`USB\VID_303A&PID_1001`（ESP32-C3 原生 USB Serial/JTAG），Status OK |
| 占用检查 | 无 `python`/`idf`/`esptool` 进程占用 COM3（未开 `idf.py monitor`） |
| 关键约束 | `keyboard_proc` 忽略 `LLKHF_INJECTED`（`hook.rs:105`）、`mouse_proc` 忽略 `LLMHF_INJECTED`（`hook.rs:175`）→ **软件模拟输入无法用于验收**，必须物理按键 |

### 验收结果

| 步 | harness | 真机结果 |
| --- | --- | --- |
| 6.3 | `hotkey --example show_hotkeys` | `RegisterHotKey` 成功、消息泵起来（打印「已注册。等待热键...」）；物理按 K/Q → 终端输出 `>>> Capture` / `>>> Release` ✅ |
| 6.4/6.5 | `input-hook --example show_keyhook --suppress false` | 钩子装好；按 K → `[signal] Capture`；打字 abc → `AA 01 02 00 04 AD` / `AA 02 02 00 04 AE` 等键盘帧；鼠标移动 → `AA 03 05 00 FC FF F8 FF A8`（dx=-4 dy=-8）；左右键 → `AA 04 02 01/02 ...`；按 Q → `AA 07 00 AD` + `[signal] Release` 4 effect。**帧 CHK 逐字节核对全对** ✅ |
| 6.6 | 同上 `--suppress true` | 捕获态打字/动鼠标**全部产帧**，且 PC **完全不响应**（屏蔽生效）；按 Q 仍成功退出 → `[signal] Release` 4 effect。plan §3.4 防卡键红线达成 ✅ |
| 6.7 | `input-hook --example capture_to_serial --suppress false` | `opened COM3 (baud 460800)`，热键线程注册成功、`[boot] UsbConnected` 2 effect；按 K → `[signal] Capture` + `EnableHooks`+`UpdateTray(Capturing)`；**手机有反应**（端到端闭环打通）✅ |

**遗留（已于 6.10 复验闭合）**：手机端逐字符正确性未跑完——发现 'j' 不输出，定位为固件缺陷（下），修复后设备重启、BLE 断开（`PONG status=0x00`，connected=0），需手机重连后再复验一次含 'j' 的输入。

### 缺陷 1（PC 侧）：harness 从未喂 `Event::UsbConnected`，捕获功能真机完全不工作

- **现象**：按 K 只打印 `[signal] Capture -> effects: { len: 0 }`，之后打字/鼠标**一个帧都不产**。
- **根因**：`Machine::default()` 起始为 `Disconnected`（`state-machine/src/lib.rs:160`），而 `Event::Capture` 在
  `Disconnected` 下直接 `return fx`（line 221「无 USB 不能捕获」）。两个 harness 都只 `Machine::default()`
  **从未喂 `UsbConnected`** → 状态永驻 `Disconnected` → `is_capturing()` 恒 false → 键鼠全走 `PassThrough`。
- **修复**：`show_keyhook.rs` / `capture_to_serial.rs` 建 `Machine` 后显式 `handle(Event::UsbConnected)`
  （harness 不做真实 USB 检测，那是阶段 7 编排层职责），进 `ConnectedIdle` 后 K/Q 与转发全部正常。
- **教训**：状态机自身的 154 个单测全绿，错的是**接线**——只有真机跑才会暴露。

### 缺陷 2（固件侧）：USB Serial/JTAG 的 RX 行结束转换破坏含 `0x0D` 的帧（阻断性）

- **现象**：手机端输入 'j' 无输出。
- **定位**（`send_frame.py` a/j 对照，读固件日志）：

  | 发送 | 固件日志 |
  | --- | --- |
  | `AA 01 02 00 04 AD`（'a'） | `RX frame cmd=0x01 len=2` → `keyboard report ... kc=[04 ...]` 正常 |
  | `AA 01 02 00 0D A4`（'j'） | `bad checksum: got 0xa4 want 0xa3` → `NACK err=0x02` |

  固件收到的 CHK `0xA4` **是对的**，自己算成 `0xA3`，差值 `A4^A3=0x07` → 反推它认为 payload 末字节是
  **`0x0A` 而非 `0x0D`**：`\r` 在字节喂给状态机**之前**就被改写成了 `\n`。
- **根因**：`esp_driver_usb_serial_jtag/src/usb_serial_jtag_vfs.c` read 路径（line 266-289）：
  ```c
  if (c == '\r') {
      if (rx_mode == ESP_LINE_ENDINGS_CR)   c = '\n';   // 直接替换 → 破坏
      else if (rx_mode == ESP_LINE_ENDINGS_CRLF) { /* look-ahead：后跟 '\n' 则丢弃 '\r' */ }
      // rx_mode == ESP_LINE_ENDINGS_LF → 无分支，'\r' 原样保留 ✅
  }
  ```
  **只有 `ESP_LINE_ENDINGS_LF` 对 `\r` 零替换**；CRLF 模式在 `\r` 后紧跟 `\n` 时同样吞字节。
- **修复**：`cdc_rx.c` 的 `cdc_rx_init()` 中调用
  `usb_serial_jtag_vfs_set_rx_line_endings(ESP_LINE_ENDINGS_LF)`（含长注释说明成因）。
  编译 `0x7fb90`（较阶段 3 的 `0x7fb00` +0x90）→ `--no-stub` 直烧 COM3。
- **复验**：烧录后 `--key j` / `--key g` 均 `RX frame cmd=0x01 len=2`、**无 bad checksum、无 NACK** ✅
  （仅剩 `dropped key down: not connected` —— BLE 未重连，属预期）。
- **严重性**：协议**不转义**，故**任何**含 `0x0D` 的字节都会被破坏——不止 'j'：
  'g'(0x0A)、鼠标 `dx`/`dy` 低字节恰为 0x0D（常见）、乃至 CHK 本身等于 0x0D（约 1/256），
  表现为随机丢键 / 鼠标跳动 / NACK(err=0x02)。**这是协议级阻断缺陷，必须修。**

### 缺陷 3（PC 侧，轻微）：`--suppress false` 被误判为 `true`

- **现象**：传 `--suppress false`，终端打印 `installing ... (suppress=true)`（按文档操作会意外进屏蔽模式）。
- **根因**：解析写成 `args.any(|a| a == "--suppress")`，把文档教的空格写法当成裸开关。
- **修复**：两个 harness 改为显式解析 `--suppress` / `--suppress=true|false` / `--suppress true|false`，缺省 false。

### 观察项（未修，记录备查）

- 组合键 `Ctrl+Alt+Shift+K/Q` 的帧流里**未见 Alt（mod=0x04）的 down/up 帧**，只有 Ctrl(0x01)/Shift(0x02)。
  功能不受影响（Capture/Release 均正常、Q 透传成功），留阶段 7 联调时确认是否与 Alt 组合下
  `WM_SYSKEY*` 的处理或松键顺序有关。
- K 长按会触发多次 `SignalCapture`（LL 钩子不认 `MOD_NOREPEAT`），状态机幂等（`len: 0`）故无害。

---

## 6.10 重连复验与最终结论（2026-10-27 深夜）

> 6.9 留下「手机重连后复验含 'j' 输入」的尾巴。这一轮把手机重新配对、跑通端到端，
> 并**额外定位出一个比 6.9 三个缺陷影响面更大的环境级陷阱**（串口开合 → 芯片复位 → BLE 掉线）。

### 6.10.1 重连过程

| 步骤 | 操作 | 实测 |
| --- | --- | --- |
| 1 | 手机蓝牙 → `PC-BT-Remote` 点连接 | `PONG status` 一度到 `0x03`，但**很快回落 `0x00`** |
| 2 | 手机端「取消配对/忽略此设备」→ 重新搜索配对 | 连接稳定下来（`diag_link.py` 连续 60s 观测） |
| 3 | `diag_link.py` 盯 60s | `status: 0×8 → 0x01(107842) → 0x03(112702)`，日志 `link encrypted & bonded; HID reports ready to send`；**reboots detected: 0** |

**结论**：重烧固件后手机端残留旧 GATT 缓存/配对密钥，必须**先取消配对再重配**，只点「连接」不够。

### 6.10.2 缺陷 4（环境级，影响面最大）：串口「开→发→关」会复位 ESP32-C3 并断开 BLE

- **现象**：`send_frame.py` 单次运行一切正常，但**紧接着**再跑一次就全是
  `W ... BLE_HID_DEV: dropped key down: not connected`。PONG 也回到 `status=0x00`。
- **定位**：比对固件日志的毫秒时间戳——`488922 → 50482 → 52842 → 5602 → 14372`，
  **时间戳反复回退 = 芯片反复重启**。而 `diag_link.py` 保持串口**常开 60 秒**期间
  `reboots detected: 0`、连接全程稳定。
- **根因**：本环境下每次「打开 → 发送 → 关闭」COM3（ESP32-C3 原生 USB Serial/JTAG）
  都会触发芯片复位，BLE 随之断开；下一批帧自然被判 `not connected` 丢弃。
- **规避（已固化到脚本）**：**验证 BLE HID 必须保持串口常开**，等连接与发帧在同一个
  打开的串口会话内完成。新增三个常开脚本：

  | 脚本 | 用途 |
  | --- | --- |
  | `firmware/wait_ble.py <秒>` | 常开串口轮询 PING，等到 `connected+encrypted` 即退出 |
  | `firmware/hold_session.py <秒> <字母>` | 等连接 → 逐个字母发 KEY_DOWN/UP（keycode=`0x04+偏移`） |
  | `firmware/hold_act.py <秒>` | 等连接 → 三次鼠标位移 + 两次 'j'，用于区分「通道无效 / 仅键盘有问题」 |
  | `firmware/diag_link.py <秒>` | 长盯：PING 状态 + 时间戳回退（重启检测）+ panic/断连日志 |

- **影响**：6.9 里「手机完全没反应」有相当部分是**这个假象**，而非真缺陷——
  帧其实被 `dropped: not connected` 丢掉了。

### 6.10.3 最终验收结果

| 项 | 方法 | 结果 |
| --- | --- | --- |
| 协议层字母 | `hold_session.py` 发 hijkl | `kc=[0b][0c][0d][0e][0f]` 全部正确、**j=0x0D 正常**、无 dropped / 无 NACK、`final status=3` ✅ |
| 协议层鼠标 | `hold_act.py` 三次位移 | `mouse report id=2 dx=+40/+0/-40` 三次 notify ✅ |
| 手机端观察 | 人工 | **鼠标指针动 + 键盘出字** ✅（含 'j'） |
| 端到端 harness | `capture_to_serial --suppress false` | `opened COM3 (baud 460800)`；Capture→Release 两轮闭环，累计 366→1197 帧；手机端输出 **`jumpjackj`** ✅ |
| 帧级客观判定 | `show_keyhook` 打 "jump jack j" | `0D j / 18 u / 10 m / 13 p / **2C 空格** / 0D j / 04 a / 06 c / 0E k / **2C 空格** / 0D j` + `AA 07 00 AD`；CHK 逐帧核对全对 ✅ |

### 6.10.4 「空格没显示」的定性：**非缺陷**

- 手机端显示 `jumpjackj`（无空格），一度怀疑 `VK_SPACE` 映射缺失。
- 但 `show_keyhook` 帧流证明 PC 侧**已正确产出空格帧** `AA 01 02 00 2C 85`
  （`0x2C` = HID Space，CHK `AA^01^02^00^2C=0x85` ✅）；`hid-translator` 亦有单测
  `assert_eq!(map_vk(VK_SPACE, false), KeyAction::Key(0x2C))`（`keys.rs:369`）。
- **真因**：手机端是**中文输入法**，拼音模式下空格键被当作「选词上屏」键 →
  `jump` / `jack` / `j` 依次上屏、中间不留空格字符。切英文输入法即正常。
- 同理，PC 侧若开中文输入法也会复现，属输入法行为，非代码问题。

### 6.10.5 「PC 指针与手机指针同时动」的定性：**预期行为**

`--suppress false` = 转发但 PC 也响应（6.4/6.5 文档明确：先 `false` 验转发，再 `true` 验屏蔽）。
要 PC 不吃输入须 `--suppress true`（6.6 已验：PC 完全不响应且 Q 可达）。

### 6.10.6 阶段 6 结论

**6.1–6.8 全部完成，6.3–6.7 真机验收全部通过。** 'j' 缺陷（6.9 缺陷 2）已闭合，
手机端确认含 'j' 的字符正常输出；阶段 6 可收口，进入阶段 7（编排层 `tray` + `pc-remote`）。

---

## 附 1：VK / 修饰键 / 钩子结构参考（阶段 6 用）

| 项 | 值 | 说明 |
| --- | --- | --- |
| `VK_K` | `0x4B` | 进入捕获键（组合 Ctrl+Alt+Shift+K） |
| `VK_Q` | `0x51` | 释放键（组合 Ctrl+Alt+Shift+Q，plan §3.4 屏蔽中可达） |
| `VK_LCONTROL`/`VK_RCONTROL` | `0xA2`/`0xA3` | 维护 `mods` 的 ctrl 位 |
| `VK_LMENU`/`VK_RMENU` | `0xA4`/`0xA5` | 维护 `mods` 的 alt 位（RAlt=0xA5 扩展键） |
| `VK_LSHIFT`/`VK_RSHIFT` | `0xA0`/`0xA1` | 维护 `mods` 的 shift 位 |
| `WH_KEYBOARD_LL` | `13` | 低层键盘钩子类型 |
| `WH_MOUSE_LL` | `14` | 低层鼠标钩子类型 |
| `WM_KEYDOWN`/`WM_KEYUP` | `0x100`/`0x101` | 键盘 down/up（`wparam`） |
| `WM_MOUSEMOVE` | `0x200` | 鼠标移动（`wparam`） |
| `WM_MOUSEWHEEL` | `0x20A` | 滚轮，`mouseData>>16` 为带符号 delta |
| `LLKHF_EXTENDED` | `flags & 0x01` | 扩展键位（RCtrl/RAlt/NumpadEnter） |
| `LLKHF_INJECTED` | `flags & 0x10` | 合成/注入事件，本阶段默认忽略防回环 |
| `MOD_CONTROL/ALT/SHIFT/NOREPEAT` | `windows` 常量 | `RegisterHotKey` 修饰 |

**帧格式（与 phase3/phase5 同源，单一事实来源在 `serial-protocol`）**：
- 键盘 A 按下：`AA 01 02 00 04 AD`（KEY_DOWN + mod=0 + kc=0x04）
- 鼠标位移：`AA 03 05 <btns> <dx_i16> <dy_i16> <CHK>`（MOUSE_MOVE，已拆帧）
- RELEASE_ALL：`AA 07 00 <CHK>`（阶段 4 `Translator::reset()` 产出）

> 用法：钩子翻译出的帧 hex 可直接粘进 `firmware/send_frame.py --hex "..."` 在设备侧复现，或与 `hid_translator` 单测 golden 交叉对照。

---

## 附 2：阶段 6 依赖图与模块边界

```
serial-protocol  (零依赖，帧 encode/decode 单一事实来源)
      ▲      ▲
      │      │
hid-translator   state-machine        ← 纯逻辑（阶段 4 已绿）
 (事件→帧)        (Capture/Release/状态)
      ▲              ▲
      │              │
input-hook ─────────┘   hotkey ──────┐   ← 本阶段 Windows 绑定
 (捕获+分类+翻译)     (RegisterHotKey) │
      │                              │
      └──────────┬───────────────────┘
                 ▼  HookSink / 回调 signal(Event)
            serial-com (阶段 5，写入通道；本阶段 harness 注入)
                 ▲
                 │ 阶段 7 pc-remote 把以上 + tray 串成单一消息循环
```

**红线（务必守住）**：
1. `classify` 纯模块**不得引入 `windows` 直接类型**，只用 `u16`/`u8` 数字与 `hid_translator`/`state_machine` 纯枚举——保证决策逻辑可跨平台 `cargo test`（CI 友好）。
2. `input-hook` / `hotkey` **只依赖纯逻辑 crate**（hid-translator / state-machine）+ `windows`；**绝不依赖 `serial-com`**——写出帧经 `HookSink` 回调交给上层，保持依赖方向无环（phase5 附 2 红线 4 同款）。
3. 钩子**只在 `Capturing` 且非释放组合时返回 `1` 屏蔽**；`Q` 释放组合**必须返回 `0` 透传**（plan §3.4）。
4. LL 钩子（键盘+鼠标）**必须跑在带 `GetMessage` 消息泵的独立线程**（plan §7 红线），否则回调不触发。
5. 跨线程共享 `Machine`/`Translator`/`mods` 用 `Arc<Mutex<>>`；钩子线程里的 `emit_frames`/串口写要保持快，避免拖慢消息泵（阶段 7 改异步 channel 解耦）。

---

## 附 3：与计划书其它阶段的衔接

- **阶段 4（`hid-translator` + `state-machine`）**：本阶段是它们的**首个 Windows 消费者**。`input-hook` 的钩子回调调用 `Translator::translate(InputEvent)` 产 `FrameBatch`、`signal(Event::Capture/Release)` 喂 `Machine::handle()`；`Translator::reset()` 在 Release 时清本地 6 槽。阶段 4 的 `Effects` 容量 4、迁移矩阵（含 `released_keeps_ble_link` / `re_capture_needs_no_repairing`）直接决定本阶段 K/Q 闭环与「免重配对」的正确性。
- **阶段 5（`serial-com`）**：本阶段的 `HookSink::emit_frames` 在 harness 里实现为「逐帧 `ComLink::write_frame(&mut SerialPortWriter, frame)`」——阶段 5 的写入通道是帧落 COM3 的唯一出口（phase5 附 3 已点名）。
- **阶段 7（`tray` + `pc-remote`）**：`pc-remote` 的消息循环 = 本阶段 6.7 harness 的「正式版」——把 `HookSink`/`hotkey` 回调、`Machine::handle` 的 `Effects` 兑现（EnableHooks/DisableHooks/SendReleaseAll/ResetTranslator/UpdateTray/StartHeartbeat/StopHeartbeat）全部收进编排层，并加托盘 UI。本阶段验证过的「捕获/屏蔽/Q 可达」行为可直接继承。
- **阶段 8**：`HookOptions`（suppress 开关、是否转发 Win 键 `forward_gui`）、热键组合（K/Q）、`move_scale`/`wheel_divisor` 进配置文件；全局钩子的**代码签名**（避免系统/UAC 拦截 LL 钩子）在此处理；`Ctrl+Alt+Del` 不可拦截的限制需在文档/UI 中声明。
- **2.6 / 3.8 遗留手机侧验收**：与阶段 7–8 一并闭环；本阶段 harness 的 PONG status 字节（阶段 5 已能读）可作为手机是否已配对/加密的客观判据（status=0x03 即已连已加密）。

---

## 附 4：本机环境备忘（阶段 6）

| 项目 | 值 |
| --- | --- |
| Rust 工具链 | **cargo 1.99.1 / rustc 1.99.1**（stable） |
| Rust 工作区 | `C:\Users\rachuawei\WorkBuddy\zkey\pc-app`（8 crate workspace，resolver=2） |
| 目标设备 | ESP32-C3 原生 USB Serial/JTAG：`VID_303A` / `PID_1001` / `COM3` |
| 波特率（USB CDC 实际忽略） | 统一用 `460800`（与烧录一致），也可 `115200` |
| 在板固件 | `hid_keyboard.bin = 0x7fb00`（阶段 3 末），PING→PONG / NACK 已实测 |
| 已就绪依赖 | `hid-translator`(49 用例) / `state-machine`(37 用例) / `serial-com`(48 用例) 全绿；`serial-com` 提供 `ComLink::write_frame` + `FrameSink` 写入通道 |
| `windows` crate | 阶段 6 统一锁版本（如 `0.58`，以 crates.io 当时最新稳定为准），升版需回归 6.3/6.4/6.5 |
| 关键约束 | COM3 独占：**跑 harness 前先关 `idf.py monitor`**；LL 钩子需带消息泵的独立线程；`Ctrl+Alt+Del` 系统保留序列不可拦截（plan §7 风险） |

**必须记住的约定：**
1. `input-hook`/`hotkey` 只依赖纯逻辑 crate（hid-translator / state-machine）+ `windows`，绝不依赖 `serial-com`（写出经 `HookSink` 回调）。
2. `classify` 纯模块不引 `windows` 类型，保证跨平台单测；真实钩子/热键只在 `#[cfg(windows)]` 层。
3. 屏蔽语义：仅 `Capturing` 且非释放组合返回 `1`；`Q` 释放组合必须返回 `0` 透传（plan §3.4）。
4. 钩子线程必须有 `GetMessage` 消息泵；共享状态用 `Arc<Mutex<>>`。
5. 真机验证前先关 `idf.py monitor`（COM3 独占）。