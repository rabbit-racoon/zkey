# 阶段 4：纯逻辑 crate 单元测试（`hid-translator` + `state-machine`）· 单步分解（phase4）

> 来源：`docs/plan.md` 第 6 节「阶段 4：纯逻辑 crate 单元测试」+ §5.1（crate 划分）/ §5.2（状态机）/ §5.3（测试策略），并落实 `docs/phase3.md` 附 2 中「阶段 4 衔接」的三条要求。
> 版本：v1.0　|　日期：2026-10-24
> 说明：把「阶段 4」拆解为 **9 个可独立验证的单步**。每步给出目标、具体操作、验收命令、前置依赖、风险与状态，便于逐条执行、逐条打勾。
> 前置：阶段 3 设备侧已闭环（49/49 单测 + 12/12 设备侧清单，固件 `hid_keyboard.bin = 0x7fb00` 在板）。阶段 3.8 手机侧验收与 2.6 共因、已并入 7–8，**不阻塞本阶段**。

---

## 4.0 总览

阶段 4 是**全程唯一一个不碰任何硬件的阶段**：不编译固件、不开串口、不装 Windows 钩子，只写两个**纯逻辑 crate** 并用 `cargo test` 把正确性钉死。它的价值在于——阶段 5/6/7 一旦出问题，可以先判定「逻辑层错」还是「Windows/硬件层错」，而不用在真实会话里盲调。

本阶段**四项核心语义决策**（先理解再动手）：

1. **`hid-translator` 的产出是「帧」不是「字节」**。它直接复用阶段 3 冻结的类型化构造函数（`key_down_plain` / `mod_down` / `mouse_move` / `wheel` / `release_all`），**禁止再手搓协议字节**——协议单一事实来源在 `serial-protocol`。
2. **两个 crate 都不得引入 Windows API**（plan §5.1 硬要求）。输入事件用**纯数据枚举**（`vk: u16` 常量，不是 `windows` crate 的 `VIRTUAL_KEY`），这样 Linux/macOS 也能 `cargo test`，CI 友好。
3. **鼠标大位移由 PC 端拆帧，不是固件钳位**。固件 `clamp_to_i8()` 会把 1000px 直接钳成 127（丢距离）；phase3 附 2 已明确「位移超 int8 时由 PC 端 `hid-translator` 拆多帧」——这是本阶段必须兑现的一条。
4. **`state-machine` 不执行任何动作，只产出 `Effect` 列表**。它不知道串口、钩子、托盘的存在，只回答「此刻该发生什么」；编排（`pc-remote`）留到阶段 7。这样迁移矩阵才能被纯单测穷举。

| 单步 | 一句话目标 | 关键验收 | 技术栈 |
| --- | --- | --- | --- |
| 4.1 | 冻结两 crate 的 API 契约与依赖边界 | 类型/常量/错误语义定死并写入文档注释 | Rust 纯逻辑 |
| 4.2 | `hid-translator` VK→HID keycode 映射表 + 修饰键识别 | ≥40 个 VK 的 golden 映射 + 8 个修饰键掩码 | Rust 纯逻辑 |
| 4.3 | 键盘事件 → 帧序列（组合键 / 去重 / 6KRO / RELEASE_ALL） | Ctrl+C 四帧逐字节命中 phase3 附 1 golden | Rust 纯逻辑 |
| 4.4 | 鼠标：位移量化与拆帧 / 按键 / 滚轮 | `dx=1000` → 8 帧 `<127`；滚轮 `120` → `+1` | Rust 纯逻辑 |
| 4.5 | 消费键（媒体键）映射 CONSUMER，默认关闭 | 映射正确但默认不产帧（固件会 NACK） | Rust 纯逻辑 |
| 4.6 | `state-machine`：State / Event / Effect 定义 | 四态 + 事件 + 纯数据 Effect 编译通过 | Rust 纯逻辑 |
| 4.7 | 迁移矩阵全覆盖单测（含「释放后 BLE 保持、再 K 免重配对」） | 4×6 矩阵全绿 | Rust 纯逻辑 |
| 4.8 | 两 crate 联合：会话级场景测试（reset + RELEASE_ALL） | 完整会话序列断言，无幽灵键 | Rust 纯逻辑 |
| 4.9 | 全量 `cargo test` + 真机交叉验证 + 阶段判定 | workspace 全绿；hex 粘进 `send_frame.py` 设备侧复现 | 全链路 |

> 验收汇总：本阶段全部完成 ⟺ plan 验收汇总表阶段 4 标准满足——**`hid-translator` / `state-machine` `cargo test` 全绿；迁移矩阵覆盖「释放后 BLE 保持、再 K 免重配对」**。
>
> **当前进度（2026-10-25）**：**阶段 4 全部 9 步完成**（✅ 4.1–4.9）。合计 **154** 单元/集成用例全绿，`cargo tree` 两 crate 零 Windows 依赖，`hid-translator` clippy 零自身 warning。建议按 4.1→4.9 顺序推进（已完成）；4.2/4.3 与 4.6/4.7 是两条可并行的支线（不同 crate），4.8 在两条支线都完成后才跑。

---

## 4.1 冻结两 crate 的 API 契约与依赖边界

- **目标**：在写实现之前把「输入是什么、输出是什么、谁依赖谁」一次性定死，写进各自 `lib.rs` 顶部的 `//!` 文档注释（与 `serial-protocol` 同款做法）。避免 4.3 写到一半发现「事件里带了 `windows` 类型」这种返工。
- **依赖方向（务必遵守）**：

  ```
  serial-protocol        （零依赖，协议单一事实来源）
        ▲           ▲
        │           │
  hid-translator   state-machine      ← 两者互不依赖，各自独立可测
        ▲           ▲
        └─────┬─────┘
              │
          pc-remote（阶段 7）
  ```

  `hid-translator` 与 `state-machine` 都**只依赖 `serial-protocol`**（都在 `[dependencies]` 里加 `serial-protocol = { path = "../serial-protocol" }`），**绝不互相依赖**。理由：translator 关心「一次输入产生哪些帧」，state-machine 关心「此刻该不该捕获」，两者正交；互相依赖会让 4.7 的迁移矩阵测试被迫构造 translator 实例。

- **契约骨架**（写入文档注释 + 实现）：

  ```rust
  // ============ hid-translator ============
  // ---- 输入：纯数据，不含任何 Windows 类型 ----
  pub enum MouseButton { Left, Right, Middle, X1, X2 }

  pub enum KeyEvent {
      Down { vk: u16, extended: bool },   // extended: LL 钩子的 KF_EXTENDED（用于区分 RCtrl/RAlt/NumpadEnter）
      Up   { vk: u16, extended: bool },
  }

  pub enum MouseEvent {
      Move   { dx: i32, dy: i32 },       // 像素，相对量
      Button { button: MouseButton, down: bool },
      Wheel  { delta: i32 },             // Windows 原始 delta（通常 ±120 / notch）
  }

  pub enum InputEvent { Key(KeyEvent), Mouse(MouseEvent) }

  // ---- 输出：帧批次（固定数组，无堆分配，与 serial-protocol 风格一致）----
  pub const MAX_FRAMES_PER_EVENT: usize = 8;   // 单次事件最多产出的帧数（大位移拆帧上限）

  pub struct FrameBatch {
      pub frames: [Encoded; MAX_FRAMES_PER_EVENT],   // Encoded 来自 serial-protocol
      pub len: usize,
  }
  impl FrameBatch {
      pub const fn new() -> Self;
      pub fn push(&mut self, e: Encoded) -> Result<(), BatchFull>;   // 满则返回 Err，绝不 panic
      pub fn iter(&self) -> impl Iterator<Item = &Encoded>;
      pub fn is_empty(&self) -> bool;
  }

  pub struct Config {
      pub move_scale: f32,            // 位移缩放（默认 1.0；阶段 6 按手机手感调）
      pub max_split_segments: usize,  // 拆帧上限（默认 8，≤ MAX_FRAMES_PER_EVENT）
      pub forward_gui: bool,          // 是否转发 Win 键（默认 false，见 plan §3.5）
      pub enable_consumer: bool,      // 是否产 CONSUMER 帧（默认 false，见 4.5）
      pub wheel_divisor: i32,         // 滚轮除数（默认 120 = WHEEL_DELTA）
  }

  pub struct Translator { /* 本地按下键集合 + modifier 状态 + 统计计数 */ }
  impl Translator {
      pub fn new(cfg: Config) -> Self;
      pub fn translate(&mut self, ev: InputEvent) -> FrameBatch;
      pub fn reset(&mut self) -> FrameBatch;     // 清本地状态并返回 [RELEASE_ALL]
      pub fn pressed_count(&self) -> usize;
      pub fn stats(&self) -> Stats;              // { dropped_unsupported, dropped_kbd_full, split_segments }
  }

  // ============ state-machine ============
  pub enum State { Disconnected, ConnectedIdle, Capturing, Released }

  pub enum Event {
      UsbConnected,        // serial-com 枚举并打开 COM 成功
      UsbDisconnected,     // 拔线 / 打开失败
      HeartbeatTimeout,    // PING 无 PONG（阶段 5）：语义等价于 UsbDisconnected
      Capture,             // 热键 Ctrl+Alt+Shift+K
      Release,             // 热键 Ctrl+Alt+Shift+Q（钩子内识别，plan §3.4）
      BleLink { connected: bool, encrypted: bool },   // 由 PONG status 解析（阶段 5）
  }

  pub enum Effect {
      EnableHooks,        // 装载 LL 钩子（返回 1 屏蔽）
      DisableHooks,       // 卸载钩子
      SendReleaseAll,     // 编排层用 serial_protocol::release_all() 编码后发送
      ResetTranslator,    // 清 translator 本地按下集合（防「再接管时丢键」）
      UpdateTray(TrayState),
      StartHeartbeat,
      StopHeartbeat,
  }

  pub struct Effects { items: [Effect; 4], len: usize }   // 固定数组，不溢出
  ```

- **操作**：
  1. 分别在 `hid-translator/src/lib.rs` / `state-machine/src/lib.rs` 顶部 `//!` 写入契约（输入/输出/依赖方向/不变量），**与 `serial-protocol` 的写法保持同款风格**；
  2. 两个 `Cargo.toml` 加 `serial-protocol = { path = "../serial-protocol" }`（**除此之外零依赖**，注释里写明）；
  3. 阶段 0 的占位测试 `skeleton_compiles` **删除**（它是 `assert!(true)`，留着会污染用例计数）。
- **验收**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo build -p hid-translator -p state-machine
  cargo tree -p hid-translator          # 只应出现 serial-protocol
  cargo tree -p state-machine           # 只应出现 serial-protocol
  ```
- **前置**：阶段 3.2（`serial-protocol` 可用）。
- **风险**：
  - ⚠️ **最易犯的错**：为了「方便」在事件里直接用 `windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY`。一旦引入，整个 crate 在 Linux 上就编译不过，plan §5.3 的 CI 友好性直接作废。**坚持 `vk: u16` + 本 crate 自带 `vk` 常量模块**。
  - `FrameBatch` 用固定数组而非 `Vec`：`serial-protocol` 全程无堆分配，这里保持一致（也是为了避免阶段 6 高频钩子路径上的分配抖动）。
  - `Effects` 数组要预留 4 个槽位：实测「Capturing → Released」一次会同时产出 `DisableHooks / SendReleaseAll / ResetTranslator / UpdateTray` 共 4 个，**少于 4 会溢出**。
- **状态**：✅ 完成（2026-10-25）。
  - 验收：`cargo build -p hid-translator -p state-machine` 通过；`cargo tree -p hid-translator` 与 `cargo tree -p state-machine` **均只出现 `serial-protocol`**（零 Windows 依赖达成）；两 crate 各加 3/2 个契约级单测（FrameBatch 满槽不 panic / Effects 满槽不溢出 / Config 默认值），`cargo test` 5 passed。
  - 交付：`hid-translator/src/lib.rs` 写入 `//!` 契约 + 定义 `InputEvent`/`FrameBatch`/`Config`/`Stats`/`Translator`(桩)；`state-machine/src/lib.rs` 写入 `//!` 契约 + 定义 `State`/`Event`/`Effect`/`TrayState`/`Effects`；两 `Cargo.toml` 加 `serial-protocol = { path = "../serial-protocol" }`；删阶段0占位 `skeleton_compiles`。
  - `Translator::translate/reset` 与 `Machine` 为占位/待 4.3–4.7 实现。

---

## 4.2 `hid-translator`：VK → HID keycode 映射表 + 修饰键识别

- **目标**：把 Windows `VK_*`（u16）映射到 HID Usage ID（Keyboard/Keypad Page `0x07`），并识别 8 个修饰键。**映射表是纯函数，最好测**，本步先把它做成可穷举 golden 的常量表。
- **操作**（`hid-translator/src/keys.rs`，`lib.rs` re-export）：
  1. 建立 `pub mod vk { ... }` 常量模块（**自带 VK 常量，不依赖 windows crate**）：`VK_A = 0x41` … `VK_Z = 0x5A`、`VK_0..VK_9 = 0x30..0x39`、`VK_F1..VK_F24 = 0x70..0x87`、`VK_RETURN = 0x0D`、`VK_ESCAPE = 0x1B`、`VK_BACK = 0x08`、`VK_TAB = 0x09`、`VK_SPACE = 0x20`、`VK_SHIFT/CONTROL/MENU = 0x10/0x11/0x12`、`VK_LSHIFT/RSHIFT = 0xA0/0xA1`、`VK_LCONTROL/RCONTROL = 0xA2/0xA3`、`VK_LMENU/RMENU = 0xA4/0xA5`、`VK_LWIN/RWIN = 0x5B/0x5C`、`VK_LEFT/UP/RIGHT/DOWN = 0x25/0x26/0x27/0x28`、`VK_INSERT/DELETE/HOME/END/PRIOR/NEXT = 0x2D/0x2E/0x24/0x23/0x21/0x22`、`VK_NUMPAD0..9 = 0x60..0x69`、`VK_MULTIPLY/ADD/SUBTRACT/DECIMAL/DIVIDE = 0x6A/0x6B/0x6D/0x6E/0x6F`、`VK_CAPITAL = 0x14`、`VK_SNAPSHOT = 0x2C`、`VK_SCROLL = 0x91`、`VK_APPS = 0x5D`、`VK_OEM_* = 0xBA..0xDF`。
  2. 建立映射函数：
     ```rust
     pub enum KeyAction {
         Modifier(u8),        // modifier 位掩码（serial_protocol::modifier::*）
         Key(u8),             // HID keycode（普通键）
         Consumer(u16),       // 消费键 usage（4.5）
         Unsupported,         // 不转发（Win 键 / PrintScreen / 未知 VK）
     }
     pub fn map_vk(vk: u16, extended: bool) -> KeyAction;
     ```
  3. **映射规则（见附 1 golden 表）**：字母 `A..Z → 0x04..0x1D`；数字 `1..0 → 0x1E..0x27`；`Enter 0x28 / Esc 0x29 / Backspace 0x2A / Tab 0x2B / Space 0x2C`；符号行 `Minus 0x2D / Equal 0x2E / LBracket 0x2F / RBracket 0x30 / Backslash 0x31 / Semicolon 0x33 / Quote 0x34 / Grave 0x35 / Comma 0x36 / Period 0x37 / Slash 0x38 / CapsLock 0x39`；`F1..F12 → 0x3A..0x45`；编辑区 `Insert 0x49 / Home 0x4A / PageUp 0x4B / Delete 0x4C / End 0x4D / PageDown 0x4E`；方向 `Right 0x4F / Left 0x50 / Down 0x51 / Up 0x52`；小键盘 `NumLock 0x53 / Div 0x54 / Mul 0x55 / Sub 0x56 / Add 0x57 / Enter 0x58 / 1..9 → 0x59..0x61 / 0 → 0x62 / Decimal 0x63`；`Apps 0x65`。
  4. **修饰键 8 位**（与 `serial_protocol::modifier` 常量逐项对齐）：`VK_CONTROL → LCTRL(0x01)`、`VK_LCONTROL → LCTRL`、`VK_RCONTROL → RCTRL(0x10)`、`VK_SHIFT → LSHIFT(0x02)`、`VK_RSHIFT → RSHIFT(0x20)`、`VK_MENU → LALT(0x04)`、`VK_RMENU → RALT(0x40)`、`VK_LWIN → LGUI(0x08)`、`VK_RWIN → RGUI(0x80)`。
     ⚠️ **左右 Alt 的 `extended` 陷阱**：`VK_MENU` 不带 extended 标记时无法区分左右，默认给 `LALT`；`VK_RMENU` 明确给 `RALT`。
  5. **不转发清单**（`Unsupported`，plan §3.5）：`VK_LWIN / VK_RWIN`（除非 `cfg.forward_gui = true`）、`VK_SNAPSHOT(PrintScreen)`、`VK_PAUSE`、`VK_SCROLL`、`VK_NUMLOCK`、`VK_CAPITAL` 之外的锁键。**决策：锁键（Caps/Num/Scroll）不转发**——手机端没有对应 LED 语义且固件键盘输出报告虽含 LED 但未被主流程使用，转发会造成 PC/手机状态不一致。
- **单元测试清单（目标 ≥ 20）**：

  | 类别 | 用例 |
  | --- | --- |
  | 字母/数字 golden | `A→0x04`、`Z→0x1D`、`1→0x1E`、`0→0x27`（逐项断言，不用循环掩盖错误） |
  | 符号行 | `VK_OEM_MINUS→0x2D`、`VK_OEM_PLUS→0x2E`、`VK_OEM_4→0x2F`、`VK_OEM_6→0x30`、`VK_OEM_5→0x31`、`VK_OEM_1→0x33`、`VK_OEM_7→0x34`、`VK_OEM_3→0x35`、`VK_OEM_COMMA→0x36`、`VK_OEM_PERIOD→0x37`、`VK_OEM_2→0x38` |
  | 功能/编辑/方向 | `Enter/Esc/Backspace/Tab/Space`、`Insert/Home/PageUp/Delete/End/PageDown`、`Left/Up/Right/Down` |
  | F 键 | `F1→0x3A`、`F12→0x45`、`F13→0x68`、`F24→0x73` |
  | 小键盘 | `Numpad0→0x62`、`Numpad9→0x61`、`Decimal→0x63`、`Add→0x57`、`NumpadEnter→0x58` |
  | 修饰键 8 项 | 逐个断言掩码；`VK_CONTROL/LCONTROL` 都给 `0x01`；`RControl→0x10`、`RShift→0x20`、`RMenu→0x40` |
  | 不转发 | `VK_LWIN` 默认 `Unsupported`；`cfg.forward_gui=true` 时变 `Modifier(LGUI)`；`VK_SNAPSHOT` 恒 `Unsupported` |
  | 未知 VK | `0x00` / `0xFF` / `0x07`(保留) → `Unsupported`，**不 panic** |
  | 完整性 | 遍历 `0x01..=0xFF` 全部 255 个 VK：`map_vk` 不 panic，且返回值必属 `KeyAction` 四变体之一（防 `match` 漏分支） |

- **验收**：`cargo test -p hid-translator` 全绿；映射表与附 1 golden 逐项一致。
- **前置**：4.1。
- **风险**：
  - ⚠️ HID keycode 与 ASCII 码**不是一回事**（`A` 的 ASCII 是 `0x41`，HID 是 `0x04`）。阶段 1.7 的固件侧 `ascii_to_keycode()` 只处理可打印字符，本步是完整 VK 表，**不要照抄那张简表**。
  - `VK_OEM_*` 依赖键盘布局（美式布局下 `VK_OEM_1` 是 `;`）。本阶段按**美式布局**固化（与 HID Usage `0x33 = ;` 对齐），非美式布局留阶段 8 配置化。
  - Numpad 数字与主键数字是**不同 keycode**（`0x62` vs `0x27`），不要合并。
- **状态**：✅ 完成（2026-10-25）。
  - 验收：`cargo test -p hid-translator` **21 passed**（4.1 的 3 个 + 4.2 新增 18 个，≥20 目标达成）；`cargo tree` 仅 `serial-protocol`；本 crate 零 warning（仅 `serial-protocol` 那条环境性增量锁文件告警，非本步代码）。
  - 交付：新增 `hid-translator/src/keys.rs`——`pub mod vk`（自带全部 VK 常量，不引 `windows` crate）+ `KeyAction` 枚举 + `map_vk(vk, extended)` 纯映射 + `forwardable(action, forward_gui)` 转发把关；`lib.rs` 加 `pub mod keys;` 并 re-export `KeyAction`/`map_vk`/`forwardable`/`vk`。
  - **设计裁定（解决规格内一处张力）**：规格要求 `map_vk` 保持纯函数（冻结签名 `map_vk(vk, extended)`），又要「Win 键默认不转发 / `forward_gui` 时变 `Modifier(LGUI)`」「锁键不转发」。裁定：`map_vk` 把每个 VK 映射为其**真实 HID 码**（含锁键 CapsLock 0x39 / NumLock 0x53 / Scroll 0x47、Win→LGUI/RGUI），「是否实际转发」交给纯函数 `forwardable` 把关（锁键恒 false、Win 默认 false 除非 `forward_gui`、`Unsupported` 直接 false）。这样既守住「映射表纯函数、可穷举、不破坏 4.1 签名」，又满足 4.2 测试表里全部转发语义。
  - 已知：`KeyAction::Consumer` 暂未填充（4.5）；`map_vk` 的 `extended` 仅用于主 Enter(0x28)/小键盘 Enter(0x58) 区分，其余左右键走独立 VK。

---

## 4.3 键盘事件 → 帧序列（组合键 / 去重 / 6KRO / RELEASE_ALL）

- **目标**：把 4.2 的静态映射升级为**有状态的翻译器**：一次 `InputEvent::Key` 产出 0..N 帧，正确处理组合键、自动重复、6KRO 上限与状态复位。
- **操作**（`hid-translator/src/lib.rs` 的 `Translator::translate`）：
  1. **核心分支**：
     ```rust
     Key(Down{vk,..}) => match map_vk(vk, extended) {
         Modifier(m)   => { self.mods |= m; batch.push(mod_down(m)) }        // 修饰键帧：mod=m, kc=0
         Key(kc)       => { if self.add_key(kc) { batch.push(key_down_plain(kc)) } }  // 普通键帧：mod=0x00
         Consumer(u)   => { if cfg.enable_consumer { batch.push(consumer(u)) } }
         Unsupported   => { self.stats.dropped_unsupported += 1 }            // 不产帧
     }
     Key(Up{..})  => /* 对称：mods &= !m; batch.push(mod_up(m)) / key_up_plain(kc) */
     ```
     ⚠️ **契约决策 5（phase3 §3.1）在此落地**：普通键帧**恒用 `key_down_plain` / `key_up_plain`**（`mod=0x00`），修饰键帧用 `mod_down` / `mod_up`（`kc=0x00`）。**绝不能**给普通键帧塞上「当前按住的 Ctrl」——固件侧 `&=~` 会在松普通键时把 Ctrl 一起清掉（阶段 3.7 实测踩过）。
  2. **去重（防自动重复）**：`add_key(kc)` 维护 `pressed: [u8; 6]`，若 `kc` 已在槽中 → **返回 false，不产帧**（Windows 长按会持续发 `Down`，不去重会刷爆串口且让固件 6 槽瞬间占满）。`Key(Up)` 时移除对应槽位。
  3. **6KRO 上限**：第 7 个不同键 → 丢弃 + `stats.dropped_kbd_full += 1`（与固件 `NACK(ERR_KBD_FULL)` 语义对齐；PC 端本地先拦一次，省一次串口往返）。
  4. **`reset()`**：清空 `mods` 与 `pressed`，返回只含 `release_all()` 的批次。供 4.8 / 阶段 6（按 Q）/ 阶段 7（USB 断连）调用。
  5. **长按最小间隔**：**本步不在 translator 内加延时**（纯逻辑 crate 不持有时间源）。改为在文档注释里写明「调用方（阶段 6 `input-hook`）必须保证 down→up ≥ 30ms」——phase1 时序坑的延续，责任在钩子侧。
- **单元测试清单（目标 ≥ 15）**：

  | 类别 | 用例 |
  | --- | --- |
  | 单键 | `A down` → 1 帧 `AA 01 02 00 04 AD`；`A up` → `AA 02 02 00 04 AE`（直接比 `as_hex()` 与 phase3 附 1 golden） |
  | **Ctrl+C 四帧** | `Ctrl down → C down → C up → Ctrl up` 依次产出 `A8 / AF / AC / AB` 四帧，**逐字节命中** phase3 附 1 |
  | 组合键叠加 | `Ctrl down → Shift down → A down` → 第三帧仍是 `mod=0x00, kc=0x04`（验证普通键帧不受修饰键影响） |
  | 松普通键不清修饰键 | 上一条之后发 `A up`，再断言 `translator.mods_view() == LCTRL|LSHIFT`（回归阶段 3.7 的坑） |
  | 自动重复去重 | `A down` ×5 → 只产 **1** 帧；`A up` → 1 帧；再 `A down` → 又 1 帧 |
  | 6KRO | 连按 7 个不同键 → 前 6 帧 + 第 7 个 `dropped_kbd_full == 1`、batch 为空 |
  | 6KRO 恢复 | 松开 1 个后再按第 7 个 → 正常产帧 |
  | 修饰键左右独立 | `LCtrl down → RCtrl down → LCtrl up` → mods 只剩 `RCTRL(0x10)` |
  | Win 键策略 | `forward_gui=false` → 0 帧 + `dropped_unsupported==1`；`=true` → 1 帧 `mod_down(0x08)` |
  | 未知 VK | `map_vk` 返回 Unsupported → batch 空、统计 +1、**不 panic** |
  | reset | 按住 3 键后 `reset()` → 返回 `[AA 07 00 AD]` 且 `pressed_count()==0`、`mods==0` |
  | batch 溢出 | 构造极端输入使帧数 > 8 → `push` 返回 `Err(BatchFull)`，不 panic（断言 `len <= 8`） |

- **验收**：
  ```bash
  cargo test -p hid-translator
  # 关键断言：Ctrl+C 序列与 phase3 附 1 golden 逐字节一致
  ```
- **前置**：4.1、4.2。
- **风险**：
  - ⚠️ **忘记给 UP 产帧** → 手机端键不释放（字符重复）。这是状态机化之后最典型的 bug（固件侧 3.5 已踩过同款）。
  - 去重集合与固件侧**各存一份**：PC 端去重是为了省带宽，固件侧 6 槽是真实上限。两边计数口径一致（都是 6），但 PC 端丢键是「静默」，固件侧丢键会回 `NACK(KBD_FULL)`；阶段 6 若发现 `dropped_kbd_full` 持续上涨，说明 PC 端某处漏发 UP。
  - `extended` 标记：LL 钩子里 `VK_RCONTROL`/`VK_RMENU` 自带独立 VK，但 `NumpadEnter` 需要 `extended=true` 才区别于主键盘 Enter。本步对 `VK_RETURN + extended` → `0x58`（Numpad Enter），无 extended → `0x28`。
- **状态**：✅ 已完成（2026-10-25）。
  - 验收：`cargo test -p hid-translator` → **36 passed**（4.1 的 3 + 4.2 的 18 + 4.3 新增 15，≥15 目标达成）；`hid-translator` 自身零 warning（仅 `serial-protocol` 那条环境性增量锁文件告警，非本步代码）。
  - 交付：重写 `hid-translator/src/lib.rs` 的 `Translator`——`mods:u8` + `pressed:[u8;6]`（6KRO 槽，`0`=空）+ `stats`；实现 `translate` 键盘分支（组合键 / 自动重复去重 / 6KRO 上限 / 不转发策略过滤）、对称 `Up`、`reset()` 回 `[RELEASE_ALL]`、新增 `pressed_count()` / `mods_view()`；`InputEvent::Mouse` 暂留空批（4.4 实现）。
  - **两处规格落地裁定**：
    1. **Ctrl+C 四帧逐字节命中 phase3 附 1 golden**（`A8 / AF / AC / AB`），普通键帧恒 `mod=0x00`（契约决策 5 在 translator 层固化，未给普通键帧塞 `mods`）。
    2. **UP 帧无条件镜像 DOWN 发射**（不只在已跟踪时发）：固件对「释放未按位的键」是幂等 no-op，无害；且贴合规格表「A up → 1 帧」的孤立 up golden。代价：stray up 会发一帧，但 `mods` 清除幂等、槽位 `remove_key` 仅对已跟踪键生效，状态一致。
  - **未转发计数口径**：`forwardable()==false`（Win 默认 / 锁键 / Unsupported）在 `translate` 内统一 `stats.dropped_unsupported += 1` 且不产帧；6KRO 第 7 键走 `dropped_kbd_full`。两计数语义对齐固件 `NACK(KBD_FULL)` 与「PC 端静默丢键」双轨（阶段 6 若 `dropped_kbd_full` 持续涨 → 漏发 UP）。
  - 已知：`KeyAction::Consumer` 仍空（4.5 填充）；`enable_consumer` 默认 false 时消费键不产帧。

---

## 4.4 鼠标：位移量化与拆帧 / 按键 / 滚轮

- **目标**：完成鼠标三件套。**重点是「大位移拆帧」——phase3 附 2 明确要求 PC 端做、固件只钳位**。
- **操作**（`hid-translator/src/mouse.rs`）：
  1. **位移拆帧**（核心）：
     ```rust
     pub const MAX_STEP: i16 = 127;          // HID 报告 X/Y 的 Logical Max（固件 clamp_to_i8 也按 ±127）
     pub const MAX_MOVE: i32 = 1016;         // = 8 段 × 127：单次事件位移上限（见风险）
     pub fn split_move(dx: i32, dy: i32, max_segments: usize) -> Vec<(i8,i8)>   // 测试用；实现内写入 FrameBatch
     ```
     - 先把 `(dx, dy)` 按 `cfg.move_scale` 缩放（默认 1.0），再**钳位到 ±1016**（超出的部分丢弃，并在 `stats.split_dropped` 计数）；
     - 然后拆成 `ceil(max(|dx|,|dy|) / 127)` 段，每段按**等比分步**（保证合成后总位移≈原值，且每段 ≤127）；
     - 每段产一帧 `mouse_move(current_buttons, seg_dx, seg_dy)`。
     - 例：`dx=1000, dy=0` → 8 段 `(125,0)×8`（1000/8=125 ≤127）；`dx=127` → 1 段；`dx=128` → 2 段 `(64,0)×2`。
  2. **按键**：`MouseButton::{Left,Right,Middle} → mask 0x01/0x02/0x04`；`down` → `mouse_btn(mask, true)`，`up` → `mouse_btn(mask, false)`。
     ⚠️ **`X1/X2` 不转发**：固件 Report Map 的鼠标 buttons 只有 **3 位**（`0x19,0x01,0x29,0x03` + `0x95,0x03` + 5 位 padding，见 `ble_hid.c` 组合 Report Map），第 4/5 键在报告里**没有位可放**。故 `X1/X2 → Unsupported`（要支持需改 Report Map = 手机必须重配对，留阶段 8 决策）。
  3. **滚轮**：Windows `WM_MOUSEWHEEL` 的 delta 是 **±120/notch**（`WHEEL_DELTA`）。必须 `delta / cfg.wheel_divisor`（默认 120）转成 notch，再钳到 `i8`（±127），然后产 `wheel(notch)` 一帧。
     - `delta=120 → +1`；`delta=-120 → -1`；`delta=480 → +4`；`delta=60`（半格，高精度触控板）→ `0`，**不产帧**（或按 cfg 选择「四舍五入」；本阶段取整除，余数丢弃）。
  4. **buttons 字段**：`MOUSE_MOVE` 帧的 `buttons` 参数**始终传 0**。**理由**：固件侧 `hid_mouse_move_with_buttons()` 会把帧内 buttons 与内部位图做 **OR**（阶段 3.6），拖拽状态已经由 `MOUSE_BTN` 帧维护在固件侧；PC 端重复传 buttons 反而容易两边不一致。文档注释里写死这条。
- **单元测试清单（目标 ≥ 15）**：

  | 类别 | 用例 |
  | --- | --- |
  | 单段 | `dx=10,dy=0` → 1 帧 `AA 03 05 00 0A 00 00 00 A6`（phase3 附 1 golden） |
  | 负值 | `dx=-20` → 1 帧，小端正确（`EC FF`） |
  | 拆帧边界 | `dx=127` → 1 段；`dx=128` → 2 段；`dx=-128` → 2 段（每段 -64） |
  | 大位移 | `dx=1000` → **8 段**且每段 `(125,0)`，总位移 1000；`dx=1016` → 8 段 `(127,0)` |
  | 超上限钳位 | `dx=5000` → 钳到 1016 → 8 段；`stats.split_dropped` 记录丢弃量 |
  | 双轴同时 | `dx=300,dy=-200` → 3 段，每段 `(100,-67)`（按 max 轴定段数，符号保持） |
  | 缩放 | `cfg.move_scale=2.0` 时 `dx=10` → `dx=20`；`=0.5` → `dx=5` |
  | 段数上限 | `max_split_segments=2` 时 `dx=1000` → 2 段 `(127,127)`（钳位），不越界 |
  | 按键 | `Left down → AA 04 02 01 01 AC`；`up → AA 04 02 01 00 AD`（golden）；`Right/Middle → 0x02/0x04` |
  | X1/X2 | → `Unsupported`，0 帧 |
  | 滚轮 | `120→+1`（`AA 05 01 01 AF`）；`-120→-1`；`480→+4`；`60→0 帧`；`12000→+100`；`-12000→-100` |
  | 滚轮钳位 | `delta=100000` → notch=833 → 钳到 `127`，**不 panic、不回绕** |
  | 拖拽序列 | `Left down → Move(20,0)×3 → Left up` → 5 帧，MOVE 帧 buttons 字段恒 `0x00` |
  | batch 溢出 | 段数超过 `MAX_FRAMES_PER_EVENT` → 返回 `Err(BatchFull)` 由调用方决定，不 panic |

- **验收**：`cargo test -p hid-translator`；拆帧总位移误差为 0（整除场景下）。
- **前置**：4.1。
- **风险**：
  - ⚠️ **为什么不直接交给固件钳位**：固件 `clamp_to_i8(1000) = 127`，手机光标只走 127px，**用户感知是「鼠标发飘/跟不上」**。这是必须在本阶段解决的体验问题，不是可选项。
  - `MAX_MOVE = 1016` 的取舍：单次 LL 钩子事件的位移超过 1016px 属异常（跨多显示器瞬移 / 超高 DPI + 极快甩动）。「丢弃超出部分」比「拆成几十帧堵住串口」更合理——后者在 460800 波特率下会造成明显延迟堆积。若阶段 6 实测手感不足，可调 `move_scale` 或增大 `MAX_FRAMES_PER_EVENT`。
  - 拆帧后**帧数变多**，串口带宽：8 帧 × 9 字节 = 72 字节/事件，460800bps 约 1.6ms，可接受；但若阶段 6 以 10ms 节奏发移动事件，需评估 coalescing（把 10ms 内的位移累积成一帧）——**本阶段只提供纯函数，节奏控制留给 `input-hook`**。
  - 滚轮 `delta` 方向：Windows 向前滚为正，HID Wheel 正值也是向前（Report Map `0x09,0x38` + Logical -127..127），**无需取反**；但要在测试里固化，避免阶段 6 凭感觉改。
- **状态**：✅ 已完成（2026-10-25）。
- **交付**：`hid-translator/src/mouse.rs`（新建模块）+ `lib.rs` 挂载/依赖。
  - `scale_clamp(dx,dy,scale) -> (i32,i32,u64)`：缩放→按 `MAX_MOVE=1016` 等比钳位，返回丢弃量。
  - `split_move` / `compute_segments`（`pub(crate)`，无堆分配）：`n=ceil(max/127)` 等比分步、每段钳 ±127（段数被 `max_split_segments` 压短时发生）。
  - `push_button`：`Left/Right/Middle → 0x01/0x02/0x04`；`X1/X2 → Err(())` 计 `dropped_unsupported`。
  - `push_wheel`：`delta/divisor` 取整 notch、钳到 **±127**（对称，负向钳 -127 而非 i8 下限 -128）、`notch==0` 不产帧。
  - `translate` 鼠标分支：`Move` 写 `mouse_move(0,seg_dx,seg_dy)`（buttons 恒 0）、`Button`/`Wheel` 走上述辅助。
  - `Stats` 新增 `split_dropped` 字段。
- **验收（全绿，`cargo test -p hid-translator` → 52 passed）**：单段/负值/127·128·-128 边界/1000·1016 八段/5000 钳位+`split_dropped==3984`/双轴(100,-67)/scale 2x·0.5x/段数上限2→(127,127)/左键 golden/右中掩码/X1X2 0帧/滚轮 120·-120·480·60·±12000·±100000/拖拽序列 5 帧且 MOVE buttons 恒 0/单次 5000 不越界。
- **两处实现裁定（已写进代码注释）**：
  1. `split_move` 返回类型用「固定数组 + 长度」而非规格示例的 `Vec<(i8,i8)>`——保持热路径零堆分配（与 `FrameBatch` 契约一致）；并额外导出 `pub fn split_move(...) -> Vec` 给测试/外部便利，内部 `compute_segments` 为唯一事实来源。
  2. 滚轮负向钳位到 **-127**（对称于 +127），不是 `i8` 下限 -128——否则 `delta=-100000` 会得到 -128，与规格「钳到 127」幅值语义不符。

---

## 4.5 消费键（媒体键）映射 CONSUMER，**默认关闭**

- **目标**：把媒体键 VK 映射到 Consumer Page usage 并**能编码**，但默认不产帧——因为固件侧 CONSUMER 尚未实现（会回 `NACK(ERR_UNSUPPORTED_CMD)`，见 phase3 §3.1 决策 6 / 附 2）。
- **操作**：
  1. 映射表（`keys.rs` 扩展）：`VK_MEDIA_PLAY_PAUSE(0xB3) → 0x00CD`、`VK_MEDIA_NEXT_TRACK(0xB0) → 0x00B5`、`VK_MEDIA_PREV_TRACK(0xB1) → 0x00B6`、`VK_MEDIA_STOP(0xB2) → 0x00B7`、`VK_VOLUME_MUTE(0xAD) → 0x00E2`、`VK_VOLUME_DOWN(0xAE) → 0x00EA`、`VK_VOLUME_UP(0xAF) → 0x00E9`。
  2. `map_vk` 返回 `KeyAction::Consumer(u)`；`Translator::translate` 在 `cfg.enable_consumer == false` 时**不产帧**（统计 `dropped_unsupported` 或单独 `dropped_consumer` 计数）。
  3. 文档注释写明启用条件：Report Map 加 Consumer Control collection + `CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS=4` + **手机忘记设备重配对**（phase3 附 2）。
- **单元测试清单（目标 ≥ 5）**：7 个媒体键 usage golden；`enable_consumer=false` → 0 帧；`=true` → 1 帧 `AA 06 02 CD 00 63`（Play/Pause，phase3 附 1 golden）；`consumer(0xFFFF)` 编码正确；usege 小端断言。
- **验收**：`cargo test -p hid-translator`；默认配置下媒体键**不产生任何串口流量**（可与阶段 5 的心跳日志对照验证）。
- **前置**：4.1、4.2。
- **风险**：
  - 现在打开开关只会得到一串 NACK 噪声。保留映射是为了阶段 6 需要媒体键时**只改一个 bool**，不必重新设计。
  - 消费键是「按下即触发」语义（无 UP），故 `Consumer` 分支在 `Key(Up)` 时**不产帧**（在测试里固化，避免将来误加）。
- **状态**：✅ 已完成（2026-10-25）。
- **交付**：`keys.rs` 加 7 个媒体 VK 常量 + `map_vk` 的 `Consumer` 分支；`lib.rs` `Stats` 加 `dropped_consumer`、`translate` 的 Consumer Down（默认关、计数）/Up（恒不产帧）分支、`enable_consumer` 文档注释写明启用三条件（固件加 Consumer collection + `MAX_RPTS=4` + 手机忘设备重配对）。
- **验收（全绿，`cargo test -p hid-translator` → 57 passed）**：7 个媒体键 usage golden（`map_vk`）；`enable_consumer=false` → 0 帧 + `dropped_consumer==1`（且 `dropped_unsupported` 不被污染）；`=true` → 1 帧 `AA 06 02 CD 00 63`（Play/Pause，phase3 附 1 golden）；`Consumer` Up 事件恒 0 帧；`consumer(0x00CD)/(0xFFFF)` 小端编码正确。
- **红线守住**：默认配置下媒体键**不产出任何串口流量**（可与阶段 5 心跳日志对照）；`hid-translator` 自身零额外依赖、零 warning。

---

## 4.6 `state-machine`：State / Event / Effect 定义

- **目标**：先把类型定义出来并编译通过；迁移逻辑与测试放 4.7。
- **操作**（`state-machine/src/lib.rs`）：
  1. 按 4.1 的契约建 `State` / `Event` / `Effect` / `Effects` / `Machine`：
     ```rust
     pub struct Machine { state: State, ble: BleLink }
     pub struct BleLink { pub connected: bool, pub encrypted: bool }
     impl Machine {
         pub const fn new() -> Self;                 // 初始 Disconnected
         pub fn state(&self) -> State;
         pub fn ble(&self) -> BleLink;
         pub fn is_capturing(&self) -> bool;         // state == Capturing
         pub fn handle(&mut self, e: Event) -> Effects;
     }
     ```
  2. **关键不变量（写进文档注释）**：
     - **BLE 连接状态是独立字段，不参与主状态迁移**（plan §5.2 原话「BLE 连接始终独立于捕获状态保持」）。`BleLink` 事件只更新字段 + 可能在 Capturing 下产出 `UpdateTray`，**不改 `state`**；
     - `UsbConnected` 只从 `Disconnected` 生效（其它状态下重复上报 = 幂等，无副作用）；
     - `UsbDisconnected` / `HeartbeatTimeout` 从**任何**状态回到 `Disconnected`；
     - 只有 `Capturing` 状态下输入事件才会被钩子转发——这是 `pc-remote`（阶段 7）判断「要不要发帧」的唯一依据，故 `is_capturing()` 必须准确。
  3. `Effects` 固定数组容量 **4**（见 4.1 风险）；提供 `as_slice()` 便于测试断言。
- **单元测试清单（本步 ≥ 3，主体在 4.7）**：`new()` 初始为 `Disconnected`；`Effects` 容量足以容纳「Capturing→Released」的 4 个 effect；`Effect` 可 `Debug + PartialEq`（测试可断言）。
- **验收**：`cargo build -p state-machine` + `cargo test -p state-machine` 通过。
- **前置**：4.1。
- **风险**：
  - ⚠️ 不要把 `BleLink{connected:false}` 当成「断开 USB」处理。BLE 掉线时手机可能只是暂时离开，回来还能继续用；USB 掉线才是真断开（COM 没了，帧发不出去），必须回 `Disconnected`。两者语义不同，混淆会导致「手机短暂离开后要重新按 K」。
  - `Effect` 里**不要放实际句柄**（如 `SerialPort`），只放意图；否则 crate 就被 Windows 绑定污染了。
- **状态**：✅ 已完成（2026-10-25）。
- **交付**：`state-machine/src/lib.rs` 实现 `Machine { state, ble: BleLink }` 与 `handle(&mut self, Event) -> Effects`，四条不变量全部落成代码：① `BleLink` 为独立字段，`Event::BleLink` 只更新字段、**不改 state**；② `UsbConnected` 仅从 `Disconnected` 生效、重复上报幂等；③ `UsbDisconnected`/`HeartbeatTimeout` 从任何态回 `Disconnected`；④ 仅 `Capturing` 转发输入。
- **迁移表关键裁定（已写进代码注释）**：`Effects` 容量 **4** 为硬上限——`Capturing→Released` 恰产 `DisableHooks/SendReleaseAll/ResetTranslator/UpdateTray` 四者；而从 `Capturing→Disconnected`（拔线/超时，COM 已不可达）**不产 `SendReleaseAll`**（设备自感断连），仅 `DisableHooks/ResetTranslator/StopHeartbeat/UpdateTray` 也是 4，避免溢出。
- **验收（全绿，`cargo test -p state-machine` → 7 passed）**：`new()` 初始 `Disconnected`+`ble` 未连；`Capture` 无 USB 被忽略；`BleLink` 不改主状态（含反复切换）；`UsbConnected` 重复幂等；`Capturing→Released` 恰 4 effect 且四类齐全。本 crate 零自身 warning（仅 `serial-protocol` 环境性告警）。
- **红线守住**：`Effect` 纯意图（无 `SerialPort` 等句柄），crate 零 Windows 依赖。
- 注：4×6 迁移矩阵逐格单测 + 两条 ⭐ 验收（`released_keeps_ble_link` / `re_capture_needs_no_repairing`）留待 **4.7**。

---

## 4.7 迁移矩阵全覆盖单测（含「释放后 BLE 保持、再 K 免重配对」）

- **目标**：把 4×6 的迁移矩阵**逐格写成断言**，其中 plan §5.2 与验收汇总表明确要求覆盖的两条必须是独立用例：**① 释放后 BLE 保持；② 再按 K 免重配对**。
- **迁移矩阵（附 3 有完整版）**：

  | 当前态 \ 事件 | `UsbConnected` | `UsbDisconnected`/`HeartbeatTimeout` | `Capture`(K) | `Release`(Q) | `BleLink{..}` |
  | --- | --- | --- | --- | --- | --- |
  | Disconnected | →ConnectedIdle | 不变 | 不变（无效） | 不变（无效） | 更新 ble 字段 |
  | ConnectedIdle | 不变（幂等） | →Disconnected | →Capturing | 不变（已释放） | 更新 ble 字段 |
  | Capturing | 不变（幂等） | →Disconnected | 不变（幂等） | →Released | 更新 ble 字段；**断→连**时补发 RELEASE_ALL |
  | Released | 不变（幂等） | →Disconnected | →Capturing | 不变（幂等） | 更新 ble 字段 |

- **操作**：
  1. 实现 `handle()`（纯 `match`，无 IO）；
  2. **Effects 规则**：
     - `→ConnectedIdle`：`[StartHeartbeat, UpdateTray(Idle)]`
     - `→Capturing`：`[EnableHooks, UpdateTray(Capturing)]`（**注意：没有 `SendReleaseAll`，也没有任何「重连/配对」类 effect**——这就是「免重配对」的可测证据）
     - `→Released`：`[DisableHooks, SendReleaseAll, ResetTranslator, UpdateTray(Released)]`（4 个，正好占满 Effects 容量）
     - `→Disconnected`：`[DisableHooks, StopHeartbeat, UpdateTray(Disconnected)]`；若从 `Capturing` 离开，额外 `ResetTranslator`（USB 已断，发不出 RELEASE_ALL，但本地状态必须清）
     - `BleLink` 断→连且当前 `Capturing`：`[SendReleaseAll, ResetTranslator]`（清对端可能残留的按键状态）
     - 无效/幂等事件：`Effects` 为空
- **单元测试清单（目标 ≥ 20）**：

  | 类别 | 用例 |
  | --- | --- |
  | 上表 20 格 | 每格一个 `#[test]`：断言 `state()` 与 `effects.as_slice()` 内容 |
  | ⭐ **释放后 BLE 保持** | `UsbConnected → Capture → Release` 后：`state()==Released` 且 **effects 中不含任何断开 BLE 的意图**、且 `ble` 字段保持 `{connected:true, encrypted:true}` |
  | ⭐ **再 K 免重配对** | 承接上条：再发 `Capture` → `state()==Capturing`，effects 恰好 `[EnableHooks, UpdateTray(Capturing)]`，**不含** `SendReleaseAll`、不含任何重连/配对项目 |
  | ⭐ **Q 在屏蔽中可达** | `Capturing` 下连续 `Release ×3` → 第一次生效、后两次幂等且 effects 为空（对应 plan §3.4「Q 必须在屏蔽中可达」） |
  | ⭐ **USB 断连触发清状态** | `Capturing` 下 `UsbDisconnected` → `Disconnected` 且 effects 含 `ResetTranslator`（防再接管时丢键） |
  | 心跳超时等价 | `HeartbeatTimeout` 与 `UsbDisconnected` 在每个状态下产生**完全相同**的 effects（表驱动断言） |
  | BLE 独立性 | 任意状态下发 `BleLink{false,false}` → `state()` 不变；发 `BleLink{true,true}` 也不变 |
  | BLE 断→连补发 | `Capturing` + 先 `BleLink{false,..}` 再 `BleLink{true,..}` → 后者 effects 含 `SendReleaseAll` |
  | 初始态 | `Machine::new()` → `Disconnected`、`is_capturing()==false`、`ble` 全 false |
  | 全路径遍历 | 随机/穷举 4 长度事件序列（≤ 6^4=1296 条）→ 从不 panic，且 `state()` 恒为四态之一 |
  | Effects 不溢出 | 任何迁移的 `effects.len() <= 4`（断言容量边界） |

- **验收**：
  ```bash
  cargo test -p state-machine      # 全绿
  ```
  两条 ⭐ 用例必须**独立存在且命名可读**（如 `released_keeps_ble_link` / `re_capture_needs_no_repairing`），便于阶段 8 回归时一眼定位。
- **前置**：4.6。
- **风险**：
  - ⚠️ 「免重配对」是**架构层面的承诺**，不是代码里能直接断言的东西（本 crate 根本不知道蓝牙）。可行的断言只能是「`Released → Capturing` 的 effects 里没有重连/配对类意图」+「BLE 字段未被清空」。这两条合起来就是「无需重新配对」在逻辑层的等价表述，要在注释里解释清楚，避免后人误以为测试写得不充分。
  - `Effects` 数组容量 4 若是硬上限，将来加 effect 会溢出。**建议**：`push` 溢出时返回 `Err` 并在测试里断言「任何迁移都不溢出」，将来加 effect 会立刻被测试抓住。
- **状态**：✅ 已完成（2026-10-25）。
- **交付**：`state-machine/src/lib.rs` 新增 30 个单测（4×6 矩阵 20 格逐格断言 + 10 个规格表/⭐ 用例），`cargo test -p state-machine` → **37 passed**（4.1/4.6 的 7 + 4.7 的 30，≥20 目标达成）。两条 ⭐ 验收独立命名：`released_keeps_ble_link` / `re_capture_needs_no_repairing`。
- **4.7 对 `handle()` 的两处 refinement（补全 4.6 未覆盖的矩阵格）**：
  1. **`Disconnected` 行 `UsbDisconnected/HeartbeatTimeout` 改为幂等空 effect**：已断开态再收断开/超时 → 直接 `return` 空 `Effects`（心跳本就未运行、无需 Stop，也不应再刷托盘）。原 4.6 实现会误发 `StopHeartbeat + UpdateTray(Disconnected)`，与矩阵「不变」语义不符；现与矩阵一致。
  2. **`Capturing` 行 `BleLink` 断→连补发**：`Capturing` 下 `BleLink` 由 `connected:false` 跃迁到 `true` 时，补发 `[SendReleaseAll, ResetTranslator]`（清对端残留按键状态），主状态仍不变（独立字段语义）。原 4.6 实现只更新字段、恒返回空，遗漏了矩阵该格的「断→连时补发 RELEASE_ALL」。
  - 两处 refinement 均不破坏 4.6 既有 5 测试（它们未触碰这两格），且 `Effects` 容量 4 不被触及（断→连补发仅 2 effect）。
- **验收（全绿）**：20 矩阵格逐格断言 `state()` + `effects.as_slice()`；⭐ `released_keeps_ble_link`（Release 后 `ble` 字段保持 `{connected:true,encrypted:true}`、effect 全为主状态意图）、⭐ `re_capture_needs_no_repairing`（再 K 的 effect 恰 `[EnableHooks, UpdateTray(Capturing)]`、不含 `SendReleaseAll`/心跳类、ble 未被清空）；`release_repeatable_while_capturing`（Q 在屏蔽中可达、后两次幂等）、`usb_disconnect_clears_capturing_state`（拔线含 `ResetTranslator`、不发 `SendReleaseAll`）；`ble_link_never_changes_main_state`、`capturing_ble_reconnect_reissues_release_all`、`heartbeat_timeout_equals_usb_disconnected`（表驱动每态效应相同）、`initial_state_is_disconnected_and_not_capturing`、`effects_never_exceeds_capacity`、`all_event_sequences_never_panic_and_state_valid`（穷举 6^4 序列不 panic、状态恒有效）。本 crate 零自身 warning（仅 `serial-protocol` 环境性告警）。

---

## 4.8 两 crate 联合：会话级场景测试（reset + RELEASE_ALL）

- **目标**：证明「translator 状态」与「machine 状态」在真实会话序列里**不会互相打架**——特别是「释放时本地按下集合必须清空，否则再接管时会丢键」这条跨 crate 的不变量。
- **操作**：
  1. 在 `hid-translator` 加 `Translator::reset()`（4.3 已完成）与公开只读视图 `mods_view()` / `pressed_view()`（仅供测试与阶段 7 诊断）；
  2. 在 `state-machine` 的 tests 之外，新建 `pc-app/tests/session.rs`（workspace 级集成测试，**同时依赖两个 crate + serial-protocol**）模拟完整会话：
     ```
     UsbConnected → Capture → [Ctrl down, C down, C up, Ctrl up] → Move(300,-200)
                  → Left down → Move(20,0)×3 → Left up → Release
                  → Capture（再接管）→ A down → A up
     ```
  3. 断言：
     - 第一次 Capture 后 `is_capturing()==true`，translator 产出 4 帧（Ctrl+C golden）；
     - `Release` 后 effects 含 `SendReleaseAll` + `ResetTranslator` → 编排层执行后 `translator.pressed_count()==0 && mods_view()==0`；
     - **再 Capture 后按 A 能正常产帧**（`AA 01 02 00 04 AD`）——若 reset 漏了，此处会因为「A 已在按下集合里」被去重吞掉，**这个用例就是防「再接管丢键」的回归锁**；
     - 整个会话的帧流可以被 `Decoder` 逐帧解回（用 `serial_protocol::Decoder` 回放全部帧，断言 0 错误）——顺带验证 translator 产出的每一帧都是协议合法的。
  4. 额外场景：`UsbDisconnected` 发生在「按住 Ctrl 未松开」时 → `ResetTranslator` 生效，再 `UsbConnected + Capture` 后按 A 仍正常产帧。
- **单元测试清单（目标 ≥ 6）**：上述 3 个主场景 + USB 断连场景 + 帧流 Decoder 回放 + 「未 reset 时确实会丢键」的**反向对照用例**（证明这条测试真的有效，不是空断言）。
- **验收**：`cargo test --workspace` 全绿；`cargo test --test session` 单独可见。
- **前置**：4.3、4.4、4.7。
- **风险**：
  - 集成测试放在 `pc-app/tests/` 需要 `pc-remote` 之外的 crate 暴露为 lib——两个都是 lib crate，直接可用；但要注意 workspace 根没有 `[package]`，需新建 `pc-app/tests/` 目录即可被 cargo 识别为**根包测试**？——⚠️ workspace 根无包时 `tests/` 不会自动被收集。**正解**：把集成测试放进其中一个 crate 的 `tests/` 目录（如 `hid-translator/tests/session.rs`，并在其 `[dev-dependencies]` 里加 `state-machine = { path = "../state-machine" }`）。dev-dependency 不污染正式依赖方向，符合 4.1 的依赖边界。
  - 反向对照用例（「不 reset 会丢键」）要写清楚是**刻意**的负向验证，否则后人看到「断言丢键」会以为是 bug。
- **状态**：✅ 已完成（2026-10-25）。
- **交付**：新建 `hid-translator/tests/session.rs`（workspace 级集成测试）+ `hid-translator/Cargo.toml` 加 `[dev-dependencies] state-machine`（不污染正式依赖方向，4.1 红线守住）。共 **7 个集成用例**（≥6 目标达成）：
  1. `session_full_capture_release_recapture`：忠实复刻主会话序列，断言 Ctrl+C 四帧逐字节 golden（`AA 01 02 01 00 A8`/`00 06 AF`/`00 06 AC`/`01 00 AB`）+ `Move(300,-200)` 拆 3 段 + 拖拽 5 帧 + Release 后 `pressed_count()==0 && mods_view()==0` + 再接管 A down/up golden（`AA 01 02 00 04 AD`/`02 02 00 04 AE`）。
  2. `released_then_recapture_clears_held_key`：⭐ 第一次捕获按 A 不松开即 Release → `ResetTranslator` 生效后 `pressed_count()==0` → 再接管按 A 仍产帧（「再接管丢键」回归锁）。
  3. `usb_disconnect_while_key_held_then_recapture`：按住 Ctrl 时 `UsbDisconnected` → effect 含 `ResetTranslator` → `mods_view()==0` → 重连 + 再接管按 A 仍产帧。
  4. `full_session_frames_decode_without_error`：把整个会话帧流（含 RELEASE_ALL 与拆帧段）逐字节喂 `serial_protocol::Decoder`，断言 0 错误、解出帧数 == 帧数、且含 RELEASE_ALL。
  5. `no_reset_drops_held_key_on_recapture`：刻意负向——模拟「缺陷编排层忘记 reset」，再接管按 A 被去重吞成 0 帧，证明回归锁 #2 不是空断言。
  6. `ctrl_c_frames_decode_to_exact_key_fields`：Ctrl+C 四帧经 Decoder 还原为精确 `(modifier,keycode)`，固化契约决策 5（C 帧 `modifier=0x00`）。
  7. `session_event_batch_never_exceeds_capacity`：`Move(100000,0)` 拆帧不越 `MAX_FRAMES_PER_EVENT`。
- **编排层模拟约定（写进测试注释）**：`apply_effects` 收到 `Effect::ResetTranslator` 即调 `translator.reset()`（其返回的 RELEASE_ALL 帧一并收集）；真实编排里 `SendReleaseAll` 与「清本地状态」同源（reset 既清本地又产帧），故只认 `ResetTranslator` 触发，避免重复发帧。
- **验收（全绿）**：`cargo test --workspace` 全绿，合计 **154** 用例（serial-protocol 49 + hid-translator 57 + state-machine 37 + session 7 + 骨架 crate 4×1：hotkey/input-hook/serial-com/tray 各 1，pc-remote 0），远超 4.9 ≥125 目标；`cargo test --test session` 单独可见 7 passed。`hid-translator`/`state-machine` 自身零 warning（仅 `serial-protocol` 环境性增量锁告警，重编译即消）。

---

## 4.9 全量 `cargo test` + 真机交叉验证 + 阶段判定

- **目标**：收口——全 workspace 测试全绿、零 Windows 依赖复核、并把 translator 产出的 hex **粘进 `send_frame.py` 在真实板子上复现一次**（可选但强烈建议，因为阶段 3 的设备侧工具链全是现成的）。
- **操作**：
  1. **全量测试**：
     ```bash
     cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
     cargo test --workspace                 # 目标：serial-protocol 49 + hid-translator ≥45 + state-machine ≥25 + session ≥6
     cargo clippy --workspace --all-targets # 无 error（warning 可视情况清理）
     cargo build --release -p hid-translator -p state-machine
     ```
  2. **零 Windows 依赖复核**：
     ```bash
     cargo tree -p hid-translator
     cargo tree -p state-machine
     ```
     两者依赖树里**只应出现 `serial-protocol`**。若出现 `windows` / `winapi` → 立刻回退到 4.1 修契约。
  3. **新增 `examples/dump_translation.rs`**（风格对齐 `serial-protocol/examples/dump_frames.rs`）：打印典型序列的 hex——Ctrl+C 四帧、`Move(1000,0)` 拆帧 8 段、`Move(300,-200)` 3 段、滚轮 `+1/-1`、左键 down/up、`reset()` 的 RELEASE_ALL、媒体键（开/关两种配置）。
  4. **真机交叉验证（可选但推荐，约 5 分钟）**：
     ```bash
     # ① 板子开 TX 自检模式（无需连手机即可看报告合成）
     ...python.exe firmware/serial_capture.py -Send "\T"
     # ② 把 dump_translation 输出的 hex 逐条发下去
     ...python.exe firmware/send_frame.py --hex "AA 01 02 01 00 A8" --hex "AA 01 02 00 06 AF" ... --log 2
     # ③ 设备侧日志应出现对应报告：
     #    keyboard report: mod=0x01 kc=[06 00 00 00 00 00]        ← Ctrl+C
     #    mouse report ... dx=+125 ×8                              ← 拆帧（固件侧不钳位，说明 PC 端拆对了）
     #    mouse report ... buttons=0x01 dx=+20 ×3 → buttons=0x00   ← 拖拽
     ```
     ⚠️ 跑脚本前**先关 `idf.py monitor`**（COM3 独占）；验证完用 `\T` 关掉自检模式。
     这一步的意义：把「纯逻辑正确」延伸到「固件也这么理解」，在阶段 6 之前就把翻译层的语义分歧暴露掉。
- **验收（阶段 4 判定）**：

  | 项 | 标准 |
  | --- | --- |
  | `cargo test --workspace` | 全绿，0 failed（用例数 ≥ 125） |
  | 零 Windows 依赖 | `cargo tree` 两 crate 只有 `serial-protocol` |
  | golden 一致 | translator 产出 hex 与 phase3 附 1 逐字节一致（Ctrl+C / MOVE / BTN / WHEEL / RELEASE_ALL） |
  | ⭐ 迁移矩阵 | 「释放后 BLE 保持」「再 K 免重配对」两条独立用例通过 |
  | 真机交叉（可选） | 设备侧日志复现 translator 的帧序列 |

- **前置**：4.1–4.8 全部完成。
- **风险**：
  - `cargo clippy` 在 1.99.1 上可能对 `match` 穷举、`too_many_arguments` 之类给 warning；**不要为了消 warning 改语义**（尤其别把显式 golden 断言改成循环）。
  - 真机交叉验证时若出现 `dropped ... not connected`，说明 TX 自检模式没开（或已连手机但门控未过）——用 `\i` 诊断命令确认。
- **状态**：✅ 已完成（2026-10-25）。
- **交付**：
  1. `cargo test --workspace` 全绿，合计 **154** 用例（serial-protocol 49 + hid-translator 57 + state-machine 37 + session 7 + 骨架 crate 4×1：hotkey/input-hook/serial-com/tray 各 1，pc-remote 0），远超 ≥125 目标；0 failed。
  2. `cargo clippy --workspace --all-targets`：本阶段代码（`hid-translator`）**零自身 warning**；骨架 crate（tray/input-hook/hotkey/serial-com）的 placeholder warning 不在阶段 4 范围，未触碰。clippy 组件原为 toolchain 缺失，已 `rustup component add clippy` 补齐。
  3. `cargo build --release -p hid-translator -p state-machine`：Finished，release 产物可用。
  4. `cargo tree`：两 crate **仅 `serial-protocol`**（零 Windows 依赖，红线守住）；`state-machine` 仅出现在 `hid-translator` 的 `[dev-dependencies]`（集成测试用，不污染正式方向）。
  5. 新建 `hid-translator/examples/dump_translation.rs`（对齐 `serial-protocol/examples/dump_frames.rs` 风格）：打印 Ctrl+C 四帧 / `Move(1000,0)` 8 段 / `Move(300,-200)` 3 段 / 滚轮 ±1 / 左键 down-up / `reset()` 的 RELEASE_ALL / 媒体键（开·关）。运行输出与 phase3 附 1 golden **逐字节一致**（如 Ctrl+C `AA 01 02 01 00 A8 … AB`、拆帧每段 `AA 03 05 00 7D 00 00 00 D1`、RELEASE_ALL `AA 07 00 AD`、媒体开 `AA 06 02 CD 00 63`），可直接粘进 `firmware/send_frame.py --hex` 做设备侧验证。
  6. **软件侧协议合法性交叉验证**：4.8 的 `full_session_frames_decode_without_error` 已用 `serial_protocol::Decoder` 对整段会话帧流逐帧回放、断言 0 错误；结合本步 golden 字节对照，构成完整的「纯逻辑正确 → 协议合法 → 字节一致」闭环。
- **真机交叉验证（可选，硬件/环境依赖，留给用户执行）**：需 ESP32 在 COM3 且先关闭 `idf.py monitor`（COM3 独占）。命令序列：
  ```bash
  # ① 板子开 TX 自检模式（无需连手机即可看报告合成）
  ...python.exe firmware/serial_capture.py -Send "\T"
  # ② 把 dump_translation 输出的 hex 逐条发下去
  ...python.exe firmware/send_frame.py --hex "AA 01 02 01 00 A8" --hex "AA 01 02 00 06 AF" ... --log 2
  # ③ 设备侧日志应出现：keyboard report: mod=0x01 kc=[06 00 00 00 00 00]（Ctrl+C）；
  #    mouse report ... dx=+125 ×8（拆帧，固件不钳位说明 PC 端拆对了）；buttons=0x01 dx=+20 ×3 → buttons=0x00（拖拽）
  # ④ 验证完用 \T 关掉自检模式
  ```
  本步未自主硬跑（避免 COM3 与 idf monitor 冲突）；软件侧已用 Decoder 回放 + golden 对照覆盖等价断言。

---

## 附 1：VK → HID keycode 映射速查（golden，`map_vk` 的断言依据）

> HID Usage ID 取 **Keyboard/Keypad Page (0x07)**。下表即 `hid-translator` 单测的 golden。

| 分组 | Windows VK | HID keycode |
| --- | --- | --- |
| 字母 | `A(0x41) … Z(0x5A)` | `0x04 … 0x1D` |
| 数字 | `1(0x31) … 9(0x39)`、`0(0x30)` | `0x1E … 0x26`、`0x27` |
| 基础 | `Enter 0x0D` / `Esc 0x1B` / `Backspace 0x08` / `Tab 0x09` / `Space 0x20` / `CapsLock 0x14` | `0x28 / 0x29 / 0x2A / 0x2B / 0x2C / 0x39` |
| 符号 | `OEM_1 BA`(;) / `OEM_PLUS BB`(=) / `OEM_COMMA BC`(,) / `OEM_MINUS BD`(-) / `OEM_PERIOD BE`(.) / `OEM_2 BF`(/)| `0x33 / 0x2E / 0x36 / 0x2D / 0x37 / 0x38` |
| 符号续 | `OEM_3 C0`(\`) / `OEM_4 DB`([) / `OEM_5 DC`(\\) / `OEM_6 DD`(]) / `OEM_7 DE`(') | `0x35 / 0x2F / 0x31 / 0x30 / 0x34` |
| F 键 | `F1 0x70 … F12 0x7B` | `0x3A … 0x45` |
| F 键续 | `F13 0x7C … F24 0x87` | `0x68 … 0x73` |
| 编辑区 | `Insert 2D` / `Home 24` / `PageUp 21` / `Delete 2E` / `End 23` / `PageDown 22` | `0x49 / 0x4A / 0x4B / 0x4C / 0x4D / 0x4E` |
| 方向 | `Right 27` / `Left 25` / `Down 28` / `Up 26` | `0x4F / 0x50 / 0x51 / 0x52` |
| 小键盘 | `NumLock 90` / `DIVIDE 6F` / `MULTIPLY 6A` / `SUBTRACT 6D` / `ADD 6B` / `Enter(ext) 0D` | `0x53 / 0x54 / 0x55 / 0x56 / 0x57 / 0x58` |
| 小键盘续 | `NUMPAD1 61 … NUMPAD9 69` / `NUMPAD0 60` / `DECIMAL 6E` | `0x59 … 0x61 / 0x62 / 0x63` |
| 其它 | `Apps 5D` | `0x65` |

**修饰键（8 位掩码，与 `serial_protocol::modifier` 常量逐项对齐）**

| VK | 掩码 | 常量 |
| --- | --- | --- |
| `VK_CONTROL 0x11` / `VK_LCONTROL A2` | `0x01` | `LCTRL` |
| `VK_SHIFT 0x10` / `VK_LSHIFT A0` | `0x02` | `LSHIFT` |
| `VK_MENU 0x12` / `VK_LMENU A4` | `0x04` | `LALT` |
| `VK_LWIN 5B` | `0x08` | `LGUI` |
| `VK_RCONTROL A3` | `0x10` | `RCTRL` |
| `VK_RSHIFT A1` | `0x20` | `RSHIFT` |
| `VK_RMENU A5` | `0x40` | `RALT` |
| `VK_RWIN 5C` | `0x80` | `RGUI` |

**不转发清单**（`Unsupported`）：`VK_LWIN/VK_RWIN`（`cfg.forward_gui=false` 时）、`VK_SNAPSHOT 2C`、`VK_PAUSE 13`、`VK_SCROLL 91`、`VK_NUMLOCK 90`、`VK_CAPITAL 14`。

**消费键（4.5，默认关闭）**：`MEDIA_PLAY_PAUSE B3 → 0x00CD`、`MEDIA_NEXT_TRACK B0 → 0x00B5`、`MEDIA_PREV_TRACK B1 → 0x00B6`、`MEDIA_STOP B2 → 0x00B7`、`VOLUME_MUTE AD → 0x00E2`、`VOLUME_DOWN AE → 0x00EA`、`VOLUME_UP AF → 0x00E9`。

---

## 附 2：`hid-translator` 输出帧序列 golden（与 phase3 附 1 同源）

| 输入序列 | 输出帧（hex，逐字节） |
| --- | --- |
| `A down` | `AA 01 02 00 04 AD` |
| `A up` | `AA 02 02 00 04 AE` |
| **Ctrl+C**：`Ctrl down / C down / C up / Ctrl up` | `AA 01 02 01 00 A8` / `AA 01 02 00 06 AF` / `AA 02 02 00 06 AC` / `AA 02 02 01 00 AB` |
| `Move(10, 0)` | `AA 03 05 00 0A 00 00 00 A6` |
| `Move(1000, 0)`（拆 8 段） | 8 × `AA 03 05 00 7D 00 00 00 <CHK>`（dx=125） |
| `Move(300, -200)`（拆 3 段） | 3 × dx=+100, dy=-67 |
| `Left down` / `Left up` | `AA 04 02 01 01 AC` / `AA 04 02 01 00 AD` |
| `Wheel(120)` / `Wheel(-120)` | `AA 05 01 01 AF` / `AA 05 01 FF 51` |
| `reset()` | `AA 07 00 AD` |
| `Play/Pause`（`enable_consumer=true`） | `AA 06 02 CD 00 63` |

> 用法：这些 hex 可直接粘进 `firmware/send_frame.py --hex "..."` 做真机交叉验证（4.9）。
> ⚠️ 所有普通键帧的 modifier 字节**恒为 `0x00`**；修饰键帧的 keycode 字节**恒为 `0x00`**（契约决策 5）。

---

## 附 3：状态迁移矩阵全表（`state-machine` 单测的逐格依据）

| 当前态 \ 事件 | `UsbConnected` | `UsbDisconnected` / `HeartbeatTimeout` | `Capture`(K) | `Release`(Q) | `BleLink{..}` |
| --- | --- | --- | --- | --- | --- |
| **Disconnected** | →ConnectedIdle<br>`[StartHeartbeat, UpdateTray(Idle)]` | 不变 `[]` | 不变 `[]` | 不变 `[]` | 更新 ble `[]` |
| **ConnectedIdle** | 不变 `[]` | →Disconnected<br>`[DisableHooks, StopHeartbeat, UpdateTray(Disconnected)]` | →Capturing<br>`[EnableHooks, UpdateTray(Capturing)]` | 不变 `[]` | 更新 ble `[]` |
| **Capturing** | 不变 `[]` | →Disconnected<br>`[DisableHooks, StopHeartbeat, ResetTranslator, UpdateTray(Disconnected)]` | 不变 `[]`（幂等） | →Released<br>`[DisableHooks, SendReleaseAll, ResetTranslator, UpdateTray(Released)]` | 更新 ble；**断→连**<br>`[SendReleaseAll, ResetTranslator]` |
| **Released** | 不变 `[]` | →Disconnected<br>`[DisableHooks, StopHeartbeat, UpdateTray(Disconnected)]` | →Capturing<br>`[EnableHooks, UpdateTray(Capturing)]` ⭐ | 不变 `[]` | 更新 ble `[]` |

⭐ = plan 验收项「释放后 BLE 保持、再 K 免重配对」的落点：`Released → Capturing` 的 effects 只有 `[EnableHooks, UpdateTray(Capturing)]`，**不含任何重连/配对/断开 BLE 的意图**，且 `ble` 字段在整个过程中不被改动。

---

## 附 4：与计划书其它阶段的衔接

- **阶段 5（`serial-com`）**：用 `serial-protocol::Decoder` 解析上行 PONG/NACK；把 PONG 的 status 位翻译成 `Event::BleLink{connected, encrypted}` 喂给 `state-machine`；PING 无回应 → `Event::HeartbeatTimeout`。「捕获中收到 `NACK(KBD_FULL)`」时，编排层应触发 `Translator::reset()` + 发 `RELEASE_ALL` 复位两端（这条对策在阶段 7 落实，本阶段已在 4.3 提供 `reset()`）。
- **阶段 6（`input-hook` + `hotkey`）**：
  - 钩子线程把 `WH_KEYBOARD_LL` 的 `vkCode + flags(KF_EXTENDED) + LLKHF_UP` 包装成 `InputEvent::Key{..}` 交给 `Translator::translate`，把产出的 `FrameBatch` 逐帧写串口；`is_capturing()==true` 时钩子 `return 1` 屏蔽。
  - **`Q` 必须在钩子内部识别**（plan §3.4）——对应 `Event::Release`；`K` 走 `RegisterHotKey`（`hotkey` crate）→ `Event::Capture`。
  - **down→up 间隔 ≥ 30ms**（phase1 时序坑）：由 `input-hook` 保证，translator 不持有时间源。
  - 鼠标移动建议 10–20ms 一次 coalesce；单事件位移 >127 的部分由 translator 拆帧（4.4），**不要指望固件钳位**。
- **阶段 7（`tray` + `pc-remote`）**：`pc-remote` 的消息循环 = 把 `Machine::handle()` 返回的 `Effects` 逐个兑现（`EnableHooks` → 装载钩子；`SendReleaseAll` → 编码并发串口；`ResetTranslator` → `translator.reset()`；`UpdateTray` → 换图标）。这是本阶段「Effect 只是意图」设计的兑现点。
- **阶段 8**：`Config.move_scale` / `forward_gui` / `enable_consumer` / `wheel_divisor` 进配置文件；`enable_consumer=true` 需同时改固件 Report Map + `CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS=4` + **手机忘记设备重配对**（phase3 附 2）。X1/X2 侧键同理（当前 Report Map buttons 仅 3 位）。
- **2.6 / 3.8 遗留手机侧验收**：在阶段 7–8 一次性闭环；本阶段不因它阻塞（4.9 的真机交叉验证用 **TX 自检模式 `\T`**，不需要手机）。

---

## 附 5：本机环境备忘（阶段 4）

| 项目 | 值 |
| --- | --- |
| Rust 工具链 | **cargo 1.99.1 / rustc 1.99.1**（stable，`cargo` 在 PATH 中可直接用） |
| Rust 工作区 | `C:\Users\rachuawei\WorkBuddy\zkey\pc-app`（8 crate workspace，resolver=2） |
| 现有测试基线 | `serial-protocol` **49 passed / 0 failed**（阶段 3.7 后） |
| 目标用例规模 | `hid-translator` ≥45、`state-machine` ≥25、session 集成 ≥6 → workspace 合计 ≥125 |
| Python（pyserial，真机交叉验证用） | `C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env\Scripts\python.exe` |
| 在板固件 | `hid_keyboard.bin = 0x7fb00`（阶段 3 末），`HID_REPORT_ID_PREFIX=0`，键盘/鼠标共用门控 |

**必须记住的约定：**

1. 两个 crate **零 Windows 依赖**，只用 `vk: u16` 常量（4.1/4.9 用 `cargo tree` 复核）。
2. `hid-translator` 只调 `serial-protocol` 的**类型化构造函数**，绝不手搓协议字节；普通键帧恒 `key_down_plain` / `key_up_plain`（modifier 语义陷阱，阶段 3.7 实测踩过）。
3. 鼠标位移 **PC 端拆帧**（上限 8 段 ×127 = 1016/事件），固件侧只会钳位到 ±127 并丢距离。
4. 固件鼠标 Report Map 的 buttons 只有 **3 位**（左/右/中 + 5 位 padding）→ **X1/X2 侧键不转发**。
5. `state-machine` 只产 `Effect` 意图，不执行任何动作；BLE 状态是独立字段，不参与主状态迁移。
6. 真机交叉验证前先关 `idf.py monitor`（COM3 独占），并用串口 `\T` 开 TX 自检模式（无需手机即可看报告合成）；验证完记得关掉。
