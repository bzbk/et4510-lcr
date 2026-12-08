# 架构说明

本文描述 `LCR-MCP` 工作区的代码结构、分层、线程模型和对外接口。
面向想改代码或在其上二次开发的人；协议细节看 [PROTOCOL.md](PROTOCOL.md)。

- 版本：`0.1.0`（workspace 统一版本）
- Rust：edition 2024，`rust-version = 1.85`
- 许可证：MIT

---

## 1. 总览

```text
┌───────────────────────────────────────────────────────────────────┐
│ 客户端层                                                          │
│  lcr-cli（命令行）   lcr-mcp（stdio JSON-RPC）   lcr-gui（HTTP/SSE）│
│         │                  │                          │           │
│         └──────────┬───────┘                          │           │
│                    ▼                                  │           │
│          et4510::DeviceHandle  ◄──────────────────────┘           │
│          （异步句柄：call / call_with_timeout / sweep / subscribe）│
└────────────────────┬──────────────────────────────────────────────┘
                     │ std::sync::mpsc 任务队列 + tokio broadcast 事件
┌────────────────────▼──────────────────────────────────────────────┐
│ 设备 actor（单线程，名字 et4510-actor）                            │
│   DeviceService::start(device, options) → 循环：                    │
│     1) 非阻塞收任务（设置/读数/扫描/校正）                          │
│     2) 每 status_interval 刷新全量状态（排在采样之后，不挤占节奏）  │
│     3) 按固定节拍（默认 10 Hz，绝对时间调度）读 :FETC? + :FETC:INT? │
│     4) 连续失败时重连 transport                                     │
└────────────────────┬──────────────────────────────────────────────┘
                     │
┌────────────────────▼──────────────────────────────────────────────┐
│ et4510 核心库                                                      │
│  device::Et4510（阻塞、类型化 SCPI API）                            │
│  protocol（回复分类 / GBK / SI 前缀 / 枚举）                         │
│  model（Reading / Settings / Status / Sweep…，serde JSON 契约）     │
│  sweep（频率扫描编排）                                              │
│  transport（serial / tcp / http / ssh / sim）                       │
└────────────────────┬──────────────────────────────────────────────┘
                     ▼
             仪器（USB CDC / RS232 / 远端 socat / 模拟器）
```

设计原则：

1. **单一串口所有者**：串口不可共享，只有 actor 线程持有 `Et4510`；其它组件通过句柄发任务。
2. **协议细节集中在 `protocol` + `device`**：上层（MCP/GUI/CLI）不拼 SCPI 字符串，只调用类型化方法。
3. **JSON 模型即公共契约**：`model.rs` 的 `Settings`/`Status`/`Reading`/`SweepResult` 同时是 GUI REST、SSE、MCP 返回值的结构。
4. **没有前端构建链**：GUI 的 HTML/CSS/JS 用 `include_str!` 编进二进制，部署只有一个可执行文件。

---

## 2. 工作区成员

| crate | 类型 | 职责 | 关键依赖 |
|---|---|---|---|
| `crates/et4510` | lib | 驱动、协议、模型、actor、模拟器、扫描 | serialport、encoding_rs、tokio |
| `crates/lcr-mcp` | bin `lcr-mcp` | MCP stdio 服务（23 工具 + 3 资源） | serde_json、tokio、et4510 |
| `crates/lcr-gui` | bin `lcr-gui` | Web 面板 + REST/SSE（axum） | axum 0.8、tower-http、et4510 |
| `crates/lcr-cli` | bin `lcr-cli` | 命令行客户端 | clap 4、et4510 |
| `integrations/dsh-mcp` | 配置 bundle | 把 `lcr-mcp` 注册为 DSH 的 `lcr` MCP 连接 | — |
| `skill/SKILL.md` | 文档 | agent 使用说明（工作流/坑/链路排查） | — |

workspace 级配置：`Cargo.toml` 的 `[workspace.package]`（版本/edition/许可证/作者）和 `[workspace.dependencies]`（统一依赖版本）；`profile.release` 使用 `lto = "thin"`、`codegen-units = 1`、`strip = true`。

---

## 3. 核心库 `et4510`

### 3.1 `transport.rs` — 字节链路

```rust
pub trait Transport: Send {
    fn write_all(&mut self, buf: &[u8]) -> Result<()>;
    fn read_line(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>>;
    fn drain(&mut self) -> Result<()>;
    fn describe(&self) -> String;
    fn reopen(&mut self) -> Result<()> { Ok(()) }
}
```

| 实现 | 语法 | 机制 |
|---|---|---|
| `SerialTransport` | `serial:/dev/ttyACM0`（也接受裸 `/dev/ttyACM0`） | serialport，9600 8N1；`read_line` 自管缓冲，按 `\n` 切行，20 ms 读超时轮询 |
| `TcpTransport` | `tcp://host:port`（默认端口 4001） | `TcpStream` + `nodelay`，100 ms 读超时 |
| `HttpTransport` | `http://host:port` / `https://…` | 把一次 write 缓冲成命令，POST 到 `lcr-gui` 的 `/api/v1/scpi`，按返回的 `hex` 还原字节 |
| `SshTransport` | `ssh://user@host[:port][/dev/ttyACM0]` | 子进程：`ssh -T user@host socat - /dev/ttyACM0,raw,echo=0`；stdout 由独立线程按行读入 channel 实现超时 |
| `SimulatedInstrument` | `sim:[seed]` | 内存中的行为级模拟器（见 §3.6） |

`TransportSpec::parse` 负责解析语法，`build` 创建实现；`DEFAULT_BAUD = 9600` 与 `DEFAULT_SSH_DEVICE = "/dev/ttyACM0"` 是常量。

关键点：**`read_line` 返回 `None` 表示超时**，而不是错误；上层据此区分"设备没回"与 I/O 故障。

### 3.2 `protocol.rs` — 协议解析

- 常量：`TERMINATOR = "\r\n"`、`CMD_ERR = "cmd err"`、`EXEC_ERR = "exec err"`、`EXEC_OK = "exec success"`。
- `Reply::parse(raw)`：把一行回复分类为 `Value` / `Success` / `UnknownCommand` / `ExecutionError` / `Empty`。
- 所有回复用 `encoding_rs::GBK` 解码（`:FETC:INT?` 的 `Ω`/`°`/`±` 是双字节 GBK）。
- 枚举宏 `scpi_enum!` 定义：每个枚举包含 SCPI token、JSON label、别名；`parse()` 大小写不敏感并接受固件拼写（如 `MEDium`、`SERial`、`PALlel`、`STSTem`、`Default`）。
- SI 工具：`to_si` / `parse_si` / `si_to_base` / `to_si_compact`，用于面板风格数值（`-174.95kH`、`632.7MΩ`）与基础单位互转。
- `limits` 模块集中定义频率/电平/偏置/容差/列表点/比较器通道数量。

### 3.3 `model.rs` — JSON 数据契约

| 类型 | 用途 |
|---|---|
| `DeviceInfo` | `*IDN?` 五个字段（已 trim） |
| `RawReading` | `:FETC?` 的 `primary`/`secondary`（`Option<f64>`） |
| `Quantity` | 带 SI 前缀/单位/标签/文本的显示值（`value`、`prefix`、`unit`、`label`、`text`、`overload`） |
| `DisplayReadout` | `:FETC:INT?` 解析结果（normal / deviation / DCR） |
| `Reading` | 一次测量：`raw` + `primary` + `secondary` + `formatted` + `mode` + `timestamp` + `source`（`panel`/`derived`） |
| `Settings` | 完整面板设置（21 个字段） |
| `SettingsPatch` | 部分更新（全部 `Option`），带范围校验 |
| `Status` | `settings` + `limits` + `comparator` + 7 点 `list` + `device` + `transport` |
| `ComparatorState` | `nominal` + 8 通道 `tolerances` + `bin` |
| `ListPoint` | 列表点：`index`、`frequency_hz`、`low`、`high`（`Option`） |
| `SweepRequest` / `SweepPoint` / `SweepResult` | 扫描请求/单点/结果 |
| `COMMAND_DOCS` | 已验证命令的静态表（MCP `lcr_capabilities` 与 `lcr://capabilities` 的数据源） |

`Settings::primary_label_unit()` / `secondary_label_unit()` 根据主/次参数与 `SER`/`PAL` 推导面板标签与单位（如 `Ls`+`H`、`Q`+空、`θ`+`°`）。

### 3.4 `device.rs` — 阻塞式类型化 API

`Et4510` 是"一条命令一个方法"的阻塞客户端：

- 连接：`Et4510::open(spec)` → `prepare()`（drain + `*IDN?` 握手）。
- 底层：`exchange(command)` 发送并分类回复；`query` 要求 `Value`；`exec` 要求 `Success`；`exchange_bytes` 返回原始字节（HTTP 透传用）；`raw` 返回 `RawReply`（含耗时）。
- 查询/设置：`frequency_hz`/`set_frequency_hz`、`level_mv`、`bias_mv`、`main_parameter`、`secondary_parameter`、`equivalent`、`range_auto`、`deviation_mode`、`max_min_avg`、`max_min_avg_value`、`display_page`、`aperture`、`comparator_*`、`list_*`、`beep*`、`start_mode`、`trigger_source`、`remote`/`local`、`trigger`、`execute_correction`。
- 组合：`reading(settings)` = `:FETC?` + `:FETC:INT?`（后者失败时降级为纯数值）；`snapshot()` 读全量状态（单个字段失败只记 debug 日志，不中断）。
- `snapshot()` 的一个细节：读列表点前若 `LIST:STAT` 是关闭的，会临时打开并在读完后恢复。
- `apply_patch(patch)` 按固定顺序应用部分更新，返回已应用字段名列表。

错误类型（`error.rs`）：`Io`、`Serial`、`Timeout`、`Unsupported`（`cmd err`）、`Execution`（`exec err`）、`UnexpectedReply`、`Parse`、`InvalidArgument`、`Closed`、`Busy`。

### 3.5 `service.rs` — 设备 actor

- `DeviceService::start(device, ServiceOptions)` 起一个名为 `et4510-actor` 的操作系统线程，独占 `Et4510`。
- `DeviceHandle`（`Clone`）提供：
  - `call(f)` / `call_with_timeout(timeout, f)`：把闭包排进 `std::sync::mpsc` 队列，通过 `tokio::oneshot` 回传结果；
  - `sweep(request)`：内部调用 `run_sweep`（扫描在 actor 线程执行，进度通过事件广播）；
  - `subscribe()`：拿到 `tokio::sync::broadcast::Receiver<Event>`；
  - 快照读取：`last_reading()`、`last_status()`、`is_connected()`、`is_simulated()`、`rate_hz` 等（`SharedState` + `RwLock`）。
- 采集节拍由 `ServiceOptions::from_rate_hz(rate_hz, status_interval, reconnect_after)` 给出，**默认固定 10 Hz**（可 0.5–50 Hz）。调度用绝对时间戳 `next_tick += period`，命令耗时或状态刷新不会造成漂移；`status_interval` 默认 3 s。
- `SharedState` 同时提供 `rate_target_hz`（目标，固定）与 `rate_hz`（5 s 实测均值）；`/api/v1/health` 返回两者，界面顶栏显示目标值、悬停显示实测值。
- 事件 `Event`：`Reading`、`Status`、`SweepProgress`、`SweepDone`、`Error`（broadcast 容量 256，慢订阅者会丢旧事件）。
- 采集循环每次测量同时取 `:FETC?` 与 `:FETC:INT?`，合并成 `Reading` 写入 `SharedState` 并广播。
- 连续失败达到阈值时调用 `device.reconnect()`（串口重开 / SSH 子进程重建）。

### 3.6 `sim.rs` — 行为级模拟器

- 实现 `Transport`，因此可以直接 `Et4510::open("sim:")`。
- 模拟的 DUT：**1 mH 串联电感 + 2.2 Ω 串联电阻 + 22 pF 并联电容**，频率扫描会出现谐振峰。
- 复刻真机方言与坑：`MEDium`、`SERial`/`PALlel`、`STSTem`、`Default`、GBK 面板串、`LIST:PARA` 需先开列表、`NOM 0` 被拒、容差 `--` 清空、`BIN?` 需比较器开启、`*IDN?` 格式等。
- 用途：CI（无硬件）、GUI 演示/截图（`?mock=1` 前端 mock 之外的另一条路径）、协议层回归测试。
- 注意：模拟器额外支持 `*RST` 等真机未验证命令；不要把模拟器行为当作真机证据。

### 3.7 `sweep.rs` — 频率扫描

- `sweep::run(dev, request, on_progress)`：保存原频率/速度 → 逐点 `:FREQ:CW` → 按采样数取平均 → 结束恢复原频率。
- 采样间隔按速度档：FAST 45 ms、MED 120 ms、SLOW 300 ms（在测量周期上留余量）。
- `sample_fresh`：连续 `:FETC?` 直到字符串变化或超时，确保拿到新频点的值而不是上一次缓存。
- `run_sweep`（service）会把速度临时切到 FAST 以加速扫描，结束后恢复。
- actor 中的扫描超时：900 s。

---

## 4. MCP 服务 `lcr-mcp`

### 4.1 传输与协议

- stdio，一行一条 JSON-RPC 2.0 消息；stderr 输出 tracing 日志。
- 支持方法：`initialize`、`ping`、`tools/list`、`tools/call`、`resources/list`、`resources/read`、`prompts/list`（空）、`logging/setLevel`、`completion/complete`（空）。
- 协议版本协商：支持 `2024-11-05`、`2025-03-26`、`2025-06-18`，其他请求回落到 `2024-11-05`。
- `serverInfo.name = "et4510-lcr"`，`serverVersion` 取 crate 版本。

### 4.2 工具（23 个）

工具目录定义在 `crates/lcr-mcp/src/tools.rs`，每个工具有 `name`、`title`、`description`、JSON Schema 与 `read_only` 标志。

- 只读工具：`lcr_identify`、`lcr_status`、`lcr_read`、`lcr_capture`、`lcr_comparator_bin`、`lcr_list_get`、`lcr_capabilities`。
- 写工具（`--read-only` 时从 `tools/list` 中隐藏，调用也返回错误）：其余 16 个。
- 高危：`lcr_correction` 必须传 `confirm: true`。
- `lcr_capture` 是软件轮询统计（min/max/mean/stddev），不是仪器端缓冲。
- `lcr_sweep` 同时返回结构化的 `points` 和便于 LLM 阅读的 `table` 文本。

### 4.3 资源（3 个）

| URI | 内容 |
|---|---|
| `lcr://status` | `Status` JSON（仪表全量状态） |
| `lcr://reading` | 最近一次 `Reading` JSON |
| `lcr://capabilities` | 已验证命令表 JSON |

### 4.4 错误映射

- 参数错误（未知工具、参数类型错、`--read-only` 拦截）：JSON-RPC `-32602`。
- 仪器/协议错误：`tools/call` 返回成功响应，但 `content` 里是错误文本且 `isError: true`，便于模型读到错误原因而不是丢失调用。
- 设备打开失败：进程退出码 2，并提示可用 `--transport sim:`。

### 4.5 启动参数

`--transport`、`--timeout-ms`、`--read-only`、`--rate-hz`（默认 10）、`--status-ms`、`--retries`、`--selftest`、`--verbose`。

---

## 5. Web 面板 `lcr-gui`

### 5.1 进程结构

- `main`：clap 解析参数 → 打开设备（最多重试 3 次）→ `DeviceService` → `api::router(state)` → `axum::serve`。
- 监听：默认 `0.0.0.0:4580`；启动时打印本机与局域网可访问 URL。
- `AppState`：`DeviceHandle`、版本、`sweep_busy: AtomicBool`、`read_only`。
- 优雅退出：Ctrl-C 后 drop service。

### 5.2 REST API（`/api/v1`）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/health` | 版本、uptime、连接/模拟状态 |
| GET | `/device` | 设备身份 + transport |
| GET | `/status` | 缓存的 `Status`（没有缓存时主动快照） |
| GET | `/reading` | 主动读一次 |
| GET | `/capabilities` | 命令表/特性/限制 |
| GET | `/stream` | SSE：`reading` / `status` / `error` / `sweep` / `sweep_done`，15 s keepalive |
| POST | `/settings` | `SettingsPatch` 批量更新 |
| POST | `/main-parameter`、`/secondary-parameter`、`/equivalent`、`/frequency`、`/level`、`/bias`、`/aperture`、`/range`、`/deviation`、`/max-min-avg`、`/display-page` | 单项设置 |
| POST | `/comparator` | 比较器（`on`/`nominal`/`tolerances`） |
| POST | `/list` | 列表（`enabled`/`mode`/`points`） |
| POST | `/beep`、`/trigger`、`/remote` | 蜂鸣/触发/本地远程 |
| POST | `/correction` | `CORR:EXEC`（`kind` 仅用于提示，不影响命令） |
| POST | `/sweep` | 同步执行扫描（同一时刻只允许一个，冲突返回 409） |
| POST | `/sweep/stream` | SSE 流式扫描进度 |
| POST | `/raw` | 原始 SCPI（返回文本） |
| POST | `/scpi` | 原始 SCPI **字节级**往返（返回 `hex`/`text`/`elapsed_ms`），供 `http://` transport 使用 |

统一响应：成功 `{"ok":true,...}`；失败 `{"ok":false,"error":"…"}`，HTTP 状态区分 400/403/409/500。`--read-only` 时所有写端点返回 403。

### 5.3 前端

- `crates/lcr-gui/web/`：`index.html`、`app.css`、`app.js`、`icon.svg`、`manifest.webmanifest`、`sw.js`。
- 无框架、无构建步骤、无外部依赖；`web.rs` 用 `include_str!` 嵌入并在 `/`、`/app.js` 等路径提供（`Cache-Control: no-cache`）。
- 6 个页面：测量 / 扫频 / 设置 / 比较器 / 列表扫描 / 系统控制台。
- **mock 模式**：URL 带 `?mock=1` 或从 `file://` 打开时，前端切到纯浏览器内的模拟后端，可在没有硬件/后端时展示 UI。
- SSE 用于实时读数与扫描进度；扫描支持 CSV 导出（带 BOM 的 UTF-8）。

---

## 6. 命令行 `lcr-cli`

- 每个子命令独立打开/关闭一次 transport（短命令），`watch` 保持一条连接循环读。
- 输出：默认人读格式（对齐文本）；`--json` 输出单个 JSON 文档，错误也以 `{"ok":false,"error":…}` 输出并退出码 1。
- 全局参数：`--transport`、`--timeout-ms`、`--json`、`--read-only`（写命令直接拒绝）。
- 子命令：`idn`、`status`、`read`、`watch`、`set`、`get`、`trigger`、`beep`、`sweep`、`list`、`comparator`、`correction`、`raw`、`capabilities`、`diag`。
- `set` 接受 `KEY=VALUE`：`freq/level/bias/main/sec/equ/aperture/range/dev/page/comp/beep/beep-pass/beep-fail/start/trigger-source/remote/max-min-avg/list/list-mode`。
- `sweep` 支持 `--start/--stop/--points/--linear/--samples/--settle-ms/--csv`。
- `correction` 必须 `--yes`；`raw` 视为写操作（保守）。
- 退出码：0 成功；1 运行错误/诊断失败；2 仅 MCP/GUI 打开设备失败时使用。

---

## 7. 模拟器在测试与演示中的位置

| 场景 | 用法 |
|---|---|
| CI / 无硬件测试 | `cargo test --workspace` 中的协议/GUI 路由测试；`lcr-cli --transport sim: diag` |
| GUI 演示与截图 | `lcr-gui --transport sim:` 或前端 `?mock=1` |
| MCP 冒烟 | `lcr-mcp --transport sim: --selftest` |

模拟器与真机的差异见 [PROTOCOL.md 第 12 节](PROTOCOL.md#12-手册-vs-真机差异)（模拟器不是真机证据）。

---

## 8. 部署

### 8.1 systemd user unit

`deploy/lcr-gui.service` 是用户级 unit 示例（`Restart=always`）：

```bash
mkdir -p ~/.config/systemd/user
cp deploy/lcr-gui.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now lcr-gui.service
journalctl --user -u lcr-gui -f
```

注意 systemd 用户服务下的 SSH 需要可用的密钥（非交互）；`%h` 会展开为运行用户的家目录。

### 8.2 MCP

`integrations/dsh-mcp/` 提供 DSH bundle；`deploy/lcr-mcp.example.json` 提供通用 MCP 客户端配置示例。

### 8.3 二进制布局

```
target/release/lcr-cli
target/release/lcr-mcp
target/release/lcr-gui     # 自带前端资源，单文件部署
```

---

## 9. 测试与 CI

- 单元测试：`protocol.rs`（回复分类、GBK、枚举拼写、SI 往返）、`transport.rs`（spec 解析）、`lcr-cli`（clap 定义、时间格式、限制占位符）、`lcr-gui`（静态资源完整性）等。
- 文档测试：`lib.rs` 的 `no_run` 示例会被 `cargo test` 编译。
- CI：`.github/workflows/ci.yml` 依次执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --workspace`、`cargo build --release`（Ubuntu，需 `libudev-dev`）。
- 真机回归：`lcr-cli --transport 'ssh://…' diag` + `lcr-cli status/read` + `lcr-cli sweep --points 5`。

---

## 10. 扩展指南

**新增一条 SCPI 命令**（示例：加一个查询）：

1. `protocol.rs`：如需新枚举，用 `scpi_enum!` 加定义与固件别名。
2. `device.rs`：加 `pub fn xxx(&mut self) -> Result<…>`，用 `query`/`exec`/`query_f64`/`query_enum`。
3. `model.rs`：若进入状态快照，扩展 `Settings`/`Status` 并在 `snapshot()`/`apply_patch()` 里接线。
4. `model.rs::COMMAND_DOCS`：加入命令表（`lcr_capabilities` 自动带上）。
5. 需要给用户/模型用时：加 MCP 工具（`tools.rs` + `handlers.rs` `call` 分发）、GUI 端点（`api.rs`）、CLI 子命令。
6. 补测试（协议解析 / 模拟器行为）并更新 [PROTOCOL.md](PROTOCOL.md)。

**新增一种 transport**：实现 `Transport`，在 `TransportSpec` 加变体 + `parse`/`build` 分支，更新文档。

**新增 GUI 页面**：`web/index.html` 加 `<section class="page" id="page-xxx">`、`app.js` 的 `PAGES` 与渲染函数、`app.css` 样式；如果有 JS 端点，在 `api.rs` 加路由。

---

## 11. 已知限制与后续方向

- `:CORR:EXEC` 未在真机执行过；校正流程/耗时/结果校验需要标准件补齐。
- 相位（`THR`）原始值的单位需要一次标准件复核（见 [PROTOCOL.md](PROTOCOL.md) 第 4.1 节）。
- `raw`/`/scpi` 在 `--read-only` 模式下也被视为写操作而拒绝（保守策略，避免误写）。
- `lcr-capture`/趋势图是软件轮询，不是仪器内部缓冲；超高速采集受串口往返限制。
- 比较器 `BIN?` 依赖比较器开启；没有"分选历史"命令。
- 没有错误队列命令；错误只能逐条感知。
