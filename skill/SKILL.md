---
name: et4510-lcr
description: Use when measuring, sweeping or automating an East Tester ET4510 (ET44/ET45 family) LCR meter on this setup — the meter is plugged into the Surface Go at 192.168.10.68 as /dev/ttyACM0 (STM32 CDC USB serial) and reachable over SSH from other hosts. Covers the MCP tools (lcr_*), the lcr-cli command line, the lcr-gui web dashboard, the verified SCPI dialect (FETC?, FETC:INT?, FUNC:IMP:A/B/EQU, APER, FREQ:CW, VOLT:LEV, BIAS, COMP:TOLERANCE, LIST, CORR:EXEC), GBK-encoded panel strings, and the firmware quirks that bite (LIST:PARA needs LIST:STAT ON, TOLerance must be spelled out, NOM 0 rejected, STSTem typo, --FUNC changes need a settle delay).
---

# ET4510 LCR 电桥 · East Tester ET4510

## 0. 适用场景

- 要测元件（电感/电容/电阻/阻抗/DCR/电解电容）的 Ls/Cp/Rs/Z、Q/D/θ/ESR。
- 要做频率扫描找谐振点、比较器分选、7 点列表扫描、开短路校正。
- 要写/调这个项目的 MCP 服务、CLI、GUI，或排查 USB/SSH 链路。
- 只涉及 **ET44/ET45 系列**（ET4401/4402/4410、ET4501/4502/4510）；其它仪器不适用。

## 1. 本机事实（先读，别重复探查）

| 项 | 值 |
|---|---|
| 仪器 | East Tester ET4510，`*IDN?` → `ZC,ET4510,V6.00.2522.079,V1.14.2437.010,10772639009` |
| USB | STM32 CDC 虚拟串口（VID:PID `0483:5740`），**插在 `192.168.10.68` 这台 Surface Go 上**，设备节点 `/dev/ttyACM0` |
| USB 串口参数 | CDC-ACM，**波特率无意义**（代码用 9600 8N1 仅兼容 RS232 配置） |
| 从别的机器访问 | `ssh bzbk007@192.168.10.68`（密钥 `~/.ssh/id_ed25519`），再 `socat - /dev/ttyACM0,raw,echo=0`；本项目 `--transport ssh://bzbk007@192.168.10.68` 已封装 |
| 项目目录 | `~/Desktop/LCR-MCP`（Rust workspace：`et4510` 库 / `lcr-mcp` / `lcr-gui` / `lcr-cli`） |
| 官方手册 | `docs/manuals/`（本地保留、不入库）；命令集 PDF `03_ET44_ET45_SCPI_20230306_13pages_newer.pdf` |
| 协议速查 | `docs/PROTOCOL.md`（本仓库），全部结论都在真机验证过 |

## 2. 三种用法

### A. MCP（AI 首选，serverName `lcr`）

工具（`lcr_` 前缀）：

| 工具 | 用途 |
|---|---|
| `lcr_identify` | 设备信息 + 链路状态 |
| `lcr_status` | 完整面板状态（功能/频率/电平/量程/比较器/列表…） |
| `lcr_read` | 单次测量（主/次参数 + `:FETC?` 原始值 + 面板串） |
| `lcr_capture` | 连续采样 + min/max/mean/stddev（稳定性/漂移） |
| `lcr_configure` | 批量改设置（功能/等效模型/频率/电平/偏置/速度/量程/偏差/比较器/列表/蜂鸣/触发/远程） |
| `lcr_set_frequency` / `lcr_set_level` / `lcr_set_bias` | 单项设置 |
| `lcr_set_function` | L/C/R/Z/DCR/ECAP/AUTO + X/D/Q/THR/ESR + SER/PAL |
| `lcr_set_aperture` | FAST(~40ms) / MED(~110ms) / SLOW(~280ms) |
| `lcr_set_range` | 自动量程 ON，或 OFF=锁定当前量程 |
| `lcr_set_display_page` | MEAS / COMPset / SYSTem |
| `lcr_trigger` | `*TRG`（触发源=MAN 时才需要） |
| `lcr_comparator` / `lcr_comparator_bin` | 比较器（标称 + 8 个容差通道）/ 读分选结果 |
| `lcr_list_get` / `lcr_list_set` | 7 点列表扫描 |
| `lcr_sweep` | 频率扫描（返回每点 + 表格） |
| `lcr_correction` | **开/短路校正（危险，需 `confirm:true`）** |
| `lcr_beeper` / `lcr_remote` / `lcr_raw` / `lcr_capabilities` | 蜂鸣器 / 本地远程 / 原始 SCPI / 命令表 |

资源：`lcr://status`、`lcr://reading`、`lcr://capabilities`。

标准工作流：
1. `lcr_identify` 确认链路。
2. `lcr_set_function` 选参数（电感用 `L`+`Q`+`SER`；电容常用 `C`+`D`；大电解用 `ECAP`；线圈直流阻抗用 `DCR`）。
3. `lcr_set_frequency` + `lcr_set_level` 设测试条件。
4. `lcr_read` 读数；要曲线就 `lcr_sweep`。
5. 需要分选 → `lcr_comparator` 设标称/容差，`lcr_comparator_bin` 读结果。
6. 判断哪些命令能用 → `lcr_capabilities`。

### B. CLI

```bash
cd ~/Desktop/LCR-MCP
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' idn
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' read
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' set freq=10000 main=L sec=Q equ=SER aperture=FAST
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' sweep --start 10 --stop 100000 --points 61 --csv /tmp/sweep.csv
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' list show
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' --json status
```
没有硬件时把 `--transport` 换成 `sim:`（内置固件级模拟器，行为与真机一致）。

### C. GUI（给人用）

```bash
lcr-gui --transport 'ssh://bzbk007@192.168.10.68' --port 4580
# 浏览器 http://<host>:4580/
```
页面：测量（大读数 + 60s 趋势 + 快捷控制）/ 扫频（对数频率曲线 + CSV）/ 设置 / 比较器 / 列表扫描 / 系统控制台（含原始 SCPI）。
在 192.168.10.68 上直接跑时用 `--transport serial:/dev/ttyACM0`。

## 3. 关键协议事实（写代码/拼命令前必读）

- 每条命令以 `\r\n` 结尾（裸 `\n` 也接受）；回复以 `\r\n` 结尾。
- 回复语义：设置成功 `exec success`；未知命令 `cmd err`；命令存在但被拒 `exec err`；查询返回值本身。
- `:FETC?` → `<primary>,<secondary>`，**基础 SI 单位**（H / F / Ω），次参数 Q、D 无量纲，X/ESR 是 Ω。**它返回的是"最近一次完成的测量"**，不是阻塞采样：测量周期约 FAST 40ms / MED 110ms / SLOW 280ms，轮询再快也只会拿到同一批数据。
- `:FETC:INT?` → 前面板格式化串，**GBK 编码**，如 `Ls,-174.95kH,Q,3.2194`、`±,-132.42kH,Ls,-54.29kH`（Δ 模式）、`DCR,632.7MΩ,-,------`。解析它比猜单位靠谱。
- 设功能/频率后要**等一个测量周期**再读，否则 `:FETC?` 还是旧值。
- 频率 `10..100000` Hz（任意整数）、电平 `10..2000` mV、偏置 `0..1500` mV。
- 只有自动量程开关：`:FUNC:IMP:RANG:AUTO ON|OFF`（OFF = 锁定当前量程），**没有量程档位读写**。

## 4. 坑（都踩过）

| 坑 | 说明 / 处理 |
|---|---|
| `LIST:PARA n?` 返回 `exec err` | 必须先 `:LIST:STAT ON`，读完再关 |
| 比较器容差 `cmd err` | 必须**全拼** `:COMP:TOLERANCE:RANG:1L`，缩写 `:COMP:TOL:` 不认；通道 `1L 1H 2L 2H 3L 3H 2NDL 2NDH`；`--` 表示清空（读回 `------`） |
| `:COMP:TOLERANCE:NOM 0` 被拒 | 标称值必须非零；0 表示"未设置" |
| `:COMP:TOLERANCE:BIN?` 报 exec err | 只在比较器开启时有效 |
| 面板 System 页查询返回 `STSTem` | 固件 typo，解析时按 `SYSTem/STSTem` 都接受 |
| `:APER?` 返回 `MEDium`、`:FUNC:IMP:EQU?` 返回 `SERial`/`PALlel`、`:SYST:STAR?` 返回 `Default` | 枚举解析要容忍这些拼写 |
| `:OUTP:RES` / `:OUTPUT:RESISTANCE` 不存在 | 手册写了，本固件 `cmd err`；输出阻抗只能在面板改 |
| `:CORR:EXEC` 未验证 | 会覆盖全频点校正数据；**没有万用表/标准件时不要跑**，跑之前确认夹具是开路（开路校正）或短接（短路校正） |
| `*IDN?` 字段有尾随空格 | `serial` 字段实际是 `10772639009`，解析要 trim |
| 轮询过快没意义 | 10Hz 轮询足够；`-p 123` 之类不存在，型号是 ET4510 |

## 5. 链路排查

```bash
ssh bzbk007@192.168.10.68 'lsusb | grep 0483; ls -l /dev/ttyACM0'
ssh bzbk007@192.168.10.68 'printf "*IDN?\r\n" | socat - /dev/ttyACM0,raw,echo=0'
lcr-cli --transport 'ssh://bzbk007@192.168.10.68' diag
```
- `Permission denied (publickey)`：用 `~/.ssh/id_ed25519`（不是 `id_ed25519_rv2`）。
- `cannot open instrument` / 超时：确认 `.68` 在线、`/dev/ttyACM0` 存在、没有别的进程占用串口。
- SSH 到 `.68` 偶发 `Connection closed` / 超时：sshd 有连接频率限制，重试一次即可，不要并发开一堆连接。
- 设备无响应但节点在：给 USB 重新插拔，或 `echo 0 | sudo tee /sys/bus/usb/devices/1-1/authorized` 再置 1。

## 6. 安全

- 不要碰 `:CORR:EXEC`（校正）除非人类明确要求并确认夹具状态。
- 不要在未知元件上把电平拉到 2000 mV 长时间加偏置（可能发热/损坏 DUT）。
- `:SYST:REM` 会锁面板，排查完记得 `:SYST:LOC` 交还本地控制。
