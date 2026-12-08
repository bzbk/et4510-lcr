# ET4510 LCR 电桥控制台

East Tester **ET4510**（ET44/ET45 系列）LCR 数字电桥的远程控制工具集：Rust 驱动库、MCP 服务、Web 面板和命令行客户端，全部围绕**在真机上验证过的 SCPI 方言**实现。

> 支持 ET44/ET45 系列：ET4401、ET4402、ET4410、ET4501、ET4502、ET4510。
> 本项目在 **ET4510（固件 `V6.00.2522.079`）** 上开发和验证；其它型号未逐项测试。

| 测量页 | 扫频页 |
|---|---|
| ![测量页](docs/screenshots/ui-measure.jpg) | ![扫频页](docs/screenshots/ui-sweep.jpg) |

（截图为 `?mock=1` 离线模拟模式下的界面。）

## 特性

- **驱动库 `et4510`**：类型化 SCPI API，覆盖测量、激励条件、功能/等效模型、自动量程、比较器、列表扫描、蜂鸣器、触发、本地/远程；解析 GBK 编码的前面板读数；内置频率扫描。
- **MCP 服务 `lcr-mcp`**：JSON-RPC over stdio，**23 个工具 + 3 个资源**，可被 DSH 等 MCP 客户端直接调用；支持 `--read-only` 与 `--selftest`。
- **Web 面板 `lcr-gui`**：axum 单二进制内嵌前端（无构建步骤、无 CDN），6 个页面（测量 / 扫频 / 设置 / 比较器 / 列表 / 系统控制台），REST API + SSE 实时推送，可直接在手机/平板打开；**刷新率固定**（默认 10 Hz，`--rate-hz` 0.5–50 可调，绝对时间调度不随命令耗时漂移）。
- **命令行 `lcr-cli`**：15 个子命令，支持 `--json` 机器可读输出、CSV 导出、链路诊断。
- **五种链路**：本地串口 `serial:`、TCP 桥 `tcp://`、HTTP 透传 `http://`、远程 SSH `ssh://`、内置模拟器 `sim:`。
- **可编程模拟器**：内置一台"1 mH + 2.2 Ω + 22 pF"的行为级模拟电桥，无硬件也能跑通 GUI/MCP/测试。

## 验证状态（先说清楚哪些能用、哪些没验证）

| 功能 | 状态 |
|---|---|
| 识别、测量（`:FETC?` / `:FETC:INT?`）、状态读取 | ✅ 真机验证 |
| 功能 `FUNC:IMP:A/B/EQU`、等效模型、频率/电平/偏置、测量速度、自动量程、Δ 模式 | ✅ 真机验证 |
| MAX/MIN/AVG、显示页切换、蜂鸣器、触发源、开机恢复、本地/远程 | ✅ 真机验证 |
| 比较器（标称/8 通道容差/分选 BIN） | ✅ 真机验证 |
| 7 点列表扫描（`LIST:STAT` / `LIST:MODE` / `LIST:PARA`） | ✅ 真机验证 |
| 频率扫描（软件实现，逐点改频 + 采样） | ✅ 真机验证 |
| 开短路校正 `:CORR:EXEC` | ⚠️ 已实现并带二次确认，但**未在真机上执行过**（会覆盖全频点校正数据） |
| 设置输出阻抗 `:OUTP:RES` / `:OUTPUT:RESISTANCE` | ❌ 本固件不存在（`cmd err`），手册写了但真机不支持 |
| 手动量程档位读写 | ❌ 固件没有该命令；只有 `:FUNC:IMP:RANG:AUTO ON\|OFF`（OFF = 锁定当前量程） |
| 错误队列（`*ESR?` / `*CLR` / `*OPC?` 等） | ❌ 未在本固件发现；错误只能通过每条命令的 `cmd err` / `exec err` 判断 |

更完整的命令级验证说明见 [docs/PROTOCOL.md](docs/PROTOCOL.md)。

## 快速开始

### 前置条件

- Rust **1.85+**（workspace 使用 edition 2024）。
- Linux 主机构建时需要 `libudev`（串口库依赖；Debian/Ubuntu 安装 `libudev-dev`，Arch 通常已随 systemd 提供）。
- 通过 SSH 访问接仪器的机器时，需要该机器上有 `socat`（大多数 Linux 发行版自带）。
- 串口访问权限：当前用户需在 `dialout` 组，或配置 udev 规则。

```bash
git clone <repo> LCR-MCP && cd LCR-MCP
cargo build --release
# 产物：target/release/{lcr-mcp,lcr-gui,lcr-cli}
```

### 五种链路（`--transport`）

| 写法 | 示例 | 适用场景 |
|---|---|---|
| `serial:<path>` | `serial:/dev/ttyACM0` | 仪器插在本机（默认值）。USB 为 STM32 CDC 虚拟串口，VID:PID `0483:5740` |
| `tcp://<host>:<port>` | `tcp://192.168.10.68:4001` | 局域网串口桥（ser2net / socat） |
| `http://<host>:<port>` | `http://192.168.10.68:4580` | 通过另一台正在运行 `lcr-gui` 的机器透传 SCPI（多进程共享同一串口） |
| `ssh://<user>@<host>[/dev/ttyACM0]` | `ssh://bzbk007@192.168.10.68` | 仪器接在另一台机器上，且那台机器不想装任何软件（远端只需 `socat`） |
| `sim:[seed]` | `sim:` 或 `sim:42` | 无硬件演示、测试 |

所有 client 都支持环境变量 `LCR_TRANSPORT` 覆盖默认链路。

### 命令行 `lcr-cli`

```bash
# 识别与读值
lcr-cli --transport sim: idn
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' read
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' --json status

# 改测量条件
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' \
  set freq=10000 level=1000 main=L sec=Q equ=SER aperture=FAST

# 频率扫描（CSV 落盘）
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' \
  sweep --start 10 --stop 100000 --points 61 --csv /tmp/sweep.csv

# 其他
lcr-cli list show
lcr-cli comparator --on --nominal 0.001 --tol 1L=-10 --tol 1H=10
lcr-cli raw ':FETC:INT?'
lcr-cli diag
```

| 子命令 | 说明 |
|---|---|
| `idn` / `status` / `read` / `watch` | 身份、全量状态、单次读数、连续读数 |
| `set` / `get` | 批量/单项设置与查询（`freq=… main=L sec=Q equ=SER aperture=FAST` 等） |
| `sweep` | 频率扫描，可选 `--linear`、`--csv` |
| `list` | `show` / `set <idx> <freq> [low] [high]` / `enable` / `disable` / `mode` |
| `comparator` | `--on/--off`、`--nominal`、`--tol CH=PCT`、`--clear CH`、`bin` |
| `trigger` / `beep` / `raw` / `capabilities` / `diag` | 触发、蜂鸣、原始 SCPI、命令表、链路自检 |
| `correction --yes` | 开/短路校正（高危，需显式确认） |

全局参数：`--transport`、`--timeout-ms`、`--json`、`--read-only`。

### MCP 服务 `lcr-mcp`

```bash
lcr-mcp --transport 'ssh://bzbk007@192.168.10.68'
lcr-mcp --transport sim:          # 无硬件演示
lcr-mcp --read-only --transport serial:/dev/ttyACM0
lcr-mcp --transport 'ssh://bzbk007@192.168.10.68' --selftest   # 自检后退出
```

协议：JSON-RPC 2.0 over stdio（一行一条消息），stderr 只用于日志，适合被 MCP 客户端直接拉起。

**工具（23 个，均可通过 `tools/list` 获取 schema）**

| 分类 | 工具 |
|---|---|
| 只读 | `lcr_identify`、`lcr_status`、`lcr_read`、`lcr_capture`、`lcr_comparator_bin`、`lcr_list_get`、`lcr_capabilities` |
| 测量条件 | `lcr_configure`、`lcr_set_frequency`、`lcr_set_level`、`lcr_set_bias`、`lcr_set_function`、`lcr_set_aperture`、`lcr_set_range`、`lcr_set_display_page` |
| 采集/分选 | `lcr_sweep`、`lcr_comparator`、`lcr_list_set` |
| 系统 | `lcr_trigger`、`lcr_beeper`、`lcr_remote`、`lcr_raw` |
| 高危 | `lcr_correction`（必须 `confirm: true`） |

**资源（3 个）**：`lcr://status`、`lcr://reading`、`lcr://capabilities`。

**在 DSH 里配置**

本仓库自带一个 DSH 配置 bundle：[`integrations/dsh-mcp/`](integrations/dsh-mcp/cordis.patch.yml)，它把 `lcr-mcp` 注册为名为 `lcr` 的 stdio MCP 连接。安装步骤：

1. 构建并安装二进制到 PATH：

   ```bash
   cargo build --release
   install -Dm755 target/release/lcr-mcp ~/.local/bin/lcr-mcp
   ```

2. 在 DSH profile（例如 `~/.dsh/profiles/web/package.json`）里把这个 bundle 挂上：

   ```json
   {
     "dsh": {
       "profile": {
         "bundles": ["…", "@local/et4510-lcr-mcp"]
       }
     },
     "dependencies": {
       "@local/et4510-lcr-mcp": "link:/path/to/LCR-MCP/integrations/dsh-mcp"
     }
   }
   ```

3. 重启 DSH。之后即可使用 `mcp__lcr__lcr_*` 工具与 `lcr://` 资源。

其它 MCP 客户端可直接引用示例配置 [`deploy/lcr-mcp.example.json`](deploy/lcr-mcp.example.json)。

### Web 面板 `lcr-gui`

```bash
lcr-gui --transport 'ssh://bzbk007@192.168.10.68' --port 4580 --rate-hz 10
# 浏览器打开 http://<host>:4580/
```

- 页面：**测量**（大读数 + 60 秒趋势 + 快捷控制）、**扫频**（对数/线性曲线、数据表、CSV 导出）、**设置**（功能/等效/频率/电平/偏置/速度/量程/显示/启动）、**比较器**（标称 + 8 通道容差 + 实时 BIN）、**列表扫描**（7 点表格）、**系统控制台**（设备信息、连接状态、蜂鸣器、本地/远程、校正、原始 SCPI）。
- 实时数据通过 SSE（`/api/v1/stream`）推送；扫频进度通过 `/api/v1/sweep/stream` 推送。
- 无硬件演示：浏览器打开 `http://<host>:4580/?mock=1`（纯前端 mock，或直接 `lcr-gui --transport sim:`）。
- 刷新率：后端按 `--rate-hz`（默认 **10 Hz**）用绝对时间戳排程，`/api/v1/health` 同时返回 `rate_target_hz`（目标，固定）和 `rate_hz`（5 s 实测均值）；界面顶栏显示目标值，悬停可看实测值。实测（ET4510 @ 192.168.10.68）：10.00 Hz，间隔 100.0 ms（σ≈0.5 ms）。
- 局域网访问：默认监听 `0.0.0.0:4580`，可用 `--bind` / `--port` 调整；`--read-only` 会拒绝所有写操作。
- `--open` 启动后自动用默认浏览器打开。

### Rust 库

```rust
use et4510::{Et4510, Settings};

let mut meter = Et4510::open("serial:/dev/ttyACM0")?;
let settings = Settings::default();
let reading = meter.reading(&settings)?;
println!("{}", reading.formatted); // 例如 "Ls,-133.98kH,Q,21.326"
```

异步场景优先用 `DeviceService` / `DeviceHandle`（单线程 actor + tokio broadcast），MCP/GUI 都构建在它上面。

## 目录结构

```text
crates/et4510/          核心库：transport / protocol / device / service / model / sweep / sim
crates/lcr-mcp/         MCP stdio 服务（23 工具 + 3 资源）
crates/lcr-gui/         axum Web 面板（内嵌 web/ 静态资源，REST + SSE）
crates/lcr-cli/         命令行客户端
integrations/dsh-mcp/   DSH MCP 配置 bundle
skill/SKILL.md          agent 使用说明（工作流、坑、链路排查）
deploy/                 systemd user unit 与 MCP 配置示例
docs/PROTOCOL.md        协议权威参考（命令表、返回格式、坑、手册差异）
docs/ARCHITECTURE.md    架构与 API 说明
docs/manuals/           官方手册 PDF（本地保留，不入库）
docs/research/          调研笔记（原始证据本地保留、不入库）
docs/screenshots/       README 截图
tools/                  早期真机探针脚本（Python，不属于构建）
```

## 协议要点（详见 [docs/PROTOCOL.md](docs/PROTOCOL.md)）

- 设备：East Tester ET4510，`*IDN?` → `ZC,ET4510         ,V6.00.2522.079,V1.14.2437.010,10772639009`。
- 链路：USB 为 CDC-ACM 虚拟串口（`/dev/ttyACM0`，VID:PID `0483:5740`），**波特率对 CDC 无意义**；代码使用 9600 8N1 仅为兼容 RS232 配置。
- 帧格式：命令以 `\r\n` 结尾（固件也接受裸 `\n`），回复以 `\r\n` 结尾。
- 应答语义：设置成功 `exec success`；未知命令 `cmd err`；命令存在但被拒绝 `exec err`；查询返回数值/枚举。
- `:FETC?` 返回 `<primary>,<secondary>` 两个定点数，基础 SI 单位（H/F/Ω），次参数 Q/D 无量纲、X/ESR 为 Ω。
- 未文档化但固件支持：`:FETC:INT?` 返回**前面板格式化字符串，GBK 编码**（Ω/°/± 为双字节），例如 `Ls,-174.95kH,Q,3.2194`、`±,-132.42kH,Ls,-54.29kH`、`DCR,632.7MΩ,-,------`。
- 常见坑：`:APER?` 返回 `MEDium`；`:FUNC:IMP:EQU?` 返回 `SERial`/`PALlel`；`:DISP:PAGE?` 的系统页返回固件 typo `STSTem`；比较器容差必须全拼 `:COMP:TOLERANCE:RANG:…`；`:LIST:PARA n?` 只有在 `LIST:STAT ON` 时才返回。

## 手册与参考资料

`docs/manuals/` 下的官方手册 PDF **本地保留、不入库**（已在 `.gitignore` 中排除该目录）。需要时从厂商官网下载：

- ET45 系列用户手册：<https://www.easttester-cn.com/uploads/ET45-series-LCR-Meter-User-Manual-.pdf>
- ET44 系列用户手册：<https://www.easttester-cn.com/uploads/ET44-Series-lcr-meter-user-manual-.pdf>
- ET44/ET45 SCPI 协议（11 页官方版）：<https://www.easttester-cn.com/uploads/et44et45_scpi-protocol2023.pdf>
- 厂商下载页：<https://www.easttester-cn.com/download/>

> 注意：用户手册第 10 节只写"A little… contact the manufacturer"，官方下载页的 SCPI 协议为 11 页旧版；更完整的 13 页版（含 `LIST`/`OUTPut` 章节）见于社区仓库 `philpagel/ET44.py` 的 `documents/` 目录，本仓库的调研笔记记录了来源与差异。手册与真机不一致之处以 [docs/PROTOCOL.md](docs/PROTOCOL.md) 的"手册 vs 真机"一节为准。

## 开发

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

CI 配置见 [.github/workflows/ci.yml](.github/workflows/ci.yml)。测试不需要硬件：协议/解析/模拟器/GUI 路由都有单元测试；真机验证请用 `lcr-cli diag`。

## 安全与注意事项

- **开短路校正 `:CORR:EXEC` 会覆盖仪器内的全频点校正数据**，且当前版本未在真机上验证过。没有标准件和正确夹具状态时不要执行；MCP/CLI/GUI 均已加二次确认。
- `:SYST:REM` 会锁定前面板，测试完请执行 `:SYST:LOC`（或用 `lcr_remote` 切回本地）。
- 高电平/大偏置长时间加在未知元件上可能发热，请从低电平开始。
- 仪器上的 USB 串口同一时间只能被一个进程独占；需要多进程共享时用 `lcr-gui` 的 HTTP 透传（`--transport http://…`）。

## 许可证

[MIT](LICENSE)，Copyright (c) 2026 bzbk007。
