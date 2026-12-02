# 阶段 3：串口协议帧（`serial-protocol` crate + 固件 `cdc_rx` 帧解析）· 单步分解（phase3）

> 来源：`docs/plan.md` 第 6 节「阶段 3：串口协议帧」+ §4.2（串口指令协议）+ §5.1（`serial-protocol` crate）
> 版本：v1.0　|　日期：2026-10-24
> 说明：本文件将「阶段 3」拆解为 **9 个可独立验证的单步**。每步给出目标、具体操作、验收命令、前置依赖与本机实测要点，便于逐条执行、逐条打勾。
> 前置：阶段 2 的 2.1–2.5 已完成并在板（键鼠组合 Report Map + `hid_send_key/mouse` 可用）；2.6 手机验收已按 §2.8 决议**延后至阶段 7–8 端到端**，本阶段不因它阻塞。

---

## 3.0 总览

阶段 3 把 1.7/2.4 的**临时 ASCII 人工通道**升级为 plan §4.2 定义的**二进制帧协议**，并在 PC 端（Rust `serial-protocol` crate）与固件端（`cdc_rx`）按**同一份规格**各自实现，形成「协议单一事实来源在 Rust crate、固件侧同规格实现、两端用 golden 字节互验」的格局。

本阶段**三项核心语义变化**（相比阶段 1/2，务必先理解再动手）：

1. **键盘从「一体式按键」变为「状态位图」**。阶段 1.5 的 `hid_send_key(mod, kc)` 内部是「按下 → 保持 100ms → 抬起」；而帧协议下 `KEY_DOWN` / `KEY_UP` 是**两个独立事件**，固件必须维护「当前按下的键集合 + modifier 位图」，每次状态变化发一份 8 字节报告。否则组合键（Ctrl+C）无法工作，长按语义也会丢。
2. **鼠标按键也要维护位图**（`MOUSE_BTN` 带 state），位移与按键解耦（拖拽 = `BTN down` 后连发 `MOVE`）。
3. **同一条 COM3 上要同时跑「二进制帧」与「ESP_LOG 文本」**。PC 端解析必须能在日志文本流里可靠还原帧；固件侧收到第一帧后可自动降噪（降日志等级）——本阶段给出两套手段，见 3.1 / 3.7。

| 单步  | 一句话目标                                       | 关键验收                                          | 技术栈        |
| --- | ------------------------------------------ | --------------------------------------------- | ---------- |
| 3.1 | 冻结帧协议规格（CMD 集 / CHK / 边界 / 错误码）                 | 规格写入 crate 文档注释，双方一致                          | 协议设计       |
| 3.2 | 实现 `serial-protocol` crate + `cargo test` | `cargo test -p serial-protocol` 全绿（≥20 用例）     | Rust 纯逻辑   |
| 3.3 | PC 端原型：二进制发帧脚本 `send_frame.py`               | 脚本能发 `KEY_DOWN A` 并在固件日志看到分派                   | Python/pyserial |
| 3.4 | 固件 `cdc_rx` 帧解析状态机（含 ASCII 调试双模）            | 粘包 3 帧 → 3 次分派；坏 CHK → 回 NACK                 | ESP-IDF/C  |
| 3.5 | 键盘 DOWN/UP 状态位图（6KRO + 组合键）                 | `Ctrl`+`C` 同帧报告 modifier=0x01 kc=0x06         | ESP-IDF/C  |
| 3.6 | 鼠标 MOVE/BTN/WHEEL 分派 + 按键位图                  | 拖拽序列（BTN down + MOVE×N + BTN up）日志正确          | ESP-IDF/C  |
| 3.7 | 编译、烧录 + 设备侧验证（PING/PONG、粘包、坏帧、边界）           | 日志清单全绿；golden 字节与 Rust 单测逐字节一致                | 全链路（设备侧）   |
| 3.8 | 手机端人工验收（与 2.6 共因）                           | 发 `KEY_DOWN A` → 手机出 `A`；`MOUSE_MOVE` → 光标移动   | 全链路（手机侧）   |
| 3.9 | 阶段 3 完成判定（Check Matrix）                     | 上表 + plan 验收项闭环                               | —          |

> 验收汇总：本阶段全部完成 ⟺ plan 验收汇总表阶段 3 标准满足——**`serial-protocol` `cargo test` 全绿；PC 串口指令 → 手机响应**（`KEY_DOWN A` 出 `A`、`MOUSE_MOVE` 光标移动）。
> ⚠️ 其中「手机响应」一条与阶段 2.6 是**同一根因**：若手机侧仍不通（情况 B），按 §2.8 决议**登记入阶段 7–8 验收清单，不阻塞本阶段判定与阶段 4 开工**。
>
> **当前进度（2026-10-24）**：
> - **3.1–3.7 全部完成，阶段 3 设备侧闭环 ✅ 12/12**（`firmware/test_3_7.py` 一条命令跑完）。
> - 在板固件：`hid_keyboard.bin = 0x7fb00`（523008 B，app 分区余 50%）。
> - 两个实测坑已订正入文档：① 上行帧必须 `fsync(STDOUT_FILENO)`（`fflush` 无效）；② `KEY_DOWN/UP` 的 modifier 语义（普通键帧 `mod=0x00`）。
> - 3.7 新增两个设备侧手段：**TX 自检模式 `\T`**（无手机也能验证报告合成）与 **`test_3_7.py`**（12 条自动判定）。
> - **下一步 3.8（手机侧）**：与 2.6 同根因，按 §2.8 决议并入阶段 7–8，不阻塞阶段 4 开工。

---

## 3.1 冻结帧协议规格（单一事实来源）

- **目标**：在写任何代码前，把帧格式、CMD 集、校验算法、边界、错误码一次性定死，写进 `serial-protocol/src/lib.rs` 的 crate 文档注释（**这就是契约本体**），固件侧 3.4 严格照抄。
- **规格（本阶段正式冻结，后续阶段只增不改）**：

  ```
  帧结构:  0xAA | CMD | LEN | PAYLOAD[LEN] | CHK
  CHK = XOR(0xAA, CMD, LEN, PAYLOAD[0..LEN])     // 含 sync、含 LEN，不含 CHK 自身
  MAX_PAYLOAD = 8        // MOUSE_MOVE 最大 5 字节，留余量
  MAX_FRAME   = 12       // 4 + 8
  LEN > MAX_PAYLOAD  → 非法帧（回 NACK LEN_TOO_LONG）
  多字节字段一律小端（LE）
  ```

  | CMD | 名称 | 方向 | PAYLOAD | 阶段 3 是否实现 |
  | --- | --- | --- | --- | --- |
  | `0x01` | KEY_DOWN | PC→DEV | `modifier(1) + keycode(1)` | ✅ |
  | `0x02` | KEY_UP | PC→DEV | `modifier(1) + keycode(1)` | ✅ |
  | `0x03` | MOUSE_MOVE | PC→DEV | `buttons(1) + dx(int16) + dy(int16)` | ✅ |
  | `0x04` | MOUSE_BTN | PC→DEV | `mask(1) + state(1)`（state: 1 按下 / 0 抬起） | ✅ |
  | `0x05` | WHEEL | PC→DEV | `delta(int8)` | ✅ |
  | `0x06` | CONSUMER | PC→DEV | `usage(uint16)` | ⬜ **编码实现、固件回 NACK**（需 MAX_RPTS≥4，见附 2） |
  | `0x07` | RELEASE_ALL | PC→DEV | 空 | ✅ 本阶段新增扩展（防卡键，阶段 6/7 用） |
  | `0x08` | WHEEL_H | PC→DEV | `delta(int8)` | ✅ **阶段 8 新增**：横向滚轮（HID AC Pan，对应触控板两指左右滑动） |
  | `0x7C` | NACK | DEV→PC | `err(1) + orig_cmd(1)` | ✅ 本阶段新增扩展 |
  | `0x7E` | PING | PC→DEV | 空 | ✅ |
  | `0x7F` | PONG | DEV→PC | `status(1)`：bit0=connected，bit1=encrypted | ✅ |

  NACK 错误码：`0x01` UNKNOWN_CMD / `0x02` BAD_CHKSUM / `0x03` LEN_TOO_LONG / `0x04` UNSUPPORTED_CMD（如 CONSUMER 未启用）/ `0x05` KBD_FULL（6 键槽满）。

- **关键设计决策（务必遵守，不要中途摇摆）**：
  1. **不做字节转义（stuffing）**。payload 里出现 `0xAA`（如 `dx=170`）不需要转义——接收端靠 `LEN` 定位帧尾、靠 `CHK` 确认，只有**失同步后才需要重新扫描**。
  2. **校验失败只丢弃 1 字节（sync 字节）后继续扫描**，禁止丢弃整段缓冲。否则噪声会把后面紧随的真帧一起吃掉，表现为「偶发丢键」。
  3. **CMD 集合封闭**：未知 CMD 直接判协议错误并回 NACK，不让上层拿到语义不明的帧（Rust 侧与 C 侧一致）。
  4. **RELEASE_ALL 是新增扩展**（plan §4.2 未列）：用于阶段 6 按 `Q` 释放、USB 断连、程序退出时清空键鼠状态，杜绝「卡键（手机上一键一直按着）」。
  5. **`KEY_DOWN/UP` 的 modifier 字段 = 该帧涉及的修饰键位掩码**（非全局修饰键状态），故**只有修饰键自身的 DOWN/UP 帧才带它，普通键帧一律 `mod=0x00`**：按 Ctrl 发 `KEY_DOWN(0x01,0x00)`、松 Ctrl 发 `KEY_UP(0x01,0x00)`，而 Ctrl 按住期间按/放 C 都发 `KEY_DOWN/UP(0x00,0x06)`；固件侧做 `|=` / `&=~`。
     ⚠️ **阶段 3.7 实测发现的契约缺陷**：附 1 旧 golden 曾把 C 帧写成 `mod=0x01`（看似「带上当前按住的 Ctrl」），但 `&=~` 语义下松 C 时会把 Ctrl 一起清掉——实测 `KEY_UP C` 后报告变成 `mod=0x00` 而非 `mod=0x01`，Ctrl+C 与「按住 Ctrl 连打多个字母」都会失效。已按本条统一修正 golden 表、`send_frame.py` 与 `test_3_7.py`。
  6. **CONSUMER(0x06) 本阶段只编码不实现**：加它需要在 Report Map 里加 Consumer Control collection 且 `CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS` 提到 ≥4（当前默认 3 已占满），属于**改 Report Map = 必须重新配对**，在 2.6 未闭环时风险不划算 → 留到阶段 6 需要媒体键时再做（附 2）。
- **操作**：
  1. 把上表 + CHK 定义 + 6 条决策写进 `pc-app/serial-protocol/src/lib.rs` 顶部 `//!` 文档注释（**契约本体**）。
  2. 把同一份规格写进本文件「附 1：帧协议规格速查」，并附上 golden 字节表（已用脚本核验 XOR）。
  3. 协议一旦改动，**必须同时改三处**：crate 文档注释、附 1 表、固件 `cdc_rx.h` 的常量宏。
- **验收**：规格表与附 1 golden 表一致；Rust 与 C 两侧常量逐项对照无歧义（sync / CMD 值 / MAX_PAYLOAD / CHK 算法 / NACK 码）。
- **前置**：阶段 2 的 2.1–2.5。
- **风险**：
  - ⚠️ CHK 是否包含 sync 与 LEN 是最容易两侧写歪的地方 → 两侧都必须有 golden 单测/日志断言（3.2 与 3.7 互验）。
  - payload 字节序：dx/dy/usage 一律 **LE**；PC 端 `to_le_bytes()`，C 端手工 `buf[i]=v&0xFF; buf[i+1]=v>>8`。
- **状态**：✅ **完成（2026-10-24）**。
  - 契约已写入 `pc-app/serial-protocol/src/lib.rs` 顶部 `//!` 文档注释（帧结构 / CMD 表 / 错误码 / 决策），即**单一事实来源**；
  - 本文件与「附 1 golden 表」同步落定，MCU 侧常量集中在 `cdc_rx.h`（3.4 建）；
  - 三处同步清单已写入 crate 文档注释首屏。
  - 🩹 **3.7 订正**：新增**第 6 条决策（`KEY_DOWN/UP` 的 modifier 语义）**并修正附 1 golden 中
    `KEY_DOWN C` / `KEY_UP C` 两行（`01 06 AE/AD` → `00 06 AF/AC`），crate / `send_frame.py` /
    `test_3_7.py` 同步。起因见 §3.7 状态栏「第二个坑」。

---

## 3.2 实现 `serial-protocol` crate（encode / decode / XOR）+ `cargo test`

- **目标**：纯逻辑 crate（**零依赖、零 Windows API**，Linux/macOS 也能 `cargo test`）：帧 encode、流式 decode 状态机、XOR 校验、边界/坏帧/粘包处理、类型化构造辅助。**`cargo test` 全绿（≥20 用例）**。
- **操作**（`pc-app/serial-protocol/src/lib.rs`，可拆 `frames.rs` / `decoder.rs` / `error.rs`，`lib.rs` re-export）：

  ```rust
  // ---- 常量（与 3.1 冻结规格严格一致）----
  pub const SYNC: u8 = 0xAA;
  pub const MAX_PAYLOAD: usize = 8;
  pub const MAX_FRAME: usize = MAX_PAYLOAD + 4;

  #[derive(Clone, Copy, PartialEq, Eq, Debug)]
  pub enum Cmd { KeyDown = 0x01, KeyUp = 0x02, MouseMove = 0x03,
                 MouseBtn = 0x04, Wheel = 0x05, Consumer = 0x06,
                 ReleaseAll = 0x07, Nack = 0x7C, Ping = 0x7E, Pong = 0x7F }

  pub struct Frame { pub cmd: Cmd, pub len: usize, pub payload: [u8; MAX_PAYLOAD] }

  // ---- 编码：写入调用方 buffer，返回帧长（无 alloc）----
  pub fn encode(cmd: Cmd, payload: &[u8], out: &mut [u8]) -> Result<usize, ProtoError>;
  pub fn checksum(bytes: &[u8]) -> u8;           // XOR(含 sync/cmd/len/payload)

  // ---- 类型化构造（阶段 4/6 直接用，避免各处手搓字节）----
  pub fn key_down(modifier: u8, keycode: u8)   -> [u8; MAX_FRAME];   // 返回 (buf, len)?
  pub fn key_up(modifier: u8, keycode: u8)     -> (usize, [u8; MAX_FRAME]);
  pub fn mouse_move(buttons: u8, dx: i16, dy: i16) -> (usize, [u8; MAX_FRAME]);
  pub fn mouse_btn(mask: u8, pressed: bool)    -> (usize, [u8; MAX_FRAME]);
  pub fn wheel(delta: i8)                      -> (usize, [u8; MAX_FRAME]);
  pub fn release_all() / pub fn ping()         -> (usize, [u8; MAX_FRAME]);
  // 多字节字段一律 to_le_bytes()

  // ---- 流式解码：逐字节喂，粘包/噪声/截断全靠它 ----
  pub struct Decoder { /* WAIT_SYNC / WAIT_CMD / WAIT_LEN / WAIT_PAYLOAD / WAIT_CHK */ }
  impl Decoder {
      pub const fn new() -> Self;
      pub fn push(&mut self, b: u8) -> Result<Option<Frame>, ProtoError>;
      pub fn reset(&mut self);
  }

  pub enum ProtoError { BadChecksum, LenTooLong{u8}, UnknownCmd(u8), ... }
  ```

- **单元测试清单（目标 ≥20 个 `#[test]`，全部 `#[cfg(test)]`）**：

  | 类别 | 用例 |
  | --- | --- |
  | 编码 golden（8+） | 每类 CMD 逐字节比对附 1 的 golden 串（PING / KEY_DOWN A / KEY_UP A / MOUSE_MOVE dx=+10 / MOUSE_BTN 按下·抬起 / WHEEL +1 / CONSUMER / RELEASE_ALL / PONG / NACK） |
  | 往返（3） | 每类 CMD `encode → Decoder::push 全部字节 → 解回同 cmd+payload`；空 payload（PING）；最长 payload（5B） |
  | 粘包 | 两帧（KEY_DOWN A + KEY_UP A）、三帧连发 → push 流依次得到 2/3 个 `Some(Frame)` |
  | 噪声 | `垃圾字节 + 完整帧` → 得到 1 帧；`0xAA 0xAA + 真帧` → 得到 1 帧（验证只丢 1 字节重扫） |
  | 坏帧与恢复 | 改 CHK → `Err(BadChecksum)`；**紧随其后的真帧仍能解出**（关键！） |
  | 结构错误 | LEN=9（>MAX_PAYLOAD）→ `Err(LenTooLong)` 并能恢复；未知 CMD `0x99` → `Err(UnknownCmd)` |
  | 截断 | 喂到 payload 中途 → `Ok(None)`；补齐 CHK → `Ok(Some(..))`；跨多次 push 不丢状态 |
  | payload 含 0xAA | `MOUSE_MOVE dx=170`（低字节 0xAA）→ 正确解出（验证 LEN 定位而非扫描 sync） |
  | 边界值 | dx/dy = -32768 / 32767 / 0；wheel = -128 / 127；usage = 0x0000 / 0xFFFF；modifier = 0xFF |
  | 缓冲区 | `out` 太小时 `encode` 返回 `Err(BufferTooSmall)`，不 panic |

- **操作要点**：
  1. `Cargo.toml` **保持零依赖**（阶段 0 骨架已如此，别手滑加 `heapless` 等）；
  2. 全程固定数组 + `usize` 长度，**不用 `Vec` / `std::alloc`**（固件侧是 C 数组，保持心智模型一致，也便于将来 no_std）；
  3. `Decoder::push` 里 CHK **边收边累积异或**（收到 CHK 字节时直接比对），与固件侧 3.4 实现同构，便于互查。
- **验收**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo test -p serial-protocol          # 全部 passed，0 failed
  cargo clippy -p serial-protocol 2>/dev/null || true
  ```
  另建议加 `examples/dump_frames.rs`（打印各类帧的 hex 串），供 3.3/3.7 直接取 golden 字节——**保证发给固件的字节就是单测里验证过的字节**。
- **前置**：3.1。
- **风险**：
  - 用 `Vec<u8>` 图省事 → 后续阶段 5 与 `serialport` 的 I/O 拼接反而不便，且和 C 侧不一致。坚持固定数组。
  - `Cmd` 枚举用 `TryFrom<u8>` 解析时，别把 `0x7C/0x7E/0x7F` 之外的保留值静默接受。
  - 本 crate **不得引入任何 Windows 依赖**（plan §5.1 硬要求，破坏后阶段 4 的 CI 友好性就没了）。
- **状态**：✅ **完成（2026-10-24，3.7 后为 49 个用例全绿，0 failed）**。
  - 落地文件：`serial-protocol/src/lib.rs`（常量 / `Cmd` / `Frame` / `Encoded` / `encode` / `checksum` / 类型化构造 / typed 访问器 / 25 个测试）、`src/decoder.rs`（五态 `Decoder` + 22 个流式测试）、`examples/dump_frames.rs`（19 条 golden 输出）。
  - 关键 API：`encode(cmd,payload,out)->Result<usize,ProtoError>`、`Decoder::push(b)->Result<Option<Frame>,ProtoError>`、构造函数 `key_down/key_up/mouse_move/mouse_btn/wheel/consumer/release_all/ping/pong/nack`。
  - **Decoder 早判**：未知 CMD 在收到该字节瞬间即报 `UnknownCmd` 并复位（不等收完整帧）——抗日志噪声更快；固件侧 3.4 可同样在 RX_CMD 早判。
  - `Frame::new()` 会校验「CMD ↔ payload 长度」的语义匹配（如 `KeyDown` 必须 2 字节），防止阶段 4/5 手搓错长度。
  - `cargo run -p serial-protocol --example dump_frames` 输出与附 1 golden **逐字节一致**（已实测）。
  - `cargo test -p serial-protocol` 输出：`test result: ok. 49 passed; 0 failed`。
  - 🩹 **3.7 订正（modifier 语义，契约决策 5）**：新增修饰键常量 `modifier::{LCTRL,LSHIFT,LALT,LGUI,RCTRL,RSHIFT,RALT,RGUI}`
    与语义化构造 **`key_down_plain(kc)` / `key_up_plain(kc)` / `mod_down(mask)` / `mod_up(mask)`**。
    让「普通键帧 `mod=0x00`」成为默认写法，避免阶段 4/6 再踩同一个坑；原始 `key_down(mod,kc)` 保留但注释警示。

---

## 3.3 PC 端原型：二进制发帧脚本 `send_frame.py`

- **目标**：阶段 5 之前没有 Rust 串口 crate，先用 Python 原型脚本在真实 COM3 上收发二进制帧，供 3.7 设备侧验证与 3.8 手机验收。
- **操作**：
  1. 新建 `firmware/send_frame.py`（与现有 `serial_capture.py` / `test_2_6.py` 平级，复用其 pyserial 用法与 IDF python env）：
     ```
     用法：
       python send_frame.py --port COM3 --hex "AA 01 02 00 04 AD"      # 原始帧（脚本不校验 CHK，用于坏帧测试）
       python send_frame.py --key a                                     # KEY_DOWN A + 100ms + KEY_UP A
       python send_frame.py --key combo-ctrl-c                          # Ctrl down / C down / C up / Ctrl up
       python send_frame.py --move 20,0 --move 0,10                     # 连续位移
       python send_frame.py --click left                                 # BTN down + 100ms + BTN up
       python send_frame.py --wheel 1 --ping --release                  # 可任意组合
       python send_frame.py --log 2 ...                                 # 发完后额外抓取 N 秒日志（默认 1.5s）
     ```
     - `--hex` 模式**原样发送**（不做 CHK 修正），用于坏帧/未知 CMD 等负向测试；
     - 语义命令模式由脚本按 3.1 规格**自己算 XOR**（Python 侧是独立实现，恰好可与 Rust 单测的 golden 交叉验证）。
  2. 收到字节时**同时打印 hex 与可打印文本**（日志文本会与 PONG/NACK 帧混在一起，肉眼按 `AA` 开头辨认）：
     ```
     RX hex: 41 41 37 45 30 31 30 33 0A ...     RX txt: AA7E01 03...
     ```
  3. 运行（**必须用 IDF 的 python env，那里装了 pyserial**）：
     ```bash
     "C:/Users/rachuawei/.espressif/python_env/idf6.1_py3.11_env/Scripts/python.exe" firmware/send_frame.py --port COM3 --key a --log 2
     ```
  4. ⚠️ **COM3 独占**：跑脚本前先关掉 `idf.py monitor`，否则端口打不开。
- **验收**：`--ping` → 脚本收到 `AA 7F 01 03 D7`（status=0x03 表示已连接且已加密；未连接时为 `AA 7F 01 00 D7`→CHK 需重算，脚本会算）；`--key a` → 固件日志出现 `RX frame cmd=0x01 len=2` + 键鼠报告发送日志。
- **前置**：3.1（只需规格，不必等 3.2 完成）。
- **风险**：
  - 环境错（用了系统 python 而非 IDF env）→ `ModuleNotFoundError: serial`。
  - PowerShell/Git Bash 里 hex 串要用引号，且 `--move 20,0` 的负位移写成 `--move --  -20,0`? 直接用引号 `"--move=-20,0"` 或把负号放进参数值需要 `--move=-20,0` 形式（argparse 会把 `-20,0` 当选项）→ **文档里明确：负位移一律写成 `--move=-20,0`**。
  - 语义命令模式下脚本与 Rust 的 CHK 实现若有分歧，以 **Rust 单测 golden** 为准修脚本（单一事实来源在 crate）。
- **状态**：✅ **完成（2026-10-24）**（`firmware/send_frame.py`）。
  - 实测 `--dry-run` 输出与 Rust `dump_frames` **逐字节一致**（PING `AA 7E 00 D4`、KEY_DOWN a `AA 01 02 00 04 AD`、KEY_UP a `AA 02 02 00 04 AE`、Ctrl 组合四帧 **`A8/AF/AC/AB`**、BTN `AC/AD`、WHEEL `AF`、RELEASE_ALL `AD`；`MOUSE_MOVE 20,0` = `AA 03 05 00 14 00 00 00 B8`）。
  - 🩹 **3.7 订正**：`--key combo-ctrl-c` 的 C 两帧由 `mod=0x01` 改为 `mod=0x00`（契约决策 5）。
  - **COM3 联通性已实测**（发 PING 到在板旧固件）：板子回了 4 条
    `SERIAL_TEST: unsupported char 0xaa/0x7e/0x00/0xd4 ignored`
    ⟹ ①脚本能开 COM3 并发二进制字节；②**实证 3.4 双模设计成立**：`0xAA` 与帧字节落到 ASCII 路径被安全忽略，不会误触发打字。
  - 参数最终形式：长短名都支持（`-Port`/`--port`）、动作按命令行顺序执行、新增 `--dry-run`（不开串口只打印帧，便于离线核对）。
  - 用法（注意负位移必须 `=` 形式）：
    ```bash
    "C:/Users/rachuawei/.espressif/python_env/idf6.1_py3.11_env/Scripts/python.exe" firmware/send_frame.py --dry-run --ping --key a --key combo-ctrl-c --move 20,0 --move=-20,0 --click left --wheel 1 --release
    ...python.exe firmware/send_frame.py --key a --log 2              # 真实发送 + 抓 2 秒日志
    ...python.exe firmware/send_frame.py --hex "AA 03 05 00 0A 00 00 00 00"   # 坏 CHK 负向测试
    ```
  - ⏳ 「收到 PONG / NACK」的验收需等 3.4 固件侧实现，归 3.7 一并执行。

---

## 3.4 固件 `cdc_rx` 帧解析状态机（含 ASCII 调试双模）

- **目标**：把 1.7/2.4 的 `serial_test.c` 升级为 **plan §4.2 的 `cdc_rx` 帧解析**，与 3.2 的 `Decoder` 同构；同时**保留 ASCII 人工通道作为调试后门**。
- **操作**：
  1. **新建 `main/cdc_rx.c` / `main/cdc_rx.h`**，把 `serial_test.c` 的 ASCII 逻辑整体搬入（含 `\a\d\w\s` / `\l\r\m` / `\+\-` / `\\` / `\i` / `\R` / `\c` 与单字符打字），整理成内部函数 `static void ascii_feed(char c)`；**删除 `serial_test.c/.h`**。
  2. 更新 `main/CMakeLists.txt`（把 `serial_test.c` 换成 `cdc_rx.c`）与 `main/hid_keyboard_main.c`（`serial_test_init()` → `cdc_rx_init()`，头文件替换）。
  3. 帧解析状态机（逐字节，`read(STDIN_FILENO, &ch, 1)` 不变）：

     ```c
     typedef enum { WAIT_SYNC, RX_CMD, RX_LEN, RX_PAYLOAD, RX_CHK } rx_state_t;

     static void cdc_rx_byte(uint8_t b)
     {
         switch (s_state) {
         case WAIT_SYNC:
             if (b == CDC_SYNC) { s_state = RX_CMD; s_chk = CDC_SYNC; }
             else               { ascii_feed((char)b); }   /* 非 0xAA → 旧 ASCII 通道 */
             return;
         case RX_CMD:
             s_cmd = b; s_chk ^= b; s_state = RX_LEN; return;
         case RX_LEN:
             if (b > CDC_MAX_PAYLOAD) { cdc_nack(ERR_LEN_TOO_LONG, s_cmd); s_state = WAIT_SYNC; return; }
             s_len = b; s_idx = 0; s_chk ^= b;
             s_state = (b == 0) ? RX_CHK : RX_PAYLOAD; return;
         case RX_PAYLOAD:
             s_payload[s_idx++] = b; s_chk ^= b;
             if (s_idx >= s_len) s_state = RX_CHK; return;
         case RX_CHK:
             if (b != s_chk) { cdc_nack(ERR_BAD_CHKSUM, s_cmd); }   /* 只丢 1 字节、回 WAIT_SYNC */
             else            { cdc_frame_dispatch(s_cmd, s_payload, s_len); }
             s_state = WAIT_SYNC; return;
         }
     }
     ```

     - **双模并存的安全性**：`0xAA` 不是可打印 ASCII、也不是转义前缀 `\`(0x5C)，且 ASCII 路径只在 `WAIT_SYNC` 态被调用 → 帧中间的字节绝不会漏进 ASCII 通道。**已实测**（3.3）：在当前旧固件上发 PING，四个帧字节全部落进 ASCII 路径被忽略（`unsupported char 0xaa/0x7e/0x00/0xd4 ignored`），不会误触发打字。
     - 未知 CMD 可在 `RX_CMD` 阶段**早判**并立即 NACK（与 Rust `Decoder` 行为一致），不必等收完整帧。
     - **保留 ASCII 的理由**：2.6 手机验收延后到 7–8，届时在手机侧定位问题时，已验证过的 `hi` / `\d` 人工命令是最好用的对照基线；阶段 7 后再考虑是否移除。
  4. 上行（DEV→PC）发送：**直接 `write(STDOUT_FILENO, buf, n)`**（与 ESP_LOG 同端点，PC 端按 `0xAA` 前缀辨认）：
     - `PING` → `PONG`（payload = 1 字节 status：bit0 `hid_dev_connected`、bit1 `hid_dev_encrypted`）；
     - 任何坏帧/未知 CMD/不支持命令 → `NACK(err, orig_cmd)`；
     - 分派成功时打 ESP_LOG（本阶段保留日志，便于与阶段 1/2 日志风格一致）。
  5. 分派骨架（3.5/3.6 填充实现）：
     ```c
     static void cdc_frame_dispatch(uint8_t cmd, const uint8_t *p, size_t len)
     {
         ESP_LOGI(TAG, "RX frame cmd=0x%02x len=%u", cmd, (unsigned)len);
         switch (cmd) {
         case CMD_KEY_DOWN:    if (len == 2) hid_key_down(p[0], p[1]); else cdc_nack(ERR_LEN, cmd); break;
         case CMD_KEY_UP:      if (len == 2) hid_key_up(p[0], p[1]);   else cdc_nack(ERR_LEN, cmd); break;
         case CMD_MOUSE_MOVE:  if (len == 5) hid_mouse_move(p[0], (int16_t)(p[1] | p[2]<<8), (int16_t)(p[3] | p[4]<<8), 0); else cdc_nack(ERR_LEN, cmd); break;
         case CMD_MOUSE_BTN:   if (len == 2) { if (p[1]) hid_mouse_btn_down(p[0]); else hid_mouse_btn_up(p[0]); } else cdc_nack(ERR_LEN, cmd); break;
         case CMD_WHEEL:       if (len == 1) hid_mouse_wheel((int8_t)p[0]); else cdc_nack(ERR_LEN, cmd); break;
        case CMD_WHEEL_H:     if (len == 1) hid_mouse_wheel_h_delta((int8_t)p[0]); else cdc_nack(ERR_LEN, cmd); break;  /* 阶段 8：横向滚轮 */
         case CMD_RELEASE_ALL: hid_key_release_all(); hid_mouse_release_all(); break;
         case CMD_CONSUMER:    cdc_nack(ERR_UNSUPPORTED_CMD, cmd); break;   /* 阶段 3 预留 */
         case CMD_PING:        cdc_send_pong(); break;
         default:              cdc_nack(ERR_UNKNOWN_CMD, cmd); break;
         }
     }
     ```
  6. 常量宏写进 `cdc_rx.h`（`CDC_SYNC 0xAA`、`CMD_*`、`CDC_MAX_PAYLOAD 8`、`ERR_*`），与 3.1 表逐项对应。
- **验收**（3.7 统一执行）：连发 3 帧 → 3 次 `RX frame cmd=...`；坏 CHK → 上行 NACK；`--ping` → 上行 PONG。
- **前置**：3.1；1.7/2.4 的串口读取基础。
- **风险**：
  - ⚠️ **CHK 边收边异或的起点**：必须从 `WAIT_SYNC` 收到 `0xAA` 时把 `s_chk = 0xAA` 起算（即含 sync），否则与 Rust 侧 golden 对不上（这是最容易错的一行）。
  - ⚠️ **ASCII 路径不得处理帧内字节**：务必保证 `ascii_feed()` 只在 `WAIT_SYNC` 分支调用。
  - `read(STDIN_FILENO)` 是阻塞/非阻塞？沿用 1.7 现有写法（`n < 0` 且 `EAGAIN` 时 `vTaskDelay(10ms)` 继续），不要改成一次性 `read` 大块（会破坏逐字节状态机语义，且粘包测试需要逐字节路径）。
  - 控制台 stdin 与 stdout 是同一 COM3，**PC 端必须先关 monitor** 才能跑脚本（阶段 5 的 `serial-com` 同此约束）。
- **状态**：✅ **完成（2026-10-24）** —— 设备侧实测全绿。
  - 落地：`main/cdc_rx.c/.h`（五态状态机 + `cdc_frame_dispatch` + 上行 `PONG`/`NACK` + ASCII 双模），`serial_test.c/.h` 已删除，`main/CMakeLists.txt` 与 `hid_keyboard_main.c` 已同步（`serial_test_init()` → `cdc_rx_init()`）。
  - ⚠️ **实测踩坑（3.4 旧结论已订正，务必记住）**：上行帧 `write(STDOUT_FILENO, ...)` 后
    **必须 `fsync(STDOUT_FILENO)`，而 `fflush(stdout)` 完全无效**。
    3.4 时以为 `fflush` 有效，实则是后续日志不断冲刷掩盖了问题；3.7 用单条 PING 单独测才发现
    「文本准时到、帧字节迟到好几条命令」。根因与正解见 **§3.7 状态栏「第一个坑」**——
    USB Serial/JTAG 的 VFS 只在写 `'\n'` 时才把硬件 TX FIFO 推给主机。
  - **实测结果（未连接手机态）**：
    - `PING` → `RX frame cmd=0x7e len=0` + `PING -> PONG status=0x00`，上行 `AA 7F 01 00 D4`（与 Rust golden 一致）；
    - **粘包**：一次 write 3 帧 PING → 3 次 `RX frame` + 3 个 PONG 字节，顺序正确；
    - **四类 NACK 全部逐字节命中 golden**：坏 CHK `AA 7C 02 02 03 D5`、未知 CMD `AA 7C 02 01 99 4C`、LEN 超长 `AA 7C 02 03 01 D6`、CONSUMER 未实现 `AA 7C 02 04 06 D6`；
    - 键鼠帧分派正确且**小端解析无误**：`KEY_DOWN/UP a`、`Ctrl+C` 四帧、`MOVE dx=+20 / dx=-20`、`BTN down/up`、`WHEEL +1`、`RELEASE_ALL` 全部 `RX frame cmd=...`（未连接 → 落门控 `dropped ... not connected`，属预期）；
    - **ASCII 双模回归通过**：`hi` → `recv 'h' -> keycode 0x0b, sending`；`\d` → `mouse cmd 'd': move dx=10`；`\l` → `click left`；`\i` → Report Map 自检（121 字节 / 6 项 / 键盘 id=1 len=8 / 鼠标 id=2 len=5；阶段 8 新增 AC Pan 横向滚轮，鼠标报告由 4→5 字节）。
  - 已知副作用（可接受）：未知 CMD 早判后回到 WAIT_SYNC，该帧剩余字节会落进 ASCII 路径打 `unsupported char 0x.. ignored` 日志——仅影响日志观感，不影响后续帧解析。

---

## 3.5 键盘 DOWN/UP 状态位图（6KRO + 组合键）

- **目标**：把阶段 1.5 的「一体式按键」语义升级为**帧驱动的状态位图**：维护 8 字节键盘报告（modifier + reserved + 6 keycodes），`KEY_DOWN/KEY_UP` 只改状态并立即发报告，支持组合键与长按。
- **操作**（`main/ble_hid.c` + `main/ble_hid.h`）：
  1. 新增静态状态与 API：
     ```c
     static uint8_t s_kbd_report[KEYBOARD_REPORT_LEN];   /* [0]=modifier 位图 [1]=reserved [2..7]=keycodes */

     void hid_key_down(uint8_t modifier, uint8_t keycode);
     void hid_key_up(uint8_t modifier, uint8_t keycode);
     void hid_key_release_all(void);            /* 0x07 RELEASE_ALL：清空并发送 */
     void hid_key_send_current(void);           /* 发送 s_kbd_report 当前内容 */
     ```
  2. 语义细则：
     - `hid_key_down(mod, kc)`：先 `s_kbd_report[0] |= mod`（modifier 位图：`LCTRL=0x01 LSHIFT=0x02 LALT=0x04 LGUI=0x08 RCTRL=0x10 …`）；若 `kc != 0` 且槽中已有该 kc → **忽略（去抖动重复）**；否则插到 `[2..7]` 第一个空槽；**六个槽满** → 丢弃并 `ESP_LOGW` + 上行 `NACK(ERR_KBD_FULL)`（6KRO 上限，符合 HID 规范）。
     - `hid_key_up(mod, kc)`：`s_kbd_report[0] &= ~mod`；若 `kc != 0` 从槽中移除（后续键前移或直接置 0 均可，保持简单：置 0）。
     - 每次状态变化**都要发一份报告**（包括 UP），否则手机不会更新。
     - 发送走既有路径：`hid_pack_report(...)` + `esp_hidd_dev_input_set(s_hid_dev, HID_MAP_INDEX, HID_RPT_ID_KEYBOARD, report, len)`，**不加任何延时**（节奏由 PC 端按真实按键时序驱动）。
  3. **旧 API 保留并复用新状态机**（保证 1.6 按钮 / ASCII 路径不回归）：
     ```c
     void hid_send_key(uint8_t modifier, uint8_t keycode)   /* 一体式，仅供 ASCII/按钮 */
     {
         if (!hid_link_ready()) { warn; return; }
         hid_key_down(modifier, keycode);
         vTaskDelay(pdMS_TO_TICKS(HID_KEY_HOLD_MS));   /* 维持 100，勿改小（phase1 时序坑） */
         hid_key_up(modifier, keycode);
     }
     ```
     （注意：一体式里 down/up 会用不同的 modifier/kc 清位，与阶段 1 行为等价。）
  4. `hid_key_release_all()` 清空 `s_kbd_report` 并发一份空报告——**阶段 6 按 `Q` 释放、阶段 7 断连/退出时必调**，防卡键。
- **验收（3.7）**：
  - 发 `Ctrl down / C down` → 日志 `keyboard report: mod=0x01 kc=[0x06]`（一次报告里同时有 modifier 与 keycode）；
  - 再发 `C up / Ctrl up` → `mod=0x00 kc=[]`；
  - 连发 7 个不同 KEY_DOWN → 第 7 个被丢弃 + `KBD_FULL` 日志；
  - ASCII 路径回归：发 `hi` → 日志 `recv 'h' -> keycode 0x0b, sending`，无 `dropped`。
- **前置**：3.4。
- **风险**：
  - ⚠️ **忘记给 UP 发报告** → 手机端键不释放（表现为字符重复/光标乱跑）。这是状态机化之后最典型的 bug。
  - `modifier` 在 DOWN/UP 帧里是「**该帧涉及的修饰键位掩码**」而非「当前全局修饰键状态」——PC 端（阶段 6）必须在按 Ctrl 时发 `mod=0x01`、松 Ctrl 时也发 `mod=0x01` 的 UP 帧，固件侧只做 `|=` / `&=~`。规格要在 3.1 文档注释里写死，避免阶段 6 写 PC 端时误解。
  - 极端快速点击（down→up 间隔 < 2 个 BLE 连接间隔）仍会被手机吞键（phase1 时序坑的延续）→ 阶段 6 由 PC 端保证最小间隔（≥30ms），本阶段不在固件侧加保温延时（否则会破坏长按语义）。
- **状态**：🟢 **代码已随 3.4 同批落地（2026-10-24）**（因分派接口与 3.4 强耦合，无法单独编译）。
  - `ble_hid.c`：`s_kbd_report[8]` 状态位图 + `hid_key_down/up/release_all/send_current` + 槽位增删（`kbd_add/del_keycode`，6KRO 满返回 `ESP_ERR_NO_MEM` → cdc_rx 回 `NACK(ERR_KBD_FULL)`）；`hid_send_key()` 一体式改为复用状态机（down → 100ms → up），供 ASCII/按钮路径用。
  - 门控约定：**门控未过时既不发也不改状态**（避免未连接期间残留幽灵按键）。
  - ✅ **3.7 已验收（12 条第 2/3/12）**：`mod=0x01 kc=[06 00 00 00 00 00]`（Ctrl+C 同帧）、松 C 后 `mod=0x01` 仍在、
    第 7 键丢槽 + `NACK KBD_FULL`、`RELEASE_ALL` 后无幽灵键。验证手段是 3.7 新增的 **TX 自检模式**（`\T`）。
  - 📌 **modifier 语义订正**：普通键帧必须 `mod=0x00`（契约决策 5）。此前若给普通键帧带上
    当前按住的修饰键，`&=~` 会在松开普通键时把修饰键一起清掉。

---

## 3.6 鼠标 MOVE/BTN/WHEEL 分派 + 按键位图

- **目标**：把鼠标从「ASCII 命令驱动的原子动作」改为「帧驱动 + 按键位图」，支持拖拽（BTN down → 连发 MOVE → BTN up）与并发按键。
- **操作**（`main/ble_hid.c` + `main/ble_hid.h`）：
  1. 新增：
     ```c
     static uint8_t s_mouse_buttons;              /* 位图：bit0/1/2 = 左/右/中 */
     void hid_mouse_btn_down(uint8_t mask);
     void hid_mouse_btn_up(uint8_t mask);
     void hid_mouse_release_all(void);            /* 清空位图并发一帧 buttons=0 */
     uint8_t hid_mouse_btn_state(void);
     /* MOVE 帧入口：buttons 字段与内部位图做 OR 后发送（拖拽场景） */
     esp_err_t hid_mouse_move_with_buttons(uint8_t buttons, int16_t dx, int16_t dy);
     ```
  2. 语义细则：
     - `MOUSE_MOVE` → `hid_send_mouse(buttons | s_mouse_buttons, dx, dy, 0)`（**OR 位图**）；dx/dy 仍走既有 `clamp_to_i8()` 饱和钳位，位移**不加延时**（阶段 2.3 结论直接沿用）；
     - `MOUSE_BTN(mask,1)` → 置位并发一帧；`MOUSE_BTN(mask,0)` → 清位并发一帧（**不加保持延时**——PC 端会按真实节奏发 down/up，人手按下至少几十 ms）；
     - `WHEEL(delta)` → `hid_send_mouse(s_mouse_buttons, 0, 0, delta)`；
     - `RELEASE_ALL` → 键鼠状态一起清。
  3. **旧 API 保留**（ASCII/按钮路径）：`hid_send_mouse_click(mask)` 内部 = `btn_down` + `HID_BTN_HOLD_MS(100)` + `btn_up`；`hid_send_mouse_move(dx,dy)` 内部 = `hid_mouse_move_with_buttons(0, dx, dy)`。
- **验收（3.7）**：
  - 发 `BTN L down / MOVE(20,0)×3 / BTN L up` → 日志依次 `mouse report ... buttons=0x01 dx=+20` ×3，最后 `buttons=0x00`；
  - 发 `dx=1000` 的 MOVE → 日志 `dx=+127 (clamped)`；
  - ASCII 路径回归：发 `\d\d` → 日志 `mouse cmd 'd': move dx=10`，报告 `buttons=0x00 dx=+10`。
- **前置**：3.4。
- **风险**：
  - 移动帧若与内部位图**不做 OR** → 拖拽时移动帧会把按键状态清成 0（表现为拖拽失效）。
  - 位移钳位后再变 `int8` 时的符号：用 `clamp_to_i8()`（阶段 2.3 已有），不要直接强转（否则 328 → 72 方向翻转）。
  - 本阶段不实现 CONSUMER，`0x06` 一律 NACK（附 2 说明何时启用）。
- **状态**：🟢 **代码已随 3.4 同批落地（2026-10-24）**。
  - `ble_hid.c`：`s_mouse_buttons` 位图 + `hid_mouse_btn_down/up/move_with_buttons/wheel_delta/release_all`；`MOVE` 的 buttons 与位图 **OR**；`hid_send_mouse_move/click/wheel` 改为复用（ASCII 路径）。
  - ✅ **3.7 已验收（12 条第 9/10/12）**：`dx=+127 (clamped)` / `dx=-127 (clamped)`、
    拖拽 3×`buttons=0x01 dx=+20` → 抬起 `buttons=0x00`、`RELEASE_ALL` 后 `buttons=0x00`。
  - 📌 钳位上限是 **±127**（鼠标 Report Map 的 Logical Min/Max 为 -127..127），不是 int8 的 -128。

---

## 3.7 编译、烧录与设备侧验证（PING/PONG、粘包、坏帧、边界）

- **目标**：整体编译烧录，在设备侧用 3.3 脚本把 3.4–3.6 全部跑一遍，并用 **Rust 单测的 golden 字节**交叉验证两端协议一致。
- **操作**：
  1. 编译（从 `firmware/` 目录，bat 内部切到 `hid_keyboard`）：
     ```bash
     cd /c/Users/rachuawei/WorkBuddy/zkey/firmware
     firmware\idf-env-hid.bat build
     ```
  2. 烧录（⚠️ 本机必须 `--no-stub`，见 phase1 §附 2 / phase2 §2.5）：
     ```bash
     python -m esptool --chip esp32c3 -p COM3 -b 460800 --no-stub \
       --before default-reset --after hard-reset \
       write-flash --flash-mode dio --flash-freq 80m --flash-size 4MB \
       0x0      build/bootloader/bootloader.bin \
       0x8000   build/partition_table/partition-table.bin \
       0x10000  build/hid_keyboard.bin
     ```
  3. 设备侧验证清单（每条都可用 `send_frame.py --log 2` 一次跑完）：

     | # | 动作（脚本命令） | 预期设备侧表现 |
     | --- | --- | --- |
     | 1 | `--ping`（未连手机） | 上行 `AA 7F 01 00 <CHK>`（status=0x00） |
     | 2 | `--key a` | `RX frame cmd=0x01 len=2` → `keyboard report: mod=0x00 kc=[0x04]`；随后 cmd=0x02 → `mod=0x00 kc=[]`；无 `dropped`（已连接时） |
     | 3 | 组合键 4 帧（`A8/AF/AC/AB`）+ 6KRO 第 7 键 | 见 3.5 验收三条；第 7 键丢 + `NACK KBD_FULL` |
     | 4 | 粘包：一次串口写 3 帧（`KEY_DOWN A`+`KEY_UP A`+`MOUSE_MOVE dx=+10`） | 三次 `RX frame cmd=...`，顺序一致（**最关键的一条**） |
     | 5 | 坏 CHK：`--hex "AA 03 05 00 0A 00 00 00 00"` | 上行 NACK `AA 7C 02 02 03 D5`；且后续真帧仍被正确解析（自恢复） |
     | 6 | 未知 CMD：`--hex "AA 99 00 99"` | 上行 NACK `AA 7C 02 01 99 <CHK>` |
     | 7 | LEN 超长：`--hex "AA 01 09 ..."` | 上行 NACK `AA 7C 02 03 01 <CHK>` |
     | 8 | CONSUMER：`--hex "AA 06 02 CD 00 63"` | 上行 NACK `AA 7C 02 04 06 <CHK>`（阶段 3 未实现） |
     | 9 | 边界：`--move=32767,0` / `--move=-32768,0` | 日志 `dx=+127 (clamped)` / `dx=-127 (clamped)`（报告 map 逻辑最小值是 -127，故钳到 -127 而非 -128） |
     | 10 | 鼠标拖拽序列 | 见 3.6 验收 |
     | 11 | ASCII 回归：`hi`、`\d\d`、`\i` | 与阶段 2 完全相同（`recv 'h' -> keycode 0x0b, sending`、`mouse cmd 'd' ...`） |
     | 12 | `--release`（RELEASE_ALL） | 键鼠状态清空、日志 `release all` |

  4. **自动化**：`firmware/test_3_7.py` 一条命令跑完 12 条并输出 PASS/FAIL 矩阵（见下）。
  5. **golden 一致性核对**：把 3.2 单测里的 golden 字节（`cargo run -p serial-protocol --example dump_frames` 输出）直接粘进 `--hex` 发送，逐项与上表 NACK/PONG 回应比对。**若脚本算出的 CHK 与 Rust golden 不一致 → 以 Rust 为准修脚本**。
- **验收（设备侧）**：上表 12 条全绿；build/烧录 hash 校验通过；粘包与坏帧自恢复两条必过。
- **前置**：3.2、3.3、3.4、3.5、3.6 全部完成。
- **风险 / 本机要点**：
  - 串口被 `monitor` 占用 → 先关 monitor 再跑脚本（COM3 独占）。
  - 抓启动日志用诊断命令 `\R`（本机 esptool 无法在运行态复位芯片）。
  - 烧录报 `Failed to start stub flasher` → 忘了 `--no-stub`。
  - 若 PONG/NACK 完全收不到 → 见下「上行帧必须 fsync」。
  - 旧 ASCII 命令若出现「卡在转义态吞字符」→ 检查 `ascii_feed()` 是否在未知命令后无条件清除 `esc`。
- **状态**：✅ **完成（2026-10-24）—— 12/12 全绿**。
  - 在板固件 `hid_keyboard.bin = 0x7fb00`（523008 B，app 分区余 50%），build + 烧录 hash 校验通过。

  **⚠️⚠️ 本机第一个真正的坑：上行帧必须 `fsync(STDOUT_FILENO)`，`fflush(stdout)` 完全无效。**
  现象：日志文本准时到达，但上行帧字节**迟到好几条命令**——第 1 条的 PONG 直到第 6 条才出现在 RX 里。
  根因（源码实证 `esp_driver_usb_serial_jtag/src/usb_serial_jtag_vfs.c`）：本机是 ESP32-C3 原生
  USB Serial/JTAG 控制台，其 VFS 写路径 `usb_serial_jtag_tx_char_no_driver()` 是逐字节写进**硬件 TX FIFO**，
  **只有遇到 `'\n'` 才调用 `usb_serial_jtag_ll_txfifo_flush()` 把它推给主机**（凑满 64 字节也会）。
  而：① 我们用 `write()` 绕过了 stdio，故 `fflush(stdout)` 冲刷的是一个空缓冲、纯属无效；
  ② 二进制帧里通常没有 `'\n'`，于是帧字节一直卡在 FIFO，直到下一条 ESP_LOG 的换行符顺手把它们带出来。
  3.4 时误以为 `fflush` 解决了问题，实则是后续日志不断冲刷掩盖了它。
  正解：`fsync(STDOUT_FILENO)` → `usb_serial_jtag_fsync()` → `usb_serial_jtag_ll_txfifo_flush()`，
  这才是把短包真正推出去的 API（3.4 的旧结论已订正）。

  **⚠️ 第二个坑（契约缺陷，已修）**：`KEY_DOWN/UP` 的 modifier 语义。
  附 1 旧 golden 把 Ctrl 按住期间的 C 帧写成 `mod=0x01`，而固件侧是 `|=` / `&=~` 增量语义，
  于是「松 C」会把**仍按住的 Ctrl 一起清掉**（实测 `KEY_UP C` 后报告变 `mod=0x00` 而非 `0x01`），
  Ctrl+C 与「按住 Ctrl 连打多个字母」都会失效。已按契约决策 5 统一：
  **普通键帧 `mod=0x00`，只有修饰键自身帧带掩码**；golden 表、`send_frame.py`、`test_3_7.py`、
  crate 文档注释与新增的 `key_down_plain/mod_down` 辅助函数一并订正。

  **实测结果**（`test_3_7.py` 单会话、TX 自检模式、12/12）：

  | # | 条目 | 结果 | 关键证据 |
  | --- | --- | --- | --- |
  | 1 | PING → PONG | ✅ | `AA 7F 01 00 D4`，`link status=0x00` |
  | 2 | KEY_DOWN/UP A | ✅ | `mod=0x00 kc=[04 00..]` → `kc=[00 00..]`，无 dropped |
  | 3 | Ctrl+C + 6KRO | ✅ | `mod=0x01 kc=[06 00..]`；松 C 后 `mod=0x01` 仍在；第 7 键丢 + `AA 7C 02 05 01 D0` |
  | 4 | 3 帧粘包 | ✅ | 一次 write → 解析顺序 01→02→03 |
  | 5 | 坏 CHK 自恢复 | ✅ | `AA 7C 02 02 03 D5` + 后随 PING 仍 `RX frame cmd=0x7e` |
  | 6 | 未知 CMD | ✅ | `AA 7C 02 01 99 4C`（早判） |
  | 7 | LEN 超长 | ✅ | `AA 7C 02 03 01 D6` |
  | 8 | CONSUMER 未实现 | ✅ | `AA 7C 02 04 06 D6` |
  | 9 | 位移钳位 | ✅ | `dx=+127 (clamped)` / `dx=-127 (clamped)`；`dx=+10` 不钳位 |
  | 10 | 鼠标拖拽 | ✅ | BTN down → 3×`buttons=0x01 dx=+20` → `buttons=0x00` |
  | 11 | ASCII 双模回归 | ✅ | `recv 'h' -> keycode 0x0b`；`\d`×2；`\i` 自检 bytes=119 |
  | 12 | RELEASE_ALL | ✅ | 键鼠清空；再按 z 只有 `kc=[1d 00 00 00 00 00]`，无幽灵键 |

---

## 3.8 手机端人工验收（与 2.6 共因，不阻塞）

> 与阶段 2.6 是同一根因（组合 Report Map 下手机端可用性）。**若不通过，登记入阶段 7–8 清单，不阻塞阶段 3 判定与阶段 4 开工**（§2.8 决议）。

1. **前置状态**：手机已与 `PC-BT-Remote` 配对（若从未配过或改过 Report Map → 手机先「忘记设备」重配对；残留问题用串口 `\c` 清设备侧绑定后重启）。
2. **保持连接活跃**（phase2 §2.6 执行要点）：连上后**保持手机亮屏、别让蓝牙闲置**，立刻连续做完 3–5 步；不要在「连上」与「发命令」之间留长空窗，否则几秒后掉线，命令全落 `dropped ... not connected`。
3. **PING 连通性**：`send_frame.py --ping` → 应收到 `status=0x03`（connected+encrypted）。若为 0x00 说明 BLE 链路没建立，先解决链路再往下。
4. **键盘**：手机聚焦输入框 → `--key a` → 出 `a`；再发 `--key combo-ctrl-c` → 在可复制场景生效（验证 modifier 真到了手机）。
5. **鼠标**：`--move 20,0` ×3 → 光标右移；`--click left` → 点击生效；`--wheel 1` → 页面滚动。
6. **RELEASE_ALL**：按住序列中途发 `--release` → 手机端不应残留按下状态（无重复字符、无粘滞拖拽）。
7. **回归**：ASCII 通道 `hi` 仍出字（与 2.6 同判定项）。
- **验收（本阶段手机侧三项）**：
  - ⬜ `KEY_DOWN A` → 手机出 `A`；
  - ⬜ `MOUSE_MOVE` → 手机光标移动；
  - ⬜ 键盘不回归失败（`hi` 仍能出字）。
- **若不通过（情况 B：键鼠均无反应）**：按 §2.8 对策清单顺序排查 → ① 手机「重置网络设置」彻底清 GATT 缓存后重配对；② 改广播 Appearance 为 `0x03C0`；③ 拆成两个 report map（`report_maps_len=2`）。排查结果登记进阶段 7–8 验收清单。

---

## 3.9 阶段 3 完成判定（Check Matrix）

| 单步  | 目标简述                            | 状态  |
| --- | ------------------------------- | --- |
| 3.1 | 冻结帧协议规格（CMD/CHK/边界/错误码）         | ✅ 完成（2026-10-24） |
| 3.2 | `serial-protocol` crate + `cargo test` | ✅ 完成（47 测试全绿） |
| 3.3 | PC 端二进制发帧脚本 `send_frame.py`     | ✅ 完成（含 `--dry-run` 与 COM3 联通实测） |
| 3.4 | 固件 `cdc_rx` 帧解析 + ASCII 双模       | ✅ 完成（设备侧全绿） |
| 3.5 | 键盘 DOWN/UP 状态位图（6KRO + 组合键）     | ✅ 完成（3.7 验收 2/3/12） |
| 3.6 | 鼠标 MOVE/BTN/WHEEL 分派 + 按键位图     | ✅ 完成（3.7 验收 9/10/12） |
| 3.7 | 编译烧录 + 设备侧验证（12 条清单）            | ✅ **完成（12/12 全绿）** |
| 3.8 | 手机端人工验收（与 2.6 共因，不阻塞）           | ⬜ 待执行（并入 7–8） |

| 验收项（来自 plan.md 阶段 3）        | 对应单步        | 状态  |
| ---------------------------- | ----------- | --- |
| `cargo test` 全绿（每类 CMD、边界/截断/坏校验） | 3.2         | ✅ 通过（49/49） |
| PC 发 `KEY_DOWN A` → 手机出 `A`       | 3.4+3.5+3.7+3.8 | 🟡 **设备侧已通，手机侧并入 7–8** |
| 发 `MOUSE_MOVE` → 手机光标移动            | 3.6+3.7+3.8 | 🟡 **设备侧已通，手机侧并入 7–8** |
| 交付：`serial-protocol` crate + 测试    | 3.1+3.2     | ✅ 已交付 |
| 交付：固件解析对接（`cdc_rx`）                | 3.4–3.6     | ✅ 已交付（编译烧录在板，bin `0x7fb00`，523008 B） |
| 交付：PC 临时原型脚本                       | 3.3         | ✅ 已交付 |
| 交付：设备侧验收脚本                          | 3.7         | ✅ 已交付（`firmware/test_3_7.py`） |

> **判定规则**：`cargo test` 全绿 **且** 设备侧 3.7 十二条清单全绿 ⟹ **阶段 3 设备侧完成**，可进入 **阶段 4（`hid-translator` + `state-machine` 纯逻辑 crate）**；手机侧三条并入阶段 7–8 端到端闭环。
>
> ✅ **阶段 3 设备侧判定：达成（2026-10-24）** —— 49/49 单测 + 12/12 设备侧清单 + 烧录在板。**可进入阶段 4**。
> 手机侧三条（`KEY_DOWN A` 出字 / `MOUSE_MOVE` 移光标 / `hi` 不回归）与 2.6 同根因，一并登记进阶段 7–8。

---

## 附 1：帧协议规格速查（golden 字节，已 XOR 核验）

```
帧: 0xAA | CMD | LEN | PAYLOAD | CHK      CHK = XOR(0xAA, CMD, LEN, PAYLOAD)
MAX_PAYLOAD = 8    多字节字段小端(LE)
```

| 语义 | 完整帧（hex） |
| --- | --- |
| PING | `AA 7E 00 D4` |
| KEY_DOWN A（mod=0, kc=0x04） | `AA 01 02 00 04 AD` |
| KEY_UP A | `AA 02 02 00 04 AE` |
| KEY_DOWN LCtrl | `AA 01 02 01 00 A8` |
| KEY_DOWN C（Ctrl 按住） | `AA 01 02 00 06 AF` |
| KEY_UP C（Ctrl 仍按） | `AA 02 02 00 06 AC` |
| KEY_UP LCtrl | `AA 02 02 01 00 AB` |
| MOUSE_MOVE buttons=0, dx=+10, dy=0 | `AA 03 05 00 0A 00 00 00 A6` |
| MOUSE_BTN 左键按下 | `AA 04 02 01 01 AC` |
| MOUSE_BTN 左键抬起 | `AA 04 02 01 00 AD` |
| WHEEL +1 | `AA 05 01 01 AF` |
| CONSUMER Play/Pause(0x00CD) | `AA 06 02 CD 00 63` |
| RELEASE_ALL | `AA 07 00 AD` |
| PONG status=0x03（connected+encrypted） | `AA 7F 01 03 D7` |
| PONG status=0x00 | `AA 7F 01 00 D4` |
| NACK BAD_CHKSUM(0x02) for cmd 0x03 | `AA 7C 02 02 03 D5` |
| NACK UNKNOWN_CMD(0x01) for cmd 0x99 | `AA 7C 02 01 99 4C` |
| NACK KBD_FULL(0x05) for KEY_DOWN | `AA 7C 02 05 01 D0` |
| NACK LEN_TOO_LONG(0x03) for KEY_DOWN | `AA 7C 02 03 01 D6` |
| NACK UNSUPPORTED(0x04) for CONSUMER | `AA 7C 02 04 06 D6` |
| CONSUMER usage=0x0000 | `AA 06 02 00 00 AE` |

> 用法：把上表直接粘进 `send_frame.py --hex "..."` 做正向/负向测试；同时作为 3.2 单测的 golden 常量。
> **NACK 错误码**：`0x01` UNKNOWN_CMD / `0x02` BAD_CHKSUM / `0x03` LEN_TOO_LONG / `0x04` UNSUPPORTED_CMD / `0x05` KBD_FULL。
> ⚠️ **`KEY_DOWN/UP` 的 modifier 字段 = 该帧涉及的修饰键掩码**（决策 5）：只有修饰键自身帧带掩码
> （`KEY_DOWN LCtrl` = `01 00`、`KEY_UP LCtrl` = `01 00`），**普通键帧恒为 `00`**
> （Ctrl 按住时按/放 C 都是 `00 06`）。固件侧 `|=` / `&=~` 增量处理。

---

## 附 2：与计划书其它阶段的衔接

- **阶段 4（`hid-translator` + `state-machine`）**：纯逻辑阶段，`hid-translator` 直接调用 3.2 的**类型化构造函数**（`key_down()/mouse_move()/...`）产出帧，不再手搓字节；`state-machine` 迁移到 `Released`/`Disconnected` 时触发 `RELEASE_ALL`（防卡键）。
- **阶段 5（`serial-com`）**：用 3.2 的 `Decoder` 解析上行 PONG/NACK（**PC 端同样要处理「日志文本混在二进制里」的问题**——用同一状态机即可，日志文本会因 CHK 失败被自动丢弃）；PING/PONG 心跳的 payload 语义（status 位）已在 3.1 定义。注意：若阶段 5 实测日志噪声导致大量 NACK 开销，可在固件侧加「收到首帧后 `esp_log_level_set("*", ESP_LOG_WARN)` 降噪」的安静模式（本阶段保留日志以便调试）。
- **阶段 6（`input-hook` + `hotkey`）**：
  - 键盘钩子发 `KEY_DOWN/KEY_UP` 而非一体式按键；**必须保证 down→up 间隔 ≥ 30ms**（phase1 时序坑）；修饰键按下/抬起各自发一帧（`mod` 字段为该修饰键位掩码）。
  - 鼠标钩子高频调 `MOUSE_MOVE`（10–20ms 节奏），位移超 `int8` 时由 PC 端 `hid-translator` 拆多帧（固件侧只做钳位）。
  - 按 `Q` 释放 / USB 断连 / 退出 → 发 `RELEASE_ALL`。
- **CONSUMER(0x06) 启用条件（阶段 6 需要媒体键时）**：Report Map 加 Consumer Control collection（`0x05,0x0C` Usage Page + `0x85,0x03`）+ `sdkconfig.defaults` 加 `CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS=4`（当前默认 3 已被键盘输入/LED 输出/鼠标输入占满）→ **改 Report Map 必须让手机忘记设备重配对**，与 2.6 遗留风险一并处理。
- **阶段 7/8**：2.6 与 3.8 的手机侧验收项在此一次性闭环；`serial-com` 断线重连后需重发 `RELEASE_ALL` 并复位本地键鼠状态。

---

## 附 3：本机环境备忘

| 项目 | 值 |
| --- | --- |
| Rust 工具链 | **cargo 1.99.1 / rustc 1.99.1**（stable，`cargo` 在 PATH 中可直接用） |
| Rust 工作区 | `C:\Users\rachuawei\WorkBuddy\zkey\pc-app`（8 crate workspace，resolver=2） |
| ESP-IDF | **v6.1.0**，位于 `C:\esp\v6.1\esp-idf` |
| 芯片 / 串口 | ESP32-C3（4MB flash）；**COM3**，`USB\VID_303A&PID_1001`（原生 USB Serial/JTAG） |
| Python（pyserial） | `C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env\Scripts\python.exe` |
| IDF 构建脚本 | `firmware\idf-env-hid.bat build` / `menuconfig` / `-p COM3 monitor`（从 `firmware/` 目录调用；**不要用 `export.bat`**） |

**必须记住的约定：**

1. 烧录必须 `--no-stub`（命令见 3.7）；`sdkconfig.defaults`（base 文件）是唯一会被 build 自动加载的配置文件，改完要删 `sdkconfig` 再 `build`。
2. COM3 独占：跑 `send_frame.py` / `serial_capture.py` 前先关 `monitor`；本机 esptool 无法在运行态复位芯片，抓启动日志用串口诊断命令 `\R`。
3. 现有 `main/` 模块（阶段 3 末）：`hid_keyboard_main.c`（入口）/ `ble_hid_gap.c` / `ble_hid.c` / `button_input.c` / `cdc_rx.c`（取代 `serial_test.c`）。改文件名需同步 `main/CMakeLists.txt` 与 `hid_keyboard_main.c`。
4. 在板固件（阶段 3 末）：`hid_keyboard.bin = 0x7fb00`，`HID_REPORT_ID_PREFIX=0`；键盘/鼠标共用门控 `hid_link_ready()`（connected && encrypted）。
5. **上行帧必须 `fsync(STDOUT_FILENO)`**（`fflush` 无效）：USB Serial/JTAG 的 VFS 只在写 `'\n'` 时把硬件 TX FIFO 推给主机，不含换行的二进制帧会卡在里面（详见 §3.7 状态栏）。
6. ASCII 调试命令：`\a\d\w\s`(10px) / `\A\D\W\S`(50px) / `\l\r\m`(点击) / `\+\-`(滚轮) / `\\`(字面) / `\i`(诊断) / **`\T`(TX 自检模式开关)** / `\R`(重启) / `\c`(清绑定+重启)。
