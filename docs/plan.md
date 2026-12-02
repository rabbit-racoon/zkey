# 基于 ESP32-C3 的「PC→手机」蓝牙 HID 控制方案 · 开发文档

> 版本：v1.1　|　日期：2026-10-18　|　目标平台：Windows 10/11 + ESP32-C3
> 变更说明：v1.1 将 **Windows 端实现语言由 C#/.NET 改为 Rust**，并按「可单元测试的小 crate」重新划分 PC 端结构，分阶段开发与验证计划写入本文。

---

## 0. 文档目的

本文件将整个项目拆解为 **可独立验证的若干阶段**。每一阶段都给出目标、关键交付物与明确验收标准，便于增量开发、尽早暴露技术风险（尤其是 ESP32-C3 蓝牙制式、Windows 输入屏蔽、手机配对这几处高风险点）。

---

## 1. 总体目标

一个 Windows 程序常驻系统托盘，经 USB 连接 ESP32-C3：

- 热键 **`Ctrl+Alt+Shift+K`**：截获本机键盘/鼠标输入，经 ESP32-C3 以 BLE HID 形式转发到手机，控制手机；
- 热键 **`Ctrl+Alt+Shift+Q`**：释放本机键鼠输入，PC 恢复正常控制；**ESP32-C3 与手机保持蓝牙连接**，再次按 `K` 可重新接管手机，**无需重新配对**。

---

## 2. 总体架构

```
[PC 键盘/鼠标硬件]
        │ 物理输入
        ▼
[Windows 程序 · Rust]  ──USB(CDC 串口)──▶  [ESP32-C3]  ──BLE HID(GATT)──▶  [手机(原生识别为键鼠)]
 系统托盘/全局热键/                     USB-CDC 接收 / NimBLE HID 从机
 低层钩子/ HID 翻译
```

**数据流**：PC 输入 → 低层钩子捕获 → 翻译成 HID 报告 → 串口帧 → ESP32-C3 → BLE HID 报告 → 手机。

**关键角色分工**：
- PC 程序（Rust）负责「捕获 + 翻译 + 串口发送」，不实现蓝牙；
- ESP32-C3（ESP-IDF + NimBLE，C）负责「串口接收 + BLE HID 从机 + 向已配对手机发报告」；
- 手机端**无需安装任何 App**，依赖系统原生 BLE HID 支持（Android / iOS 均原生支持）。

---

## 3. 关键技术决策（务必先确认）

1. **蓝牙制式**：ESP32-C3 **仅支持 Bluetooth LE**，不支持经典蓝牙 BR/EDR。因此手机识别的是 **BLE HID（HOGP，HID over GATT）**，而非经典蓝牙键鼠。Android/iOS 均原生支持 BLE HID，但 **iOS 必须配对(Bonding)**，Android 多数版本也要求；方案内置配对/Bonding。
2. **PC↔ESP32 通道**：ESP32-C3 原生 USB 配置为 **USB CDC-ACM 串口**，PC 端得到虚拟 COM 口，**仅作数据通道**（不是 HID）。
3. **PC 端语言（v1.1 变更）**：推荐 **Rust（stable）+ Windows 原生 API**。理由：
   - **零运行时、单文件便携**：编译为原生 `.exe`，无需安装 .NET 运行时，体积小，适合常驻托盘工具的分发；
   - **系统能力全覆盖**：系统托盘（`tray-icon` crate）、全局热键（`global-hotkey` crate）、低层输入钩子（`WH_KEYBOARD_LL`/`WH_MOUSE_LL` 经 `windows` crate P/Invoke）、串口 VID/PID 枚举与收发（`serialport` crate）在 Rust 生态中均有成熟封装；
   - **输入屏蔽语义可靠**：钩子 proc 返回 `1` 屏蔽输入，与 C# 等价；
   - **可测试性**：纯逻辑（HID 翻译、串口帧编解码、状态机）可拆为独立 crate，用 `cargo test` 做单元测试，先于任何 Windows 交互验证正确性。
   - 备选：**C#/.NET 6+ WinForms**（开发最快、生态最稳，但需运行时或自包含大体积）、**C++/Qt**、**C（二进制最小、零依赖，但样板多、开发慢）**；**Python（`pystray`+`pynput`）仅适合原型**，屏蔽 PC 输入可靠性弱，**不建议用于最终版**。
4. **输入屏蔽语义**：截获模式下钩子返回 `1` 屏蔽输入（PC 不被自身输入影响）；释放模式不屏蔽。退出组合键 `Ctrl+Alt+Shift+Q` 必须在「屏蔽中」仍可达——**在钩子内部直接识别该组合并触发释放**，不能只依赖 `RegisterHotKey`。
5. **已知限制**：`Ctrl+Alt+Del`（安全注意序列）无法被低层钩子拦截/屏蔽；Windows 键行为受系统策略影响；建议不转发 Win 键或对特殊键做白名单。
6. **ESP32-C3 能力边界与备选芯片**：
   - **C3 的角色是「桥接/发射端」**：原生 **USB CDC（接 PC，无需外挂串口芯片即可出 COM 口）** + **BLE 5 / NimBLE（发 BLE HID 给手机）**，恰好覆盖本项目两条传输链路。其 **BLE-only（无经典蓝牙 BR/EDR）** 特性对本项目是**特性匹配**而非缺陷——现代 Android/iOS 原生支持 BLE HID，手机端无需装 App 正依赖此点。
   - **C3 无法替代 PC 端捕获**：全局热键、`WH_KEYBOARD_LL`/`WH_MOUSE_LL` 低层输入钩子、输入屏蔽均为 **Windows 操作系统级行为**，只能在主机侧（Rust 程序）实现；故架构必须为「PC 捕获 → USB 串口 → C3(BLE HID) → 手机」，C3 不可独立完成整机功能。
   - **备选芯片**：
     - 目标设备**仅支持经典蓝牙 HID（BR/EDR）** → 换 **原版 ESP32（双模 BT）**；现代手机均支持 BLE HID，一般遇不到。
     - 需 **USB Host** 做有线键鼠 MITM（插在键鼠与 PC 之间劫持） → 需 **ESP32-S2/S3（带 USB OTG Host）**，且架构彻底改变、复杂度高，非本设计目标。
   - **结论**：按当前架构，ESP32-C3 完全胜任，是低成本最优解，无需更换。

---

## 4. ESP32-C3 固件设计

> 固件仍为 ESP-IDF + NimBLE（C 实现），本版本不变。

### 4.1 协议栈与 GATT

- 使用 **ESP-IDF + NimBLE**（ESP32-C3 仅 BLE，NimBLE 是官方推荐栈；亦可基于 `examples/bluetooth/nimble/hid_device` 改造）。
- **GAP**：设备名如 `PC-BT-Remote`，Appearance = `0x03C1`（Keyboard+Mouse 组合设备）。
- **HID Service (0x1812)**：
  - HID Information (0x2A4A)
  - HID Control Point (0x2A4C)
  - Report Map (0x2A4B)：描述键盘 + 鼠标报告
  - Report (0x2A4D)：Keyboard Input / Mouse Input / Keyboard Output(LED) / Feature，各带 Report Reference 描述符(Report ID)
- **Battery Service (0x180F)**（可选，提升兼容性）
- **Device Information Service (0x180A)**
- **安全**：启用 LE Security（Bonding；iOS 必需），可设 MITM/Passkey 视需求。

### 4.2 串口指令协议（PC→ESP32，二进制帧）

```
帧结构:  0xAA | CMD | LEN | PAYLOAD | CHK
```

| CMD | 含义 | PAYLOAD |
|---|---|---|
| 0x01 | KEY_DOWN | modifier(1B) + hid_keycode(1B) |
| 0x02 | KEY_UP | modifier(1B) + hid_keycode(1B) |
| 0x03 | MOUSE_MOVE | buttons(1B) + dx(int16) + dy(int16) |
| 0x04 | MOUSE_BTN | buttons(1B) + state(1B: 1 按下 / 0 抬起) |
| 0x05 | WHEEL | wheel(int8) |
| 0x06 | CONSUMER | usage(int16) |
| 0x7E / 0x7F | PING / PONG | — |

`CHK` = 前面所有字节异或（或累加取模 256）。

> **复用约定**：该帧格式在 Rust `serial-protocol` crate 中定义并被 `cargo test` 覆盖；固件端 `cdc_rx` 解析须与之一致（协议单一事实来源在 PC 端 crate，固件侧按相同格式实现并做一致性冒烟测试）。

ESP32 端维护「当前按下的键集合 / 鼠标按键状态」，按 HID 报告格式组装 8 字节键盘报告与鼠标报告，通过 `ble_hid_device_send_report` / `ble_gatts_notify` 发送给已连接手机。

### 4.3 固件要点（伪结构）

- `app_main`：初始化 NVS、NimBLE、USB CDC、GATT HID 服务；
- `ble_gap_event`：处理连接/断开、配对/绑定回调；
- `hid_send_report(report_id, data, len)`：通知手机；
- `cdc_rx_callback`：解析串口帧 → 转成 HID 报告并发送；未知帧回 `PONG`/错误。

---

## 5. Windows 程序（Rust）设计

### 5.1 Cargo Workspace 划分（按「可单元测试的小 crate」拆分）

采用 Cargo workspace，`pc-app/` 下每个 crate 职责单一、依赖方向清晰：

| Crate | 类型 | 职责 | 测试方式 |
|---|---|---|---|
| `serial-protocol` | 纯逻辑 | 串口帧 encode/decode、XOR 校验、截断/坏帧处理 | `cargo test` 单元测试（无 Windows 依赖） |
| `hid-translator` | 纯逻辑 | `VK_*`/鼠标事件 → HID Usage 与相对位移、消费键映射 | `cargo test` 单元测试 |
| `state-machine` | 纯逻辑 | 事件（USB 连/断、K、Q）→ 状态迁移（Disconnected→ConnectedIdle→Capturing⇄Released） | `cargo test` 单元测试（迁移矩阵） |
| `serial-com` | Windows 绑定 | 基于 `serialport` 的 VID/PID 枚举、打开 COM、断线重连、PING/PONG 心跳 | 枚举过滤逻辑单测 + 真实设备集成测试 |
| `input-hook` | Windows 绑定 | `SetWindowsHookEx(WH_KEYBOARD_LL/WH_MOUSE_LL)`；捕获态翻译并发送、返回 1 屏蔽；钩子内识别 Q 组合 | 手动测试 harness（stdout 打印事件） |
| `hotkey` | Windows 绑定 | `RegisterHotKey` 注册 `Ctrl+Alt+Shift+K/Q` | 手动测试 harness |
| `tray` | Windows 绑定 | `tray-icon` 系统托盘常驻 + 右键菜单/双击切换 | 手动验证 |
| `pc-remote` | 二进制(bin) | 依赖上述 crate，单一消息循环编排全局，编译为 `pc-remote.exe` | 端到端手动验收 |

**依赖方向**：`pc-remote` → 所有子 crate；`serial-com`/`input-hook`/`hotkey`/`tray` 各自独立，仅依赖纯逻辑 crate（`serial-protocol`/`hid-translator`/`state-machine`）。纯逻辑 crate **不依赖任何 Windows API**，可在 Linux/macOS 上 `cargo test`，CI 友好。

### 5.2 状态机

```
        USB 断开
  ┌──────────────────────┐
  │                      ▼
Disconnected ──USB 连上──▶ ConnectedIdle
                              │ 按 K
                              ▼
                          Capturing ──按 Q──▶ Released
                              ▲                  │
                              └──── 按 K ────────┘
                  (BLE 连接始终独立于捕获状态保持)
```

> 要点：`K` 进入 `Capturing`，`Q` 回到 `Released`；USB 断开回到 `Disconnected`；**BLE 连接独立于捕获状态**（释放后仍在线，所以再次 `K` 无需重配对）。状态迁移逻辑全部落在 `state-machine` crate，可单元测试。

### 5.3 测试策略（贯穿全程）

- **纯逻辑 crate**（`serial-protocol` / `hid-translator` / `state-machine`）：`#[cfg(test)]` 单元测试，覆盖边界与异常（坏校验、截断帧、未知 CMD、VK 映射表、位移量化、状态迁移矩阵含「释放后 BLE 保持 / 再 K 免重配对」）。
- **Windows 绑定 crate**（`serial-com` / `input-hook` / `hotkey` / `tray`）：枚举过滤等纯函数单测；设备交互与钩子行为用**手动测试 harness**（独立 `--test-harness` 二进制或 `examples/`，在真实 Windows 会话中跑，stdout 打印捕获事件/串口帧），不纳入 CI 自动断言。
- **端到端**：`pc-remote` 二进制在阶段 7、8 做人工验收。

---

## 6. 分阶段实施与验收（核心 · Rust 版）

每一阶段都可独立验证，前序阶段是后序的基础；标注 🧪 的阶段含自动化单元测试里程碑。

### 阶段 0：环境与工具链
- **目标**：ESP-IDF 装好并能烧录；Rust 工具链（rustup stable）+ Cargo workspace `pc-app/` 骨架就绪。
- **交付**：`blink` 固件；`pc-app/Cargo.toml`（workspace）与各 crate 空骨架；`.github` 或本地 `cargo test` 跑通。
- **验收**：ESP32 出现 COM 口；`cargo build` 空 workspace 通过。

### 阶段 1：ESP32-C3 BLE HID 键盘（最小可用，固件）
- **目标**：固件作为 BLE HID 键盘被发现、配对；通过板载按钮 / 串口测试命令发送字符，手机收到输入。
- **交付**：NimBLE HID 键盘设备；Report Map(键盘)；测试发送命令。
- **验收**：手机蓝牙列表出现 `PC-BT-Remote`(键盘)；配对后在输入框出现字符。

### 阶段 2：增加鼠标 HID（固件）
- **目标**：Report Map 增加鼠标报告；测试命令让手机光标移动/点击。
- **交付**：键鼠组合设备；鼠标报告发送逻辑。
- **验收**：手机光标随测试指令移动；左键点击生效。

### 阶段 3：串口协议帧（🧪 `serial-protocol` crate + 固件解析）
- **目标**：实现 `serial-protocol` crate（encode/decode + XOR 校验），**`cargo test` 覆盖每类 CMD、边界/截断/坏校验**；固件 `cdc_rx` 按相同格式解析。
- **交付**：`serial-protocol` crate + 测试；固件解析对接；PC 临时原型脚本发送指令。
- **验收**：`cargo test` 全绿；PC 发 `KEY_DOWN A` → 手机出 `A`；发 `MOUSE_MOVE` → 光标移动。

### 阶段 4：纯逻辑 crate 单元测试（🧪 `hid-translator` + `state-machine`）
- **目标**：`hid-translator`（VK_*→HID Usage、鼠标→相对位移、消费键映射）与 `state-machine`（事件→状态迁移）**全部纯逻辑，`cargo test` 全绿**。
- **交付**：两个 crate + 测试集（含 VK 映射表、位移量化、状态迁移矩阵）。
- **验收**：`cargo test` 全绿；迁移矩阵覆盖「释放后 BLE 保持、再 K 免重配对」。

### 阶段 5：串口通信 crate `serial-com`（VID/PID 枚举 + COM I/O）
- **目标**：基于 `serialport` crate，按 Espressif VID=`0x303A` 枚举、打开、断线重连、PING/PONG 心跳；枚举过滤逻辑单测 + 真实设备集成测试。
- **交付**：`serial-com` crate + 集成测试脚本（收发经 `serial-protocol` 编解码）。
- **验收**：插拔 ESP32 状态切换正确；帧编解码无误；心跳正常。

### 阶段 6：输入钩子与全局热键（`input-hook` + `hotkey`）
- **目标**：`hotkey` 注册 `Ctrl+Alt+Shift+K/Q`；`input-hook` 设 LL 钩子，捕获态经 `hid-translator` 产出 HID 报告、**先转发不屏蔽验证正确性**，再加返回 1 屏蔽；**钩子内识别 Q 组合释放**。提供手动测试 harness。
- **交付**：两 crate + 手动测试 harness（`examples/` 打印捕获事件/翻译结果）。
- **验收（不屏蔽版）**：捕获态 PC 打字/移动 → 手机同步，同时 PC 也响应（验证转发正确）。
- **验收（屏蔽版）**：捕获态 PC 自身不吃输入，只控手机；`Q` 在屏蔽中可达。

### 阶段 7：托盘与整体编排（`tray` + `pc-remote` 二进制）
- **目标**：`tray` 系统托盘常驻 + 右键菜单/双击切换；`pc-remote` 用 `state-machine` 把 serial-com/input-hook/hotkey/tray 串起来，单一消息循环。
- **交付**：可运行二进制 `pc-remote.exe`。
- **验收**：托盘图标 + 状态；`K` 进 Capturing、`Q` 回 Released、BLE 保持；再 `K` 免重配对。

### 阶段 8：健壮性 & 收尾
- **目标**：COM/BLE 断线重连、异常保护、配置（COM 白名单 / 开机自启可选）、`cargo build --release` 便携单文件、代码签名（避免系统拦截全局钩子）。
- **交付**：错误处理、日志、配置、签名。
- **验收**：运行中拔插 USB / 手机蓝牙开关，恢复后功能正常；长时间运行稳定；`target/release/pc-remote.exe` 单文件可分发。

---

## 7. 风险与注意事项

- **iOS 配对**：首次必须在手机蓝牙设置手动配对；建议固件广播为「需配对」的 HID。
- **屏蔽状态下退出**：必须确保 `Q` 组合在屏蔽中经钩子内部识别，不能只靠 `RegisterHotKey`。
- **Ctrl+Alt+Del 不可拦截**：属于系统保留序列，文档需声明该限制。
- **BLE 报告速率/延迟**：鼠标相对位移建议每帧小步高频，保证手机光标顺滑。
- **多设备冲突**：若 PC 同时有其他蓝牙键鼠，注意 Report ID 区分。
- **安全**：本地 USB 物理可控，风险低；若远程使用需额外考虑。
- **Rust 生态注意**：`windows` / `tray-icon` / `global-hotkey` / `serialport` 版本迭代较快，建议在 `Cargo.toml` 锁定版本；LL 钩子必须运行在独立线程且不阻塞消息泵；跨线程共享状态用 `Arc<Mutex<>>` 谨慎处理。

---

## 8. 验收汇总表（速查）

| 阶段 | 一句话验收 |
|---|---|
| 0 | ESP32 烧录 OK、COM 出现；`cargo build` 空 workspace 通过 |
| 1 | 手机配对并收到键盘字符 |
| 2 | 手机光标随指令移动/点击 |
| 3 | `serial-protocol` `cargo test` 全绿；PC 串口指令 → 手机响应 |
| 4 | `hid-translator`/`state-machine` `cargo test` 全绿 |
| 5 | 插拔 ESP32 状态切换正确；帧编解码无误 |
| 6 | PC 输入转发到手机（先不屏蔽，后屏蔽）；`Q` 屏蔽中可达 |
| 7 | 托盘常驻；`K` 接管、`Q` 释放、`K` 再接管免重配对 |
| 8 | 断线重连 / 稳定性达标；`pc-remote.exe` 单文件可分发 |

---

## 9. 建议的代码仓库结构（参考 · Rust 版）

```
/project
 ├─ firmware/            # ESP32-C3 (ESP-IDF + NimBLE, C)
 │   ├─ main/            # app_main, ble_hid, cdc_rx
 │   └─ CMakeLists.txt
 ├─ pc-app/              # Windows (Rust, Cargo workspace)
 │   ├─ Cargo.toml       # [workspace] 聚合下列 crate
 │   ├─ serial-protocol/ # 纯逻辑：帧编解码 + 校验（cargo test）
 │   ├─ hid-translator/  # 纯逻辑：VK/鼠标 → HID Usage（cargo test）
 │   ├─ state-machine/   # 纯逻辑：状态迁移（cargo test）
 │   ├─ serial-com/      # Windows：VID/PID 枚举 + COM I/O
 │   ├─ input-hook/      # Windows：LL 钩子 + 屏蔽
 │   ├─ hotkey/          # Windows：全局热键
 │   ├─ tray/            # Windows：系统托盘
 │   └─ pc-remote/       # bin：编排 + 消息循环 → pc-remote.exe
 └─ docs/
     └─ development-plan.md   # 本文件
```
